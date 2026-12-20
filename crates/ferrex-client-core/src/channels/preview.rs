//! Only a confirmed, unexpired preview can become a definition write.
mod saved;
use super::write::Expected;
use super::*;
use crate::references::ContentRoute;
use ferrex_api_types::{
    api::types::collections::CollectionId,
    types::{LibraryId, SeriesID},
};
pub use saved::ChannelSavedSource;
use saved::SavedInput;

/// Personal settings advertised by this server only.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ChannelEditorOptions {
    /// A single movie or episode.
    pub one_item: bool,
    /// A fixed number of episodes.
    pub episode_count: bool,
    /// A target duration.
    pub approximate_time: bool,
    /// Play sources in the listed order.
    pub ordered: bool,
    /// Shuffle sources at the beginning of every round.
    pub shuffled: bool,
    /// Number of outer sources available.
    pub max_sources: u16,
    /// Maximum titles in one turn.
    pub max_turn_items: u16,
    /// Collection traversal options.
    pub rotations: Vec<ScheduleRotation>,
    /// Reruns are available for independent sources.
    pub repeat: bool,
}

impl ChannelClient {
    /// Keep optional controls in sync with the preview contract.
    pub fn editor_options(&self) -> ChannelEditorOptions {
        let Some(caps) = self
            .caps
            .personal_channels
            .as_ref()
            .filter(|_| self.support().personal)
        else {
            return ChannelEditorOptions::default();
        };
        let supports =
            |key: &str| caps.turn_lengths.iter().any(|kind| kind == key);
        ChannelEditorOptions {
            one_item: supports("one_item"),
            episode_count: supports("episode_count"),
            approximate_time: supports("approximate_time"),
            ordered: caps.source_orders.contains(&SourceOrder::Ordered),
            shuffled: caps.source_orders.contains(&SourceOrder::ShuffledRounds),
            max_sources: caps.max_sources,
            max_turn_items: caps.max_turn_items,
            rotations: caps
                .collection_processing
                .iter()
                .map(|c| match c {
                    CollectionProcessing::AfterEpisode => {
                        ScheduleRotation::Episode
                    }
                    CollectionProcessing::AfterTurn => ScheduleRotation::Turn,
                    CollectionProcessing::AfterSeries => {
                        ScheduleRotation::Series
                    }
                })
                .collect(),
            repeat: caps.caught_up.contains(&CaughtUpBehavior::Repeat),
        }
    }
}

/// An editable source in a personal schedule.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScheduleSourceKind {
    /// A single show.
    Series,
    /// A private collection.
    Collection,
}

/// When to move on to the next item in a source collection.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScheduleRotation {
    /// Each episode advances the collection cursor.
    Episode,
    /// Advance at the end of each turn.
    Turn,
    /// Stay with the same series until it is caught up.
    Series,
}

/// Ordinary watch state or an independent channel cursor.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScheduleProgress {
    /// Read ordinary watch history.
    Ordinary,
    /// Preserve a cursor for an existing source.
    Retain,
    /// Initialize an independent cursor using current watch history.
    FromOrdinary,
    /// Initialize an independent cursor from the beginning.
    Beginning,
}

/// Source IDs stay stable across edits and are distinct from media IDs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScheduleSource {
    /// Per-schedule source identity.
    pub source_id: String,
    /// What the target UUID identifies.
    pub kind: ScheduleSourceKind,
    /// Local series or collection UUID.
    pub target: String,
    /// How to advance a collection source.
    pub rotation: ScheduleRotation,
    /// Cursor policy.
    pub progress: ScheduleProgress,
    /// Independent cursors can start again after catching up.
    pub repeat_when_caught_up: bool,
}

/// The personal scheduler's ordered sources. A turn length sets at most
/// one of episodes or time. Neither means a single item.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChannelSchedule {
    /// Shuffle sources on each round.
    pub shuffle: bool,
    /// Target episode count.
    pub episodes: Option<u16>,
    /// Target duration.
    pub time_ms: Option<u64>,
    /// Ordered, bounded sources.
    pub sources: Vec<ScheduleSource>,
}

