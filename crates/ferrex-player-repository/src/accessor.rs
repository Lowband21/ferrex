//! Typed accessors for shared media repository handles.
//!
//! Accessors encode read-only versus read/write capabilities at the type level so
//! domain crates can share repository state without handing every caller mutable
//! access.

use std::cmp::Ordering;
use std::collections::HashSet;
use std::marker::PhantomData;
use std::sync::Arc;

use ferrex_core::player_prelude::{
    ArchivedLibrary, ArchivedLibraryExt, ArchivedModel, EpisodeReference,
    Library, LibraryId, Media, MediaID, MediaIDLike, MediaLike, MediaOps,
    MovieBatchId, MovieID, SeasonID, SeasonLike, SeasonReference, SeriesID,
    SortBy, SortOrder,
};
use parking_lot::RwLock;
use rkyv::{util::AlignedVec, vec::ArchivedVec};
use uuid::Uuid;
use yoke::Yoke;

use crate::{RepositoryError, RepositoryResult};

use super::{
    EpisodeYoke, LibraryYoke, MediaYoke, MovieBatchInstallOutcome, MovieYoke,
    SeasonYoke, SeriesBundleInstallOutcome, SeriesYoke,
    media_repo::{MediaRepo, RuntimeMediaEntry},
};

use ferrex_core::player_prelude::compare_media;

/// Marker types for capability roles
#[derive(Debug, Clone, Copy)]
pub struct ReadOnly;
#[derive(Debug, Clone, Copy)]
pub struct ReadWrite;

/// Role traits for capability gating
pub trait ReadCap {}
pub trait WriteCap: ReadCap {}

impl ReadCap for ReadOnly {}
impl ReadCap for ReadWrite {}
impl WriteCap for ReadWrite {}

/// Generic accessor with capability-gated inherent methods
#[derive(Clone, Debug)]
pub struct Accessor<R> {
    repo: Arc<RwLock<Option<MediaRepo>>>,
    _role: PhantomData<R>,
}

impl<R> Accessor<R> {
    pub fn new(repo: Arc<RwLock<Option<MediaRepo>>>) -> Self {
        Self {
            repo,
            _role: PhantomData,
        }
    }

    /// Returns true when the underlying repository has been set
    pub fn is_initialized(&self) -> bool {
        self.repo.read().is_some()
    }

    #[inline]
    fn infallible_with_repo<T>(
        &self,
        f: impl FnOnce(&MediaRepo) -> T,
    ) -> RepositoryResult<T> {
        let guard = self.repo.read();
        match &*guard {
            Some(repo) => Ok(f(repo)),
            None => Err(RepositoryError::StorageError(
                "Repository not initialized".into(),
            )),
        }
    }

    #[inline]
    fn with_repo<T>(
        &self,
        f: impl FnOnce(&MediaRepo) -> RepositoryResult<T>,
    ) -> RepositoryResult<T> {
        let guard = self.repo.read();
        match &*guard {
            Some(repo) => f(repo),
            None => Err(RepositoryError::StorageError(
                "Repository not initialized".into(),
            )),
        }
    }

    #[inline]
    fn with_repo_mut<T>(
        &self,
        f: impl FnOnce(&mut MediaRepo) -> RepositoryResult<T>,
    ) -> RepositoryResult<T> {
        let mut guard = self.repo.write();
        match &mut *guard {
            Some(repo) => f(repo),
            None => Err(RepositoryError::StorageError(
                "Repository not initialized".into(),
            )),
        }
    }
}

// -------------------------
// Read-only API
// -------------------------
impl<R: ReadCap> Accessor<R> {
    /// Existing catalogue identity for presentation cache invalidation only.
    pub fn catalogue_generation(&self) -> RepositoryResult<u64> {
        self.infallible_with_repo(|repo| repo.catalogue_generation())
    }

    pub fn is_movie_backed_by_batch(
        &self,
        movie_id: &MovieID,
    ) -> RepositoryResult<bool> {
        self.infallible_with_repo(|repo| {
            repo.is_movie_backed_by_batch_internal(movie_id)
        })
    }

    pub fn is_series_backed_by_bundle(
        &self,
        series_id: &SeriesID,
    ) -> RepositoryResult<bool> {
        self.infallible_with_repo(|repo| {
            repo.is_series_backed_by_bundle_internal(series_id)
        })
    }

    #[inline]
    pub fn with_archived_libraries<T>(
        &self,
        f: impl FnOnce(&ArchivedVec<ArchivedLibrary>) -> T,
    ) -> RepositoryResult<T> {
        let guard = self.repo.read();
        match &*guard {
            Some(repo) => Ok(f(repo.get_archived_libraries_internal())),
            None => Err(RepositoryError::StorageError(
                "Repository not initialized".into(),
            )),
        }
    }

    /// Get a single media item by ID (read-only)
    pub fn get(&self, id: &impl MediaIDLike) -> RepositoryResult<Media> {
        self.with_repo(|repo| repo.get_internal(id))
    }

    /// Get a single media item by ID (read-only)
    pub fn get_media_yoke(
        &self,
        id: &impl MediaIDLike,
    ) -> RepositoryResult<MediaYoke> {
        self.with_repo(|repo| repo.get_media_yoke_internal(id))
    }
    /// Get a single media item by ID (read-only)
    pub fn get_movie_yoke(
        &self,
        id: &impl MediaIDLike,
    ) -> RepositoryResult<MovieYoke> {
        self.with_repo(|repo| repo.get_movie_yoke_internal(id))
    }
    /// Get a single media item by ID (read-only)
    pub fn get_series_yoke(
        &self,
        id: &impl MediaIDLike,
    ) -> RepositoryResult<SeriesYoke> {
        self.with_repo(|repo| repo.get_series_yoke_internal(id))
    }

    pub fn get_season_yoke(
        &self,
        id: &impl MediaIDLike,
    ) -> RepositoryResult<SeasonYoke> {
        self.with_repo(|repo| repo.get_season_yoke_internal(id))
    }

    pub fn get_episode_yoke(
        &self,
        id: &impl MediaIDLike,
    ) -> RepositoryResult<EpisodeYoke> {
        self.with_repo(|repo| repo.get_episode_yoke_internal(id))
    }

    /// Records and receipts are observed under the same read lock.
    pub fn local_catalogue_snapshot(
        &self,
        authority: &crate::ContentAccessReceipt,
        expected_generation: Option<u64>,
    ) -> RepositoryResult<super::LocalCatalogueSnapshot> {
        self.with_repo(|repo| {
            repo.local_catalogue_snapshot(authority, expected_generation)
        })
    }

    /// Resolve only requested typed identities under one current-authority read lock.
    pub fn qualified_media(
        &self,
        authority: &crate::ContentAccessReceipt,
        expected_generation: Option<u64>,
        queries: &[super::QualifiedMediaQuery],
    ) -> RepositoryResult<super::QualifiedMediaLookup> {
        self.with_repo(|repo| {
            repo.qualified_media_internal(
                authority,
                expected_generation,
                queries,
            )
        })
    }

    /// Get all media from a library
    pub fn get_library_media(
        &self,
        library_id: &LibraryId,
    ) -> RepositoryResult<Vec<Media>> {
        self.with_repo(|repo| repo.get_library_media_internal(library_id))
    }

    /// Get multiple items by IDs
    pub fn get_batch<I: MediaIDLike>(
        &self,
        ids: &[I],
    ) -> RepositoryResult<Vec<Media>> {
        self.with_repo(|repo| {
            ids.iter().map(|id| repo.get_internal(id)).collect()
        })
    }

    /// Get items by positions into the archived library media slice (index-based access)
    pub fn get_by_positions(
        &self,
        library_id: &LibraryId,
        positions: &[u32],
    ) -> RepositoryResult<Vec<Media>> {
        self.with_repo(|repo| {
            let lib_uuid = library_id.as_uuid();
            let yoke = repo
                .get_archived_library_yoke_internal(lib_uuid)
                .ok_or(RepositoryError::NotFound {
                    entity_type: "Library".into(),
                    id: library_id.to_string(),
                })?;
            let archived = yoke.get();
            let slice = archived.media_as_slice();

            let mut out = Vec::with_capacity(positions.len());
            for &pos in positions {
                let idx = pos as usize;
                if let Some(media_ref) = slice.get(idx) {
                    let owned = media_ref.try_to_model().map_err(|e| {
                        RepositoryError::DeserializationError(e.to_string())
                    })?;
                    out.push(owned);
                }
            }
            Ok(out)
        })
    }

    /// Count total items (excluding deleted)
    pub fn count(&self) -> RepositoryResult<usize> {
        self.with_repo(|repo| {
            let total = repo.media_id_index.len();
            let deleted = repo.modifications.deleted.len();
            let added = repo.modifications.added.len();
            Ok(total - deleted + added)
        })
    }

    pub fn episode_len(&self, lib_id: &LibraryId) -> RepositoryResult<usize> {
        self.with_repo(|repo| Ok(repo.episode_len(lib_id)))
    }

    /// Get all libraries
    pub fn get_libraries(&self) -> RepositoryResult<Vec<Library>> {
        self.with_repo(|repo| Ok(repo.get_libraries_internal()))
    }

