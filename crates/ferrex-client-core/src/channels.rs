//! Android-compatible private channel capabilities, directory and reads.
//! Bind each negotiated endpoint and its response to one verified grant.
//! No progress is written and no device is activated by reading a channel.
use crate::{
    ResponseError as Refusal, WINDOW_MAX,
    feature::{
        FeatureGrant, FeatureMethod, FeatureRequest,
        FeatureRequestError as Error, id, present,
    },
    references::ContentId,
    response,
};
use ferrex_api_types::{
    api::{routes::v1::channels as routes, types::channels::*},
    types::MediaID,
};
use std::collections::HashSet;
use uuid::Uuid;
mod cover;
pub use cover::{
    ChannelCover, ChannelCoverPick, ChannelCoverSlot, ChannelCovers,
    ChannelCrop,
};
mod extras;
mod filter;
mod home;
pub use extras::{
    ChannelEpisodeEdit, ChannelEpisodePage, ChannelEpisodeRange, ChannelEvent,
    ChannelExtras, ChannelHistory, ChannelSeriesChoice, normalized_ranges,
};
pub use filter::ChannelLineupFilter;
pub use home::ChannelHomeFact;
mod playback;
mod preview;
mod programme;
mod state;
mod write;
pub use playback::ChannelGuideSkip;
pub use playback::{
    ChannelControl, ChannelPlayback, ChannelPlaybackCommand,
    ChannelPlaybackLineup, ChannelPlaybackView, ChannelSample, ChannelTune,
};
pub use preview::ChannelSavedSource;
pub use preview::{
    ChannelDraft, ChannelEditorOptions, ChannelPreviewView,
    ChannelReviewNotice, ChannelSchedule, ConfirmedChannel, ScheduleProgress,
    ScheduleRotation, ScheduleSource, ScheduleSourceKind,
};
pub use programme::ChannelSessionProgramme;
pub use state::{ChannelModeView, ChannelPhase, ChannelSessionView};
pub use write::{ChannelBase, ChannelChange, ChannelMutation};

const MAX_BYTES: usize = 2 * 1024 * 1024;
const ROOT: &str = "/api/v1/channels";
const MODE: &str = "/api/v1/channel-mode";

/// Capabilities must be read with a full login. PIN sessions lack these routes.
pub fn channel_capabilities() -> FeatureRequest {
    FeatureRequest::new(
        FeatureMethod::Get,
        format!("{ROOT}/capabilities"),
        MAX_BYTES,
    )
}

/// Independently negotiated extensions. Unknown versions cannot select an
/// endpoint or change a response shape.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ChannelSupport {
    /// Maximum length of a finite programme.
    pub max_entries: u16,
    /// Collection-derived finite channels.
    pub collections: bool,
    /// Renewable personal channels.
    pub personal: bool,
    /// Maximum forecast window.
    pub max_forecast: u16,
    /// The series-following command.
    pub follow: bool,
    /// Active channel can move between devices on explicit action.
    pub takeover: bool,
    /// Next and previous commands.
    pub item_navigation: bool,
    /// Retain a paused occurrence.
    pub retained_resume: bool,
}

/// Definition category. Only a personal channel can have a forecast.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChannelKind {
    /// A fixed lineup.
    Finite,
    /// A scheduler with independent sources.
    Personal,
}

/// Safe directory card. An unavailable collection source has no exposed
/// programming. A saved definition may be archived while still in the list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChannelCard {
    /// Canonical channel UUID.
    pub id: String,
    /// Current definition revision.
    pub revision: u64,
    /// Title returned to the verified owner.
    pub title: String,
    /// Negotiated definition kind.
    pub kind: ChannelKind,
    /// Archived definitions are not selectable for playback.
    pub archived: bool,
    /// Source unavailable or outside the grant.
    pub unavailable: bool,
    /// Number of entries (finite) or sources (personal).
    pub count: u32,
    /// This user's managed Following channel.
    pub following: bool,
}

/// Whether the preview contains a complete turn.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChannelTurnCoverage {
    /// All planned titles fit in the forecast.
    Complete,
    /// Fewer episodes were available than requested.
    Short,
    /// The preview limit was reached. Additional titles may follow.
    PreviewLimit,
}