/// Presentation reasons only. A warning may name unavailable media or
/// contain arbitrary author text, so keep the message on this side of the bridge.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum ChannelReviewNotice {
    /// The requested limit excluded some results.
    Limited,
    /// A selected series had no matching episodes.
    NoEpisodes,
    /// At least one result could no longer be played.
    Omitted,
    /// An empty finite channel cannot be played.
    Empty,
    /// The server could not supply this source.
    Unavailable {
        /// A source in the verified draft.
        source: String,
    },
    /// This source currently contributes no programmes.
    Waiting {
        /// A source in the verified draft.
        source: String,
    },
    /// The source still needs its progress setting.
    StartingPoint {
        /// A source in the verified draft.
        source: String,
    },
    /// Keep a visible warning for new or unfamiliar reasons.
    Other,
}

impl ChannelReviewNotice {
    // V1 has prose diagnostics only. Classify for display, never for admission.
    fn finite(message: &str) -> Self {
        match message {
            "Lineup was limited to the requested size." => Self::Limited,
            "A selected series has no available unwatched episodes." => {
                Self::NoEpisodes
            }
            "This channel has no playable entries."
            | "This channel has no playable entries; adjust its selection before starting." => {
                Self::Empty
            }
            text if text.ends_with(" is unavailable and was omitted.") => {
                Self::Omitted
            }
            _ => Self::Other,
        }
    }

    fn personal(notice: &SourceNotice) -> Self {
        let source = notice.source_id.to_string();
        match notice.state {
            SourceReadiness::Unavailable => Self::Unavailable { source },
            SourceReadiness::Waiting => Self::Waiting { source },
            SourceReadiness::NeedsStartingPoint => {
                Self::StartingPoint { source }
            }
            SourceReadiness::Ready => Self::Other,
        }
    }

    fn unique(values: impl Iterator<Item = Self>) -> Vec<Self> {
        let mut seen = HashSet::new();
        values.filter(|v| seen.insert(v.clone())).collect()
    }
}

/// A preview the host can display. The save authorization stays in the
/// opaque handle and expires on the host clock.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChannelPreviewView {
    /// Title the server evaluated.
    pub title: String,
    /// Finite occurrences or a current forecast.
    pub programme: Vec<ChannelProgramme>,
    /// Absolute Unix time in milliseconds for both kinds.
    pub expires_ms: i64,
    /// Count only. Warnings may contain private titles.
    pub warning_count: u32,
    /// Distinct display reasons without unverified names or free text.
    pub notices: Vec<ChannelReviewNotice>,
    /// Independent cursor initialization still required.
    pub needs_choice: bool,
}

impl From<&SourceEntryDraft> for ScheduleSource {
    fn from(row: &SourceEntryDraft) -> Self {
        let (kind, target) = match row.source {
            PersonalChannelSource::Collection { collection_id } => {
                (ScheduleSourceKind::Collection, collection_id.0)
            }
            PersonalChannelSource::Series { media_id } => {
                (ScheduleSourceKind::Series, *media_id.as_uuid())
            }
        };
        Self {
            kind,
            target: target.to_string(),
            source_id: row.source_id.to_string(),
            rotation: match row.collection_processing {
                CollectionProcessing::AfterEpisode => ScheduleRotation::Episode,
                CollectionProcessing::AfterTurn => ScheduleRotation::Turn,
                CollectionProcessing::AfterSeries => ScheduleRotation::Series,
            },
            progress: match (row.progress_policy, row.independent_start) {
                (ChannelProgressPolicy::Ordinary, _) => {
                    ScheduleProgress::Ordinary
                }
                (_, None) => ScheduleProgress::Retain,
                (_, Some(IndependentStart::FromOrdinary)) => {
                    ScheduleProgress::FromOrdinary
                }
                (_, Some(IndependentStart::Beginning)) => {
                    ScheduleProgress::Beginning
                }
            },
            repeat_when_caught_up: row.caught_up == CaughtUpBehavior::Repeat,
        }
    }
}

