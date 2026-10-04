use crate::{
    domain::watch::{ItemWatchStatus, WatchStatusFilter},
    error::Result,
    query::types::{MediaQuery, MediaWithStatus},
    types::{EpisodeID, MediaID, MovieID},
};

use async_trait::async_trait;
use uuid::Uuid;

#[async_trait]
pub trait QueryRepository: Send + Sync {
    async fn global_search_media_ids(
        &self,
        _request: &crate::api::types::search::GlobalSearchRequest,
        _corpus: &crate::domain::content_access::AuthorizedCorpus,
        _offset: usize,
        _limit: usize,
    ) -> Result<Vec<MediaID>> {
        Err(crate::error::MediaError::InvalidMedia(
            "Global search ID projection is unavailable".into(),
        ))
    }
    async fn global_search(
        &self,
        _request: &crate::api::types::search::GlobalSearchRequest,
        _corpus: &crate::domain::content_access::AuthorizedCorpus,
    ) -> Result<crate::api::types::search::GlobalSearchResponse> {
        Err(crate::error::MediaError::Internal(
            "Global search unavailable".into(),
        ))
    }

    async fn query_media(
        &self,
        query: &MediaQuery,
    ) -> Result<Vec<MediaWithStatus>>;

    async fn query_movies(
        &self,
        query: &MediaQuery,
    ) -> Result<Vec<MediaWithStatus>>;

    async fn query_tv_shows(
        &self,
        query: &MediaQuery,
    ) -> Result<Vec<MediaWithStatus>>;

    async fn query_in_progress_media(
        &self,
        user_id: Uuid,
        query: &MediaQuery,
    ) -> Result<Vec<MediaWithStatus>>;

    async fn query_completed_media(
        &self,
        user_id: Uuid,
        query: &MediaQuery,
    ) -> Result<Vec<MediaWithStatus>>;

    async fn query_unwatched_media(
        &self,
        user_id: Uuid,
        query: &MediaQuery,
    ) -> Result<Vec<MediaWithStatus>>;

    async fn query_recently_watched_media(
        &self,
        user_id: Uuid,
        recent_days: u32,
        query: &MediaQuery,
    ) -> Result<Vec<MediaWithStatus>>;

    async fn query_media_by_watch_status(
        &self,
        query: &MediaQuery,
        watch_filter: &WatchStatusFilter,
    ) -> Result<Vec<MediaWithStatus>>;

    async fn query_multi_type_search(
        &self,
        query: &MediaQuery,
    ) -> Result<Vec<MediaWithStatus>>;

    async fn get_episode_watch_status(
        &self,
        user_id: Uuid,
        episode_id: &EpisodeID,
    ) -> Result<Option<ItemWatchStatus>>;

    async fn get_movie_watch_status(
        &self,
        user_id: Uuid,
        movie_id: &MovieID,
    ) -> Result<Option<ItemWatchStatus>>;
}