/// A position in one forecast. These ordinals never address a playback
/// command. The same series can supply multiple distinct turns.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChannelTurnPosition {
    /// One-based position of this turn in the preview.
    pub number: u16,
    /// Stable slot in the schedule, independent of the selected media.
    pub source_id: String,
    /// One-based position of this title in the turn.
    pub position: u16,
    /// Number of visible titles in this turn before local access checks.
    pub count: u16,
    /// A turn may be short or the preview itself may end here.
    pub coverage: ChannelTurnCoverage,
    /// Progress belongs to the channel alone.
    pub independent: bool,
}

/// A channel occurrence, never a playback authorization. The host resolves
/// the media in a batch before offering detail navigation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChannelProgramme {
    /// Item identity. A repeated item remains a separate occurrence.
    pub item: ContentId,
    /// The occurrence ID for finite programming or a preview-local key.
    pub key: String,
    /// Server-provided title.
    pub title: String,
    /// Duration when known.
    pub duration_ms: Option<u64>,
    /// Position on the channel's own timeline.
    pub resume_ms: u64,
    /// Server-protected entry.
    pub locked: bool,
    /// Only a forecast can have a preview position.
    pub turn: Option<ChannelTurnPosition>,
}

/// A saved lineup's *source* constraints, independent of its expansion.
/// Opaque proposals and rules never become a replacement list of items.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChannelLineupInput {
    /// Original manual order. A whole series remains one source.
    pub items: Vec<ContentId>,
    /// Complete collection source when negotiated.
    pub collection: Option<String>,
    /// Losslessly editable library filters.
    pub filter: Option<ChannelLineupFilter>,
    /// User-selected maximum, before expansion.
    pub limit: u16,
}

/// Immutable channel projection held in Rust. No tickets, credentials or
/// authoring provenance are projected into an ordinary directory.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChannelDetail {
    /// Only inputs that can be preserved by the native editor are projected.
    pub lineup: Option<ChannelLineupInput>,
    /// Authoring data for a personal channel only.
    pub schedule: Option<ChannelSchedule>,
    /// Current definition.
    pub card: ChannelCard,
    /// At most 50 finite entries. Personal programming comes from a forecast.
    pub programme: Vec<ChannelProgramme>,
}

/// A bounded programme read. A stale forecast never authorizes an open.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChannelForecast {
    /// Ordered forecast, empty if stale.
    pub programme: Vec<ChannelProgramme>,
    /// Server's refresh interval in milliseconds, measured by the platform.
    pub refresh_after_ms: u64,
    /// A refreshed read is required.
    pub stale: bool,
    /// Server had additional programming outside the requested window.
    pub more: bool,
}

/// Capability and scope binding for one visit.
#[derive(Debug, Clone)]
pub struct ChannelClient {
    grant: FeatureGrant,
    caps: ChannelCapabilities,
    extras: ChannelExtras,
}

fn playable(media: MediaID) -> bool {
    matches!(media, MediaID::Movie(_) | MediaID::Episode(_))
        && !media.as_uuid().is_nil()
}

fn valid_entry(row: &ChannelEntry) -> bool {
    !row.occurrence_id.is_nil()
        && playable(row.media_id)
        && !row.source_media_id.as_uuid().is_nil()
        && row.duration_ms != Some(0)
        && present(&row.title, 4096)
        && match row.source_media_id {
            MediaID::Series(_) => matches!(row.media_id, MediaID::Episode(_)),
            MediaID::Movie(_) | MediaID::Episode(_) => {
                row.source_media_id == row.media_id
            }
            MediaID::Season(_) => false,
        }
}

fn project(rows: &[ChannelEntry]) -> Result<Vec<ChannelProgramme>, Refusal> {
    let mut seen = HashSet::new();
    if rows.len() > CHANNEL_MAX_ENTRIES
        || !rows
            .iter()
            .all(|r| valid_entry(r) && seen.insert(r.occurrence_id))
    {
        return Err(Refusal::Malformed);
    }
    Ok(rows
        .iter()
        .map(|r| ChannelProgramme {
            item: r.media_id.into(),
            key: r.occurrence_id.to_string(),
            title: r.title.clone(),
            duration_ms: r.duration_ms,
            resume_ms: r.resume_position_ms,
            locked: r.locked,
            turn: None,
        })
        .collect())
}

