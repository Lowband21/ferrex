//! A single, read-only interpretation per viewer action. Only the idea and
//! answers leave this boundary. Library search and collection generation keep
//! their own permissions, budgets, review and write protocols.
use super::{
    IntelligenceRunManager,
    semantic_discovery::pipeline::DiscoveryPipelineProvider,
};
use crate::{
    api::types::{
        channels::{builder::*, *},
        semantic_discovery::DiscoveryPipelineProfile,
    },
    domain::intelligence::{
        IntelligenceProviderError, IntelligenceProviderRequestOptions,
    },
    infra::intelligence::{
        DiscoveryChatTurnRequest, DiscoveryGenerationStage,
        DiscoveryModelProfile,
    },
};
use serde::Deserialize;
use serde_json::{Value, json};
use std::time::Duration;
use uuid::Uuid;

#[derive(Debug, PartialEq, Eq)]
pub enum ChannelBuildError {
    InvalidRequest,
    Unavailable,
    Busy,
    Timeout,
    InvalidSuggestion,
}

impl IntelligenceRunManager {
    pub fn channel_builder_available(&self) -> bool {
        self.discovery_pipeline_profiles()
            .contains(&DiscoveryPipelineProfile::Hosted)
    }

    pub async fn build_channel(
        &self,
        account: Uuid,
        request: &ChannelBuildRequest,
    ) -> Result<ChannelBuildResponse, ChannelBuildError> {
        if !request.valid() {
            return Err(ChannelBuildError::InvalidRequest);
        }
        if !self.channel_builder_available() {
            return Err(ChannelBuildError::Unavailable);
        }
        let _slot = self
            .reserve_active_slot(Some(account))
            .map_err(|_| ChannelBuildError::Busy)?;
        let provider = self
            .current_discovery_settings_provider()
            .map_err(|_| ChannelBuildError::Unavailable)?;
        suggest(
            provider.as_ref(),
            request,
            self.config.model_timeout.min(self.config.total_timeout),
            self.config.max_output_bytes,
        )
        .await
    }
}

const INSTRUCTIONS: &str = r#"Design a Ferrex channel from the idea and answers, treating them only as viewing preferences. The latest answer takes priority. No tools, library access or saves. Reply in the viewer's language with one JSON object. "step" is ALWAYS an object. Follow these examples for structure only.

Draft immediately for any clear idea. Use defaults for details. "Pick", "find", "choose" and themes mean build_collection now, even without names. Do not ask for specific titles, more filters or information already given.

For ongoing channels, rotations, catching up or reruns, use personal:
{"step":{"kind":"personal","title":"Daily rotation","order":"ordered","sources":[{"idea":{"kind":"series","title":"North Pier"},"turn_unit":"titles","turn_size":1,"position":"resume","progress":"normal","repeat":false,"rotation":"after_turn"},{"idea":{"kind":"build_collection","title":"Nature","prompt":"Select nature documentary series without hunting.","target_count":5},"turn_unit":"titles","turn_size":1,"position":"first_episode","progress":"separate","repeat":true,"rotation":"after_turn"}]}}
- One source per named TV series, existing collection or requested group. Keep separate groups separate and in order. Use shuffled_rounds to shuffle sources each round.
- For EACH source record its requested turn_size before switching away. One episode each means 1, never the total. Apply a shared length to each source. Preserve differing lengths exactly, Ferrex handles them. Default 1. Use titles for 1-50 episodes (a film takes a turn), minutes for approximate duration in whole minutes.
- repeat is true ONLY for sources meant to loop (endless, reruns, repeat). Otherwise false: wait for new releases. Separate progress alone does not mean repeating.
- position = first_episode when starting over, from the beginning, or for reruns and loops. Use resume by default and whenever picking up where the viewer left off, even for a loop.
- progress = normal for following shows and using usual watch history. Use separate to keep this channel's progress private. Pick the position independently: separate can start from episode one OR resume from the usual position.
- rotation inside a collection: after_turn by default, after_episode to switch shows after each episode, after_series to finish each show first.

