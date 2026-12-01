//! Prototype boundary: callers receive IO, never an unrestricted QUIC sender.
//! This is deliberately test-only until migration and failure evidence justify
//! enabling assisted transport in the product.
use anyhow::{Context as _, Result, bail};
use iroh::endpoint::{Connection, PathId, RecvStream, SendStream};
use noq::StreamAffinity;
use std::{
    future::Future,
    io,
    pin::Pin,
    task::{Context, Poll},
    time::Duration,
};
use tokio::{
    io::{AsyncRead, AsyncWrite, ReadBuf},
    time::{Instant, Sleep},
};
use tokio_util::sync::{CancellationToken, WaitForCancellationFutureOwned};

pub const STALL: Duration = Duration::from_secs(6);

pub async fn direct_path(
    connection: &Connection,
    cancel: &CancellationToken,
) -> Result<PathId> {
    let mut paths = connection.paths_stream();
    tokio::select! { biased;
        _ = cancel.cancelled() => bail!("cancelled"),
        result = tokio::time::timeout(super::lab::WAIT, paths.wait_any(|p| p.is_ip() && p.is_selected())) =>
            Ok(result.context("direct path unavailable")?.context("connection closed")?.id()),
    }
}

pub async fn open(
    connection: &Connection,
    cancel: &CancellationToken,
) -> Result<DirectIo> {
    let path = direct_path(connection, cancel).await?;
    let (send, recv) = tokio::select! { biased;
        _ = cancel.cancelled() => bail!("cancelled"),
        stream = tokio::time::timeout(STALL, connection.open_bi()) => stream??,
    };
    DirectIo::pin(send, recv, path, cancel)
}
pub async fn accept(
    connection: &Connection,
    cancel: &CancellationToken,
) -> Result<DirectIo> {
    // Wait before accepting: dropping an unpinned SendStream can queue a FIN.
    let path = direct_path(connection, cancel).await?;
    let (send, recv) = tokio::select! { biased;
        _ = cancel.cancelled() => bail!("cancelled"),
        stream = tokio::time::timeout(STALL, connection.accept_bi()) => stream??,
    };
    DirectIo::pin(send, recv, path, cancel)
}

pub struct DirectIo {
    send: SendStream,
    recv: RecvStream,
    cancel: Pin<Box<WaitForCancellationFutureOwned>>,
    deadline: Pin<Box<Sleep>>,
    failed: bool,
}
impl DirectIo {
    fn pin(
        send: SendStream,
        recv: RecvStream,
        path: PathId,
        cancel: &CancellationToken,
    ) -> Result<Self> {
        // No write, finish, clone or handoff is allowed before this call. The
        // affinity remains on queued and retransmitted data after IO is dropped.
        send.set_affinity(StreamAffinity::Sticky(path))?;
        Ok(Self {
            send,
            recv,
            cancel: Box::pin(cancel.clone().cancelled_owned()),
            deadline: Box::pin(tokio::time::sleep(STALL)),
            failed: false,
        })
    }
    fn ready(&mut self, cx: &mut Context<'_>) -> io::Result<()> {
        if self.failed
            || self.cancel.as_mut().poll(cx).is_ready()
            || self.deadline.as_mut().poll(cx).is_ready()
        {
            self.failed = true;
            let _ = self.send.reset(1u32.into());
            let _ = self.recv.stop(1u32.into());
            return Err(io::Error::new(
                io::ErrorKind::TimedOut,
                "direct stream cancelled or stalled",
            ));
        }
        Ok(())
    }
    fn progress(&mut self) {
        self.deadline.as_mut().reset(Instant::now() + STALL);
    }
}
impl AsyncRead for DirectIo {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        self.ready(cx)?;
        let before = buf.filled().len();
        let result = Pin::new(&mut self.recv).poll_read(cx, buf);
        if buf.filled().len() > before {
            self.progress();
        }
        result
    }
}
impl AsyncWrite for DirectIo {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        self.ready(cx)?;
        let result = AsyncWrite::poll_write(Pin::new(&mut self.send), cx, buf);
        if matches!(result, Poll::Ready(Ok(n)) if n > 0) {
            self.progress();
        }
        result
    }
    fn poll_flush(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
    ) -> Poll<io::Result<()>> {
        self.ready(cx)?;
        Pin::new(&mut self.send).poll_flush(cx)
    }
    fn poll_shutdown(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
    ) -> Poll<io::Result<()>> {
        self.ready(cx)?;
        Pin::new(&mut self.send).poll_shutdown(cx)
    }
}
impl Drop for DirectIo {
    fn drop(&mut self) {
        let _ = self.send.reset(1u32.into());
        let _ = self.recv.stop(1u32.into());
    }
}