fn valid_sources(sources: &[SourceEntry]) -> bool {
    let mut ids = HashSet::new();
    sources.len() <= PERSONAL_MAX_SOURCES
        && sources.iter().all(|s| {
            !s.source_id.is_nil()
                && ids.insert(s.source_id)
                && (s.progress_policy != ChannelProgressPolicy::Ordinary
                    || (s.independent_start.is_none()
                        && s.caught_up == CaughtUpBehavior::Wait))
                && match s.source {
                    PersonalChannelSource::Collection { collection_id } => {
                        !collection_id.0.is_nil()
                    }
                    PersonalChannelSource::Series { media_id } => {
                        matches!(media_id, MediaID::Series(_))
                            && !media_id.as_uuid().is_nil()
                    }
                }
        })
}

impl ChannelClient {
    /// Check reported protocol, clock policy and extension constraints using
    /// the same negotiation as the Android phone.
    pub fn decode(
        grant: FeatureGrant,
        status: u16,
        retry_after: Option<&str>,
        body: &[u8],
    ) -> Result<Self, Refusal> {
        grant.validate().map_err(|_| Refusal::Malformed)?;
        let mut value =
            response::decode_json(status, retry_after, body, MAX_BYTES)?
                .ok_or(Refusal::Malformed)?;
        if let Some(personal) =
            value.get("personal_channels").filter(|v| !v.is_null())
        {
            let version = personal
                .get("version")
                .and_then(|v| v.as_u64())
                .ok_or(Refusal::Malformed)?;
            if version != u64::from(PERSONAL_CHANNELS_VERSION) {
                value["personal_channels"] = serde_json::Value::Null;
            }
        }
        let caps: ChannelCapabilities =
            serde_json::from_value(value).map_err(|_| Refusal::Malformed)?;
        if caps.schema_version != CHANNEL_SCHEMA_VERSION
            || caps.clock_policy != "selected_channel_only_v1"
            || !(1..=CHANNEL_MAX_ENTRIES)
                .contains(&usize::from(caps.max_entries))
        {
            return Err(Refusal::Malformed);
        }
        Ok(Self {
            grant,
            caps,
            extras: ChannelExtras::default(),
        })
    }

    /// Independently select each supported protocol.
    pub fn support(&self) -> ChannelSupport {
        let caps = &self.caps;
        let personal = caps.personal_channels.as_ref().filter(|p| {
            p.version == PERSONAL_CHANNELS_VERSION
                && p.definition_schema_version
                    == PERSONAL_CHANNEL_SCHEMA_VERSION
                && p.session_schema_version == PERSONAL_CHANNEL_SCHEMA_VERSION
                && [
                    ChannelProgressPolicy::Ordinary,
                    ChannelProgressPolicy::Independent,
                ]
                .iter()
                .all(|v| p.progress_policies.contains(v))
                && [IndependentStart::FromOrdinary, IndependentStart::Beginning]
                    .iter()
                    .all(|v| p.independent_start.contains(v))
                && (1..=PERSONAL_MAX_SOURCES)
                    .contains(&usize::from(p.max_sources))
                && (1..=PERSONAL_MAX_TURN_ITEMS)
                    .contains(&usize::from(p.max_turn_items))
                && (1..=PERSONAL_MAX_FORECAST_ITEMS)
                    .contains(&usize::from(p.max_forecast_items))
        });
        ChannelSupport {
            max_entries: caps.max_entries,
            collections: caps
                .collection_source
                .as_ref()
                .is_some_and(CollectionSourceCapability::supports_v1),
            personal: personal.is_some(),
            max_forecast: personal.map_or(0, |p| p.max_forecast_items),
            follow: personal.is_some_and(|p| p.follow),
            takeover: caps.takeover_supported,
            item_navigation: caps.item_navigation_version == Some(1),
            retained_resume: caps.retained_resume_version == Some(1),
        }
    }

    fn negotiate(&self, mut request: FeatureRequest) -> FeatureRequest {
        let support = self.support();
        if support.personal {
            request = request.parameter(
                "personal_channels_version",
                PERSONAL_CHANNELS_VERSION,
            );
        }
        if support.collections {
            request = request.parameter(
                "collection_source_version",
                COLLECTION_SOURCE_VERSION,
            );
        }
        request
    }

    /// Private directory in negotiated or legacy finite form.
    pub fn directory(&self) -> FeatureRequest {
        self.negotiate(FeatureRequest::new(FeatureMethod::Get, ROOT, MAX_BYTES))
    }

