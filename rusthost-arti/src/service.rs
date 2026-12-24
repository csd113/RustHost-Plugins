//! Runs the asynchronous onion service on the thread that the SDK provides.

use std::{
    sync::atomic::{AtomicBool, Ordering},
    time::Duration,
};

use rusthost_plugin::{
    Service,
    protocol::{CallError, code},
};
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

    let stop = CancellationToken::new();
    let ended = AtomicBool::new(false);
    let result = std::thread::scope(|scope| {
        scope.spawn(|| {
            while !ended.load(Ordering::Acquire) {
                if service.wait_stopping(CHECK) {
                    stop.cancel();
                    return;
                }
            }
        });
        let result = runtime.block_on(onion::serve(service, &stop));
        ended.store(true, Ordering::Release);
        result
    });
    runtime.shutdown_timeout(TEARDOWN);
    result
}
