//! Deliberate player controls. No subtitle text, server paths, account IDs or
//! durable media grants are part of the navigation contract.
use super::StoryReel;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

pub const MAX_EXCHANGE_MS: u64 = 30_000;
pub const MAX_PLACE_MARKS: usize = 480;
pub const MAX_STILL_BYTES: usize = 512 * 1024;
pub const MAX_PLACE_MS: u64 = 7 * 24 * 60 * 60 * 1_000;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StoryExchange {
    pub file_id: Uuid,
    pub revision: String,
    /// Never reach back through a seek, playback interruption or file change.
    pub from_ms: u64,
    pub position_ms: u64,
    pub language: Option<String>,
    pub audio_language: Option<String>,
}

impl StoryExchange {
    pub fn valid(&self) -> bool {
        !self.file_id.is_nil()
            && !self.revision.is_empty()
            && self.position_ms <= MAX_PLACE_MS
            && (1..=MAX_EXCHANGE_MS)
                .contains(&self.position_ms.saturating_sub(self.from_ms))
    }

    pub fn accepts(&self, reel: &StoryReel) -> bool {
        let [moment] = reel.moments.as_slice() else {
            return false;
        };
        self.valid()
            && reel.clips == 1
            && reel.next_offset.is_none()
            && moment.source_ms >= self.from_ms
            && reel.valid_moments()
            && moment
                .source_ms
                .checked_add(reel.duration_ms)
                .is_some_and(|end| end <= self.position_ms)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StoryPlacesRequest {
    pub file_id: Uuid,
    /// Exclusive limit. An absent limit permits browsing the whole file.
    pub limit_ms: Option<u64>,
    pub language: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StoryMarkKind {
    Chapter,
    Dialogue,
    Interval,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct StoryMark {
    pub start_ms: u64,
    pub still_ms: u64,
    pub kind: StoryMarkKind,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StoryPlaces {
    pub file_id: Uuid,
    pub file_revision: String,
    pub duration_ms: u64,
    pub marks: Vec<StoryMark>,
}

impl StoryPlaces {
    pub fn valid_for(&self, request: &StoryPlacesRequest) -> bool {
        let end = request
            .limit_ms
            .unwrap_or(self.duration_ms)
            .min(self.duration_ms);
        self.file_id == request.file_id
            && !self.file_id.is_nil()
            && !self.file_revision.is_empty()
            && self.file_revision.len() <= 128
            && (1..=MAX_PLACE_MS).contains(&self.duration_ms)
            && self.marks.len() <= MAX_PLACE_MARKS
            && self.marks.first().is_some_and(|m| m.start_ms == 0)
            && self
                .marks
                .iter()
                .all(|m| m.start_ms <= m.still_ms && m.still_ms < end)
            && self.marks.windows(2).all(|w| w[0].still_ms < w[1].start_ms)
    }

    pub fn point(&self, index: usize, still: bool) -> Option<StoryPoint> {
        let mark = self.marks.get(index)?;
        Some(StoryPoint {
            file_id: self.file_id,
            file_revision: self.file_revision.clone(),
            position_ms: if still { mark.still_ms } else { mark.start_ms },
        })
    }
}

/// Bound to an available edition. No viewing or enrollment is implied.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StoryPoint {
    pub file_id: Uuid,
    pub file_revision: String,
    pub position_ms: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StoryInput {
    pub file_id: Uuid,
    /// Bound to the current opt-in, unlike a picture request.
    pub revision: String,
    pub position_ms: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StoryAnchor {
    pub anchor: Option<StoryPoint>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn story_places_require_non_overlapping_entrances_within_the_limit() {
        let file_id = Uuid::from_u128(3);
        let req = StoryPlacesRequest {
            file_id,
            limit_ms: Some(5000),
            language: None,
        };
        let mut map = StoryPlaces {
            file_id,
            file_revision: "cut".into(),
            duration_ms: 8000,
            marks: vec![
                StoryMark {
                    start_ms: 0,
                    still_ms: 1000,
                    kind: StoryMarkKind::Chapter,
                },
                StoryMark {
                    start_ms: 2000,
                    still_ms: 4999,
                    kind: StoryMarkKind::Interval,
                },
            ],
        };
        assert!(map.valid_for(&req));
        map.marks[1].still_ms = 5000;
        assert!(!map.valid_for(&req));
        map.marks[1].still_ms = 4999;
        map.marks[1].start_ms = 1000;
        assert!(!map.valid_for(&req));
        map.marks.clear();
        assert!(!map.valid_for(&req));
    }
}