    /// One current definition.
    pub fn definition(&self, channel: &str) -> Result<FeatureRequest, Error> {
        id(channel)?;
        Ok(self.negotiate(FeatureRequest::new(
            FeatureMethod::Get,
            format!("{ROOT}/{channel}"),
            MAX_BYTES,
        )))
    }

    /// Reject an entire ambiguous directory instead of taking the first ID.
    pub fn cards(
        &self,
        status: u16,
        retry_after: Option<&str>,
        body: &[u8],
    ) -> Result<Vec<ChannelCard>, Refusal> {
        let rows: Vec<ChannelDocument> = if self.support().personal {
            response::decode(status, retry_after, body, MAX_BYTES)?
        } else {
            response::decode::<Vec<ChannelDefinition>>(
                status,
                retry_after,
                body,
                MAX_BYTES,
            )?
            .into_iter()
            .map(ChannelDocument::Finite)
            .collect()
        };
        if rows.len() > WINDOW_MAX {
            return Err(Refusal::Malformed);
        }
        let mut unique = HashSet::new();
        rows.into_iter()
            .map(|row| {
                let card = self.detail(row)?.card;
                if !unique.insert(card.id.clone()) {
                    return Err(Refusal::Malformed);
                }
                Ok(card)
            })
            .collect()
    }

    /// Decode a definition requested by ID. A 404 is an unavailable read.
    pub fn decode_definition(
        &self,
        channel: &str,
        status: u16,
        retry_after: Option<&str>,
        body: &[u8],
    ) -> Result<ChannelDetail, Refusal> {
        self.decode_for_edit(channel, status, retry_after, body)
            .map(|(detail, _)| detail)
    }

    fn document(
        &self,
        status: u16,
        retry_after: Option<&str>,
        body: &[u8],
    ) -> Result<ChannelDocument, Refusal> {
        Ok(if self.support().personal {
            response::decode(status, retry_after, body, MAX_BYTES)?
        } else {
            ChannelDocument::Finite(response::decode(
                status,
                retry_after,
                body,
                MAX_BYTES,
            )?)
        })
    }

    fn detail(&self, row: ChannelDocument) -> Result<ChannelDetail, Refusal> {
        let detail = match row {
            ChannelDocument::Finite(channel) => {
                let preview = channel.preview;
                let input = preview.request;
                if channel.schema_version != CHANNEL_SCHEMA_VERSION
                    || preview.schema_version != CHANNEL_SCHEMA_VERSION
                    || channel.id.is_nil()
                    || preview.preview_id.is_nil()
                    || !present(&input.title, 512)
                    || input.additional_library_ids.len()
                        >= MAX_SOURCE_LIBRARIES
                {
                    return Err(Refusal::Malformed);
                }
                let collection_ok = match input.source {
                    ChannelSource::Collection { collection_id } => {
                        self.support().collections
                            && channel.collection_source_state
                                != Some(CollectionSourceState::Unavailable)
                            && preview.collection_source.as_ref().is_some_and(
                                |p| {
                                    p.collection_id == collection_id
                                        && !collection_id.0.is_nil()
                                        && self.valid_collection(p)
                                },
                            )
                    }
                    _ => preview.collection_source.is_none(),
                };
                let unavailable = channel.collection_source_state
                    == Some(CollectionSourceState::Unavailable)
                    || !collection_ok
                    || std::iter::once(&input.library_id)
                        .chain(input.additional_library_ids.iter())
                        .any(|l| {
                            !self
                                .grant
                                .permitted_libraries
                                .contains(&l.0.to_string())
                        });
                let programme = if unavailable {
                    Vec::new()
                } else {
                    project(&preview.entries)?
                };
                let limit = input.policy.max_entries;
                let lineup = if unavailable
                    || preview.authoring_provenance.is_some()
                    || programme.iter().any(|row| row.locked)
                    || !(1..=self.support().max_entries).contains(&limit)
                {
                    None
                } else {
                    match input.source {
                        ChannelSource::Manual { media_ids }
                            if (1..=CHANNEL_MAX_ENTRIES)
                                .contains(&media_ids.len())
                                && media_ids.iter().all(|m| {
                                    !m.as_uuid().is_nil()
                                        && !matches!(m, MediaID::Season(_))
                                }) =>
                        {
                            Some(ChannelLineupInput {
                                items: media_ids
                                    .into_iter()
                                    .map(ContentId::from)
                                    .collect(),
                                collection: None,
                                filter: None,
                                limit,
                            })
                        }
                        ChannelSource::Collection { collection_id } => {
                            Some(ChannelLineupInput {
                                items: vec![],
                                collection: Some(collection_id.0.to_string()),
                                filter: None,
                                limit,
                            })
                        }
                        ChannelSource::Filter { .. } => {
                            ChannelLineupFilter::editable(&input).map(
                                |filter| ChannelLineupInput {
                                    items: Vec::new(),
                                    collection: None,
                                    filter: Some(filter),
                                    limit,
                                },
                            )
                        }
                        _ => None,
                    }
                };
                let card = ChannelCard {
                    id: channel.id.to_string(),
                    revision: channel.revision,
                    title: if unavailable {
                        "Unavailable channel".into()
                    } else {
                        input.title
                    },
                    kind: ChannelKind::Finite,
                    archived: channel.archived,
                    unavailable,
                    count: programme.len() as u32,
                    following: false,
                };
                ChannelDetail {
                    lineup,
                    card,
                    programme,
                    schedule: None,
                }
            }
            ChannelDocument::Personal(channel) => {
                if !self.support().personal
                    || channel.schema_version != PERSONAL_CHANNEL_SCHEMA_VERSION
                    || channel.id.is_nil()
                    || !present(&channel.title, 512)
                    || !valid_sources(&channel.sources)
                {
                    return Err(Refusal::Malformed);
                }
                let schedule = Some(ChannelSchedule::from(&channel));
                let card = ChannelCard {
                    id: channel.id.to_string(),
                    revision: channel.revision,
                    title: channel.title,
                    kind: ChannelKind::Personal,
                    archived: channel.archived,
                    unavailable: false,
                    count: channel.sources.len() as u32,
                    following: channel.follow_role
                        == Some(ChannelFollowRole::NormalPersonal),
                };
                ChannelDetail {
                    lineup: None,
                    schedule,
                    card,
                    programme: Vec::new(),
                }
            }
        };
        Ok(detail)
    }

