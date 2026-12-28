//! Viewer-scoped story replays. Times are presentation milliseconds.
//! Each range includes its start and excludes its end. Neither a position
//! nor marking a title watched grants coverage of the preceding frames.
use serde::{Deserialize, Serialize};
use uuid::Uuid;

mod navigation;
pub use navigation::*;
mod context;
pub use context::{StoryContext, StoryDialogue, StoryQuote};
pub mod edit;
pub mod together;

pub const MAX_SPANS_PER_REPORT: usize = 32;
pub const MIN_REPORT_MS: u64 = 100;
pub const MAX_REPORT_MS: u64 = 120_000;
pub const MAX_RANGE_BYTES: u64 = 512 * 1024;
pub const MAX_REEL_BYTES: u64 = 48 * 1024 * 1024;
pub const MAX_REEL_MS: u64 = 90_000;
pub const MAX_REEL_CLIPS: u16 = 12;
pub const MAX_QUERY_BYTES: usize = 512;
pub const MAX_THREAD_CHOICES: usize = 6;
pub const MAX_THREAD_LABEL: usize = 96;
pub const MAX_CALLBACK_CHOICES: usize = 3;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StorySource {
    pub file_id: Uuid,
    /// The local cut alone. Remains fixed when this player changes
    /// enrollment. This is never a grant or a portable fingerprint.
    #[serde(default)]
    pub file_revision: String,
    /// Opaque, bound to the viewer's consent and this version of the file.
    pub revision: String,
    pub enabled: bool,
    /// Full sign-in is required for enrollment, erasure and saved edits.
    /// PIN sessions may use protected replays after a full login opts in.
    #[serde(default)]
    pub can_manage: bool,
    /// Can describe a pause without compiling or allocating a replay.
    #[serde(default)]
    pub pause_context: bool,
    /// Supports deliberate, single-file navigation without enrolling in history.
    #[serde(default)]
    pub tools: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StorySettings {
    /// Turning story history off also deletes earlier coverage.
    pub enabled: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StoryRange {
    pub start_ms: u64,
    pub end_ms: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StoryCoverage {
    pub file_id: Uuid,
    pub revision: String,
    pub spans: Vec<StoryRange>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StoryMode {
    Callback,
    Recap,
    Thread,
    Recent,
    /// One confirmed recap of this film through the current position.
    /// This is never a coverage report, search, or standing preference.
    MovieSoFar,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StoryPreview {
    pub file_id: Uuid,
    pub revision: String,
    pub position_ms: u64,
    pub mode: StoryMode,
    pub query: Option<String>,
    #[serde(default)]
    pub offset: u32,
    /// Preferred dialogue and caption language.
    pub language: Option<String>,
    /// Require a matching program soundtrack for every personal clip.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub audio_language: Option<String>,
    /// Personal request only. Never a change to recorded history.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub include_earlier: bool,
}

impl std::fmt::Debug for StoryPreview {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("StoryPreview")
            .field("mode", &self.mode)
            .finish_non_exhaustive()
    }
}

/// Origin of a played scene. Never a handle for reading the source.
#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct StoryMoment {
    /// Exclusive end of the scene on the replay clock.
    pub until_ms: u64,
    /// Start of the scene on the original clock.
    pub source_ms: u64,
    pub season: Option<u16>,
    pub episode: Option<u16>,
}

impl std::fmt::Debug for StoryMoment {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("StoryMoment").finish_non_exhaustive()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StoryReel {
    pub id: Uuid,
    pub bytes: u64,
    pub duration_ms: u64,
    pub clips: u16,
    /// Optional orientation for personal protected replays only.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub moments: Vec<StoryMoment>,
    pub next_offset: Option<u32>,
}

impl StoryReel {
    pub fn valid_moments(&self) -> bool {
        if self.moments.is_empty() {
            return true;
        }
        let mut previous = 0;
        self.moments.len() == self.clips as usize
            && self.moments.iter().all(|moment| {
                let advances = moment.until_ms > previous;
                previous = moment.until_ms;
                advances
                    && moment.source_ms <= 604_800_000
                    && match (moment.season, moment.episode) {
                        (None, None) => true,
                        (Some(s), Some(e)) => {
                            s <= i16::MAX as u16 && e <= i16::MAX as u16
                        }
                        _ => false,
                    }
            })
            && previous == self.duration_ms
    }
}

/// A hint for the viewer, derived entirely from the already eligible input.
/// Never distinguishes a skipped match from a match that does not exist.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StoryMiss {
    NoCoverage,
    NoDialogue,
    NoRecentLine,
    NoMatch,
    AudioUnavailable,
    NoTextTrack,
    DialogueDisabled,
    SubtitleUnavailable,
    #[serde(other)]
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StoryResult {
    /// Absent when there is no supported, relevant replay.
    pub reel: Option<StoryReel>,
    /// Personal previews only. Omitted for success and by older servers.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<StoryMiss>,
    /// A personal callback can offer a literal search when the evidence
    /// does not identify a setup. No playback is authorized by this list.
    #[serde(
        default,
        deserialize_with = "optional_suggestions",
        skip_serializing_if = "Option::is_none"
    )]
    pub suggestions: Option<StoryThreads>,
}

fn optional_suggestions<'de, D: serde::Deserializer<'de>>(
    de: D,
) -> Result<Option<StoryThreads>, D::Error> {
    // This optional hint can change independently of the reel contract.
    // Keep the authoritative fields strict, even on older players.
    let value = serde_json::Value::deserialize(de)?;
    Ok(serde_json::from_value(value).ok())
}

impl StoryResult {
    /// Future reasons and invalid options still get the normal empty
    /// state. Never let an optional suggestion suppress a playable reel.
    pub fn into_suggestions(self, mode: StoryMode) -> Option<StoryThreads> {
        let choices = self.suggestions?;
        (self.reel.is_none()
            && mode == StoryMode::Callback
            && self.reason == Some(StoryMiss::NoMatch)
            && (1..=MAX_CALLBACK_CHOICES).contains(&choices.phrases.len())
            && choices.valid())
        .then_some(choices)
    }
}

/// Only requested by the signed-in viewer. Do not log these phrases.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StoryThreads {
    pub phrases: Vec<String>,
}

impl StoryThreads {
    pub fn valid(&self) -> bool {
        self.phrases.len() <= MAX_THREAD_CHOICES
            && self.phrases.iter().enumerate().all(|(index, phrase)| {
                !phrase.trim().is_empty()
                    && phrase.len() <= MAX_THREAD_LABEL
                    && !phrase.chars().any(char::is_control)
                    && !self.phrases[..index].contains(phrase)
            })
    }
}

impl std::fmt::Debug for StoryThreads {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("StoryThreads")
            .field("count", &self.phrases.len())
            .finish()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_previews_decode_old_and_future_reasons_without_displaying_server_text()
     {
        for legacy in ["{}", r#"{"reel":null}"#] {
            let result: StoryResult = serde_json::from_str(legacy).unwrap();
            assert!(result.reel.is_none() && result.reason.is_none());
            assert!(result.suggestions.is_none());
        }
        for (reason, expected) in [
            ("no_coverage", StoryMiss::NoCoverage),
            ("no_dialogue", StoryMiss::NoDialogue),
            ("no_recent_line", StoryMiss::NoRecentLine),
            ("no_match", StoryMiss::NoMatch),
            ("audio_unavailable", StoryMiss::AudioUnavailable),
            ("future hint", StoryMiss::Unknown),
        ] {
            let wire = serde_json::json!({"reel":null,"reason":reason});
            let result: StoryResult = serde_json::from_value(wire).unwrap();
            assert_eq!(result.reason, Some(expected));
            assert!(!format!("{result:?}").contains("future hint"));
        }
    }

    #[test]
    fn suggestions_are_bounded_and_debug_output_omits_the_dialogue() {
        let wire = serde_json::json!({
            "reel": null, "reason": "no_match",
            "suggestions": { "phrases": ["quarry", "lighthouse"] }
        });
        let result: StoryResult = serde_json::from_value(wire.clone()).unwrap();
        assert_eq!(serde_json::to_value(&result).unwrap(), wire);
        let mut future = wire;
        future["suggestions"] =
            serde_json::json!({"phrases": [{"key":"other"}]});
        let old: StoryResult = serde_json::from_value(future).unwrap();
        assert!(old.suggestions.is_none());
        assert_eq!(old.reason, Some(StoryMiss::NoMatch));
        assert!(!format!("{result:?}").contains("lighthouse"));
        assert!(result.clone().into_suggestions(StoryMode::Thread).is_none());
        assert!(
            result
                .clone()
                .into_suggestions(StoryMode::Callback)
                .is_some()
        );
        let mut invalid = result.clone();
        invalid.reason = Some(StoryMiss::Unknown);
        assert!(invalid.into_suggestions(StoryMode::Callback).is_none());
        for phrases in
            [vec![], vec!["a".into(), "b".into(), "c".into(), "d".into()]]
        {
            let mut invalid = result.clone();
            invalid.suggestions = Some(StoryThreads { phrases });
            assert!(invalid.into_suggestions(StoryMode::Callback).is_none());
        }
        let suggestions = result.suggestions.unwrap();
        assert!(suggestions.valid());
        for extra in ["quarry", " ", "bad\nchoice", &"海".repeat(33)] {
            let mut copy = suggestions.clone();
            copy.phrases.push(extra.into());
            assert!(!copy.valid());
        }
    }

    #[test]
    fn moments_are_optional_and_must_cover_the_complete_replay_in_order() {
        let mut reel = StoryReel {
            id: Uuid::now_v7(),
            bytes: 1000,
            duration_ms: 7000,
            clips: 2,
            next_offset: None,
            moments: vec![],
        };
        let wire = serde_json::to_value(&reel).unwrap();
        assert!(wire.get("moments").is_none());
        assert!(
            serde_json::from_value::<StoryReel>(wire)
                .unwrap()
                .valid_moments()
        );
        let first = StoryMoment {
            until_ms: 3000,
            source_ms: 45000,
            season: Some(1),
            episode: Some(2),
        };
        reel.moments.push(first);
        assert!(!reel.valid_moments());
        reel.moments.push(StoryMoment {
            until_ms: 7_000,
            ..first
        });
        assert!(reel.valid_moments());
        for invalid in [
            StoryMoment {
                until_ms: 0,
                ..first
            },
            StoryMoment {
                until_ms: 7000,
                ..first
            },
            StoryMoment {
                episode: None,
                ..first
            },
            StoryMoment {
                season: Some(40_000),
                ..first
            },
            StoryMoment {
                source_ms: u64::MAX,
                ..first
            },
        ] {
            reel.moments[0] = invalid;
            assert!(!reel.valid_moments());
        }
    }
}