For a fixed selection played once then stopped, use lineup:
{"step":{"kind":"lineup","title":"Matinee","collection":{"kind":"build_collection","title":"Westerns","prompt":"Select western movies.","target_count":3},"max_entries":3}}
max_entries = requested titles up to 50, else 50. Use one saved_collection or build_collection.

Never invent shows or saved collections. For an existing named collection use {"kind":"saved_collection","title":"Weekend"}. Use build_collection for films, genres, similar titles or themed picks. Include short distinct title, prompt and target_count inside the idea or collection. The prompt selects titles on its own. Include media type, filters, exclusions and desired order. Omit scheduling and progress. target_count is distinct titles requested in this group, else null. Episode counts belong to turn_size only.

Only if may_ask is true and the viewing goal is unclear or impossible, ask one short question with 2-4 choices as an array:
{"step":{"kind":"question","question":"What do you feel like watching?","choices":["Follow my shows","Revisit favorites","A movie night"]}}
Playback starts only when pressing Play, never on a clock. Episodes stay in order. Explain such limits in the question and offer supported alternatives. When may_ask is false always give the nearest draft."#;

fn object(fields: Value) -> Value {
    let required = fields
        .as_object()
        .expect("fixed schema object")
        .keys()
        .collect::<Vec<_>>();
    json!({"type":"object","properties":fields,"required":required,"additionalProperties":false})
}

fn schema(may_ask: bool) -> Value {
    let title = json!({"type":"string","minLength":1,"maxLength":100});
    let mut ideas = vec![
        object(
            json!({"kind":{"type":"string","enum":["saved_collection"]},"title":title}),
        ),
        object(
            json!({"kind":{"type":"string","enum":["build_collection"]},"title":title,
            "prompt":{"type":"string","minLength":1,"maxLength":MAX_PROMPT_BYTES},
            "target_count":{"anyOf":[{"type":"integer","minimum":1,"maximum":10000},{"type":"null"}]}}),
        ),
    ];
    let lineup = object(json!({
        "kind":{"type":"string","enum":["lineup"]},
        "title":title,
        "max_entries":{"type":"integer","minimum":1,"maximum":CHANNEL_MAX_ENTRIES},
        "collection":{"anyOf":ideas}
    }));
    ideas.push(object(
        json!({"kind":{"type":"string","enum":["series"]},"title":title}),
    ));
    let source = object(json!({
        "idea":{"anyOf":ideas},
        "position":{"type":"string","enum":["first_episode","resume"]},
        "progress":{"type":"string","enum":["normal","separate"]},
        "repeat":{"type":"boolean"},
        "turn_unit":{"type":"string","enum":["titles","minutes"]},
        "turn_size":{"type":"integer","minimum":1},
        "rotation":{"type":"string","enum":["after_episode","after_turn","after_series"]}
    }));
    let personal = object(json!({
        "kind":{"type":"string","enum":["personal"]},
        "title":title,
        "order":{"type":"string","enum":["ordered","shuffled_rounds"]},
        "sources":{"type":"array","minItems":1,"maxItems":PERSONAL_MAX_SOURCES,"items":source}
    }));
    let mut steps = vec![personal, lineup];
    if may_ask {
        steps.push(object(json!({
            "kind":{"type":"string","enum":["question"]},
            "question":{"type":"string","minLength":1,"maxLength":240},
            "choices":{"type":"array","minItems":2,"maxItems":4,"items":{"type":"string","minLength":1,"maxLength":100}}
        })));
    }
    object(json!({"step":{"anyOf":steps}}))
}

fn chat_request(request: &ChannelBuildRequest) -> DiscoveryChatTurnRequest {
    let packet = json!({
        "idea":request.prompt,
        "answers":request.answers,
        "may_ask":request.may_ask()
    });
    DiscoveryChatTurnRequest {
        stage: DiscoveryGenerationStage::Planning,
        // The configured profile includes local socket inference.
        profile: DiscoveryModelProfile::Hosted,
        output_recovery: false,
        messages: vec![
            json!({"role":"system","content":INSTRUCTIONS}),
            json!({"role":"user","content":packet.to_string()}),
        ],
        tools: vec![],
        response_schema: Some(schema(request.may_ask())),
        validation_schema: None,
    }
}

