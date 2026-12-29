//! Optional, cut-specific navigation data for regular video.
//!
//! All times are relative to the playable file in milliseconds. Clients
//! must treat the whole answer as disposable if it no longer matches the
//! playing file. No action is an instruction to advance or record a watch.

use serde::{Deserialize, Serialize};
use uuid::Uuid;

pub const CUES_VERSION: u16 = 1;
pub const MAX_CUES: usize = 64;
pub const CUE_GUARD_MS: u64 = 800;
pub const MIN_JUMP_MS: u64 = 2_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CueKind {
    Opening,
    Recap,
    Ending,
    Credits,
}

/// An explicit request for a local timing check. A rewind is never a report.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TimingIssue {
    TooEarly,
    TooLate,
    MissedScene,
}

/// Identify a published jump. The server resolves the interval itself.
/// No free text, decoder positions, account or library data are accepted.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CueReport {
    pub session: Uuid,
    pub revision: Uuid,
    pub offer_id: Uuid,
    pub issue: TimingIssue,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlaybackOffer {
    pub id: Uuid,
    pub kind: CueKind,
    /// Inclusive. A confirmed position is required to display the action.
    pub from_ms: u64,
    /// Exclusive. The destination must still be a useful distance ahead.
    pub until_ms: u64,
    pub to_ms: u64,
    /// The destination is just before a protected scene.
    pub scene: bool,
    /// Only a reviewed, independently placed opening may opt into this.
    pub automatic: bool,
    pub theme_id: Option<Uuid>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExtraScene {
    pub id: Uuid,
    pub target_ms: u64,
    pub onset_ms: u64,
    /// Without an end the host cannot offer a separate preview.
    pub end_ms: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlaybackCues {
    pub version: u16,
    pub file_id: Uuid,
    pub session: Option<Uuid>,
    pub revision: Uuid,
    pub duration_ms: u64,
    pub first_credits_ms: Option<u64>,
    /// Authoritative for display only. Its absence means percentage fallback.
    pub finish_at_ms: Option<u64>,
    pub last_position_ms: Option<u64>,
    /// A hint has no location. It can never create a jump.
    pub scene_hint: bool,
    pub offers: Vec<PlaybackOffer>,
    /// Only populated when a viewer explicitly requests the list.
    pub scenes: Vec<ExtraScene>,
}

/// A host can round to whole seconds. On short clips, accepting a full
/// second of drift could allow navigation on a different presentation.
/// The ordinary watch ledger uses the same bound as the desktop controls.
pub fn compatible_duration(expected_ms: u64, reported_ms: u64) -> bool {
    expected_ms != 0
        && expected_ms.abs_diff(reported_ms) <= (expected_ms / 100).min(1_000)
}

impl PlaybackCues {
    /// Check a complete response before exposing any of its actions.
    pub fn valid_for(&self, file: Uuid, session: Option<Uuid>) -> bool {
        let duration = self.duration_ms;
        if self.version != CUES_VERSION
            || self.file_id != file
            || file.is_nil()
            || self.revision.is_nil()
            || self.session != session
            || self.session.is_some_and(|s| s.is_nil())
            || duration == 0
            || self.offers.len() > MAX_CUES
            || self.scenes.len() > MAX_CUES
            || self.first_credits_ms.is_some_and(|t| t >= duration)
            || self.finish_at_ms.is_some_and(|t| t == 0 || t > duration)
            || self.last_position_ms.is_some_and(|t| t > duration)
        {
            return false;
        }
        let mut previous = 0;
        let mut ids = std::collections::HashSet::new();
        for offer in &self.offers {
            if offer.id.is_nil()
                || !ids.insert(offer.id)
                || offer.from_ms < previous
                || offer.from_ms >= offer.until_ms
                || offer.to_ms.saturating_sub(offer.until_ms) < MIN_JUMP_MS
                || offer.to_ms >= duration
                || (offer.scene
                    && !matches!(
                        offer.kind,
                        CueKind::Credits | CueKind::Ending
                    ))
                || (offer.automatic
                    && (offer.kind != CueKind::Opening
                        || offer.theme_id.is_none()))
                || (offer.theme_id.is_some() && offer.kind != CueKind::Opening)
                || offer.theme_id.is_some_and(|id| id.is_nil())
                || (offer.scene
                    && !self.scenes.is_empty()
                    && !self
                        .scenes
                        .iter()
                        .any(|scene| scene.target_ms == offer.to_ms))
            {
                return false;
            }
            previous = offer.to_ms;
        }
        previous = 0;
        for scene in &self.scenes {
            if scene.id.is_nil()
                || !ids.insert(scene.id)
                || scene.target_ms < previous
                || scene.onset_ms.saturating_sub(scene.target_ms) < CUE_GUARD_MS
                || scene.onset_ms >= duration
                || scene
                    .end_ms
                    .is_some_and(|end| end <= scene.onset_ms || end > duration)
                || self
                    .finish_at_ms
                    .zip(scene.end_ms)
                    .is_some_and(|(finish, end)| finish < end)
                || self.offers.iter().any(|o| {
                    o.from_ms < scene.end_ms.unwrap_or(duration)
                        && o.to_ms > scene.onset_ms
                })
            {
                return false;
            }
            previous = scene.end_ms.unwrap_or(duration);
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cut() -> PlaybackCues {
        PlaybackCues {
            version: CUES_VERSION,
            file_id: Uuid::new_v4(),
            session: Some(Uuid::new_v4()),
            revision: Uuid::new_v4(),
            duration_ms: 300_000,
            first_credits_ms: Some(250_000),
            finish_at_ms: Some(298_000),
            last_position_ms: Some(295_000),
            scene_hint: false,
            offers: vec![PlaybackOffer {
                id: Uuid::new_v4(),
                kind: CueKind::Credits,
                from_ms: 250_800,
                until_ms: 293_200,
                to_ms: 295_200,
                scene: true,
                automatic: false,
                theme_id: None,
            }],
            scenes: vec![ExtraScene {
                id: Uuid::new_v4(),
                target_ms: 295_200,
                onset_ms: 296_000,
                end_ms: Some(298_000),
            }],
        }
    }

    #[test]
    fn clocks_allow_at_most_one_percent_and_never_more_than_a_second() {
        assert!(!compatible_duration(0, 0));
        assert!(compatible_duration(5_000, 4_950));
        assert!(!compatible_duration(5_000, 5_051));
        assert!(compatible_duration(7_200_000, 7_201_000));
        assert!(!compatible_duration(7_200_000, 7_198_999));
    }

    #[test]
    fn automatic_openings_require_a_known_theme() {
        let mut cues = cut();
        let o = &mut cues.offers[0];
        o.kind = CueKind::Opening;
        o.scene = false;
        o.automatic = true;
        assert!(!cues.valid_for(cues.file_id, cues.session));
        cues.offers[0].theme_id = Some(Uuid::new_v4());
        assert!(cues.valid_for(cues.file_id, cues.session));
    }

    #[test]
    fn destination_lists_are_optional_but_must_match_if_supplied() {
        let mut cues = cut();
        assert!(cues.valid_for(cues.file_id, cues.session));
        assert!(!cues.valid_for(Uuid::new_v4(), cues.session));
        assert!(!cues.valid_for(cues.file_id, None));
        cues.scenes[0].target_ms -= 1;
        assert!(!cues.valid_for(cues.file_id, cues.session));
        cues.scenes.clear();
        assert!(cues.valid_for(cues.file_id, cues.session));
    }

    #[test]
    fn reject_the_whole_response_before_exposing_a_partial_route() {
        let invalid: [fn(&mut PlaybackCues); 7] = [
            |c| c.finish_at_ms = Some(297_000),
            |c| c.offers[0].automatic = true,
            |c| c.offers[0].until_ms = u64::MAX,
            |c| c.scenes[0].target_ms = 296_000,
            |c| c.scenes[0].id = c.offers[0].id,
            |c| c.scenes[0].end_ms = Some(300_001),
            |c| c.offers.push(c.offers[0].clone()),
        ];
        for change in invalid {
            let mut cues = cut();
            change(&mut cues);
            assert!(!cues.valid_for(cues.file_id, cues.session));
        }
    }
}
