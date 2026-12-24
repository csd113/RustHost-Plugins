//! A panic must reach the SDK, which reports it and ends the process, instead
//! of leaving the thread that watches for a stop request waiting forever.

use std::{
    panic::{AssertUnwindSafe, catch_unwind, resume_unwind},
    sync::mpsc,
};

use super::*;

#[test]
fn a_panic_ends_the_waiting_thread_and_the_runtime() -> Result<(), Box<dyn std::error::Error>> {
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(1)
        .build()?;
    // Dropping the runtime alone would wait for this.
    runtime.spawn_blocking(|| std::thread::sleep(Duration::from_secs(60)));

    let (done, ended) = mpsc::channel();
    std::thread::spawn(move || {
        let panicked = catch_unwind(AssertUnwindSafe(|| {
            let _runtime = Teardown(Some(runtime));
            let nobody_stops = || {
                std::thread::sleep(Duration::from_millis(1));
                false
            };
            until_stopped(nobody_stops, &CancellationToken::new(), || {
                // Unlike `panic!`, this prints nothing.
                resume_unwind(Box::new("test"))
            })
        }));
        done.send(panicked.is_err())
    });
    assert!(ended.recv_timeout(Duration::from_secs(20))?);
    Ok(())
}

#[test]
fn a_stop_request_cancels_the_work() {
    let stop = CancellationToken::new();
    let cancelled = until_stopped(
        || true,
        &stop,
        || {
            while !stop.is_cancelled() {
                std::thread::yield_now();
            }
            true
        },
    );
    assert!(cancelled);
}
