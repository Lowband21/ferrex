//! Channel HTTP operations and a command port independent of the playback engine.
//!
//! Reads and authoring never yield a playback directive. Only an acknowledged
//! explicit command may do so. Retrying a pending command preserves its identity.
use crate::ApiClient;
use ferrex_core::api::types::channels::*;
/// Channel authoring failures preserve transport uncertainty separately from a
/// server rejection. Human-readable error text is never used as authority.
#[derive(Debug, Clone)]
pub enum ChannelWriteError {
    Rejected { status: u16, detail: String },
    Unknown(String),
    Unavailable,
}
impl std::fmt::Display for ChannelWriteError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Rejected { status, detail } => {
                write!(f, "Channel request rejected ({status}): {detail}")
            }
            Self::Unknown(detail) => {
                write!(f, "Channel Save outcome is not confirmed: {detail}")
            }
            Self::Unavailable => {
                f.write_str("Channel authoring is unavailable on this service")
            }
        }
    }
}
impl std::error::Error for ChannelWriteError {}
impl ChannelWriteError {
    pub fn from_http(error: anyhow::Error) -> Self {
        if let Some(status) =
            error.downcast_ref::<crate::api_client::HttpStatusError>()
        {
            if matches!(status.status.as_u16(), 400 | 404 | 409 | 410 | 422) {
                return Self::Rejected {
                    status: status.status.as_u16(),
                    detail: status.detail.clone(),
                };
            }
        }
        Self::Unknown(error.to_string())
    }
}

/// Structured personal-channel failures. These are client types, not wire DTOs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PersonalChannelCode {
    PreviewStale,
    TurnLimitExceeded,
    SourceIdentityUnavailable,
    UpgradeRequired,
    CommandIdReused,
    Unsupported,
    Authentication,
    AccessDenied,
    Transport,
    Protocol,
    OtherServer(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PersonalDelivery {
    ReadOnly,
    NotDispatched,
    Rejected,
    Uncertain,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PersonalChannelError {
    pub code: PersonalChannelCode,
    pub delivery: PersonalDelivery,
    pub status: Option<u16>,
    pub message: Option<String>,
}

pub type PersonalResult<T> = Result<T, PersonalChannelError>;

/// Optional facts for one file's accepted Begin. These fields do not belong
/// in the immutable delivery binding used on subsequent observations.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ViewingConfirmation {
    /// The requested bookmark after validation against the current cut.
    pub cue_resume_ms: Option<u64>,
    /// The matching position of a completed title. Requires an explicit action.
    pub cue_last_ms: Option<u64>,
    /// Global item revision after any previous viewing closed during Begin.
    pub item_revision: Option<u64>,
    /// True when this viewing has already contributed its one watch.
    pub completion_recorded: bool,
}

/// Delivery belongs to the whole immutable operation, including automatic retries.
/// A rejected later attempt says nothing about an earlier response that was lost.
pub fn retain_delivery_history<T>(
    result: &mut PersonalResult<T>,
    uncertain: &mut bool,
) {
    if let Err(error) = result {
        *uncertain |= error.delivery == PersonalDelivery::Uncertain;
        if *uncertain {
            error.delivery = PersonalDelivery::Uncertain;
        }
    }
}

pub const STANDARD_DESKTOP_CHANNELS_VERSION: u16 = 1;
pub const HOME_CHANNEL_SUMMARIES_MAX: usize = 20;

#[derive(
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    Hash,
    serde::Serialize,
    serde::Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum ChannelPresetV1 {
    Following,
    FavoriteReruns,
    #[serde(other)]
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PresetSourceDefaultsV1 {
    pub progress_policy: ferrex_model::channels::ChannelProgressPolicy,
    /// A recommendation, never a resolved first independent start.
    pub independent_start: Option<IndependentStart>,
    pub caught_up: CaughtUpBehavior,
    pub collection_processing: CollectionProcessing,
}
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PresetDescriptorV1 {
    pub preset: ChannelPresetV1,
    pub source_order: SourceOrder,
    pub turn_length: TurnLength,
    pub source_defaults: PresetSourceDefaultsV1,
}
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StandardDesktopChannelsCapabilityV1 {
    pub version: u16,
    pub presets: Vec<PresetDescriptorV1>,
    pub home_summaries_version: Option<u16>,
    pub independent_selection_version: Option<u16>,
    pub recent_activity_version: Option<u16>,
}
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HomeChannelSummariesRequestV1 {
    pub version: u16,
    pub channel_ids: Vec<uuid::Uuid>,
}
impl HomeChannelSummariesRequestV1 {
    pub fn validate(&self) -> PersonalResult<()> {
        if self.version != 1
            || self.channel_ids.len() > HOME_CHANNEL_SUMMARIES_MAX
            || self.channel_ids.iter().any(uuid::Uuid::is_nil)
            || self
                .channel_ids
                .iter()
                .collect::<std::collections::HashSet<_>>()
                .len()
                != self.channel_ids.len()
        {
            return Err(PersonalChannelError::protocol(
                PersonalDelivery::NotDispatched,
            ));
        }
        Ok(())
    }
}
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum ChannelSummaryKindV1 {
    Finite,
    Personal,
}
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum ChannelSummaryServerStateV1 {
    Finite(ChannelSessionStatus),
    Personal(PersonalSessionStatus),
}
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ChannelSummaryItemV1 {
    pub media_id: ferrex_model::MediaID,
    pub canonical_media_key: Option<CanonicalMediaKey>,
    pub title: String,
    pub occurrence_id: Option<uuid::Uuid>,
    pub turn_id: Option<uuid::Uuid>,
    pub source_id: Option<uuid::Uuid>,
}
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HomeChannelSummaryV1 {
    pub channel_id: uuid::Uuid,
    pub kind: ChannelSummaryKindV1,
    pub title: String,
    pub definition_revision: u64,
    pub session_id: uuid::Uuid,
    pub session_revision: u64,
    pub server_state: ChannelSummaryServerStateV1,
    pub follow_role: Option<ChannelFollowRole>,
    pub source_count: u16,
    pub future_empty: bool,
    pub current: Option<ChannelSummaryItemV1>,
    pub next_preview: Option<ChannelSummaryItemV1>,
    pub preview_revision: Option<String>,
    pub preview_stale: bool,
}
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HomeChannelSummariesV1 {
    pub version: u16,
    pub mode: ChannelMode,
    pub cards: Vec<HomeChannelSummaryV1>,
    pub unavailable_channel_ids: Vec<uuid::Uuid>,
}
impl HomeChannelSummariesV1 {
    pub fn validate_response(
        &self,
        request: &HomeChannelSummariesRequestV1,
    ) -> PersonalResult<()> {
        let malformed =
            || PersonalChannelError::protocol(PersonalDelivery::ReadOnly);
        request.validate().map_err(|_| malformed())?;
        if self.version != 1
            || self.cards.len() + self.unavailable_channel_ids.len()
                != request.channel_ids.len()
        {
            return Err(malformed());
        }
        let mut disclosed = std::collections::HashSet::new();
        for card in &self.cards {
            if !request.channel_ids.contains(&card.channel_id)
                || !disclosed.insert(card.channel_id)
                || card.title.trim().is_empty()
                || card.session_id.is_nil()
                || card.definition_revision == 0
                || !matches!(
                    (card.kind, card.server_state),
                    (
                        ChannelSummaryKindV1::Finite,
                        ChannelSummaryServerStateV1::Finite(_)
                    ) | (
                        ChannelSummaryKindV1::Personal,
                        ChannelSummaryServerStateV1::Personal(_)
                    )
                )
                || (card.kind == ChannelSummaryKindV1::Finite
                    && (card.follow_role.is_some()
                        || card.source_count != 1
                        || card.future_empty))
                || (card.kind == ChannelSummaryKindV1::Personal
                    && (card.source_count > 50
                        || card.future_empty != (card.source_count == 0)))
                || (card.preview_stale
                    && card.next_preview.as_ref().is_some_and(|next| {
                        !(next.occurrence_id.is_some()
                            && (card.kind == ChannelSummaryKindV1::Finite
                                || (next.turn_id.is_some()
                                    && card.current.as_ref().is_none_or(
                                        |current| {
                                            current.turn_id.is_none()
                                                || current.turn_id
                                                    == next.turn_id
                                        },
                                    ))))
                    }))
            {
                return Err(malformed());
            }
            for item in
                [&card.current, &card.next_preview].into_iter().flatten()
            {
                if item.media_id.as_uuid().is_nil()
                    || item.title.trim().is_empty()
                    || [item.occurrence_id, item.turn_id, item.source_id]
                        .into_iter()
                        .flatten()
                        .any(|id| id.is_nil())
                    || !matches!(
                        item.media_id,
                        ferrex_model::MediaID::Movie(_)
                            | ferrex_model::MediaID::Episode(_)
                    )
                    || item.canonical_media_key.is_some_and(|key| {
                        !key.is_valid()
                            || !matches!(
                                (item.media_id, key),
                                (
                                    ferrex_model::MediaID::Movie(_),
                                    CanonicalMediaKey::Movie { .. }
                                ) | (
                                    ferrex_model::MediaID::Episode(_),
                                    CanonicalMediaKey::Episode { .. }
                                )
                            )
                    })
                {
                    return Err(malformed());
                }
            }
        }
        for id in &self.unavailable_channel_ids {
            if !request.channel_ids.contains(id) || !disclosed.insert(*id) {
                return Err(malformed());
            }
        }
        Ok(())
    }
}

// e0c5 selection/activity v1 wire. Optional fields serialize as explicit null.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum IndependentSeriesSelectionV1 {
    All,
    Only { windows: Vec<SeriesEpisodeWindowV1> },
}
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SeriesEpisodeWindowV1 {
    pub season_number: u16,
    pub first_episode: Option<u16>,
    pub last_episode: Option<u16>,
}
impl IndependentSeriesSelectionV1 {
    pub fn valid(&self) -> bool {
        match self {
            Self::All => true,
            Self::Only { windows } => windows.iter().all(|window| {
                matches!((window.first_episode, window.last_episode), (None, None))
                    || matches!((window.first_episode, window.last_episode), (Some(first), Some(last)) if first <= last)
            }),
        }
    }
}
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct IndependentSelectionEditV1 {
    pub series_id: ferrex_model::MediaID,
    pub expected_selection_revision: u64,
    pub selection: IndependentSeriesSelectionV1,
}
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct QualifiedIndependentSelectionV1 {
    pub canonical_series_key: ferrex_model::channels::CanonicalSeriesKey,
    pub selection: IndependentSeriesSelectionV1,
    pub selection_revision: u64,
    pub content_revision: i64,
    pub policy_revision: i64,
    pub series_id: Option<ferrex_model::MediaID>,
    pub title: Option<String>,
    pub editable: bool,
}
impl QualifiedIndependentSelectionV1 {
    pub fn valid(&self) -> bool {
        self.canonical_series_key.is_valid()
            && self.selection.valid()
            && match (&self.series_id, &self.title) {
                (None, None) => !self.editable,
                (Some(ferrex_model::MediaID::Series(id)), Some(title)) => {
                    !id.0.is_nil() && !title.trim().is_empty()
                }
                _ => false,
            }
    }
}
fn valid_selection_rows(rows: &[QualifiedIndependentSelectionV1]) -> bool {
    rows.iter().all(QualifiedIndependentSelectionV1::valid)
        && rows.windows(2).all(|pair| {
            pair[0].canonical_series_key.storage_key()
                < pair[1].canonical_series_key.storage_key()
        })
        && rows.first().is_none_or(|first| {
            rows.iter().all(|row| {
                row.content_revision == first.content_revision
                    && row.policy_revision == first.policy_revision
            })
        })
}
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct IndependentSelectionsV1 {
    pub version: u16,
    pub channel_id: uuid::Uuid,
    pub definition_revision: u64,
    pub items: Vec<QualifiedIndependentSelectionV1>,
    pub next_cursor: Option<String>,
}
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SelectionAwarePersonalPreviewRequestV1 {
    pub version: u16,
    pub preview: PersonalChannelPreviewRequest,
    pub edits: Vec<IndependentSelectionEditV1>,
}
impl SelectionAwarePersonalPreviewRequestV1 {
    pub fn validate(&self) -> PersonalResult<()> {
        let target = match (
            self.preview.channel_id,
            self.preview.expected_definition_revision,
        ) {
            (None, None) => true,
            (Some(id), Some(revision)) => !id.is_nil() && revision > 0,
            _ => false,
        };
        if self.version != 1 || !target || self.edits.len() > 50 || self.edits.iter().any(|edit| {
            !matches!(edit.series_id, ferrex_model::MediaID::Series(id) if !id.0.is_nil())
                || !edit.selection.valid()
                || matches!(&edit.selection, IndependentSeriesSelectionV1::Only { windows } if windows.len() > 100)
        }) {
            return Err(PersonalChannelError::protocol(PersonalDelivery::NotDispatched));
        }
        Ok(())
    }
}
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SelectionAwarePersonalPreviewV1 {
    pub version: u16,
    pub channel_id: Option<uuid::Uuid>,
    pub expected_definition_revision: Option<u64>,
    pub preview: PersonalChannelPreviewV2,
    pub selections: Vec<QualifiedIndependentSelectionV1>,
}
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum ChannelActivityKindV1 {
    Played,
    Skipped,
}
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ChannelActivityItemV1 {
    pub event_id: uuid::Uuid,
    pub recorded_at_ms: i64,
    pub kind: ChannelActivityKindV1,
    pub occurrence_id: uuid::Uuid,
    pub viewing_id: Option<uuid::Uuid>,
    pub turn_id: Option<uuid::Uuid>,
    pub source_id: Option<uuid::Uuid>,
    pub item: Option<ChannelSummaryItemV1>,
}
impl ChannelActivityItemV1 {
    pub fn valid(&self) -> bool {
        !self.event_id.is_nil()
            && !self.occurrence_id.is_nil()
            && [self.viewing_id, self.turn_id, self.source_id]
                .into_iter()
                .flatten()
                .all(|id| !id.is_nil())
            && self.item.as_ref().is_none_or(|item| {
                !item.media_id.as_uuid().is_nil()
                    && matches!(
                        item.media_id,
                        ferrex_model::MediaID::Movie(_)
                            | ferrex_model::MediaID::Episode(_)
                    )
                    && !item.title.trim().is_empty()
                    && item.canonical_media_key.is_none_or(|key| {
                        key.is_valid()
                            && matches!(
                                (item.media_id, key),
                                (
                                    ferrex_model::MediaID::Movie(_),
                                    CanonicalMediaKey::Movie { .. }
                                ) | (
                                    ferrex_model::MediaID::Episode(_),
                                    CanonicalMediaKey::Episode { .. }
                                )
                            )
                    })
                    && item
                        .occurrence_id
                        .is_none_or(|id| id == self.occurrence_id)
                    && item.turn_id.is_none_or(|id| Some(id) == self.turn_id)
                    && item
                        .source_id
                        .is_none_or(|id| Some(id) == self.source_id)
            })
    }
}
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ChannelActivityPageV1 {
    pub version: u16,
    pub channel_id: uuid::Uuid,
    pub items: Vec<ChannelActivityItemV1>,
    pub next_cursor: Option<String>,
}
fn feature_fallback(error: &PersonalChannelError, selection: bool) -> bool {
    if error.status == Some(404) {
        // Bare/unregistered route only. A known target/refusal code stays an error.
        return matches!(
            error.code,
            PersonalChannelCode::Protocol | PersonalChannelCode::Unsupported
        );
    }
    if error.status != Some(409) {
        return false;
    }
    match &error.code {
        PersonalChannelCode::UpgradeRequired
        | PersonalChannelCode::Unsupported => true,
        PersonalChannelCode::OtherServer(code) => {
            code == "channel_source_upgrade_required"
                || if selection {
                    matches!(
                        code.as_str(),
                        "channel_independent_selection_upgrade_required"
                            | "channel_independent_selection_unavailable"
                    )
                } else {
                    matches!(
                        code.as_str(),
                        "channel_activity_upgrade_required"
                            | "channel_activity_unavailable"
                    )
                }
        }
        _ => false,
    }
}

fn standard_v1<T: serde::de::DeserializeOwned>(
    value: serde_json::Value,
) -> PersonalResult<Option<T>> {
    if value.get("version").and_then(serde_json::Value::as_u64) != Some(1) {
        return Ok(None);
    }
    serde_json::from_value(value)
        .map(Some)
        .map_err(|_| PersonalChannelError::protocol(PersonalDelivery::ReadOnly))
}

impl PersonalChannelError {
    pub fn owned_by_another_device(&self) -> bool {
        matches!(&self.code, PersonalChannelCode::OtherServer(code)
            if code == "channel_playback_owned_by_another_device")
    }

    pub fn unsupported() -> Self {
        Self {
            code: PersonalChannelCode::Unsupported,
            delivery: PersonalDelivery::NotDispatched,
            status: None,
            message: None,
        }
    }

    pub fn protocol(delivery: PersonalDelivery) -> Self {
        Self {
            code: PersonalChannelCode::Protocol,
            delivery,
            status: None,
            message: None,
        }
    }

    /// Existing HTTP helpers erase structured server codes. Until the owner
    /// supplies a preserving helper, post-dispatch mutations stay uncertain.
    pub fn from_http(error: anyhow::Error, mutation: bool) -> Self {
        if let Some(ferrex_player_foundation::repository::RepositoryError::HttpStatus { status, detail }) = error.downcast_ref::<ferrex_player_foundation::repository::RepositoryError>() {
            return Self::from_server_response(*status, mutation, detail.as_bytes());
        }
        if let Some(http) =
            error.downcast_ref::<crate::api_client::HttpStatusError>()
        {
            return Self::from_server_response(
                http.status.as_u16(),
                mutation,
                http.detail.as_bytes(),
            );
        }
        let status = error
            .downcast_ref::<crate::api_client::HttpStatusError>()
            .map(|e| e.status.as_u16());
        let code = match status {
            Some(401) => PersonalChannelCode::Authentication,
            Some(403) => PersonalChannelCode::AccessDenied,
            _ if error.downcast_ref::<reqwest::Error>().is_some() => {
                PersonalChannelCode::Transport
            }
            _ => PersonalChannelCode::Protocol,
        };
        Self {
            code,
            delivery: if mutation {
                PersonalDelivery::Uncertain
            } else {
                PersonalDelivery::ReadOnly
            },
            status,
            message: None,
        }
    }

    /// Accept only a bounded stable code from the backend's structured envelope.
    /// `no_commit` is supplied by the reviewed transport adapter, never inferred
    /// from status, error wording or equality of a later aggregate snapshot.
    /// Parse only structured stable fields, with a bounded body. Recognized
    /// admission codes have reviewed no-commit semantics for this submission;
    /// prior uncertainty still belongs to the immutable operation record.
    pub fn from_server_response(
        status: u16,
        mutation: bool,
        body: &[u8],
    ) -> Self {
        if body.len() > 8192 {
            return Self::protocol(if mutation {
                PersonalDelivery::Uncertain
            } else {
                PersonalDelivery::ReadOnly
            });
        }
        let envelope = serde_json::from_slice::<serde_json::Value>(body).ok();
        let code = envelope.as_ref().and_then(|v| {
            v.pointer("/error/code")
                .or_else(|| v.get("code"))
                .and_then(|v| v.as_str())
                .or_else(|| v.get("error").and_then(|v| v.as_str()))
        });
        if let Some(code) = code {
            let rejected = ((400..500).contains(&status)
                || status == 503
                    && matches!(code, "channel_retry" | "watch_retry"))
                && envelope
                    .as_ref()
                    .and_then(|v| v.pointer("/error/status"))
                    .and_then(|v| v.as_u64())
                    == Some(u64::from(status))
                && envelope
                    .as_ref()
                    .and_then(|v| v.pointer("/error/delivery"))
                    .and_then(|v| v.as_str())
                    == Some("rejected")
                || (matches!(
                    code,
                    "channel_preview_stale"
                        | "channel_turn_limit_exceeded"
                        | "channel_source_identity_unavailable"
                        | "channel_personal_upgrade_required"
                        | "command_id_reused"
                ) && matches!(status, 400 | 404 | 409 | 410 | 422))
                || (code == "watch_state_initialization_required"
                    && status == 409);
            let mut error =
                Self::from_server_code(code, status, mutation, rejected);
            error.message = envelope
                .as_ref()
                .and_then(|v| {
                    v.pointer("/error/message").or_else(|| v.get("message"))
                })
                .and_then(|v| v.as_str())
                .filter(|s| !s.is_empty())
                .map(|s| s.chars().take(1024).collect());
            log::warn!(
                "Channel request failed: code={code}, status={status}, delivery={:?}, message={:?}",
                error.delivery,
                error.message
            );
            return error;
        }
        Self {
            code: match status {
                401 => PersonalChannelCode::Authentication,
                403 => PersonalChannelCode::AccessDenied,
                500..=599 => PersonalChannelCode::Transport,
                _ => PersonalChannelCode::Protocol,
            },
            delivery: if mutation {
                PersonalDelivery::Uncertain
            } else {
                PersonalDelivery::ReadOnly
            },
            status: Some(status),
            message: None,
        }
    }

    pub fn from_server_code(
        code: &str,
        status: u16,
        mutation: bool,
        no_commit: bool,
    ) -> Self {
        let code = match code {
            "channel_preview_stale" => PersonalChannelCode::PreviewStale,
            "channel_turn_limit_exceeded" => {
                PersonalChannelCode::TurnLimitExceeded
            }
            "channel_source_identity_unavailable" => {
                PersonalChannelCode::SourceIdentityUnavailable
            }
            "channel_personal_upgrade_required" => {
                PersonalChannelCode::UpgradeRequired
            }
            "command_id_reused" | "channel_command_id_reused" => {
                PersonalChannelCode::CommandIdReused
            }
            value
                if !value.is_empty()
                    && value.len() <= 96
                    && value.bytes().all(|b| {
                        b.is_ascii_lowercase()
                            || b.is_ascii_digit()
                            || b == b'_'
                    }) =>
            {
                PersonalChannelCode::OtherServer(value.to_owned())
            }
            _ => PersonalChannelCode::Protocol,
        };
        Self {
            code,
            delivery: if !mutation {
                PersonalDelivery::ReadOnly
            } else if no_commit {
                PersonalDelivery::Rejected
            } else {
                PersonalDelivery::Uncertain
            },
            status: Some(status),
            message: None,
        }
    }
}

impl std::fmt::Display for PersonalChannelError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        use PersonalChannelCode::*;
        f.write_str(match self.code {
            PreviewStale => "Upcoming turns changed. Refresh the preview before saving.",
            TurnLimitExceeded => "This turn is larger than the server supports.",
            SourceIdentityUnavailable => "This source could not be identified. Choose another source.",
            UpgradeRequired | Unsupported => "Personal channels are unavailable on this server.",
            CommandIdReused => "This request conflicts with an earlier action. Reload its result.",
            Authentication => "Sign in again to continue.",
            AccessDenied => "This action is no longer available to your account.",
            Transport => "Couldn’t reach the server. Retry when connected.",
            OtherServer(ref code) if code == "watch_state_initialization_required" =>
                "Channel playback needs watch-history setup for this account. Ask your server administrator to initialize it, then choose Play or Resume.",
            OtherServer(ref code) if code == "watch_channel_play_changed" && self.delivery == PersonalDelivery::Rejected =>
                "The group changed titles or stopped watching. Open the channel again to join the current playback.",
            OtherServer(_) if self.owned_by_another_device() =>
                "Another device has the saved session. Moving playback here will stop it there.",
            OtherServer(ref code) if code == "channel_stale_ticket" => "This channel moved or advanced. Refresh to continue.",
            OtherServer(ref code) if matches!(code.as_str(), "channel_mode_revision_changed" | "channel_session_revision_changed" | "channel_definition_changed") => "The channel changed. Refresh and try again.",
            OtherServer(ref code) if matches!(code.as_str(), "channel_retry" | "watch_retry") => "The server is busy. Retry this action.",
            OtherServer(ref code) if code == "channel_duplicate_observation" => "This playback position was already saved. Refresh to continue.",
            OtherServer(ref code) if code == "channel_load_not_confirmed" => "Playback did not start. Retry, skip, or exit the channel.",
            OtherServer(ref code) if code == "channel_exhausted" => "This channel has finished. Start it again to replay.",
            OtherServer(ref code) if code == "channel_registered_device_required" => "Sign in again to set up playback on this device.",
            OtherServer(ref code) if code == "channel_target_unavailable" => "This channel or title is no longer available. Refresh the guide.",
            OtherServer(ref code) if code == "channel_source_upgrade_required" => "This server can’t use the selected channel source.",
            OtherServer(ref code) if code == "channel_personal_definition_invalid" => "Check the channel name, sources and turn settings before reviewing it again.",
            Protocol | OtherServer(_) if self.status == Some(401) => "Sign in again to continue.",
            Protocol | OtherServer(_) if self.status == Some(403) => "Your account no longer has access. Refresh the guide.",
            Protocol | OtherServer(_) if self.status == Some(429) => "The server is busy. Wait a moment and retry the same action.",
            Protocol if self.delivery == PersonalDelivery::NotDispatched => "This action could not be sent. Refresh the channel and try again.",
            Protocol | OtherServer(_) if self.delivery == PersonalDelivery::Rejected =>
                "The server rejected this action. Reload the channel before trying again.",
            // Local notices from an acknowledged playback response include
            // recovery instructions. A failed HTTP request can contain raw
            // diagnostics, which remain available on the error for diagnosis.
            OtherServer(_) if self.status == Some(200) && self.delivery == PersonalDelivery::ReadOnly && self.message.is_some() => self.message.as_deref().unwrap(),
            Protocol | OtherServer(_) if self.delivery == PersonalDelivery::ReadOnly =>
                "Couldn’t load the channel information. Check your connection and try again.",
            Protocol | OtherServer(_) => "Couldn’t confirm the server response. Retry the same action or reload.",
        })
    }
}
impl std::error::Error for PersonalChannelError {}

