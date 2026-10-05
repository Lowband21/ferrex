//! Bounded replay of the existing owner-scoped intelligence SSE route.
//! A closed stream is transport evidence, not a claim that a run succeeded.
use ferrex_core::api::types::intelligence::IntelligenceRunEvent;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

pub const MAX_EVENT_BYTES: usize = 2 * 1024 * 1024;
pub const MAX_EVENTS: usize = 256;

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ReplayEnd {
    StreamClosed,
    TimeLimit,
    EventLimit,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DiscoveryEventReplay {
    pub run_id: Uuid,
    pub events: Vec<IntelligenceRunEvent>,
    pub last_sequence: Option<i32>,
    pub end: ReplayEnd,
}

/// Incremental UTF-8/SSE decoder; partial chunks never become partial events.
pub(crate) struct Decoder {
    pending: Vec<u8>,
    bytes: usize,
    pub replay: DiscoveryEventReplay,
    limit: usize,
}

impl Decoder {
    pub fn new(
        run_id: Uuid,
        after: Option<i32>,
        limit: usize,
    ) -> anyhow::Result<Self> {
        anyhow::ensure!(
            (1..=MAX_EVENTS).contains(&limit),
            "Invalid replay limit"
        );
        Ok(Self {
            pending: Vec::new(),
            bytes: 0,
            limit,
            replay: DiscoveryEventReplay {
                run_id,
                events: vec![],
                last_sequence: after,
                end: ReplayEnd::StreamClosed,
            },
        })
    }

    pub fn push(&mut self, bytes: &[u8]) -> anyhow::Result<bool> {
        self.bytes = self.bytes.saturating_add(bytes.len());
        anyhow::ensure!(
            self.bytes <= MAX_EVENT_BYTES,
            "Event replay exceeds byte limit"
        );
        self.pending.extend_from_slice(bytes);
        loop {
            let boundary = self
                .pending
                .windows(2)
                .position(|w| w == b"\n\n")
                .map(|i| (i, 2))
                .into_iter()
                .chain(
                    self.pending
                        .windows(4)
                        .position(|w| w == b"\r\n\r\n")
                        .map(|i| (i, 4)),
                )
                .min_by_key(|(i, _)| *i);
            let Some((end, separator)) = boundary else {
                return Ok(false);
            };
            let frame = std::str::from_utf8(&self.pending[..end])?;
            let mut data = String::new();
            let mut event_kind = "";
            for line in frame.lines() {
                if let Some(value) = line.strip_prefix("event:") {
                    event_kind = value.trim();
                }
                if let Some(value) = line.strip_prefix("data:") {
                    if !data.is_empty() {
                        data.push('\n');
                    }
                    data.push_str(value.strip_prefix(' ').unwrap_or(value));
                }
            }
            anyhow::ensure!(
                event_kind != "error",
                "Server rejected event replay"
            );
            if !data.is_empty() {
                let event: IntelligenceRunEvent = serde_json::from_str(&data)?;
                anyhow::ensure!(
                    event.run_id == self.replay.run_id,
                    "Event belongs to another run"
                );
                anyhow::ensure!(
                    self.replay
                        .last_sequence
                        .is_none_or(|last| event.sequence > last),
                    "Event sequence is not increasing"
                );
                self.replay.last_sequence = Some(event.sequence);
                self.replay.events.push(event);
            }
            self.pending.drain(..end + separator);
            if self.replay.events.len() == self.limit {
                self.replay.end = ReplayEnd::EventLimit;
                return Ok(true);
            }
        }
    }

    pub fn finish(self) -> anyhow::Result<DiscoveryEventReplay> {
        anyhow::ensure!(
            self.pending.iter().all(u8::is_ascii_whitespace),
            "Event stream ended mid-event"
        );
        Ok(self.replay)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn frame(run: Uuid, sequence: i32) -> Vec<u8> {
        format!("event: tool_call_started\r\ndata: {}\r\n\r\n", serde_json::json!({
            "event_id": Uuid::new_v4(), "run_id": run, "sequence": sequence,
            "event_kind": "tool_call_started", "payload": {"model_dispatch_reservation":{"ordinal":1,"limit":3,"schema":"selection"}}
        })).into_bytes()
    }
    #[test]
    fn split_frames_preserve_dispatch_payload_and_resume_cursor() {
        let run = Uuid::new_v4();
        let wire = frame(run, 8);
        let mut decoder = Decoder::new(run, Some(7), 5).unwrap();
        for byte in wire {
            assert!(!decoder.push(&[byte]).unwrap());
        }
        let replay = decoder.finish().unwrap();
        assert_eq!(replay.last_sequence, Some(8));
        assert_eq!(
            replay.events[0].payload["model_dispatch_reservation"]["ordinal"],
            1
        );
        let mut decoder = Decoder::new(run, Some(8), 5).unwrap();
        assert!(decoder.push(&frame(run, 8)).is_err());
    }
    #[test]
    fn wrong_run_error_and_truncated_stream_never_claim_complete_replay() {
        let run = Uuid::new_v4();
        assert!(
            Decoder::new(run, None, 5)
                .unwrap()
                .push(&frame(Uuid::new_v4(), 1))
                .is_err()
        );
        assert!(
            Decoder::new(run, None, 5)
                .unwrap()
                .push(b"event: error\ndata: {}\n\n")
                .is_err()
        );
        let mut decoder = Decoder::new(run, None, 5).unwrap();
        decoder.push(b"data: {\"run_id\":").unwrap();
        assert!(decoder.finish().is_err());
        let mut decoder = Decoder::new(run, None, 1).unwrap();
        assert!(decoder.push(&frame(run, 1)).unwrap());
        assert_eq!(decoder.replay.end, ReplayEnd::EventLimit);
    }
}