impl From<&PersonalChannelDefinitionV2> for ChannelSchedule {
    fn from(row: &PersonalChannelDefinitionV2) -> Self {
        let (episodes, time_ms) = match row.turn_length {
            TurnLength::OneItem => (None, None),
            TurnLength::EpisodeCount { episodes } => (Some(episodes), None),
            TurnLength::ApproximateTime { target_ms } => {
                (None, Some(target_ms))
            }
        };
        Self {
            shuffle: row.source_order == SourceOrder::ShuffledRounds,
            episodes,
            time_ms,
            sources: row.sources.iter().map(Into::into).collect(),
        }
    }
}

impl ScheduleSource {
    fn wire(
        &self,
        caps: &PersonalChannelsCapability,
        collections: bool,
    ) -> Result<SourceEntryDraft, Error> {
        let target = id(&self.target)?;
        let source = match self.kind {
            ScheduleSourceKind::Series => PersonalChannelSource::Series {
                media_id: MediaID::Series(SeriesID(target)),
            },
            ScheduleSourceKind::Collection if collections => {
                PersonalChannelSource::Collection {
                    collection_id: CollectionId(target),
                }
            }
            _ => return Err(Error::Unsupported),
        };
        let collection_processing = match self.rotation {
            ScheduleRotation::Episode => CollectionProcessing::AfterEpisode,
            ScheduleRotation::Turn => CollectionProcessing::AfterTurn,
            ScheduleRotation::Series => CollectionProcessing::AfterSeries,
        };
        let (progress_policy, independent_start) = match self.progress {
            ScheduleProgress::Ordinary => {
                (ChannelProgressPolicy::Ordinary, None)
            }
            ScheduleProgress::Retain => {
                (ChannelProgressPolicy::Independent, None)
            }
            ScheduleProgress::FromOrdinary => (
                ChannelProgressPolicy::Independent,
                Some(IndependentStart::FromOrdinary),
            ),
            ScheduleProgress::Beginning => (
                ChannelProgressPolicy::Independent,
                Some(IndependentStart::Beginning),
            ),
        };
        let caught_up = if self.repeat_when_caught_up {
            CaughtUpBehavior::Repeat
        } else {
            CaughtUpBehavior::Wait
        };
        if !caps.collection_processing.contains(&collection_processing)
            || !caps.progress_policies.contains(&progress_policy)
            || !caps.caught_up.contains(&caught_up)
            || independent_start
                .is_some_and(|choice| !caps.independent_start.contains(&choice))
        {
            return Err(Error::Unsupported);
        }
        Ok(SourceEntryDraft {
            source_id: id(&self.source_id)?,
            source,
            collection_processing,
            progress_policy,
            independent_start,
            caught_up,
        })
    }
}

#[derive(Debug)]
enum Input {
    Lineup(ChannelPreviewRequest),
    Saved(Box<SavedInput>),
    Collection(CollectionChannelPreviewRequest),
    Personal(
        PersonalChannelPreviewRequest,
        Option<Vec<ChannelEpisodeEdit>>,
    ),
}

/// Bound preview input and capabilities. The exact request is compared to
/// the echo before any result is offered to the user.
#[derive(Debug)]
pub struct ChannelDraft {
    client: ChannelClient,
    base: Option<ChannelBase>,
    input: Input,
}

/// Proof of one complete preview under a specific account, server and
/// policy. Dropping this handle cancels the unsent edit.
#[derive(Debug)]
pub struct ConfirmedChannel {
    client: ChannelClient,
    base: Option<ChannelBase>,
    kind: ChannelKind,
    preview: Uuid,
    view: ChannelPreviewView,
    episodes: Vec<ChannelSeriesChoice>,
}

impl ChannelClient {
    fn prepare(
        &self,
        title: &str,
        kind: ChannelKind,
        base: Option<&ChannelBase>,
    ) -> Result<(), Error> {
        if !present(title, 200) {
            return Err(Error::Invalid);
        }
        if let Some(base) = base {
            self.base(base)?;
            if kind != base.kind {
                return Err(Error::Invalid);
            }
        }
        Ok(())
    }