    fn valid_collection(&self, e: &CollectionSourceEvidence) -> bool {
        e.version == COLLECTION_SOURCE_VERSION
            && e.complete
            && e.server_id.to_string() == self.grant.server_id
            && e.owner_id.to_string() == self.grant.account_id
            && e.corpus_revision == self.grant.corpus_revision
            && e.policy_revision == self.grant.policy_revision
            && e.libraries.len() <= MAX_SOURCE_LIBRARIES
            && e.libraries.iter().all(|l| {
                self.grant.permitted_libraries.contains(&l.0.to_string())
            })
    }

    fn forecast_limit(&self, limit: u16) -> Result<(), Error> {
        let support = self.support();
        if !support.personal {
            return Err(Error::Unsupported);
        }
        if !(1..=support.max_forecast).contains(&limit) {
            return Err(Error::Invalid);
        }
        Ok(())
    }

    /// A bounded personal forecast. The caller supplies the revision it read
    /// with the definition to decode the answer.
    pub fn forecast(
        &self,
        channel: &str,
        limit: u16,
    ) -> Result<FeatureRequest, Error> {
        self.forecast_limit(limit)?;
        id(channel)?;
        Ok(self.negotiate(
            FeatureRequest::new(
                FeatureMethod::Get,
                routes::FORECAST.replace("{id}", channel),
                MAX_BYTES,
            )
            .parameter("limit", limit),
        ))
    }

    /// Never keep an older forecast after a definition or access change.
    pub fn decode_forecast(
        &self,
        revision: u64,
        limit: u16,
        status: u16,
        retry_after: Option<&str>,
        body: &[u8],
    ) -> Result<ChannelForecast, Refusal> {
        self.forecast_limit(limit).map_err(|_| Refusal::Malformed)?;
        self.project_forecast(
            response::decode(status, retry_after, body, MAX_BYTES)?,
            revision,
            usize::from(limit),
        )
    }

