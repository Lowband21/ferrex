//! The pause card is a shortcut to the ordinary Story actions. A context
//! may explain why an action would be empty. It never grants a replay.
use super::{Action, Controls};
use ferrex_core::api::types::story::{StoryContext, StoryDialogue, StoryMiss};
use std::time::{Duration, Instant};
use uuid::Uuid;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum OnPause {
    Open,
    Callback,
    Recent,
    Recap,
    Earlier,
    Movie,
    Follow,
    Hide,
    Dismiss,
}

#[derive(Default)]
pub struct Pause {
    pub supported: bool,
    pub hidden: bool,
    pub dismissed: bool,
    pub token: Option<Uuid>,
    pub shown_at: Option<Instant>,
    pub context: Option<Box<StoryContext>>,
    pub loading: bool,
    pub failed: bool,
    pub report_failed: bool,
    pub include_earlier: bool,
    pub confirm_earlier: bool,
    pub movie_position: Option<u64>,
    pub confirm_movie: Option<u64>,
    pub recap_after_confirm: bool,
}

impl std::fmt::Debug for Pause {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Pause")
            .field("loading", &self.loading)
            .finish_non_exhaustive()
    }
}

const NEED_HISTORY: &str =
    "Watch a few seconds with Story on. Skipping ahead doesn’t count.";
const NEED_LINE: &str =
    "Pause within 15 seconds of a spoken line, after it finishes.";
const NEED_RECENT: &str =
    "Play a few seconds here without seeking, then pause to hear them again.";
const NEED_THREAD: &str = "A name or phrase needs to recur in separate scenes. You can also type one.";
const NEED_RECAP: &str =
    "No complete scene to recap yet. Watch a little longer without skipping.";
const CHECK_AGAIN: &str =
    "Couldn’t check this moment. Try an action or check again.";
const NO_SUBTITLES: &str =
    "No embedded subtitles here. Replay and recaps still work.";
const UNREADABLE: &str =
    "No readable text subtitles here. Try a version with text subtitles.";
const NO_LINES: &str =
    "No subtitle lines in the parts you watched. Try after a line of dialogue.";
const OFF: &str =
    "Subtitle reading is off on this server. Replay and recaps still work.";
const RESTRICTED: &str =
    "Story can’t use these subtitles. Try a different text track.";
const RECORDING: &str = "Couldn’t save the last few seconds. Check your connection and play a little more.";

pub(super) fn replay_label(ms: u64) -> String {
    match (ms + 500) / 1_000 {
        1 => "Replay last second".to_owned(),
        n => format!("Replay last {n} seconds"),
    }
}

impl Pause {
    /// Keep the device preference and the explicit scope for this visit.
    pub fn clear_moment(&mut self) {
        self.token = None;
        self.dismissed = false;
        self.context = None;
        self.shown_at = None;
        self.movie_position = None;
        self.confirm_movie = None;
        self.loading = false;
        self.failed = false;
    }

    pub fn visible(&self, controls: bool) -> bool {
        self.supported
            && !self.hidden
            && !self.dismissed
            && self.token.is_some()
            && self.shown_at.is_some_and(|t| {
                controls || t.elapsed() < Duration::from_secs(12)
            })
    }

    pub fn offer_earlier(&self) -> bool {
        self.include_earlier
            || self.context.as_ref().is_some_and(|c| c.can_include_earlier)
    }

    pub fn offer_movie(&self) -> bool {
        self.movie_position.is_some()
            && self.context.as_ref().is_some_and(|c| c.can_recap_movie)
    }

    pub fn has_choices(&self) -> bool {
        self.context
            .as_ref()
            .is_some_and(|c| c.suggestions.is_some())
    }

    /// Without a current exchange, a recurring phrase can stand on its
    /// own. Never imply it connects to what is on screen.
    pub fn recurring_phrase(&self) -> Option<&str> {
        let c = self.context.as_deref()?;
        if !c.can_search
            || c.line.is_some()
            || c.earlier.is_some()
            || c.authored
            || c.suggestions.is_some()
            || c.callback.is_none()
        {
            return None;
        }
        c.threads.phrases.first().map(String::as_str)
    }

    /// With a current exchange, require a server-supplied alternative
    /// or words that appear together in one of its lines.
    pub fn follow_phrase(&self) -> Option<&str> {
        let context = self.context.as_deref()?;
        if !context.can_search {
            return None;
        }
        if let Some(choices) = &context.suggestions {
            return choices.phrases.first().map(String::as_str);
        }
        if let Some(term) = self.recurring_phrase() {
            return Some(term);
        }
        if context.threads.phrases.is_empty() {
            return None;
        }
        let words = |text: &str| {
            let mut result = String::from(" ");
            for word in text
                .split(|c: char| !c.is_alphanumeric())
                .filter(|w| !w.is_empty())
            {
                result.push_str(&word.to_lowercase());
                result.push(' ');
            }
            result
        };
        let earlier = context.earlier.as_ref().map(|quote| words(&quote.text));
        let line = context.line.as_ref().map(|quote| words(&quote.text));
        context
            .threads
            .phrases
            .iter()
            .find(|phrase| {
                let needle = words(phrase);
                needle.len() > 1
                    && [earlier.as_ref(), line.as_ref()]
                        .into_iter()
                        .flatten()
                        .any(|source| source.contains(&needle))
            })
            .map(String::as_str)
    }

