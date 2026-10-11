//! Tab state definitions for independent tab management

use crate::domains::ui::view_models::HomeViewModel;
use crate::domains::ui::views::grid::VirtualGridState;
use crate::infra::api_types::{LibraryType, Media};
// no poster-checking helpers needed; core compare_media handles poster-first
use super::HomeFocusState;
use crate::infra::repository::accessor::{Accessor, ReadOnly};
use ferrex_core::{
    api::types::collections::{
        CollectionDetail, CollectionId, CollectionMaterializationStatus,
        CollectionMediaKind, CollectionMediaScope, CollectionMember,
        CollectionMemberKey, CollectionPageInfo, CollectionSummary,
        CollectionVersion,
    },
    player_prelude::{
        ArchivedLibraryExt, ArchivedMedia, ArchivedMediaID, ArchivedModel,
        ArchivedMovieReference, ArchivedSeries, LibraryId, MediaID,
        MediaIDLike, MediaOps, MovieID, SeriesID, SortBy, SortOrder,
        compare_media,
    },
};
use iced::widget::Id;
use std::collections::{HashMap, HashSet};
use std::{cmp::Ordering, fmt};
use uuid::Uuid;

/// State for an individual tab
#[derive(Debug)]
pub enum TabState {
    /// State for the home tab showing curated content
    Home(Box<HomeTabState>),

    /// State for the collections tab showing server-side collection summaries
    Collections(Box<CollectionsTabState>),

    /// State for a library-specific tab
    Library(Box<LibraryTabState>),
}

#[cfg_attr(
    any(
        feature = "profile-with-puffin",
        feature = "profile-with-tracy",
        feature = "profile-with-tracing"
    ),
    profiling::all_functions
)]
impl TabState {
    /// Create a new Home tab state
    pub fn new_all(accessor: Accessor<ReadOnly>) -> Self {
        TabState::Home(Box::new(HomeTabState::new(accessor)))
    }

    /// Create a new Collections tab state
    pub fn new_collections() -> Self {
        TabState::Collections(Box::new(CollectionsTabState::new()))
    }

    /// Create a new Library tab state
    pub fn new_library(
        library_id: LibraryId,
        library_type: LibraryType,
        accessor: Accessor<ReadOnly>,
    ) -> Self {
        TabState::Library(Box::new(LibraryTabState::new(
            library_id,
            library_type,
            accessor,
        )))
    }

    /// Get the grid state if this is a library tab
    pub fn grid_state(&self) -> Option<&VirtualGridState> {
        match self {
            TabState::Library(state) => Some(&state.grid_state),
            TabState::Home(_) | TabState::Collections(_) => None,
        }
    }

    /// Get mutable grid state if this is a library tab
    pub fn grid_state_mut(&mut self) -> Option<&mut VirtualGridState> {
        match self {
            TabState::Library(state) => Some(&mut state.grid_state),
            TabState::Home(_) | TabState::Collections(_) => None,
        }
    }

    /// Get the currently visible media items for this tab
    pub fn get_visible_items(&self) -> Vec<ArchivedMediaID> {
        match self {
            TabState::Library(state) => state.get_visible_items(),
            TabState::Home(_) | TabState::Collections(_) => {
                // Home and Collections tabs do not use the library virtual grid.
                Vec::new()
            }
        }
    }

    /// Get the currently prefetch media items for this tab
    pub fn get_prefetch_items(&self) -> Vec<ArchivedMediaID> {
        match self {
            TabState::Library(state) => state.get_preload_items(),
            TabState::Home(_) | TabState::Collections(_) => {
                // Home and Collections tabs do not use the library virtual grid.
                Vec::new()
            }
        }
    }

    /// Get the visible positions for this tab (movie libraries). Returns None if not a library tab.
    pub fn get_visible_positions(&self) -> Option<(LibraryId, Vec<u32>)> {
        match self {
            TabState::Library(state) => Some(state.get_visible_positions()),
            _ => None,
        }
    }