// Collection negotiation preserves the finite definition/command DTOs. The
// personal version is deliberately absent here: it selects tagged documents.
fn finite_collection_path(path: &str) -> String {
    format!("{path}?collection_source_version={COLLECTION_SOURCE_VERSION}")
}

fn finite_collection_supported(
    capabilities: &ChannelCapabilities,
) -> anyhow::Result<bool> {
    anyhow::ensure!(
        capabilities.schema_version == CHANNEL_SCHEMA_VERSION,
        "This server uses an unsupported saved-lineup version"
    );
    match &capabilities.collection_source {
        None => Ok(false),
        Some(value) if value.supports_v1() => Ok(true),
        Some(_) => anyhow::bail!(
            "This server uses an unsupported collection channel version"
        ),
    }
}

fn finite_personal_mode_supported(
    capabilities: &ChannelCapabilities,
) -> anyhow::Result<bool> {
    let collection = finite_collection_supported(capabilities)?;
    match &capabilities.personal_channels {
        None => Ok(false),
        Some(value)
            if collection
                && value.version == PERSONAL_CHANNELS_VERSION
                && value.definition_schema_version
                    == PERSONAL_CHANNEL_SCHEMA_VERSION
                && value.session_schema_version
                    == PERSONAL_CHANNEL_SCHEMA_VERSION =>
        {
            Ok(true)
        }
        Some(_) => anyhow::bail!(
            "This server uses an unsupported channel session version"
        ),
    }
}

impl ApiClient {
    pub async fn channel_capabilities(
        &self,
    ) -> anyhow::Result<ChannelCapabilities> {
        self.get("/api/v1/channels/capabilities").await
    }
    pub async fn list_channels(
        &self,
    ) -> anyhow::Result<Vec<ChannelDefinition>> {
        self.get(&finite_collection_path("/api/v1/channels")).await
    }
    pub async fn preview_channel(
        &self,
        request: &ChannelPreviewRequest,
    ) -> anyhow::Result<ChannelPreview> {
        if let ChannelSource::Collection { collection_id } = &request.source {
            self.post(
                &finite_collection_path("/api/v1/channels/collection-preview"),
                &CollectionChannelPreviewRequest {
                    title: request.title.clone(),
                    collection_id: *collection_id,
                    policy: request.policy.clone(),
                },
            )
            .await
        } else {
            self.post("/api/v1/channels/preview", request).await
        }
    }
    pub async fn save_channel(
        &self,
        request: &SaveChannelRequest,
    ) -> anyhow::Result<ChannelDefinition> {
        self.post(&finite_collection_path("/api/v1/channels"), request)
            .await
    }
    pub async fn update_channel(
        &self,
        id: uuid::Uuid,
        request: &UpdateChannelRequest,
    ) -> anyhow::Result<ChannelDefinition> {
        self.put(
            &finite_collection_path(&format!("/api/v1/channels/{id}")),
            request,
        )
        .await
    }
    pub async fn archive_channel(
        &self,
        id: uuid::Uuid,
        request: &ArchiveChannelRequest,
    ) -> anyhow::Result<ChannelDefinition> {
        let capabilities = self.channel_capabilities().await?;
        if !finite_collection_supported(&capabilities)? {
            return self
                .post(&format!("/api/v1/channels/{id}/archive"), request)
                .await;
        }
        let receipt: CollectionChannelArchiveReceipt = self
            .post(
                &finite_collection_path(&format!(
                    "/api/v1/channels/{id}/archive"
                )),
                request,
            )
            .await?;
        anyhow::ensure!(
            receipt.channel_id == id
                && Some(receipt.revision)
                    == request.expected_revision.checked_add(1)
                && receipt.archived == request.archived,
            "Archive acknowledgement does not match the requested channel revision"
        );
        // The qualified archive response is a receipt, not a definition. Read
        // the authoritative definition after that single acknowledged write.
        let definition: ChannelDefinition = self
            .get(&finite_collection_path(&format!("/api/v1/channels/{id}")))
            .await?;
        anyhow::ensure!(
            definition.id == receipt.channel_id
                && definition.revision == receipt.revision
                && definition.archived == receipt.archived,
            "Archived channel readback does not match its acknowledgement"
        );
        Ok(definition)
    }
    pub async fn channel_mode(&self) -> anyhow::Result<ChannelModeResponse> {
        let capabilities = self.channel_capabilities().await?;
        if finite_personal_mode_supported(&capabilities)? {
            let mode: NegotiatedChannelModeResponse = self
                .get(&format!(
                    "{}&personal_channels_version={PERSONAL_CHANNELS_VERSION}",
                    finite_collection_path("/api/v1/channel-mode")
                ))
                .await?;
            return Ok(ChannelModeResponse {
                mode: mode.mode,
                sessions: mode
                    .sessions
                    .into_iter()
                    .filter_map(|session| match session {
                        ChannelSessionDocument::Finite(session) => {
                            Some(session)
                        }
                        ChannelSessionDocument::Personal(_) => None,
                    })
                    .collect(),
            });
        }
        self.get("/api/v1/channel-mode").await
    }
    pub async fn channel_command(
        &self,
        request: &ChannelCommandRequest,
    ) -> anyhow::Result<ChannelCommandResponse> {
        self.post(
            &finite_collection_path("/api/v1/channel-mode/commands"),
            request,
        )
        .await
    }
}

/// Keeps retry identity and acknowledged playback delivery out of view code.
#[derive(Debug, Default)]
pub struct ChannelCommandPort {
    pub pending: Option<ChannelCommandRequest>,
    was_uncertain: bool,
    delivered: std::collections::HashSet<uuid::Uuid>,
    directive: Option<ChannelPlaybackTicket>,
}
impl ChannelCommandPort {
    pub fn begin(
        &mut self,
        request: ChannelCommandRequest,
    ) -> Result<(), &'static str> {
        if self.pending.is_some() {
            return Err("Retry or resolve the pending command first");
        }
        self.pending = Some(request);
        self.was_uncertain = false;
        Ok(())
    }
    /// Retire only positive no-effect failures. Checkpoints remain droppable.
    pub fn observe_failure(&mut self, error: &PersonalChannelError) -> bool {
        if self.pending.as_ref().is_some_and(|r| {
            matches!(r.command, ChannelCommand::Checkpoint { .. })
        }) {
            self.pending = None;
            self.was_uncertain = false;
            return false;
        }
        self.was_uncertain |= error.delivery == PersonalDelivery::Uncertain;
        if !self.was_uncertain
            && matches!(
                error.delivery,
                PersonalDelivery::Rejected | PersonalDelivery::NotDispatched
            )
        {
            self.pending = None;
        }
        self.pending.is_some()
    }
    pub fn acknowledge(
        &mut self,
        command_id: uuid::Uuid,
        response: &ChannelCommandResponse,
    ) -> bool {
        if self.pending.as_ref().map(|r| r.command_id) != Some(command_id) {
            return false;
        }
        self.pending = None;
        if let Some(ticket) = &response.directive {
            if self.delivered.insert(ticket.directive_id) {
                self.directive = Some(ticket.clone());
            }
        }
        true
    }
    /// Only the playback bridge consumes this after a committed server response.
    pub fn take_directive(&mut self) -> Option<ChannelPlaybackTicket> {
        self.directive.take()
    }
}

#[cfg(test)]
mod finite_transport_tests;

#[cfg(test)]
mod tests {
    use super::*;
    use uuid::Uuid;
    #[test]
    fn lost_response_retry_keeps_identity_and_delivery_is_once() {
        let mut port = ChannelCommandPort::default();
        let command_id = Uuid::new_v4();
        let channel_id = Uuid::new_v4();
        let request = ChannelCommandRequest {
            command_id,
            expected_mode_revision: 0,
            expected_session_revision: Some(0),
            expected_definition_revision: None,
            device_id: Uuid::new_v4(),
            command: ChannelCommand::Start { channel_id },
        };
        port.begin(request.clone()).unwrap();
        assert_eq!(port.pending.as_ref(), Some(&request));
        assert!(port.begin(request.clone()).is_err());
        let ticket = ChannelPlaybackTicket {
            directive_id: Uuid::new_v4(),
            channel_id,
            session_id: Uuid::new_v4(),
            occurrence_id: Uuid::new_v4(),
            server_generation: 1,
            lease_epoch: None,
            media_id: ferrex_model::MediaID::default(),
            resume_position_ms: 123_000,
        };
        let response = ChannelCommandResponse {
            mode: ChannelMode::default(),
            session: None,
            directive: Some(ticket.clone()),
        };
        assert!(!port.acknowledge(Uuid::new_v4(), &response));
        assert!(port.take_directive().is_none());
        assert!(port.acknowledge(command_id, &response));
        assert_eq!(port.take_directive(), Some(ticket));
        assert!(!port.acknowledge(command_id, &response));
        assert!(port.take_directive().is_none());
        port.begin(request).unwrap();
        assert!(port.acknowledge(command_id, &response));
        assert!(port.take_directive().is_none());
    }
}