    pub fn needs_retry(&self) -> bool {
        self.failed
            || self.context.as_ref().is_some_and(|c| {
                c.dialogue == StoryDialogue::Unavailable
                    || c.earlier_unavailable
            })
    }

    pub fn guidance(&self) -> &'static str {
        self.guidance_for(true)
    }

    fn guidance_for(&self, can_type: bool) -> &'static str {
        if self.report_failed {
            return RECORDING;
        }
        if self.loading {
            return if self.include_earlier {
                "Checking earlier episodes…"
            } else {
                "Checking what you can replay here…"
            };
        }
        if self.context.as_ref().is_some_and(|c| c.earlier_unavailable) {
            return "Some earlier scenes didn’t load. Choose Check again to look for them.";
        }
        if self.needs_retry() {
            return CHECK_AGAIN;
        }
        if let Some(c) = &self.context {
            if self.include_earlier {
                return if c.includes_earlier {
                    "Earlier episodes included for this visit only. Your watch history is unchanged."
                } else {
                    "No extra scenes were available. Story is using what you watched here."
                };
            }
            if c.authored || c.earlier.is_some() {
                return "A scene you’ve seen connects to this moment. Choose Show me why to revisit it.";
            }
            if c.recap == Some(StoryMiss::NoCoverage) {
                return if self.offer_movie() {
                    "Already seen the start? Confirm it for a one-time recap, or play a few seconds here."
                } else if c.can_include_earlier {
                    "Already know this series? Include earlier episodes, or watch a few seconds here."
                } else {
                    NEED_HISTORY
                };
            }
            if c.dialogue == StoryDialogue::NoCoverage && c.recap.is_none() {
                return if c.can_search && can_type {
                    "Catch up from earlier episodes or type a name to find scenes you’ve seen."
                } else {
                    "Catch up from earlier episodes. Play a few seconds here to replay this episode."
                };
            }
            if c.line.is_none()
                && c.can_search
                && matches!(
                    c.dialogue,
                    StoryDialogue::NoTrack
                        | StoryDialogue::Unsupported
                        | StoryDialogue::Restricted
                )
            {
                return if can_type {
                    "No usable text subtitles here. You can still type a name to search earlier scenes."
                } else if !c.threads.phrases.is_empty() {
                    "No usable text subtitles here. Browse story threads from earlier scenes."
                } else {
                    "No usable text subtitles here. Recaps can still use earlier scenes."
                };
            }
            if c.line.is_none()
                && let Some(why) = dialogue_reason(c.dialogue)
            {
                return why;
            }
            if c.can_search && c.callback.is_some() && !self.has_choices() {
                if !can_type {
                    return if c.threads.phrases.is_empty() {
                        "No earlier match for this line. Try after a familiar name comes up again."
                    } else {
                        "No earlier match for this line. Browse story threads from earlier scenes."
                    };
                }
                return if c.line.is_none() {
                    "Type a name or pause just after a line of dialogue to find earlier scenes."
                } else {
                    "No earlier match for this line. Replay the moment or type a name to follow."
                };
            }
        }
        "Replay scenes you’ve watched, then return here."
    }
}

fn dialogue_reason(dialogue: StoryDialogue) -> Option<&'static str> {
    match dialogue {
        StoryDialogue::NoTrack => Some(NO_SUBTITLES),
        StoryDialogue::Unsupported => Some(UNREADABLE),
        StoryDialogue::Disabled => Some(OFF),
        StoryDialogue::Restricted => Some(RESTRICTED),
        StoryDialogue::NoLines => Some(NO_LINES),
        StoryDialogue::NoCoverage => Some(NEED_HISTORY),
        StoryDialogue::Available => Some(
            "No recent spoken line. Pause after a character finishes speaking.",
        ),
        _ => None,
    }
}