    fn policy(&self, limit: u16) -> Result<ChannelPolicy, Error> {
        if limit == 0 || limit > self.support().max_entries {
            return Err(Error::Invalid);
        }
        if !self.caps.repeat.contains(&ChannelRepeat::Stop) {
            return Err(Error::Unsupported);
        }
        Ok(ChannelPolicy {
            max_entries: limit,
            repeat: ChannelRepeat::Stop,
        })
    }

    /// Create or replace a manual finite channel with resolved items.
    pub fn manual(
        &self,
        title: &str,
        items: &[ContentRoute],
        limit: u16,
        base: Option<ChannelBase>,
    ) -> Result<ChannelDraft, Error> {
        self.prepare(title, ChannelKind::Finite, base.as_ref())?;
        if !(1..=CHANNEL_MAX_ENTRIES).contains(&items.len()) {
            return Err(Error::Invalid);
        }
        let mut libraries = Vec::new();
        let mut media_ids = Vec::new();
        for row in items {
            let library = LibraryId(id(&row.library_id)?);
            if !self.grant.permitted_libraries.contains(&row.library_id) {
                return Err(Error::Stale);
            }
            if !libraries.contains(&library) {
                libraries.push(library);
            }
            let media_id = row.item.wire()?;
            if matches!(media_id, MediaID::Season(_)) {
                return Err(Error::Invalid);
            }
            media_ids.push(media_id);
        }
        let request = ChannelPreviewRequest {
            title: title.trim().into(),
            library_id: libraries.remove(0),
            additional_library_ids: libraries,
            source: ChannelSource::Manual { media_ids },
            policy: self.policy(limit)?,
        };
        Ok(ChannelDraft {
            client: self.clone(),
            base,
            input: Input::Lineup(request),
        })
    }

    /// Preview one fixed lineup selected by the advertised libraries.
    pub fn filtered(
        &self,
        title: &str,
        filter: &ChannelLineupFilter,
        limit: u16,
        base: Option<ChannelBase>,
    ) -> Result<ChannelDraft, Error> {
        self.prepare(title, ChannelKind::Finite, base.as_ref())?;
        let request =
            filter.request(&self.grant, title, self.policy(limit)?)?;
        Ok(ChannelDraft {
            client: self.clone(),
            base,
            input: Input::Lineup(request),
        })
    }

    /// Ask the server to expand a collection completely before applying
    /// the finite cap. The host never sends a partial member list.
    pub fn collection(
        &self,
        title: &str,
        collection: &str,
        limit: u16,
        base: Option<ChannelBase>,
    ) -> Result<ChannelDraft, Error> {
        self.prepare(title, ChannelKind::Finite, base.as_ref())?;
        if !self.support().collections {
            return Err(Error::Unsupported);
        }
        let request = CollectionChannelPreviewRequest {
            title: title.trim().into(),
            collection_id: CollectionId(id(collection)?),
            policy: self.policy(limit)?,
        };
        Ok(ChannelDraft {
            client: self.clone(),
            base,
            input: Input::Collection(request),
        })
    }

