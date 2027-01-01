use crate::{
    database::PostgresDatabase,
    database::repository_ports::watch_status::WatchStatusRepository,
    domain::watch::{
        ContinueWatchingItem, SeriesContinueWatchingItem,
        UpdateProgressRequest, UserWatchState,
    },
    error::Result,
    types::watch::{
        EpisodeKey, NextEpisode, SeasonWatchStatus, SeriesWatchStatus,
    },
};
use ferrex_model::{LibraryId, VideoMediaType};
use uuid::Uuid;

impl PostgresDatabase {
    pub async fn update_watch_progress(
        &self,
        user_id: Uuid,
        progress: &UpdateProgressRequest,
    ) -> Result<()> {
        self.watch_status_repository()
            .update_watch_progress(user_id, progress)
            .await
    }

    pub async fn get_user_watch_state(
        &self,
        user_id: Uuid,
    ) -> Result<UserWatchState> {
        self.watch_status_repository()
            .get_user_watch_state(user_id)
            .await
    }

    pub async fn get_continue_watching(
        &self,
        user_id: Uuid,
        limit: usize,
    ) -> Result<Vec<ContinueWatchingItem>> {
        self.watch_status_repository()
            .get_continue_watching(user_id, limit)
            .await
    }

    /// Return series continue/next-up cards scoped to one library.
    pub async fn get_library_series_continue_watching(
        &self,
        user_id: Uuid,
        library_id: LibraryId,
        limit: usize,
    ) -> Result<Vec<SeriesContinueWatchingItem>> {
        self.watch_status_repository()
            .get_library_series_continue_watching(user_id, library_id, limit)
            .await
    }

    /// Return library-scoped series ids with completed or resume-eligible episode state.
    pub async fn list_library_series_ids_with_meaningful_watch_state(
        &self,
        user_id: Uuid,
        library_id: LibraryId,
    ) -> Result<Vec<Uuid>> {
        self.watch_status_repository()
            .list_library_series_ids_with_meaningful_watch_state(
                user_id, library_id,
            )
            .await
    }

    pub async fn clear_watch_progress(
        &self,
        user_id: Uuid,
        media_id: &Uuid,
    ) -> Result<()> {
        self.watch_status_repository()
            .clear_watch_progress(user_id, media_id)
            .await
    }

    pub async fn is_media_completed(
        &self,
        user_id: Uuid,
        media_id: &Uuid,
    ) -> Result<bool> {
        self.watch_status_repository()
            .is_media_completed(user_id, media_id)
            .await
    }

    pub async fn mark_media_watched(
        &self,
        user_id: Uuid,
        media_id: Uuid,
        media_type: VideoMediaType,
        last_media_uuid: Option<Uuid>,
    ) -> Result<()> {
        self.watch_status_repository()
            .mark_media_watched(user_id, media_id, media_type, last_media_uuid)
            .await
    }

    pub async fn mark_media_unwatched(
        &self,
        user_id: Uuid,
        media_id: Uuid,
        media_type: VideoMediaType,
    ) -> Result<()> {
        self.watch_status_repository()
            .mark_media_unwatched(user_id, media_id, media_type)
            .await
    }

    pub async fn mark_series_watched(
        &self,
        user_id: Uuid,
        tmdb_series_id: u64,
    ) -> Result<()> {
        self.watch_status_repository()
            .mark_series_watched(user_id, tmdb_series_id)
            .await
    }

    pub async fn mark_series_unwatched(
        &self,
        user_id: Uuid,
        tmdb_series_id: u64,
    ) -> Result<()> {
        self.watch_status_repository()
            .mark_series_unwatched(user_id, tmdb_series_id)
            .await
    }

    // Identity-based helpers
    pub async fn upsert_episode_identity_progress(
        &self,
        user_id: Uuid,
        key: &EpisodeKey,
        position: f32,
        duration: f32,
        last_media_uuid: Option<Uuid>,
    ) -> Result<()> {
        self.watch_status_repository()
            .upsert_episode_identity_progress(
                user_id,
                key,
                position,
                duration,
                last_media_uuid,
            )
            .await
    }

    pub async fn get_series_watch_status(
        &self,
        user_id: Uuid,
        tmdb_series_id: u64,
    ) -> Result<SeriesWatchStatus> {
        self.watch_status_repository()
            .get_series_watch_status(user_id, tmdb_series_id)
            .await
    }

    pub async fn get_season_watch_status(
        &self,
        user_id: Uuid,
        tmdb_series_id: u64,
        season_number: u16,
    ) -> Result<SeasonWatchStatus> {
        self.watch_status_repository()
            .get_season_watch_status(user_id, tmdb_series_id, season_number)
            .await
    }

    pub async fn get_next_episode(
        &self,
        user_id: Uuid,
        tmdb_series_id: u64,
    ) -> Result<Option<NextEpisode>> {
        self.watch_status_repository()
            .get_next_episode(user_id, tmdb_series_id)
            .await
    }

    pub async fn mark_episode_completed(
        &self,
        user_id: Uuid,
        key: &EpisodeKey,
    ) -> Result<()> {
        self.watch_status_repository()
            .mark_episode_completed(user_id, key)
            .await
    }

    pub async fn clear_episode_state(
        &self,
        user_id: Uuid,
        key: &EpisodeKey,
    ) -> Result<()> {
        self.watch_status_repository()
            .clear_episode_state(user_id, key)
            .await
    }
}

