//! Moves bytes between one visitor and the public site.

use std::{convert::Infallible, future::pending, io, time::Duration};

use tokio::{
    io::{AsyncRead, AsyncReadExt as _, AsyncWrite, AsyncWriteExt as _, split},
    sync::Notify,
    time::timeout,
};

const BUFFER_BYTES: usize = 16 * 1024;

/// Forward a visitor's connection to the site that `open` connects to.
///
/// The site is opened once the visitor has sent something: `RustHost` gives a
/// request only a few seconds to arrive and lends each connection one of its
/// own slots, which a silent visitor should not use up. The connection ends
/// when the site has finished, when the visitor is gone, or when no byte has
/// moved in either direction for `idle`.
pub async fn forward<S>(
    mut visitor: impl AsyncRead + AsyncWrite + Unpin,
    open: impl Future<Output = io::Result<S>>,
    idle: Duration,
) -> io::Result<()>
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    let mut first = vec![0; BUFFER_BYTES];
    let count = timeout(idle, visitor.read(&mut first)).await??;
    if count == 0 {
        return Ok(());
    }
    first.truncate(count);
    let site = open.await?;

    let activity = Notify::new();
    let (mut visitor_in, mut visitor_out) = split(visitor);
    let (mut site_in, mut site_out) = split(site);
    let request = async {
        if site_out.write_all(&first).await.is_ok() {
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
    let silence = async { while timeout(idle, activity.notified()).await.is_ok() {} };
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
        activity.notify_one();
        let Some(bytes) = buffer.get(..count).filter(|bytes| !bytes.is_empty()) else {
            return Ok(());
        };
        to.write_all(bytes).await?;
        to.flush().await?;
        activity.notify_one();
    }
}

#[cfg(test)]
#[path = "../tests/unit/forward.rs"]
mod tests;