    /// Use only advertised turn lengths and source policies.
    pub fn personal(
        &self,
        title: &str,
        schedule: &ChannelSchedule,
        base: Option<ChannelBase>,
    ) -> Result<ChannelDraft, Error> {
        self.prepare(title, ChannelKind::Personal, base.as_ref())?;
        let caps = self
            .caps
            .personal_channels
            .as_ref()
            .filter(|_| self.support().personal)
            .ok_or(Error::Unsupported)?;
        if schedule.sources.len() > usize::from(caps.max_sources)
            || (base.is_none() && schedule.sources.is_empty())
        {
            return Err(Error::Invalid);
        }
        let (turn_length, wire) = match (schedule.episodes, schedule.time_ms) {
            (None, None) => (TurnLength::OneItem, "one_item"),
            (Some(episodes), None)
                if episodes > 0 && episodes <= caps.max_turn_items =>
            {
                (TurnLength::EpisodeCount { episodes }, "episode_count")
            }
            (None, Some(target_ms))
                if target_ms > 0 && i64::try_from(target_ms).is_ok() =>
            {
                (
                    TurnLength::ApproximateTime { target_ms },
                    "approximate_time",
                )
            }
            _ => return Err(Error::Invalid),
        };
        let source_order = if schedule.shuffle {
            SourceOrder::ShuffledRounds
        } else {
            SourceOrder::Ordered
        };
        if !caps.source_orders.contains(&source_order)
            || !caps.turn_lengths.iter().any(|t| t == wire)
        {
            return Err(Error::Unsupported);
        }
        let sources = schedule
            .sources
            .iter()
            .map(|row| row.wire(caps, self.support().collections))
            .collect::<Result<Vec<_>, _>>()?;
        if !valid_sources(&sources) {
            return Err(Error::Invalid);
        }
        let request = PersonalChannelPreviewRequest {
            channel_id: base.as_ref().map(|b| id(&b.id)).transpose()?,
            expected_definition_revision: base.as_ref().map(|b| b.revision),
            draft: PersonalChannelDraft {
                title: title.trim().into(),
                source_order,
                turn_length,
                sources,
            },
        };
        Ok(ChannelDraft {
            client: self.clone(),
            base,
            input: Input::Personal(request, None),
        })
    }

    /// Preview sources and independent episode limits together. A future
    /// server can support ordinary previews without supporting episode edits.
    pub fn choose_episodes(
        &self,
        title: &str,
        schedule: &ChannelSchedule,
        base: Option<ChannelBase>,
        edits: Vec<ChannelEpisodeEdit>,
    ) -> Result<ChannelDraft, Error> {
        if !self.extras.episodes {
            return Err(Error::Unsupported);
        }
        let mut draft = self.personal(title, schedule, base)?;
        let mut keys = HashSet::new();
        let mut ids = HashSet::new();
        if edits.len() > SELECTION_MAX_EDITS
            || edits.iter().any(|e| {
                !present(&e.key, 128)
                    || !keys.insert(&e.key)
                    || !ids.insert(&e.series)
                    || e.wire().is_err()
            })
        {
            return Err(Error::Invalid);
        }
        let Input::Personal(_, requested) = &mut draft.input else {
            return Err(Error::Invalid);
        };
        *requested = Some(edits);
        Ok(draft)
    }
}

impl ChannelDraft {
    /// Relative transport. Manual and filtered lineups use the base endpoint.
    pub fn request(&self) -> Result<FeatureRequest, Error> {
        let post = |path: &str| FeatureRequest::post_read(path, MAX_BYTES);
        match &self.input {
            Input::Saved(saved) => {
                post(&format!("{ROOT}/preview")).with_body(&saved.request)
            }
            Input::Lineup(v) => post(&format!("{ROOT}/preview")).with_body(v),
            Input::Collection(v) => post(routes::COLLECTION_PREVIEW)
                .parameter(
                    "collection_source_version",
                    COLLECTION_SOURCE_VERSION,
                )
                .with_body(v),
            Input::Personal(preview, Some(edits)) => self
                .client
                .negotiate(
                    post(routes::SELECTION_PREVIEW)
                        .parameter("version", INDEPENDENT_SELECTION_VERSION),
                )
                .with_body(&SelectionAwarePersonalPreviewRequestV1 {
                    version: INDEPENDENT_SELECTION_VERSION,
                    preview: preview.clone(),
                    edits: edits
                        .iter()
                        .map(ChannelEpisodeEdit::wire)
                        .collect::<Result<Vec<_>, _>>()?,
                }),
            Input::Personal(v, None) => self
                .client
                .negotiate(post(routes::PERSONAL_PREVIEW))
                .with_body(v),
        }
    }