impl PostgresDatabase {
    pub async fn query_global_watch_authorized(
        &self,
        corpus: &crate::domain::content_access::AuthorizedCorpus,
        request: &crate::domain::watch::GlobalWatchQuery,
    ) -> Result<crate::domain::watch::GlobalWatchResponse> {
        use crate::database::repository_ports::watch_status::IdentifiedWatchStatusRepository;
        self.watch_status_repository()
            .query_global_watch_authorized(corpus, request)
            .await
    }
    pub async fn begin_ordinary_viewing_authorized(
        &self,
        corpus: &crate::domain::content_access::AuthorizedCorpus,
        device: Uuid,
        request: &crate::domain::watch::BeginOrdinaryViewingRequest,
    ) -> Result<crate::domain::watch::OrdinaryViewingBinding> {
        use crate::database::repository_ports::watch_status::IdentifiedWatchStatusRepository;
        self.watch_status_repository()
            .begin_ordinary_viewing_authorized(corpus, device, request)
            .await
    }
    /// Only the authenticated hub may supply an admission for this screen.
    pub async fn begin_channel_screen_authorized(
        &self,
        corpus: &crate::domain::content_access::AuthorizedCorpus,
        device: Uuid,
        request: &crate::domain::watch::BeginOrdinaryViewingRequest,
        screen: crate::database::repositories::channels::ChannelScreen,
    ) -> Result<crate::domain::watch::OrdinaryViewingBinding> {
        self.watch_status_repository()
            .begin_screen(corpus, device, request, Some(screen))
            .await
    }

    pub async fn observe_ordinary_viewing_authorized(
        &self,
        corpus: &crate::domain::content_access::AuthorizedCorpus,
        device: Uuid,
        viewing: Uuid,
        request: &crate::domain::watch::OrdinaryViewingObservationRequest,
    ) -> Result<crate::domain::watch::OrdinaryViewingReceipt> {
        use crate::database::repository_ports::watch_status::IdentifiedWatchStatusRepository;
        self.watch_status_repository()
            .observe_ordinary_viewing_authorized(
                corpus, device, viewing, request,
            )
            .await
    }
    pub async fn current_ordinary_delivery_authorized(
        &self,
        corpus: &crate::domain::content_access::AuthorizedCorpus,
        device: Uuid,
        media: crate::types::MediaID,
        play: Option<Uuid>,
    ) -> Result<Option<(Uuid, Uuid)>> {
        self.watch_status_repository()
            .current_ordinary_delivery(corpus, device, media, play)
            .await
    }

    /// The authenticated remote hub supplies the room. Neither a room nor
    /// an event ID on a client request can select this completion identity.
    pub async fn observe_party_viewing_authorized(
        &self,
        corpus: &crate::domain::content_access::AuthorizedCorpus,
        device: Uuid,
        viewing: Uuid,
        request: &crate::domain::watch::OrdinaryViewingObservationRequest,
        room: Uuid,
    ) -> Result<crate::domain::watch::OrdinaryViewingReceipt> {
        self.observe_registered_viewing_authorized(
            corpus,
            device,
            viewing,
            request,
            move || Some(room),
        )
        .await
    }

    /// The live hub can revoke a departing renderer's right to update the
    /// channel while its Stop is waiting for the account's write lock.
    pub async fn observe_registered_viewing_authorized(
        &self,
        corpus: &crate::domain::content_access::AuthorizedCorpus,
        device: Uuid,
        viewing: Uuid,
        request: &crate::domain::watch::OrdinaryViewingObservationRequest,
        registered: impl Fn() -> Option<Uuid> + Send + Sync + 'static,
    ) -> Result<crate::domain::watch::OrdinaryViewingReceipt> {
        let owner = corpus.account_id();
        self.watch_status_repository()
            .observe_ordinary_with_completion(
                corpus,
                device,
                viewing,
                request,
                Some(std::sync::Arc::new(move || {
                    registered()
                        .map(|play| Uuid::new_v5(&play, owner.as_bytes()))
                })),
            )
            .await
    }

    pub async fn apply_watch_command_authorized(
        &self,
        corpus: &crate::domain::content_access::AuthorizedCorpus,
        request: &crate::domain::watch::WatchCommandRequest,
    ) -> Result<crate::domain::watch::WatchCommandResponse> {
        use crate::database::repository_ports::watch_status::IdentifiedWatchStatusRepository;
        self.watch_status_repository()
            .apply_watch_command_authorized(corpus, request)
            .await
    }
    pub async fn preview_bulk_watch_authorized(
        &self,
        corpus: &crate::domain::content_access::AuthorizedCorpus,
        request: &crate::domain::watch::BulkWatchPreviewRequest,
    ) -> Result<crate::domain::watch::BulkWatchResponse> {
        self.watch_status_repository()
            .preview_bulk_watch_authorized(corpus, request)
            .await
    }
    pub async fn apply_bulk_watch_authorized(
        &self,
        corpus: &crate::domain::content_access::AuthorizedCorpus,
        request: &crate::domain::watch::BulkWatchRequest,
    ) -> Result<crate::domain::watch::BulkWatchResponse> {
        self.watch_status_repository()
            .apply_bulk_watch_authorized(corpus, request)
            .await
    }
}
