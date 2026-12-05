//! One session projection shared by controllers and the owning device runtime.
//! Clock precision is a representation, never a claim about rendered output.
use super::*;

pub const PLAYBACK_SESSION_VERSION: u16 = 1;
pub const NATIVE_OBSERVATION_VERSION: u16 = 1;

/// Monotonic server-process clock. A restart creates another clock_id. Clients
/// measure their own send/receive times around this exchange; network asymmetry
/// and native rendering delay are not hidden in a fabricated accuracy number.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PlaybackClockSample {
    pub clock_id: Uuid,
    pub received_at_us: u64,
    pub sent_at_us: u64,
}

/// A confirmed media timeline, independent of the device/output ownership
/// revision. The current projection anchors native observations at server receipt
/// time, so uncertainty_us is None until output timing is actually calibrated.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PlaybackTimeline {
    pub revision: u64,
    pub clock_id: Uuid,
    pub anchor_time_us: u64,
    pub position_us: u64,
    /// Millionths of normal playback speed; paused is zero.
    pub rate_ppm: u32,
    pub uncertainty_us: Option<u64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum PlaybackTimelineError {
    #[error("clock_epoch_changed")]
    ClockEpochChanged,
    #[error("invalid_timeline")]
    InvalidTimeline,
    #[error("timeline_overflow")]
    Overflow,
}

impl PlaybackTimeline {
    /// Pure timeline math usable by standalone, handoff and future shared-watch
    /// runtimes. It never seeks a player or grants permission to render media.
    pub fn position_at(
        &self,
        clock_id: Uuid,
        time_us: u64,
    ) -> Result<u64, PlaybackTimelineError> {
        if self.clock_id != clock_id {
            return Err(PlaybackTimelineError::ClockEpochChanged);
        }
        if self.revision == 0
            || self.clock_id.is_nil()
            || self.rate_ppm > 4_000_000
        {
            return Err(PlaybackTimelineError::InvalidTimeline);
        }
        let elapsed = time_us
            .checked_sub(self.anchor_time_us)
            .ok_or(PlaybackTimelineError::InvalidTimeline)?;
        let advance =
            u128::from(elapsed) * u128::from(self.rate_ppm) / 1_000_000;
        let position = u128::from(self.position_us) + advance;
        u64::try_from(position).map_err(|_| PlaybackTimelineError::Overflow)
    }
}

/// A rendering output, not room membership or permission to control a timeline.
/// A future shared session may have several separately authorized outputs.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PlaybackOutputBinding {
    pub client_device_id: Uuid,
    pub incarnation: Uuid,
    pub executor_instance_id: Option<Uuid>,
    pub fence: ReceiverFence,
    pub ownership_revision: Option<u64>,
}

/// One account-serialized read of session, output, native observation and active
/// execution authority. Pending intent must not be presented as observed output.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SessionPlaybackProjection {
    pub version: u16,
    pub session: Option<PlaybackSession>,
    pub output: PlaybackOutputBinding,
    pub observation: ReceiverSnapshot,
    pub timeline: Option<PlaybackTimeline>,
    pub blocker: Option<PlaybackBlocker>,
    pub server_clock: PlaybackClockSample,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn anchor(rate_ppm: u32) -> PlaybackTimeline {
        PlaybackTimeline {
            revision: 7,
            clock_id: Uuid::now_v7(),
            anchor_time_us: 1_000_000,
            position_us: 80_000_000,
            rate_ppm,
            uncertainty_us: None,
        }
    }

    #[test]
    fn playback_timeline_projects_running_and_paused_media_without_rounding_to_millis()
     {
        let playing = anchor(1_000_000);
        assert_eq!(
            playing.position_at(playing.clock_id, 1_001_357),
            Ok(80_001_357)
        );
        let paused = anchor(0);
        assert_eq!(
            paused.position_at(paused.clock_id, 9_000_000),
            Ok(80_000_000)
        );
        let corrected = anchor(999_000);
        assert_eq!(
            corrected.position_at(corrected.clock_id, 2_000_000),
            Ok(80_999_000)
        );
    }

    #[test]
    fn playback_timeline_rejects_a_restarted_clock_and_pre_anchor_time() {
        let timeline = anchor(1_000_000);
        assert_eq!(
            timeline.position_at(Uuid::now_v7(), 2_000_000),
            Err(PlaybackTimelineError::ClockEpochChanged)
        );
        assert_eq!(
            timeline.position_at(timeline.clock_id, 999_999),
            Err(PlaybackTimelineError::InvalidTimeline)
        );
    }

    #[test]
    fn playback_timeline_rejects_overflow_and_invalid_rate() {
        let mut timeline = anchor(4_000_000);
        timeline.position_us = u64::MAX;
        assert_eq!(
            timeline.position_at(timeline.clock_id, 2_000_000),
            Err(PlaybackTimelineError::Overflow)
        );
        timeline.rate_ppm = 4_000_001;
        assert_eq!(
            timeline.position_at(timeline.clock_id, 2_000_000),
            Err(PlaybackTimelineError::InvalidTimeline)
        );
    }
}
