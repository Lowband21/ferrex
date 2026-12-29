use async_trait::async_trait;
use ferrex_model::{LibraryId, VideoMediaType};
use uuid::Uuid;

use crate::domain::watch::{
    ContinueWatchingItem, EpisodeKey, NextEpisode, SeasonWatchStatus,
    SeriesContinueWatchingItem, SeriesWatchStatus, UpdateProgressRequest,
    UserWatchState,
};
use crate::error::Result;

#[async_trait]
pub trait WatchStatusRepository: Send + Sync {
    async fn get_user_watch_state_authorized(
        &self,
        _corpus: &crate::domain::content_access::AuthorizedCorpus,
    ) -> Result<UserWatchState> {
        Err(crate::error::MediaError::Internal(
            "Authorized watch reads are not configured".into(),
        ))
    }
    /// Direct movie and series Resume targets, independent of channel playback.
    async fn get_continue_watching_authorized(
        &self,
        _corpus: &crate::domain::content_access::AuthorizedCorpus,
        _limit: usize,
    ) -> Result<Vec<ContinueWatchingItem>> {
        Err(crate::error::MediaError::Internal(
            "Authorized watch reads are not configured".into(),
        ))
    }
    async fn get_series_watch_status_authorized(
        &self,
        _corpus: &crate::domain::content_access::AuthorizedCorpus,
        _tmdb_series_id: u64,
    ) -> Result<SeriesWatchStatus> {
        Err(crate::error::MediaError::Internal(
            "Authorized watch reads are not configured".into(),
        ))
    }

    /// Read one exact library copy by UUID, including locally matched series.
    async fn series_watch_by_id(
        &self,
        _corpus: &crate::domain::content_access::AuthorizedCorpus,
        _series: Uuid,
    ) -> Result<SeriesWatchStatus> {
        Err(crate::error::MediaError::NotFound(
            "Series not found".into(),
        ))
    }

    async fn update_watch_progress_authorized(
        &self,
        _corpus: &crate::domain::content_access::AuthorizedCorpus,
        _input: &crate::domain::watch::WatchProgressInput,
    ) -> Result<()> {
        Err(crate::error::MediaError::Internal(
            "Authorized watch writes are not configured".into(),
        ))
    }

    async fn update_watch_progress(
        &self,
        user_id: Uuid,
        progress: &UpdateProgressRequest,
    ) -> Result<()>;
    async fn get_user_watch_state(
        &self,
        user_id: Uuid,
    ) -> Result<UserWatchState>;
    async fn get_continue_watching(
        &self,
        user_id: Uuid,
        limit: usize,
    ) -> Result<Vec<ContinueWatchingItem>>;
    /// Return series continue/next-up cards scoped to one library.
    async fn get_library_series_continue_watching(
        &self,
        user_id: Uuid,
        library_id: LibraryId,
        limit: usize,
    ) -> Result<Vec<SeriesContinueWatchingItem>>;
    /// Return library-scoped series ids with completed or resume-eligible episode state.
    async fn list_library_series_ids_with_meaningful_watch_state(
        &self,
        user_id: Uuid,
        library_id: LibraryId,
    ) -> Result<Vec<Uuid>>;
    async fn clear_watch_progress(
        &self,
        user_id: Uuid,
        media_id: &Uuid,
    ) -> Result<()>;
    async fn is_media_completed(
        &self,
        user_id: Uuid,
        media_id: &Uuid,
    ) -> Result<bool>;
    async fn mark_media_watched(
        &self,
        user_id: Uuid,
        media_id: Uuid,
        media_type: VideoMediaType,
        last_media_uuid: Option<Uuid>,
    ) -> Result<()>;
    async fn mark_media_unwatched(
        &self,
        user_id: Uuid,
        media_id: Uuid,
        media_type: VideoMediaType,
    ) -> Result<()>;
    async fn mark_series_watched(
        &self,
        user_id: Uuid,
        tmdb_series_id: u64,
    ) -> Result<()>;
    async fn mark_series_unwatched(
        &self,
        user_id: Uuid,
        tmdb_series_id: u64,
    ) -> Result<()>;

    // Identity-based episode progress (Option B)
    async fn upsert_episode_identity_progress(
        &self,
        user_id: Uuid,
        key: &EpisodeKey,
        position: f32,
        duration: f32,
        last_media_uuid: Option<Uuid>,
    ) -> Result<()>;

    async fn get_series_watch_status(
        &self,
        user_id: Uuid,
        tmdb_series_id: u64,
    ) -> Result<SeriesWatchStatus>;

    async fn get_season_watch_status(
        &self,
        user_id: Uuid,
        tmdb_series_id: u64,
        season_number: u16,
    ) -> Result<SeasonWatchStatus>;

    async fn get_next_episode(
        &self,
        user_id: Uuid,
        tmdb_series_id: u64,
    ) -> Result<Option<NextEpisode>>;

    async fn mark_episode_completed(
        &self,
        user_id: Uuid,
        key: &EpisodeKey,
    ) -> Result<()>;

    async fn clear_episode_state(
        &self,
        user_id: Uuid,
        key: &EpisodeKey,
    ) -> Result<()>;
}

/// Identified playback/manual protocol. Implementations must keep receipts,
/// ordinary progress, global contributions and viewing fences in one transaction.
/// This separate required port avoids accidental fallback to unkeyed progress.
#[async_trait]
pub trait IdentifiedWatchStatusRepository: Send + Sync {
    async fn query_global_watch_authorized(
        &self,
        corpus: &crate::domain::content_access::AuthorizedCorpus,
        query: &crate::domain::watch::GlobalWatchQuery,
    ) -> Result<crate::domain::watch::GlobalWatchResponse>;
    async fn begin_ordinary_viewing_authorized(
        &self,
        corpus: &crate::domain::content_access::AuthorizedCorpus,
        device_id: Uuid,
        request: &crate::domain::watch::BeginOrdinaryViewingRequest,
    ) -> Result<crate::domain::watch::OrdinaryViewingBinding>;
    async fn observe_ordinary_viewing_authorized(
        &self,
        corpus: &crate::domain::content_access::AuthorizedCorpus,
        device_id: Uuid,
        viewing_id: Uuid,
        request: &crate::domain::watch::OrdinaryViewingObservationRequest,
    ) -> Result<crate::domain::watch::OrdinaryViewingReceipt>;
    async fn apply_watch_command_authorized(
        &self,
        corpus: &crate::domain::content_access::AuthorizedCorpus,
        request: &crate::domain::watch::WatchCommandRequest,
    ) -> Result<crate::domain::watch::WatchCommandResponse>;
}
