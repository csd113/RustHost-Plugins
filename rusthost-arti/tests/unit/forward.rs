//! Forwarding between in-memory streams with much smaller buffers than the
//! data, on a clock that jumps ahead whenever everything waits.

use tokio::{io::duplex, time::Instant};

use super::*;

const IDLE: Duration = Duration::from_secs(60);
const LIMITS: Limits = Limits {
    first_byte: IDLE,
    idle: IDLE,
};
const PIPE_BYTES: usize = 1024;

type TestResult = Result<(), Box<dyn std::error::Error>>;

fn data(bytes: usize) -> Vec<u8> {
    (0..=u8::MAX).cycle().take(bytes).collect()
}

#[tokio::test(start_paused = true)]
async fn the_answer_arrives_whole_and_ends_the_connection() -> TestResult {
    let (mut browser, visitor) = duplex(PIPE_BYTES);
    let (site, mut server) = duplex(PIPE_BYTES);
    let task = tokio::spawn(forward(visitor, async { Ok(site) }, LIMITS));
    let (request, answer) = (data(100_000), data(300_000));

    let sent = answer.clone();
    let expected = request.len();
    let server = tokio::spawn(async move {
        let mut received = vec![0; expected];
        server.read_exact(&mut received).await?;
        server.write_all(&sent).await?;
        io::Result::Ok(received)
    });
    browser.write_all(&request).await?;
    let mut received = Vec::new();
    // The browser never closes its side, as with HTTP keep-alive.
    browser.read_to_end(&mut received).await?;

    assert!(received == answer, "the answer was changed or cut");
    assert!(server.await?? == request, "the request was changed or cut");
    task.await??;
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn a_silent_visitor_takes_no_connection_of_the_site() -> TestResult {
    let (_browser, visitor) = duplex(PIPE_BYTES);
    let mut opened = false;
    let open = async {
        opened = true;
        Err::<tokio::io::DuplexStream, _>(io::ErrorKind::ConnectionRefused.into())
    };
    let result = forward(visitor, open, LIMITS).await;
    assert_eq!(
        result.map_err(|error| error.kind()),
        Err(io::ErrorKind::TimedOut)
    );
    assert!(!opened);
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn only_a_connection_without_any_progress_times_out() -> TestResult {
    let (mut browser, visitor) = duplex(PIPE_BYTES);
    let (site, mut server) = duplex(PIPE_BYTES);
    let task = tokio::spawn(forward(visitor, async { Ok(site) }, LIMITS));
    browser.write_all(b"GET").await?;

    // One direction is silent all the time, but the other one is not.
    let mut byte = [0];
    for _ in 0..5 {
        tokio::time::sleep(IDLE.mul_f32(0.9)).await;
        server.write_all(b"x").await?;
        browser.read_exact(&mut byte).await?;
    }
    let quiet = Instant::now();
    let result = task.await?;
    assert_eq!(
        result.map_err(|error| error.kind()),
        Err(io::ErrorKind::TimedOut)
    );
    assert_eq!(quiet.elapsed().as_secs(), IDLE.as_secs());
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn a_slow_visitor_slows_the_site_down() -> TestResult {
    let (mut browser, visitor) = duplex(PIPE_BYTES);
    let (site, mut server) = duplex(PIPE_BYTES);
    let _task = tokio::spawn(forward(visitor, async { Ok(site) }, LIMITS));
    browser.write_all(b"GET").await?;

    let endless = async {
        let mut accepted = 0_usize;
        while let Ok(Ok(count)) = timeout(IDLE / 2, server.write(&[0; 512])).await {
            accepted = accepted.saturating_add(count);
        }
        accepted
    };
    let accepted = endless.await;
    assert!(
        accepted <= BUFFER_BYTES + 2 * PIPE_BYTES,
        "{accepted} bytes were taken from the site without a reader"
    );
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn the_site_learns_that_the_visitor_is_gone() -> TestResult {
    let (mut browser, visitor) = duplex(PIPE_BYTES);
    let (site, mut server) = duplex(PIPE_BYTES);
    let task = tokio::spawn(forward(visitor, async { Ok(site) }, LIMITS));
    browser.write_all(b"GET").await?;
    drop(browser);

    let start = Instant::now();
    let mut received = Vec::new();
    server.read_to_end(&mut received).await?;
    assert_eq!(received, b"GET");
    drop(server);
    task.await??;
    assert!(start.elapsed() < Duration::from_secs(1));
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn a_slow_visitor_who_takes_something_gets_everything() -> TestResult {
    let (mut browser, visitor) = duplex(PIPE_BYTES);
    let (site, mut server) = duplex(BUFFER_BYTES);
    let task = tokio::spawn(forward(visitor, async { Ok(site) }, LIMITS));
    browser.write_all(b"GET").await?;
    let answer = data(2 * BUFFER_BYTES);
    server.read_exact(&mut [0; 3]).await?;
    let sent = answer.clone();
    let server = tokio::spawn(async move { server.write_all(&sent).await });

    // One full buffer takes much longer than the idle time.
    let mut received = Vec::new();
    let mut part = [0; PIPE_BYTES];
    while received.len() < answer.len() {
        tokio::time::sleep(IDLE.mul_f32(0.9)).await;
        browser.read_exact(&mut part).await?;
        received.extend(part);
    }
    assert!(received == answer, "the answer was changed or cut");
    server.await??;
    assert_eq!(browser.read(&mut part).await?, 0);
    task.await??;
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn a_visitor_who_stops_reading_times_out() -> TestResult {
    let (mut browser, visitor) = duplex(PIPE_BYTES);
    let (site, mut server) = duplex(PIPE_BYTES);
    let task = tokio::spawn(forward(visitor, async { Ok(site) }, LIMITS));
    browser.write_all(b"GET").await?;
    server.read_exact(&mut [0; 3]).await?;
    let server = tokio::spawn(async move { server.write_all(&data(100_000)).await });

    browser.read_exact(&mut [0; PIPE_BYTES]).await?;
    let stalled = Instant::now();
    let result = task.await?;
    assert_eq!(
        result.map_err(|error| error.kind()),
        Err(io::ErrorKind::TimedOut)
    );
    assert_eq!(stalled.elapsed().as_secs(), IDLE.as_secs());
    // The site is told, and does not wait for a visitor who is gone.
    assert!(server.await?.is_err());
    Ok(())
}
