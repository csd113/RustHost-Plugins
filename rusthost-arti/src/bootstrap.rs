//! Connects to the Tor network for the first time.
//!
//! Arti downloads the directory in a task of its own, which goes on when the
//! call that started it is dropped. A second call then returns success at once,
//! although nothing is ready. So there is one call, which is never cut short
//! while it gets anywhere, and only what Arti reports about its connection and
//! directory counts as connected.
//!
//! Arti also retries by itself, but its delays have no upper limit, and a client
//! cannot be replaced within a process: Arti 0.49 keeps the lock on its cache
//! after the client is dropped. If connecting gets nowhere, the plugin therefore
//! ends with an error, and `RustHost` starts it again.

use std::{pin::pin, time::Duration};

use arti_client::{HasKind as _, TorClient, status::BootstrapStatus};
use futures::{Stream, StreamExt as _};
use rusthost_plugin::protocol::{CallError, code};
use tokio::time::{Instant, sleep_until};
use tor_rtcompat::Runtime;

use crate::{
    failure,
    status::{Report, obstacle, percent},
};

/// How long to wait for any progress. Arti gives up each single download after
/// one minute. `RustHost` gives up a plugin that fails more than five times in
/// ten minutes, so this must stay well above two minutes.
const STALL: Duration = Duration::from_mins(5);

/// How far a client is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Progress {
    pub percent: u8,
    /// It has a usable directory and a working connection.
    pub ready: bool,
    pub obstacle: Option<&'static str>,
}

impl From<BootstrapStatus> for Progress {
    fn from(status: BootstrapStatus) -> Self {
        Self {
            percent: percent(status.as_frac()),
            ready: status.ready_for_traffic(),
            obstacle: obstacle(&status),
        }
    }
}

/// Why Arti gave up.
pub enum Problem {
    /// Waiting cannot repair it.
    Local(CallError),
    Passing(&'static str),
}

/// A client of the Tor network that was not used before.
pub trait Client: Sync {
    fn bootstrap(&self) -> impl Future<Output = Result<(), Problem>> + Send;
    fn progress(&self) -> impl Stream<Item = Progress> + Send;
}

impl<R: Runtime> Client for TorClient<R> {
    async fn bootstrap(&self) -> Result<(), Problem> {
        Self::bootstrap(self).await.map_err(|error| {
            if failure::is_local(error.kind()) {
                Problem::Local(failure::not_started(&error))
            } else {
                Problem::Passing(failure::explain(error.kind()))
            }
        })
    }

    fn progress(&self) -> impl Stream<Item = Progress> + Send {
        self.bootstrap_events().map(Progress::from)
    }
}

/// Wait until `client` is connected. Call it once, and drop the future to stop.
///
/// # Errors
/// Fails at once if waiting cannot help, and otherwise after [`STALL`] without
/// any progress.
pub async fn connect(
    client: &impl Client,
    mut report: impl FnMut(Report) + Send,
) -> Result<(), CallError> {
    let mut bootstrap = pin!(client.bootstrap());
    let mut progress = pin!(client.progress());
    let (mut running, mut succeeded, mut ready) = (true, false, false);
    let mut furthest = None;
    let mut problem = "connecting took too long";
    let mut deadline = Instant::now() + STALL;
    while !(succeeded && ready) {
        tokio::select! {
            result = &mut bootstrap, if running => {
                running = false;
                match result {
                    Ok(()) => {
                        succeeded = true;
                        deadline = Instant::now() + STALL;
                    }
                    Err(Problem::Local(error)) => return Err(error),
                    // Ending now would use up the restarts that RustHost allows.
                    Err(Problem::Passing(reason)) => {
                        problem = reason;
                        report(Report::not_connected(reason, furthest));
                    }
                }
            }
            Some(now) = progress.next(), if running || succeeded => {
                ready = now.ready;
                if furthest.is_some_and(|furthest| now.percent > furthest) {
                    deadline = Instant::now() + STALL;
                }
                furthest = furthest.max(Some(now.percent));
                report(now.obstacle.map_or_else(
                    || Report::connecting(now.percent),
                    |obstacle| Report::not_connected(obstacle, Some(now.percent)),
                ));
                problem = now.obstacle.unwrap_or(problem);
            }
            () = sleep_until(deadline) => {
                return Err(CallError::new(
                    code::UNAVAILABLE,
                    format!("Not connected to Tor: {problem}. The plugin starts over"),
                ));
            }
        }
    }
    Ok(())
}

#[cfg(test)]
#[path = "../tests/unit/bootstrap.rs"]
mod tests;
