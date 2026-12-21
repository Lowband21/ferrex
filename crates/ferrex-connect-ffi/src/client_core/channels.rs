//! Private channels use the same generated transport values as Search.
use ferrex_client_core::{
    ResponseError,
    channels::{
        self, ChannelCard, ChannelClient, ChannelDetail, ChannelForecast,
        ChannelKind, ChannelLineupFilter, ChannelLineupInput,
        ChannelMembership, ChannelModeView, ChannelPhase, ChannelProgramme,
        ChannelSessionProgramme, ChannelSessionView, ChannelSupport,
        ChannelTurnCoverage, ChannelTurnPosition,
    },
    feature::{FeatureGrant, FeatureRequest, FeatureRequestError},
    references::ContentId,
};
use std::sync::Arc;
mod authoring;
mod cover;
mod extras;
mod playback;
use ferrex_client_core::channels::ChannelSchedule;

#[uniffi::remote(Record)]
pub struct ChannelSupport {
    pub max_entries: u16,
    pub collections: bool,
    pub personal: bool,
    pub max_forecast: u16,
    pub follow: bool,
    pub takeover: bool,
    pub item_navigation: bool,
    pub retained_resume: bool,
}

#[uniffi::remote(Enum)]
pub enum ChannelKind {
    Finite,
    Personal,
}

#[uniffi::remote(Record)]
pub struct ChannelCard {
    pub id: String,
    pub revision: u64,
    pub title: String,
    pub kind: ChannelKind,
    pub archived: bool,
    pub unavailable: bool,
    pub count: u32,
    pub following: bool,
}

#[uniffi::remote(Enum)]
pub enum ChannelTurnCoverage {
    Complete,
    Short,
    PreviewLimit,
}

#[uniffi::remote(Record)]
pub struct ChannelTurnPosition {
    pub number: u16,
    pub source_id: String,
    pub position: u16,
    pub count: u16,
    pub coverage: ChannelTurnCoverage,
    pub independent: bool,
}

#[uniffi::remote(Record)]
pub struct ChannelProgramme {
    pub item: ContentId,
    pub key: String,
    pub title: String,
    pub duration_ms: Option<u64>,
    pub resume_ms: u64,
    pub locked: bool,
    pub turn: Option<ChannelTurnPosition>,
}

#[uniffi::remote(Record)]
pub struct ChannelLineupFilter {
    pub libraries: Vec<String>,
    pub genre: String,
    pub title: String,
    pub minutes: Option<i64>,
}

#[uniffi::remote(Record)]
pub struct ChannelLineupInput {
    pub items: Vec<ContentId>,
    pub collection: Option<String>,
    pub filter: Option<ChannelLineupFilter>,
    pub limit: u16,
}

#[uniffi::remote(Record)]
pub struct ChannelDetail {
    pub lineup: Option<ChannelLineupInput>,
    pub schedule: Option<ChannelSchedule>,
    pub card: ChannelCard,
    pub programme: Vec<ChannelProgramme>,
}

#[uniffi::remote(Record)]
pub struct ChannelForecast {
    pub programme: Vec<ChannelProgramme>,
    pub refresh_after_ms: u64,
    pub stale: bool,
    pub more: bool,
}

#[uniffi::remote(Record)]
pub struct ChannelMembership {
    pub channel_id: String,
    pub source_id: String,
    pub series: u64,
}

#[uniffi::remote(Enum)]
pub enum ChannelPhase {
    Playing,
    Paused,
    Exhausted,
    Waiting,
    NeedsAttention,
}

#[uniffi::remote(Record)]
pub struct ChannelSessionView {
    pub revision: u64,
    pub definition_revision: u64,
    pub channel_id: String,
    pub kind: ChannelKind,
    pub phase: ChannelPhase,
    pub item: Option<ContentId>,
    pub current_title: Option<String>,
    pub position_ms: u64,
    pub duration_ms: Option<u64>,
}

#[uniffi::remote(Record)]
pub struct ChannelSessionProgramme {
    pub session: ChannelSessionView,
    pub current: Option<ChannelProgramme>,
    pub remaining: Vec<ChannelProgramme>,
    pub offset: u16,
    pub can_move_first: bool,
    pub incomplete: bool,
    pub independent: bool,
}