    /// A stale forecast, wrong collection or mismatched echo cannot become
    /// a save. Finite expiry uses seconds, personal expiry milliseconds.
    pub fn confirm(
        &self,
        status: u16,
        retry_after: Option<&str>,
        body: &[u8],
    ) -> Result<ConfirmedChannel, Refusal> {
        let mut episodes = Vec::new();
        let (kind, preview, view) = if let Input::Personal(input, edits) =
            &self.input
        {
            let answer: PersonalChannelPreviewV2 = if let Some(edits) = edits {
                let response: SelectionAwarePersonalPreviewV1 =
                    response::decode(status, retry_after, body, MAX_BYTES)?;
                if response.version != INDEPENDENT_SELECTION_VERSION
                    || response.channel_id != input.channel_id
                    || response.expected_definition_revision
                        != input.expected_definition_revision
                    || response.preview.content_hash.is_empty()
                {
                    return Err(Refusal::Malformed);
                }
                episodes =
                    self.client.series_choices(response.selections, edits)?;
                response.preview
            } else {
                response::decode(status, retry_after, body, MAX_BYTES)?
            };
            if answer.schema_version != PERSONAL_CHANNEL_SCHEMA_VERSION
                || answer.draft != input.draft
                || answer.channel_id != input.channel_id
                || answer.expected_definition_revision
                    != input.expected_definition_revision
                || answer.source_evidence.len() != input.draft.sources.len()
                || answer.forecast.stale
            {
                return Err(Refusal::Malformed);
            }
            let source_ids = input
                .draft
                .sources
                .iter()
                .map(|s| s.source_id)
                .collect::<HashSet<_>>();
            let mut seen = HashSet::new();
            for e in answer.source_evidence {
                if !e.complete
                    || e.policy_revision != self.client.grant.policy_revision
                    || e.corpus_revision != self.client.grant.corpus_revision
                    || !seen.insert(e.source_id)
                    || e.canonical_series_key.is_some_and(|key| !key.is_valid())
                    || !input.draft.sources.iter().any(|s| {
                        s.source_id == e.source_id
                            && match (&s.source, &e.collection_evidence) {
                                (
                                    PersonalChannelSource::Series { .. },
                                    None,
                                ) => true,
                                (
                                    PersonalChannelSource::Collection {
                                        collection_id,
                                    },
                                    Some(c),
                                ) => {
                                    *collection_id == c.collection_id
                                        && self.client.valid_collection(c)
                                        && e.source_revision
                                            == c.definition_revision
                                }
                                _ => false,
                            }
                    })
                {
                    return Err(Refusal::Malformed);
                }
            }
            if !answer
                .initialization
                .iter()
                .all(|row| source_ids.contains(&row.source_id))
                || !answer
                    .forecast
                    .turns
                    .iter()
                    .all(|row| source_ids.contains(&row.source_id))
                || !answer
                    .warnings
                    .iter()
                    .all(|notice| source_ids.contains(&notice.source_id))
            {
                return Err(Refusal::Malformed);
            }
            let revision = input
                .expected_definition_revision
                .unwrap_or_default()
                .checked_add(1)
                .ok_or(Refusal::Malformed)?;
            let notices = ChannelReviewNotice::unique(
                answer
                    .warnings
                    .iter()
                    .chain(&answer.forecast.notices)
                    .filter(|v| source_ids.contains(&v.source_id))
                    .map(ChannelReviewNotice::personal),
            );
            let forecast = self.client.project_forecast(
                answer.forecast,
                revision,
                PERSONAL_MAX_FORECAST_ITEMS,
            )?;
            let needs_choice = answer.initialization.iter().any(|i| {
                i.disposition == InitializationDisposition::RequiresChoice
            });
            (
                ChannelKind::Personal,
                answer.preview_id,
                ChannelPreviewView {
                    programme: forecast.programme,
                    title: answer.draft.title,
                    expires_ms: answer.expires_at,
                    warning_count: answer.warnings.len() as u32,
                    notices,
                    needs_choice,
                },
            )
        } else {
            let answer: ChannelPreview =
                response::decode(status, retry_after, body, MAX_BYTES)?;
            let matches = match &self.input {
                Input::Saved(input) => input.accepts(&answer),
                Input::Lineup(expected) => {
                    expected == &answer.request
                        && answer.collection_source.is_none()
                        && answer.authoring_provenance.is_none()
                        && match &expected.source {
                            ChannelSource::Manual { media_ids } => {
                                answer.entries.iter().all(|r| {
                                    media_ids.contains(&r.source_media_id)
                                })
                            }
                            ChannelSource::Filter { .. } => true,
                            _ => false,
                        }
                }
                Input::Collection(expected) => {
                    answer.request.title == expected.title
                        && answer.request.policy == expected.policy
                        && matches!(answer.request.source,ChannelSource::Collection{collection_id} if collection_id==expected.collection_id)
                        && answer.collection_source.as_ref().is_some_and(|e| {
                            e.collection_id == expected.collection_id
                                && self.client.valid_collection(e)
                        })
                }
                Input::Personal(..) => false,
            };
            if !matches
                || !saved::intact_filter(&answer.request, body, false)
                || answer.schema_version != CHANNEL_SCHEMA_VERSION
                || answer.entries.len()
                    > usize::from(answer.request.policy.max_entries)
                || !std::iter::once(&answer.request.library_id)
                    .chain(answer.request.additional_library_ids.iter())
                    .all(|lib| {
                        self.client
                            .grant
                            .permitted_libraries
                            .contains(&lib.0.to_string())
                    })
            {
                return Err(Refusal::Malformed);
            }
            (
                ChannelKind::Finite,
                answer.preview_id,
                ChannelPreviewView {
                    title: answer.request.title,
                    programme: project(&answer.entries)?,
                    expires_ms: answer
                        .expires_at
                        .checked_mul(1000)
                        .ok_or(Refusal::Malformed)?,
                    warning_count: answer.warnings.len() as u32,
                    notices: ChannelReviewNotice::unique(
                        answer
                            .warnings
                            .iter()
                            .map(|s| ChannelReviewNotice::finite(s)),
                    ),
                    needs_choice: false,
                },
            )
        };
        if preview.is_nil() || view.expires_ms <= 0 {
            return Err(Refusal::Malformed);
        }
        Ok(ConfirmedChannel {
            client: self.client.clone(),
            base: self.base.clone(),
            kind,
            preview,
            view,
            episodes,
        })
    }
}

