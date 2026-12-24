//! Accepts Tor circuits and their connections, within the operator's limits.

use std::{
    sync::{Arc, Mutex, PoisonError},
    time::Duration,
};

use futures::StreamExt as _;
use rusthost_plugin::stream::StreamGrant;
use tokio::{
    sync::{OwnedSemaphorePermit, Semaphore},
    task::JoinSet,
    time::{Instant, timeout, timeout_at},
};
use tokio_util::sync::CancellationToken;
use tor_cell::relaycell::msg::{Connected, End, EndReason};
use tor_hsservice::{RendRequest, StreamRequest};
use tor_proto::stream::IncomingStreamRequest;

use crate::{forward::forward, settings::Settings};

/// The only port of the onion service.
const WEB_PORT: u16 = 80;
/// To meet a visitor in the Tor network. Arti has shorter limits for each step.
const MEET_TIMEOUT: Duration = Duration::from_mins(1);
/// To answer a request for a connection, or to connect to `RustHost`.
const OPEN_TIMEOUT: Duration = Duration::from_secs(10);
/// How often the log repeats that a limit was reached.
const REPEAT_NOTICE: Duration = Duration::from_mins(10);

struct Shared {
    site: StreamGrant,
    connections: Arc<Semaphore>,
    idle: Duration,
    stop: CancellationToken,
    connections_notice: Notice,
}

/// Everything that is open for visitors. Dropping it closes all of it.
pub struct Visitors {
    shared: Arc<Shared>,
    circuits: Arc<Semaphore>,
    circuits_notice: Notice,
    tasks: JoinSet<()>,
}

impl Visitors {
    pub fn new(site: StreamGrant, settings: &Settings, stop: CancellationToken) -> Self {
        let slots = |count| Arc::new(Semaphore::new(usize::try_from(count).unwrap_or(usize::MAX)));
        Self {
            shared: Arc::new(Shared {
                site,
                connections: slots(settings.max_connections),
                idle: Duration::from_secs(settings.idle_timeout_secs),
                stop,
                connections_notice: Notice::new("max_connections"),
            }),
            circuits: slots(settings.max_circuits),
            circuits_notice: Notice::new("max_circuits"),
            tasks: JoinSet::new(),
        }
    }

    /// Serve a visitor, or ignore the request at the limit.
    pub fn admit(&mut self, request: RendRequest) {
        match Arc::clone(&self.circuits).try_acquire_owned() {
            Ok(slot) => {
                let shared = Arc::clone(&self.shared);
                self.tasks.spawn(serve_circuit(request, shared, slot));
            }
            // Tor has no answer for this case; the visitor's client gives up.
            Err(_full) => self.circuits_notice.give(),
        }
    }

    /// Wait until a circuit has ended. `None` if there is none. Cancel safe.
    pub async fn next_ended(&mut self) -> Option<()> {
        // A failed circuit concerns nobody but its visitor.
        self.tasks.join_next().await.map(drop)
    }

    /// Let open connections finish, and close the rest at the deadline.
    pub async fn finish(mut self, deadline: Instant) {
        while let Ok(Some(_)) = timeout_at(deadline, self.tasks.join_next()).await {}
        self.tasks.shutdown().await;
    }
}

async fn serve_circuit(request: RendRequest, shared: Arc<Shared>, _slot: OwnedSemaphorePermit) {
    let accepted = tokio::select! {
        () = shared.stop.cancelled() => return,
        accepted = timeout(MEET_TIMEOUT, request.accept()) => accepted,
    };
    let Ok(Ok(mut requests)) = accepted else {
        return;
    };
    let mut open = JoinSet::new();
    loop {
        tokio::select! {
            () = shared.stop.cancelled() => break,
            Some(_) = open.join_next() => {}
            request = requests.next() => {
                let Some(request) = request else { break };
                if let Some(slot) = shared.connection_slot(&request) {
                    open.spawn(serve_connection(request, Arc::clone(&shared), slot));
                } else {
                    refuse(request).await;
                }
            }
        }
    }
    while open.join_next().await.is_some() {}
    // This closes the circuit, so it has to outlive the connections.
    drop(requests);
}

impl Shared {
    /// `None` if the visitor wants something other than the site, or if all
    /// slots are taken.
    fn connection_slot(&self, request: &StreamRequest) -> Option<OwnedSemaphorePermit> {
        if !matches!(request.request(), IncomingStreamRequest::Begin(begin) if begin.port().get() == WEB_PORT)
        {
            return None;
        }
        let slot = Arc::clone(&self.connections).try_acquire_owned().ok();
        if slot.is_none() {
            self.connections_notice.give();
        }
        slot
    }
}

/// Other onion services give the same answer in all of these cases.
async fn refuse(request: StreamRequest) {
    let answer = request.reject(End::new_with_reason(EndReason::DONE));
    // The visitor may be gone already.
    let _ = timeout(OPEN_TIMEOUT, answer).await;
}

async fn serve_connection(
    request: StreamRequest,
    shared: Arc<Shared>,
    _slot: OwnedSemaphorePermit,
) {
    let Ok(Ok(visitor)) = timeout(OPEN_TIMEOUT, request.accept(Connected::new_empty())).await
    else {
        return;
    };
    let open = async { timeout(OPEN_TIMEOUT, shared.site.open()).await? };
    // Interrupted connections are ordinary, and nothing about them is recorded.
    let _ = forward(visitor, open, shared.idle).await;
}

/// Tells the operator that a limit was reached, without filling the log.
struct Notice {
    setting: &'static str,
    given: Mutex<Option<Instant>>,
}

impl Notice {
    const fn new(setting: &'static str) -> Self {
        Self {
            setting,
            given: Mutex::new(None),
        }
    }

    fn give(&self) {
        let now = Instant::now();
        let mut given = self.given.lock().unwrap_or_else(PoisonError::into_inner);
        if given.is_none_or(|last| now.duration_since(last) >= REPEAT_NOTICE) {
            *given = Some(now);
            drop(given);
            crate::log(&format!(
                "Visitors are refused because {} was reached",
                self.setting
            ));
        }
    }
}