#[uniffi::remote(Record)]
pub struct ChannelModeView {
    pub revision: u64,
    pub generation: u64,
    pub active: Option<String>,
    pub on_this_device: bool,
    pub sessions: Vec<ChannelSessionView>,
}

/// Load the selected server's advertised channel extensions.
#[uniffi::export]
pub fn channel_capabilities() -> FeatureRequest {
    channels::channel_capabilities()
}

/// Negotiated protocol for a single verified access grant.
#[derive(Debug, uniffi::Object)]
pub struct ChannelClientHandle(ChannelClient);

#[uniffi::export]
impl ChannelClientHandle {
    #[uniffi::constructor]
    pub fn new(
        grant: FeatureGrant,
        status: u16,
        retry_after: Option<String>,
        body: Vec<u8>,
    ) -> Result<Arc<Self>, ResponseError> {
        Ok(Arc::new(Self(ChannelClient::decode(
            grant,
            status,
            retry_after.as_deref(),
            &body,
        )?)))
    }

    pub fn support(&self) -> ChannelSupport {
        self.0.support()
    }

    pub fn directory(&self) -> FeatureRequest {
        self.0.directory()
    }

    pub fn cards(
        &self,
        status: u16,
        retry_after: Option<String>,
        body: Vec<u8>,
    ) -> Result<Vec<ChannelCard>, ResponseError> {
        self.0.cards(status, retry_after.as_deref(), &body)
    }

    pub fn definition(
        &self,
        channel: String,
    ) -> Result<FeatureRequest, FeatureRequestError> {
        self.0.definition(&channel)
    }

    pub fn decode_definition(
        &self,
        channel: String,
        status: u16,
        retry_after: Option<String>,
        body: Vec<u8>,
    ) -> Result<ChannelDetail, ResponseError> {
        self.0.decode_definition(
            &channel,
            status,
            retry_after.as_deref(),
            &body,
        )
    }

    pub fn mode(&self) -> FeatureRequest {
        self.0.mode()
    }

    pub fn decode_mode(
        &self,
        device: String,
        status: u16,
        retry_after: Option<String>,
        body: Vec<u8>,
    ) -> Result<ChannelModeView, ResponseError> {
        self.0
            .decode_mode(&device, status, retry_after.as_deref(), &body)
    }

    pub fn session(
        &self,
        channel: String,
    ) -> Result<FeatureRequest, FeatureRequestError> {
        self.0.session(&channel)
    }

    pub fn decode_session(
        &self,
        channel: String,
        status: u16,
        retry_after: Option<String>,
        body: Vec<u8>,
    ) -> Result<ChannelSessionView, ResponseError> {
        self.0
            .decode_session(&channel, status, retry_after.as_deref(), &body)
    }

    pub fn decode_session_programme(
        &self,
        channel: String,
        status: u16,
        retry_after: Option<String>,
        body: Vec<u8>,
    ) -> Result<ChannelSessionProgramme, ResponseError> {
        self.0.decode_session_programme(
            &channel,
            status,
            retry_after.as_deref(),
            &body,
        )
    }

    pub fn forecast(
        &self,
        channel: String,
        limit: u16,
    ) -> Result<FeatureRequest, FeatureRequestError> {
        self.0.forecast(&channel, limit)
    }

    pub fn decode_forecast(
        &self,
        revision: u64,
        limit: u16,
        status: u16,
        retry_after: Option<String>,
        body: Vec<u8>,
    ) -> Result<ChannelForecast, ResponseError> {
        self.0.decode_forecast(
            revision,
            limit,
            status,
            retry_after.as_deref(),
            &body,
        )
    }

    pub fn following(&self) -> Result<FeatureRequest, FeatureRequestError> {
        self.0.following()
    }

    pub fn decode_following(
        &self,
        status: u16,
        retry_after: Option<String>,
        body: Vec<u8>,
    ) -> Result<Vec<ChannelMembership>, ResponseError> {
        self.0
            .decode_following(status, retry_after.as_deref(), &body)
    }
}
