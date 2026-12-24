//! Connects to Tor, publishes the onion service and keeps it running.

use std::{path::Path, pin::pin, time::Duration};

use arti_client::{
    BootstrapBehavior, TorClient, TorClientConfig,
    config::{TorClientConfigBuilder, onion_service::OnionServiceConfigBuilder},
};
use futures::StreamExt as _;
use rusthost_plugin::{
    Service,
    protocol::{CallError, ServiceState, code},
};
use tokio::time::{Instant, sleep};
use tokio_util::sync::CancellationToken;
use tor_hsservice::{
    OnionServiceConfig,
    status::{Problem, State},
};
use tor_rtcompat::Runtime;

use crate::{
    bootstrap::connect,
    failure, identity,
    settings::Settings,
    status::{Phase, Report, Reporter, obstacle},
    visitors::Visitors,
};

/// Names the service inside Arti's state, never outside. A change would lose
/// the identity.
const NICKNAME: &str = "rusthost";
/// A previous process may still be letting go of the state.
const STATE_WAIT: Duration = Duration::from_secs(5);
/// Relays send padding every few seconds even if nobody visits, so a longer
/// silence means that the network is gone. Arti notices it only when its
/// connections fail, which can take many minutes.
const SILENCE: Duration = Duration::from_secs(45);
/// How often to look for the end of a silence.
const SILENCE_CHECK: Duration = Duration::from_secs(5);
/// For open connections when the plugin stops. `RustHost` ends the process
/// after five seconds, and the SDK after three if `RustHost` itself is gone.
const DRAIN: Duration = Duration::from_secs(2);

/// Serve until `stop`.
///
/// Trouble with the network is an error only if the first connection makes no
/// progress for minutes. Everything that waiting cannot repair is an error at
/// once. `RustHost` then restarts the plugin.
pub async fn serve(service: &Service, stop: &CancellationToken) -> Result<(), CallError> {
    let mut reporter = Reporter::new(service);
    reporter.report(Report::new(
        ServiceState::Starting,
        Phase::Opening,
        "Opening the onion identity",
    ));
    let settings: Settings = service.settings()?;
    let site = service.stream("site-ingress").ok_or_else(|| {
        CallError::new(
            code::NOT_APPROVED,
            "RustHost did not grant access to the public site",
        )
    })?;
    let (tor_config, onion_config) = configure(service.state_dir(), &settings)?;
    let builder = TorClient::builder()
        .config(tor_config.clone())
        .bootstrap_behavior(BootstrapBehavior::Manual)
        .local_resource_timeout(STATE_WAIT);
    let stored = builder
        .create_inert()
        .and_then(|client| client.create_onion_service(&tor_config, onion_config.clone()))
        .map_err(|error| failure::describe("The plugin's state could not be opened", &error))?;
    let address = identity::open(service.state_dir(), &stored)?;
    reporter.set_address(address.clone());

    let client = tokio::select! {
        () = stop.cancelled() => return Ok(()),
        client = builder.create_unbootstrapped_async() => {
            client.map_err(|error| failure::not_started(&error))?
        }
    };
    tokio::select! {
        () = stop.cancelled() => return Ok(()),
        connected = connect(&*client, |report| reporter.report(report)) => connected?,
    }
    let visitors = Visitors::new(site, &settings, stop.clone());
    // Reads the key again. Connecting can take long, and without this Arti
    // would silently create a new key if the old one is gone by now.
    identity::check(stored.onion_address(), &address)?;
    publish(
        &client,
        onion_config,
        &address,
        visitors,
        &mut reporter,
        stop,
    )
    .await
}

/// Publish the service and forward its visitors until `stop`.
async fn publish<R: Runtime>(
    client: &TorClient<R>,
    config: OnionServiceConfig,
    address: &str,
    mut visitors: Visitors,
    reporter: &mut Reporter<'_>,
    stop: &CancellationToken,
) -> Result<(), CallError> {
    let (onion, requests) = client
        .launch_onion_service(config)
        .map_err(|error| failure::describe("The onion service could not be started", &error))?
        .ok_or_else(|| CallError::new(code::INTERNAL, "the onion service is switched off"))?;
    // If this fails, the service ends before it has the introduction points
    // that it needs to publish anything.
    identity::check_running(onion.onion_address(), address)?;
    let mut requests = pin!(requests);
    let (mut changes, mut network) = (onion.status_events(), client.bootstrap_events());
    let mut published = false;
    loop {
        let status = onion.status();
        if status.state() == State::Broken
            && matches!(status.current_problem(), Some(Problem::Runtime(_)))
        {
            return Err(ended());
        }
        let silence = tor_proto::time_since_last_incoming_traffic().unwrap_or_default();
        let obstacle = obstacle(&client.bootstrap_status())
            .or_else(|| (silence >= SILENCE).then_some("the Tor network does not respond"));
        let report = Report::launched(status.state(), published, obstacle);
        if report.phase == Phase::Published && !published {
            identity::check_running(onion.onion_address(), address)?;
            published = true;
        }
        reporter.report(report);
        tokio::select! {
            () = stop.cancelled() => break,
            request = requests.next() => match request {
                Some(request) => visitors.admit(request),
                None => return Err(ended()),
            },
            Some(()) = visitors.next_ended() => {}
            Some(_) = changes.next() => {}
            Some(_) = network.next() => {}
            () = sleep(SILENCE.saturating_sub(silence).max(SILENCE_CHECK)) => {}
        }
    }
    // Without the service nobody new arrives. `requests` stays until the end,
    // because open circuits depend on it.
    drop(onion);
    visitors.finish(Instant::now() + DRAIN).await;
    Ok(())
}

fn ended() -> CallError {
    CallError::new(code::INTERNAL, "the onion service ended unexpectedly")
}

pub fn tor_config(folder: &Path) -> TorClientConfigBuilder {
    TorClientConfigBuilder::from_directories(folder.join("arti"), folder.join("cache"))
}

pub fn configure(
    folder: &Path,
    settings: &Settings,
) -> Result<(TorClientConfig, OnionServiceConfig), CallError> {
    let invalid = |_error| CallError::new(code::INTERNAL, "the Tor configuration is not valid");
    let tor = tor_config(folder).build().map_err(invalid)?;
    let nickname = NICKNAME
        .parse()
        .map_err(|_error| CallError::new(code::INTERNAL, "the service name is not valid"))?;
    let onion = OnionServiceConfigBuilder::default()
        .nickname(nickname)
        .max_concurrent_streams_per_circuit(settings.max_connections_per_circuit)
        .build()
        .map_err(invalid)?;
    Ok((tor, onion))
}