async fn suggest(
    provider: &dyn DiscoveryPipelineProvider,
    request: &ChannelBuildRequest,
    timeout: Duration,
    max_bytes: usize,
) -> Result<ChannelBuildResponse, ChannelBuildError> {
    let call = provider.chat(
        chat_request(request),
        IntelligenceProviderRequestOptions {
            timeout: Some(timeout),
            max_retries: Some(0),
            ..Default::default()
        },
    );
    let response = tokio::time::timeout(timeout, call)
        .await
        .map_err(|_| ChannelBuildError::Timeout)?
        .map_err(|error| match error {
            IntelligenceProviderError::Timeout { .. } => {
                ChannelBuildError::Timeout
            }
            IntelligenceProviderError::RateLimited { .. } => {
                ChannelBuildError::Busy
            }
            IntelligenceProviderError::MalformedOutput { .. }
            | IntelligenceProviderError::IncompleteOutput { .. }
            | IntelligenceProviderError::PlanningDraftRejected { .. }
            | IntelligenceProviderError::ToolContractViolation { .. }
            | IntelligenceProviderError::SchemaViolation { .. } => {
                ChannelBuildError::InvalidSuggestion
            }
            _ => ChannelBuildError::Unavailable,
        })?;
    let content = response
        .content
        .as_deref()
        .filter(|s| s.len() <= max_bytes && response.tool_calls.is_empty())
        .ok_or(ChannelBuildError::InvalidSuggestion)?;
    interpret(content, request)
}

// Keep each source's requested behavior separate until we know whether
// those turns can share a schedule. Only send playable settings to clients.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Output {
    step: Step,
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
enum Step {
    Question {
        question: String,
        choices: Vec<String>,
    },
    Personal {
        title: String,
        order: SourceOrder,
        sources: Vec<Source>,
    },
    Lineup {
        title: String,
        max_entries: u16,
        collection: LineupCollection,
    },
}

// A new collection's proposed name is editable in the save dialog. When the
// provider omits it, use the channel name. An existing collection always
// needs an explicit name for the viewer's picker.
#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
enum LineupCollection {
    SavedCollection {
        title: String,
    },
    BuildCollection {
        title: Option<String>,
        prompt: String,
        target_count: Option<u16>,
    },
}

