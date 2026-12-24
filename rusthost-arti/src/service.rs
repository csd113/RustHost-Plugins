//! Runs the asynchronous onion service on the thread that the SDK provides.

use std::{
    sync::atomic::{AtomicBool, Ordering},
    time::Duration,
};

use rusthost_plugin::{
    Service,
    protocol::{CallError, code},
};
use tokio::runtime::Runtime;
use tokio_util::sync::CancellationToken;

use crate::onion;

/// A stop request wakes the waiting thread at once. This is only how soon it
/// notices that the service failed by itself.
const CHECK: Duration = Duration::from_millis(500);
/// For Arti's background tasks, after everything else has ended.
const TEARDOWN: Duration = Duration::from_millis(500);

pub fn run(service: &Service) -> Result<(), CallError> {
    let internal = |message: &str| CallError::new(code::INTERNAL, message);
    rustls::crypto::aws_lc_rs::default_provider()
        .install_default()
        .map_err(|_installed| internal("the TLS library was set up twice"))?;
    let threads = usize::try_from(service.worker_threads()).unwrap_or(usize::MAX);
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(threads)
        .enable_all()
        .build()
        .map_err(|_error| internal("the worker threads could not be started"))?;

    let handle = runtime.handle().clone();
    let _runtime = Teardown(Some(runtime));
    let stop = CancellationToken::new();
    until_stopped(
        || service.wait_stopping(CHECK),
        &stop,
        || handle.block_on(onion::serve(service, &stop)),
    )
}

/// Ends the runtime within a limited time, also when a panic unwinds. Dropping
/// a runtime would wait for its tasks without a limit.
struct Teardown(Option<Runtime>);

impl Drop for Teardown {
    fn drop(&mut self) {
        if let Some(runtime) = self.0.take() {
            runtime.shutdown_timeout(TEARDOWN);
        }
    }
}

/// Do `work`, and cancel `stop` once `is_stopping` returns `true`. It is asked
/// again and again on another thread, until `work` has ended in any way.
fn until_stopped<T>(
    is_stopping: impl Fn() -> bool + Sync,
    stop: &CancellationToken,
    work: impl FnOnce() -> T,
) -> T {
    let ended = AtomicBool::new(false);
    std::thread::scope(|scope| {
        scope.spawn(|| {
            while !ended.load(Ordering::Acquire) {
                if is_stopping() {
                    stop.cancel();
                    return;
                }
            }
        });
        // The scope waits for the thread even if `work` panics.
        let _ended = SetOnDrop(&ended);
        work()
    })
}

struct SetOnDrop<'a>(&'a AtomicBool);

impl Drop for SetOnDrop<'_> {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Release);
    }
}

#[cfg(test)]
#[path = "../tests/unit/service.rs"]
mod tests;
