//! Moves bytes between one visitor and the public site.

use std::{convert::Infallible, future::pending, io, time::Duration};

use tokio::{
    io::{AsyncRead, AsyncReadExt as _, AsyncWrite, AsyncWriteExt as _, split},
    sync::Notify,
    time::timeout,
};

const BUFFER_BYTES: usize = 16 * 1024;

/// How long a connection may do nothing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Limits {
    first_byte: Duration,
    idle: Duration,
}

impl Limits {
    /// Waiting for the first byte is idle time too, so `idle` limits it as well.
    pub fn new(first_byte: Duration, idle: Duration) -> Self {
        Self {
            first_byte: first_byte.min(idle),
            idle,
        }
    }
}

/// Forward a visitor's connection to the site that `open` connects to.
///
/// The site is opened once the visitor has sent something: `RustHost` gives a
/// request only a few seconds to arrive and lends each connection one of its
/// own slots, which a silent visitor should not use up. The connection ends
/// when the site has finished, when the visitor is gone, or at one of the
/// `limits`: when the visitor sends nothing at first, or when no byte has moved
/// in either direction for the idle time.
pub async fn forward<S>(
    mut visitor: impl AsyncRead + AsyncWrite + Unpin,
    open: impl Future<Output = io::Result<S>>,
    limits: Limits,
) -> io::Result<()>
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    let mut first = vec![0; BUFFER_BYTES];
    let count = timeout(limits.first_byte, visitor.read(&mut first)).await??;
    if count == 0 {
        return Ok(());
    }
    first.truncate(count);
    let site = open.await?;

    let activity = Notify::new();
    let (mut visitor_in, mut visitor_out) = split(visitor);
    let (mut site_in, mut site_out) = split(site);
    let request = async {
        if send(&first, &mut site_out, &activity).await.is_ok() {
            // Also reached if the site stops reading before it has answered.
            let _ = copy(&mut visitor_in, &mut site_out, &activity).await;
        }
        // The site still gets to finish its answer.
        let _ = site_out.shutdown().await;
        pending::<Infallible>().await
    };
    let answer = async {
        copy(&mut site_in, &mut visitor_out, &activity).await?;
        visitor_out.shutdown().await
    };
    let silence = async { while timeout(limits.idle, activity.notified()).await.is_ok() {} };
    tokio::select! {
        result = answer => result,
        never = request => match never {},
        () = silence => Err(io::ErrorKind::TimedOut.into()),
    }
}

/// Copy until `from` ends. Nothing is read before the last bytes were taken,
/// so a slow side slows the other one down instead of filling memory.
async fn copy(
    from: &mut (impl AsyncRead + Unpin),
    to: &mut (impl AsyncWrite + Unpin),
    activity: &Notify,
) -> io::Result<()> {
    let mut buffer = vec![0; BUFFER_BYTES];
    loop {
        let count = from.read(&mut buffer).await?;
        let Some(bytes) = buffer.get(..count).filter(|bytes| !bytes.is_empty()) else {
            return Ok(());
        };
        activity.notify_one();
        send(bytes, to, activity).await?;
    }
}

/// Write all `bytes`. Each part that `to` takes is activity: a slow visitor can
/// need longer than the idle time for all of them.
async fn send(
    mut bytes: &[u8],
    to: &mut (impl AsyncWrite + Unpin),
    activity: &Notify,
) -> io::Result<()> {
    while !bytes.is_empty() {
        let count = to.write(bytes).await?;
        if count == 0 {
            return Err(io::ErrorKind::WriteZero.into());
        }
        activity.notify_one();
        bytes = bytes.get(count..).unwrap_or_default();
    }
    to.flush().await?;
    // A Tor stream passes on the end of what it took only now.
    activity.notify_one();
    Ok(())
}

#[cfg(test)]
#[path = "../tests/unit/forward.rs"]
mod tests;
