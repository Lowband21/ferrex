//! Media file bodies: large reads kept one ahead of the send, and a log line
//! per range that reports what was really sent.

use std::{
    io,
    pin::Pin,
    task::{Context, Poll},
    time::{Duration, Instant},
};

use axum::body::Bytes;
use futures_util::{Stream, StreamExt};
use tokio::{io::AsyncRead, sync::mpsc, task::JoinHandle};
use tokio_util::{io::ReaderStream, sync::CancellationToken};
use tracing::info;
use uuid::Uuid;

/// Bytes per file read. Media sits on virtiofs with cache=none (no guest page
/// cache or readahead), where a cold 256 KiB read took 34.4 ms and capped a
/// range near 60 Mbps. The seek dominates, so a larger read carries more per
/// seek.
///
/// A range holds at most three chunks: the one hyper is sending, one read
/// ahead (in flight or waiting in the channel), and the buffer
/// `tokio::fs::File` keeps between reads. Two MiB reads would hold 6 MiB.
const MEDIA_READ_CHUNK_BYTES: usize = 1024 * 1024;

/// Streams `reader` (already positioned and limited to the range) as the body
/// of one media response, logging the range when it opens and closes.
pub(super) fn media_stream_body<R>(
    reader: R,
    shutdown: CancellationToken,
    media_id: Uuid,
    start: u64,
    planned_bytes: u64,
) -> axum::body::Body
where
    R: AsyncRead + Unpin + Send + 'static,
{
    info!(%media_id, range_start = start, planned_bytes,
        chunk_bytes = MEDIA_READ_CHUNK_BYTES, "Media range opened");
    let body = MediaRangeBody::new(
        reader,
        MEDIA_READ_CHUNK_BYTES,
        shutdown.clone(),
        MediaRangeLog::new(media_id, start, planned_bytes),
    );
    // The same shutdown contract as lifecycle::stream_body_with_capacity.
    axum::body::Body::from_stream(body.take_until(shutdown.cancelled_owned()))
}

/// One range's outcome, logged when the body is dropped: finished, failed,
/// cut off by the client or ended by shutdown.
struct MediaRangeLog {
    media_id: Uuid,
    start: u64,
    planned_bytes: u64,
    bytes_sent: u64,
    started: Instant,
    /// Polled with no chunk ready: the send waited on file reads.
    read_wait: Duration,
    /// From handing out a chunk to the next poll: the transport or the
    /// client was not ready for more.
    send_wait: Duration,
    /// Time inside file reads, most of it overlapping the send.
    read_time: Duration,
    slowest_read: Duration,
    waiting_since: Option<Instant>,
    sent_at: Option<Instant>,
}

impl MediaRangeLog {
    fn new(media_id: Uuid, start: u64, planned_bytes: u64) -> Self {
        Self {
            media_id,
            start,
            planned_bytes,
            bytes_sent: 0,
            started: Instant::now(),
            read_wait: Duration::ZERO,
            send_wait: Duration::ZERO,
            read_time: Duration::ZERO,
            slowest_read: Duration::ZERO,
            waiting_since: None,
            sent_at: None,
        }
    }
}

impl Drop for MediaRangeLog {
    fn drop(&mut self) {
        let now = Instant::now();
        // A body dropped mid-wait still owes that wait to one side.
        if let Some(since) = self.waiting_since.take() {
            self.read_wait += now.duration_since(since);
        }
        if let Some(sent) = self.sent_at.take() {
            self.send_wait += now.duration_since(sent);
        }
        let duration = now.duration_since(self.started);
        let secs = duration.as_secs_f64();
        let avg_mbps = if secs > 0.0 {
            round_tenth(self.bytes_sent as f64 * 8.0 / secs / 1e6)
        } else {
            0.0
        };
        info!(media_id = %self.media_id, range_start = self.start,
            planned_bytes = self.planned_bytes, bytes_sent = self.bytes_sent,
            complete = self.bytes_sent == self.planned_bytes,
            duration_ms = millis(duration), avg_mbps,
            read_wait_ms = millis(self.read_wait),
            send_wait_ms = millis(self.send_wait),
            read_ms = millis(self.read_time),
            slowest_read_ms = millis(self.slowest_read),
            "Media range closed");
    }
}

