//! Connects to Tor, publishes the onion service and keeps it running.

use std::{convert::Infallible, future::pending, path::Path, pin::pin, time::Duration};

use arti_client::{
    BootstrapBehavior, HasKind as _, TorClient, TorClientConfig,
    config::{TorClientConfigBuilder, onion_service::OnionServiceConfigBuilder},
};
use futures::StreamExt as _;
use rusthost_plugin::{
    Service,
    protocol::{CallError, ServiceState, code},
};
use tokio::time::{Instant, sleep, timeout};
use tokio_util::sync::CancellationToken;
use tor_hsservice::{
    OnionServiceConfig,
    status::{Problem, State},
};
use tor_rtcompat::Runtime;

use crate::{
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
/// One attempt to connect. What was downloaded is kept for the next one.
const BOOTSTRAP_TIMEOUT: Duration = Duration::from_mins(3);
const FIRST_RETRY: Duration = Duration::from_secs(5);
const LAST_RETRY: Duration = Duration::from_mins(5);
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
/// Trouble with the network is retried here for as long as it takes. Anything
/// that waiting cannot repair is an error, and `RustHost` decides about
/// restarting the plugin.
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
    let identity = builder
        .create_inert()
        .and_then(|client| client.create_onion_service(&tor_config, onion_config.clone()))
        .map_err(|error| failure::describe("The plugin's state could not be opened", &error))?;
    reporter.set_address(identity::open(service.state_dir(), &identity)?);
    drop(identity);

    let client = tokio::select! {
        () = stop.cancelled() => return Ok(()),
        client = builder.create_unbootstrapped_async() => {
            client.map_err(|error| not_started(&error))?
        }
    };
    if !connect(&client, &mut reporter, stop).await? {
        return Ok(());
    }
    let visitors = Visitors::new(site, &settings, stop.clone());
    publish(&client, onion_config, visitors, &mut reporter, stop).await
}

/// Connect to the Tor network, however long it takes. Returns `false` if the
/// plugin has to stop.
async fn connect<R: Runtime>(
    client: &TorClient<R>,
    reporter: &mut Reporter<'_>,
    stop: &CancellationToken,
) -> Result<bool, CallError> {
    let mut retry = FIRST_RETRY;
    loop {
        let result = tokio::select! {
            () = stop.cancelled() => return Ok(false),
            result = timeout(BOOTSTRAP_TIMEOUT, client.bootstrap()) => result,
            never = follow_bootstrap(client, reporter) => match never {},
        };
        let problem = match result {
            Ok(Ok(())) => return Ok(true),
            Ok(Err(error)) if failure::is_local(error.kind()) => return Err(not_started(&error)),
            Ok(Err(error)) => failure::explain(error.kind()),
            Err(_elapsed) => "connecting took too long",
        };
        reporter.report(Report::new(
            ServiceState::Degraded,
            Phase::Bootstrapping,
            format!(
                "Not connected to Tor yet: {problem}. Next attempt in {} seconds",
                retry.as_secs()
            ),
        ));
        tokio::select! {
            () = stop.cancelled() => return Ok(false),
            () = sleep(retry) => {}
        }
        retry = retry.saturating_mul(2).min(LAST_RETRY);
    }
}

async fn follow_bootstrap<R: Runtime>(
    client: &TorClient<R>,
    reporter: &mut Reporter<'_>,
) -> Infallible {
    let mut progress = client.bootstrap_events();
    reporter.report(Report::bootstrapping(&client.bootstrap_status()));
    while let Some(status) = progress.next().await {
        reporter.report(Report::bootstrapping(&status));
    }
    // Arti reports nothing more. The attempt itself still ends.
    pending().await
}

/// Publish the service and forward its visitors until `stop`.
async fn publish<R: Runtime>(
    client: &TorClient<R>,
    config: OnionServiceConfig,
    mut visitors: Visitors,
    reporter: &mut Reporter<'_>,
    stop: &CancellationToken,
) -> Result<(), CallError> {
    let (onion, requests) = client
        .launch_onion_service(config)
        .map_err(|error| failure::describe("The onion service could not be started", &error))?
        .ok_or_else(|| CallError::new(code::INTERNAL, "the onion service is switched off"))?;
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
        published |= report.phase == Phase::Published;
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

fn not_started(error: &arti_client::Error) -> CallError {
    failure::describe("Tor could not be started", error)
}

fn ended() -> CallError {
    CallError::new(code::INTERNAL, "the onion service ended unexpectedly")
}

pub fn configure(
    folder: &Path,
    settings: &Settings,
) -> Result<(TorClientConfig, OnionServiceConfig), CallError> {
    let invalid = |_error| CallError::new(code::INTERNAL, "the Tor configuration is not valid");
    let tor = TorClientConfigBuilder::from_directories(folder.join("arti"), folder.join("cache"))
        .build()
        .map_err(invalid)?;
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