#[cfg(test)]
mod write_error_tests {
    use super::*;
    #[test]
    fn rejection_requires_typed_http_status_not_human_error_text() {
        for code in [400, 404, 409, 410, 422] {
            let error =
                anyhow::Error::new(crate::api_client::HttpStatusError {
                    status: reqwest::StatusCode::from_u16(code).unwrap(),
                    detail: "rejected".into(),
                });
            assert!(
                matches!(ChannelWriteError::from_http(error), ChannelWriteError::Rejected { status, .. } if status == code)
            );
        }
        for code in [401, 403, 500, 502, 503] {
            let error =
                anyhow::Error::new(crate::api_client::HttpStatusError {
                    status: reqwest::StatusCode::from_u16(code).unwrap(),
                    detail: "not definitive about an earlier write".into(),
                });
            assert!(matches!(
                ChannelWriteError::from_http(error),
                ChannelWriteError::Unknown(_)
            ));
        }
        assert!(matches!(
            ChannelWriteError::from_http(anyhow::anyhow!(
                "409 conflict: text is not authority"
            )),
            ChannelWriteError::Unknown(_)
        ));
    }
}

#[cfg(test)]
mod personal_failure_tests {
    use super::*;
    #[test]
    fn personal_readiness_rejection_requires_its_reviewed_admission_status() {
        let body =
            br#"{"error":{"code":"watch_state_initialization_required"}}"#;
        let rejection =
            PersonalChannelError::from_server_response(409, true, body);
        assert_eq!(rejection.delivery, PersonalDelivery::Rejected);
        assert_eq!(
            rejection.code,
            PersonalChannelCode::OtherServer(
                "watch_state_initialization_required".into()
            )
        );
        for status in [400, 403, 422, 500, 503] {
            assert_eq!(
                PersonalChannelError::from_server_response(status, true, body)
                    .delivery,
                PersonalDelivery::Uncertain,
            );
        }
    }
    #[tokio::test]
    async fn personal_readiness_transport_rejection_preserves_prior_uncertainty()
     {
        use ferrex_core::player_prelude::AuthToken;
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        use uuid::Uuid;

        for (envelope_status, delivery, expected) in [
            (409, Some("rejected"), PersonalDelivery::Rejected),
            (500, Some("rejected"), PersonalDelivery::Uncertain),
            (409, None, PersonalDelivery::Uncertain),
        ] {
            let listener =
                tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let address = listener.local_addr().unwrap();
            let body = serde_json::json!({"error": {
                "code": "watch_state_initialization_required",
                "status": envelope_status,
                "delivery": delivery,
            }})
            .to_string();
            let request = PersonalChannelCommandRequest {
                command_id: Uuid::new_v4(),
                expected_mode_revision: 0,
                expected_session_revision: Some(0),
                expected_definition_revision: Some(1),
                device_id: Uuid::new_v4(),
                command: PersonalChannelCommand::Start {
                    channel_id: Uuid::new_v4(),
                },
            };
            let expected_request = request.clone();
            let server = tokio::spawn(async move {
                let (mut stream, _) = listener.accept().await.unwrap();
                let mut bytes = Vec::new();
                let start = loop {
                    let mut chunk = [0; 4096];
                    let count = stream.read(&mut chunk).await.unwrap();
                    assert!(count > 0 && bytes.len() + count < 16_384);
                    bytes.extend_from_slice(&chunk[..count]);
                    if let Some(end) =
                        bytes.windows(4).position(|part| part == b"\r\n\r\n")
                    {
                        let headers = String::from_utf8_lossy(&bytes[..end]);
                        let length = headers
                            .lines()
                            .find_map(|line| {
                                line.to_ascii_lowercase()
                                    .strip_prefix("content-length:")
                                    .and_then(|value| {
                                        value.trim().parse::<usize>().ok()
                                    })
                            })
                            .unwrap();
                        if bytes.len() >= end + 4 + length {
                            break end + 4;
                        }
                    }
                };
                let headers = String::from_utf8_lossy(&bytes[..start]);
                assert!(
                    headers
                        .lines()
                        .next()
                        .unwrap()
                        .starts_with("POST /api/v1/channel-mode/commands?")
                );
                let received: PersonalChannelCommandRequest =
                    serde_json::from_slice(&bytes[start..]).unwrap();
                assert_eq!(received, expected_request);
                stream.write_all(format!(
                    "HTTP/1.1 409 Conflict\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()
                ).as_bytes()).await.unwrap();
            });
            let client = ApiClient::new(format!("http://{address}"));
            client
                .set_token(Some(AuthToken {
                    access_token: "fixture-access".into(),
                    refresh_token: "fixture-refresh".into(),
                    expires_in: 3600,
                    session_id: None,
                    device_session_id: None,
                    user_id: None,
                    scope: Default::default(),
                }))
                .await;
            let api = client.personal_channel_api().unwrap();
            let prepared = api.prepare_command(&request).unwrap();
            let error = tokio::time::timeout(
                std::time::Duration::from_secs(5),
                api.execute_personal_command(&prepared),
            )
            .await
            .expect("personal command timed out")
            .unwrap_err();
            tokio::time::timeout(std::time::Duration::from_secs(5), server)
                .await
                .expect("personal command fixture did not finish")
                .unwrap();
            assert_eq!(error.delivery, expected);
            assert_eq!(
                error.code,
                PersonalChannelCode::OtherServer(
                    "watch_state_initialization_required".into()
                )
            );
            assert_eq!(prepared.command_id(), request.command_id);
            assert_eq!(prepared.body, serde_json::to_vec(&request).unwrap());
            let mut fresh = PersonalChannelCommandPort::default();
            fresh.begin(request.clone()).unwrap();
            assert_eq!(
                fresh.observe_failure(&error),
                expected == PersonalDelivery::Uncertain
            );
            let mut uncertain = PersonalChannelCommandPort::default();
            uncertain.begin(request.clone()).unwrap();
            uncertain.observe_failure(&PersonalChannelError::protocol(
                PersonalDelivery::Uncertain,
            ));
            assert!(uncertain.observe_failure(&error));
            assert_eq!(uncertain.pending.as_ref(), Some(&request));
        }
    }
    #[test]
    fn structured_code_and_commit_certainty_are_independent() {
        let error = PersonalChannelError::from_server_code(
            "channel_preview_stale",
            409,
            true,
            false,
        );
        assert_eq!(error.code, PersonalChannelCode::PreviewStale);
        assert_eq!(error.delivery, PersonalDelivery::Uncertain);
        let rejected = PersonalChannelError::from_server_code(
            "channel_preview_stale",
            409,
            true,
            true,
        );
        assert_eq!(rejected.delivery, PersonalDelivery::Rejected);
        let untyped = PersonalChannelError::from_http(
            anyhow::Error::new(crate::api_client::HttpStatusError {
                status: reqwest::StatusCode::CONFLICT,
                detail: "channel_preview_stale".into(),
            }),
            true,
        );
        assert_eq!(untyped.delivery, PersonalDelivery::Uncertain);
        assert_eq!(untyped.code, PersonalChannelCode::Protocol);
    }
    #[test]
    fn channel_display_keeps_private_diagnostics_out_of_read_and_uncertain_write_messages()
     {
        let detail = br#"{"error":{"code":"channel_internal","message":"private/request-detail"}}"#;
        for (write, delivery) in [
            (false, PersonalDelivery::ReadOnly),
            (true, PersonalDelivery::Uncertain),
        ] {
            let error =
                PersonalChannelError::from_server_response(503, write, detail);
            assert_eq!(error.delivery, delivery);
            assert_eq!(
                error.message.as_deref(),
                Some("private/request-detail")
            );
            assert!(!error.to_string().contains("private/"));
        }
    }

    #[test]
    fn arbitrary_server_text_never_becomes_display_copy_or_an_error_code() {
        let error = PersonalChannelError::from_server_code(
            "secret/path and server prose",
            500,
            false,
            false,
        );
        assert_eq!(error.code, PersonalChannelCode::Protocol);
        assert!(!error.to_string().contains("secret"));
        assert_eq!(error.delivery, PersonalDelivery::ReadOnly);
    }
}

/// Captured login lineage for personal reads and writes. Capture this handle
/// synchronously in the root adapter before queueing any asynchronous work.
#[derive(Clone)]
pub struct PersonalChannelApi {
    client: ApiClient,
    lineage: crate::api_client::NativeLineage,
}
impl std::fmt::Debug for PersonalChannelApi {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PersonalChannelApi").finish_non_exhaustive()
    }
}

/// Serialized once, including command and expected revisions. Retry this value;
/// a rejected retry cannot settle an earlier uncertain submission on its own.
#[derive(Clone)]
pub struct PreparedPersonal<T> {
    lineage: crate::api_client::NativeLineage,
    method: reqwest::Method,
    path: String,
    body: Vec<u8>,
    command_id: uuid::Uuid,
    response: std::marker::PhantomData<T>,
}
impl<T> std::fmt::Debug for PreparedPersonal<T> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PreparedPersonal")
            .field("command_id", &self.command_id)
            .finish_non_exhaustive()
    }
}
impl<T> PreparedPersonal<T> {
    pub fn command_id(&self) -> uuid::Uuid {
        self.command_id
    }
    /// Immutable bytes retained at first preparation, without credentials.
    pub fn body(&self) -> &[u8] {
        &self.body
    }
}

/// The finite command body stays finite; only the existing receipt envelope is
/// negotiated. Personal variants are never unwrapped into the finite port.
#[derive(Debug, Clone)]
pub struct FiniteObservationResponse {
    pub response: ChannelCommandResponse,
    pub receipt: ChannelCommandReceipt,
}

impl ApiClient {
    pub fn personal_channel_api(&self) -> PersonalResult<PersonalChannelApi> {
        let lineage = self
            .capture_personal_lineage()
            .map_err(personal_lineage_error)?;
        Ok(PersonalChannelApi {
            client: self.clone(),
            lineage,
        })
    }
}
fn personal_lineage_error(
    error: crate::history::HistoryError,
) -> PersonalChannelError {
    use crate::history::{Delivery, HistoryFailure};
    let code = match error.failure {
        HistoryFailure::Unsupported => PersonalChannelCode::Unsupported,
        HistoryFailure::Reauthentication | HistoryFailure::IdentityChanged => {
            PersonalChannelCode::Authentication
        }
        HistoryFailure::AccessDenied => PersonalChannelCode::AccessDenied,
        HistoryFailure::Unavailable => PersonalChannelCode::Transport,
        _ => PersonalChannelCode::Protocol,
    };
    // The existing helper does not preserve personal server codes/no-commit
    // proof. Conservatively retain uncertainty for dispatched HTTP mutations;
    // the owner-applied structured helper can improve this without fallback.
    let delivery = match error.delivery {
        Delivery::NotDispatched => PersonalDelivery::NotDispatched,
        Delivery::ReadOnly => PersonalDelivery::ReadOnly,
        Delivery::Rejected | Delivery::Uncertain => PersonalDelivery::Uncertain,
    };
    PersonalChannelError {
        code,
        delivery,
        status: error.status,
        message: None,
    }
}
impl PersonalChannelApi {
    /// Factual read of the saved command receipt on the existing POST route.
    /// An old-server refusal is not retried without this query.
    pub async fn execute_receipt_only(
        &self,
        prepared: &PreparedPersonal<NegotiatedChannelCommandResponse>,
    ) -> PersonalResult<NegotiatedChannelCommandResponse> {
        if !self.lineage.same(&prepared.lineage) {
            return Err(PersonalChannelError::protocol(
                PersonalDelivery::NotDispatched,
            ));
        }
        let response: NegotiatedChannelCommandResponse = self
            .client
            .personal_request(
                &prepared.lineage,
                prepared.method.clone(),
                &prepared.path,
                &[
                    ("personal_channels_version", "1".into()),
                    ("collection_source_version", "1".into()),
                    ("receipt_only_version", "1".into()),
                ],
                Some(&prepared.body),
                true,
            )
            .await?;
        if response.receipt.command_id != prepared.command_id()
            || !response.receipt.replayed
            || response.receipt.directive_current
            || response.mode.revision != response.receipt.mode_revision
            || response.session.is_some()
            || response.directive.is_some()
        {
            return Err(PersonalChannelError::protocol(
                PersonalDelivery::Uncertain,
            ));
        }
        Ok(response)
    }
    pub fn prepare_finite_command(
        &self,
        request: &ChannelCommandRequest,
    ) -> PersonalResult<PreparedPersonal<NegotiatedChannelCommandResponse>>
    {
        self.prepare(
            request.command_id,
            reqwest::Method::POST,
            "/api/v1/channel-mode/commands".into(),
            request,
        )
    }

    pub async fn execute_finite_command(
        &self,
        prepared: &PreparedPersonal<NegotiatedChannelCommandResponse>,
    ) -> PersonalResult<FiniteObservationResponse> {
        let response = self.execute(prepared).await?;
        if response.receipt.command_id != prepared.command_id() {
            return Err(PersonalChannelError::protocol(
                PersonalDelivery::Uncertain,
            ));
        }
        normalize_finite_command_response(response)
    }

    pub fn check_current(&self) -> PersonalResult<()> {
        self.client
            .check_native_lineage(
                &self.lineage,
                crate::history::Delivery::NotDispatched,
            )
            .map_err(personal_lineage_error)
    }
    async fn read<T: serde::de::DeserializeOwned>(
        &self,
        path: &str,
        negotiated: bool,
    ) -> PersonalResult<T> {
        let negotiation = [
            ("personal_channels_version", "1".to_owned()),
            ("collection_source_version", "1".to_owned()),
        ];
        let query = if negotiated { &negotiation[..] } else { &[] };
        self.read_query(path, query).await
    }
    async fn read_query<T: serde::de::DeserializeOwned>(
        &self,
        path: &str,
        query: &[(&str, String)],
    ) -> PersonalResult<T> {
        self.client
            .personal_request(
                &self.lineage,
                reqwest::Method::GET,
                path,
                query,
                None,
                false,
            )
            .await
    }
    /// Authorized collection browsing retains the same captured login lineage.
    pub async fn source_collections(
        &self,
        cursor: Option<&str>,
    ) -> PersonalResult<
        ferrex_core::api::types::collections::ListCollectionsResponse,
    > {
        let mut query = vec![
            ("limit", "50".into()),
            ("include_archived", "false".into()),
            ("include_item_counts", "true".into()),
        ];
        if let Some(cursor) = cursor {
            query.push(("cursor", cursor.to_owned()));
        }
        self.read_query(
            ferrex_core::api::routes::v1::collections::COLLECTION,
            &query,
        )
        .await
    }
    pub async fn source_collection(
        &self,
        id: ferrex_core::api::types::collections::CollectionId,
    ) -> PersonalResult<
        ferrex_core::api::types::collections::GetCollectionDetailResponse,
    > {
        self.read(
            &ferrex_core::api::routes::v1::collections::ITEM
                .replace("{collection_id}", &id.0.to_string()),
            false,
        )
        .await
    }
    /// Presentation summaries are validated against fresh server-owned access;
    /// denied/missing results stay absent and never become canonical Media.
    pub async fn source_series_names(
        &self,
        account_id: uuid::Uuid,
        media_ids: Vec<ferrex_model::MediaID>,
    ) -> PersonalResult<
        ferrex_core::api::types::media_cards::ResolveMediaCardsResponse,
    > {
        use ferrex_core::api::types::media_cards::*;
        let authority = self
            .client
            .native_content_access(&self.lineage, account_id)
            .map_err(|_| {
                PersonalChannelError::protocol(PersonalDelivery::ReadOnly)
            })?;
        if authority.server_id.is_nil() {
            return Err(PersonalChannelError::protocol(
                PersonalDelivery::ReadOnly,
            ));
        }
        let request = crate::media_cards::CardSummaryRequest {
            authority,
            wire: ResolveMediaCardsRequest {
                schema_version: MEDIA_CARDS_VERSION,
                request_id: uuid::Uuid::new_v4(),
                media_ids,
                expected: None,
            },
        };
        request.validate().map_err(|_| {
            PersonalChannelError::protocol(PersonalDelivery::ReadOnly)
        })?;
        let body = serde_json::to_vec(&request.wire).map_err(|_| {
            PersonalChannelError::protocol(PersonalDelivery::ReadOnly)
        })?;
        let wire = self
            .client
            .personal_request_bounded(
                &self.lineage,
                reqwest::Method::POST,
                ferrex_core::api::routes::v1::media::RESOLVE_CARDS,
                &[],
                Some(&body),
                false,
                MEDIA_CARDS_MAX_RESPONSE_BYTES,
            )
            .await?;
        let response = crate::media_cards::CardSummaryResponse {
            wire,
            session_fence: None,
        };
        request.validate_response(&response).map_err(|_| {
            PersonalChannelError::protocol(PersonalDelivery::ReadOnly)
        })?;
        self.check_current()?;
        Ok(response.wire)
    }
    fn prepare<T, P: serde::Serialize>(
        &self,
        command_id: uuid::Uuid,
        method: reqwest::Method,
        path: String,
        request: &P,
    ) -> PersonalResult<PreparedPersonal<T>> {
        self.check_current()?;
        if command_id.is_nil() {
            return Err(PersonalChannelError::protocol(
                PersonalDelivery::NotDispatched,
            ));
        }
        let body = serde_json::to_vec(request).map_err(|_| {
            PersonalChannelError::protocol(PersonalDelivery::NotDispatched)
        })?;
        if body.len() > 1024 * 1024 {
            return Err(PersonalChannelError::protocol(
                PersonalDelivery::NotDispatched,
            ));
        }
        Ok(PreparedPersonal {
            lineage: self.lineage.clone(),
            method,
            path,
            body,
            command_id,
            response: std::marker::PhantomData,
        })
    }
    pub async fn execute<T: serde::de::DeserializeOwned>(
        &self,
        prepared: &PreparedPersonal<T>,
    ) -> PersonalResult<T> {
        self.execute_as(prepared).await
    }

