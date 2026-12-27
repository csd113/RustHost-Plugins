//! Connecting without a network, on a clock that jumps ahead whenever
//! everything waits.

use std::future::pending;

use arti_client::{BootstrapBehavior, config::dir::FallbackDir};
use futures::stream;
use rusthost_plugin::protocol::ServiceState::{self, Degraded, Starting};
use tokio::time::{sleep, timeout};

use super::*;

type TestResult = Result<(), Box<dyn std::error::Error>>;

const OFFLINE: &str = "this computer seems to be offline";

/// When its bootstrap ends and how, and what it reports at which second.
struct Script {
    ends: Option<(u64, Result<(), &'static str>)>,
    progress: Vec<(u64, u8, Option<&'static str>)>,
}

impl Client for Script {
    async fn bootstrap(&self) -> Result<(), Problem> {
        let Some((secs, result)) = self.ends else {
            return pending().await;
        };
        sleep(Duration::from_secs(secs)).await;
        result.map_err(Problem::Passing)
    }

    fn progress(&self) -> impl Stream<Item = Progress> + Send {
        let start = Instant::now();
        let steps = stream::iter(self.progress.clone());
        steps.then(move |(secs, percent, obstacle)| async move {
            sleep_until(start + Duration::from_secs(secs)).await;
            Progress {
                percent,
                ready: percent == 100,
                obstacle,
            }
        })
    }
}

/// The result, after how many seconds it came, and the reported states.
async fn run(script: Script) -> (Result<(), CallError>, u64, Vec<ServiceState>) {
    let start = Instant::now();
    let mut states = Vec::new();
    let result = connect(&script, |report| states.push(report.state)).await;
    (result, start.elapsed().as_secs(), states)
}

#[tokio::test(start_paused = true)]
async fn a_slow_start_is_not_interrupted() -> TestResult {
    // A little progress every four minutes, for much longer than any limit.
    let (result, secs, states) = run(Script {
        ends: Some((721, Ok(()))),
        progress: vec![
            (0, 0, None),
            (240, 20, Some(OFFLINE)),
            (480, 60, None),
            (720, 100, None),
        ],
    })
    .await;
    result?;
    assert_eq!(secs, 721);
    assert_eq!(states, [Starting, Degraded, Starting, Starting]);
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn success_alone_does_not_count_as_connected() -> TestResult {
    // As Arti does with an old directory in its cache.
    let claims = |last| Script {
        ends: Some((0, Ok(()))),
        progress: vec![(0, 0, None), (1, 85, None), last],
    };
    let (result, secs, _) = run(claims((200, 100, None))).await;
    result?;
    assert_eq!(secs, 200);

    let (result, secs, states) = run(claims((60, 85, Some(OFFLINE)))).await;
    let error = result.err().ok_or("connected without a network")?;
    assert_eq!(error.code, code::UNAVAILABLE);
    assert!(error.message.contains(OFFLINE), "{error}");
    assert_eq!(secs, 1 + STALL.as_secs());
    assert_eq!(states, [Starting, Starting, Degraded]);
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn an_attempt_that_fails_early_does_not_use_up_the_restarts() -> TestResult {
    let (result, secs, states) = run(Script {
        ends: Some((2, Err("no usable Tor directory could be downloaded"))),
        // Whatever comes later belongs to an attempt that has ended.
        progress: vec![(0, 0, None), (3, 100, None)],
    })
    .await;
    let error = result.err().ok_or("connected after a failure")?;
    assert!(error.message.contains("no usable Tor directory"), "{error}");
    assert_eq!(secs, STALL.as_secs());
    assert_eq!(states, [Starting, Degraded]);
    Ok(())
}

/// Arti itself, with a directory server that nobody can reach. Guards the
/// reason for this module.
#[tokio::test]
async fn arti_claims_success_after_an_interrupted_bootstrap() -> TestResult {
    let folder = tempfile::tempdir()?;
    let mut server = FallbackDir::builder();
    server
        .rsa_identity([1; 20].into())
        .ed_identity([1; 32].into())
        .orports()
        .push("127.0.0.1:1".parse()?);
    let mut config = crate::onion::tor_config(folder.path());
    config.tor_network().set_fallback_caches(vec![server]);
    let client = TorClient::builder()
        .config(config.build()?)
        .bootstrap_behavior(BootstrapBehavior::Manual)
        .create_unbootstrapped_async()
        .await?;

    let interrupted = timeout(Duration::from_secs(1), client.bootstrap()).await;
    assert!(interrupted.is_err());
    client.bootstrap().await?;
    assert!(!Progress::from(client.bootstrap_status()).ready);
    let connecting = connect(&*client, |_| ());
    assert!(timeout(Duration::from_secs(1), connecting).await.is_err());
    Ok(())
}
