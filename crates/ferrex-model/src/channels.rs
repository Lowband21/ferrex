//! Identity retained from an acknowledged channel command through engine delivery.
use crate::MediaID;
#[cfg(feature = "serde")]
use serde::{Deserialize, Serialize};
use uuid::Uuid;

#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
pub struct ChannelPlaybackTicket {
    pub directive_id: Uuid,
    pub channel_id: Uuid,
    pub session_id: Uuid,
    pub occurrence_id: Uuid,
    pub server_generation: u64,
    pub lease_epoch: Option<u64>,
    pub media_id: MediaID,
    pub resume_position_ms: u64,
}

/// Confirmed engine observations only; a requested seek offset is not an observation.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
pub struct ChannelPlaybackObservation {
    pub ticket: ChannelPlaybackTicket,
    pub local_engine_generation: u64,
    pub event_sequence: u64,
    pub position_ms: u64,
    pub duration_ms: Option<u64>,
}
