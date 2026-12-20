//! Command preparation. Receipts never implicitly authorize playback.
use super::ChannelClientHandle;
use ferrex_client_core::{
    ResponseError,
    channels::{
        ChannelBase, ChannelChange, ChannelDetail, ChannelDraft,
        ChannelEditorOptions, ChannelEpisodeEdit, ChannelKind,
        ChannelLineupFilter, ChannelMutation, ChannelPreviewView,
        ChannelProgramme, ChannelReviewNotice, ChannelSavedSource,
        ChannelSchedule, ChannelSeriesChoice, ConfirmedChannel,
        ScheduleProgress, ScheduleRotation, ScheduleSource, ScheduleSourceKind,
    },
    feature::{FeatureGrant, FeatureRequest, FeatureRequestError},
    references::{ContentId, ContentRoute},
};
use std::sync::Arc;
#[uniffi::remote(Record)]
pub struct ChannelBase {
    pub id: String,
    pub revision: u64,
    pub kind: ChannelKind,
}

#[uniffi::remote(Record)]
pub struct ChannelChange {
    pub channel: String,
    pub revision: u64,
    pub archived: bool,
    pub already_following: bool,
}

#[uniffi::remote(Record)]
pub struct ChannelEditorOptions {
    pub one_item: bool,
    pub episode_count: bool,
    pub approximate_time: bool,
    pub ordered: bool,
    pub shuffled: bool,
    pub max_sources: u16,
    pub max_turn_items: u16,
    pub rotations: Vec<ScheduleRotation>,
    pub repeat: bool,
}

#[uniffi::remote(Enum)]
pub enum ScheduleSourceKind {
    Series,
    Collection,
}

#[uniffi::remote(Enum)]
pub enum ScheduleRotation {
    Episode,
    Turn,
    Series,
}

#[uniffi::remote(Enum)]
pub enum ScheduleProgress {
    Ordinary,
    Retain,
    FromOrdinary,
    Beginning,
}

#[uniffi::remote(Record)]
pub struct ScheduleSource {
    pub source_id: String,
    pub kind: ScheduleSourceKind,
    pub target: String,
    pub rotation: ScheduleRotation,
    pub progress: ScheduleProgress,
    pub repeat_when_caught_up: bool,
}

#[uniffi::remote(Record)]
pub struct ChannelSchedule {
    pub shuffle: bool,
    pub episodes: Option<u16>,
    pub time_ms: Option<u64>,
    pub sources: Vec<ScheduleSource>,
}

#[uniffi::remote(Enum)]
pub enum ChannelReviewNotice {
    Limited,
    NoEpisodes,
    Omitted,
    Empty,
    Unavailable { source: String },
    Waiting { source: String },
    StartingPoint { source: String },
    Other,
}

#[uniffi::remote(Record)]
pub struct ChannelPreviewView {
    pub title: String,
    pub programme: Vec<ChannelProgramme>,
    pub expires_ms: i64,
    pub warning_count: u32,
    pub notices: Vec<ChannelReviewNotice>,
    pub needs_choice: bool,
}

#[derive(Debug, uniffi::Object)]
pub struct ChannelDraftHandle(ChannelDraft);

#[derive(Debug, uniffi::Object)]
pub struct ChannelSavedSourceHandle(ChannelSavedSource);

#[derive(Debug, uniffi::Record)]
pub struct ChannelEditTarget {
    pub detail: ChannelDetail,
    pub saved: Option<Arc<ChannelSavedSourceHandle>>,
}

#[uniffi::export]
impl ChannelSavedSourceHandle {
    pub fn authored(&self) -> bool {
        self.0.authored()
    }

    pub fn limit(&self) -> u16 {
        self.0.limit()
    }

    pub fn preview(
        &self,
        grant: FeatureGrant,
        base: ChannelBase,
        title: String,
    ) -> Result<Arc<ChannelDraftHandle>, FeatureRequestError> {
        self.0
            .preview(&grant, &base, &title)
            .map(|draft| Arc::new(ChannelDraftHandle(draft)))
    }
}

#[uniffi::export]
impl ChannelClientHandle {
    pub fn decode_for_edit(
        &self,
        channel: String,
        status: u16,
        retry_after: Option<String>,
        body: Vec<u8>,
    ) -> Result<ChannelEditTarget, ResponseError> {
        let (detail, saved) = self.0.decode_for_edit(
            &channel,
            status,
            retry_after.as_deref(),
            &body,
        )?;
        Ok(ChannelEditTarget {
            detail,
            saved: saved
                .map(|source| Arc::new(ChannelSavedSourceHandle(source))),
        })
    }
}