    pub fn get_archived_libraries(
        &self,
    ) -> RepositoryResult<Vec<Yoke<&'static ArchivedLibrary, Arc<AlignedVec>>>>
    {
        self.infallible_with_repo(|repo| {
            repo.get_archived_libraries_yoke_internal()
        })
    }

    /// Get library count
    pub fn library_count(&self) -> RepositoryResult<usize> {
        self.with_repo(|repo| Ok(repo.libraries_index.len()))
    }

    /// Get library ids
    pub fn libraries_index(&self) -> RepositoryResult<Vec<Uuid>> {
        self.infallible_with_repo(|repo| repo.libraries_index.clone())
    }

    /// Get a specific library by ID
    pub fn get_library(
        &self,
        library_id: &LibraryId,
    ) -> RepositoryResult<Option<Library>> {
        self.with_repo(|repo| Ok(repo.get_library_internal(library_id)))
    }

    /// Get a specific library by ID
    pub fn get_archived_library_yoke(
        &self,
        library_id: &Uuid,
    ) -> RepositoryResult<Option<LibraryYoke>> {
        self.infallible_with_repo(|repo| {
            repo.get_archived_library_yoke_internal(library_id)
        })
    }

    pub fn get_sorted_index_by_library(
        &self,
        library_id: &LibraryId,
        sort_by: SortBy,
        sort_order: SortOrder,
    ) -> RepositoryResult<Vec<Uuid>> {
        self.with_repo(|repo| {
            // Library load and server position mapping rebuild the canonical
            // Title/Asc index often; read archived titles without
            // materializing every reference (same sources, order and errors).
            if sort_by == SortBy::Title && sort_order == SortOrder::Ascending {
                return repo.title_ascending_index_internal(library_id);
            }
            // Server-provided indices are not authoritative for every requested
            // sort field, so sort repository items locally with a stable fallback.
            let mut items = repo.get_library_media_internal(library_id)?;

            let compare_with_fallback = |a: &Media, b: &Media| -> Ordering {
                match compare_media(a, b, sort_by, sort_order) {
                    Some(ord) if ord != Ordering::Equal => ord,
                    Some(_) | None => {
                        let fallback = compare_media(
                            a,
                            b,
                            SortBy::Title,
                            SortOrder::Ascending,
                        );
                        match fallback {
                            Some(ord) if ord != Ordering::Equal => ord,
                            _ => a
                                .media_id()
                                .to_uuid()
                                .cmp(&b.media_id().to_uuid()),
                        }
                    }
                }
            };

            items.sort_by(|a, b| compare_with_fallback(a, b));

            let mut seen = HashSet::with_capacity(items.len());
            let mut ids = Vec::with_capacity(items.len());
            for media in items {
                let uuid = media.media_id().to_uuid();
                if seen.insert(uuid) {
                    ids.push(uuid);
                }
            }

            Ok(ids)
        })
    }

    /// Get all media from a library
    pub fn get_all_media(&self) -> RepositoryResult<Vec<Media>> {
        self.with_repo(|repo| Ok(repo.get_all_media_internal()))
    }

    /// Get all seasons for a series, or `NotLoaded` while only parts are held
    pub fn get_series_seasons(
        &self,
        series_id: &SeriesID,
    ) -> RepositoryResult<Vec<SeasonReference>> {
        self.with_repo(|repo| repo.get_series_seasons_internal(series_id))
    }

    /// Get all episodes for a season, or `NotLoaded` while only parts are held
    pub fn get_season_episodes(
        &self,
        season_id: &SeasonID,
    ) -> RepositoryResult<Vec<EpisodeReference>> {
        self.with_repo(|repo| repo.get_season_episodes_internal(season_id))
    }

    /// Get season episode count (kept from previous UI accessor API)
    pub fn get_season_episode_count(
        &self,
        season_id: &SeasonID,
    ) -> RepositoryResult<u16> {
        self.with_repo(|repo| {
            // Reuse existing internal get with an owned MediaID
            let media_ref =
                repo.get_internal(&MediaID::Season(season_id.to_owned()))?;
            let mut buffer = Uuid::encode_buffer();
            match media_ref.to_season() {
                Some(season) => Ok(season.num_episodes()),
                None => Err(RepositoryError::NotFound {
                    entity_type: "Season".into(),
                    id: season_id.to_string_buf(&mut buffer),
                }),
            }
        })
    }
}

// -------------------------
// Write API (runtime overlay)
// -------------------------
impl<R: WriteCap> Accessor<R> {
    pub fn catalogue_fetch_failed(
        &self,
        library_id: LibraryId,
        overlay: super::CatalogueOverlay,
        reason: String,
    ) -> RepositoryResult<()> {
        self.with_repo_mut(|repo| {
            repo.catalogue_fetch_failed(library_id, overlay, reason);
            Ok(())
        })
    }

    pub fn invalidate_local_catalogue(
        &self,
        library_id: LibraryId,
    ) -> RepositoryResult<()> {
        self.with_repo_mut(|repo| {
            repo.invalidate_catalogue(Some(library_id));
            Ok(())
        })
    }

    /// Add or update a media item (runtime only, resets on restart)
    pub fn upsert(
        &self,
        media: Media,
        library_id: &LibraryId,
    ) -> RepositoryResult<()> {
        self.with_repo_mut(|repo| {
            let id = media.media_id().to_uuid();
            let lib_uuid = library_id.to_uuid();

            // Remove from deleted if it was there
            repo.modifications.deleted.remove(&id);

            let entry = RuntimeMediaEntry::from_media(&media)?;
            let typed_id = media.media_id();
            let owned_payload = match &media {
                Media::Movie(m) => m.library_id == *library_id,
                Media::Series(m) => m.library_id == *library_id,
                Media::Season(m) => m.library_id == *library_id,
                Media::Episode(m) => m.library_id == *library_id,
            };
            if owned_payload {
                let key = super::CatalogueKey {
                    library_id: *library_id,
                    media_id: typed_id,
                };
                repo.catalogue_deleted.remove(&key);
                repo.record_qualified_runtime(key, &entry);
                repo.catalogue_runtime.insert(key, entry.clone());
            }
            repo.invalidate_catalogue(Some(*library_id));

            if repo.modifications.added.contains_key(&id) {
                // Existing runtime addition: update in-place
                repo.modifications.added.insert(id, entry);
                repo.media_id_index.entry(id).or_insert(lib_uuid);
                repo.modifications
                    .added_by_library
                    .entry(lib_uuid)
                    .or_default()
                    .insert(id);
                repo.modifications.mark_runtime_only(id);
            } else if repo.media_id_index.contains_key(&id) {
                // Existing archived item: treat as modified overlay
                repo.modifications.added.remove(&id);
                repo.modifications.unmark_runtime_only(&id);
                if let Some(sets) =
                    repo.modifications.added_by_library.get_mut(&lib_uuid)
                {
                    sets.remove(&id);
                    if sets.is_empty() {
                        repo.modifications.added_by_library.remove(&lib_uuid);
                    }
                }
                repo.modifications.modified.insert(id, entry);
            } else {
                // New runtime item: track in overlay and index by library
                repo.modifications.added.insert(id, entry);
                repo.media_id_index.insert(id, lib_uuid);
                repo.modifications
                    .added_by_library
                    .entry(lib_uuid)
                    .or_default()
                    .insert(id);
                repo.modifications.mark_runtime_only(id);
            }

            Ok(())
        })
    }

    pub fn mark_episode_len_dirty(
        &self,
        library_id: &LibraryId,
    ) -> RepositoryResult<()> {
        self.with_repo_mut(|repo| {
            repo.library_episode_lens_dirty
                .lock()
                .insert(library_id.to_uuid(), true);
            Ok(())
        })
    }

    /// Delete a media item (runtime only, resets on restart)
    pub fn delete(&self, id: &impl MediaIDLike) -> RepositoryResult<()> {
        self.with_repo_mut(|repo| {
            let uuid = id.as_uuid();
            // Legacy deletion supplies kind but no library. Hide that typed ID conservatively
            // in the new snapshot and invalidate provenance; never erase another media kind.
            let typed_id = MediaID::from((*uuid, id.media_type()));
            repo.suppress_catalogue_id(typed_id);
            repo.catalogue_runtime
                .retain(|key, _| key.media_id != typed_id);
            repo.invalidate_catalogue(None);

            // Mark as deleted and remove from modifications
            repo.modifications.deleted.insert(*uuid);
            repo.modifications.added.remove(uuid);
            repo.modifications.modified.remove(uuid);
            let was_runtime = repo.modifications.is_runtime_only(uuid);
            repo.modifications.unmark_runtime_only(uuid);

            // Remove from added_by_library if present
            // If the item was archived, we can compute its library via media_id_index
            if let Some(arch_lib_id) = repo.media_id_index.get(uuid) {
                let lib_uuid = arch_lib_id;
                if let Some(set) =
                    repo.modifications.added_by_library.get_mut(lib_uuid)
                {
                    set.remove(uuid);
                    if set.is_empty() {
                        repo.modifications.added_by_library.remove(lib_uuid);
                    }
                }
            } else {
                // Not in archived index, so it was a runtime-added item. Find and remove.
                let mut empty_keys = Vec::new();
                for (lib_uuid, set) in
                    repo.modifications.added_by_library.iter_mut()
                {
                    if set.remove(uuid) && set.is_empty() {
                        empty_keys.push(*lib_uuid);
                    }
                }
                for k in empty_keys {
                    repo.modifications.added_by_library.remove(&k);
                }
            }

            if was_runtime {
                repo.media_id_index.remove(uuid);
            }

            Ok(())
        })
    }

