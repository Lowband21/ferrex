//! Optional schedule and history reads use the same client and grant.
use super::ChannelClientHandle;
use ferrex_client_core::{
    ResponseError,
    channels::{
        self, ChannelBase, ChannelEpisodeEdit, ChannelEpisodePage,
        ChannelEpisodeRange, ChannelEvent, ChannelExtras, ChannelHistory,
        ChannelHomeFact, ChannelKind, ChannelPhase, ChannelSeriesChoice,
    },
    feature::{FeatureRequest, FeatureRequestError},
    references::ContentId,
};
use std::sync::Arc;

#[uniffi::remote(Record)]
pub struct ChannelHomeFact {
    pub channel: String,
    pub title: String,
    pub kind: ChannelKind,
    pub session: String,
    pub revision: u64,
    pub phase: ChannelPhase,
    pub programme: Option<ContentId>,
    pub programme_title: Option<String>,
}

#[uniffi::remote(Record)]
pub struct ChannelExtras {
    pub summaries: bool,
    pub activity: bool,
    pub episodes: bool,
    pub reruns: bool,
}

#[uniffi::remote(Record)]
pub struct ChannelEvent {
    pub id: String,
    pub recorded_ms: i64,
    pub skipped: bool,
    pub item: Option<ContentId>,
    pub title: Option<String>,
}

#[uniffi::remote(Record)]
pub struct ChannelHistory {
    pub events: Vec<ChannelEvent>,
    pub cursor: Option<String>,
}

#[uniffi::remote(Record)]
pub struct ChannelEpisodeRange {
    pub season: u16,
    pub first: Option<u16>,
    pub last: Option<u16>,
}

#[uniffi::remote(Record)]
pub struct ChannelSeriesChoice {
    pub key: String,
    pub series: Option<String>,
    pub title: Option<String>,
    pub revision: u64,
    pub editable: bool,
    pub ranges: Option<Vec<ChannelEpisodeRange>>,
}

#[uniffi::remote(Record)]
pub struct ChannelEpisodeEdit {
    pub key: String,
    pub series: String,
    pub revision: u64,
    pub ranges: Option<Vec<ChannelEpisodeRange>>,
}

#[uniffi::remote(Record)]
pub struct ChannelEpisodePage {
    pub series: Vec<ChannelSeriesChoice>,
    pub cursor: Option<String>,
}

#[uniffi::export]
pub fn normalized_episode_ranges(
    ranges: Vec<ChannelEpisodeRange>,
) -> Option<Vec<ChannelEpisodeRange>> {
    channels::normalized_ranges(&ranges)
}

#[uniffi::export]
impl ChannelClientHandle {
    pub fn home_summaries(
        &self,
        channels: Vec<String>,
    ) -> Result<FeatureRequest, FeatureRequestError> {
        self.0.home_summaries(&channels)
    }

    pub fn decode_home_summaries(
        &self,
        channels: Vec<String>,
        status: u16,
        retry_after: Option<String>,
        body: Vec<u8>,
    ) -> Result<Vec<ChannelHomeFact>, ResponseError> {
        self.0.decode_home_summaries(
            &channels,
            status,
            retry_after.as_deref(),
            &body,
        )
    }

    pub fn extra_capabilities(
        &self,
    ) -> Result<FeatureRequest, FeatureRequestError> {
        self.0.extra_capabilities()
    }

    pub fn with_extras(
        &self,
        status: u16,
        retry_after: Option<String>,
        body: Vec<u8>,
    ) -> Result<Arc<Self>, ResponseError> {
        Ok(Arc::new(Self(self.0.with_extras(
            status,
            retry_after.as_deref(),
            &body,
        )?)))
    }

    pub fn extras(&self) -> ChannelExtras {
        self.0.extras()
    }

    pub fn activity(
        &self,
        channel: String,
        cursor: Option<String>,
    ) -> Result<FeatureRequest, FeatureRequestError> {
        self.0.activity(&channel, cursor.as_deref())
    }

    pub fn decode_activity(
        &self,
        channel: String,
        status: u16,
        retry_after: Option<String>,
        body: Vec<u8>,
    ) -> Result<ChannelHistory, ResponseError> {
        self.0
            .decode_activity(&channel, status, retry_after.as_deref(), &body)
    }

    pub fn saved_episodes(
        &self,
        channel: String,
        cursor: Option<String>,
    ) -> Result<FeatureRequest, FeatureRequestError> {
        self.0.saved_episodes(&channel, cursor.as_deref())
    }

    pub fn decode_saved_episodes(
        &self,
        base: ChannelBase,
        status: u16,
        retry_after: Option<String>,
        body: Vec<u8>,
    ) -> Result<ChannelEpisodePage, ResponseError> {
        self.0.decode_saved_episodes(
            &base,
            status,
            retry_after.as_deref(),
            &body,
        )
    }
}