fn millis(duration: Duration) -> f64 {
    round_tenth(duration.as_secs_f64() * 1000.0)
}

fn round_tenth(value: f64) -> f64 {
    (value * 10.0).round() / 10.0
}

struct ReadChunk {
    bytes: Bytes,
    read_time: Duration,
}

/// The reader task feeding one body.
struct ReadAhead {
    chunks: mpsc::Receiver<io::Result<ReadChunk>>,
    task: JoinHandle<()>,
}

impl ReadAhead {
    fn spawn<R>(
        reader: R,
        chunk_bytes: usize,
        shutdown: CancellationToken,
    ) -> Self
    where
        R: AsyncRead + Unpin + Send + 'static,
    {
        // One slot: the next chunk waits ready while hyper sends this one.
        let (tx, chunks) = mpsc::channel(1);
        let task = tokio::spawn(async move {
            // ReaderStream keeps the EOF, short final chunk and error
            // behaviour the body had before read-ahead.
            let mut reads = ReaderStream::with_capacity(reader, chunk_bytes);
            loop {
                let step = async {
                    // Room first, then the read, so a finished chunk never
                    // sits in memory beside a full channel.
                    let permit = tx.reserve().await.ok()?;
                    let started = Instant::now();
                    let read = reads.next().await?;
                    Some((
                        permit,
                        read.map(|bytes| ReadChunk {
                            bytes,
                            read_time: started.elapsed(),
                        }),
                    ))
                };
                let (permit, read) = tokio::select! {
                    biased;
                    _ = shutdown.cancelled() => break,
                    // None: the range is done or the body is gone.
                    step = step => match step {
                        Some(step) => step,
                        None => break,
                    },
                };
                let failed = read.is_err();
                permit.send(read);
                if failed {
                    break;
                }
            }
        });
        Self { chunks, task }
    }
}

impl Drop for ReadAhead {
    fn drop(&mut self) {
        // The body is gone (finished, client disconnected or shutdown): stop
        // now, not after the read in flight. A blocking file read already
        // started still finishes, then releases the file.
        self.task.abort();
    }
}

/// Serves one range from a reader task that keeps the next chunk reading
/// while the current one is sent. It owns the range log, so the log closes
/// when the body does.
struct MediaRangeBody<R> {
    /// Taken by the first poll, so a body that is never polled (HEAD, a
    /// response dropped before sending) reads nothing.
    reader: Option<R>,
    chunk_bytes: usize,
    shutdown: CancellationToken,
    read_ahead: Option<ReadAhead>,
    log: MediaRangeLog,
}

impl<R> MediaRangeBody<R> {
    fn new(
        reader: R,
        chunk_bytes: usize,
        shutdown: CancellationToken,
        log: MediaRangeLog,
    ) -> Self {
        Self {
            reader: Some(reader),
            chunk_bytes,
            shutdown,
            read_ahead: None,
            log,
        }
    }
}