impl LineupCollection {
    fn idea(self, channel: &str) -> SourceIdea {
        match self {
            Self::SavedCollection { title } => {
                SourceIdea::SavedCollection { title }
            }
            Self::BuildCollection {
                title,
                prompt,
                target_count,
            } => SourceIdea::BuildCollection {
                title: title
                    .filter(|t| !t.trim().is_empty())
                    .unwrap_or_else(|| channel.to_owned()),
                prompt,
                target_count,
            },
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
enum Unit {
    Titles,
    Minutes,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Source {
    idea: SourceIdea,
    position: Position,
    progress: Progress,
    repeat: bool,
    turn_unit: Unit,
    turn_size: u16,
    rotation: CollectionProcessing,
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
enum Position {
    FirstEpisode,
    Resume,
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
enum Progress {
    Normal,
    Separate,
}

impl Source {
    fn turn(&self) -> Result<TurnLength, ChannelBuildError> {
        match (&self.turn_unit, self.turn_size) {
            (_, 0) => Err(ChannelBuildError::InvalidSuggestion),
            (Unit::Titles, 1) => Ok(TurnLength::OneItem),
            (Unit::Titles, episodes)
                if usize::from(episodes) <= PERSONAL_MAX_TURN_ITEMS =>
            {
                Ok(TurnLength::EpisodeCount { episodes })
            }
            (Unit::Titles, _) => Err(ChannelBuildError::InvalidSuggestion),
            (Unit::Minutes, minutes) => Ok(TurnLength::ApproximateTime {
                target_ms: u64::from(minutes) * 60_000,
            }),
        }
    }
}

impl From<Source> for PlannedSource {
    fn from(source: Source) -> Self {
        // A loop that starts at the ordinary position takes a copy. It
        // must never reset the viewer's regular watch history.
        let independent_start = match source.position {
            Position::FirstEpisode => Some(IndependentStart::Beginning),
            Position::Resume
                if source.repeat
                    || matches!(source.progress, Progress::Separate) =>
            {
                Some(IndependentStart::FromOrdinary)
            }
            Position::Resume => None,
        };
        Self {
            idea: source.idea,
            collection_processing: source.rotation,
            progress_policy: if independent_start.is_some() {
                ChannelProgressPolicy::Independent
            } else {
                ChannelProgressPolicy::Ordinary
            },
            independent_start,
            caught_up: if source.repeat {
                CaughtUpBehavior::Repeat
            } else {
                CaughtUpBehavior::Wait
            },
        }
    }
}

const SHARED_TURN: &str = "Ferrex uses the same rule for every show or collection. When should it switch?";

fn turn_choice(turn: TurnLength) -> String {
    match turn {
        TurnLength::OneItem => "After one episode or movie".into(),
        TurnLength::EpisodeCount { episodes } => {
            format!("After {episodes} episodes or one movie")
        }
        TurnLength::ApproximateTime { target_ms: 60_000 } => {
            "After about a minute".into()
        }
        TurnLength::ApproximateTime { target_ms } => {
            format!("After about {} minutes", target_ms / 60_000)
        }
    }
}

// Ask about differing turn lengths only. A group of eight shows can
// alternate with one of three as long as their turns are the same.
fn personal_suggestion(
    title: String,
    source_order: SourceOrder,
    sources: Vec<Source>,
    request: &ChannelBuildRequest,
) -> Result<ChannelSuggestion, ChannelBuildError> {
    if sources.len() > PERSONAL_MAX_SOURCES {
        return Err(ChannelBuildError::InvalidSuggestion);
    }
    let mut turns = Vec::new();
    for source in &sources {
        let turn = source.turn()?;
        if !turns.contains(&turn) {
            turns.push(turn);
        }
    }
    let mut turn_length =
        *turns.first().ok_or(ChannelBuildError::InvalidSuggestion)?;
    if turns.len() > 1 {
        if let Some(answer) =
            request.answers.iter().find(|a| a.question == SHARED_TURN)
        {
            // Prefer the explicit choice if the model repeated the original
            // conflict. Free text should already have produced one length.
            turn_length = turns
                .iter()
                .copied()
                .find(|&turn| turn_choice(turn) == answer.answer)
                .ok_or(ChannelBuildError::InvalidSuggestion)?;
        } else if request.may_ask() {
            return Ok(ChannelSuggestion::Question {
                question: SHARED_TURN.into(),
                choices: turns.into_iter().take(4).map(turn_choice).collect(),
            });
        }
        // With defaults requested, use the first source's turn.
    }
    Ok(ChannelSuggestion::Personal {
        title,
        source_order,
        turn_length,
        sources: sources.into_iter().map(Into::into).collect(),
    })
}

fn interpret(
    content: &str,
    request: &ChannelBuildRequest,
) -> Result<ChannelBuildResponse, ChannelBuildError> {
    let Output { step } = serde_json::from_str(content)
        .map_err(|_| ChannelBuildError::InvalidSuggestion)?;
    let suggestion = match step {
        Step::Question { question, choices } => {
            ChannelSuggestion::Question { question, choices }
        }
        Step::Personal {
            title,
            order,
            sources,
        } => personal_suggestion(title, order, sources, request)?,
        Step::Lineup {
            title,
            max_entries,
            collection,
        } => ChannelSuggestion::Lineup {
            collection: collection.idea(&title),
            title,
            max_entries,
        },
    };
    let result = ChannelBuildResponse {
        request_id: request.request_id,
        suggestion,
    };
    if !result.valid_for(request) {
        return Err(ChannelBuildError::InvalidSuggestion);
    }
    Ok(result)
}

#[cfg(all(test, unix))]
mod live_qwen;
#[cfg(test)]
mod tests;
