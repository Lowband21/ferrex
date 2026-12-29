//! Only an acknowledged command can launch an engine. A guide read can
//! bind a skip to a failed delivery, without revealing its private ticket.
use super::ChannelClientHandle;
use ferrex_client_core::{
    ResponseError,
    channels::{
        ChannelCard, ChannelControl, ChannelForecast, ChannelGuideSkip,
        ChannelModeView, ChannelPlayback, ChannelPlaybackCommand,
        ChannelPlaybackLineup, ChannelPlaybackView, ChannelProgramme,
        ChannelSample, ChannelSessionProgramme, ChannelSessionView,
        ChannelTune,
    },
    feature::{FeatureGrant, FeatureRequest, FeatureRequestError},
    references::ContentId,
};
use std::sync::Arc;

#[uniffi::remote(Enum)]
pub enum ChannelTune {
    Start,
    Resume,
    Switch,
    AcquireIdle,
    TakeOver,
    SkipTitle,
    SkipTurn,
    Exit,
}

#[uniffi::remote(Enum)]
pub enum ChannelControl {
    Checkpoint,
    Pause,
    Resume,
    Ended,
    Next,
    Previous,
    SkipTurn,
    LoadFailed,
    Exit,
}

#[uniffi::remote(Record)]
pub struct ChannelSample {
    pub engine: u64,
    pub sequence: u64,
    pub position_ms: u64,
    pub duration_ms: Option<u64>,
}

#[uniffi::remote(Record)]
pub struct ChannelPlaybackLineup {
    pub cursor: u16,
    pub replaying: bool,
    pub entries: Vec<Option<ChannelProgramme>>,
    pub forecast: Option<ChannelForecast>,
}

#[uniffi::remote(Record)]
pub struct ChannelPlaybackView {
    pub session: ChannelSessionView,
    pub load: Option<ContentId>,
    pub start_ms: u64,
    pub can_next: bool,
    pub can_previous: bool,
    pub can_skip_turn: bool,
    pub can_exit: bool,
}

#[derive(Debug, uniffi::Object)]
pub struct ChannelPlaybackCommandHandle(ChannelPlaybackCommand);

#[derive(Debug, uniffi::Object)]
pub struct ChannelPlaybackHandle(ChannelPlayback);

#[uniffi::export]
impl ChannelClientHandle {
    pub fn tune(
        &self,
        operation: String,
        device: String,
        card: ChannelCard,
        mode: ChannelModeView,
        action: ChannelTune,
    ) -> Result<Arc<ChannelPlaybackCommandHandle>, FeatureRequestError> {
        self.0
            .tune(&operation, &device, &card, &mode, action)
            .map(|v| Arc::new(ChannelPlaybackCommandHandle(v)))
    }

    pub fn edit_upcoming(
        &self,
        operation: String,
        device: String,
        card: ChannelCard,
        mode: ChannelModeView,
        programme: ChannelSessionProgramme,
        order: Vec<String>,
    ) -> Result<Arc<ChannelPlaybackCommandHandle>, FeatureRequestError> {
        self.0
            .edit_upcoming(
                &operation, &device, &card, &mode, &programme, &order,
            )
            .map(|v| Arc::new(ChannelPlaybackCommandHandle(v)))
    }
}

/// The supported actions for one failed occurrence. The opaque handle
/// never exposes progress or an engine ticket.
#[derive(Debug, uniffi::Object)]
pub struct ChannelGuideSkipHandle(ChannelGuideSkip);

#[derive(uniffi::Record)]
pub struct ChannelGuideSession {
    pub programme: ChannelSessionProgramme,
    pub skip: Option<Arc<ChannelGuideSkipHandle>>,
}

#[uniffi::export]
impl ChannelClientHandle {
    pub fn decode_guide_session(
        &self,
        channel: String,
        status: u16,
        retry_after: Option<String>,
        body: Vec<u8>,
    ) -> Result<ChannelGuideSession, ResponseError> {
        let (programme, skip) = self.0.decode_guide_session(
            &channel,
            status,
            retry_after.as_deref(),
            &body,
        )?;
        Ok(ChannelGuideSession {
            programme,
            skip: skip.map(|skip| Arc::new(ChannelGuideSkipHandle(skip))),
        })
    }
}

#[uniffi::export]
impl ChannelGuideSkipHandle {
    pub fn actions(&self, mode: ChannelModeView) -> Vec<ChannelTune> {
        self.0.actions(&mode)
    }

    pub fn prepare(
        &self,
        grant: FeatureGrant,
        operation: String,
        device: String,
        card: ChannelCard,
        mode: ChannelModeView,
        action: ChannelTune,
    ) -> Result<Arc<ChannelPlaybackCommandHandle>, FeatureRequestError> {
        self.0
            .prepare(&grant, &operation, &device, &card, &mode, action)
            .map(|value| Arc::new(ChannelPlaybackCommandHandle(value)))
    }
}

#[uniffi::export]
impl ChannelPlaybackCommandHandle {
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
    ) -> Result<Arc<ChannelPlaybackHandle>, ResponseError> {
        self.0
            .decode(status, retry_after.as_deref(), &body)
            .map(|v| Arc::new(ChannelPlaybackHandle(v)))
    }
}

#[uniffi::export]
impl ChannelPlaybackHandle {
    pub fn lineup(
        &self,
        grant: FeatureGrant,
    ) -> Result<Option<ChannelPlaybackLineup>, FeatureRequestError> {
        self.0.lineup(&grant)
    }

    pub fn renderer_id(&self) -> Option<String> {
        self.0.renderer_id()
    }

    pub fn view(&self) -> ChannelPlaybackView {
        self.0.view()
    }

    pub fn control(
        &self,
        operation: String,
        action: ChannelControl,
        sample: Option<ChannelSample>,
    ) -> Result<Arc<ChannelPlaybackCommandHandle>, FeatureRequestError> {
        self.0
            .control(&operation, action, sample)
            .map(|v| Arc::new(ChannelPlaybackCommandHandle(v)))
    }
}