impl<R> Stream for MediaRangeBody<R>
where
    R: AsyncRead + Unpin + Send + 'static,
{
    type Item = io::Result<Bytes>;

    fn poll_next(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
    ) -> Poll<Option<Self::Item>> {
        let this = self.get_mut();
        let now = Instant::now();
        if let Some(sent) = this.log.sent_at.take() {
            this.log.send_wait += now.duration_since(sent);
        }
        let read_ahead = this.read_ahead.get_or_insert_with(|| {
            let reader = this.reader.take().expect("the reader starts once");
            ReadAhead::spawn(reader, this.chunk_bytes, this.shutdown.clone())
        });
        let Poll::Ready(next) = read_ahead.chunks.poll_recv(cx) else {
            // Repeated polls while waiting (the playback guard re-polls on
            // its timer) keep the first instant.
            this.log.waiting_since.get_or_insert(now);
            return Poll::Pending;
        };
        if let Some(since) = this.log.waiting_since.take() {
            this.log.read_wait += since.elapsed();
        }
        match next {
            Some(Ok(chunk)) => {
                this.log.bytes_sent += chunk.bytes.len() as u64;
                this.log.read_time += chunk.read_time;
                this.log.slowest_read =
                    this.log.slowest_read.max(chunk.read_time);
                this.log.sent_at = Some(Instant::now());
                Poll::Ready(Some(Ok(chunk.bytes)))
            }
            Some(Err(err)) => Poll::Ready(Some(Err(err))),
            None => Poll::Ready(None),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::{io::AsyncReadExt, sync::oneshot};

    #[tokio::test]
    async fn read_ahead_body_is_byte_exact_across_chunks_and_a_short_tail() {
        let file: Vec<u8> = (0..64).collect();
        // A range ending mid-file with a 3-byte tail, and one running to EOF
        // in whole chunks.
        for (start, len, sizes) in
            [(5, 27, vec![8, 8, 8, 3]), (40, 24, vec![8, 8, 8])]
        {
            let mut reader = std::io::Cursor::new(file.clone());
            reader.set_position(start);
            let mut body = MediaRangeBody::new(
                AsyncReadExt::take(reader, len),
                8,
                CancellationToken::new(),
                MediaRangeLog::new(Uuid::nil(), start, len),
            );
            let mut sent = Vec::new();
            let mut chunk_sizes = Vec::new();
            while let Some(chunk) = body.next().await {
                let chunk = chunk.unwrap();
                chunk_sizes.push(chunk.len());
                sent.extend_from_slice(&chunk);
            }
            let range = start as usize..(start + len) as usize;
            assert_eq!(sent, file[range], "range {start}+{len}");
            assert_eq!(chunk_sizes, sizes, "range {start}+{len}");
            assert_eq!(body.log.bytes_sent, len);
        }
    }

    /// Reports when the body's reader task lets go of the reader.
    struct Watched<R> {
        reader: R,
        _released: oneshot::Sender<()>,
    }

    impl<R: AsyncRead + Unpin> AsyncRead for Watched<R> {
        fn poll_read(
            mut self: Pin<&mut Self>,
            cx: &mut Context<'_>,
            buf: &mut tokio::io::ReadBuf<'_>,
        ) -> Poll<io::Result<()>> {
            Pin::new(&mut self.reader).poll_read(cx, buf)
        }
    }

    fn watched<R>(reader: R) -> (Watched<R>, oneshot::Receiver<()>) {
        let (tx, rx) = oneshot::channel();
        (
            Watched {
                reader,
                _released: tx,
            },
            rx,
        )
    }

    async fn released(rx: oneshot::Receiver<()>) -> bool {
        tokio::time::timeout(Duration::from_secs(2), rx)
            .await
            .is_ok()
    }

    /// A file read that never completes.
    struct Stalled;

    impl AsyncRead for Stalled {
        fn poll_read(
            self: Pin<&mut Self>,
            _: &mut Context<'_>,
            _: &mut tokio::io::ReadBuf<'_>,
        ) -> Poll<io::Result<()>> {
            Poll::Pending
        }
    }

    async fn drop_after_first_chunk<R>(reader: R)
    where
        R: AsyncRead + Unpin + Send + 'static,
    {
        let (reader, rx) = watched(reader);
        let shutdown = CancellationToken::new();
        let mut body =
            media_stream_body(reader, shutdown, Uuid::nil(), 0, u64::MAX)
                .into_data_stream();
        assert!(body.next().await.unwrap().is_ok());
        drop(body);
        assert!(released(rx).await, "client disconnect kept the reader");
    }

    #[tokio::test]
    async fn dropped_body_stops_its_reader() {
        // Waiting on a read that never ends.
        drop_after_first_chunk(AsyncReadExt::chain(&b"first"[..], Stalled))
            .await;
        // Waiting for room behind a full channel.
        drop_after_first_chunk(tokio::io::repeat(7)).await;
    }

    #[tokio::test]
    async fn shutdown_ends_the_body_and_stops_its_reader() {
        let shutdown = CancellationToken::new();
        let (reader, rx) = watched(Stalled);
        let mut body =
            media_stream_body(reader, shutdown.clone(), Uuid::nil(), 0, 1024)
                .into_data_stream();
        // Start the reader and let it reach the stalled read.
        assert!(futures::poll!(body.next()).is_pending());
        tokio::task::yield_now().await;
        shutdown.cancel();
        let end = tokio::time::timeout(Duration::from_secs(2), body.next())
            .await
            .expect("shutdown left the body waiting");
        assert!(end.is_none());
        // The body is still alive: the reader stopped for shutdown itself.
        assert!(released(rx).await, "shutdown kept the reader");
        drop(body);
    }
}