    async fn execute_as<T, R: serde::de::DeserializeOwned>(
        &self,
        prepared: &PreparedPersonal<T>,
    ) -> PersonalResult<R> {
        if !self.lineage.same(&prepared.lineage) {
            return Err(PersonalChannelError {
                code: PersonalChannelCode::Authentication,
                delivery: PersonalDelivery::NotDispatched,
                status: None,
                message: None,
            });
        }
        self.client
            .personal_request(
                &prepared.lineage,
                prepared.method.clone(),
                &prepared.path,
                &[
                    ("personal_channels_version", "1".to_owned()),
                    ("collection_source_version", "1".to_owned()),
                ],
                Some(&prepared.body),
                true,
            )
            .await
    }
    /// Exact additive signal; unknown or absent does not authorize boundaries.
    pub async fn receipt_only_supported(&self) -> PersonalResult<bool> {
        let capabilities = self.capabilities().await?;
        Ok(capabilities.schema_version == CHANNEL_SCHEMA_VERSION
            && capabilities.receipt_only_version == Some(1))
    }
    /// Reuse the protocol advertised to Following, detail watch context
    /// or the guide. Playback, receipts and writes use capabilities() and
    /// negotiate independently, even on the same login.
    pub async fn presentation_capabilities(
        &self,
    ) -> PersonalResult<ChannelCapabilities> {
        let generation = self.lineage.generation();
        let memo = &self.client.guide_capabilities;
        if let Some(caps) = memo.get(generation) {
            self.check_current()?;
            return Ok(caps);
        }
        self.capabilities().await
    }

    pub fn forget_presentation_capabilities(&self) {
        if self.check_current().is_ok() {
            self.client.guide_capabilities.invalidate();
        }
    }

    pub async fn capabilities(&self) -> PersonalResult<ChannelCapabilities> {
        // The receiver also probes this endpoint at login. A fresh
        // preflight can populate the presentation memo, never the reverse.
        let caps: ChannelCapabilities =
            self.read("/api/v1/channels/capabilities", false).await?;
        let generation = self.lineage.generation();
        let memo = &self.client.guide_capabilities;
        self.check_current()?;
        if caps.schema_version == CHANNEL_SCHEMA_VERSION
            && caps.directory_version == Some(CHANNEL_DIRECTORY_VERSION)
            && caps
                .personal_channels
                .as_ref()
                .is_some_and(|c| c.version == PERSONAL_CHANNELS_VERSION)
        {
            memo.store(generation, caps.clone());
        } else {
            memo.invalidate();
        }
        Ok(caps)
    }
    pub async fn standard_desktop_capabilities(
        &self,
    ) -> PersonalResult<Option<StandardDesktopChannelsCapabilityV1>> {
        let mut value: serde_json::Value = match self
            .read_query(
                "/api/v1/channels/standard-desktop/capabilities",
                &[("version", "1".into())],
            )
            .await
        {
            Ok(value) => value,
            Err(error) if error.status == Some(404) => return Ok(None),
            Err(error) => return Err(error),
        };
        if let Some(presets) = value
            .get_mut("presets")
            .and_then(serde_json::Value::as_array_mut)
        {
            presets.retain(|preset| {
                match preset.get("preset").and_then(serde_json::Value::as_str) {
                    Some("following" | "favorite_reruns") | None => true,
                    Some(_) => false,
                }
            });
        }
        let Some(mut capability): Option<StandardDesktopChannelsCapabilityV1> =
            standard_v1(value)?
        else {
            return Ok(None);
        };
        capability
            .presets
            .retain(|preset| preset.preset != ChannelPresetV1::Unknown);
        let known = capability
            .presets
            .iter()
            .map(|preset| preset.preset)
            .collect::<Vec<_>>();
        if known.len() > 2
            || known.iter().collect::<std::collections::HashSet<_>>().len()
                != known.len()
        {
            return Err(PersonalChannelError::protocol(
                PersonalDelivery::ReadOnly,
            ));
        }
        Ok(Some(capability))
    }
    /// Non-executable, captured-lineage read. No ticket/permit or inferred live
    /// playback state can be decoded through this summary DTO.
    pub async fn home_channel_summaries(
        &self,
        request: &HomeChannelSummariesRequestV1,
    ) -> PersonalResult<Option<HomeChannelSummariesV1>> {
        self.check_current()?;
        request.validate()?;
        let body = serde_json::to_vec(request).map_err(|_| {
            PersonalChannelError::protocol(PersonalDelivery::NotDispatched)
        })?;
        let value = match self
            .client
            .personal_request(
                &self.lineage,
                reqwest::Method::POST,
                "/api/v1/channels/home-summaries",
                &[
                    ("personal_channels_version", "1".into()),
                    ("collection_source_version", "1".into()),
                ],
                Some(&body),
                false,
            )
            .await
        {
            Ok(value) => value,
            Err(error) if error.status == Some(404) => return Ok(None),
            Err(error) => return Err(error),
        };
        let Some(response): Option<HomeChannelSummariesV1> =
            standard_v1(value)?
        else {
            return Ok(None);
        };
        response.validate_response(request)?;
        Ok(Some(response))
    }
    async fn feature_page<T: serde::de::DeserializeOwned>(
        &self,
        channel: uuid::Uuid,
        suffix: &str,
        limit: Option<u16>,
        cursor: Option<&str>,
        selection: bool,
    ) -> PersonalResult<Option<T>> {
        self.check_current()?;
        let maximum = if selection { 100 } else { 50 };
        if channel.is_nil() || limit.is_some_and(|n| n == 0 || n > maximum) {
            return Err(PersonalChannelError::protocol(
                PersonalDelivery::NotDispatched,
            ));
        }
        let mut query = vec![
            ("version", "1".into()),
            ("personal_channels_version", "1".into()),
            ("collection_source_version", "1".into()),
        ];
        if let Some(limit) = limit {
            query.push(("limit", limit.to_string()));
        }
        if let Some(cursor) = cursor {
            query.push(("cursor", cursor.to_owned()));
        }
        let value = match self
            .read_query(&format!("/api/v1/channels/{channel}/{suffix}"), &query)
            .await
        {
            Ok(value) => value,
            Err(error) if feature_fallback(&error, selection) => {
                return Ok(None);
            }
            Err(error) => return Err(error),
        };
        standard_v1(value)
    }
    pub async fn independent_selections(
        &self,
        channel: uuid::Uuid,
        limit: Option<u16>,
        cursor: Option<&str>,
    ) -> PersonalResult<Option<IndependentSelectionsV1>> {
        let Some(page): Option<IndependentSelectionsV1> = self
            .feature_page(
                channel,
                "independent-selections",
                limit,
                cursor,
                true,
            )
            .await?
        else {
            return Ok(None);
        };
        if page.channel_id != channel
            || page.definition_revision == 0
            || page.items.len() > usize::from(limit.unwrap_or(50))
            || !valid_selection_rows(&page.items)
        {
            return Err(PersonalChannelError::protocol(
                PersonalDelivery::ReadOnly,
            ));
        }
        Ok(Some(page))
    }
    pub async fn selection_preview(
        &self,
        request: &SelectionAwarePersonalPreviewRequestV1,
    ) -> PersonalResult<Option<SelectionAwarePersonalPreviewV1>> {
        self.check_current()?;
        request.validate()?;
        let body = serde_json::to_vec(request).map_err(|_| {
            PersonalChannelError::protocol(PersonalDelivery::NotDispatched)
        })?;
        let value = match self
            .client
            .personal_request(
                &self.lineage,
                reqwest::Method::POST,
                "/api/v1/channels/selection-preview",
                &[
                    ("version", "1".into()),
                    ("personal_channels_version", "1".into()),
                    ("collection_source_version", "1".into()),
                ],
                Some(&body),
                false,
            )
            .await
        {
            Ok(value) => value,
            Err(error) if feature_fallback(&error, true) => return Ok(None),
            Err(error) => return Err(error),
        };
        let Some(result): Option<SelectionAwarePersonalPreviewV1> =
            standard_v1(value)?
        else {
            return Ok(None);
        };
        if result.channel_id != request.preview.channel_id
            || result.expected_definition_revision
                != request.preview.expected_definition_revision
            || result.preview.channel_id != result.channel_id
            || result.preview.expected_definition_revision
                != result.expected_definition_revision
            || result.preview.schema_version != 2
            || result.preview.draft != request.preview.draft
            || result.preview.preview_id.is_nil()
            || result.preview.content_hash.is_empty()
            || !valid_selection_rows(&result.selections)
        {
            return Err(PersonalChannelError::protocol(
                PersonalDelivery::ReadOnly,
            ));
        }
        Ok(Some(result))
    }
    pub async fn channel_activity(
        &self,
        channel: uuid::Uuid,
        limit: Option<u16>,
        cursor: Option<&str>,
    ) -> PersonalResult<Option<ChannelActivityPageV1>> {
        let Some(page): Option<ChannelActivityPageV1> = self
            .feature_page(channel, "activity", limit, cursor, false)
            .await?
        else {
            return Ok(None);
        };
        if page.channel_id != channel
            || page.items.len() > usize::from(limit.unwrap_or(20))
            || page.items.iter().any(|item| !item.valid())
            || page
                .items
                .iter()
                .map(|item| item.event_id)
                .collect::<std::collections::HashSet<_>>()
                .len()
                != page.items.len()
        {
            return Err(PersonalChannelError::protocol(
                PersonalDelivery::ReadOnly,
            ));
        }
        Ok(Some(page))
    }
    /// Archive has no replay key. Send it once under the captured lineage
    /// and require an exact acknowledgement before invalidating the guide.
    pub async fn archive_personal(
        &self,
        id: uuid::Uuid,
        request: &ArchiveChannelRequest,
    ) -> PersonalResult<()> {
        self.check_current()?;
        let revision = request
            .expected_revision
            .checked_add(1)
            .filter(|_| !id.is_nil())
            .ok_or_else(|| {
                PersonalChannelError::protocol(PersonalDelivery::NotDispatched)
            })?;
        let body = serde_json::to_vec(request).map_err(|_| {
            PersonalChannelError::protocol(PersonalDelivery::NotDispatched)
        })?;
        let receipt: CollectionChannelArchiveReceipt = self
            .client
            .personal_request(
                &self.lineage,
                reqwest::Method::POST,
                &format!("/api/v1/channels/{id}/archive"),
                &[
                    ("personal_channels_version", "1".to_owned()),
                    ("collection_source_version", "1".to_owned()),
                ],
                Some(&body),
                true,
            )
            .await?;
        self.check_current()?;
        if receipt.channel_id != id
            || receipt.archived != request.archived
            || receipt.revision != revision
        {
            return Err(PersonalChannelError::protocol(
                PersonalDelivery::Uncertain,
            ));
        }
        Ok(())
    }

    /// The optional guide never starts a session. A route removed between
    /// negotiation and GET can use the original directory reads instead.
    pub async fn directory(
        &self,
    ) -> PersonalResult<Option<ChannelDirectoryV1>> {
        use ferrex_model::MediaID;
        let page: ChannelDirectoryV1 = match self
            .read_query(
                ferrex_core::api::routes::v1::channels::DIRECTORY,
                &[
                    ("version", CHANNEL_DIRECTORY_VERSION.to_string()),
                    (
                        "personal_channels_version",
                        PERSONAL_CHANNELS_VERSION.to_string(),
                    ),
                    (
                        "collection_source_version",
                        COLLECTION_SOURCE_VERSION.to_string(),
                    ),
                ],
            )
            .await
        {
            Ok(page) => page,
            Err(error) if error.status == Some(404) => {
                self.check_current()?;
                self.forget_presentation_capabilities();
                return Ok(None);
            }
            Err(error) => return Err(error),
        };
        self.check_current()?;
        let mut seen = std::collections::HashSet::new();
        if page.version != CHANNEL_DIRECTORY_VERSION
            || page.entries.iter().filter(|row| row.selected).count() > 1
            || page.entries.iter().any(|row| {
                row.id.is_nil()
                    || !seen.insert(row.id)
                    || match row.state {
                        ChannelDirectoryStateV1::Current {
                            media_id, ..
                        } => !matches!(
                            media_id,
                            MediaID::Movie(_) | MediaID::Episode(_)
                        ),
                        ChannelDirectoryStateV1::CollectionUnavailable
                        | ChannelDirectoryStateV1::Exhausted => {
                            row.kind != ChannelDirectoryKindV1::Finite
                        }
                        ChannelDirectoryStateV1::Waiting => {
                            row.kind == ChannelDirectoryKindV1::Finite
                        }
                        _ => false,
                    }
            })
        {
            return Err(PersonalChannelError::protocol(
                PersonalDelivery::NotDispatched,
            ));
        }
        Ok(Some(page))
    }

