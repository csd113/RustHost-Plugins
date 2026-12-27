//! What a visitor uses of the plugin's limits, without Tor and on a clock that
//! jumps ahead whenever everything waits.

use std::future::pending;

use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _, DuplexStream, duplex};

use super::*;

type TestResult = Result<(), Box<dyn std::error::Error>>;

const FIRST_BYTE_SECS: u64 = 10;
const SLOTS: usize = 2;

fn shared() -> Arc<Shared> {
    let settings = Settings {
        max_connections: 2,
        max_connections_per_circuit: 1,
        max_circuits: 1,
        first_byte_timeout_secs: FIRST_BYTE_SECS,
        idle_timeout_secs: 600,
    };
    // Nothing listens there.
    let site = StreamGrant::new(
        "no-such-endpoint".to_owned(),
        "site-ingress".to_owned(),
        "secret-token".to_owned(),
    );
    Visitors::new(site, &settings, CancellationToken::new()).shared
}

#[tokio::test(start_paused = true)]
async fn silent_visitors_give_their_slots_back_soon() -> TestResult {
    let shared = shared();
    let connect = |open: DuplexStream| -> Result<_, Box<dyn std::error::Error>> {
        let slot = Arc::clone(&shared.connections).try_acquire_owned()?;
        let (browser, visitor) = duplex(64);
        let shared = Arc::clone(&shared);
        tokio::spawn(async move { shared.serve(visitor, async { Ok(open) }, slot).await });
        Ok(browser)
    };
    for _ in 0..3 {
        let start = Instant::now();
        let mut silent = Vec::new();
        for _ in 0..SLOTS {
            let (site, server) = duplex(64);
            silent.push((connect(site)?, server));
        }
        assert!(connect(duplex(64).0).is_err(), "more than the limit");
        for (browser, server) in &mut silent {
            assert_eq!(browser.read(&mut [0]).await?, 0);
            // Closed without a byte: the site was never used.
            assert_eq!(server.read(&mut [0]).await?, 0);
        }
        assert_eq!(start.elapsed().as_secs(), FIRST_BYTE_SECS);
        assert_eq!(shared.connections.available_permits(), SLOTS);
    }

    let (site, mut server) = duplex(64);
    let mut browser = connect(site)?;
    tokio::time::sleep(Duration::from_secs(FIRST_BYTE_SECS - 1)).await;
    browser.write_all(b"GET").await?;
    let mut request = [0; 3];
    server.read_exact(&mut request).await?;
    // The short limit is only for the first byte.
    tokio::time::sleep(Duration::from_secs(FIRST_BYTE_SECS * 10)).await;
    server.write_all(b"page").await?;
    drop(server);
    let mut answer = Vec::new();
    browser.read_to_end(&mut answer).await?;
    assert_eq!((&request, answer.as_slice()), (b"GET", &b"page"[..]));
    assert_eq!(shared.connections.available_permits(), SLOTS);
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn only_a_site_that_cannot_be_reached_is_reported_and_not_often() -> TestResult {
    let shared = shared();
    let given = || {
        *shared
            .site_notice
            .given
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    };
    let slot = || Arc::clone(&shared.connections).try_acquire_owned();

    // A visitor who leaves at once, and one who leaves during the answer.
    let nothing = async { Ok(duplex(64).0) };
    shared.serve(duplex(64).1, nothing, slot()?).await;
    let (site, server) = duplex(64);
    let (mut browser, visitor) = duplex(64);
    browser.write_all(b"GET").await?;
    let leave = async {
        tokio::time::sleep(Duration::from_secs(1)).await;
        drop(browser);
        drop(server);
    };
    tokio::join!(shared.serve(visitor, async { Ok(site) }, slot()?), leave);
    assert_eq!(given(), None);

    let refused = async || -> TestResult {
        let (mut browser, visitor) = duplex(64);
        browser.write_all(b"GET").await?;
        shared.serve(visitor, shared.site.open(), slot()?).await;
        Ok(())
    };
    refused().await?;
    let first = given();
    assert!(first.is_some());
    tokio::time::sleep(REPEAT_NOTICE / 2).await;
    refused().await?;
    assert_eq!(given(), first, "repeated too soon");

    // A host that accepts but never answers.
    tokio::time::sleep(REPEAT_NOTICE / 2).await;
    let (mut browser, visitor) = duplex(64);
    browser.write_all(b"GET").await?;
    let stuck = pending::<io::Result<DuplexStream>>();
    shared.serve(visitor, stuck, slot()?).await;
    assert!(given() > first);

    // While the plugin stops, a closed endpoint is expected.
    let last = given();
    tokio::time::sleep(REPEAT_NOTICE).await;
    shared.stop.cancel();
    refused().await?;
    assert_eq!(given(), last);
    Ok(())
}
