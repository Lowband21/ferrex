//! Inbound liveness for desktop control sockets. Each host loop selects a
//! read against outgoing messages and a heartbeat. Those branches cancel
//! the read, so its deadline has to belong to the socket.
use futures_util::{Stream, StreamExt};
use std::time::Duration;
use tokio::time::{Instant, timeout_at};

pub(crate) struct LiveReader<S> {
    stream: S,
    interval: Duration,
    deadline: Instant,
}

impl<S: Stream + Unpin> LiveReader<S> {
    pub(crate) fn new(stream: S, interval: Duration) -> Self {
        Self {
            stream,
            interval,
            deadline: Instant::now() + interval,
        }
    }

    pub(crate) async fn next(&mut self) -> Option<S::Item> {
        let frame =
            timeout_at(self.deadline, self.stream.next()).await.ok()??;
        self.deadline = Instant::now() + self.interval;
        Some(frame)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use futures_util::stream;

    #[tokio::test]
    async fn outgoing_heartbeats_cannot_extend_a_half_open_read() {
        let mut reader = LiveReader::new(
            stream::pending::<()>(),
            Duration::from_millis(120),
        );
        let mut pulse = tokio::time::interval(Duration::from_millis(10));
        let mut sends = 0;
        tokio::time::timeout(Duration::from_secs(2), async {
            loop {
                tokio::select! {
                    _ = pulse.tick() => sends += 1,
                    frame = reader.next() => {
                        assert!(frame.is_none());
                        break;
                    }
                }
            }
        })
        .await
        .expect("outbound traffic kept a dead socket alive");
        assert!(sends > 1);
    }
}