    pub async fn list(&self) -> PersonalResult<Vec<ChannelDocument>> {
        self.read("/api/v1/channels", true).await
    }
    pub async fn definition(
        &self,
        id: uuid::Uuid,
    ) -> PersonalResult<ChannelDocument> {
        self.read(&format!("/api/v1/channels/{id}"), true).await
    }
    pub async fn session(
        &self,
        id: uuid::Uuid,
    ) -> PersonalResult<ChannelSessionDocument> {
        self.read(&format!("/api/v1/channels/{id}/session"), true)
            .await
    }
    pub async fn mode(&self) -> PersonalResult<NegotiatedChannelModeResponse> {
        self.read("/api/v1/channel-mode", true).await
    }
    pub async fn forecast(
        &self,
        id: uuid::Uuid,
        limit: u16,
    ) -> PersonalResult<ChannelForecastV2> {
        if !(1..=50).contains(&limit) {
            return Err(PersonalChannelError::protocol(
                PersonalDelivery::NotDispatched,
            ));
        }
        self.read(
            &format!("/api/v1/channels/{id}/forecast?limit={limit}"),
            true,
        )
        .await
    }
    /// One viewer action, one planning request. A missing capability must
    /// never turn a normal search or editor visit into model work.
    pub async fn build_channel(
        &self,
        request: &builder::ChannelBuildRequest,
    ) -> PersonalResult<builder::ChannelBuildResponse> {
        if !request.valid() {
            return Err(PersonalChannelError::protocol(
                PersonalDelivery::NotDispatched,
            ));
        }
        if self.presentation_capabilities().await?.builder_version
            != Some(builder::CHANNEL_BUILDER_VERSION)
        {
            return Err(PersonalChannelError::unsupported());
        }
        let body = serde_json::to_vec(request).map_err(|_| {
            PersonalChannelError::protocol(PersonalDelivery::NotDispatched)
        })?;
        let response: builder::ChannelBuildResponse = self
            .client
            .personal_request_bounded(
                &self.lineage,
                reqwest::Method::POST,
                ferrex_core::api::routes::v1::channels::BUILD,
                &[],
                Some(&body),
                false,
                64 * 1024,
            )
            .await?;
        if !response.valid_for(request) {
            return Err(PersonalChannelError::protocol(
                PersonalDelivery::ReadOnly,
            ));
        }
        Ok(response)
    }
    pub async fn preview(
        &self,
        request: &PersonalChannelPreviewRequest,
    ) -> PersonalResult<PersonalChannelPreviewV2> {
        let bytes = serde_json::to_vec(request).map_err(|_| {
            PersonalChannelError::protocol(PersonalDelivery::NotDispatched)
        })?;
        self.client
            .personal_request(
                &self.lineage,
                reqwest::Method::POST,
                "/api/v1/channels/personal-preview",
                &[
                    ("personal_channels_version", "1".to_owned()),
                    ("collection_source_version", "1".to_owned()),
                ],
                Some(&bytes),
                false,
            )
            .await
    }
    pub fn prepare_save(
        &self,
        request: &SaveChannelRequest,
    ) -> PersonalResult<PreparedPersonal<ChannelDocument>> {
        self.prepare(
            request.command_id,
            reqwest::Method::POST,
            "/api/v1/channels".into(),
            request,
        )
    }
    pub fn prepare_update(
        &self,
        id: uuid::Uuid,
        request: &UpdateChannelRequest,
    ) -> PersonalResult<PreparedPersonal<ChannelDocument>> {
        self.prepare(
            request.command_id,
            reqwest::Method::PUT,
            format!("/api/v1/channels/{id}"),
            request,
        )
    }
    pub fn prepare_command(
        &self,
        request: &PersonalChannelCommandRequest,
    ) -> PersonalResult<PreparedPersonal<NegotiatedChannelCommandResponse>>
    {
        self.prepare(
            request.command_id,
            reqwest::Method::POST,
            "/api/v1/channel-mode/commands".into(),
            request,
        )
    }
    pub async fn execute_personal_command(
        &self,
        prepared: &PreparedPersonal<NegotiatedChannelCommandResponse>,
    ) -> PersonalResult<PersonalChannelCommandResponse> {
        normalize_personal_command_response(self.execute(prepared).await?)
    }
    pub async fn global_watch(
        &self,
        media_ids: Vec<ferrex_model::MediaID>,
    ) -> PersonalResult<ferrex_core::domain::watch::GlobalWatchResponse> {
        use ferrex_core::domain::watch::*;
        if media_ids.is_empty() || media_ids.len() > GLOBAL_WATCH_MAX_TARGETS {
            return Err(PersonalChannelError::protocol(
                PersonalDelivery::NotDispatched,
            ));
        }
        let bytes = serde_json::to_vec(&GlobalWatchQuery {
            version: GLOBAL_WATCH_VERSION,
            media_ids,
        })
        .map_err(|_| {
            PersonalChannelError::protocol(PersonalDelivery::NotDispatched)
        })?;
        self.client
            .personal_request(
                &self.lineage,
                reqwest::Method::POST,
                "/api/v1/watch/global/query",
                &[],
                Some(&bytes),
                false,
            )
            .await
    }
    pub async fn preview_bulk_watch(
        &self,
        request: &ferrex_core::domain::watch::BulkWatchPreviewRequest,
    ) -> PersonalResult<ferrex_core::domain::watch::BulkWatchResponse> {
        let bytes = serde_json::to_vec(request).map_err(|_| {
            PersonalChannelError::protocol(PersonalDelivery::NotDispatched)
        })?;
        self.client
            .personal_request(
                &self.lineage,
                reqwest::Method::POST,
                "/api/v1/watch/bulk/preview",
                &[],
                Some(&bytes),
                false,
            )
            .await
    }
    pub fn prepare_bulk_watch(
        &self,
        request: &ferrex_core::domain::watch::BulkWatchRequest,
    ) -> PersonalResult<
        PreparedPersonal<ferrex_core::domain::watch::BulkWatchResponse>,
    > {
        self.prepare(
            request.command_id,
            reqwest::Method::POST,
            "/api/v1/watch/bulk".into(),
            request,
        )
    }
    pub fn prepare_watch(
        &self,
        request: &ferrex_core::domain::watch::WatchCommandRequest,
    ) -> PersonalResult<
        PreparedPersonal<ferrex_core::domain::watch::WatchCommandResponse>,
    > {
        self.prepare(
            request.command_id,
            reqwest::Method::POST,
            "/api/v1/watch/commands".into(),
            request,
        )
    }
    pub fn prepare_follow(
        &self,
        request: &FollowChannelRequest,
    ) -> PersonalResult<PreparedPersonal<FollowChannelResponse>> {
        self.prepare(
            request.command_id,
            reqwest::Method::POST,
            "/api/v1/channels/follow".into(),
            request,
        )
    }
    pub async fn following(&self) -> PersonalResult<FollowingResponse> {
        self.read("/api/v1/channels/following", true).await
    }
    /// A standalone ordinary viewing. A channel's native host keeps using
    /// its ticket, while joined screens bind to an occurrence below.
    pub fn prepare_ordinary_viewing(
        &self,
        request: &ferrex_core::domain::watch::BeginOrdinaryViewingRequest,
    ) -> PersonalResult<
        PreparedPersonal<ferrex_core::domain::watch::OrdinaryViewingBinding>,
    > {
        self.prepare_viewing(request, None)
    }
    /// Capture the occurrence in the prepared request, including retries.
    pub fn prepare_viewing(
        &self,
        request: &ferrex_core::domain::watch::BeginOrdinaryViewingRequest,
        channel_occurrence: Option<uuid::Uuid>,
    ) -> PersonalResult<
        PreparedPersonal<ferrex_core::domain::watch::OrdinaryViewingBinding>,
    > {
        let mut path = String::from("/api/v1/watch/viewings");
        if let Some(id) = channel_occurrence {
            path.push_str(&format!("?channel_occurrence={id}"));
        }
        self.prepare(request.command_id, reqwest::Method::POST, path, request)
    }
    /// Identify the exact file before the decoder starts. Keep the original
    /// JSON unchanged for older servers and ordinary delivery recovery.
    pub fn prepare_file_viewing(
        &self,
        request: &ferrex_core::domain::watch::BeginOrdinaryViewingRequest,
        file_id: uuid::Uuid,
        resume_ms: Option<u64>,
    ) -> PersonalResult<
        PreparedPersonal<ferrex_core::domain::watch::OrdinaryViewingBinding>,
    > {
        let mut path = format!(
            "{}?cue_file_id={file_id}",
            ferrex_core::api::routes::v1::watch::VIEWINGS
        );
        if let Some(at) = resume_ms {
            path.push_str(&format!("&cue_resume_ms={at}"));
        }
        self.prepare(request.command_id, reqwest::Method::POST, path, request)
    }

    /// Read the server's optional bookmark and watch facts alongside Begin.
    /// Older servers and ordinary requests without a file return only a binding.
    pub async fn execute_viewing(
        &self,
        prepared: &PreparedPersonal<
            ferrex_core::domain::watch::OrdinaryViewingBinding,
        >,
    ) -> PersonalResult<(
        ferrex_core::domain::watch::OrdinaryViewingBinding,
        Option<ViewingConfirmation>,
    )> {
        #[derive(serde::Deserialize)]
        struct Receipt {
            #[serde(flatten)]
            binding: ferrex_core::domain::watch::OrdinaryViewingBinding,
            #[serde(default)]
            cue_resume_ms: serde_json::Value,
            #[serde(default)]
            cue_last_ms: serde_json::Value,
            item_revision: Option<u64>,
            completion_recorded: Option<bool>,
        }
        let receipt: Receipt = self.execute_as(prepared).await?;
        let cue_resume_ms = receipt.cue_resume_ms.as_u64();
        let cue_last_ms = receipt.cue_last_ms.as_u64();
        let confirmation = (cue_resume_ms.is_some()
            || cue_last_ms.is_some()
            || receipt.item_revision.is_some()
            || receipt.completion_recorded.is_some())
        .then_some(ViewingConfirmation {
            cue_resume_ms,
            cue_last_ms,
            item_revision: receipt.item_revision,
            completion_recorded: receipt.completion_recorded.unwrap_or(false),
        });
        Ok((receipt.binding, confirmation))
    }

    /// A paused player has no new position or sequence number.
    pub async fn renew_viewing(
        &self,
        binding: &ferrex_core::domain::watch::OrdinaryViewingBinding,
    ) -> PersonalResult<()> {
        let bytes = serde_json::to_vec(binding).map_err(|_| {
            PersonalChannelError::protocol(PersonalDelivery::NotDispatched)
        })?;
        let path = ferrex_core::api::routes::v1::watch::VIEWING_RENEW
            .replace("{viewing_id}", &binding.viewing_id.to_string());
        self.client
            .personal_optional::<()>(
                &self.lineage,
                reqwest::Method::POST,
                &path,
                &[],
                Some(&bytes),
                true,
                0,
            )
            .await?;
        Ok(())
    }

    /// The scene list is a separate, explicit reveal. Never fetch titles or
    /// thumbnails with a contextual skip prompt.
    pub async fn playback_cues(
        &self,
        file: uuid::Uuid,
        session: Option<uuid::Uuid>,
        scenes: bool,
    ) -> PersonalResult<Option<ferrex_model::playback::cues::PlaybackCues>>
    {
        let mut query = Vec::new();
        if let Some(session) = session {
            query.push(("session", session.to_string()));
        }
        if scenes {
            query.push(("scenes", "true".to_owned()));
        }
        let path = ferrex_core::api::routes::v1::stream::CUES
            .replace("{id}", &file.to_string());
        let answer = self
            .client
            .personal_optional(
                &self.lineage,
                reqwest::Method::GET,
                &path,
                &query,
                None,
                false,
                64 * 1024,
            )
            .await?;
        if let Some(map) = &answer
            && !ferrex_client_core::playback::cues::valid(
                map, file, session, scenes,
            )
        {
            return Err(PersonalChannelError::protocol(
                PersonalDelivery::ReadOnly,
            ));
        }
        Ok(answer)
    }

    /// A single explicit choice about an offered skip. No playback position,
    /// scene list or viewing history accompanies this request.
    pub async fn report_cue_timing(
        &self,
        file: uuid::Uuid,
        report: &ferrex_model::playback::cues::CueReport,
    ) -> PersonalResult<()> {
        if file.is_nil()
            || report.session.is_nil()
            || report.revision.is_nil()
            || report.offer_id.is_nil()
        {
            return Err(PersonalChannelError::protocol(
                PersonalDelivery::NotDispatched,
            ));
        }
        let bytes = serde_json::to_vec(report).map_err(|_| {
            PersonalChannelError::protocol(PersonalDelivery::NotDispatched)
        })?;
        let path = ferrex_core::api::routes::v1::stream::CUES
            .replace("{id}", &file.to_string());
        self.client
            .personal_optional::<()>(
                &self.lineage,
                reqwest::Method::POST,
                &path,
                &[],
                Some(&bytes),
                true,
                0,
            )
            .await?;
        Ok(())
    }

    pub fn prepare_ordinary_observation(
        &self,
        request: &ferrex_core::domain::watch::OrdinaryViewingObservationRequest,
    ) -> PersonalResult<
        PreparedPersonal<ferrex_core::domain::watch::OrdinaryViewingReceipt>,
    > {
        self.prepare(
            request.command_id,
            reqwest::Method::POST,
            format!(
                "/api/v1/watch/viewings/{}/observations",
                request.binding.viewing_id
            ),
            request,
        )
    }
}

/// Personal delivery is never unwrapped into the finite command port.
pub fn normalize_personal_command_response(
    response: NegotiatedChannelCommandResponse,
) -> PersonalResult<PersonalChannelCommandResponse> {
    let session = match response.session {
        None => None,
        Some(ChannelSessionDocument::Personal(session)) => Some(session),
        Some(ChannelSessionDocument::Finite(_)) => {
            return Err(PersonalChannelError::protocol(
                PersonalDelivery::Uncertain,
            ));
        }
    };
    let directive = match response.directive {
        None => None,
        Some(ChannelPlaybackDirective::Personal(ticket)) => Some(ticket),
        Some(ChannelPlaybackDirective::Finite(_)) => {
            return Err(PersonalChannelError::protocol(
                PersonalDelivery::Uncertain,
            ));
        }
    };
    Ok(PersonalChannelCommandResponse {
        mode: response.mode,
        session,
        directive,
        receipt: response.receipt,
    })
}

/// Personal delivery is never unwrapped into the finite command port.
#[derive(Debug, Default)]
pub struct PersonalChannelCommandPort {
    was_uncertain: bool,
    pub pending: Option<PersonalChannelCommandRequest>,
    delivered: std::collections::VecDeque<uuid::Uuid>,
    directive: Option<PersonalChannelPlaybackTicket>,
}
impl PersonalChannelCommandPort {
    pub fn begin(
        &mut self,
        request: PersonalChannelCommandRequest,
    ) -> PersonalResult<()> {
        if self.pending.is_some() || request.command_id.is_nil() {
            return Err(PersonalChannelError::protocol(
                PersonalDelivery::NotDispatched,
            ));
        }
        self.pending = Some(request);
        self.was_uncertain = false;
        Ok(())
    }
    /// True means the original request still needs exact retry/readback.
    pub fn observe_failure(&mut self, error: &PersonalChannelError) -> bool {
        if self.pending.as_ref().is_some_and(|request| {
            matches!(request.command, PersonalChannelCommand::Checkpoint { .. })
        }) {
            self.pending = None;
            self.was_uncertain = false;
            return false;
        }
        self.was_uncertain |= error.delivery == PersonalDelivery::Uncertain;
        if !self.was_uncertain
            && matches!(
                error.delivery,
                PersonalDelivery::NotDispatched | PersonalDelivery::Rejected
            )
        {
            self.pending = None;
        }
        self.pending.is_some()
    }
    pub fn acknowledge(
        &mut self,
        response: &PersonalChannelCommandResponse,
        current_mode_revision: u64,
    ) -> PersonalResult<bool> {
        let Some(request) = &self.pending else {
            return Ok(false);
        };
        if request.command_id != response.receipt.command_id {
            return Ok(false);
        }
        let may_load = matches!(
            request.command,
            PersonalChannelCommand::Start { .. }
                | PersonalChannelCommand::Resume { .. }
                | PersonalChannelCommand::AcquireIdle { .. }
                | PersonalChannelCommand::TakeOver { .. }
                | PersonalChannelCommand::Switch { .. }
                | PersonalChannelCommand::CompleteItem { .. }
                | PersonalChannelCommand::SkipTurn { .. }
                | PersonalChannelCommand::RetryCurrent { .. }
                | PersonalChannelCommand::NextItem { .. }
                | PersonalChannelCommand::PreviousItem { .. }
                | PersonalChannelCommand::ResumeRetained { .. }
        );
        if !may_load && response.directive.is_some() {
            return Err(PersonalChannelError::protocol(
                PersonalDelivery::Uncertain,
            ));
        }
        let executable = response.receipt.directive_current
            && response.receipt.mode_revision == response.mode.revision
            && response.mode.revision >= current_mode_revision;
        if executable {
            if let Some(ticket) = &response.directive {
                let valid = !ticket.ticket.directive_id.is_nil()
                    && !ticket.ticket.occurrence_id.is_nil()
                    && ticket.viewing_binding.version == 1
                    && !ticket.viewing_binding.viewing_id.is_nil()
                    && !ticket.viewing_binding.turn_id.is_nil()
                    && !ticket.viewing_binding.source_id.is_nil()
                    && ticket.viewing_binding.canonical_media_key.is_valid()
                    && response.mode.active_channel_id
                        == Some(ticket.ticket.channel_id)
                    && response.session.as_ref().is_some_and(|s| {
                        s.schema_version == 2
                            && s.channel_id == ticket.ticket.channel_id
                            && s.id == ticket.ticket.session_id
                            && s.ticket.as_ref() == Some(ticket)
                            && response.receipt.session_revision
                                == Some(s.revision)
                            && s.current_turn.as_ref().is_some_and(|turn| {
                                let binding = &ticket.viewing_binding;
                                turn.turn_id == binding.turn_id
                                    && turn.source_id == binding.source_id
                                    && turn.progress_policy
                                        == binding.progress_policy
                                    && turn
                                        .items
                                        .get(usize::from(s.item_index))
                                        .is_some_and(|item| {
                                            item.occurrence_id
                                                == ticket.ticket.occurrence_id
                                                && item.media_id
                                                    == ticket.ticket.media_id
                                                && item.viewing_id
                                                    == binding.viewing_id
                                                && item.canonical_media_key
                                                    == binding
                                                        .canonical_media_key
                                                && item.progress_policy
                                                    == binding.progress_policy
                                                && item.cursor_id
                                                    == binding.cursor_id
                                                && item.cursor_cycle
                                                    == binding.cursor_cycle
                                        })
                            })
                    });
                if !valid {
                    return Err(PersonalChannelError::protocol(
                        PersonalDelivery::Uncertain,
                    ));
                }
            }
        }
        self.pending = None;
        if executable {
            if let Some(ticket) = &response.directive {
                if !self.delivered.contains(&ticket.ticket.directive_id) {
                    self.delivered.push_back(ticket.ticket.directive_id);
                    if self.delivered.len() > 256 {
                        self.delivered.pop_front();
                    }
                    self.directive = Some(ticket.clone());
                }
            }
        }
        Ok(true)
    }
    /// Consumed only by the owner-reviewed personal playback adapter.
    pub fn take_personal_directive(
        &mut self,
    ) -> Option<PersonalChannelPlaybackTicket> {
        self.directive.take()
    }
}

#[cfg(test)]
mod personal_preview_transport_tests {
    use super::*;
    use ferrex_core::{
        api::types::{ApiResponse, collections::CollectionId},
        player_prelude::AuthToken,
    };
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use uuid::Uuid;

