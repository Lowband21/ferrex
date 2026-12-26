//! One stateless step in authoring a channel. The planner has no catalog
//! identifiers or write commands. Resolve names with the viewer's normal
//! picker and use the ordinary preview and save endpoints after review.
use super::{
    CHANNEL_MAX_ENTRIES, CaughtUpBehavior, ChannelProgressPolicy,
    CollectionProcessing, IndependentStart, PERSONAL_MAX_SOURCES,
    PERSONAL_MAX_TURN_ITEMS, SourceOrder, TurnLength,
};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

pub const CHANNEL_BUILDER_VERSION: u16 = 1;
pub const MAX_PROMPT_BYTES: usize = 2048;
pub const MAX_ANSWER_BYTES: usize = 1024;
pub const MAX_ANSWERS: usize = 3;

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct ChannelBuildRequest {
    pub request_id: Uuid,
    pub prompt: String,
    #[serde(default)]
    pub answers: Vec<ChannelAnswer>,
    /// The viewer explicitly requested a draft with sensible defaults.
    #[serde(default)]
    pub use_defaults: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct ChannelAnswer {
    pub question: String,
    pub answer: String,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct ChannelBuildResponse {
    pub request_id: Uuid,
    pub suggestion: ChannelSuggestion,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum ChannelSuggestion {
    Question {
        question: String,
        choices: Vec<String>,
    },
    Personal {
        title: String,
        source_order: SourceOrder,
        turn_length: TurnLength,
        sources: Vec<PlannedSource>,
    },
    /// A single reviewed collection becomes a snapshot in the lineup editor.
    Lineup {
        title: String,
        max_entries: u16,
        collection: SourceIdea,
    },
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum SourceIdea {
    Series {
        title: String,
    },
    SavedCollection {
        title: String,
    },
    BuildCollection {
        title: String,
        prompt: String,
        /// Number of titles to request in discovery, independent of turn length.
        #[serde(default)]
        target_count: Option<u16>,
    },
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct PlannedSource {
    pub idea: SourceIdea,
    pub collection_processing: CollectionProcessing,
    pub progress_policy: ChannelProgressPolicy,
    pub independent_start: Option<IndependentStart>,
    pub caught_up: CaughtUpBehavior,
}

fn text(s: &str, max: usize) -> bool {
    !s.trim().is_empty()
        && s.len() <= max
        && !s
            .chars()
            .any(|c| c.is_control() && !c.is_ascii_whitespace())
}

impl ChannelBuildRequest {
    pub fn valid(&self) -> bool {
        !self.request_id.is_nil()
            && text(&self.prompt, MAX_PROMPT_BYTES)
            && self.answers.len() <= MAX_ANSWERS
            && self.answers.iter().all(|answer| {
                text(&answer.question, 512)
                    && text(&answer.answer, MAX_ANSWER_BYTES)
            })
    }

    pub fn may_ask(&self) -> bool {
        !self.use_defaults && self.answers.len() < MAX_ANSWERS
    }
}

impl SourceIdea {
    pub fn title(&self) -> &str {
        match self {
            Self::Series { title }
            | Self::SavedCollection { title }
            | Self::BuildCollection { title, .. } => title,
        }
    }

    fn valid(&self) -> bool {
        text(self.title(), 512)
            && match self {
                Self::BuildCollection {
                    prompt,
                    target_count,
                    ..
                } => {
                    text(prompt, MAX_PROMPT_BYTES)
                        && target_count
                            .is_none_or(|count| (1..=10_000).contains(&count))
                }
                _ => true,
            }
    }
}

impl ChannelBuildResponse {
    /// Also checked by the client before opening a picker or another editor.
    pub fn valid_for(&self, request: &ChannelBuildRequest) -> bool {
        request.valid()
            && request.request_id == self.request_id
            && match &self.suggestion {
                ChannelSuggestion::Question { question, choices } => {
                    request.may_ask()
                        && text(question, 512)
                        && !request.answers.iter().any(|a| {
                            a.question
                                .trim()
                                .eq_ignore_ascii_case(question.trim())
                        })
                        && (2..=4).contains(&choices.len())
                        && choices.iter().enumerate().all(|(i, choice)| {
                            text(choice, 256)
                                && !choices[..i].iter().any(|other| {
                                    other
                                        .trim()
                                        .eq_ignore_ascii_case(choice.trim())
                                })
                        })
                }
                ChannelSuggestion::Personal {
                    title,
                    turn_length,
                    sources,
                    ..
                } => {
                    text(title, 200)
                        && match turn_length {
                            TurnLength::OneItem => true,
                            TurnLength::EpisodeCount { episodes } => (1
                                ..=PERSONAL_MAX_TURN_ITEMS)
                                .contains(&usize::from(*episodes)),
                            TurnLength::ApproximateTime { target_ms } => {
                                (1..=i64::MAX as u64).contains(target_ms)
                            }
                        }
                        && (1..=PERSONAL_MAX_SOURCES).contains(&sources.len())
                        && sources.iter().all(|s| {
                            s.idea.valid()
                                && match s.progress_policy {
                                    ChannelProgressPolicy::Ordinary => {
                                        s.independent_start.is_none()
                                            && s.caught_up
                                                == CaughtUpBehavior::Wait
                                    }
                                    ChannelProgressPolicy::Independent => {
                                        s.independent_start.is_some()
                                    }
                                }
                        })
                }
                ChannelSuggestion::Lineup {
                    title,
                    max_entries,
                    collection,
                } => {
                    text(title, 200)
                        && (1..=CHANNEL_MAX_ENTRIES)
                            .contains(&usize::from(*max_entries))
                        && !matches!(collection, SourceIdea::Series { .. })
                        && collection.valid()
                }
            }
    }
}
