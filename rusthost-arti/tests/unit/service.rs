//! A panic must reach the SDK, which reports it and ends the process, instead
//! of leaving the thread that watches for a stop request waiting forever.

use std::{
    panic::{AssertUnwindSafe, catch_unwind, resume_unwind},
    sync::mpsc,
};

use super::*;

/// The supervisor validates the manifest. The runtime must independently
/// reject the same unsafe counts without starting any of those workers.
#[test]
fn worker_budget_matches_the_manifest() -> Result<(), Box<dyn std::error::Error>> {
    use rusthost_package::manifest::{LimitKey, PluginManifest};

    let key = LimitKey::WorkerThreads;
    let limit = PluginManifest::parse_source(crate::MANIFEST)?
        .limits
        .get(key);
    assert_eq!(limit.default, 2);
    let max = u64::try_from(MAX_WORKERS)?;
    for count in [1, limit.default, max] {
        limit.check(key.unit(), count)?;
        assert_eq!(worker_count(count)?, usize::try_from(count)?);
    }
    for count in [0, max + 1, u64::MAX] {
        assert!(limit.check(key.unit(), count).is_err());
        assert!(worker_count(count).is_err());
    }
    Ok(())
}

/// A real panic, unlike `resume_unwind`, runs the process hook before the SDK
/// catches it. Isolate the hook and the SDK's standard streams from other tests.
#[test]
fn panic_output_is_private() -> Result<(), Box<dyn std::error::Error>> {
    use std::{
        io::Write as _,
        process::{Command, Stdio},
    };

    use rusthost_plugin::{
        Plugin, framing,
        protocol::{PROTOCOL, PluginMessage, ServiceState},
    };

    const CHILD: &str = "RUSTHOST_ARTI_PANIC_TEST_CHILD";
    if std::env::var_os(CHILD).is_some() {
        crate::install_panic_hook();
        let result = Plugin::from_manifest(crate::MANIFEST)?
            .service(crate::ONION_SERVICE, |service| {
                assert!(service.is_stopping(), "private-panic-marker");
                Ok(())
            })
            .run();
        assert!(matches!(result, Err(rusthost_plugin::Error::Service(_))));
        return Ok(());
    }

    let mut child = Command::new(std::env::current_exe()?)
        .args([
            "--exact",
            "service::tests::panic_output_is_private",
            "--nocapture",
        ])
        .env_clear()
        .env(CHILD, "1")
        .env("RUST_BACKTRACE", "1")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    let mut input = child.stdin.take().ok_or("missing stdin")?;
    input.write_all(&framing::encode(&serde_json::json!({
        "type": "hello", "protocols": [PROTOCOL],
        "plugin": {"id": env!("CARGO_PKG_NAME"), "version": env!("CARGO_PKG_VERSION")},
        "state_dir": "private-state-marker", "limits": {}, "settings": {}, "secrets": {}
    }))?)?;
    let output = child.wait_with_output()?;
    assert!(output.status.success());
    assert_eq!(
        std::str::from_utf8(&output.stderr)?.trim(),
        "An internal error occurred in the Tor plugin"
    );
    // Skip the test harness banner. The first byte of a frame length is zero.
    let start = output
        .stdout
        .iter()
        .position(|byte| *byte == 0)
        .ok_or("no reply")?;
    let mut frames = output.stdout.get(start..).ok_or("no frames")?;
    assert!(matches!(
        framing::read(&mut frames)?,
        Some(PluginMessage::Ready(_))
    ));
    let Some(PluginMessage::Status(status)) = framing::read(&mut frames)? else {
        return Err("no failure status".into());
    };
    assert_eq!(status.state, ServiceState::Failed);
    assert_eq!(
        status.message.as_deref(),
        Some("the service failed unexpectedly")
    );
    assert!(status.data.is_none());
    Ok(())
}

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
