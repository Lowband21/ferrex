//! Explanations on pause are a snapshot, never an authorization or a ticket.
//! Keep dialogue out of diagnostics even when a server returns malformed data.
use super::{MAX_CALLBACK_CHOICES, StoryMiss, StoryPreview, StoryThreads};
use serde::{Deserialize, Serialize};
use std::fmt;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StoryDialogue {
    NoCoverage,
    Available,
    NoTrack,
    Unsupported,
    Disabled,
    Restricted,
    NoLines,
    Unavailable,
    #[serde(other)]
    Unknown,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StoryQuote {
    pub source_ms: u64,
    pub season: Option<u16>,
    pub episode: Option<u16>,
    pub text: String,
}

impl fmt::Debug for StoryQuote {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("StoryQuote").finish_non_exhaustive()
    }
}

fn episode_key(
    season: Option<u16>,
    episode: Option<u16>,
) -> Option<(u16, u16)> {
    season.zip(episode)
}

fn valid_numbers(season: Option<u16>, episode: Option<u16>) -> bool {
    matches!((season, episode), (None, None))
        || season
            .zip(episode)
            .is_some_and(|(s, e)| s <= i16::MAX as u16 && e <= i16::MAX as u16)
}

fn printable(s: &str) -> bool {
    !s.trim().is_empty() && !s.chars().any(|c| {
        c.is_control()
            || matches!(c, '\u{2028}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
    })
}

impl StoryQuote {
    fn valid(&self) -> bool {
        valid_numbers(self.season, self.episode)
            && self.source_ms <= 604_800_000
            && self.text.len() <= 384
            && self.text.chars().count() <= 120
            && printable(&self.text)
    }
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StoryContext {
    pub season: Option<u16>,
    pub episode: Option<u16>,
    pub dialogue: StoryDialogue,
    pub line: Option<StoryQuote>,
    pub earlier: Option<StoryQuote>,
    pub authored: bool,
    /// Null means this action found a candidate. Manual requests recheck it.
    pub callback: Option<StoryMiss>,
    pub recap: Option<StoryMiss>,
    pub thread: Option<StoryMiss>,
    pub can_search: bool,
    /// A temporary failure to read earlier material is not a negative match.
    /// Keep the current track's diagnosis so it can still explain this line.
    #[serde(default)]
    pub earlier_unavailable: bool,
    pub suggestions: Option<StoryThreads>,
    pub threads: StoryThreads,
    /// Zero-based index into threads.phrases. Only a verified, earlier
    /// quote may be offered automatically. Absence leaves manual search
    /// and all explicit playback choices available.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pause_thread: Option<u8>,
    /// Zero when the playhead isn't next to a stretch of continuous viewing.
    pub recent_ms: u64,
    pub can_include_earlier: bool,
    /// An incompletely recorded movie may offer one explicitly confirmed recap.
    #[serde(default)]
    pub can_recap_movie: bool,
    pub includes_earlier: bool,
}

impl fmt::Debug for StoryContext {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("StoryContext").finish_non_exhaustive()
    }
}

impl StoryContext {
    pub fn valid_for(&self, request: &StoryPreview) -> bool {
        let current = episode_key(self.season, self.episode);
        let known = |quote: &StoryQuote| {
            quote.valid()
                && episode_key(quote.season, quote.episode) == current
                && quote.source_ms < request.position_ms
        };
        let safe_labels = |value: &StoryThreads| {
            value.valid() && value.phrases.iter().all(|p| printable(p))
        };
        valid_numbers(self.season, self.episode)
            && (self.recent_ms == 0
                || ((1_000..=12_000).contains(&self.recent_ms)
                    && self.recent_ms <= request.position_ms))
            && (!self.can_include_earlier
                || current.is_some_and(|(s, e)| s > 0 && e > 0))
            && (!self.can_recap_movie
                || (current.is_none() && request.position_ms >= 1_000))
            && (!self.includes_earlier
                || request.include_earlier && self.can_include_earlier)
            && self.line.as_ref().is_none_or(known)
            && self.earlier.as_ref().is_none_or(|quote| {
                self.callback.is_none()
                    && quote.valid()
                    && (known(quote)
                        || current
                            .zip(episode_key(quote.season, quote.episode))
                            .is_some_and(|(here, origin)| origin < here))
            })
            && (!self.authored || self.callback.is_none())
            && safe_labels(&self.threads)
            && self.suggestions.as_ref().is_none_or(|value| {
                self.callback == Some(StoryMiss::NoMatch)
                    && (1..=MAX_CALLBACK_CHOICES).contains(&value.phrases.len())
                    && safe_labels(value)
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::types::story::StoryMode;
    use uuid::Uuid;

    #[test]
    fn validate_pause_before_display_and_do_not_log_the_lines() {
        let request = StoryPreview {
            file_id: Uuid::nil(),
            position_ms: 7_000,
            mode: StoryMode::Callback,
            include_earlier: false,
            revision: "x".into(),
            audio_language: None,
            language: None,
            query: None,
            offset: 0,
        };
        let quote = StoryQuote {
            source_ms: 6000,
            season: Some(1),
            episode: Some(3),
            text: "Find the hidden letter".to_owned(),
        };
        let mut context = StoryContext {
            season: Some(1),
            episode: Some(3),
            dialogue: StoryDialogue::Available,
            line: Some(quote.clone()),
            earlier: None,
            callback: None,
            recap: None,
            thread: Some(StoryMiss::NoMatch),
            authored: false,
            can_search: true,
            earlier_unavailable: false,
            suggestions: None,
            threads: StoryThreads { phrases: vec![] },
            pause_thread: None,
            recent_ms: 6_000,
            can_include_earlier: true,
            can_recap_movie: false,
            includes_earlier: false,
        };
        assert!(context.valid_for(&request));
        assert!(!format!("{context:?} {quote:?}").contains("letter"));
        let json = serde_json::to_value(&request).unwrap();
        assert!(json.get("include_earlier").is_none());
        assert_eq!(
            serde_json::from_value::<StoryPreview>(json).unwrap(),
            request
        );
        context.includes_earlier = true;
        assert!(!context.valid_for(&request));
        context.includes_earlier = false;
        context.earlier = Some(StoryQuote {
            source_ms: 45_000,
            episode: Some(1),
            ..quote.clone()
        });
        assert!(context.valid_for(&request));
        context.earlier.as_mut().unwrap().episode = Some(4);
        assert!(!context.valid_for(&request));
        context.earlier = None;
        context.line.as_mut().unwrap().source_ms = 7_000;
        assert!(!context.valid_for(&request));
        context.line = Some(StoryQuote {
            text: "one\u{202e}two".into(),
            ..quote
        });
        assert!(!context.valid_for(&request));
        context.line = None;
        context.recent_ms = 8_000;
        assert!(!context.valid_for(&request));
    }
}