    fn project_forecast(
        &self,
        forecast: ChannelForecastV2,
        revision: u64,
        limit: usize,
    ) -> Result<ChannelForecast, Refusal> {
        if forecast.policy_revision != self.grant.policy_revision
            || forecast.corpus_revision != self.grant.corpus_revision
            || forecast.definition_revision != revision
            || forecast.refresh_after_ms == 0
            || forecast.turns.len() > PERSONAL_MAX_FORECAST_ITEMS
            || forecast.notices.len() > PERSONAL_MAX_SOURCES
            || forecast.turns.iter().map(|t| t.items.len()).sum::<usize>()
                > limit
        {
            return Err(Refusal::Malformed);
        }
        let mut keys = HashSet::new();
        let mut programme = Vec::new();
        let turn_count = forecast.turns.len();
        for (index, turn) in forecast.turns.into_iter().enumerate() {
            if turn.source_id.is_nil()
                || !present(&turn.preview_turn_key, 512)
                || !keys.insert(turn.preview_turn_key.clone())
            {
                return Err(Refusal::Malformed);
            }
            let count = u16::try_from(turn.items.len())
                .map_err(|_| Refusal::Malformed)?;
            for (i, item) in turn.items.into_iter().enumerate() {
                if !valid_media(item.media_id, item.canonical_media_key)
                    || !present(&item.title, 4096)
                    || item.duration_ms == Some(0)
                {
                    return Err(Refusal::Malformed);
                }
                if !forecast.stale {
                    programme.push(ChannelProgramme {
                        item: item.media_id.into(),
                        key: format!("{}:{i}", turn.preview_turn_key),
                        title: item.title,
                        duration_ms: item.duration_ms,
                        resume_ms: item.resume_position_ms,
                        locked: false,
                        turn: Some(ChannelTurnPosition {
                            number: u16::try_from(index + 1)
                                .map_err(|_| Refusal::Malformed)?,
                            source_id: turn.source_id.to_string(),
                            position: u16::try_from(i + 1)
                                .map_err(|_| Refusal::Malformed)?,
                            count,
                            coverage: if !turn.partial {
                                ChannelTurnCoverage::Complete
                            } else if forecast.has_more
                                && index + 1 == turn_count
                            {
                                ChannelTurnCoverage::PreviewLimit
                            } else {
                                ChannelTurnCoverage::Short
                            },
                            independent: turn.progress_policy
                                == ChannelProgressPolicy::Independent,
                        }),
                    });
                }
            }
        }
        Ok(ChannelForecast {
            programme,
            refresh_after_ms: forecast.refresh_after_ms,
            stale: forecast.stale,
            more: forecast.has_more,
        })
    }

    /// Following membership belongs to this account and is reloaded after a
    /// follow command. A canonical series is independent of a local file.
    pub fn following(&self) -> Result<FeatureRequest, Error> {
        if !self.support().follow {
            return Err(Error::Unsupported);
        }
        Ok(self.negotiate(FeatureRequest::new(
            FeatureMethod::Get,
            routes::FOLLOWING,
            MAX_BYTES,
        )))
    }

    /// Refuse ambiguous membership rather than merging channels.
    pub fn decode_following(
        &self,
        status: u16,
        retry_after: Option<&str>,
        body: &[u8],
    ) -> Result<Vec<ChannelMembership>, Refusal> {
        let rows: FollowingResponse =
            response::decode(status, retry_after, body, MAX_BYTES)?;
        if !self.support().follow || rows.members.len() > PERSONAL_MAX_SOURCES {
            return Err(Refusal::Malformed);
        }
        let mut sources = HashSet::new();
        // Distinct ordinary sources may point at the same canonical series.
        let channel = rows.members.first().map(|m| m.channel_id);
        rows.members
            .into_iter()
            .map(|m| {
                if m.channel_id.is_nil()
                    || Some(m.channel_id) != channel
                    || m.source_id.is_nil()
                    || !m.canonical_series_key.is_valid()
                    || !sources.insert(m.source_id)
                {
                    return Err(Refusal::Malformed);
                }
                Ok(ChannelMembership {
                    channel_id: m.channel_id.to_string(),
                    source_id: m.source_id.to_string(),
                    series: m.canonical_series_key.series_id,
                })
            })
            .collect()
    }
}

/// Membership in this account's Following channel.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChannelMembership {
    /// Owner's personal channel.
    pub channel_id: String,
    /// Source inside that channel.
    pub source_id: String,
    /// Positive TMDB series identity, not a media UUID.
    pub series: u64,
}

fn valid_media(media: MediaID, canonical: CanonicalMediaKey) -> bool {
    playable(media)
        && canonical.is_valid()
        && matches!(
            (media, canonical),
            (MediaID::Movie(_), CanonicalMediaKey::Movie { .. })
                | (MediaID::Episode(_), CanonicalMediaKey::Episode { .. })
        )
}