    /// Clear all runtime modifications
    pub fn clear_modifications(&self) -> RepositoryResult<()> {
        self.with_repo_mut(|repo| {
            repo.clear_qualified_runtime();
            repo.catalogue_runtime.clear();
            repo.catalogue_deleted.clear();
            repo.invalidate_catalogue(None);
            let runtime_ids = repo.modifications.clear();
            for id in runtime_ids {
                repo.media_id_index.remove(&id);
            }
            Ok(())
        })
    }

    pub fn install_movie_reference_batch(
        &self,
        library_id: LibraryId,
        batch_id: MovieBatchId,
        bytes: AlignedVec,
    ) -> RepositoryResult<MovieBatchInstallOutcome> {
        self.with_repo_mut(|repo| {
            repo.install_movie_reference_batch_internal(
                library_id, batch_id, bytes,
            )
        })
    }

    pub fn install_series_bundle(
        &self,
        library_id: LibraryId,
        series_id: SeriesID,
        bytes: AlignedVec,
    ) -> RepositoryResult<SeriesBundleInstallOutcome> {
        self.with_repo_mut(|repo| {
            repo.install_series_bundle_internal(library_id, series_id, bytes)
        })
    }
}

#[cfg(test)]
mod catalogue_tests {
    use super::*;
    use crate::{CatalogueOrigin, CatalogueReceipt, LocalCatalogueStatus};
    use ferrex_core::{
        domain::content_access::ContentAccessSnapshot,
        player_prelude::{
            MovieReference, MovieReferenceBatchResponse, Series,
            SeriesBundleResponse,
        },
    };
    use ferrex_model::LibraryLikeMut;
    use ferrex_model::{
        EnhancedMovieDetails, EnhancedSeriesDetails, LibraryType, MediaFile,
        details::ExternalIds,
        image::MediaImages,
        titles::{MovieTitle, SeriesTitle},
        urls::{MovieURL, SeriesURL},
    };
    use rkyv::rancor::Error;
    fn movie_details(id: u64, title: &str) -> EnhancedMovieDetails {
        EnhancedMovieDetails {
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

    fn movie_reference(
        library_id: LibraryId,
        batch_id: MovieBatchId,
        index: u64,
    ) -> MovieReference {
        let movie_id = MovieID(Uuid::from_u128(10_000 + u128::from(index)));
        let title = format!("Movie {index:03}");
        MovieReference {
            id: movie_id,
            library_id,
            batch_id: Some(batch_id),
            tmdb_id: index,
            title: MovieTitle::from(title.clone()),
            details: movie_details(index, &title),
            endpoint: MovieURL::from(format!("/media/{index}")),
            file: MediaFile {
                id: Uuid::from_u128(20_000 + u128::from(index)),
                media_id: MediaID::Movie(movie_id),
                path: std::path::PathBuf::from(format!(
                    "/tmp/movie-{index}.mkv"
                )),
                filename: format!("movie-{index}.mkv"),
                size: index + 1,
                discovered_at: ferrex_model::chrono::Utc::now(),
                created_at: ferrex_model::chrono::Utc::now(),
                media_file_metadata: None,
                library_id,
            },
            theme_color: None,
        }
    }

    fn stub_series_details(id: u64, name: &str) -> EnhancedSeriesDetails {
        EnhancedSeriesDetails {
            episode_run_time: Vec::new(),
            original_language: None,
            metadata_coverage: Vec::new(),
            id,
            name: name.to_string(),
            original_name: None,
            overview: None,
            first_air_date: None,
            last_air_date: None,
            number_of_seasons: None,
            number_of_episodes: None,
            available_seasons: None,
            available_episodes: None,
            vote_average: None,
            vote_count: None,
            popularity: None,
            content_rating: None,
            content_ratings: Vec::new(),
            release_dates: Vec::new(),
            genres: Vec::new(),
            networks: Vec::new(),
            origin_countries: Vec::new(),
            spoken_languages: Vec::new(),
            production_companies: Vec::new(),
            production_countries: Vec::new(),
            homepage: None,
            status: None,
            tagline: None,
            in_production: None,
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
            episode_groups: Vec::new(),
            recommendations: Vec::new(),
            similar: Vec::new(),
        }
    }

    fn library(name: &str) -> Library {
        Library::new(name.into(), LibraryType::Movies, vec!["/tmp".into()])
    }
    fn authority(libraries: &[Library]) -> ContentAccessSnapshot {
        let now = ferrex_model::chrono::Utc::now();
        ContentAccessSnapshot {
            account_id: Uuid::now_v7(),
            server_id: Uuid::now_v7(),
            policy_revision: 1,
            corpus_revision: 1,
            permitted_library_ids: libraries.iter().map(|l| l.id).collect(),
            verified_at: now,
            expires_at: now + ferrex_model::chrono::Duration::hours(1),
        }
    }
    fn repo(
        libraries: &[Library],
        authority: &ContentAccessSnapshot,
    ) -> MediaRepo {
        let mut repo = MediaRepo::new(
            rkyv::to_bytes::<Error>(&libraries.to_vec()).unwrap(),
        )
        .unwrap();
        repo.set_catalogue_receipts(
            libraries
                .iter()
                .map(|l| {
                    (
                        l.id,
                        CatalogueReceipt {
                            origin: CatalogueOrigin::Online,
                            authority: Some(authority.clone()),
                            ..Default::default()
                        },
                    )
                })
                .collect(),
        );
        repo
    }
    fn series(library_id: LibraryId, uuid: Uuid, title: &str) -> Series {
        Series {
            id: SeriesID(uuid),
            library_id,
            tmdb_id: 1,
            title: SeriesTitle::new(title.into()).unwrap(),
            details: stub_series_details(1, title),
            endpoint: SeriesURL::from_string("/series".into()),
            discovered_at: ferrex_model::chrono::Utc::now(),
            created_at: ferrex_model::chrono::Utc::now(),
            theme_color: None,
        }
    }
    #[test]
    fn catalogue_colliding_carts_and_runtime_keep_qualified_identity() {
        let libraries = vec![library("A"), library("B")];
        let grant = authority(&libraries);
        let shared = Arc::new(RwLock::new(Some(repo(&libraries, &grant))));
        let access = Accessor::<ReadWrite>::new(shared);
        let batch_id = MovieBatchId::new(1).unwrap();
        let uuid = Uuid::from_u128(10001);
        for lib in &libraries {
            let movie = movie_reference(lib.id, batch_id, 1);
            access
                .install_movie_reference_batch(
                    lib.id,
                    batch_id,
                    rkyv::to_bytes::<Error>(&MovieReferenceBatchResponse {
                        library_id: lib.id,
                        batch_id,
                        movies: vec![movie],
                    })
                    .unwrap(),
                )
                .unwrap();
            let series = series(lib.id, uuid, &lib.name);
            access
                .install_series_bundle(
                    lib.id,
                    series.id,
                    rkyv::to_bytes::<Error>(&SeriesBundleResponse {
                        library_id: lib.id,
                        series_id: series.id,
                        series,
                        seasons: vec![],
                        episodes: vec![],
                    })
                    .unwrap(),
                )
                .unwrap();
        }
        // Poison the legacy UUID-only materialization cache with whichever global item it resolves.
        let _ = access.get_media_yoke(&MediaID::Movie(MovieID(uuid)));
        let snapshot = access
            .local_catalogue_snapshot(&crate::receipt(&grant), None)
            .unwrap();
        assert_eq!(snapshot.records.len(), 4);
        assert_eq!(
            snapshot
                .records
                .iter()
                .map(|r| r.key)
                .collect::<HashSet<_>>()
                .len(),
            4
        );
        for record in &snapshot.records {
            match &record.media {
                Media::Movie(m) => {
                    assert_eq!(m.library_id, record.key.library_id)
                }
                Media::Series(s) => {
                    assert_eq!(s.library_id, record.key.library_id);
                    assert_eq!(
                        s.title.to_string(),
                        libraries
                            .iter()
                            .find(|l| l.id == record.key.library_id)
                            .unwrap()
                            .name
                    );
                }
                _ => panic!(),
            }
        }
        let mut updated = movie_reference(libraries[0].id, batch_id, 1);
        updated.title = MovieTitle::from("Only A changed".to_string());
        access
            .upsert(Media::Movie(Box::new(updated)), &libraries[0].id)
            .unwrap();
        assert!(
            access
                .local_catalogue_snapshot(
                    &crate::receipt(&grant),
                    Some(snapshot.generation)
                )
                .is_err()
        );
        let changed = access
            .local_catalogue_snapshot(&crate::receipt(&grant), None)
            .unwrap();
        assert_eq!(changed.records.len(), 4);
        let titles: Vec<_> = changed
            .records
            .iter()
            .filter_map(|r| match &r.media {
                Media::Movie(m) => Some(m.title.to_string()),
                _ => None,
            })
            .collect();
        assert_eq!(
            titles
                .iter()
                .filter(|t| t.as_str() == "Only A changed")
                .count(),
            1
        );
        // Canonical batch arrival replaces A's runtime patch without touching B or Series.
        let mut canonical = movie_reference(libraries[0].id, batch_id, 1);
        canonical.title = MovieTitle::from("Canonical A".to_string());
        access
            .install_movie_reference_batch(
                libraries[0].id,
                batch_id,
                rkyv::to_bytes::<Error>(&MovieReferenceBatchResponse {
                    library_id: libraries[0].id,
                    batch_id,
                    movies: vec![canonical],
                })
                .unwrap(),
            )
            .unwrap();
        let replaced = access
            .local_catalogue_snapshot(&crate::receipt(&grant), None)
            .unwrap();
        assert_eq!(replaced.records.len(), 4);
        assert!(replaced.records.iter().any(|r| matches!(&r.media, Media::Movie(m) if m.title.to_string() == "Canonical A")));
        assert!(!replaced.records.iter().any(|r| matches!(&r.media, Media::Movie(m) if m.title.to_string() == "Only A changed")));
        access.delete(&MediaID::Movie(MovieID(uuid))).unwrap();
        let deleted = access
            .local_catalogue_snapshot(&crate::receipt(&grant), None)
            .unwrap();
        assert_eq!(deleted.records.len(), 2);
        assert!(
            deleted
                .records
                .iter()
                .all(|r| matches!(r.key.media_id, MediaID::Series(_)))
        );
        assert!(
            deleted
                .receipts
                .values()
                .all(|r| r.status() == LocalCatalogueStatus::Partial)
        );
        // A scoped upsert releases only A's fence, never B's archived/cart copy.
        access
            .upsert(
                Media::Movie(Box::new(movie_reference(
                    libraries[0].id,
                    batch_id,
                    1,
                ))),
                &libraries[0].id,
            )
            .unwrap();
        let reappeared_a = access
            .local_catalogue_snapshot(&crate::receipt(&grant), None)
            .unwrap();
        let movies: Vec<_> = reappeared_a
            .records
            .iter()
            .filter(|r| matches!(r.key.media_id, MediaID::Movie(_)))
            .collect();
        assert_eq!(movies.len(), 1);
        assert_eq!(movies[0].key.library_id, libraries[0].id);
        // A valid canonical batch can then independently release B's fence.
        access
            .install_movie_reference_batch(
                libraries[1].id,
                batch_id,
                rkyv::to_bytes::<Error>(&MovieReferenceBatchResponse {
                    library_id: libraries[1].id,
                    batch_id,
                    movies: vec![movie_reference(libraries[1].id, batch_id, 1)],
                })
                .unwrap(),
            )
            .unwrap();
        assert_eq!(
            access
                .local_catalogue_snapshot(&crate::receipt(&grant), None)
                .unwrap()
                .records
                .len(),
            4
        );
        // Exercise the same independent release through series bundles.
        access.delete(&MediaID::Series(SeriesID(uuid))).unwrap();
        let series_a = series(libraries[0].id, uuid, "Returned A");
        access
            .install_series_bundle(
                libraries[0].id,
                SeriesID(uuid),
                rkyv::to_bytes::<Error>(&SeriesBundleResponse {
                    library_id: libraries[0].id,
                    series_id: SeriesID(uuid),
                    series: series_a,
                    seasons: vec![],
                    episodes: vec![],
                })
                .unwrap(),
            )
            .unwrap();
        let partial = access
            .local_catalogue_snapshot(&crate::receipt(&grant), None)
            .unwrap();
        assert_eq!(partial.records.len(), 3);
        assert!(
            !partial
                .records
                .iter()
                .any(|r| r.key.library_id == libraries[1].id
                    && matches!(r.key.media_id, MediaID::Series(_)))
        );
        access
            .upsert(
                Media::Series(Box::new(series(
                    libraries[1].id,
                    uuid,
                    "Returned B",
                ))),
                &libraries[1].id,
            )
            .unwrap();
        assert_eq!(
            access
                .local_catalogue_snapshot(&crate::receipt(&grant), None)
                .unwrap()
                .records
                .len(),
            4
        );
    }
    #[test]
    fn catalogue_archived_collision_delete_releases_only_scoped_reappearance() {
        let batch = MovieBatchId::new(1).unwrap();
        let mut libraries = vec![library("A"), library("B")];
        for library in &mut libraries {
            library.media = Some(vec![Media::Movie(Box::new(
                movie_reference(library.id, batch, 1),
            ))]);
        }
        let grant = authority(&libraries);
        let access = Accessor::<ReadWrite>::new(Arc::new(RwLock::new(Some(
            repo(&libraries, &grant),
        ))));
        let id = MediaID::Movie(MovieID(Uuid::from_u128(10001)));
        assert_eq!(
            access
                .local_catalogue_snapshot(&crate::receipt(&grant), None)
                .unwrap()
                .records
                .len(),
            2
        );
        access.delete(&id).unwrap();
        assert!(
            access
                .local_catalogue_snapshot(&crate::receipt(&grant), None)
                .unwrap()
                .records
                .is_empty()
        );
        // A mismatched caller library must not unmask B's archived copy.
        access
            .upsert(
                Media::Movie(Box::new(movie_reference(
                    libraries[0].id,
                    batch,
                    1,
                ))),
                &libraries[1].id,
            )
            .unwrap();
        assert!(
            access
                .local_catalogue_snapshot(&crate::receipt(&grant), None)
                .unwrap()
                .records
                .is_empty()
        );
        access
            .upsert(
                Media::Movie(Box::new(movie_reference(
                    libraries[0].id,
                    batch,
                    1,
                ))),
                &libraries[0].id,
            )
            .unwrap();
        let only_a = access
            .local_catalogue_snapshot(&crate::receipt(&grant), None)
            .unwrap();
        assert_eq!(only_a.records.len(), 1);
        assert_eq!(only_a.records[0].key.library_id, libraries[0].id);
        // Grant renewal preserves records and the original observation stamp.
        let mut renewed = grant.clone();
        renewed.verified_at -= ferrex_model::chrono::Duration::minutes(1);
        renewed.expires_at -= ferrex_model::chrono::Duration::minutes(1);
        assert_eq!(
            access
                .local_catalogue_snapshot(&crate::receipt(&renewed), None)
                .unwrap()
                .records
                .len(),
            1
        );
        for (case, mut rejected) in [
            grant.clone(),
            grant.clone(),
            grant.clone(),
            grant.clone(),
            grant.clone(),
        ]
        .into_iter()
        .enumerate()
        {
            match case {
                0 => rejected.account_id = Uuid::now_v7(),
                1 => rejected.server_id = Uuid::now_v7(),
                2 => rejected.policy_revision += 1,
                3 => rejected.corpus_revision += 1,
                _ => rejected.permitted_library_ids.clear(),
            }
            assert!(
                access
                    .local_catalogue_snapshot(&crate::receipt(&rejected), None)
                    .unwrap()
                    .records
                    .is_empty()
            );
        }
    }

    #[test]
    fn catalogue_replacement_clear_and_authority_reject_stale_reads() {
        let libraries = vec![library("A")];
        let grant = authority(&libraries);
        let shared = Arc::new(RwLock::new(Some(repo(&libraries, &grant))));
        let access = Accessor::<ReadWrite>::new(shared.clone());
        let first = access
            .local_catalogue_snapshot(&crate::receipt(&grant), None)
            .unwrap();
        assert!(first.records.is_empty());
        assert_eq!(
            first.receipts[&libraries[0].id].status(),
            LocalCatalogueStatus::UnknownExhaustiveness
        );
        *shared.write() = Some(repo(&libraries, &grant));
        let second = access
            .local_catalogue_snapshot(&crate::receipt(&grant), None)
            .unwrap();
        assert!(second.generation > first.generation);
        assert!(
            access
                .local_catalogue_snapshot(
                    &crate::receipt(&grant),
                    Some(first.generation)
                )
                .is_err()
        );
        let mut changed = grant.clone();
        changed.policy_revision += 1;
        let restricted = access
            .local_catalogue_snapshot(&crate::receipt(&changed), None)
            .unwrap();
        assert!(restricted.records.is_empty());
        assert_eq!(
            restricted.receipts[&libraries[0].id].status(),
            LocalCatalogueStatus::Unavailable
        );
        let mut expired = grant.clone();
        expired.expires_at = expired.verified_at;
        assert!(
            access
                .local_catalogue_snapshot(&crate::receipt(&expired), None)
                .is_err()
        );
        shared.write().as_mut().unwrap().clear();
        assert!(
            access
                .local_catalogue_snapshot(
                    &crate::receipt(&grant),
                    Some(second.generation)
                )
                .is_err()
        );
        assert!(
            access
                .local_catalogue_snapshot(&crate::receipt(&grant), None)
                .unwrap()
                .receipts
                .is_empty()
        );
    }
    #[test]
    fn catalogue_failed_install_invalidates_prior_receipt_and_generation() {
        let libraries = vec![library("A")];
        let grant = authority(&libraries);
        let shared = Arc::new(RwLock::new(Some(repo(&libraries, &grant))));
        let access = Accessor::<ReadWrite>::new(shared);
        let old = access
            .local_catalogue_snapshot(&crate::receipt(&grant), None)
            .unwrap();
        assert!(
            access
                .install_movie_reference_batch(
                    libraries[0].id,
                    MovieBatchId::new(1).unwrap(),
                    AlignedVec::new()
                )
                .is_err()
        );
        assert!(
            access
                .local_catalogue_snapshot(
                    &crate::receipt(&grant),
                    Some(old.generation)
                )
                .is_err()
        );
        assert_eq!(
            access
                .local_catalogue_snapshot(&crate::receipt(&grant), None)
                .unwrap()
                .receipts[&libraries[0].id]
                .status(),
            LocalCatalogueStatus::Partial
        );
    }
    #[test]
    fn qualified_viewport_archived_typed_identity_authority_and_ambiguity() {
        use super::super::{QualifiedMedia, QualifiedMediaQuery};
        let batch = MovieBatchId::new(1).unwrap();
        let mut libraries = vec![library("A"), library("B")];
        let id = MediaID::Movie(MovieID(Uuid::from_u128(10001)));
        for library in &mut libraries {
            library.media = Some(vec![
                Media::Movie(Box::new(movie_reference(library.id, batch, 1))),
                Media::Series(Box::new(series(
                    library.id,
                    id.to_uuid(),
                    "Same UUID, different kind",
                ))),
            ]);
        }
        let grant = authority(&libraries);
        let access = Accessor::<ReadWrite>::new(Arc::new(RwLock::new(Some(
            repo(&libraries, &grant),
        ))));
        // Unqualified point reads must reject the duplicate owner, while the
        // viewport seam can select either explicitly qualified archive record.
        assert!(access.get(&id).is_err());
        let queries = [
            QualifiedMediaQuery {
                media_id: id,
                expected_library: None,
            },
            QualifiedMediaQuery {
                media_id: id,
                expected_library: Some(libraries[0].id),
            },
            QualifiedMediaQuery {
                media_id: id,
                expected_library: Some(libraries[1].id),
            },
            QualifiedMediaQuery {
                media_id: MediaID::Series(SeriesID(id.to_uuid())),
                expected_library: Some(libraries[0].id),
            },
            QualifiedMediaQuery {
                media_id: MediaID::Episode(ferrex_model::EpisodeID(
                    id.to_uuid(),
                )),
                expected_library: Some(libraries[0].id),
            },
            QualifiedMediaQuery {
                media_id: id,
                expected_library: Some(LibraryId(Uuid::now_v7())),
            },
        ];
        let loaded = access
            .qualified_media(&crate::receipt(&grant), None, &queries)
            .unwrap();
        assert_eq!(loaded.records.len(), queries.len());
        assert!(loaded.records[0].is_none());
        assert_eq!(
            loaded.records[1].as_ref().unwrap().key.library_id,
            libraries[0].id
        );
        assert_eq!(
            loaded.records[2].as_ref().unwrap().key.library_id,
            libraries[1].id
        );
        assert!(matches!(
            loaded.records[3].as_ref().unwrap().media,
            QualifiedMedia::Series(_)
        ));
        assert!(loaded.records[4..].iter().all(Option::is_none));
        for field in 0..4 {
            let mut stale = grant.clone();
            match field {
                0 => stale.account_id = Uuid::now_v7(),
                1 => stale.server_id = Uuid::now_v7(),
                2 => stale.policy_revision += 1,
                _ => stale.corpus_revision += 1,
            }
            assert!(
                access
                    .qualified_media(&crate::receipt(&stale), None, &queries)
                    .unwrap()
                    .records
                    .iter()
                    .all(Option::is_none)
            );
        }
        let mut expired = grant.clone();
        expired.expires_at = expired.verified_at;
        assert!(
            access
                .qualified_media(&crate::receipt(&expired), None, &queries)
                .is_err()
        );
        access.delete(&id).unwrap();
        assert!(
            access
                .qualified_media(
                    &crate::receipt(&grant),
                    Some(loaded.generation),
                    &queries
                )
                .is_err()
        );
        let deleted = access
            .qualified_media(&crate::receipt(&grant), None, &queries)
            .unwrap();
        assert!(deleted.records[..3].iter().all(Option::is_none));
        assert!(
            deleted.records[3].is_some(),
            "a Movie delete must not hide Series with equal UUID"
        );
        access
            .upsert(
                Media::Movie(Box::new(movie_reference(
                    libraries[0].id,
                    batch,
                    1,
                ))),
                &libraries[0].id,
            )
            .unwrap();
        let returned = access
            .qualified_media(&crate::receipt(&grant), None, &queries)
            .unwrap();
        assert!(returned.records[0].is_some());
        assert!(returned.records[1].is_some());
        assert!(
            returned.records[2].is_none(),
            "A's upsert must not release B's deletion fence"
        );
    }

    #[test]
    fn qualified_viewport_batch_runtime_replacement_missing_and_owner_validation()
     {
        use super::super::{QualifiedMedia, QualifiedMediaQuery};
        let libraries = vec![library("A"), library("B")];
        let grant = authority(&libraries);
        let access = Accessor::<ReadWrite>::new(Arc::new(RwLock::new(Some(
            repo(&libraries, &grant),
        ))));
        let batch_id = MovieBatchId::new(1).unwrap();
        let id = MediaID::Movie(MovieID(Uuid::from_u128(10001)));
        let query = [QualifiedMediaQuery {
            media_id: id,
            expected_library: Some(libraries[0].id),
        }];
        assert!(
            access
                .qualified_media(&crate::receipt(&grant), None, &query)
                .unwrap()
                .records[0]
                .is_none()
        );
        let install = |movies| {
            access
                .install_movie_reference_batch(
                    libraries[0].id,
                    batch_id,
                    rkyv::to_bytes::<Error>(&MovieReferenceBatchResponse {
                        library_id: libraries[0].id,
                        batch_id,
                        movies,
                    })
                    .unwrap(),
                )
                .unwrap()
        };
        install(vec![movie_reference(libraries[1].id, batch_id, 1)]);
        assert!(
            access
                .qualified_media(&crate::receipt(&grant), None, &query)
                .unwrap()
                .records[0]
                .is_none(),
            "nested payload owner must match its envelope"
        );
        install(vec![movie_reference(libraries[0].id, batch_id, 1)]);
        let loaded = access
            .qualified_media(&crate::receipt(&grant), None, &query)
            .unwrap();
        let cart = loaded.records[0].as_ref().unwrap().media.clone();
        let mut patch = movie_reference(libraries[0].id, batch_id, 1);
        patch.title = MovieTitle::from("Runtime title".to_string());
        access
            .upsert(Media::Movie(Box::new(patch)), &libraries[0].id)
            .unwrap();
        let runtime = access
            .qualified_media(&crate::receipt(&grant), None, &query)
            .unwrap();
        assert!(
            matches!(&runtime.records[0].as_ref().unwrap().media, QualifiedMedia::Movie(m) if m.get().title.as_ref() == "Runtime title")
        );
        install(vec![movie_reference(libraries[0].id, batch_id, 1)]);
        let canonical = access
            .qualified_media(&crate::receipt(&grant), None, &query)
            .unwrap();
        assert!(
            matches!(&canonical.records[0].as_ref().unwrap().media, QualifiedMedia::Movie(m) if m.get().title.as_ref() == "Movie 001")
        );
        install(vec![]);
        assert!(
            access
                .qualified_media(&crate::receipt(&grant), None, &query)
                .unwrap()
                .records[0]
                .is_none()
        );
        assert!(
            matches!(cart, QualifiedMedia::Movie(m) if m.get().title.as_ref() == "Movie 001"),
            "borrowed cart remains valid after replacement"
        );
    }
    // Exercise the legacy point-read surfaces used after qualified hydration.
    fn assert_legacy_identity(
        access: &Accessor<ReadWrite>,
        id: MediaID,
        owner: LibraryId,
    ) {
        let concrete_owner = match id {
            MediaID::Movie(_) => {
                let media = access.get_movie_yoke(&id).unwrap();
                assert_eq!(media.get().id.to_uuid(), id.to_uuid());
                media.get().library_id.as_uuid()
            }
            MediaID::Series(_) => {
                let media = access.get_series_yoke(&id).unwrap();
                assert_eq!(media.get().id.to_uuid(), id.to_uuid());
                media.get().library_id.as_uuid()
            }
            MediaID::Season(_) => {
                let media = access.get_season_yoke(&id).unwrap();
                assert_eq!(media.get().id.to_uuid(), id.to_uuid());
                media.get().library_id.as_uuid()
            }
            MediaID::Episode(_) => {
                let media = access.get_episode_yoke(&id).unwrap();
                assert_eq!(media.get().id.to_uuid(), id.to_uuid());
                media.get().library_id.as_uuid()
            }
        };
        assert_eq!(concrete_owner, owner.to_uuid());
        let owned = access.get(&id).unwrap();
        assert_eq!(owned.media_id(), id);
        let owned_owner = match owned {
            Media::Movie(m) => m.library_id,
            Media::Series(m) => m.library_id,
            Media::Season(m) => m.library_id,
            Media::Episode(m) => m.library_id,
        };
        assert_eq!(owned_owner, owner);
        let generic = access.get_media_yoke(&id).unwrap();
        assert_eq!(generic.get().media_type(), id.media_type());
        assert_eq!(generic.get().archived_media_id().as_uuid(), id.as_uuid());
        use ferrex_core::player_prelude::ArchivedMedia;
        let generic_owner = match generic.get() {
            ArchivedMedia::Movie(m) => m.library_id.as_uuid(),
            ArchivedMedia::Series(m) => m.library_id.as_uuid(),
            ArchivedMedia::Season(m) => m.library_id.as_uuid(),
            ArchivedMedia::Episode(m) => m.library_id.as_uuid(),
        };
        assert_eq!(generic_owner, owner.to_uuid());
    }

    #[test]
    fn qualified_hydration_uuid_collision_preserves_legacy_typed_reads() {
        let libraries = vec![library("Movies"), library("TV")];
        let grant = authority(&libraries);
        let access = Accessor::<ReadWrite>::new(Arc::new(RwLock::new(Some(
            repo(&libraries, &grant),
        ))));
        let batch = MovieBatchId::new(1).unwrap();
        let movie = movie_reference(libraries[0].id, batch, 1);
        let uuid = movie.id.to_uuid();
        let mut bundle = nested_bundle_fixture(libraries[1].id);
        bundle.series_id = SeriesID(uuid);
        bundle.series.id = SeriesID(uuid);
        bundle.seasons[0].id = SeasonID(uuid);
        bundle.seasons[0].series_id = SeriesID(uuid);
        bundle.episodes[0].id = ferrex_model::EpisodeID(uuid);
        bundle.episodes[0].series_id = SeriesID(uuid);
        bundle.episodes[0].season_id = SeasonID(uuid);
        bundle.episodes[0].file.media_id =
            MediaID::Episode(ferrex_model::EpisodeID(uuid));
        let hydrated = [
            (Media::Movie(Box::new(movie.clone())), libraries[0].id),
            (Media::Series(Box::new(bundle.series)), libraries[1].id),
            (
                Media::Season(Box::new(bundle.seasons.remove(0))),
                libraries[1].id,
            ),
            (
                Media::Episode(Box::new(bundle.episodes.remove(0))),
                libraries[1].id,
            ),
        ];
        let queries = hydrated.each_ref().map(|(media, owner)| {
            crate::QualifiedMediaQuery {
                media_id: media.media_id(),
                expected_library: Some(*owner),
            }
        });
        for (media, owner) in hydrated {
            access.upsert(media, &owner).unwrap();
        }
        assert!(
            access
                .qualified_media(&crate::receipt(&grant), None, &queries)
                .unwrap()
                .records
                .iter()
                .all(Option::is_some)
        );
        for query in queries {
            assert_legacy_identity(
                &access,
                query.media_id,
                query.expected_library.unwrap(),
            );
        }
        // The legacy UUID tombstone and removed overlay must not erase the other kinds.
        access.delete(&queries[1].media_id).unwrap();
        assert!(access.get_series_yoke(&queries[1].media_id).is_err());
        assert!(access.get(&queries[1].media_id).is_err());
        assert!(access.get_media_yoke(&queries[1].media_id).is_err());
        let deleted = access
            .qualified_media(&crate::receipt(&grant), None, &queries)
            .unwrap();
        assert!(deleted.records[1].is_none());
        assert!([0, 2, 3].into_iter().all(|i| deleted.records[i].is_some()));
        for i in [0, 2, 3] {
            assert_legacy_identity(
                &access,
                queries[i].media_id,
                queries[i].expected_library.unwrap(),
            );
        }
        access
            .upsert(Media::Movie(Box::new(movie)), &libraries[0].id)
            .unwrap();
        assert!(
            access.get_series_yoke(&queries[1].media_id).is_err(),
            "a different kind's upsert must not release the deletion"
        );
        assert!(
            access.get_movie_yoke(&queries[2].media_id).is_err(),
            "concrete getter must reject a conflicting typed request"
        );
    }

    #[test]
    fn qualified_uuid_collision_canonical_cache_and_archive_fallback() {
        let mut libraries = vec![library("Movies"), library("TV")];
        let batch = MovieBatchId::new(1).unwrap();
        let movie = movie_reference(libraries[0].id, batch, 1);
        let uuid = movie.id.to_uuid();
        let archived_series = series(libraries[1].id, uuid, "Archived Series");
        libraries[0].media = Some(vec![Media::Movie(Box::new(movie.clone()))]);
        libraries[1].media =
            Some(vec![Media::Series(Box::new(archived_series.clone()))]);
        let grant = authority(&libraries);
        let access = Accessor::<ReadWrite>::new(Arc::new(RwLock::new(Some(
            repo(&libraries, &grant),
        ))));
        let movie_id = MediaID::Movie(movie.id);
        let series_id = MediaID::Series(archived_series.id);
        assert_legacy_identity(&access, movie_id, libraries[0].id);
        assert_legacy_identity(&access, series_id, libraries[1].id);
        let mut canonical_movie = movie.clone();
        canonical_movie.title = MovieTitle::from("Canonical Movie".to_string());
        access
            .install_movie_reference_batch(
                libraries[0].id,
                batch,
                rkyv::to_bytes::<Error>(&MovieReferenceBatchResponse {
                    library_id: libraries[0].id,
                    batch_id: batch,
                    movies: vec![canonical_movie],
                })
                .unwrap(),
            )
            .unwrap();
        let mut canonical = archived_series.clone();
        canonical.title = SeriesTitle::new("Canonical Series".into()).unwrap();
        let install = |series: Series| {
            access
                .install_series_bundle(
                    libraries[1].id,
                    series.id,
                    rkyv::to_bytes::<Error>(&SeriesBundleResponse {
                        library_id: libraries[1].id,
                        series_id: series.id,
                        series,
                        seasons: vec![],
                        episodes: vec![],
                    })
                    .unwrap(),
                )
                .unwrap();
        };
        install(canonical);
        // Alternate reads so a UUID-only generic cache would return the last kind.
        for _ in 0..2 {
            assert_legacy_identity(&access, movie_id, libraries[0].id);
            assert_legacy_identity(&access, series_id, libraries[1].id);
        }
        let retained = access.get_media_yoke(&series_id).unwrap();
        let mut replacement = archived_series;
        replacement.title =
            SeriesTitle::new("Replacement Series".into()).unwrap();
        install(replacement);
        assert!(
            matches!(access.get_media_yoke(&series_id).unwrap().get(), ferrex_core::player_prelude::ArchivedMedia::Series(s) if s.title.as_ref() == "Replacement Series")
        );
        assert!(
            matches!(retained.get(), ferrex_core::player_prelude::ArchivedMedia::Series(s) if s.title.as_ref() == "Canonical Series")
        );
        assert_legacy_identity(&access, movie_id, libraries[0].id);
        access
            .install_movie_reference_batch(
                libraries[0].id,
                batch,
                rkyv::to_bytes::<Error>(&MovieReferenceBatchResponse {
                    library_id: libraries[0].id,
                    batch_id: batch,
                    movies: vec![],
                })
                .unwrap(),
            )
            .unwrap();
        assert!(
            matches!(access.get_media_yoke(&movie_id).unwrap().get(), ferrex_core::player_prelude::ArchivedMedia::Movie(m) if m.title.as_ref() == "Movie 001"),
            "omitted canonical record must not leave a stale materialization over archive fallback"
        );
        // Runtime Series must leave the colliding archived Movie readable.
        access
            .upsert(
                Media::Series(Box::new(series(
                    libraries[1].id,
                    uuid,
                    "Hydrated Series",
                ))),
                &libraries[1].id,
            )
            .unwrap();
        assert_legacy_identity(&access, movie_id, libraries[0].id);
        assert_eq!(
            access
                .get_series_yoke(&series_id)
                .unwrap()
                .get()
                .title
                .as_ref(),
            "Hydrated Series"
        );
        // An invalid owner in the legacy overlay cannot replace validated data.
        let mut wrong_owner = movie;
        wrong_owner.library_id = libraries[1].id;
        wrong_owner.file.library_id = libraries[1].id;
        access
            .upsert(Media::Movie(Box::new(wrong_owner)), &libraries[0].id)
            .unwrap();
        assert_legacy_identity(&access, movie_id, libraries[0].id);
    }

    #[test]
    fn qualified_uuid_collision_legacy_unseeded_repository_compatibility() {
        let access = Accessor::<ReadWrite>::new(Arc::new(RwLock::new(Some(
            MediaRepo::new_empty(),
        ))));
        let movie_library = LibraryId::new();
        let tv_library = LibraryId::new();
        let batch = MovieBatchId::new(1).unwrap();
        let movie = movie_reference(movie_library, batch, 1);
        let movie_id = MediaID::Movie(movie.id);
        let series = series(tv_library, movie.id.to_uuid(), "Unseeded TV");
        let series_id = MediaID::Series(series.id);
        access
            .upsert(Media::Movie(Box::new(movie.clone())), &movie_library)
            .unwrap();
        access
            .install_series_bundle(
                tv_library,
                series.id,
                rkyv::to_bytes::<Error>(&SeriesBundleResponse {
                    library_id: tv_library,
                    series_id: series.id,
                    series,
                    seasons: vec![],
                    episodes: vec![],
                })
                .unwrap(),
            )
            .unwrap();
        assert_legacy_identity(&access, movie_id, movie_library);
        assert_legacy_identity(&access, series_id, tv_library);
        access
            .install_movie_reference_batch(
                movie_library,
                batch,
                rkyv::to_bytes::<Error>(&MovieReferenceBatchResponse {
                    library_id: movie_library,
                    batch_id: batch,
                    movies: vec![movie],
                })
                .unwrap(),
            )
            .unwrap();
        assert_legacy_identity(&access, movie_id, movie_library);
        assert_legacy_identity(&access, series_id, tv_library);
    }

    #[test]
    fn qualified_uuid_collision_legacy_owner_ambiguity_fails_closed() {
        let libraries = vec![library("A"), library("B")];
        let grant = authority(&libraries);
        let access = Accessor::<ReadWrite>::new(Arc::new(RwLock::new(Some(
            repo(&libraries, &grant),
        ))));
        let batch = MovieBatchId::new(1).unwrap();
        let id = MediaID::Movie(MovieID(Uuid::from_u128(10001)));
        for library in &libraries {
            access
                .upsert(
                    Media::Movie(Box::new(movie_reference(
                        library.id, batch, 1,
                    ))),
                    &library.id,
                )
                .unwrap();
        }
        assert!(access.get_movie_yoke(&id).is_err());
        assert!(access.get_media_yoke(&id).is_err());
        assert!(access.get(&id).is_err());
        let queries = libraries
            .iter()
            .map(|library| crate::QualifiedMediaQuery {
                media_id: id,
                expected_library: Some(library.id),
            })
            .collect::<Vec<_>>();
        let records = access
            .qualified_media(&crate::receipt(&grant), None, &queries)
            .unwrap()
            .records;
        assert_eq!(
            records[0].as_ref().unwrap().key.library_id,
            libraries[0].id
        );
        assert_eq!(
            records[1].as_ref().unwrap().key.library_id,
            libraries[1].id
        );
    }

    fn nested_bundle_fixture(library_id: LibraryId) -> SeriesBundleResponse {
        use ferrex_core::player_prelude::*;
        use ferrex_model::{
            numbers::{EpisodeNumber, SeasonNumber},
            urls::{EpisodeURL, SeasonURL},
        };
        use std::path::PathBuf;
        fn stub_season_details(id: u64, season_number: u16) -> SeasonDetails {
            SeasonDetails {
                id,
                season_number,
                name: format!("Season {}", season_number),
                overview: None,
                air_date: None,
                episode_count: 1,
                poster_path: None,
                primary_poster_iid: None,
                runtime: None,
                external_ids: ExternalIds::default(),
                images: MediaImages::default(),
                videos: Vec::new(),
                keywords: Vec::new(),
                translations: Vec::new(),
            }
        }

        fn stub_episode_details(
            id: u64,
            season_number: u16,
            episode_number: u16,
        ) -> EpisodeDetails {
            EpisodeDetails {
                cast: Vec::new(),
                metadata_coverage: Vec::new(),
                id,
                episode_number,
                season_number,
                name: format!("S{:02}E{:02}", season_number, episode_number),
                overview: None,
                air_date: None,
                runtime: None,
                still_path: None,
                primary_still_iid: None,
                vote_average: None,
                vote_count: None,
                production_code: None,
                external_ids: ExternalIds::default(),
                images: MediaImages::default(),
                videos: Vec::new(),
                keywords: Vec::new(),
                translations: Vec::new(),
                guest_stars: Vec::new(),
                crew: Vec::new(),
                content_ratings: Vec::new(),
            }
        }

        let series_uuid = Uuid::now_v7();
        let series_id = SeriesID(series_uuid);
        let season_uuid = Uuid::now_v7();
        let season_id = ferrex_core::player_prelude::SeasonID(season_uuid);
        let episode_uuid = Uuid::now_v7();
        let episode_id = ferrex_core::player_prelude::EpisodeID(episode_uuid);

        let series = Series {
            id: series_id,
            library_id,
            tmdb_id: 1,
            title: SeriesTitle::new("Test Series".to_string())
                .expect("valid series title"),
            details: stub_series_details(1, "Test Series"),
            endpoint: SeriesURL::from_string(format!(
                "/series/{}",
                series_uuid
            )),
            discovered_at: ferrex_model::chrono::Utc::now(),
            created_at: ferrex_model::chrono::Utc::now(),
            theme_color: None,
        };

        let season = SeasonReference {
            id: season_id,
            library_id,
            season_number: SeasonNumber::new(1),
            series_id,
            tmdb_series_id: 1,
            details: stub_season_details(10, 1),
            endpoint: SeasonURL::from_string(format!("/media/{}", season_uuid)),
            discovered_at: ferrex_model::chrono::Utc::now(),
            created_at: ferrex_model::chrono::Utc::now(),
            theme_color: None,
        };

        let file = MediaFile {
            id: Uuid::now_v7(),
            media_id: MediaID::Episode(episode_id),
            path: PathBuf::from("/tmp/test.mkv"),
            filename: "test.mkv".to_string(),
            size: 123,
            discovered_at: ferrex_model::chrono::Utc::now(),
            created_at: ferrex_model::chrono::Utc::now(),
            media_file_metadata: None,
            library_id,
        };

        let episode = EpisodeReference {
            id: episode_id,
            library_id,
            episode_number: EpisodeNumber::new(1),
            season_number: SeasonNumber::new(1),
            season_id,
            series_id,
            tmdb_series_id: 1,
            details: stub_episode_details(100, 1, 1),
            endpoint: EpisodeURL::from_string("/stream/file".to_string()),
            file,
            discovered_at: ferrex_model::chrono::Utc::now(),
            created_at: ferrex_model::chrono::Utc::now(),
        };

        SeriesBundleResponse {
            library_id,
            series_id,
            series,
            seasons: vec![season],
            episodes: vec![episode],
        }
    }

    /// A series held in parts must not look like one without seasons.
    #[test]
    fn a_series_held_in_parts_is_not_loaded_instead_of_empty() {
        let libraries = [library("Series")];
        for repo in [
            MediaRepo::new_empty(),
            repo(&libraries, &authority(&libraries)),
        ] {
            let bundle = nested_bundle_fixture(libraries[0].id);
            let series = bundle.series_id;
            let season = bundle.seasons[0].id;
            let access =
                Accessor::<ReadWrite>::new(Arc::new(RwLock::new(Some(repo))));
            let assert_not_loaded = |held: &str| {
                let seasons = access.get_series_seasons(&series);
                assert!(
                    matches!(seasons, Err(RepositoryError::NotLoaded { .. })),
                    "{held}: {seasons:?}"
                );
                let episodes = access.get_season_episodes(&season);
                assert!(
                    matches!(episodes, Err(RepositoryError::NotLoaded { .. })),
                    "{held}: {episodes:?}"
                );
            };
            assert_not_loaded("nothing");
            for part in [
                Media::Episode(Box::new(bundle.episodes[0].clone())),
                Media::Season(Box::new(bundle.seasons[0].clone())),
                Media::Series(Box::new(bundle.series.clone())),
            ] {
                access.upsert(part, &bundle.library_id).unwrap();
                assert_not_loaded("parts");
            }
            let whole = rkyv::to_bytes::<Error>(&bundle).unwrap();
            access
                .install_series_bundle(bundle.library_id, series, whole)
                .unwrap();
            assert_eq!(access.get_series_seasons(&series).unwrap().len(), 1);
            assert_eq!(access.get_season_episodes(&season).unwrap().len(), 1);
        }
    }

    #[test]
    fn qualified_runtime_nested_references_are_replaced_and_old_carts_released()
    {
        use super::super::{QualifiedMedia, QualifiedMediaQuery};
        let libraries =
            vec![library("Nested references"), library("Other library")];
        let grant = authority(&libraries);
        let access = Accessor::<ReadWrite>::new(Arc::new(RwLock::new(Some(
            repo(&libraries, &grant),
        ))));
        let bundle = nested_bundle_fixture(libraries[0].id);
        let ids = [
            MediaID::Season(bundle.seasons[0].id),
            MediaID::Episode(bundle.episodes[0].id),
        ];
        access
            .upsert(
                Media::Season(Box::new(bundle.seasons[0].clone())),
                &libraries[0].id,
            )
            .unwrap();
        access
            .upsert(
                Media::Episode(Box::new(bundle.episodes[0].clone())),
                &libraries[0].id,
            )
            .unwrap();
        let queries = ids.map(|media_id| QualifiedMediaQuery {
            media_id,
            expected_library: Some(libraries[0].id),
        });
        let runtime = access
            .qualified_media(&crate::receipt(&grant), None, &queries)
            .unwrap();
        assert!(runtime.records.iter().all(Option::is_some));
        let carts: Vec<_> = runtime
            .records
            .iter()
            .map(|r| match &r.as_ref().unwrap().media {
                QualifiedMedia::Season(m) => Arc::downgrade(m.backing_cart()),
                QualifiedMedia::Episode(m) => Arc::downgrade(m.backing_cart()),
                _ => unreachable!(),
            })
            .collect();
        drop(runtime);
        access.delete(&ids[0]).unwrap();
        assert!(
            access
                .qualified_media(&crate::receipt(&grant), None, &queries)
                .unwrap()
                .records[0]
                .is_none()
        );
        access
            .install_series_bundle(
                libraries[0].id,
                bundle.series_id,
                rkyv::to_bytes::<Error>(&bundle).unwrap(),
            )
            .unwrap();
        assert!(
            access
                .qualified_media(&crate::receipt(&grant), None, &queries)
                .unwrap()
                .records
                .iter()
                .all(Option::is_some),
            "current canonical bundle clears typed deletion fence"
        );
        assert!(
            carts.iter().all(|cart| cart.upgrade().is_none()),
            "superseded runtime yokes and legacy additions release their carts"
        );
        // Hydration can arrive before the next canonical replacement and then
        // disappear from that replacement. Other series/libraries survive.
        access
            .upsert(
                Media::Season(Box::new(bundle.seasons[0].clone())),
                &libraries[0].id,
            )
            .unwrap();
        access
            .upsert(
                Media::Episode(Box::new(bundle.episodes[0].clone())),
                &libraries[0].id,
            )
            .unwrap();
        let other_series = nested_bundle_fixture(libraries[0].id);
        let other_library = nested_bundle_fixture(libraries[1].id);
        for other in [&other_series, &other_library] {
            access
                .upsert(
                    Media::Episode(Box::new(other.episodes[0].clone())),
                    &other.library_id,
                )
                .unwrap();
        }
        let runtime = access
            .qualified_media(&crate::receipt(&grant), None, &queries)
            .unwrap();
        let retained = runtime.records[0].as_ref().unwrap().media.clone();
        let carts: Vec<_> = runtime
            .records
            .iter()
            .map(|record| match &record.as_ref().unwrap().media {
                QualifiedMedia::Season(y) => Arc::downgrade(y.backing_cart()),
                QualifiedMedia::Episode(y) => Arc::downgrade(y.backing_cart()),
                _ => unreachable!(),
            })
            .collect();
        drop(runtime);
        let replacement = SeriesBundleResponse {
            seasons: vec![],
            episodes: vec![],
            ..bundle
        };
        access
            .install_series_bundle(
                libraries[0].id,
                replacement.series_id,
                rkyv::to_bytes::<Error>(&replacement).unwrap(),
            )
            .unwrap();
        assert!(
            access
                .qualified_media(&crate::receipt(&grant), None, &queries)
                .unwrap()
                .records
                .iter()
                .all(Option::is_none),
            "omitted hydrated children cannot outlive canonical series replacement"
        );
        let unrelated =
            [&other_series, &other_library].map(|bundle| QualifiedMediaQuery {
                media_id: MediaID::Episode(bundle.episodes[0].id),
                expected_library: Some(bundle.library_id),
            });
        assert!(
            access
                .qualified_media(&crate::receipt(&grant), None, &unrelated)
                .unwrap()
                .records
                .iter()
                .all(Option::is_some)
        );
        assert!(
            matches!(&retained,QualifiedMedia::Season(y) if y.get().details.season_number.to_native()==1),
            "retained caller yoke remains readable"
        );
        assert!(carts[0].upgrade().is_some());
        assert!(carts[1].upgrade().is_none());
        drop(retained);
        assert!(
            carts.iter().all(|cart| cart.upgrade().is_none()),
            "retirement released both runtime and matching legacy carts"
        );
    }

    /// The b5e41c90 Title/Asc path: materialize, sort with the generic
    /// comparator and fallback, then de-duplicate UUIDs.
    fn legacy_title_index<R>(
        access: &Accessor<R>,
        library_id: &LibraryId,
    ) -> RepositoryResult<Vec<Uuid>> {
        access.with_repo(|repo| {
            let mut items = repo.get_library_media_internal(library_id)?;
            items.sort_by(|a, b| {
                match compare_media(a, b, SortBy::Title, SortOrder::Ascending) {
                    Some(ord) if ord != Ordering::Equal => ord,
                    _ => a.media_id().to_uuid().cmp(&b.media_id().to_uuid()),
                }
            });
            let mut seen = HashSet::new();
            Ok(items
                .into_iter()
                .map(|media| media.media_id().to_uuid())
                .filter(|uuid| seen.insert(*uuid))
                .collect())
        })
    }

    #[test]
    fn title_ascending_index_matches_materialized_sort_through_overlay_changes()
    {
        let libraries = vec![library("Titles"), library("Other")];
        let grant = authority(&libraries);
        let access = Accessor::<ReadWrite>::new(Arc::new(RwLock::new(Some(
            repo(&libraries, &grant),
        ))));
        let lib = libraries[0].id;
        let other = libraries[1].id;
        let current = |access: &Accessor<ReadWrite>| {
            let fast = access
                .get_sorted_index_by_library(
                    &lib,
                    SortBy::Title,
                    SortOrder::Ascending,
                )
                .unwrap();
            assert_eq!(fast, legacy_title_index(access, &lib).unwrap());
            fast
        };
        let batch_id = MovieBatchId::new(1).unwrap();
        // Case-only ties are ordered by UUID; distinct case orders by the
        // lowercased title, independent of batch position.
        let titles = [
            "beta", "Alpha", "ALPHA", "alpha", "Gamma", "gamma", "Ärger",
            "zulu", "Beta",
        ];
        let movies = titles
            .iter()
            .enumerate()
            .map(|(i, title)| {
                let mut movie =
                    movie_reference(lib, batch_id, (titles.len() - i) as u64);
                movie.title = MovieTitle::from(*title);
                movie
            })
            .collect::<Vec<_>>();
        let renamed = movies[0].clone();
        let deleted = movies[4].id;
        access
            .install_movie_reference_batch(
                lib,
                batch_id,
                rkyv::to_bytes::<Error>(&MovieReferenceBatchResponse {
                    library_id: lib,
                    batch_id,
                    movies,
                })
                .unwrap(),
            )
            .unwrap();
        for (uuid, title, library_id) in [
            (Uuid::from_u128(30_001), "alpha", lib),
            (Uuid::from_u128(30_002), "Delta", lib),
            (Uuid::from_u128(30_003), "Aardvark", other),
        ] {
            let series = series(library_id, uuid, title);
            access
                .install_series_bundle(
                    library_id,
                    series.id,
                    rkyv::to_bytes::<Error>(&SeriesBundleResponse {
                        library_id,
                        series_id: series.id,
                        series,
                        seasons: vec![],
                        episodes: vec![],
                    })
                    .unwrap(),
                )
                .unwrap();
        }
        let installed = current(&access);
        assert_eq!(installed.len(), titles.len() + 2);
        assert!(!installed.contains(&Uuid::from_u128(30_003)));

        // Runtime additions (including a Season, keyed as an empty title)
        // and a renamed archived movie through the modification overlay.
        let mut added = movie_reference(lib, batch_id, 500);
        added.id = MovieID(Uuid::from_u128(40_000));
        added.title = MovieTitle::from("aLPHA");
        access
            .upsert(Media::Movie(Box::new(added.clone())), &lib)
            .unwrap();
        let season = nested_bundle_fixture(lib).seasons[0].clone();
        let season_id = season.id;
        access
            .upsert(Media::Season(Box::new(season)), &lib)
            .unwrap();
        let mut moved = renamed.clone();
        moved.title = MovieTitle::from("Omega");
        access.upsert(Media::Movie(Box::new(moved)), &lib).unwrap();
        let upserted = current(&access);
        assert_eq!(upserted[0], season_id.to_uuid(), "empty title first");
        assert!(upserted.contains(&added.id.to_uuid()));
        assert_ne!(upserted, installed);

        // Deletion hides archived and runtime IDs; results stay fresh.
        access.delete(&MediaID::Movie(deleted)).unwrap();
        access.delete(&MediaID::Movie(added.id)).unwrap();
        let removed = current(&access);
        assert!(!removed.contains(&deleted.to_uuid()));
        assert!(!removed.contains(&added.id.to_uuid()));

        // A replacement batch install is visible to the next read.
        let mut replacement = movie_reference(lib, batch_id, 900);
        replacement.title = MovieTitle::from("aaa first");
        access
            .install_movie_reference_batch(
                lib,
                batch_id,
                rkyv::to_bytes::<Error>(&MovieReferenceBatchResponse {
                    library_id: lib,
                    batch_id,
                    movies: vec![replacement.clone()],
                })
                .unwrap(),
            )
            .unwrap();
        let replaced = current(&access);
        assert!(replaced.contains(&replacement.id.to_uuid()));
        access.clear_modifications().unwrap();
        current(&access);
    }
}