impl ConfirmedChannel {
    /// Episode choices are display-only until Save binds this exact preview.
    pub fn episodes(&self) -> Vec<ChannelSeriesChoice> {
        self.episodes.clone()
    }
    /// The point-in-time display for confirmation.
    pub fn view(&self) -> ChannelPreviewView {
        self.view.clone()
    }

    /// Generate a command once after explicit confirmation. The clocks and
    /// operation IDs belong to the platform, not the decoder.
    pub fn save(
        &self,
        grant: &FeatureGrant,
        operation: &str,
        now_ms: i64,
    ) -> Result<ChannelMutation, Error> {
        if grant != &self.client.grant
            || self.view.needs_choice
            || now_ms <= 0
            || now_ms >= self.view.expires_ms
        {
            return Err(Error::Stale);
        }
        let command_id = id(operation)?;
        let preview_id = self.preview;
        let request = if let Some(base) = &self.base {
            FeatureRequest::new(
                FeatureMethod::Put,
                format!("{ROOT}/{}", base.id),
                MAX_BYTES,
            )
            .with_body(&UpdateChannelRequest {
                preview_id,
                command_id,
                expected_revision: base.revision,
            })?
        } else {
            FeatureRequest::new(FeatureMethod::Post, ROOT, MAX_BYTES)
                .with_body(&SaveChannelRequest {
                    preview_id,
                    command_id,
                })?
        };
        Ok(ChannelMutation {
            client: self.client.clone(),
            request: self.client.negotiate(request),
            operation: Some(command_id),
            expected: Expected::Save {
                base: self.base.clone(),
                kind: self.kind,
                preview: preview_id,
            },
        })
    }
}