impl Controls {
    pub fn couch_description(&self) -> &'static str {
        if self.main_panel() {
            self.pause.guidance_for(false)
        } else {
            self.description()
        }
    }

    pub fn couch_disabled_reason(
        &self,
        action: &Action,
    ) -> Option<&'static str> {
        self.disabled_reason_for(action, false)
    }

    pub fn main_panel(&self) -> bool {
        self.enabled
            && !self.shared
            && !self.unverified
            && self.replay.is_none()
            && !self.edits.open
            && !self.confirm_erase
            && !self.pause.confirm_earlier
            && self.pause.confirm_movie.is_none()
            && self.threads.is_empty()
    }

    /// An unknown reply, timeout or a failed read isn't proof of absence.
    /// Leave manual controls usable. Typed search is independent of whether
    /// the line at this position suggests an automatic thread.
    pub fn disabled_reason(&self, action: &Action) -> Option<&'static str> {
        self.disabled_reason_for(action, true)
    }

    fn disabled_reason_for(
        &self,
        action: &Action,
        can_type: bool,
    ) -> Option<&'static str> {
        if self.busy && *action != Action::Back {
            return Some("Preparing Story. Choose Back to cancel.");
        }
        if !self.main_panel() || self.pause.report_failed {
            return None;
        }
        let context = self.pause.context.as_ref()?;
        let no_dialogue = || match context.dialogue {
            StoryDialogue::NoTrack => {
                "This needs text subtitles. Separate subtitle files need to be indexed on the server."
            }
            StoryDialogue::Unsupported => {
                "Story needs timed text. Picture subtitles can’t supply searchable lines."
            }
            StoryDialogue::Disabled => {
                "Ask your server admin to enable subtitle reading for Story."
            }
            _ => dialogue_reason(context.dialogue).unwrap_or(NO_LINES),
        };
        let miss = |reason| match reason {
            StoryMiss::NoCoverage => Some(NEED_HISTORY),
            StoryMiss::NoDialogue => Some(no_dialogue()),
            StoryMiss::NoRecentLine
                if matches!(
                    context.dialogue,
                    StoryDialogue::NoTrack
                        | StoryDialogue::Unsupported
                        | StoryDialogue::Restricted
                        | StoryDialogue::Disabled
                        | StoryDialogue::NoCoverage
                        | StoryDialogue::NoLines
                ) =>
            {
                Some(no_dialogue())
            }
            StoryMiss::NoRecentLine => Some(NEED_LINE),
            StoryMiss::NoMatch if *action == Action::Recap => Some(NEED_RECAP),
            StoryMiss::NoMatch if *action == Action::Thread && can_type => {
                Some(
                    "No earlier match for this line. Type a name or phrase to look for instead.",
                )
            }
            StoryMiss::NoMatch => Some(
                "No earlier match for this line. Try just after a familiar name or phrase.",
            ),
            StoryMiss::Unknown => None,
        };
        match action {
            Action::Recent if context.recent_ms == 0 => Some(NEED_RECENT),
            Action::Recap => context.recap.and_then(miss),
            // An unavailable reader leaves dialogue actions uncertain.
            // The playhead can still rule a recent replay in or out.
            _ if self.pause.failed
                || matches!(
                    context.dialogue,
                    StoryDialogue::Unknown | StoryDialogue::Unavailable
                ) =>
            {
                None
            }
            // A slow earlier episode can hide matches. It can't change a
            // known missing current line, replay gap or recap boundary.
            Action::BrowseThreads | Action::Query(_)
                if context.earlier_unavailable =>
            {
                None
            }
            Action::Thread
                if context.earlier_unavailable
                    && (!self.query.trim().is_empty()
                        || context.thread == Some(StoryMiss::NoMatch)) =>
            {
                None
            }
            Action::Callback
                if context.earlier_unavailable
                    && context.callback == Some(StoryMiss::NoMatch) =>
            {
                None
            }
            Action::Callback if context.suggestions.is_none() => {
                context.callback.and_then(miss)
            }
            Action::Thread | Action::Query(_) | Action::BrowseThreads
                if !context.can_search =>
            {
                Some(no_dialogue())
            }
            Action::Thread
                if !can_type
                    && self.query.trim().is_empty()
                    && context.thread.is_some()
                    && !context.threads.phrases.is_empty()
                    && context.thread != Some(StoryMiss::Unknown) =>
            {
                Some(
                    "No thread here. Choose Browse story threads to revisit earlier scenes.",
                )
            }
            Action::Thread
                if can_type
                    && self.query.trim().is_empty()
                    && context.can_search
                    && context.thread.is_some_and(|miss| {
                        matches!(
                            miss,
                            StoryMiss::NoDialogue | StoryMiss::NoRecentLine
                        )
                    })
                    && context.dialogue != StoryDialogue::Available =>
            {
                Some(
                    "No recent dialogue here. Type a name or phrase from an earlier scene.",
                )
            }
            Action::Thread if self.query.trim().is_empty() => {
                context.thread.and_then(miss)
            }
            Action::BrowseThreads if context.threads.phrases.is_empty() => {
                Some(if can_type {
                    NEED_THREAD
                } else {
                    "Watch until a name or phrase comes up in separate scenes with text subtitles."
                })
            }
            _ => None,
        }
    }
}