    #[tokio::test]
    async fn personal_preview_negotiates_saved_collection_sources() {
        let request = PersonalChannelPreviewRequest {
            channel_id: None,
            expected_definition_revision: None,
            draft: PersonalChannelDraft {
                title: "Saved collection channel".into(),
                source_order: SourceOrder::Ordered,
                turn_length: TurnLength::OneItem,
                sources: vec![SourceEntryDraft {
                    source_id: Uuid::from_u128(1),
                    source: PersonalChannelSource::Collection {
                        collection_id: CollectionId(Uuid::from_u128(2)),
                    },
                    collection_processing: CollectionProcessing::AfterTurn,
                    progress_policy: ChannelProgressPolicy::Ordinary,
                    independent_start: None,
                    caught_up: CaughtUpBehavior::Wait,
                }],
            },
        };
        let expected = PersonalChannelPreviewV2 {
            schema_version: 2,
            preview_id: Uuid::from_u128(3),
            expires_at: i64::MAX,
            content_hash: "fixture-preview".into(),
            channel_id: None,
            expected_definition_revision: None,
            draft: request.draft.clone(),
            source_evidence: vec![],
            initialization: vec![],
            forecast: ChannelForecastV2::default(),
            warnings: vec![],
        };
        let listener =
            tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let expected_request = request.clone();
        let response = expected.clone();
        let server = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut bytes = Vec::new();
            let body_start = loop {
                let mut chunk = [0; 4096];
                let count = stream.read(&mut chunk).await.unwrap();
                assert!(count > 0 && bytes.len() + count < 16_384);
                bytes.extend_from_slice(&chunk[..count]);
                if let Some(end) =
                    bytes.windows(4).position(|part| part == b"\r\n\r\n")
                {
                    let headers = String::from_utf8_lossy(&bytes[..end]);
                    let length = headers
                        .lines()
                        .find_map(|line| {
                            line.to_ascii_lowercase()
                                .strip_prefix("content-length:")
                                .and_then(|value| {
                                    value.trim().parse::<usize>().ok()
                                })
                        })
                        .unwrap();
                    if bytes.len() >= end + 4 + length {
                        break end + 4;
                    }
                }
            };
            let headers = String::from_utf8_lossy(&bytes[..body_start]);
            let mut line = headers.lines().next().unwrap().split_whitespace();
            assert_eq!(line.next(), Some("POST"));
            let target = reqwest::Url::parse(&format!(
                "http://fixture{}",
                line.next().unwrap()
            ))
            .unwrap();
            assert_eq!(target.path(), "/api/v1/channels/personal-preview");
            let received: PersonalChannelPreviewRequest =
                serde_json::from_slice(&bytes[body_start..]).unwrap();
            assert_eq!(received, expected_request);
            let query: std::collections::HashMap<_, _> =
                target.query_pairs().into_owned().collect();
            let negotiated = query
                .get("personal_channels_version")
                .map(String::as_str)
                == Some("1")
                && query.get("collection_source_version").map(String::as_str)
                    == Some("1");
            let (status, body) = if negotiated {
                (
                    200,
                    serde_json::to_string(&ApiResponse::success(response))
                        .unwrap(),
                )
            } else {
                (
                    409,
                    serde_json::json!({"error": {
                        "code": "channel_source_upgrade_required",
                        "status": 409, "delivery": "rejected"
                    }})
                    .to_string(),
                )
            };
            stream.write_all(format!(
                "HTTP/1.1 {status} Fixture\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()
            ).as_bytes()).await.unwrap();
        });
        let client = ApiClient::new(format!("http://{address}"));
        client
            .set_token(Some(AuthToken {
                access_token: "fixture-access".into(),
                refresh_token: "fixture-refresh".into(),
                expires_in: 3600,
                session_id: None,
                device_session_id: None,
                user_id: None,
                scope: Default::default(),
            }))
            .await;
        let api = client.personal_channel_api().unwrap();
        let result = tokio::time::timeout(
            std::time::Duration::from_secs(5),
            api.preview(&request),
        )
        .await
        .expect("preview transport timed out");
        assert_eq!(result.unwrap(), expected);
        tokio::time::timeout(std::time::Duration::from_secs(5), server)
            .await
            .expect("preview fixture did not finish")
            .unwrap();
    }
}

#[cfg(test)]
mod personal_command_tests {
    use super::*;
    use uuid::Uuid;
    fn runtime_wire_response(
        directive: Option<ChannelPlaybackDirective>,
    ) -> NegotiatedChannelCommandResponse {
        NegotiatedChannelCommandResponse {
            mode: ChannelMode::default(),
            session: None,
            directive,
            receipt: ChannelCommandReceipt {
                command_id: Uuid::new_v4(),
                mode_revision: 0,
                session_revision: None,
                replayed: false,
                directive_current: false,
            },
        }
    }
    fn runtime_wire_ticket() -> PersonalChannelPlaybackTicket {
        PersonalChannelPlaybackTicket {
            ticket: ChannelPlaybackTicket {
                directive_id: Uuid::new_v4(),
                channel_id: Uuid::new_v4(),
                session_id: Uuid::new_v4(),
                occurrence_id: Uuid::new_v4(),
                server_generation: 1,
                lease_epoch: None,
                media_id: ferrex_model::MediaID::default(),
                resume_position_ms: 42,
            },
            viewing_binding: ChannelViewingBinding {
                version: 1,
                turn_id: Uuid::new_v4(),
                source_id: Uuid::new_v4(),
                viewing_id: Uuid::new_v4(),
                canonical_media_key: CanonicalMediaKey::Movie {
                    provider: CanonicalProvider::Tmdb,
                    movie_id: 1,
                },
                progress_policy: ChannelProgressPolicy::Independent,
                cursor_id: Some(Uuid::new_v4()),
                cursor_cycle: Some(2),
            },
        }
    }
    #[test]
    fn personal_runtime_wire_decodes_tagged_ticket_without_policy_loss() {
        let ticket = runtime_wire_ticket();
        let bytes = serde_json::to_vec(&runtime_wire_response(Some(
            ChannelPlaybackDirective::Personal(ticket.clone()),
        )))
        .unwrap();
        let wire: NegotiatedChannelCommandResponse =
            serde_json::from_slice(&bytes).unwrap();
        let local = normalize_personal_command_response(wire).unwrap();
        assert_eq!(local.directive, Some(ticket));
        let mut loss: serde_json::Value =
            serde_json::from_slice(&bytes).unwrap();
        loss["directive"]["ticket"]
            .as_object_mut()
            .unwrap()
            .remove("viewing_binding");
        assert!(
            serde_json::from_value::<NegotiatedChannelCommandResponse>(loss)
                .is_err()
        );
    }
    #[test]
    fn personal_runtime_wire_rejects_finite_and_accepts_no_directive_exit() {
        let finite = runtime_wire_response(Some(
            ChannelPlaybackDirective::Finite(runtime_wire_ticket().ticket),
        ));
        assert_eq!(
            normalize_personal_command_response(finite)
                .unwrap_err()
                .delivery,
            PersonalDelivery::Uncertain
        );
        let exit =
            normalize_personal_command_response(runtime_wire_response(None))
                .unwrap();
        assert!(exit.session.is_none());
        assert!(exit.directive.is_none());
    }
    #[test]
    fn personal_ticket_requires_binding_and_finite_ticket_bytes_stay_finite() {
        let ticket = ChannelPlaybackTicket {
            directive_id: Uuid::new_v4(),
            channel_id: Uuid::new_v4(),
            session_id: Uuid::new_v4(),
            occurrence_id: Uuid::new_v4(),
            server_generation: 1,
            lease_epoch: None,
            media_id: ferrex_model::MediaID::default(),
            resume_position_ms: 0,
        };
        let bytes = serde_json::to_vec(&ticket).unwrap();
        assert!(
            serde_json::from_slice::<ChannelPlaybackTicket>(&bytes).is_ok()
        );
        assert!(
            serde_json::from_slice::<PersonalChannelPlaybackTicket>(&bytes)
                .is_err()
        );
    }
    #[test]
    fn item_navigation_and_retained_resume_replay_resolve_original_without_loading_historical_directive()
     {
        let ticket = runtime_wire_ticket();
        for command in [
            PersonalChannelCommand::NextItem {
                ticket: ticket.clone(),
                observation: None,
            },
            PersonalChannelCommand::PreviousItem {
                ticket: ticket.clone(),
                observation: None,
            },
            PersonalChannelCommand::ResumeRetained {
                ticket: ticket.clone(),
            },
        ] {
            let request = PersonalChannelCommandRequest {
                command_id: Uuid::new_v4(),
                expected_mode_revision: 1,
                expected_session_revision: Some(1),
                expected_definition_revision: None,
                device_id: Uuid::new_v4(),
                command,
            };
            let mut port = PersonalChannelCommandPort::default();
            port.begin(request.clone()).unwrap();
            assert!(port.observe_failure(&PersonalChannelError::protocol(
                PersonalDelivery::Uncertain
            )));
            assert_eq!(port.pending.as_ref(), Some(&request));
            let mut wire = runtime_wire_response(Some(
                ChannelPlaybackDirective::Personal(ticket.clone()),
            ));
            wire.receipt.command_id = request.command_id;
            wire.receipt.replayed = true;
            let response = normalize_personal_command_response(wire).unwrap();
            assert!(port.acknowledge(&response, 1).unwrap());
            assert!(port.pending.is_none());
            assert!(
                port.take_personal_directive().is_none(),
                "historical receipt settles uncertainty without replaying its old native directive"
            );
        }
    }
    #[test]
    fn uncertain_checkpoint_does_not_block_skip_or_eof() {
        let ticket = runtime_wire_ticket();
        let observation = PersonalChannelPlaybackObservation {
            ticket: ticket.clone(),
            local_engine_generation: 1,
            event_sequence: 2,
            position_ms: 42,
            duration_ms: Some(100),
        };
        let request = |command| PersonalChannelCommandRequest {
            command_id: Uuid::new_v4(),
            expected_mode_revision: 1,
            expected_session_revision: Some(1),
            expected_definition_revision: Some(1),
            device_id: Uuid::new_v4(),
            command,
        };
        for next in [
            PersonalChannelCommand::SkipTurn {
                ticket: ticket.clone(),
                observation: Some(observation.clone()),
            },
            PersonalChannelCommand::CompleteItem {
                ticket: ticket.clone(),
                observation: observation.clone(),
                reason: PersonalCompletionReason::Eof,
            },
        ] {
            let mut port = PersonalChannelCommandPort::default();
            port.begin(request(PersonalChannelCommand::Checkpoint {
                observation: observation.clone(),
            }))
            .unwrap();
            assert!(!port.observe_failure(&PersonalChannelError::protocol(
                PersonalDelivery::Uncertain
            )));
            assert!(port.pending.is_none());
            port.begin(request(next)).unwrap();
            assert!(port.pending.is_some());
        }
    }
    #[test]
    fn rejected_retry_cannot_discard_an_uncertain_personal_command() {
        let request = PersonalChannelCommandRequest {
            command_id: Uuid::new_v4(),
            expected_mode_revision: 0,
            expected_session_revision: None,
            expected_definition_revision: Some(1),
            device_id: Uuid::new_v4(),
            command: PersonalChannelCommand::Start {
                channel_id: Uuid::new_v4(),
            },
        };
        let mut port = PersonalChannelCommandPort::default();
        port.begin(request.clone()).unwrap();
        assert!(port.observe_failure(&PersonalChannelError::protocol(
            PersonalDelivery::Uncertain
        )));
        assert!(
            port.observe_failure(&PersonalChannelError::from_server_code(
                "channel_preview_stale",
                409,
                true,
                true
            ))
        );
        assert_eq!(port.pending.as_ref(), Some(&request));
        let mut definite = PersonalChannelCommandPort::default();
        definite.begin(request).unwrap();
        assert!(
            !definite.observe_failure(&PersonalChannelError::unsupported())
        );
    }
}

#[cfg(test)]
mod standard_channel_tests {
    use super::*;
    use ferrex_core::{api::types::ApiResponse, player_prelude::AuthToken};
    use ferrex_model::{MediaID, MovieID};
    use std::time::Duration;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use uuid::Uuid;