#[derive(Debug, uniffi::Object)]
pub struct ConfirmedChannelHandle(ConfirmedChannel);

#[derive(Debug, uniffi::Object)]
pub struct ChannelMutationHandle(ChannelMutation);

#[uniffi::export]
impl ChannelClientHandle {
    pub fn editor_options(&self) -> ChannelEditorOptions {
        self.0.editor_options()
    }

    pub fn archive(
        &self,
        base: ChannelBase,
        archived: bool,
    ) -> Result<Arc<ChannelMutationHandle>, FeatureRequestError> {
        self.0
            .archive(base, archived)
            .map(|m| Arc::new(ChannelMutationHandle(m)))
    }

    pub fn follow(
        &self,
        operation: String,
        item: ContentId,
        tmdb_series: u64,
    ) -> Result<Arc<ChannelMutationHandle>, FeatureRequestError> {
        self.0
            .follow(&operation, &item, tmdb_series)
            .map(|m| Arc::new(ChannelMutationHandle(m)))
    }

    pub fn manual(
        &self,
        title: String,
        items: Vec<ContentRoute>,
        limit: u16,
        base: Option<ChannelBase>,
    ) -> Result<Arc<ChannelDraftHandle>, FeatureRequestError> {
        self.0
            .manual(&title, &items, limit, base)
            .map(|d| Arc::new(ChannelDraftHandle(d)))
    }

    pub fn filtered(
        &self,
        title: String,
        filter: ChannelLineupFilter,
        limit: u16,
        base: Option<ChannelBase>,
    ) -> Result<Arc<ChannelDraftHandle>, FeatureRequestError> {
        self.0
            .filtered(&title, &filter, limit, base)
            .map(|d| Arc::new(ChannelDraftHandle(d)))
    }

    pub fn collection(
        &self,
        title: String,
        collection: String,
        limit: u16,
        base: Option<ChannelBase>,
    ) -> Result<Arc<ChannelDraftHandle>, FeatureRequestError> {
        self.0
            .collection(&title, &collection, limit, base)
            .map(|d| Arc::new(ChannelDraftHandle(d)))
    }

    pub fn choose_episodes(
        &self,
        title: String,
        schedule: ChannelSchedule,
        base: Option<ChannelBase>,
        edits: Vec<ChannelEpisodeEdit>,
    ) -> Result<Arc<ChannelDraftHandle>, FeatureRequestError> {
        self.0
            .choose_episodes(&title, &schedule, base, edits)
            .map(|d| Arc::new(ChannelDraftHandle(d)))
    }

    pub fn personal(
        &self,
        title: String,
        schedule: ChannelSchedule,
        base: Option<ChannelBase>,
    ) -> Result<Arc<ChannelDraftHandle>, FeatureRequestError> {
        self.0
            .personal(&title, &schedule, base)
            .map(|d| Arc::new(ChannelDraftHandle(d)))
    }
}

#[uniffi::export]
impl ChannelDraftHandle {
    pub fn request(&self) -> Result<FeatureRequest, FeatureRequestError> {
        self.0.request()
    }

    pub fn confirm(
        &self,
        status: u16,
        retry_after: Option<String>,
        body: Vec<u8>,
    ) -> Result<Arc<ConfirmedChannelHandle>, ResponseError> {
        self.0
            .confirm(status, retry_after.as_deref(), &body)
            .map(|c| Arc::new(ConfirmedChannelHandle(c)))
    }
}

#[uniffi::export]
impl ConfirmedChannelHandle {
    pub fn episodes(&self) -> Vec<ChannelSeriesChoice> {
        self.0.episodes()
    }

    pub fn view(&self) -> ChannelPreviewView {
        self.0.view()
    }

    pub fn save(
        &self,
        grant: FeatureGrant,
        operation: String,
        now_ms: i64,
    ) -> Result<Arc<ChannelMutationHandle>, FeatureRequestError> {
        self.0
            .save(&grant, &operation, now_ms)
            .map(|m| Arc::new(ChannelMutationHandle(m)))
    }
}

#[uniffi::export]
impl ChannelMutationHandle {
    pub fn operation(&self) -> Option<String> {
        self.0.operation()
    }

    pub fn request(
        &self,
        grant: FeatureGrant,
    ) -> Result<FeatureRequest, FeatureRequestError> {
        self.0.request(&grant)
    }

    pub fn decode(
        &self,
        status: u16,
        retry_after: Option<String>,
        body: Vec<u8>,
    ) -> Result<ChannelChange, ResponseError> {
        self.0.decode(status, retry_after.as_deref(), &body)
    }
}