    pub fn set_sort(&mut self, sort_by: SortBy, sort_order: SortOrder) {
        if let TabState::Library(state) = self {
            state.set_sort(sort_by, sort_order);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::LibraryTabState;
    use crate::domains::ui::views::grid::VirtualGridState;
    use crate::infra::api_types::LibraryType;
    use crate::infra::repository::accessor::{Accessor, ReadOnly};
    use crate::infra::repository::media_repo::MediaRepo;
    use ferrex_core::player_prelude::{LibraryId, SortBy, SortOrder};
    use iced::widget::Id;
    use parking_lot::RwLock;
    use std::collections::HashMap;
    use std::collections::HashSet;
    use std::sync::Arc;
    use uuid::Uuid;

    #[test]
    fn collection_editor_fold_preserves_draft_failure_and_pending_actions() {
        use super::{CollectionItemMutationKind, CollectionsTabState};
        use ferrex_core::api::types::collections::{
            CollectionId, CollectionMemberKey,
        };
        use ferrex_model::{MediaID, MovieID};
        let id = CollectionId(Uuid::from_u128(101));
        let other = CollectionId(Uuid::from_u128(102));
        let media = MediaID::Movie(MovieID(Uuid::from_u128(103)));
        let mut tab = CollectionsTabState::new();
        assert!(!tab.editor_is_open(id));
        let form = tab.ensure_edit_form(id);
        form.title = "Unsubmitted title".into();
        form.is_dirty = true;
        form.saving = true;
        form.error = Some("Earlier metadata error".into());
        let form = form.clone();
        let picker = tab.picker_state_mut(id);
        picker.query = "Existing search".into();
        picker.adding = Some(media);
        picker.error = Some("Earlier add error".into());
        let picker = picker.clone();
        let action = tab.item_action_state_mut(id);
        action.in_flight = Some(CollectionItemMutationKind::Removing(
            CollectionMemberKey::for_media(&media),
        ));
        action.conflict = true;
        action.error = Some("Earlier member conflict".into());
        let action = action.clone();
        tab.set_editor_open(id, true);
        tab.set_editor_open(other, true);
        tab.set_editor_open(id, false);
        tab.toggle_details(id);
        assert!(!tab.editor_is_open(id));
        assert!(tab.editor_is_open(other));
        assert!(tab.details_are_open(id));
        assert_eq!(tab.edit_forms[&id], form);
        assert_eq!(tab.picker_states[&id], picker);
        assert_eq!(tab.item_action_states[&id], action);
        tab.set_editor_open(id, true);
        assert_eq!(tab.edit_forms[&id], form);
        assert_eq!(tab.picker_states[&id], picker);
        assert_eq!(tab.item_action_states[&id], action);
    }

    #[test]
    fn reconcile_positions_skips_missing_entries() {
        let positions = vec![0, 1, 2];
        let uuid_a = Uuid::from_u128(1);
        let uuid_c = Uuid::from_u128(3);
        let data = [Some(uuid_a), None, Some(uuid_c)];

        let (indices, ids) = LibraryTabState::reconcile_positions(
            &positions,
            |idx| data.get(idx).and_then(|opt| *opt),
            None,
        );

        assert_eq!(indices, vec![0usize, 2usize]);
        assert_eq!(ids, vec![uuid_a, uuid_c]);
    }

    #[test]
    fn reconcile_positions_respects_allowed_set() {
        let positions = vec![2, 0, 1];
        let uuid_a = Uuid::from_u128(10);
        let uuid_b = Uuid::from_u128(11);
        let uuid_c = Uuid::from_u128(12);
        let data = [Some(uuid_a), Some(uuid_b), Some(uuid_c)];

        let allowed: HashSet<Uuid> = [uuid_c, uuid_a].into_iter().collect();

        let (indices, ids) = LibraryTabState::reconcile_positions(
            &positions,
            |idx| data.get(idx).and_then(|opt| *opt),
            Some(&allowed),
        );

        assert_eq!(indices, vec![2usize, 0usize]);
        assert_eq!(ids, vec![uuid_c, uuid_a]);
    }

    #[test]
    fn refresh_from_repo_preserves_grid_when_repo_uninitialized() {
        let repo: Arc<RwLock<Option<MediaRepo>>> = Arc::new(RwLock::new(None));
        let accessor: Accessor<ReadOnly> = Accessor::new(repo);

        let cached_ids = vec![Uuid::from_u128(1), Uuid::from_u128(2)];
        let cached_set: HashSet<Uuid> = cached_ids.iter().copied().collect();

        let mut tab = LibraryTabState {
            library_id: LibraryId(Uuid::from_u128(42)),
            library_type: LibraryType::Movies,
            grid_state: VirtualGridState::with_id(2, 5, 100.0, Id::unique()),
            cached_index_ids: cached_ids.clone(),
            cached_index_set: cached_set,
            cached_positions: Some(vec![0, 1]),
            cached_filter_positions: HashMap::new(),
            pending_filter_request: None,
            query: Default::default(),
            filtered_indices: Some(vec![0, 1]),
            cached_media: super::CachedMedia::Movies(Vec::new()),
            needs_refresh: true,
            navigation_history: Vec::new(),
            accessor,
            sort_by: SortBy::Title,
            sort_order: SortOrder::Ascending,
        };

        tab.refresh_from_repo();

        assert_eq!(tab.cached_index_ids, cached_ids);
        assert!(tab.needs_refresh);
        assert_eq!(tab.grid_state.total_items, 2);
        assert!(tab.cached_positions.is_some());
        assert!(tab.filtered_indices.is_some());
    }

    #[test]
    fn refresh_from_repo_preserves_grid_when_repo_returns_empty_index() {
        let repo: Arc<RwLock<Option<MediaRepo>>> =
            Arc::new(RwLock::new(Some(MediaRepo::new_empty())));
        let accessor: Accessor<ReadOnly> = Accessor::new(repo);

        let cached_ids = vec![Uuid::from_u128(10), Uuid::from_u128(11)];
        let cached_set: HashSet<Uuid> = cached_ids.iter().copied().collect();

        let mut tab = LibraryTabState {
            library_id: LibraryId(Uuid::from_u128(7)),
            library_type: LibraryType::Movies,
            grid_state: VirtualGridState::with_id(2, 5, 100.0, Id::unique()),
            cached_index_ids: cached_ids.clone(),
            cached_index_set: cached_set,
            cached_positions: None,
            cached_filter_positions: HashMap::new(),
            pending_filter_request: None,
            query: Default::default(),
            filtered_indices: None,
            cached_media: super::CachedMedia::Movies(Vec::new()),
            needs_refresh: true,
            navigation_history: Vec::new(),
            accessor,
            sort_by: SortBy::Title,
            sort_order: SortOrder::Ascending,
        };

        tab.refresh_from_repo();

        assert_eq!(tab.cached_index_ids, cached_ids);
        assert!(tab.needs_refresh);
        assert_eq!(tab.grid_state.total_items, 2);
    }

    fn stub_movie_details(
        id: u64,
        title: &str,
    ) -> ferrex_model::EnhancedMovieDetails {
        use ferrex_model::details::ExternalIds;
        use ferrex_model::image::metadata::MediaImages;
        ferrex_model::EnhancedMovieDetails {
            original_language: None,
            metadata_coverage: Vec::new(),
            id,
            title: title.to_string(),
            original_title: None,
            overview: None,
            release_date: None,
            runtime: None,
            vote_average: None,
            vote_count: None,
            popularity: None,
            content_rating: None,
            content_ratings: Vec::new(),
            release_dates: Vec::new(),
            genres: Vec::new(),
            spoken_languages: Vec::new(),
            production_companies: Vec::new(),
            production_countries: Vec::new(),
            homepage: None,
            status: None,
            tagline: None,
            budget: None,
            revenue: None,
            poster_path: None,
            backdrop_path: None,
            logo_path: None,
            primary_poster_iid: None,
            primary_backdrop_iid: None,
            images: MediaImages::default(),
            cast: Vec::new(),
            crew: Vec::new(),
            videos: Vec::new(),
            keywords: Vec::new(),
            external_ids: ExternalIds::default(),
            alternative_titles: Vec::new(),
            translations: Vec::new(),
            collection: None,
            recommendations: Vec::new(),
            similar: Vec::new(),
        }
    }

    #[test]
    fn apply_sorted_positions_does_not_require_archived_media_slice() {
        use crate::infra::repository::accessor::{Accessor, ReadWrite};
        use ferrex_core::player_prelude::{
            Library, LibraryType as ModelLibraryType, MediaID, MovieBatchId,
            MovieReference, MovieReferenceBatchResponse,
        };
        use ferrex_model::MovieReferenceBatchSize;
        use ferrex_model::titles::MovieTitle;
        use ferrex_model::urls::MovieURL;
        use rkyv::rancor::Error as RkyvError;
        use std::path::PathBuf;

        let library_uuid = Uuid::from_u128(100);
        let library_id = LibraryId(library_uuid);

        // Build a repo where the archived library exists but has no `media` slice.
        // Movie references are provided via the movie-batches overlay.
        let library = Library {
            id: library_id,
            name: "Test Library".to_string(),
            library_type: ModelLibraryType::Movies,
            paths: Vec::new(),
            scan_interval_minutes: 60,
            last_scan: None,
            enabled: true,
            auto_scan: false,
            watch_for_changes: false,
            analyze_on_scan: false,
            max_retry_attempts: 3,
            movie_ref_batch_size: MovieReferenceBatchSize::default(),
            created_at: ferrex_model::chrono::Utc::now(),
            updated_at: ferrex_model::chrono::Utc::now(),
            media: None,
        };

        let libraries_bytes =
            rkyv::to_bytes::<RkyvError>(&vec![library]).expect("serialize");
        let repo = MediaRepo::new(libraries_bytes).expect("init repo");
        let repo: Arc<RwLock<Option<MediaRepo>>> =
            Arc::new(RwLock::new(Some(repo)));

        let accessor_rw: Accessor<ReadWrite> = Accessor::new(Arc::clone(&repo));

        let batch_id = MovieBatchId::new(1).expect("batch id");
        let movie_a_uuid = Uuid::from_u128(200);
        let movie_b_uuid = Uuid::from_u128(201);
        let movie_a_id = ferrex_core::player_prelude::MovieID(movie_a_uuid);
        let movie_b_id = ferrex_core::player_prelude::MovieID(movie_b_uuid);

        let movie_a = MovieReference {
            id: movie_a_id,
            library_id,
            batch_id: Some(batch_id),
            tmdb_id: 1,
            title: MovieTitle::from("A Movie"),
            details: stub_movie_details(1, "A Movie"),
            endpoint: MovieURL::from("/media/a".to_string()),
            file: ferrex_model::MediaFile {
                id: Uuid::from_u128(300),
                media_id: MediaID::Movie(movie_a_id),
                path: PathBuf::from("/tmp/a.mkv"),
                filename: "a.mkv".to_string(),
                size: 1,
                discovered_at: ferrex_model::chrono::Utc::now(),
                created_at: ferrex_model::chrono::Utc::now(),
                media_file_metadata: None,
                library_id,
            },
            theme_color: None,
        };

        let movie_b = MovieReference {
            id: movie_b_id,
            library_id,
            batch_id: Some(batch_id),
            tmdb_id: 2,
            title: MovieTitle::from("B Movie"),
            details: stub_movie_details(2, "B Movie"),
            endpoint: MovieURL::from("/media/b".to_string()),
            file: ferrex_model::MediaFile {
                id: Uuid::from_u128(301),
                media_id: MediaID::Movie(movie_b_id),
                path: PathBuf::from("/tmp/b.mkv"),
                filename: "b.mkv".to_string(),
                size: 2,
                discovered_at: ferrex_model::chrono::Utc::now(),
                created_at: ferrex_model::chrono::Utc::now(),
                media_file_metadata: None,
                library_id,
            },
            theme_color: None,
        };

        let batch = MovieReferenceBatchResponse {
            library_id,
            batch_id,
            movies: vec![movie_a, movie_b],
        };
        let batch_bytes =
            rkyv::to_bytes::<RkyvError>(&batch).expect("serialize batch");
        accessor_rw
            .install_movie_reference_batch(library_id, batch_id, batch_bytes)
            .expect("install movie batch");

        let accessor_ro: Accessor<ReadOnly> = Accessor::new(repo);
        let mut tab =
            LibraryTabState::new(library_id, LibraryType::Movies, accessor_ro);

        // Sanity check: base refresh populates canonical title ordering.
        assert_eq!(tab.cached_index_ids, vec![movie_a_uuid, movie_b_uuid]);
        assert_eq!(tab.grid_state.total_items, 2);

        // Apply server positions that reorder the canonical title index.
        tab.apply_sorted_positions(&[1, 0], Some(42));

        assert_eq!(tab.cached_index_ids, vec![movie_b_uuid, movie_a_uuid]);
        assert_eq!(tab.grid_state.total_items, 2);

        // A real repository refresh invalidates position indices, not the
        // submitted query or a newer, unsubmitted editor draft.
        tab.query.submitted =
            Some(ferrex_core::api::types::FilterIndicesRequest {
                media_type: Some(
                    ferrex_core::player_prelude::MediaTypeFilter::Movie,
                ),
                genres: vec!["Drama".into()],
                year_range: None,
                rating_range: None,
                resolution_range: None,
                watch_status: None,
                search: None,
                sort: Some(SortBy::Title),
                order: Some(SortOrder::Ascending),
            });
        tab.query.draft.decade =
            Some(ferrex_core::player_prelude::UiDecade::Y1990s);
        tab.mark_needs_refresh();
        tab.refresh_from_repo();
        assert!(tab.query.needs_reapply);
        assert!(tab.cached_positions.is_none());
        assert_eq!(tab.query.submitted.as_ref().unwrap().genres, vec!["Drama"]);
        assert_eq!(
            tab.query.draft.decade,
            Some(ferrex_core::player_prelude::UiDecade::Y1990s)
        );
        tab.grid_state.columns = 1;
        tab.grid_state.row_height = 100.0;
        tab.grid_state.viewport_height = 100.0;
        tab.grid_state.scroll_position = 100.0;
        tab.apply_sorted_positions(&[0], Some(43));
        assert_eq!(tab.grid_state.scroll_position, 0.0);
    }
    #[test]
    fn series_filter_positions_map_bundle_overlays_and_clear_restores_the_grid()
    {
        use crate::infra::repository::accessor::{Accessor, ReadWrite};
        use ferrex_core::{
            api::types::library::SeriesBundleResponse,
            player_prelude::MediaIDLike,
        };
        use ferrex_model::{Series, SeriesID, details::EnhancedSeriesDetails};
        use rkyv::rancor::Error as RkyvError;
        let library_id = LibraryId::new();
        let repo = Arc::new(RwLock::new(Some(MediaRepo::new_empty())));
        let writer: Accessor<ReadWrite> = Accessor::new(Arc::clone(&repo));
        let series_ids = [SeriesID::new(), SeriesID::new(), SeriesID::new()];
        for (index, (id, title)) in series_ids
            .iter()
            .zip(["0 Unavailable Series", "A Series", "B Series"])
            .enumerate()
        {
            let tmdb_id = 42 + index as u64;
            let details: EnhancedSeriesDetails = serde_json::from_value(serde_json::json!({
                "id": tmdb_id, "name": title, "external_ids":{}, "images": ferrex_model::image::metadata::MediaImages::default(), "cast":[],"crew":[],"available_episodes": if index == 0 { 0 } else { 1 }
            })).unwrap();
            let series = Series {
                id: *id,
                library_id,
                tmdb_id,
                title: ferrex_model::titles::SeriesTitle::from(title),
                details,
                endpoint: ferrex_model::urls::SeriesURL::from(
                    "/series/test".to_owned(),
                ),
                discovered_at: ferrex_model::chrono::Utc::now(),
                created_at: ferrex_model::chrono::Utc::now(),
                theme_color: None,
            };
            let bundle = SeriesBundleResponse {
                library_id,
                series_id: *id,
                series,
                seasons: vec![],
                episodes: vec![],
            };
            writer
                .install_series_bundle(
                    library_id,
                    *id,
                    rkyv::to_bytes::<RkyvError>(&bundle).unwrap(),
                )
                .unwrap();
        }
        let mut tab = LibraryTabState::new(
            library_id,
            LibraryType::Series,
            Accessor::new(repo),
        );
        assert_eq!(
            tab.cached_index_ids,
            series_ids.iter().map(|id| id.to_uuid()).collect::<Vec<_>>()
        );
        tab.apply_sorted_positions(&[2], Some(1980));
        assert_eq!(tab.cached_index_ids, vec![series_ids[2].to_uuid()]);
        assert_eq!(tab.grid_state.total_items, 1);
        tab.grid_state.visible_range = 0..1;
        assert_eq!(
            tab.get_visible_items()
                .into_iter()
                .map(|id| id.to_uuid())
                .collect::<Vec<_>>(),
            vec![series_ids[2].to_uuid()]
        );
        tab.apply_sorted_positions(&[1, 2], Some(0));
        assert_eq!(
            tab.cached_index_ids,
            series_ids[1..]
                .iter()
                .map(|id| id.to_uuid())
                .collect::<Vec<_>>()
        );
        assert_eq!(tab.grid_state.total_items, 2);
        tab.apply_sorted_positions(&[], Some(1));
        assert!(tab.cached_index_ids.is_empty());
        assert_eq!(tab.grid_state.total_items, 0);
    }
}

/// State for the "Home" tab showing curated content
#[derive(Debug)]
pub struct HomeTabState {
    /// The Home view model (existing implementation)
    pub view_model: HomeViewModel,

    /// Navigation history specific to this tab
    pub navigation_history: Vec<String>,

    /// Curated: combined continue watching across movies and series
    pub continue_watching: Vec<uuid::Uuid>,
    /// Curated: recently added movies (by date added desc)
    pub recent_movies: Vec<uuid::Uuid>,
    /// Curated: recently added series (by date added desc)
    pub recent_series: Vec<uuid::Uuid>,
    /// Curated: recently released movies (by release date desc)
    pub released_movies: Vec<uuid::Uuid>,
    /// Curated: recently released series (by release/first_air date desc)
    pub released_series: Vec<uuid::Uuid>,

    /// Focus and vertical scroll animation state for the Home view
    pub focus: HomeFocusState,
}

impl HomeTabState {
    /// Create a new Home tab state
    pub fn new(accessor: Accessor<ReadOnly>) -> Self {
        Self {
            view_model: HomeViewModel::new(accessor),
            navigation_history: Vec::new(),
            continue_watching: Vec::new(),
            recent_movies: Vec::new(),
            recent_series: Vec::new(),
            released_movies: Vec::new(),
            released_series: Vec::new(),
            focus: HomeFocusState::new(),
        }
    }

    // Set the repo accessor
    //pub fn set_repo_accessor(&mut self, accessor: Option<&UIMediaAccessor>) {
    //    self.view_model.set_repo_accessor(accessor);
    //}
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CollectionsLoadState {
    NotLoaded,
    Loading,
    Loaded,
    Empty,
    Error(String),
}

impl Default for CollectionsLoadState {
    fn default() -> Self {
        Self::NotLoaded
    }
}

impl CollectionsLoadState {
    pub fn is_loading(&self) -> bool {
        matches!(self, Self::Loading)
    }

    pub fn is_ready(&self) -> bool {
        matches!(self, Self::Loaded | Self::Empty)
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum CollectionDetailLoadState {
    NotLoaded,
    Loading,
    Loaded(CollectionDetail),
    Error(String),
}

impl Default for CollectionDetailLoadState {
    fn default() -> Self {
        Self::NotLoaded
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CollectionItemsLoadState {
    NotLoaded,
    Loading,
    Loaded,
    LoadingMore,
    Error(String),
}

impl Default for CollectionItemsLoadState {
    fn default() -> Self {
        Self::NotLoaded
    }
}

impl CollectionItemsLoadState {
    pub fn is_loading(&self) -> bool {
        matches!(self, Self::Loading | Self::LoadingMore)
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct CollectionItemsState {
    pub items: Vec<CollectionMember>,
    pub page: Option<CollectionPageInfo>,
    pub materialization: Option<CollectionMaterializationStatus>,
    pub load_state: CollectionItemsLoadState,
}

impl CollectionItemsState {
    pub fn next_cursor(&self) -> Option<String> {
        self.page.as_ref().and_then(|page| page.next_cursor.clone())
    }

    pub fn has_more(&self) -> bool {
        self.next_cursor().is_some()
    }
}

impl Default for CollectionItemsState {
    fn default() -> Self {
        Self {
            items: Vec::new(),
            page: None,
            materialization: None,
            load_state: CollectionItemsLoadState::NotLoaded,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CollectionRefreshState {
    Idle,
    Refreshing,
    Error(String),
}

impl Default for CollectionRefreshState {
    fn default() -> Self {
        Self::Idle
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum CollectionMediaScopeChoice {
    #[default]
    All,
    Movies,
    Series,
    Seasons,
    Episodes,
    MoviesAndSeries,
}

impl CollectionMediaScopeChoice {
    pub const OPTIONS: [Self; 6] = [
        Self::All,
        Self::Movies,
        Self::Series,
        Self::Seasons,
        Self::Episodes,
        Self::MoviesAndSeries,
    ];

    pub fn as_scope(self) -> CollectionMediaScope {
        match self {
            Self::All => CollectionMediaScope::All,
            Self::Movies => CollectionMediaScope::Types {
                media_types: vec![CollectionMediaKind::Movie],
            },
            Self::Series => CollectionMediaScope::Types {
                media_types: vec![CollectionMediaKind::Series],
            },
            Self::Seasons => CollectionMediaScope::Types {
                media_types: vec![CollectionMediaKind::Season],
            },
            Self::Episodes => CollectionMediaScope::Types {
                media_types: vec![CollectionMediaKind::Episode],
            },
            Self::MoviesAndSeries => CollectionMediaScope::Types {
                media_types: vec![
                    CollectionMediaKind::Movie,
                    CollectionMediaKind::Series,
                ],
            },
        }
    }

    pub fn from_scope(scope: &CollectionMediaScope) -> Self {
        match scope {
            CollectionMediaScope::All => Self::All,
            CollectionMediaScope::Types { media_types } => {
                let has = |kind| media_types.contains(&kind);
                match media_types.len() {
                    1 if has(CollectionMediaKind::Movie) => Self::Movies,
                    1 if has(CollectionMediaKind::Series) => Self::Series,
                    1 if has(CollectionMediaKind::Season) => Self::Seasons,
                    1 if has(CollectionMediaKind::Episode) => Self::Episodes,
                    2 if has(CollectionMediaKind::Movie)
                        && has(CollectionMediaKind::Series) =>
                    {
                        Self::MoviesAndSeries
                    }
                    _ => Self::All,
                }
            }
            CollectionMediaScope::Library { media_types, .. } => {
                if media_types.is_empty() {
                    Self::All
                } else {
                    Self::from_scope(&CollectionMediaScope::Types {
                        media_types: media_types.clone(),
                    })
                }
            }
            CollectionMediaScope::ExplicitItems { .. } => Self::All,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::All => "All media",
            Self::Movies => "Movies only",
            Self::Series => "Series only",
            Self::Seasons => "Seasons only",
            Self::Episodes => "Episodes only",
            Self::MoviesAndSeries => "Movies and series",
        }
    }
}

impl fmt::Display for CollectionMediaScopeChoice {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.label())
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CollectionCreateFormState {
    pub is_open: bool,
    pub title: String,
    pub description: String,
    pub media_scope: CollectionMediaScopeChoice,
    pub submitting: bool,
    pub error: Option<String>,
}

impl Default for CollectionCreateFormState {
    fn default() -> Self {
        Self {
            is_open: false,
            title: String::new(),
            description: String::new(),
            media_scope: CollectionMediaScopeChoice::All,
            submitting: false,
            error: None,
        }
    }
}

impl CollectionCreateFormState {
    pub fn reset_after_success(&mut self) {
        let was_open = self.is_open;
        *self = Self::default();
        self.is_open = was_open;
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CollectionEditFormState {
    pub title: String,
    pub description: String,
    pub media_scope: CollectionMediaScopeChoice,
    pub is_dirty: bool,
    pub saving: bool,
    pub archiving: bool,
    pub error: Option<String>,
    pub conflict: bool,
}

impl Default for CollectionEditFormState {
    fn default() -> Self {
        Self {
            title: String::new(),
            description: String::new(),
            media_scope: CollectionMediaScopeChoice::All,
            is_dirty: false,
            saving: false,
            archiving: false,
            error: None,
            conflict: false,
        }
    }
}

impl CollectionEditFormState {
    pub fn from_summary(summary: &CollectionSummary) -> Self {
        Self {
            title: summary.title.clone(),
            description: summary.description.clone().unwrap_or_default(),
            media_scope: CollectionMediaScopeChoice::from_scope(
                &summary.media_scope,
            ),
            ..Self::default()
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CollectionPickerItem {
    pub media_id: MediaID,
    pub title: String,
    pub subtitle: Option<String>,
    pub media_kind: CollectionMediaKind,
    pub library_id: Option<LibraryId>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct CollectionMediaPickerState {
    pub query: String,
    pub searching: bool,
    pub results: Vec<CollectionPickerItem>,
    pub adding: Option<MediaID>,
    pub error: Option<String>,
    pub conflict: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CollectionItemMutationKind {
    Removing(CollectionMemberKey),
    Reordering(CollectionMemberKey),
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct CollectionItemActionState {
    pub in_flight: Option<CollectionItemMutationKind>,
    pub error: Option<String>,
    pub conflict: bool,
}

/// State for the desktop Collections tab and detail cache.
#[derive(Debug)]
pub struct CollectionsTabState {
    pub browse_save: Option<super::super::collections::state::BrowseSaveDraft>,
    pub workspaces: HashMap<
        CollectionId,
        super::super::collections::state::CollectionWorkspace,
    >,
    /// Request authority for the legacy editor's asynchronous effects.
    pub(crate) async_state: super::super::collections::CollectionAsyncState,

    /// Summaries currently rendered in the Collections tab.
    pub summaries: Vec<CollectionSummary>,

    /// Current list-loading state.
    pub load_state: CollectionsLoadState,

    /// Pagination metadata returned by the API for the last refresh.
    pub page: Option<CollectionPageInfo>,

    /// Scrollable widget id used for desktop tab scroll restoration.
    pub scrollable_id: Id,

    /// Per-collection detail state, loaded on demand when cards are opened.
    pub detail_states: HashMap<CollectionId, CollectionDetailLoadState>,
    pub detail_scroll: HashMap<CollectionId, f32>,
    pub detail_focus: HashMap<CollectionId, ferrex_model::MediaID>,

    /// Per-collection paginated member state for the detail grid.
    pub item_states: HashMap<CollectionId, CollectionItemsState>,

    /// Per-collection refresh affordance state.
    pub refresh_states: HashMap<CollectionId, CollectionRefreshState>,

    /// Manual collection creation form shown from the Collections tab.
    pub create_form: CollectionCreateFormState,

    /// Per-collection metadata editing forms, seeded from loaded details.
    pub edit_forms: HashMap<CollectionId, CollectionEditFormState>,

    /// Presentation only: closing an editor never resets its draft or requests.
    open_editors: HashSet<CollectionId>,

    /// Read-only provenance is secondary to the collection's members.
    open_details: HashSet<CollectionId>,

    /// Per-collection media picker/search state for manual additions.
    pub picker_states: HashMap<CollectionId, CollectionMediaPickerState>,

    /// Per-collection item mutation state for remove/reorder controls.
    pub item_action_states: HashMap<CollectionId, CollectionItemActionState>,
}

impl CollectionsTabState {
    pub fn new() -> Self {
        Self {
            browse_save: None,
            workspaces: HashMap::new(),
            async_state: Default::default(),
            summaries: Vec::new(),
            load_state: CollectionsLoadState::NotLoaded,
            page: None,
            scrollable_id: Id::from("collections-tab"),
            detail_states: HashMap::new(),
            detail_scroll: HashMap::new(),
            detail_focus: HashMap::new(),
            item_states: HashMap::new(),
            refresh_states: HashMap::new(),
            create_form: CollectionCreateFormState::default(),
            edit_forms: HashMap::new(),
            open_editors: HashSet::new(),
            open_details: HashSet::new(),
            picker_states: HashMap::new(),
            item_action_states: HashMap::new(),
        }
    }

    pub fn editor_is_open(&self, collection_id: CollectionId) -> bool {
        self.open_editors.contains(&collection_id)
    }

    pub fn set_editor_open(&mut self, collection_id: CollectionId, open: bool) {
        if open {
            self.open_editors.insert(collection_id);
        } else {
            self.open_editors.remove(&collection_id);
        }
    }

    pub fn details_are_open(&self, collection_id: CollectionId) -> bool {
        self.open_details.contains(&collection_id)
    }

    pub fn toggle_details(&mut self, collection_id: CollectionId) {
        if !self.open_details.remove(&collection_id) {
            self.open_details.insert(collection_id);
        }
    }

    pub fn should_load_initial(&self) -> bool {
        matches!(
            self.load_state,
            CollectionsLoadState::NotLoaded | CollectionsLoadState::Error(_)
        )
    }

    pub fn mark_loading(&mut self) {
        self.load_state = CollectionsLoadState::Loading;
    }

    pub fn mark_loaded(
        &mut self,
        summaries: Vec<CollectionSummary>,
        page: CollectionPageInfo,
    ) {
        self.summaries = summaries;
        self.page = Some(page);
        self.load_state = if self.summaries.is_empty() {
            CollectionsLoadState::Empty
        } else {
            CollectionsLoadState::Loaded
        };
    }

    pub fn mark_error(&mut self, message: impl Into<String>) {
        self.load_state = CollectionsLoadState::Error(message.into());
    }

    pub fn summary(
        &self,
        collection_id: CollectionId,
    ) -> Option<&CollectionSummary> {
        self.summaries
            .iter()
            .find(|summary| summary.identity.id == collection_id)
    }

    pub fn mark_detail_loading(&mut self, collection_id: CollectionId) {
        self.detail_states
            .insert(collection_id, CollectionDetailLoadState::Loading);
    }

    pub fn mark_detail_loaded(&mut self, detail: CollectionDetail) {
        let collection_id = detail.summary.identity.id;
        if let Some(summary) = self
            .summaries
            .iter_mut()
            .find(|summary| summary.identity.id == collection_id)
        {
            *summary = detail.summary.clone();
        }
        self.sync_edit_form_from_detail(&detail);
        self.detail_states
            .insert(collection_id, CollectionDetailLoadState::Loaded(detail));
    }

    pub fn mark_detail_error(
        &mut self,
        collection_id: CollectionId,
        message: impl Into<String>,
    ) {
        self.detail_states.insert(
            collection_id,
            CollectionDetailLoadState::Error(message.into()),
        );
    }

    pub fn detail_state(
        &self,
        collection_id: CollectionId,
    ) -> CollectionDetailLoadState {
        self.detail_states
            .get(&collection_id)
            .cloned()
            .unwrap_or_default()
    }

    pub fn sync_edit_form_from_detail(&mut self, detail: &CollectionDetail) {
        let collection_id = detail.summary.identity.id;
        let should_replace = self
            .edit_forms
            .get(&collection_id)
            .map(|form| !form.is_dirty && !form.saving && !form.archiving)
            .unwrap_or(true);
        if should_replace {
            self.edit_forms.insert(
                collection_id,
                CollectionEditFormState::from_summary(&detail.summary),
            );
        }
    }

    pub fn ensure_edit_form(
        &mut self,
        collection_id: CollectionId,
    ) -> &mut CollectionEditFormState {
        if !self.edit_forms.contains_key(&collection_id) {
            let form = self
                .detail_states
                .get(&collection_id)
                .and_then(|state| match state {
                    CollectionDetailLoadState::Loaded(detail) => Some(
                        CollectionEditFormState::from_summary(&detail.summary),
                    ),
                    CollectionDetailLoadState::NotLoaded
                    | CollectionDetailLoadState::Loading
                    | CollectionDetailLoadState::Error(_) => None,
                })
                .or_else(|| {
                    self.summary(collection_id)
                        .map(CollectionEditFormState::from_summary)
                })
                .unwrap_or_default();
            self.edit_forms.insert(collection_id, form);
        }
        self.edit_forms
            .get_mut(&collection_id)
            .expect("edit form inserted")
    }

    pub fn picker_state(
        &self,
        collection_id: CollectionId,
    ) -> CollectionMediaPickerState {
        self.picker_states
            .get(&collection_id)
            .cloned()
            .unwrap_or_default()
    }

    pub fn picker_state_mut(
        &mut self,
        collection_id: CollectionId,
    ) -> &mut CollectionMediaPickerState {
        self.picker_states.entry(collection_id).or_default()
    }

    pub fn item_action_state(
        &self,
        collection_id: CollectionId,
    ) -> CollectionItemActionState {
        self.item_action_states
            .get(&collection_id)
            .cloned()
            .unwrap_or_default()
    }

    pub fn item_action_state_mut(
        &mut self,
        collection_id: CollectionId,
    ) -> &mut CollectionItemActionState {
        self.item_action_states.entry(collection_id).or_default()
    }

    pub fn apply_collection_version(
        &mut self,
        collection_id: CollectionId,
        version: CollectionVersion,
    ) {
        if let Some(summary) = self
            .summaries
            .iter_mut()
            .find(|summary| summary.identity.id == collection_id)
        {
            summary.version = version.clone();
        }

        if let Some(CollectionDetailLoadState::Loaded(detail)) =
            self.detail_states.get_mut(&collection_id)
        {
            detail.summary.version = version;
        }
    }

    pub fn remove_collection(&mut self, collection_id: CollectionId) {
        self.summaries
            .retain(|summary| summary.identity.id != collection_id);
        self.detail_states.remove(&collection_id);
        self.item_states.remove(&collection_id);
        self.refresh_states.remove(&collection_id);
        self.edit_forms.remove(&collection_id);
        self.picker_states.remove(&collection_id);
        self.item_action_states.remove(&collection_id);
        if self.summaries.is_empty() && self.load_state.is_ready() {
            self.load_state = CollectionsLoadState::Empty;
        }
    }

    pub fn item_state(
        &self,
        collection_id: CollectionId,
    ) -> CollectionItemsState {
        self.item_states
            .get(&collection_id)
            .cloned()
            .unwrap_or_default()
    }

    pub fn mark_items_loading(
        &mut self,
        collection_id: CollectionId,
        append: bool,
    ) {
        let entry = self.item_states.entry(collection_id).or_default();
        entry.load_state = if append {
            CollectionItemsLoadState::LoadingMore
        } else {
            CollectionItemsLoadState::Loading
        };
        if !append {
            entry.items.clear();
            entry.page = None;
        }
    }

    pub fn mark_items_loaded(
        &mut self,
        collection_id: CollectionId,
        items: Vec<CollectionMember>,
        page: CollectionPageInfo,
        materialization: CollectionMaterializationStatus,
        append: bool,
    ) {
        let entry = self.item_states.entry(collection_id).or_default();
        if append {
            entry.items.extend(items);
        } else {
            entry.items = items;
        }
        entry.items.sort_by(|left, right| {
            left.position
                .cmp(&right.position)
                .then_with(|| left.item_key.cmp(&right.item_key))
        });
        entry.page = Some(page);
        entry.materialization = Some(materialization);
        entry.load_state = CollectionItemsLoadState::Loaded;
    }

    pub fn mark_items_error(
        &mut self,
        collection_id: CollectionId,
        message: impl Into<String>,
    ) {
        let entry = self.item_states.entry(collection_id).or_default();
        entry.load_state = CollectionItemsLoadState::Error(message.into());
    }

    pub fn refresh_state(
        &self,
        collection_id: CollectionId,
    ) -> CollectionRefreshState {
        self.refresh_states
            .get(&collection_id)
            .cloned()
            .unwrap_or_default()
    }

    pub fn mark_refreshing(&mut self, collection_id: CollectionId) {
        self.refresh_states
            .insert(collection_id, CollectionRefreshState::Refreshing);
    }

    pub fn mark_refresh_succeeded(
        &mut self,
        collection_id: CollectionId,
        materialization: CollectionMaterializationStatus,
        version: CollectionVersion,
    ) {
        self.refresh_states
            .insert(collection_id, CollectionRefreshState::Idle);
        self.apply_materialization_status(
            collection_id,
            materialization,
            version,
        );
    }

    pub fn mark_refresh_error(
        &mut self,
        collection_id: CollectionId,
        message: impl Into<String>,
    ) {
        self.refresh_states.insert(
            collection_id,
            CollectionRefreshState::Error(message.into()),
        );
    }

    fn apply_materialization_status(
        &mut self,
        collection_id: CollectionId,
        materialization: CollectionMaterializationStatus,
        version: CollectionVersion,
    ) {
        if let Some(summary) = self
            .summaries
            .iter_mut()
            .find(|summary| summary.identity.id == collection_id)
        {
            summary.materialization = materialization.clone();
            summary.version = version.clone();
        }

        if let Some(CollectionDetailLoadState::Loaded(detail)) =
            self.detail_states.get_mut(&collection_id)
        {
            detail.summary.materialization = materialization.clone();
            detail.summary.version = version;
        }

        if let Some(items_state) = self.item_states.get_mut(&collection_id) {
            items_state.materialization = Some(materialization);
        }
    }
}

impl Default for CollectionsTabState {
    fn default() -> Self {
        Self::new()
    }
}

/// State for a library-specific tab
#[derive(Debug)]
pub struct LibraryTabState {
    /// The library ID this tab represents
    pub library_id: LibraryId,

    /// The type of library (Movies or TvShows)
    pub library_type: LibraryType,

    /// Virtual grid state for this specific tab
    pub grid_state: VirtualGridState,

    /// Cached sorted index of visible top-level items (movie/series) for this library
    pub cached_index_ids: Vec<Uuid>,

    /// Fast membership check for `cached_index_ids` (kept in sync on refresh/insert)
    cached_index_set: HashSet<Uuid>,

    /// Cached server-provided positions into the canonical top-level title index
    pub cached_positions: Option<Vec<u32>>,

    /// Cache of server-provided position sets keyed by filter specification hash
    cached_filter_positions: HashMap<u64, Vec<u32>>,
    pending_filter_request: Option<Uuid>,
    pub(crate) query: super::super::library_ui::query_state::LibraryQueryState,

    /// Cached mapping of the currently active filtered/sorted positions into archived slice indices
    filtered_indices: Option<Vec<usize>>,

    /// Cached media items for this library
    /// This is an enum to support both movie and TV libraries
    pub cached_media: CachedMedia,

    /// Whether this tab needs refresh
    pub needs_refresh: bool,

    /// Navigation history specific to this tab
    pub navigation_history: Vec<String>,

    /// Reference to the media repo accessor for data access
    accessor: Accessor<ReadOnly>,

    /// Current sort field for this tab
    sort_by: SortBy,

    /// Current sort order for this tab
    sort_order: SortOrder,
}

/// Cached media items for a library tab - using archived references for zero-copy access
#[derive(Debug)]
pub enum CachedMedia {
    /// Cached movies for a movie library (archived references)
    Movies(Vec<&'static ArchivedMovieReference>),

    /// Cached TV series for a TV library (archived references)
    TvShows(Vec<&'static ArchivedSeries>),
}

impl CachedMedia {
    /// Get the count of cached items
    pub fn len(&self) -> usize {
        match self {
            CachedMedia::Movies(movies) => movies.len(),
            CachedMedia::TvShows(shows) => shows.len(),
        }
    }

    /// Check if cache is empty
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

impl LibraryTabState {
    /// Create a new library tab state
    pub fn new(
        library_id: LibraryId,
        library_type: LibraryType,
        accessor: Accessor<ReadOnly>,
    ) -> Self {
        let cached_media = match library_type {
            LibraryType::Movies => CachedMedia::Movies(Vec::new()),
            LibraryType::Series => CachedMedia::TvShows(Vec::new()),
        };

        let scrollable_id = Id::from(format!("library-{}", library_id));
        let grid_state = VirtualGridState::with_id(
            0,
            5,
            crate::infra::constants::virtual_grid::ROW_HEIGHT,
            scrollable_id,
        );

        let mut state = Self {
            library_id,
            library_type,
            grid_state,
            cached_index_ids: Vec::new(),
            cached_index_set: HashSet::new(),
            cached_positions: None,
            cached_filter_positions: HashMap::new(),
            pending_filter_request: None,
            query: Default::default(),
            filtered_indices: None,
            cached_media,
            needs_refresh: true,
            navigation_history: Vec::new(),
            accessor,
            sort_by: SortBy::Title,
            sort_order: SortOrder::Ascending,
        };

        state.refresh_from_repo();

        state
    }

    /// Apply server-provided sorted positions to reorder the current grid
    pub fn apply_sorted_positions(
        &mut self,
        positions: &[u32],
        cache_key: Option<u64>,
    ) -> bool {
        self.cached_positions = Some(positions.to_vec());
        if let Some(hash) = cache_key {
            self.cached_filter_positions
                .insert(hash, positions.to_vec());
        }

        if !self.accessor.is_initialized() {
            // Repo not ready; keep existing grid visible and retry when the repo
            // becomes available (the cached positions are retained above).
            log::debug!(
                "Skipping ApplyFilteredPositions for library {}: repo not initialized",
                self.library_id
            );
            return false;
        }

        // Server positions are indices into the canonical top-level title ordering
        // (currently title-sorted). Do not derive UUIDs from the archived library
        // slice: the archive can exist without a hydrated `media` slice while movie
        // batches are loaded, which would incorrectly clear the grid.
        let title_index = match self.accessor.get_sorted_index_by_library(
            &self.library_id,
            SortBy::Title,
            SortOrder::Ascending,
        ) {
            Ok(index) => index,
            Err(err) => {
                log::warn!(
                    "ApplyFilteredPositions: failed to build title index for library {}; preserving existing grid: {}",
                    self.library_id,
                    err
                );
                return false;
            }
        };

        let (filtered_indices, ids) = Self::reconcile_positions(
            positions,
            |idx| title_index.get(idx).copied(),
            None,
        );

        // Treat a non-empty response that maps to zero items as transient/mismatched.
        // Preserve the existing grid rather than clearing it.
        if ids.is_empty()
            && !positions.is_empty()
            && !self.cached_index_ids.is_empty()
        {
            log::warn!(
                "ApplyFilteredPositions: positions mapped to 0 items (positions={}, title_index={}); preserving existing grid ({} items)",
                positions.len(),
                title_index.len(),
                self.cached_index_ids.len()
            );
            return false;
        }

        self.query.applied = None;
        self.filtered_indices = Some(filtered_indices);
        self.cached_index_set = ids.iter().copied().collect();
        self.cached_index_ids = ids;
        self.grid_state.total_items = self.cached_index_ids.len();
        self.constrain_scroll_after_update();
        self.grid_state.calculate_visible_range();
        self.needs_refresh = false;
        true
    }

    fn constrain_scroll_after_update(&mut self) {
        if self.grid_state.total_items == 0 || self.grid_state.columns == 0 {
            self.grid_state.scroll_position = 0.0;
            return;
        }

        let total_rows = self
            .grid_state
            .total_items
            .div_ceil(self.grid_state.columns);
        let content_height = total_rows as f32 * self.grid_state.row_height;
        let max_scroll = if content_height > self.grid_state.viewport_height {
            content_height - self.grid_state.viewport_height
        } else {
            0.0
        };

        if self.grid_state.scroll_position > max_scroll {
            self.grid_state.scroll_position = max_scroll;
        }
    }

    fn reconcile_positions<F>(
        positions: &[u32],
        mut fetch_uuid: F,
        allowed: Option<&HashSet<Uuid>>,
    ) -> (Vec<usize>, Vec<Uuid>)
    where
        F: FnMut(usize) -> Option<Uuid>,
    {
        let mut filtered_indices = Vec::with_capacity(positions.len());
        let mut ids = Vec::with_capacity(positions.len());
        let mut seen = HashSet::new();

        for &pos in positions {
            let idx = pos as usize;
            if let Some(uuid) = fetch_uuid(idx)
                && allowed.is_none_or(|set| set.contains(&uuid))
                && seen.insert(uuid)
            {
                filtered_indices.push(idx);
                ids.push(uuid);
            }
        }

        (filtered_indices, ids)
    }

    /// Refresh cached media from the repo
    pub fn refresh_from_repo(&mut self) {
        if !self.needs_refresh {
            return;
        }

        if !self.accessor.is_initialized() {
            // The repo may be temporarily unavailable (e.g., during bootstrap).
            // Preserve the existing grid rather than clearing it.
            return;
        }

        let ids = match self.accessor.get_sorted_index_by_library(
            &self.library_id,
            self.sort_by,
            self.sort_order,
        ) {
            Ok(ids) => ids,
            Err(err) => {
                // Treat repository read failures as transient: keep the existing
                // cache so the UI doesn't "blink" empty, and retry on the next
                // refresh opportunity.
                log::warn!(
                    "Failed to refresh library {} from repo; preserving existing grid: {}",
                    self.library_id,
                    err
                );
                return;
            }
        };

        // A sudden "empty" refresh while we already have items is almost always a
        // transient state (e.g., cache swap during scans/bootstrap). Avoid
        // replacing a populated grid with an empty one; retry instead.
        if ids.is_empty() && !self.cached_index_ids.is_empty() {
            log::warn!(
                "Refresh for library {} returned 0 items while grid was populated ({}); preserving existing grid",
                self.library_id,
                self.cached_index_ids.len()
            );
            return;
        }

        if self.query.submitted.is_some() {
            // Keep the last filtered projection until a current response replaces
            // it. Publishing the base index here would silently drop filters on
            // a failed refresh. Drop vanished IDs, but never admit new members.
            let available: HashSet<_> = ids.into_iter().collect();
            self.cached_index_ids.retain(|id| available.contains(id));
            self.cached_index_set =
                self.cached_index_ids.iter().copied().collect();
            self.grid_state.total_items = self.cached_index_ids.len();
            self.constrain_scroll_after_update();
            self.grid_state.calculate_visible_range();
            self.query.applied = None;
            self.query.in_flight = None;
            self.cached_positions = None;
            self.cached_filter_positions.clear();
            self.pending_filter_request = None;
            self.query.needs_reapply = true;
            // This selects typed ID resolution rather than the unfiltered archive.
            self.filtered_indices = Some(Vec::new());
            self.needs_refresh = false;
            return;
        }
        // Refresh succeeded and is non-destructive: apply the new ordering.
        self.cached_index_set = ids.iter().copied().collect();
        self.cached_index_ids = ids;
        self.grid_state.total_items = self.cached_index_ids.len();
        self.constrain_scroll_after_update();
        self.grid_state.calculate_visible_range();

        // Invalidate server-provided filtered positions; they're keyed to the
        // previous cached index ordering and must be re-fetched/re-applied after
        // the base ordering changes.
        self.query.applied = None;
        self.query.in_flight = None;
        self.cached_positions = None;
        self.cached_filter_positions.clear();
        self.pending_filter_request = None;
        self.query.needs_reapply = self.query.submitted.is_some();
        self.filtered_indices = None;

        self.cached_media = match self.library_type {
            LibraryType::Movies => CachedMedia::Movies(Vec::new()),
            LibraryType::Series => CachedMedia::TvShows(Vec::new()),
        };

        self.needs_refresh = false;
    }

    fn compare_media_with_fallback(
        &self,
        a: &Media,
        a_id: &Uuid,
        b: &Media,
        b_id: &Uuid,
    ) -> Ordering {
        match compare_media(a, b, self.sort_by, self.sort_order) {
            Some(ord) if ord != Ordering::Equal => ord,
            Some(_) | None => {
                let fallback =
                    compare_media(a, b, SortBy::Title, SortOrder::Ascending);
                match fallback {
                    Some(ord) if ord != Ordering::Equal => ord,
                    Some(_) | None => a_id.cmp(b_id),
                }
            }
        }
    }

    fn media_id_for_uuid(&self, id: Uuid) -> MediaID {
        match self.library_type {
            LibraryType::Movies => MediaID::Movie(MovieID(id)),
            LibraryType::Series => MediaID::Series(SeriesID(id)),
        }
    }

    fn lower_bound_insert_position(
        &self,
        media: &Media,
        media_uuid: Uuid,
    ) -> Option<usize> {
        let mut left = 0usize;
        let mut right = self.cached_index_ids.len();

        while left < right {
            let mid = left + ((right - left) / 2);
            let existing_id = self.cached_index_ids[mid];

            let existing_media = match self.library_type {
                LibraryType::Movies => {
                    let existing_lookup_id = MovieID(existing_id);
                    let existing_yoke = match self
                        .accessor
                        .get_movie_yoke(&MediaID::Movie(existing_lookup_id))
                    {
                        Ok(yoke) => yoke,
                        Err(err) => {
                            log::warn!(
                                "Failed to fetch movie yoke {} while inserting SSE addition: {}",
                                existing_lookup_id,
                                err
                            );
                            return None;
                        }
                    };
                    let movie = match existing_yoke.get().try_to_model() {
                        Ok(m) => m,
                        Err(err) => {
                            log::warn!(
                                "Failed to deserialize movie {} while inserting SSE addition: {}",
                                existing_lookup_id,
                                err
                            );
                            return None;
                        }
                    };
                    Media::Movie(Box::new(movie))
                }
                LibraryType::Series => {
                    let existing_lookup_id =
                        self.media_id_for_uuid(existing_id);
                    let existing_yoke = match self
                        .accessor
                        .get_media_yoke(&existing_lookup_id)
                    {
                        Ok(yoke) => yoke,
                        Err(err) => {
                            log::warn!(
                                "Failed to fetch media yoke {} while inserting SSE addition: {}",
                                existing_lookup_id,
                                err
                            );
                            return None;
                        }
                    };
                    match existing_yoke.get().try_to_model() {
                        Ok(m) => m,
                        Err(err) => {
                            log::warn!(
                                "Failed to deserialize media {} while inserting SSE addition: {}",
                                existing_lookup_id,
                                err
                            );
                            return None;
                        }
                    }
                }
            };

            let ord = self.compare_media_with_fallback(
                &existing_media,
                &existing_id,
                media,
                &media_uuid,
            );

            if ord == Ordering::Less {
                left = mid + 1;
            } else {
                right = mid;
            }
        }

        Some(left)
    }

    /// Return whether a media ID is already represented in the cached ordering.
    pub(crate) fn contains_cached_media_id(&self, id: &Uuid) -> bool {
        self.cached_index_set.contains(id)
    }

    /// Insert a newly discovered media item into the cached ordering based on the
    /// current sort configuration. Returns true if the media was inserted.
    pub fn insert_media_reference(&mut self, media: &Media) -> bool {
        if !self.matches_library_media(media) {
            return false;
        }

        if self.needs_refresh {
            // If the cached ordering is stale, prefer the full refresh path rather than
            // attempting to maintain a potentially inconsistent local ordering.
            return false;
        }

        let media_uuid = media.media_id().to_uuid();

        if self.cached_index_set.contains(&media_uuid) {
            return false;
        }

        let Some(position) =
            self.lower_bound_insert_position(media, media_uuid)
        else {
            self.mark_needs_refresh();
            return false;
        };

        // A local catalogue insertion is not an accepted filter projection.
        self.query.applied = None;
        self.cached_index_ids.insert(position, media_uuid);
        self.cached_index_set.insert(media_uuid);

        self.grid_state.total_items = self.cached_index_ids.len();
        self.grid_state.calculate_visible_range();

        true
    }

    fn matches_library_media(&self, media: &Media) -> bool {
        matches!(
            (self.library_type, media),
            (LibraryType::Movies, Media::Movie(_))
                | (LibraryType::Series, Media::Series(_))
        )
    }

    pub(crate) fn sort(&self) -> (SortBy, SortOrder) {
        (self.sort_by, self.sort_order)
    }

    pub fn set_sort(&mut self, sort_by: SortBy, sort_order: SortOrder) {
        if self.sort_by != sort_by || self.sort_order != sort_order {
            self.sort_by = sort_by;
            self.sort_order = sort_order;
            self.mark_needs_refresh();
        }
    }

    /// Mark this tab as needing refresh
    pub fn mark_needs_refresh(&mut self) {
        self.needs_refresh = true;
        self.pending_filter_request = None;
        self.query.needs_reapply = self.query.submitted.is_some();
    }

    /// Install a validated typed server ordering without deriving canonical positions.
    pub(crate) fn install_server_ids(&mut self, ids: Vec<Uuid>) {
        self.cached_index_set = ids.iter().copied().collect();
        self.cached_index_ids = ids;
        self.grid_state.total_items = self.cached_index_ids.len();
        self.constrain_scroll_after_update();
        self.grid_state.calculate_visible_range();
        self.needs_refresh = false;
    }

    pub fn begin_filter_request(&mut self) -> Uuid {
        self.query.preparing_retries = 0;
        let request = Uuid::new_v4();
        self.pending_filter_request = Some(request);
        request
    }

    pub fn finish_filter_request(&mut self, request: Uuid) -> bool {
        if self.pending_filter_request != Some(request) {
            return false;
        }
        self.pending_filter_request = None;
        true
    }

    pub fn cached_positions_for_hash(&self, hash: u64) -> Option<&Vec<u32>> {
        self.cached_filter_positions.get(&hash)
    }

    /// Update the grid state's scroll position
    pub fn update_scroll(
        &mut self,
        viewport: iced::widget::scrollable::Viewport,
    ) {
        self.grid_state.update_scroll(viewport);
    }

    /// Get movies if this is a movie library (archived references)
    pub fn movies(&self) -> Option<&[&'static ArchivedMovieReference]> {
        match &self.cached_media {
            CachedMedia::Movies(movies) => Some(movies),
            _ => None,
        }
    }

    /// Get TV shows if this is a TV library (archived references)
    pub fn tv_shows(&self) -> Option<&[&'static ArchivedSeries]> {
        match &self.cached_media {
            CachedMedia::TvShows(shows) => Some(shows),
            _ => None,
        }
    }

    /// Compute visible positions for the archived slice (Phase 1, movies: filter top-level by library type)
    pub fn get_visible_positions(&self) -> (LibraryId, Vec<u32>) {
        let range = self.grid_state.visible_range.clone();
        // Positions are simply the indices inside the filtered top-level slice range
        // Align with how get_visible_items filters by media type
        let lib_uuid = self.library_id;
        (lib_uuid, (range.start as u32..range.end as u32).collect())
    }

    /// Get the currently visible media items based on the grid's visible range
    pub fn get_visible_items(&self) -> Vec<ArchivedMediaID> {
        let range = self.grid_state.visible_range.clone();

        if !self.accessor.is_initialized() {
            return Vec::new();
        }

        if self.filtered_indices.is_some() {
            return self
                .cached_index_ids
                .get(range)
                .unwrap_or_default()
                .iter()
                .filter_map(|id| match self.library_type {
                    LibraryType::Movies => self
                        .accessor
                        .get_movie_yoke(&MovieID(*id))
                        .ok()
                        .map(|movie| ArchivedMediaID::Movie(movie.get().id)),
                    LibraryType::Series => {
                        self.accessor.get_series_yoke(&SeriesID(*id)).ok().map(
                            |series| ArchivedMediaID::Series(series.get().id),
                        )
                    }
                })
                .collect();
        }

        let lib_uuid = *self.library_id.as_uuid();
        let yoke_opt = self
            .accessor
            .get_archived_library_yoke(&lib_uuid)
            .ok()
            .flatten();
        let Some(yoke) = yoke_opt else {
            return Vec::new();
        };
        let lib = yoke.get();
        let slice = lib.media_as_slice();

        // Fallback: filter top-level media according to library type and slice by visible range
        let filtered: Vec<&ArchivedMedia> = match self.library_type {
            LibraryType::Movies => slice
                .iter()
                .filter(|m| matches!(m, ArchivedMedia::Movie(_)))
                .collect(),
            LibraryType::Series => slice
                .iter()
                .filter(|m| matches!(m, ArchivedMedia::Series(_)))
                .collect(),
        };

        filtered
            .get(range)
            .unwrap_or(&[])
            .iter()
            .map(|m| m.id())
            .collect()
    }

    /// Get the currently visible media items based on the grid's visible range
    pub fn get_preload_items(&self) -> Vec<ArchivedMediaID> {
        let start_bound = self.grid_state.visible_range.start;
        let end_bound = self.grid_state.visible_range.end;
        let preload_above_range =
            self.grid_state.overscan_rows_above..start_bound;
        let preload_below_range =
            end_bound..self.grid_state.overscan_rows_below;

        if !self.accessor.is_initialized() {
            return Vec::new();
        }

        let lib_uuid = *self.library_id.as_uuid();
        let yoke_opt = self
            .accessor
            .get_archived_library_yoke(&lib_uuid)
            .ok()
            .flatten();
        let Some(yoke) = yoke_opt else {
            return Vec::new();
        };
        let lib = yoke.get();
        let slice = lib.media_as_slice();

        let filtered: Vec<&ArchivedMedia> = match self.library_type {
            LibraryType::Movies => slice
                .iter()
                .filter(|m| matches!(m, ArchivedMedia::Movie(_)))
                .collect(),
            LibraryType::Series => slice
                .iter()
                .filter(|m| matches!(m, ArchivedMedia::Series(_)))
                .collect(),
        };

        let mut preload: Vec<ArchivedMediaID> = filtered
            .get(preload_above_range)
            .unwrap_or(&[])
            .iter()
            .map(|m| m.id())
            .collect();

        preload.extend(
            filtered
                .get(preload_below_range)
                .unwrap_or(&[])
                .iter()
                .map(|m| m.id())
                .collect::<Vec<ArchivedMediaID>>(),
        );

        preload
    }
}