    async fn authenticated(base: String) -> ApiClient {
        let client = ApiClient::new(base);
        client
            .set_token(Some(AuthToken {
                access_token: "fixture-access".into(),
                refresh_token: "fixture-refresh".into(),
                expires_in: 3600,
                session_id: None,
                device_session_id: None,
                user_id: None,
                scope: Default::default(),
            }))
            .await;
        client
    }
    // Every accept/read/write and join has a deadline, including failing clients.
    async fn fixture(
        status: u16,
        payload: serde_json::Value,
    ) -> (
        ApiClient,
        PersonalChannelApi,
        tokio::task::JoinHandle<Vec<u8>>,
    ) {
        let listener =
            tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            tokio::time::timeout(Duration::from_secs(5), async move {
                let (mut stream, _) = listener.accept().await.unwrap();
                let mut bytes = Vec::new();
                loop {
                    let mut chunk = [0; 4096];
                    let count = stream.read(&mut chunk).await.unwrap();
                    assert!(count > 0 && bytes.len() + count <= 32_768);
                    bytes.extend_from_slice(&chunk[..count]);
                    if let Some(end) = bytes.windows(4).position(|part| part == b"\r\n\r\n") {
                        let headers = String::from_utf8_lossy(&bytes[..end]);
                        let length = headers.lines().find_map(|line| {
                            line.to_ascii_lowercase().strip_prefix("content-length:")
                                .and_then(|value| value.trim().parse::<usize>().ok())
                        }).unwrap_or(0);
                        if bytes.len() == end + 4 + length { break; }
                    }
                }
                let body = if status == 200 {
                    serde_json::to_string(&ApiResponse::success(payload)).unwrap()
                } else { payload.to_string() };
                stream.write_all(format!(
                    "HTTP/1.1 {status} Fixture\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()
                ).as_bytes()).await.unwrap();
                bytes
            }).await.expect("bounded standard-channel fixture")
        });
        let client = authenticated(format!("http://{address}")).await;
        let api = client.personal_channel_api().unwrap();
        (client, api, server)
    }
    async fn received(server: tokio::task::JoinHandle<Vec<u8>>) -> Vec<u8> {
        tokio::time::timeout(Duration::from_secs(5), server)
            .await
            .expect("bounded fixture join")
            .unwrap()
    }

    #[tokio::test]
    async fn channel_begin_sends_the_admitted_occurrence() {
        use ferrex_core::domain::watch::{
            BeginOrdinaryViewingRequest, OrdinaryViewingStartIntent,
        };
        let (_, api, server) = fixture(
            409,
            serde_json::json!({"error":{
                "code":"watch_channel_play_changed",
                "message":"watch_channel_play_changed",
                "status":409,
                "delivery":"rejected"
            }}),
        )
        .await;
        let occurrence = Uuid::new_v4();
        let begin = BeginOrdinaryViewingRequest {
            command_id: Uuid::new_v4(),
            media_id: MediaID::Movie(MovieID(Uuid::new_v4())),
            intent: OrdinaryViewingStartIntent::Resume,
            resume_viewing_id: None,
        };
        let screen = api.prepare_viewing(&begin, Some(occurrence)).unwrap();
        let plain = api.prepare_ordinary_viewing(&begin).unwrap();
        let file = Uuid::new_v4();
        let identified = api.prepare_file_viewing(&begin, file, None).unwrap();
        assert_eq!(identified.body(), plain.body());
        assert_eq!(
            identified.path,
            format!("/api/v1/watch/viewings?cue_file_id={file}")
        );
        assert_eq!(screen.body(), plain.body());
        assert!(!plain.path.contains("channel_occurrence"));
        let retry = screen.clone();
        let error = api.execute(&retry).await.unwrap_err();
        assert_eq!(error.status, Some(409));
        assert_eq!(error.delivery, PersonalDelivery::Rejected);
        assert!(error.to_string().contains("Open the channel again"));
        let incomplete = PersonalChannelError::from_server_response(
            409,
            true,
            br#"{"error":{"code":"watch_channel_play_changed"}}"#,
        );
        assert_eq!(incomplete.delivery, PersonalDelivery::Uncertain);
        let bytes = received(server).await;
        let line = String::from_utf8_lossy(&bytes);
        let request = line.lines().next().unwrap();
        assert!(request.starts_with("POST /api/v1/watch/viewings?"));
        assert!(request.contains(&format!("channel_occurrence={occurrence}")));
    }
    #[tokio::test]
    async fn ordinary_cue_read_keeps_scene_destinations_opt_in_and_rejects_stale_sessions()
     {
        let file = Uuid::new_v4();
        let session = Uuid::new_v4();
        let payload = serde_json::json!({
            "version": 1, "file_id": file, "session": session, "revision": Uuid::new_v4(),
            "duration_ms": 100_000, "scene_hint": false, "offers": [],
            "scenes": [{"id": Uuid::new_v4(), "target_ms": 89_200,
                        "onset_ms": 90_000, "end_ms": 91_000}]
        });
        for (asked, plan, ok) in [
            (false, session, false),
            (true, session, true),
            (true, Uuid::new_v4(), false),
        ] {
            let (_, api, server) = fixture(200, payload.clone()).await;
            let result = api.playback_cues(file, Some(plan), asked).await;
            assert_eq!(result.is_ok(), ok);
            let bytes = received(server).await;
            let request =
                std::str::from_utf8(&bytes).unwrap().lines().next().unwrap();
            assert!(request.starts_with(&format!(
                "GET /api/v1/stream/{file}/cues?session={plan}"
            )));
            assert_eq!(request.contains("scenes=true"), asked);
        }
        let (_, api, server) = fixture(204, serde_json::Value::Null).await;
        assert_eq!(api.playback_cues(file, None, false).await.unwrap(), None);
        let bytes = received(server).await;
        let line = std::str::from_utf8(&bytes).unwrap().lines().next().unwrap();
        assert!(!line.contains("session") && !line.contains("scenes"));
    }

    #[tokio::test]
    async fn timing_report_contains_only_the_explicit_issue_and_cue_identity() {
        use ferrex_model::playback::cues::{CueReport, TimingIssue};
        let file = Uuid::new_v4();
        for (issue, name, status) in [
            (TimingIssue::TooEarly, "too_early", 204),
            (TimingIssue::TooLate, "too_late", 204),
            (TimingIssue::MissedScene, "missed_scene", 204),
            (TimingIssue::MissedScene, "missed_scene", 409),
            (TimingIssue::TooLate, "too_late", 200),
        ] {
            let report = CueReport {
                session: Uuid::new_v4(),
                revision: Uuid::new_v4(),
                offer_id: Uuid::new_v4(),
                issue,
            };
            let (_, api, server) =
                fixture(status, serde_json::Value::Null).await;
            let error = api
                .report_cue_timing(Uuid::nil(), &report)
                .await
                .unwrap_err();
            assert_eq!(error.delivery, PersonalDelivery::NotDispatched);
            let result = api.report_cue_timing(file, &report).await;
            assert_eq!(result.is_ok(), status == 204);
            let bytes = received(server).await;
            let (headers, body) = std::str::from_utf8(&bytes)
                .unwrap()
                .split_once("\r\n\r\n")
                .unwrap();
            assert_eq!(
                headers.lines().next().unwrap(),
                format!("POST /api/v1/stream/{file}/cues HTTP/1.1")
            );
            assert_eq!(
                serde_json::from_str::<serde_json::Value>(body).unwrap(),
                serde_json::json!({
                    "session": report.session,
                    "revision": report.revision,
                    "offer_id": report.offer_id,
                    "issue": name,
                }),
            );
        }
    }

    fn file_viewing() -> ferrex_core::domain::watch::OrdinaryViewingBinding {
        ferrex_core::domain::watch::OrdinaryViewingBinding {
            version: 1,
            viewing_id: Uuid::new_v4(),
            media_id: MediaID::Movie(MovieID(Uuid::new_v4())),
            canonical_media_key: CanonicalMediaKey::Movie {
                provider: ferrex_model::channels::CanonicalProvider::Tmdb,
                movie_id: 99,
            },
            device_id: Uuid::new_v4(),
            delivery_id: Uuid::new_v4(),
            server_generation: 1,
            revision: 2,
            progress_policy: ChannelProgressPolicy::Ordinary,
        }
    }

    #[tokio::test]
    async fn ordinary_protected_resume_is_only_an_optional_begin_echo() {
        use ferrex_core::domain::watch::{
            BeginOrdinaryViewingRequest, OrdinaryViewingStartIntent,
        };
        let binding = file_viewing();
        let file = Uuid::new_v4();
        let begin = BeginOrdinaryViewingRequest {
            command_id: Uuid::new_v4(),
            media_id: binding.media_id,
            intent: OrdinaryViewingStartIntent::Resume,
            resume_viewing_id: None,
        };
        for (echo, last) in [
            (None, None),
            (Some(7_150_000_u64), None),
            (None, Some(7_150_000_u64)),
        ] {
            let mut payload = serde_json::to_value(&binding).unwrap();
            if let Some(at) = echo {
                payload["cue_resume_ms"] = serde_json::json!(at);
            }
            if let Some(at) = last {
                payload["cue_last_ms"] = serde_json::json!(at);
            }
            let (_, api, server) = fixture(200, payload).await;
            let prepared = api
                .prepare_file_viewing(&begin, file, Some(7_150_000))
                .unwrap();
            let (response, confirmed) =
                api.execute_viewing(&prepared).await.unwrap();
            assert_eq!(response, binding);
            assert_eq!(confirmed.and_then(|c| c.cue_resume_ms), echo);
            assert_eq!(confirmed.and_then(|c| c.cue_last_ms), last);
            assert_eq!(confirmed.is_some(), echo.or(last).is_some());
            let bytes = received(server).await;
            let (headers, body) = std::str::from_utf8(&bytes)
                .unwrap()
                .split_once("\r\n\r\n")
                .unwrap();
            assert!(headers.starts_with(&format!(
                "POST /api/v1/watch/viewings?cue_file_id={file}&cue_resume_ms=7150000"
            )));
            assert_eq!(
                serde_json::from_str::<serde_json::Value>(body).unwrap(),
                serde_json::to_value(&begin).unwrap()
            );
        }
    }

    #[tokio::test]
    async fn begin_observes_a_previous_completion_without_a_resume_echo() {
        use ferrex_core::domain::watch::{
            BeginOrdinaryViewingRequest, OrdinaryViewingStartIntent,
        };
        let binding = file_viewing();
        let mut payload = serde_json::to_value(&binding).unwrap();
        payload["completion_recorded"] = serde_json::json!(true);
        payload["item_revision"] = serde_json::json!(43);
        let (_, api, server) = fixture(200, payload).await;
        let begin = BeginOrdinaryViewingRequest {
            command_id: Uuid::new_v4(),
            media_id: binding.media_id,
            intent: OrdinaryViewingStartIntent::Resume,
            resume_viewing_id: Some(binding.viewing_id),
        };
        let prepared = api
            .prepare_file_viewing(&begin, Uuid::new_v4(), None)
            .unwrap();
        let (response, confirmation) =
            api.execute_viewing(&prepared).await.unwrap();
        assert_eq!(response, binding);
        assert_eq!(
            confirmation,
            Some(ViewingConfirmation {
                cue_resume_ms: None,
                cue_last_ms: None,
                item_revision: Some(43),
                completion_recorded: true,
            })
        );
        let _ = received(server).await;
    }

    #[tokio::test]
    async fn ordinary_renew_contains_the_binding_only() {
        let binding = file_viewing();
        let (_, api, server) = fixture(204, serde_json::Value::Null).await;
        api.renew_viewing(&binding).await.unwrap();
        let bytes = received(server).await;
        let (headers, body) = std::str::from_utf8(&bytes)
            .unwrap()
            .split_once("\r\n\r\n")
            .unwrap();
        assert!(headers.starts_with(&format!(
            "POST /api/v1/watch/viewings/{}/renew",
            binding.viewing_id
        )));
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(body).unwrap(),
            serde_json::to_value(binding).unwrap()
        );
    }

    fn summary() -> HomeChannelSummariesV1 {
        HomeChannelSummariesV1 {
            version: 1,
            mode: ChannelMode::default(),
            unavailable_channel_ids: vec![],
            cards: vec![HomeChannelSummaryV1 {
                channel_id: Uuid::from_u128(101),
                kind: ChannelSummaryKindV1::Personal,
                title: "A renamed empty Following channel".into(),
                definition_revision: 9,
                session_id: Uuid::from_u128(102),
                session_revision: 7,
                server_state: ChannelSummaryServerStateV1::Personal(
                    PersonalSessionStatus::Paused,
                ),
                follow_role: Some(ChannelFollowRole::NormalPersonal),
                source_count: 0,
                future_empty: true,
                preview_revision: None,
                preview_stale: true,
                current: Some(ChannelSummaryItemV1 {
                    media_id: MediaID::Movie(MovieID(Uuid::from_u128(103))),
                    canonical_media_key: Some(CanonicalMediaKey::Movie {
                        provider:
                            ferrex_model::channels::CanonicalProvider::Tmdb,
                        movie_id: 42,
                    }),
                    title: "Committed current".into(),
                    occurrence_id: Some(Uuid::from_u128(104)),
                    turn_id: Some(Uuid::from_u128(105)),
                    source_id: Some(Uuid::from_u128(106)),
                }),
                next_preview: None,
            }],
        }
    }
    fn request() -> HomeChannelSummariesRequestV1 {
        HomeChannelSummariesRequestV1 {
            version: 1,
            channel_ids: vec![Uuid::from_u128(101)],
        }
    }
    #[tokio::test]
    async fn standard_channel_capability_absent_unknown_and_future_presets_fall_back()
     {
        for (status, payload, count) in [
            (
                404,
                serde_json::json!({"error": {"code":"not_found"}}),
                None,
            ),
            (
                200,
                serde_json::json!({"version":2,"unrecognized":"future schema"}),
                None,
            ),
            (200, serde_json::json!({"presets":[]}), None),
            (
                200,
                serde_json::json!({"version":1,"presets":[
                {"preset":"future_preset","future_fields":["not v1"]},
                {"preset":"following","source_order":"shuffled_rounds","turn_length":{"kind":"one_item"},
                 "source_defaults":{"progress_policy":"ordinary","independent_start":null,
                    "caught_up":"wait","collection_processing":"after_episode"}}
            ],"home_summaries_version":1,"independent_selection_version":2,"recent_activity_version":null}),
                Some(1),
            ),
        ] {
            let (_, api, server) = fixture(status, payload).await;
            let result = tokio::time::timeout(
                Duration::from_secs(5),
                api.standard_desktop_capabilities(),
            )
            .await
            .expect("capability read")
            .unwrap();
            assert_eq!(result.as_ref().map(|cap| cap.presets.len()), count);
            let bytes = received(server).await;
            let line = String::from_utf8_lossy(&bytes);
            assert!(line.starts_with(
                "GET /api/v1/channels/standard-desktop/capabilities?version=1 "
            ));
            assert!(
                line.to_ascii_lowercase()
                    .contains("authorization: bearer fixture-access")
            );
        }
    }
    #[tokio::test]
    async fn standard_channel_known_malformed_capability_is_a_read_failure() {
        // Known-version errors cannot masquerade as absent support.
        let descriptor = serde_json::json!({
            "preset":"following","source_order":"shuffled_rounds","turn_length":{"kind":"one_item"},
            "source_defaults":{"progress_policy":"ordinary","independent_start":null,
                "caught_up":"wait","collection_processing":"after_episode"}
        });
        for payload in [
            serde_json::json!({"version":1,"presets":[descriptor.clone(), descriptor]}),
            serde_json::json!({"version":1,"presets":"invalid"}),
            serde_json::json!({"version":1,"presets":[{}]}),
            serde_json::json!({"version":1,"presets":[],"ticket":{"directive_id":"unexpected"}}),
        ] {
            let (_, api, server) = fixture(200, payload).await;
            let error = tokio::time::timeout(
                Duration::from_secs(5),
                api.standard_desktop_capabilities(),
            )
            .await
            .unwrap()
            .unwrap_err();
            assert_eq!(error.code, PersonalChannelCode::Protocol);
            assert_eq!(error.delivery, PersonalDelivery::ReadOnly);
            received(server).await;
        }
    }
    #[tokio::test]
    async fn standard_channel_home_read_negotiates_exact_ids_and_retains_committed_empty_current()
     {
        let mut expected = summary();
        let denied = Uuid::from_u128(201);
        expected.unavailable_channel_ids.push(denied);
        let mut input = request();
        input.channel_ids.push(denied);
        let (_, api, server) =
            fixture(200, serde_json::to_value(&expected).unwrap()).await;
        let result = tokio::time::timeout(
            Duration::from_secs(5),
            api.home_channel_summaries(&input),
        )
        .await
        .unwrap()
        .unwrap()
        .unwrap();
        assert_eq!(result, expected);
        let bytes = received(server).await;
        let start = bytes
            .windows(4)
            .position(|part| part == b"\r\n\r\n")
            .unwrap()
            + 4;
        let headers = String::from_utf8_lossy(&bytes[..start]);
        let mut line = headers.lines().next().unwrap().split_whitespace();
        assert_eq!(line.next(), Some("POST"));
        let target = reqwest::Url::parse(&format!(
            "http://fixture{}",
            line.next().unwrap()
        ))
        .unwrap();
        assert_eq!(target.path(), "/api/v1/channels/home-summaries");
        let query: std::collections::HashMap<_, _> =
            target.query_pairs().into_owned().collect();
        assert_eq!(query.len(), 2);
        assert_eq!(
            query.get("personal_channels_version").map(String::as_str),
            Some("1")
        );
        assert_eq!(
            query.get("collection_source_version").map(String::as_str),
            Some("1")
        );
        assert_eq!(
            serde_json::from_slice::<HomeChannelSummariesRequestV1>(
                &bytes[start..]
            )
            .unwrap(),
            input
        );
        assert!(
            result.cards[0].future_empty && result.cards[0].current.is_some()
        );
        assert_eq!(
            serde_json::to_value(result.cards[0].server_state).unwrap(),
            serde_json::json!({"personal":"paused"})
        );
    }
    #[tokio::test]
    async fn standard_channel_home_unknown_version_and_missing_route_are_optional()
     {
        for (status, payload) in [
            (404, serde_json::json!({"error":{"code":"not_found"}})),
            (
                200,
                serde_json::json!({"version":2,"ticket":"unknown schema ignored"}),
            ),
        ] {
            let (_, api, server) = fixture(status, payload).await;
            assert!(
                tokio::time::timeout(
                    Duration::from_secs(5),
                    api.home_channel_summaries(&request())
                )
                .await
                .unwrap()
                .unwrap()
                .is_none()
            );
            received(server).await;
        }
    }
    #[tokio::test]
    async fn standard_channel_home_malformed_partition_or_execution_data_is_read_only()
     {
        let value = serde_json::to_value(summary()).unwrap();
        let mut execution = value.clone();
        execution["cards"][0]["ticket"] = serde_json::json!({});
        let mut wrong_kind = value.clone();
        wrong_kind["cards"][0]["kind"] = serde_json::json!("finite");
        let mut duplicate = value.clone();
        duplicate["cards"]
            .as_array_mut()
            .unwrap()
            .push(value["cards"][0].clone());
        let mut extra = value.clone();
        extra["cards"][0]["channel_id"] =
            serde_json::json!(Uuid::from_u128(500));
        let mut missing = value;
        missing["cards"] = serde_json::json!([]);
        for payload in [execution, wrong_kind, duplicate, extra, missing] {
            let (_, api, server) = fixture(200, payload).await;
            let error = tokio::time::timeout(
                Duration::from_secs(5),
                api.home_channel_summaries(&request()),
            )
            .await
            .unwrap()
            .unwrap_err();
            assert_eq!(error.code, PersonalChannelCode::Protocol);
            assert_eq!(error.delivery, PersonalDelivery::ReadOnly);
            received(server).await;
        }
    }
    #[test]
    fn standard_channel_home_stale_forecast_is_omitted_but_committed_remainder_survives()
     {
        let mut response = summary();
        let mut next = response.cards[0].current.clone().unwrap();
        next.occurrence_id = Some(Uuid::new_v4());
        response.cards[0].next_preview = Some(next.clone());
        assert!(response.validate_response(&request()).is_ok());
        response.cards[0].current = None; // Current may be inaccessible, remainder still authorized.
        assert!(response.validate_response(&request()).is_ok());
        next.occurrence_id = None;
        next.turn_id = None;
        response.cards[0].next_preview = Some(next);
        assert!(response.validate_response(&request()).is_err());
    }
    #[tokio::test]
    async fn standard_channel_home_bounds_and_changed_login_refuse_dispatch() {
        let listener =
            tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let client =
            authenticated(format!("http://{}", listener.local_addr().unwrap()))
                .await;
        let api = client.personal_channel_api().unwrap();
        for input in [
            HomeChannelSummariesRequestV1 {
                version: 2,
                ..request()
            },
            HomeChannelSummariesRequestV1 {
                version: 1,
                channel_ids: vec![Uuid::nil()],
            },
            HomeChannelSummariesRequestV1 {
                version: 1,
                channel_ids: vec![Uuid::from_u128(101); 2],
            },
            HomeChannelSummariesRequestV1 {
                version: 1,
                channel_ids: (1..=21).map(Uuid::from_u128).collect(),
            },
        ] {
            let error = api.home_channel_summaries(&input).await.unwrap_err();
            assert_eq!(error.code, PersonalChannelCode::Protocol);
            assert_eq!(error.delivery, PersonalDelivery::NotDispatched);
        }
        assert!(
            HomeChannelSummariesRequestV1 {
                version: 1,
                channel_ids: vec![]
            }
            .validate()
            .is_ok()
        );
        assert!(
            HomeChannelSummariesRequestV1 {
                version: 1,
                channel_ids: (1..=20).map(Uuid::from_u128).collect()
            }
            .validate()
            .is_ok()
        );
        client.set_token(None).await;
        let error = api.home_channel_summaries(&request()).await.unwrap_err();
        assert_eq!(error.code, PersonalChannelCode::Authentication);
        assert_eq!(error.delivery, PersonalDelivery::NotDispatched);
        assert_eq!(
            api.standard_desktop_capabilities().await.unwrap_err().code,
            PersonalChannelCode::Authentication
        );
        assert!(
            tokio::time::timeout(Duration::from_millis(50), listener.accept())
                .await
                .is_err()
        );
    }
    fn selector_row() -> QualifiedIndependentSelectionV1 {
        QualifiedIndependentSelectionV1 {
            canonical_series_key: ferrex_model::channels::CanonicalSeriesKey {
                provider: ferrex_model::channels::CanonicalProvider::Tmdb,
                series_id: 700051,
            },
            selection: IndependentSeriesSelectionV1::All,
            selection_revision: 6,
            content_revision: 123,
            policy_revision: 77,
            series_id: Some(MediaID::Series(ferrex_model::SeriesID(
                Uuid::from_u128(501),
            ))),
            title: Some("Qualified series".into()),
            editable: true,
        }
    }
    fn selection_request() -> SelectionAwarePersonalPreviewRequestV1 {
        SelectionAwarePersonalPreviewRequestV1 {
            version: 1,
            preview: PersonalChannelPreviewRequest {
                channel_id: None,
                expected_definition_revision: None,
                draft: PersonalChannelDraft {
                    title: "Independent ranges".into(),
                    source_order: SourceOrder::ShuffledRounds,
                    turn_length: TurnLength::OneItem,
                    sources: vec![SourceEntryDraft {
                        source_id: Uuid::from_u128(502),
                        source: PersonalChannelSource::Series {
                            media_id: MediaID::Series(ferrex_model::SeriesID(
                                Uuid::from_u128(501),
                            )),
                        },
                        collection_processing: CollectionProcessing::AfterTurn,
                        progress_policy: ChannelProgressPolicy::Independent,
                        independent_start: None,
                        caught_up: CaughtUpBehavior::Repeat,
                    }],
                },
            },
            edits: vec![IndependentSelectionEditV1 {
                series_id: selector_row().series_id.unwrap(),
                expected_selection_revision: 6,
                selection: IndependentSeriesSelectionV1::Only {
                    windows: vec![SeriesEpisodeWindowV1 {
                        season_number: 2,
                        first_episode: Some(5),
                        last_episode: Some(10),
                    }],
                },
            }],
        }
    }
    fn selection_result(
        request: &SelectionAwarePersonalPreviewRequestV1,
    ) -> SelectionAwarePersonalPreviewV1 {
        let mut row = selector_row();
        row.selection = request.edits[0].selection.clone();
        SelectionAwarePersonalPreviewV1 {
            version: 1,
            channel_id: request.preview.channel_id,
            expected_definition_revision: request
                .preview
                .expected_definition_revision,
            preview: PersonalChannelPreviewV2 {
                schema_version: 2,
                preview_id: Uuid::from_u128(503),
                expires_at: i64::MAX,
                content_hash: "qualified-selector-plan".into(),
                channel_id: request.preview.channel_id,
                expected_definition_revision: request
                    .preview
                    .expected_definition_revision,
                draft: request.preview.draft.clone(),
                source_evidence: vec![],
                initialization: vec![],
                forecast: ChannelForecastV2::default(),
                warnings: vec![],
            },
            selections: vec![row],
        }
    }
    fn activity_page(channel: Uuid) -> ChannelActivityPageV1 {
        ChannelActivityPageV1 {
            version: 1,
            channel_id: channel,
            next_cursor: Some("opaque-next".into()),
            items: vec![ChannelActivityItemV1 {
                event_id: Uuid::from_u128(701),
                recorded_at_ms: 1000,
                kind: ChannelActivityKindV1::Skipped,
                occurrence_id: Uuid::from_u128(702),
                viewing_id: None,
                turn_id: None,
                source_id: None,
                item: None,
            }],
        }
    }
    fn query_request(bytes: &[u8]) -> (reqwest::Url, serde_json::Value) {
        let end = bytes
            .windows(4)
            .position(|part| part == b"\r\n\r\n")
            .unwrap()
            + 4;
        let headers = String::from_utf8_lossy(&bytes[..end]);
        let target = headers
            .lines()
            .next()
            .unwrap()
            .split_whitespace()
            .nth(1)
            .unwrap();
        (
            reqwest::Url::parse(&format!("http://fixture{target}")).unwrap(),
            if end == bytes.len() {
                serde_json::Value::Null
            } else {
                serde_json::from_slice(&bytes[end..]).unwrap()
            },
        )
    }
    #[tokio::test]
    async fn selection_activity_preview_exact_negotiation_nulls_and_base_revisions()
     {
        let input = selection_request();
        let expected = selection_result(&input);
        let (_, api, server) =
            fixture(200, serde_json::to_value(&expected).unwrap()).await;
        let actual = api.selection_preview(&input).await.unwrap().unwrap();
        assert_eq!(actual, expected);
        assert_eq!(actual.selections[0].selection_revision, 6); // Base, never inferred committed revision.
        let bytes = received(server).await;
        assert!(bytes.starts_with(b"POST "));
        let (url, body) = query_request(&bytes);
        assert_eq!(url.path(), "/api/v1/channels/selection-preview");
        let query: std::collections::HashMap<_, _> =
            url.query_pairs().into_owned().collect();
        assert_eq!(query.len(), 3);
        for name in [
            "version",
            "personal_channels_version",
            "collection_source_version",
        ] {
            assert_eq!(query.get(name).map(String::as_str), Some("1"));
        }
        assert_eq!(body, serde_json::to_value(&input).unwrap());
        assert!(body["preview"]["channel_id"].is_null());
        assert!(body["preview"]["expected_definition_revision"].is_null());
        assert_eq!(
            body["edits"][0]["series_id"],
            serde_json::json!({"Series": Uuid::from_u128(501)})
        );
        let row = serde_json::to_value(selector_row()).unwrap();
        assert_eq!(
            row["canonical_series_key"],
            serde_json::json!({"provider":"tmdb", "series_id":700051})
        );
        let whole = serde_json::to_value(SeriesEpisodeWindowV1 {
            season_number: 0,
            first_episode: None,
            last_episode: None,
        })
        .unwrap();
        assert_eq!(
            whole,
            serde_json::json!({"season_number":0,"first_episode":null,"last_episode":null})
        );
    }
    #[tokio::test]
    async fn selection_activity_paged_reads_keep_opaque_cursor_and_permission_safe_facts()
     {
        let channel = Uuid::from_u128(800);
        let mut retained = selector_row();
        retained.series_id = None;
        retained.title = None;
        retained.editable = false;
        let expected = IndependentSelectionsV1 {
            version: 1,
            channel_id: channel,
            definition_revision: 9,
            items: vec![retained],
            next_cursor: Some("signed-next".into()),
        };
        let (_, api, server) =
            fixture(200, serde_json::to_value(&expected).unwrap()).await;
        assert_eq!(
            api.independent_selections(channel, Some(100), Some("opaque= +/"))
                .await
                .unwrap()
                .unwrap(),
            expected
        );
        let (url, _) = query_request(&received(server).await);
        let query: std::collections::HashMap<_, _> =
            url.query_pairs().into_owned().collect();
        assert_eq!(
            url.path(),
            format!("/api/v1/channels/{channel}/independent-selections")
        );
        assert_eq!(query.get("cursor").map(String::as_str), Some("opaque= +/"));
        assert_eq!(query.get("limit").map(String::as_str), Some("100"));
        for name in [
            "version",
            "personal_channels_version",
            "collection_source_version",
        ] {
            assert_eq!(query.get(name).map(String::as_str), Some("1"));
        }
        let expected = activity_page(channel);
        let (_, api, server) =
            fixture(200, serde_json::to_value(&expected).unwrap()).await;
        assert_eq!(
            api.channel_activity(channel, None, None)
                .await
                .unwrap()
                .unwrap(),
            expected
        );
        let (url, _) = query_request(&received(server).await);
        assert_eq!(url.path(), format!("/api/v1/channels/{channel}/activity"));
        assert_eq!(url.query_pairs().count(), 3);
        let value = serde_json::to_value(expected).unwrap();
        assert!(
            value["items"][0]["item"].is_null()
                && value["items"][0]["viewing_id"].is_null()
        );
    }
    #[tokio::test]
    async fn selection_activity_fallback_does_not_hide_known_target_cursor_or_storage_errors()
     {
        let channel = Uuid::from_u128(800);
        for selection in [true, false] {
            let feature = if selection {
                "channel_independent_selection_unavailable"
            } else {
                "channel_activity_unavailable"
            };
            for (status, payload, optional) in [
                (404, serde_json::Value::Null, true),
                (200, serde_json::json!({"version":2}), true),
                (409, serde_json::json!({"error":{"code":feature}}), true),
                (
                    404,
                    serde_json::json!({"error":{"code":"channel_target_unavailable"}}),
                    false,
                ),
                (
                    409,
                    serde_json::json!({"error":{"code":"channel_reconcile_required"}}),
                    false,
                ),
                (
                    400,
                    serde_json::json!({"error":{"code":"channel_request_invalid"}}),
                    false,
                ),
                (
                    503,
                    serde_json::json!({"error":{"code":"channel_storage_unavailable"}}),
                    false,
                ),
            ] {
                let (_, api, server) = fixture(status, payload).await;
                let result = if selection {
                    api.independent_selections(channel, None, None)
                        .await
                        .map(|page| page.is_none())
                } else {
                    api.channel_activity(channel, None, None)
                        .await
                        .map(|page| page.is_none())
                };
                if optional {
                    assert_eq!(result.unwrap(), true);
                } else {
                    let error = result.unwrap_err();
                    assert_eq!(error.status, Some(status));
                    assert_eq!(error.delivery, PersonalDelivery::ReadOnly);
                }
                received(server).await;
            }
        }
        let (_, api, server) = fixture(409, serde_json::json!({"error":{"code":"channel_selection_membership_changed"}})).await;
        let error = api
            .selection_preview(&selection_request())
            .await
            .unwrap_err();
        assert_eq!(
            error.code,
            PersonalChannelCode::OtherServer(
                "channel_selection_membership_changed".into()
            )
        );
        assert_eq!(error.delivery, PersonalDelivery::ReadOnly);
        received(server).await;
    }
    #[tokio::test]
    async fn selection_activity_known_malformed_maps_and_execution_data_refuse()
    {
        let channel = Uuid::from_u128(800);
        let good = IndependentSelectionsV1 {
            version: 1,
            channel_id: channel,
            definition_revision: 9,
            items: vec![selector_row()],
            next_cursor: None,
        };
        let mut hidden = good.clone();
        hidden.items[0].series_id = None;
        hidden.items[0].title = None;
        let mut duplicate = good.clone();
        duplicate.items.push(selector_row());
        let mut wrong = good.clone();
        wrong.channel_id = Uuid::new_v4();
        for bad in [hidden, duplicate, wrong] {
            let (_, api, server) =
                fixture(200, serde_json::to_value(bad).unwrap()).await;
            assert_eq!(
                api.independent_selections(channel, None, None)
                    .await
                    .unwrap_err()
                    .delivery,
                PersonalDelivery::ReadOnly
            );
            received(server).await;
        }
        let mut execution =
            serde_json::to_value(activity_page(channel)).unwrap();
        execution["items"][0]["ticket"] = serde_json::json!({});
        let mut duplicate = activity_page(channel);
        duplicate.items.push(duplicate.items[0].clone());
        for bad in [execution, serde_json::to_value(duplicate).unwrap()] {
            let (_, api, server) = fixture(200, bad).await;
            assert_eq!(
                api.channel_activity(channel, None, None)
                    .await
                    .unwrap_err()
                    .code,
                PersonalChannelCode::Protocol
            );
            received(server).await;
        }
        let input = selection_request();
        let mut result = selection_result(&input);
        result.preview.channel_id = Some(channel);
        let (_, api, server) =
            fixture(200, serde_json::to_value(result).unwrap()).await;
        assert_eq!(
            api.selection_preview(&input).await.unwrap_err().code,
            PersonalChannelCode::Protocol
        );
        received(server).await;
    }
    #[tokio::test]
    async fn selection_activity_input_bounds_and_revoked_lineage_do_not_dispatch()
     {
        let listener =
            tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let client =
            authenticated(format!("http://{}", listener.local_addr().unwrap()))
                .await;
        let api = client.personal_channel_api().unwrap();
        let channel = Uuid::new_v4();
        for limit in [0, 101] {
            assert_eq!(
                api.independent_selections(channel, Some(limit), None)
                    .await
                    .unwrap_err()
                    .delivery,
                PersonalDelivery::NotDispatched
            );
        }
        assert_eq!(
            api.channel_activity(channel, Some(51), None)
                .await
                .unwrap_err()
                .delivery,
            PersonalDelivery::NotDispatched
        );
        let mut too_many = selection_request();
        too_many.edits = vec![too_many.edits[0].clone(); 51];
        let mut windows = selection_request();
        windows.edits[0].selection = IndependentSeriesSelectionV1::Only {
            windows: vec![
                SeriesEpisodeWindowV1 {
                    season_number: 1,
                    first_episode: None,
                    last_episode: None
                };
                101
            ],
        };
        let mut mixed = selection_request();
        mixed.edits[0].selection = IndependentSeriesSelectionV1::Only {
            windows: vec![SeriesEpisodeWindowV1 {
                season_number: 1,
                first_episode: Some(2),
                last_episode: None,
            }],
        };
        let mut movie = selection_request();
        movie.edits[0].series_id = MediaID::Movie(MovieID(Uuid::new_v4()));
        for bad in [too_many, windows, mixed, movie] {
            assert_eq!(
                api.selection_preview(&bad).await.unwrap_err().delivery,
                PersonalDelivery::NotDispatched
            );
        }
        client.set_token(None).await;
        assert_eq!(
            api.selection_preview(&selection_request())
                .await
                .unwrap_err()
                .code,
            PersonalChannelCode::Authentication
        );
        assert_eq!(
            api.channel_activity(channel, None, None)
                .await
                .unwrap_err()
                .code,
            PersonalChannelCode::Authentication
        );
        assert!(
            tokio::time::timeout(Duration::from_millis(50), listener.accept())
                .await
                .is_err()
        );
    }
}

