use async_trait::async_trait;
use ferrex_model::MediaID;
use uuid::Uuid;

use crate::{
    error::Result,
    types::{
        EpisodeID, EpisodeReference, LibraryId, Media, MovieBatchId, MovieID,
        MovieReference, SeasonID, SeasonReference, Series, SeriesID,
        details::{EpisodeDetails, SeasonDetails},
        library::LibraryType,
    },
};

/// Why a store refuses a file that lies in a folder of another library.
pub const ANOTHER_LIBRARY_HAS_IT: &str = "another library has this file";

/// Why a store refuses a file that is no film and no episode after all.
pub const IS_A_TRAILER: &str = "this file is a trailer";

/// Why a store gives up if somebody else has just stored the same file, or
/// others of its title. Another try finds everything as it is then.
pub const TITLE_CHANGED: &str = "the title of this file changed meanwhile";

/// The title that the folder of a series turned out to have, and what TMDB
/// says about the seasons in it.
#[derive(Debug)]
pub struct FoundSeries<'a> {
    pub folder: &'a str,
    /// Its id only counts if the library does not have the series yet.
    pub series: &'a Series,
    pub seasons: &'a [FoundSeason],
}

/// A season with all its episodes.
#[derive(Clone, Debug)]
pub struct FoundSeason {
    pub details: SeasonDetails,
    pub episodes: Vec<EpisodeDetails>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TvReferenceOrphanCleanup {
    pub deleted_seasons: u64,
    pub deleted_series: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MovieBatchVersionRecord {
    pub batch_id: MovieBatchId,
    pub version: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MovieBatchManifestRecord {
    pub batch_id: MovieBatchId,
    pub version: u64,
    pub content_hash: Option<u64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SeriesBundleVersionRecord {
    pub series_id: SeriesID,
    pub version: u64,
}

/// Bump when the server changes any rkyv payload schema or encoding settings.
/// This tags server storage only; it does not alter a public protocol revision.
pub const ARCHIVE_FORMAT_REVISION: i32 = 1;

/// Internal archive identity; not a public API or wire-format revision.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ArchiveKey {
    Movie(MovieBatchId),
    Series(SeriesID),
}
impl ArchiveKey {
    pub fn kind(self) -> &'static str {
        match self {
            Self::Movie(_) => "movie",
            Self::Series(_) => "series",
        }
    }
    pub fn storage_key(self) -> String {
        match self {
            Self::Movie(id) => id.as_u32().to_string(),
            Self::Series(id) => id.to_uuid().to_string(),
        }
    }
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArchivePublication {
    pub key: ArchiveKey,
    pub source_revision: i64,
    pub published_revision: i64,
    pub version: u64,
    pub content_hash: Option<u64>,
    pub has_payload: bool,
    pub format_revision: i32,
}
impl ArchivePublication {
    pub fn is_current(&self) -> bool {
        self.has_payload
            && self.source_revision == self.published_revision
            && self.format_revision == ARCHIVE_FORMAT_REVISION
    }
}
#[derive(Debug)]
pub struct PublishedArchive {
    pub publication: ArchivePublication,
    pub bytes: Vec<u8>,
}

/// What a title or a file is found by again when a scan comes across it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CatalogKey<'a> {
    Movie {
        library: LibraryId,
        tmdb_id: u64,
    },
    Series {
        library: LibraryId,
        tmdb_id: u64,
    },
    Season {
        series: SeriesID,
        number: u16,
    },
    Episode {
        series: SeriesID,
        season: u16,
        number: u16,
    },
    File(&'a str),
}
impl CatalogKey<'_> {
    pub fn kind(self) -> &'static str {
        match self {
            Self::Movie { .. } => "movie",
            Self::Series { .. } => "series",
            Self::Season { .. } => "season",
            Self::Episode { .. } => "episode",
            Self::File(_) => "file",
        }
    }
    pub fn storage_key(self) -> String {
        match self {
            Self::Movie { library, tmdb_id }
            | Self::Series { library, tmdb_id } => {
                format!("{}:{tmdb_id}", library.to_uuid())
            }
            Self::Season { series, number } => {
                format!("{}:{number}", series.to_uuid())
            }
            Self::Episode {
                series,
                season,
                number,
            } => {
                format!("{}:{season}:{number}", series.to_uuid())
            }
            Self::File(path) => path.to_owned(),
        }
    }
}

/// Repository port for media references in the catalog context.
///
/// Focuses on lightweight references (Movie/Series/Season/Episode) used by
/// navigation, lists, and query flows.
#[async_trait]
pub trait MediaReferencesRepository: Send + Sync {
    /// Cheap source/publication state; payloads are not loaded by manifest reads.
    /// A pure read: legacy version rows are synced by `reconcile_archive_versions`.
    async fn archive_publications(
        &self,
        _library: LibraryId,
        _kind: &str,
    ) -> Result<Vec<ArchivePublication>> {
        Err(crate::error::MediaError::Internal(
            "archive publication unsupported".into(),
        ))
    }
    /// `archive_publications` restricted to `keys` (all of one `kind`).
    async fn archive_publications_for(
        &self,
        library: LibraryId,
        kind: &str,
        keys: &[ArchiveKey],
    ) -> Result<Vec<ArchivePublication>> {
        let mut states = self.archive_publications(library, kind).await?;
        states.retain(|state| keys.contains(&state.key));
        Ok(states)
    }
    /// Copy current publication versions/hashes into the legacy
    /// `movie_reference_batches` / `series_bundle_versioning` rows read by scan
    /// lifecycle code. Idempotent; a factual no-op when they already agree.
    async fn reconcile_archive_versions(
        &self,
        _library: LibraryId,
        _kind: &str,
    ) -> Result<()> {
        Err(crate::error::MediaError::Internal(
            "archive publication unsupported".into(),
        ))
    }
    async fn load_published_archive(
        &self,
        _library: LibraryId,
        _key: ArchiveKey,
    ) -> Result<Option<PublishedArchive>> {
        Err(crate::error::MediaError::Internal(
            "archive publication unsupported".into(),
        ))
    }
    /// Retire unreadable internal storage without changing public identity.
    async fn discard_archive_payload(
        &self,
        _library: LibraryId,
        _state: &ArchivePublication,
    ) -> Result<()> {
        Err(crate::error::MediaError::Internal(
            "archive publication unsupported".into(),
        ))
    }
    /// Compare source revision and commit the exact bytes/hash/version together.
    /// A racing source change or publisher returns None; the caller reloads.
    async fn publish_archive(
        &self,
        _library: LibraryId,
        _key: ArchiveKey,
        _source_revision: i64,
        _hash: u64,
        _bytes: &[u8],
    ) -> Result<Option<ArchivePublication>> {
        Err(crate::error::MediaError::Internal(
            "archive publication unsupported".into(),
        ))
    }
    // Store operations
    /// The id to store a title or file under: the one that it has, the one
    /// that it had before its library was started over or deleted, or a new
    /// one. A scan asks before it stores pictures, because they are found by
    /// the id of their title.
    async fn id_for(&self, key: CatalogKey<'_>) -> Result<Uuid>;

    /// Store/refresh a movie reference and return the canonical reference id.
    ///
    /// Important: this may differ from the passed `movie.id` when the DB
    /// resolves conflicts (e.g. unique `(tmdb_id, library_id)`), so callers
    /// must use the returned UUID as the logical id for downstream work.
    async fn store_movie_reference(
        &self,
        movie: &MovieReference,
    ) -> Result<MediaID>;
    /// Adds a file to a film that a library has already. `movie` is that film
    /// with the new file. What is known about the film stays as it is.
    async fn join_movie_reference(
        &self,
        movie: &MovieReference,
    ) -> Result<MediaID> {
        self.store_movie_reference(movie).await
    }
    async fn store_series_reference(&self, series: &Series) -> Result<MediaID>;

    /// A new provider-free series needs a live verdict, locked in the write
    /// transaction. A regular store cannot silently fall back to this mode.
    async fn publish_reviewed_series(
        &self,
        _series: &Series,
    ) -> Result<MediaID> {
        Err(crate::error::MediaError::InvalidMedia(
            "local series publication is unavailable".into(),
        ))
    }

    /// The numbers of the seasons that the folder of a series has files of.
    async fn seasons_in_folder(
        &self,
        library_id: LibraryId,
        folder: &str,
    ) -> Result<Vec<u16>>;
    /// Gives the folder of a series the title that somebody chose for it, with
    /// all its seasons and episodes.
    async fn retitle_series(&self, found: &FoundSeries<'_>)
    -> Result<SeriesID>;

    async fn store_season_reference(
        &self,
        season: &SeasonReference,
    ) -> Result<MediaID>;
    async fn store_episode_reference(
        &self,
        episode: &EpisodeReference,
    ) -> Result<MediaID>;

    /// Store one asset and its canonical episode references atomically.
    async fn store_episode_bundle(
        &self,
        episodes: &[EpisodeReference],
        _source: Option<&serde_json::Value>,
        _local_key: Option<&str>,
    ) -> Result<Vec<EpisodeID>> {
        if let [episode] = episodes
            && let MediaID::Episode(id) =
                self.store_episode_reference(episode).await?
        {
            return Ok(vec![id]);
        }
        Err(crate::error::MediaError::Internal(
            "episode bundle persistence is unsupported".into(),
        ))
    }

    /// Bounded resolver calls this before exposing ownership or metadata.
    async fn get_media_reference_authorized(
        &self,
        _corpus: &crate::domain::content_access::AuthorizedCorpus,
        _id: &MediaID,
    ) -> Result<Option<(LibraryId, Media)>> {
        Ok(None)
    }

    // Individual lookups
    async fn get_media_reference(&self, id: &MediaID) -> Result<Media>;

    async fn get_movie_reference(&self, id: &MovieID)
    -> Result<MovieReference>;
    /// The TMDB ID of a stored movie in this library, if the movie exists.
    async fn get_movie_tmdb_id(
        &self,
        library_id: LibraryId,
        id: &MovieID,
    ) -> Result<Option<u64>>;
    async fn get_series_reference(&self, id: &SeriesID) -> Result<Series>;
    async fn get_season_reference(
        &self,
        id: &SeasonID,
    ) -> Result<SeasonReference>;
    async fn get_episode_reference(
        &self,
        id: &EpisodeID,
    ) -> Result<EpisodeReference>;

    async fn mark_series_finalized(
        &self,
        lib_id: &LibraryId,
        id: &SeriesID,
    ) -> Result<()>;

    async fn upsert_series_bundle_hash(
        &self,
        lib_id: &LibraryId,
        id: &SeriesID,
        hash: u64,
    ) -> Result<()>;

    async fn upsert_movie_batch_hash(
        &self,
        lib_id: &LibraryId,
        id: &MovieBatchId,
        hash: u64,
        batch_size: u32,
    ) -> Result<()>;
    // Bulk retrieval
    async fn get_all_movie_references(&self) -> Result<Vec<MovieReference>>;
    async fn get_movie_references_by_batch(
        &self,
        library_id: &LibraryId,
        batch_id: MovieBatchId,
    ) -> Result<Vec<MovieReference>>;

    /// Fetch movie references for multiple batches in a single query.
    ///
    /// The returned list is ordered deterministically by `(batch_id, movie_id)`.
    async fn get_movie_references_for_batches(
        &self,
        library_id: &LibraryId,
        batch_ids: &[MovieBatchId],
    ) -> Result<Vec<MovieReference>>;
    async fn list_finalized_movie_reference_batches(
        &self,
        library_id: &LibraryId,
    ) -> Result<Vec<MovieBatchId>>;

    /// List (batch_id, version) for finalized movie batches in a library.
    async fn list_finalized_movie_batch_versions(
        &self,
        library_id: &LibraryId,
    ) -> Result<Vec<MovieBatchVersionRecord>>;

    /// Get the current unfinalized movie batch id for a library (if any).
    ///
    /// A library is expected to have at most one unfinalized batch at a time,
    /// which is appended to until it reaches the configured batch size.
    async fn get_unfinalized_movie_reference_batch_id(
        &self,
        library_id: &LibraryId,
    ) -> Result<Option<MovieBatchId>>;

    /// Fetch the persisted hash for a movie batch (when present).
    ///
    /// Returns `Ok(None)` when the row or hash is missing.
    async fn get_movie_batch_hash(
        &self,
        library_id: &LibraryId,
        batch_id: MovieBatchId,
    ) -> Result<Option<u64>>;

    /// List movie batch ids for a library that currently contain at least one movie.
    ///
    /// This includes the trailing unfinalized batch when it has movies.
    async fn list_movie_reference_batches_with_movies(
        &self,
        library_id: &LibraryId,
    ) -> Result<Vec<MovieBatchId>>;

    /// List (batch_id, version) for movie batches that currently contain at least
    /// one movie, including the trailing unfinalized batch.
    async fn list_movie_batch_versions_with_movies(
        &self,
        library_id: &LibraryId,
    ) -> Result<Vec<MovieBatchVersionRecord>>;

    /// List (batch_id, version, content_hash) for movie batches that currently contain at least
    /// one movie, including the trailing unfinalized batch.
    ///
    /// `content_hash` is derived from the rkyv payload bytes (sha256, first 8 bytes, big-endian).
    async fn list_movie_batch_manifest_with_movies(
        &self,
        library_id: &LibraryId,
    ) -> Result<Vec<MovieBatchManifestRecord>>;
    async fn list_movie_reference_batches(
        &self,
        library_id: &LibraryId,
    ) -> Result<Vec<MovieBatchId>>;
    async fn get_series(&self) -> Result<Vec<Series>>;
    async fn get_series_seasons(
        &self,
        series_id: &SeriesID,
    ) -> Result<Vec<SeasonReference>>;
    async fn get_series_episodes(
        &self,
        series_id: &SeriesID,
    ) -> Result<Vec<EpisodeReference>>;
    /// `get_series_seasons` for many series in one bulk hydration (unordered).
    async fn get_seasons_for_series(
        &self,
        series_ids: &[SeriesID],
    ) -> Result<Vec<SeasonReference>>;
    /// `get_series_episodes` for many series in one bulk hydration (unordered).
    async fn get_episodes_for_series(
        &self,
        series_ids: &[SeriesID],
    ) -> Result<Vec<EpisodeReference>>;
    async fn get_season_episodes(
        &self,
        season_id: &SeasonID,
    ) -> Result<Vec<EpisodeReference>>;

    async fn get_library_media_references(
        &self,
        library_id: LibraryId,
        library_type: LibraryType,
    ) -> Result<Vec<Media>>;
    async fn get_library_series(
        &self,
        library_id: &LibraryId,
    ) -> Result<Vec<Series>>;

    /// List series ids in a library that currently have at least one episode reference.
    ///
    /// This is used to scope player-visible series and to avoid treating orphan
    /// `series` rows as real library content.
    async fn list_library_series_ids_with_episodes(
        &self,
        library_id: &LibraryId,
    ) -> Result<Vec<SeriesID>>;

    /// List (series_id, version) for finalized series bundles in a library.
    async fn list_finalized_series_bundle_versions(
        &self,
        library_id: &LibraryId,
    ) -> Result<Vec<SeriesBundleVersionRecord>>;
    async fn get_library_seasons(
        &self,
        library_id: &LibraryId,
    ) -> Result<Vec<SeasonReference>>;
    async fn get_library_episodes(
        &self,
        library_id: &LibraryId,
    ) -> Result<Vec<EpisodeReference>>;

    async fn get_movie_references_bulk(
        &self,
        ids: &[&MovieID],
    ) -> Result<Vec<MovieReference>>;
    async fn get_series_bulk(&self, ids: &[&SeriesID]) -> Result<Vec<Series>>;
    async fn get_season_references_bulk(
        &self,
        ids: &[&SeasonID],
    ) -> Result<Vec<SeasonReference>>;
    async fn get_episode_references_bulk(
        &self,
        ids: &[&EpisodeID],
    ) -> Result<Vec<EpisodeReference>>;

    // Specialized lookups / updates
    async fn get_movie_reference_by_path(
        &self,
        path: &str,
    ) -> Result<Option<MovieReference>>;
    /// The film with this number at TMDB, with all that is known about it, if
    /// the library has it. Its file can be gone.
    async fn get_movie_by_tmdb_id(
        &self,
        _library_id: LibraryId,
        _tmdb_id: u64,
    ) -> Result<Option<MovieReference>> {
        Ok(None)
    }
    async fn get_series_by_tmdb_id(
        &self,
        library_id: LibraryId,
        tmdb_id: u64,
    ) -> Result<Option<Series>>;

    async fn update_movie_tmdb_id(
        &self,
        id: &MovieID,
        tmdb_id: u64,
    ) -> Result<()>;
    async fn update_series_tmdb_id(
        &self,
        id: &SeriesID,
        tmdb_id: u64,
    ) -> Result<()>;

    /// Remove orphan series/seasons that no longer have any episode references.
    ///
    /// This is useful when callers perform targeted media file deletions (e.g.
    /// demo pruning) without running a full rescan that would otherwise repair
    /// the catalog hierarchy.
    async fn cleanup_orphan_tv_references(
        &self,
        library_id: LibraryId,
    ) -> Result<TvReferenceOrphanCleanup>;
}