pub fn normalize_finite_command_response(
    response: NegotiatedChannelCommandResponse,
) -> PersonalResult<FiniteObservationResponse> {
    let session = match response.session {
        None => None,
        Some(ChannelSessionDocument::Finite(session)) => Some(session),
        Some(ChannelSessionDocument::Personal(_)) => {
            return Err(PersonalChannelError::protocol(
                PersonalDelivery::Uncertain,
            ));
        }
    };
    let directive = match response.directive {
        None => None,
        Some(ChannelPlaybackDirective::Finite(ticket)) => Some(ticket),
        Some(ChannelPlaybackDirective::Personal(_)) => {
            return Err(PersonalChannelError::protocol(
                PersonalDelivery::Uncertain,
            ));
        }
    };

    Ok(FiniteObservationResponse {
        response: ChannelCommandResponse {
            mode: response.mode,
            session,
            directive,
        },
        receipt: response.receipt,
    })
}

#[cfg(test)]
mod recovery_regressions {
    use super::*;
    #[test]
    fn stable_error_envelopes_preserve_cause_and_rejected_503() {
        for code in [
            "channel_stale_ticket",
            "channel_mode_revision_changed",
            "channel_session_revision_changed",
            "channel_playback_owned_by_another_device",
            "channel_duplicate_observation",
            "channel_load_not_confirmed",
            "channel_exhausted",
            "channel_retry",
            "watch_retry",
            "command_id_reused",
        ] {
            let status = if code.ends_with("_retry") { 503 } else { 409 };
            let bytes = serde_json::to_vec(&serde_json::json!({"error":{"code":code,"message":"Fixture cause","status":status,"delivery":"rejected"}})).unwrap();
            let error = PersonalChannelError::from_server_response(
                status, true, &bytes,
            );
            assert_eq!(error.status, Some(status));
            assert_eq!(error.delivery, PersonalDelivery::Rejected);
            assert_eq!(error.message.as_deref(), Some("Fixture cause"));
            assert!(!error.to_string().contains("Couldn’t confirm"));
        }
        let unknown = PersonalChannelError::from_server_response(
            503,
            true,
            br#"{"error":{"code":"channel_internal","message":"No receipt"}}"#,
        );
        assert_eq!(unknown.delivery, PersonalDelivery::Uncertain);
        assert_ne!(
            PersonalChannelError::protocol(PersonalDelivery::NotDispatched)
                .to_string(),
            PersonalChannelError::protocol(PersonalDelivery::Uncertain)
                .to_string()
        );
    }
}

#[cfg(test)]
mod server_contract_fixtures {
    use super::*;
    #[test]
    fn finite_personal_and_error_envelopes_decode_exact_server_fixtures() {
        for (bytes, personal) in [
            (
                include_str!(
                    "../../ferrex-server/tests/fixtures/channels/finite-current.json"
                ),
                false,
            ),
            (
                include_str!(
                    "../../ferrex-server/tests/fixtures/channels/personal-needs-attention.json"
                ),
                true,
            ),
        ] {
            let envelope: serde_json::Value =
                serde_json::from_str(bytes).unwrap();
            let response: NegotiatedChannelCommandResponse =
                serde_json::from_value(envelope["data"].clone()).unwrap();
            assert_eq!(
                matches!(
                    response.session,
                    Some(ChannelSessionDocument::Personal(_))
                ),
                personal
            );
            if personal {
                assert!(normalize_personal_command_response(response).is_ok());
            } else {
                assert!(normalize_finite_command_response(response).is_ok());
            }
        }
        let fixtures: Vec<serde_json::Value> = serde_json::from_str(include_str!("../../ferrex-server/tests/fixtures/channels/command-errors.json")).unwrap();
        for envelope in fixtures {
            let status = envelope["error"]["status"].as_u64().unwrap() as u16;
            let result = PersonalChannelError::from_server_response(
                status,
                true,
                &serde_json::to_vec(&envelope).unwrap(),
            );
            assert_eq!(result.status, Some(status));
            assert_eq!(
                result.message.as_deref(),
                envelope["error"]["message"].as_str()
            );
            assert_eq!(
                result.delivery == PersonalDelivery::Rejected,
                envelope["error"]["delivery"] == "rejected"
            );
        }
    }
}
