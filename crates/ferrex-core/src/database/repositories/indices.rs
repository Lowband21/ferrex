pub mod catalog;
pub mod home_rows;
use async_trait::async_trait;
use chrono::{Duration, Utc};
use sqlx::{PgConnection, PgPool, Postgres, pool::PoolConnection};
use std::ops::{Deref, DerefMut};
use thiserror::Error;
use uuid::Uuid;

use crate::{
    api::types::{
        RATING_DECIMAL_SCALE, RatingValue,
        catalog_indices::{AllLibraryIndexStamp, CATALOG_INDEX_PREPARING},
        filters::FilterIndicesRequest,
    },
    database::repository_ports::indices::IndicesRepository,
    domain::watch::WatchStatusFilter,
    error::{MediaError, Result},
    query::types::{MediaTypeFilter, SortBy, SortOrder},
    types::ids::LibraryId,
};

#[derive(Clone, Debug)]
pub struct PostgresIndicesRepository {
    pool: PgPool,
}

/// An interrupted query/transaction must never return an active socket to the
/// pool. Only a confirmed COMMIT or ROLLBACK permits normal pool return.
struct CatalogReadConnection(Option<PoolConnection<Postgres>>);

impl Deref for CatalogReadConnection {
    type Target = PgConnection;

    fn deref(&self) -> &Self::Target {
        self.0.as_deref().expect("owned catalog read connection")
    }
}

impl DerefMut for CatalogReadConnection {
    fn deref_mut(&mut self) -> &mut Self::Target {
        self.0
            .as_deref_mut()
            .expect("owned catalog read connection")
    }
}

impl Drop for CatalogReadConnection {
    fn drop(&mut self) {
        if let Some(connection) = self.0.take() {
            drop(connection.detach());
        }
    }
}

/// How a catalog read transaction ends.
#[derive(Clone, Copy)]
enum Finish {
    Commit,
    Rollback,
}

impl CatalogReadConnection {
    async fn finish(mut self, finish: Finish) -> Result<()> {
        match finish {
            Finish::Commit => {
                sqlx::query!("COMMIT").execute(&mut *self).await?
            }
            Finish::Rollback => {
                sqlx::query!("ROLLBACK").execute(&mut *self).await?
            }
        };
        // The transaction has ended and its ReadyForQuery was consumed.
        drop(self.0.take());
        Ok(())
    }

    async fn statement_budget(
        &mut self,
        deadline: tokio::time::Instant,
    ) -> Result<()> {
        let remaining = deadline
            .saturating_duration_since(tokio::time::Instant::now())
            .as_millis()
            .clamp(1, 5_000);
        sqlx::query!(
            "SELECT set_config('statement_timeout', $1, true)",
            format!("{remaining}ms")
        )
        .fetch_one(&mut **self)
        .await?;
        Ok(())
    }
}

/// Admission alone may retry Preparing, within the original request deadline.
/// Every failed attempt ends before waiting; successful fences stay held through
/// the existing query, encoding, final verification and commit.
async fn admit_catalog_read(
    pool: &PgPool,
    corpus: &crate::domain::content_access::AuthorizedCorpus,
    scope: &[Uuid],
    admission_deadline: tokio::time::Instant,
    timeout_code: &'static str,
) -> Result<(CatalogReadConnection, AllLibraryIndexStamp)> {
    let mut observed_preparing = false;
    let mut retries = 0u32;
    loop {
        let exhausted = MediaError::Conflict(
            if observed_preparing {
                CATALOG_INDEX_PREPARING
            } else {
                timeout_code
            }
            .into(),
        );
        if tokio::time::Instant::now() >= admission_deadline {
            return Err(exhausted);
        }
        let attempt = async {
            let mut connection =
                CatalogReadConnection(Some(pool.acquire().await?));
            sqlx::query!("BEGIN").execute(&mut *connection).await?;
            sqlx::query!("SET TRANSACTION ISOLATION LEVEL READ COMMITTED")
                .execute(&mut *connection)
                .await?;
            // Bound server-side lock waits even if this future is canceled.
            connection.statement_budget(admission_deadline).await?;
            let prepared = async {
                catalog::lock_authority_on(&mut connection, corpus).await?;
                connection.statement_budget(admission_deadline).await?;
                let sequence =
                    catalog::prepare_catalog_on(&mut connection, corpus, scope)
                        .await?;
                connection.statement_budget(admission_deadline).await?;
                catalog::prepare_watch_on(&mut connection, corpus, sequence)
                    .await
            }
            .await;
            match prepared {
                Ok(stamp) => Ok((connection, stamp)),
                Err(error) => {
                    connection.finish(Finish::Rollback).await?;
                    Err(error)
                }
            }
        };
        match tokio::time::timeout_at(admission_deadline, attempt).await {
            Ok(Ok(admitted)) => {
                if tokio::time::Instant::now() >= admission_deadline {
                    return Err(exhausted);
                }
                return Ok(admitted);
            }
            Ok(Err(MediaError::Conflict(code)))
                if code == CATALOG_INDEX_PREPARING =>
            {
                observed_preparing = true;
            }
            Ok(Err(MediaError::Database(sqlx::Error::Database(db))))
                if db.code().as_deref() == Some("57014") =>
            {
                return Err(exhausted);
            }
            Ok(Err(error)) => return Err(error),
            Err(_) => return Err(exhausted),
        }
        let now = tokio::time::Instant::now();
        if now >= admission_deadline {
            return Err(MediaError::Conflict(CATALOG_INDEX_PREPARING.into()));
        }
        tokio::time::sleep_until(
            (now + preparing_retry_delay(retries)).min(admission_deadline),
        )
        .await;
        retries = retries.saturating_add(1);
    }
}

/// Wait before the next fenced attempt while the catalog is Preparing: 5, 10
/// then 20 ms (the cap), each stretched by up to 25% of jitter so concurrent
/// requests do not retry in lockstep. The first attempt is never delayed and
/// the caller still clamps every wait to the remaining admission deadline.
fn preparing_retry_delay(retries: u32) -> std::time::Duration {
    let base_us = 5_000u64 << retries.min(2);
    std::time::Duration::from_micros(
        base_us + rand::random_range(0..=base_us / 4),
    )
}

#[derive(Debug)]
struct MovieIndexRow {
    idx: i32,
}

#[derive(Debug, Clone, Copy)]
enum MoviePositionSort {
    TitleAsc = 0,
    TitleDesc = 1,
    DateAddedAsc = 2,
    DateAddedDesc = 3,
    CreatedAtAsc = 4,
    CreatedAtDesc = 5,
    ReleaseDateAsc = 6,
    ReleaseDateDesc = 7,
    RatingAsc = 8,
    RatingDesc = 9,
    RuntimeAsc = 10,
    RuntimeDesc = 11,
    PopularityAsc = 12,
    PopularityDesc = 13,
    BitrateAsc = 14,
    BitrateDesc = 15,
    FileSizeAsc = 16,
    FileSizeDesc = 17,
    ContentRatingAsc = 18,
    ContentRatingDesc = 19,
    ResolutionAsc = 20,
    ResolutionDesc = 21,
}

impl MoviePositionSort {
    fn from_sort(sort: SortBy, order: SortOrder) -> Self {
        match (sort, order) {
            (SortBy::Title, SortOrder::Ascending) => Self::TitleAsc,
            (SortBy::Title, SortOrder::Descending) => Self::TitleDesc,
            (SortBy::DateAdded, SortOrder::Ascending) => Self::DateAddedAsc,
            (SortBy::DateAdded, SortOrder::Descending) => Self::DateAddedDesc,
            (SortBy::CreatedAt, SortOrder::Ascending) => Self::CreatedAtAsc,
            (SortBy::CreatedAt, SortOrder::Descending) => Self::CreatedAtDesc,
            (SortBy::ReleaseDate, SortOrder::Ascending) => Self::ReleaseDateAsc,
            (SortBy::ReleaseDate, SortOrder::Descending) => {
                Self::ReleaseDateDesc
            }
            (SortBy::Rating, SortOrder::Ascending) => Self::RatingAsc,
            (SortBy::Rating, SortOrder::Descending) => Self::RatingDesc,
            (SortBy::Runtime, SortOrder::Ascending) => Self::RuntimeAsc,
            (SortBy::Runtime, SortOrder::Descending) => Self::RuntimeDesc,
            (SortBy::Popularity, SortOrder::Ascending) => Self::PopularityAsc,
            (SortBy::Popularity, SortOrder::Descending) => Self::PopularityDesc,
            (SortBy::Bitrate, SortOrder::Ascending) => Self::BitrateAsc,
            (SortBy::Bitrate, SortOrder::Descending) => Self::BitrateDesc,
            (SortBy::FileSize, SortOrder::Ascending) => Self::FileSizeAsc,
            (SortBy::FileSize, SortOrder::Descending) => Self::FileSizeDesc,
            (SortBy::ContentRating, SortOrder::Ascending) => {
                Self::ContentRatingAsc
            }
            (SortBy::ContentRating, SortOrder::Descending) => {
                Self::ContentRatingDesc
            }
            (SortBy::Resolution, SortOrder::Ascending) => Self::ResolutionAsc,
            (SortBy::Resolution, SortOrder::Descending) => Self::ResolutionDesc,
            _ => Self::TitleAsc,
        }
    }

    fn as_i16(self) -> i16 {
        self as i16
    }
}

#[derive(Debug, Clone, Copy)]
enum FilteredMovieSort {
    Position(MoviePositionSort),
    WatchProgressAsc,
    WatchProgressDesc,
    LastWatchedAsc,
    LastWatchedDesc,
}

impl FilteredMovieSort {
    fn from_sort(sort: SortBy, order: SortOrder) -> Self {
        match (sort, order) {
            (SortBy::WatchProgress, SortOrder::Ascending) => {
                Self::WatchProgressAsc
            }
            (SortBy::WatchProgress, SortOrder::Descending) => {
                Self::WatchProgressDesc
            }
            (SortBy::LastWatched, SortOrder::Ascending) => Self::LastWatchedAsc,
            (SortBy::LastWatched, SortOrder::Descending) => {
                Self::LastWatchedDesc
            }
            (sort, order) => {
                Self::Position(MoviePositionSort::from_sort(sort, order))
            }
        }
    }

    fn as_i16(self) -> i16 {
        match self {
            Self::Position(sort) => sort.as_i16(),
            Self::WatchProgressAsc => 22,
            Self::WatchProgressDesc => 23,
            Self::LastWatchedAsc => 24,
            Self::LastWatchedDesc => 25,
        }
    }
}

#[derive(Debug, Clone, Copy)]
enum WatchFilterKey {
    None = 0,
    InProgress = 1,
    Completed = 2,
    Unwatched = 3,
    RecentlyWatched = 4,
}

impl WatchFilterKey {
    fn as_i16(self) -> i16 {
        self as i16
    }
}

#[derive(Debug)]
struct FilteredMovieIndexParams<'a> {
    library_id: Uuid,
    genres: &'a [String],
    year_min: Option<i32>,
    year_max: Option<i32>,
    rating_min: Option<f32>,
    rating_max: Option<f32>,
    resolution_min: Option<i32>,
    resolution_max: Option<i32>,
    search_like: Option<String>,
    user_id: Option<Uuid>,
    watch_filter: WatchFilterKey,
    recent_epoch: Option<i64>,
    sort_key: i16,
}

impl<'a> FilteredMovieIndexParams<'a> {
    fn new(
        library_id: Uuid,
        spec: &'a FilterIndicesRequest,
        user_id: Option<Uuid>,
    ) -> std::result::Result<Self, FilterQueryError> {
        if let Some(media_type) = spec.media_type
            && media_type != MediaTypeFilter::Movie
        {
            return Err(FilterQueryError::UnsupportedMediaType(media_type));
        }

        let sort = spec.sort.unwrap_or(SortBy::Title);
        let order = spec.order.unwrap_or(SortOrder::Ascending);
        let filtered_sort = FilteredMovieSort::from_sort(sort, order);

        let needs_user =
            matches!(sort, SortBy::WatchProgress | SortBy::LastWatched)
                || spec.watch_status.is_some();
        if needs_user && user_id.is_none() {
            return Err(FilterQueryError::MissingUserContext(
                "watch-status filters and sorts",
            ));
        }

        let (watch_filter, recent_epoch) = match spec.watch_status.as_ref() {
            Some(WatchStatusFilter::InProgress) => {
                (WatchFilterKey::InProgress, None)
            }
            Some(WatchStatusFilter::Completed) => {
                (WatchFilterKey::Completed, None)
            }
            Some(WatchStatusFilter::Unwatched) => {
                (WatchFilterKey::Unwatched, None)
            }
            Some(WatchStatusFilter::RecentlyWatched { days }) => {
                let days = (*days).max(1) as i64;
                let threshold = Utc::now() - Duration::days(days);
                (WatchFilterKey::RecentlyWatched, Some(threshold.timestamp()))
            }
            None => (WatchFilterKey::None, None),
        };

        Ok(Self {
            library_id,
            genres: &spec.genres,
            year_min: spec.year_range.map(|range| range.min as i32),
            year_max: spec.year_range.map(|range| range.max as i32),
            rating_min: spec.rating_range.map(|range| rating_bound(range.min)),
            rating_max: spec.rating_range.map(|range| rating_bound(range.max)),
            resolution_min: spec.resolution_range.map(|range| range.min as i32),
            resolution_max: spec.resolution_range.map(|range| range.max as i32),
            search_like: spec
                .search
                .as_ref()
                .map(|search| format!("%{search}%")),
            user_id,
            watch_filter,
            recent_epoch,
            sort_key: filtered_sort.as_i16(),
        })
    }
}

impl PostgresIndicesRepository {
    pub fn new(pool: PgPool) -> Self {
        Self { pool }
    }

    fn pool(&self) -> &PgPool {
        &self.pool
    }
}

#[async_trait]
impl IndicesRepository for PostgresIndicesRepository {
    async fn prepare_media_cards_authorized(
        &self,
        corpus: &crate::domain::content_access::AuthorizedCorpus,
        request: crate::api::types::media_cards::ResolveMediaCardsRequest,
    ) -> Result<Vec<u8>> {
        let started = tokio::time::Instant::now();
        let deadline = started
            + std::time::Duration::from_secs(
                crate::api::types::media_cards::MEDIA_CARDS_DEADLINE_SECONDS,
            );
        tokio::time::timeout_at(deadline, async {
            catalog::validate_card_request(&request)?;
            let libraries = corpus
                .library_ids()
                .iter()
                .map(|id| id.0)
                .collect::<Vec<_>>();
            let (mut tx, stamp) = admit_catalog_read(
                &self.pool,
                corpus,
                &libraries,
                (started + std::time::Duration::from_millis(500)).min(deadline),
                "media_card_timeout",
            )
            .await?;
            tx.statement_budget(deadline).await?;
            let response =
                catalog::cards_prepared_on(&mut tx, request, &libraries, stamp)
                    .await?;
            let stamp = response.stamp.clone();
            let bytes = catalog::encode_cards(response)?;
            catalog::verify_stamp_on(&mut tx, corpus, &stamp).await?;
            if tokio::time::Instant::now() >= deadline {
                return Err(MediaError::Conflict("media_card_timeout".into()));
            }
            tx.finish(Finish::Commit).await?;
            Ok(bytes)
        })
        .await
        .map_err(|_| MediaError::Conflict("media_card_timeout".into()))?
    }

    async fn prepare_all_indices_authorized(
        &self,
        corpus: &crate::domain::content_access::AuthorizedCorpus,
        request: crate::api::types::catalog_indices::AllLibraryIndicesRequest,
    ) -> Result<Vec<u8>> {
        self.prepare_browse_page_authorized(corpus, request, 0)
            .await
    }

    async fn prepare_browse_page_authorized(
        &self,
        corpus: &crate::domain::content_access::AuthorizedCorpus,
        request: crate::api::types::catalog_indices::AllLibraryIndicesRequest,
        first_cards: usize,
    ) -> Result<Vec<u8>> {
        let started = tokio::time::Instant::now();
        let deadline = started + std::time::Duration::from_secs(6);
        tokio::time::timeout_at(deadline, async {
            let query = catalog::normalize_all_request(corpus, &request)?;
            let (mut tx, stamp) = admit_catalog_read(
                &self.pool,
                corpus,
                &query.filters.library_ids,
                (started + std::time::Duration::from_millis(500)).min(deadline),
                "catalog_index_timeout",
            )
            .await?;
            tx.statement_budget(deadline).await?;
            let scope = query.filters.library_ids.clone();
            let response = catalog::all_prepared_on(
                &mut tx, corpus, request, query, stamp,
            )
            .await?;
            let stamp = response.stamp.clone();
            let bytes =
                catalog::index_page(&mut tx, &scope, response, first_cards)
                    .await?;
            catalog::verify_stamp_on(&mut tx, corpus, &stamp).await?;
            if tokio::time::Instant::now() >= deadline {
                return Err(MediaError::Conflict(
                    "catalog_index_timeout".into(),
                ));
            }
            tx.finish(Finish::Commit).await?;
            Ok(bytes)
        })
        .await
        .map_err(|_| MediaError::Conflict("catalog_index_timeout".into()))?
    }

    async fn fetch_filtered_indices_authorized(
        &self,
        corpus: &crate::domain::content_access::AuthorizedCorpus,
        library_id: LibraryId,
        kind: MediaTypeFilter,
        spec: &FilterIndicesRequest,
    ) -> Result<Vec<u32>> {
        use crate::database::repositories::query::PostgresQueryRepository;
        use crate::query::expression::filter_indices_query;
        if !corpus.permits_library(library_id) {
            return Ok(Vec::new());
        }
        if !matches!(kind, MediaTypeFilter::Movie | MediaTypeFilter::Series) {
            return Err(MediaError::InvalidMedia(
                "Library filtering supports movies and series".into(),
            ));
        }
        let base=sqlx::query!(r#"
          SELECT id AS "id!",kind AS "kind!",(ROW_NUMBER() OVER (PARTITION BY kind ORDER BY LOWER(title),id)-1)::bigint AS "position!" FROM (
            SELECT mr.id,'movie'::text kind,mr.title FROM movie_references mr JOIN media_files mf ON mf.id=mr.file_id AND mf.library_id=mr.library_id WHERE mr.library_id=$1 AND mf.is_available
            UNION ALL
            SELECT s.id,'series',s.title FROM series s WHERE s.library_id=$1
          ) canonical
        "#,library_id.0).fetch_all(&self.pool).await?;
        let kind_name = if kind == MediaTypeFilter::Movie {
            "movie"
        } else {
            "series"
        };
        let positions: std::collections::HashMap<_, _> = base
            .into_iter()
            .filter(|row| row.kind == kind_name)
            .map(|row| (row.id, row.position as u32))
            .collect();
        // Translate catalog-owned classifications and series video maxima
        // to the legacy archive positions.
        if !spec.content_ratings.is_empty()
            || spec.sort == Some(SortBy::ContentRating)
            || (kind == MediaTypeFilter::Series
                && matches!(
                    spec.sort,
                    Some(SortBy::Bitrate | SortBy::Resolution)
                ))
        {
            if spec.media_type.is_some_and(|requested| requested != kind) {
                return Err(MediaError::InvalidMedia(
                    "Requested media type does not match this library".into(),
                ));
            }
            let mut query = catalog::normalize(spec, corpus, Some(library_id))?;
            query.filters.media_type = Some(kind);
            let (mut tx, stamp) = admit_catalog_read(
                &self.pool,
                corpus,
                &query.filters.library_ids,
                tokio::time::Instant::now()
                    + std::time::Duration::from_millis(500),
                "catalog_index_timeout",
            )
            .await?;
            let entries = catalog::entries_on(&mut tx, corpus, &query).await?;
            catalog::verify_stamp_on(&mut tx, corpus, &stamp).await?;
            tx.finish(Finish::Commit).await?;
            return Ok(entries
                .iter()
                .filter_map(|e| positions.get(e.media_id.as_uuid()).copied())
                .collect());
        }
        let mut query = filter_indices_query(spec, library_id, kind)
            .map_err(|e| MediaError::InvalidMedia(e.to_string()))?;
        // Movie ordering continues to use its complete existing sort surface.
        // Filtering itself is exclusively the shared typed expression engine.
        let legacy_sort = kind == MediaTypeFilter::Movie
            && !matches!(
                query.sort.primary,
                SortBy::Title
                    | SortBy::DateAdded
                    | SortBy::CreatedAt
                    | SortBy::ReleaseDate
                    | SortBy::Rating
                    | SortBy::Runtime
                    | SortBy::Resolution
            );
        if legacy_sort {
            query.sort = Default::default();
        }
        let matches = PostgresQueryRepository::new(self.pool.clone())
            .query_expression_authorized(&query, corpus)
            .await?;
        let matched: Vec<_> = matches
            .iter()
            .filter_map(|m| positions.get(m.id.as_uuid()).copied())
            .collect();
        if !legacy_sort {
            return Ok(matched);
        }
        let clear = FilterIndicesRequest {
            media_type: Some(MediaTypeFilter::Movie),
            content_ratings: Vec::new(),
            genres: Vec::new(),
            year_range: None,
            rating_range: None,
            resolution_range: None,
            watch_status: None,
            search: None,
            sort: spec.sort,
            order: spec.order,
        };
        let sorted = self
            .fetch_filtered_movie_indices(
                library_id,
                &clear,
                Some(corpus.account_id()),
            )
            .await?;
        let allowed: std::collections::HashSet<_> =
            matched.iter().copied().collect();
        let result: Vec<_> =
            sorted.into_iter().filter(|i| allowed.contains(i)).collect();
        if result.len() != matched.len() {
            return Err(MediaError::Conflict("Library sort index changed; refresh the library before filtering".into()));
        }
        Ok(result)
    }

    async fn rebuild_movie_sort_positions(
        &self,
        library_id: LibraryId,
    ) -> Result<()> {
        sqlx::query!(
            "SELECT rebuild_movie_sort_positions($1)",
            library_id.as_uuid()
        )
        .execute(self.pool())
        .await
        .map_err(|err| {
            MediaError::Internal(format!(
                "Failed to rebuild movie_sort_positions for library {}: {}",
                library_id, err
            ))
        })?;
        Ok(())
    }

    async fn fetch_sorted_movie_indices(
        &self,
        library_id: LibraryId,
        sort: SortBy,
        order: SortOrder,
        offset: Option<usize>,
        limit: Option<usize>,
    ) -> Result<Vec<u32>> {
        let library_uuid = library_id.as_uuid();
        let offset = offset.map(|value| value as i64);
        let limit = limit.map(|value| value as i64);
        let sort_key = MoviePositionSort::from_sort(sort, order).as_i16();

        let rows = sqlx::query_as!(
            MovieIndexRow,
            r#"
            WITH available_movie_positions AS (
                SELECT msp.*,
                       CASE WHEN $4::int2 IN (14,15,20,21) THEN mf.technical_metadata END AS video,
                       (ROW_NUMBER() OVER (
                           PARTITION BY msp.library_id
                           ORDER BY msp.title_pos, msp.movie_id
                       ) - 1)::INT4 AS compact_title_idx
                  FROM movie_sort_positions msp
                  JOIN movie_references mr
                    ON mr.id = msp.movie_id
                   AND mr.library_id = msp.library_id
                  JOIN ferrex.browse_video_files mf
                    ON mf.id = mr.file_id
                   AND mf.library_id = mr.library_id
                 WHERE mf.is_available = TRUE
                   AND msp.library_id = $1
            )
            SELECT msp.compact_title_idx AS "idx!"
              FROM available_movie_positions msp
              LEFT JOIN movie_metadata mm
                ON mm.movie_id = msp.movie_id
               AND mm.library_id = msp.library_id
             ORDER BY CASE WHEN COALESCE(mm.poster_path, '') = '' THEN 1 ELSE 0 END,
               CASE WHEN $4::int2 = 0 THEN msp.title_pos END ASC,
               CASE WHEN $4::int2 = 1 THEN msp.title_pos_desc END ASC,
               CASE WHEN $4::int2 = 2 THEN msp.date_added_pos END ASC,
               CASE WHEN $4::int2 = 3 THEN msp.date_added_pos_desc END ASC,
               CASE WHEN $4::int2 = 4 THEN msp.created_at_pos END ASC,
               CASE WHEN $4::int2 = 5 THEN msp.created_at_pos_desc END ASC,
               CASE WHEN $4::int2 = 6 THEN msp.release_date_pos END ASC,
               CASE WHEN $4::int2 = 7 THEN msp.release_date_pos_desc END ASC,
               CASE WHEN $4::int2 = 8 THEN msp.rating_pos END ASC,
               CASE WHEN $4::int2 = 9 THEN msp.rating_pos_desc END ASC,
               CASE WHEN $4::int2 = 10 THEN msp.runtime_pos END ASC,
               CASE WHEN $4::int2 = 11 THEN msp.runtime_pos_desc END ASC,
               CASE WHEN $4::int2 = 12 THEN msp.popularity_pos END ASC,
               CASE WHEN $4::int2 = 13 THEN msp.popularity_pos_desc END ASC,
               CASE WHEN $4::int2 = 14 THEN (msp.video->>'bitrate')::bigint END ASC NULLS LAST,
               CASE WHEN $4::int2 = 15 THEN (msp.video->>'bitrate')::bigint END DESC NULLS LAST,
               CASE WHEN $4::int2 = 16 THEN msp.file_size_pos END ASC,
               CASE WHEN $4::int2 = 17 THEN msp.file_size_pos_desc END ASC,
               CASE WHEN $4::int2 = 18 THEN msp.content_rating_pos END ASC,
               CASE WHEN $4::int2 = 19 THEN msp.content_rating_pos_desc END ASC,
               CASE WHEN $4::int2 = 20 THEN (msp.video->>'height')::integer END ASC NULLS LAST,
               CASE WHEN $4::int2 = 21 THEN (msp.video->>'height')::integer END DESC NULLS LAST,
               msp.title_pos ASC
             OFFSET $2::bigint
             LIMIT $3::bigint
            "#,
            library_uuid,
            offset,
            limit,
            sort_key
        )
        .fetch_all(self.pool())
        .await
        .map_err(|err| {
            MediaError::Internal(format!(
                "Failed to fetch sorted indices for library {}: {}",
                library_id, err
            ))
        })?;

        Ok(rows_to_indices(rows))
    }

    async fn fetch_filtered_movie_indices(
        &self,
        library_id: LibraryId,
        spec: &FilterIndicesRequest,
        user_id: Option<Uuid>,
    ) -> Result<Vec<u32>> {
        let params =
            FilteredMovieIndexParams::new(library_id.to_uuid(), spec, user_id)
                .map_err(|err| MediaError::InvalidMedia(err.to_string()))?;

        let rows = sqlx::query_as!(
            MovieIndexRow,
            r#"
            WITH available_movie_positions AS (
                SELECT msp.movie_id,
                       msp.library_id,
                       (ROW_NUMBER() OVER (
                           PARTITION BY msp.library_id
                           ORDER BY msp.title_pos, msp.movie_id
                       ) - 1)::INT4 AS compact_title_idx
                  FROM movie_sort_positions msp
                  JOIN movie_references base_mr
                    ON base_mr.id = msp.movie_id
                   AND base_mr.library_id = msp.library_id
                  JOIN media_files base_mf
                    ON base_mf.id = base_mr.file_id
                   AND base_mf.library_id = base_mr.library_id
                 WHERE base_mf.is_available = TRUE
                   AND msp.library_id = $1
            )
            SELECT amp.compact_title_idx AS "idx!"
              FROM movie_references mr
              JOIN ferrex.browse_video_files mf
                ON mr.file_id = mf.id
               AND mf.library_id = mr.library_id
              LEFT JOIN movie_metadata mm
                ON mr.id = mm.movie_id
               AND mm.library_id = mr.library_id
              JOIN movie_sort_positions msp
                ON msp.movie_id = mr.id
               AND msp.library_id = mr.library_id
              JOIN available_movie_positions amp
                ON amp.movie_id = mr.id
               AND amp.library_id = mr.library_id
              LEFT JOIN user_watch_progress uwp
                ON uwp.media_uuid = mr.id
               AND uwp.media_type = 0
               AND uwp.user_id = $10
               AND ferrex.watch_source_current(uwp.ending_file_id,uwp.ending_source_revision)
              LEFT JOIN user_completed_media ucm
                ON ucm.media_uuid = mr.id
               AND ucm.media_type = 0
               AND ucm.user_id = $10
              LEFT JOIN catalog_index_watch_sequence ctx ON ctx.account_id=$10
              LEFT JOIN user_global_watch_state global_watch
                ON global_watch.owner_id=$10
               AND global_watch.canonical_media_key=ferrex.film_watch_key(mr.tmdb_id,mr.local_watch_id)
             WHERE mf.is_available = TRUE
               AND mr.library_id = $1
               AND msp.library_id = $1
               AND (cardinality($2::text[]) = 0 OR EXISTS (
                    SELECT 1
                      FROM movie_genres mg
                     WHERE mg.movie_id = mr.id
                       AND mg.name = ANY($2)
               ))
               AND ($3::int4 IS NULL OR (
                    mm.release_date IS NOT NULL
                    AND EXTRACT(YEAR FROM mm.release_date)::INT BETWEEN $3 AND $4
               ))
               AND ($5::real IS NULL OR mm.vote_average BETWEEN $5 AND $6)
               AND ($7::int4 IS NULL OR ((mf.technical_metadata->>'height')::INTEGER) BETWEEN $7 AND $8)
               AND ($9::text IS NULL OR (mr.title ILIKE $9 OR mm.overview ILIKE $9))
               AND (
                    $11::int2 = 0
                    OR ($11::int2 = 1 AND uwp.media_uuid IS NOT NULL)
                    OR ($11::int2 = 2 AND CASE WHEN ctx.global_watch_ready THEN coalesce(global_watch.is_watched,false) ELSE ucm.media_uuid IS NOT NULL END)
                    OR ($11::int2 = 3 AND uwp.media_uuid IS NULL AND CASE WHEN ctx.global_watch_ready THEN NOT coalesce(global_watch.is_watched,false) ELSE ucm.media_uuid IS NULL END)
                    OR ($11::int2 = 4 AND (CASE WHEN ctx.global_watch_ready THEN global_watch.last_completed_at ELSE GREATEST(COALESCE(uwp.last_watched, 0), COALESCE(ucm.completed_at, 0)) END)/1000 >= $12)
               )
             ORDER BY CASE WHEN COALESCE(mm.poster_path, '') = '' THEN 1 ELSE 0 END,
               CASE WHEN $13::int2 = 0 THEN msp.title_pos END ASC,
               CASE WHEN $13::int2 = 1 THEN msp.title_pos_desc END ASC,
               CASE WHEN $13::int2 = 2 THEN msp.date_added_pos END ASC,
               CASE WHEN $13::int2 = 3 THEN msp.date_added_pos_desc END ASC,
               CASE WHEN $13::int2 = 4 THEN msp.created_at_pos END ASC,
               CASE WHEN $13::int2 = 5 THEN msp.created_at_pos_desc END ASC,
               CASE WHEN $13::int2 = 6 THEN msp.release_date_pos END ASC,
               CASE WHEN $13::int2 = 7 THEN msp.release_date_pos_desc END ASC,
               CASE WHEN $13::int2 = 8 THEN msp.rating_pos END ASC,
               CASE WHEN $13::int2 = 9 THEN msp.rating_pos_desc END ASC,
               CASE WHEN $13::int2 = 10 THEN msp.runtime_pos END ASC,
               CASE WHEN $13::int2 = 11 THEN msp.runtime_pos_desc END ASC,
               CASE WHEN $13::int2 = 12 THEN msp.popularity_pos END ASC,
               CASE WHEN $13::int2 = 13 THEN msp.popularity_pos_desc END ASC,
               CASE WHEN $13::int2 = 14 THEN (mf.technical_metadata->>'bitrate')::bigint END ASC NULLS LAST,
               CASE WHEN $13::int2 = 15 THEN (mf.technical_metadata->>'bitrate')::bigint END DESC NULLS LAST,
               CASE WHEN $13::int2 = 16 THEN msp.file_size_pos END ASC,
               CASE WHEN $13::int2 = 17 THEN msp.file_size_pos_desc END ASC,
               CASE WHEN $13::int2 = 18 THEN msp.content_rating_pos END ASC,
               CASE WHEN $13::int2 = 19 THEN msp.content_rating_pos_desc END ASC,
               CASE WHEN $13::int2 = 20 THEN (mf.technical_metadata->>'height')::integer END ASC NULLS LAST,
               CASE WHEN $13::int2 = 21 THEN (mf.technical_metadata->>'height')::integer END DESC NULLS LAST,
               CASE WHEN $13::int2 = 22 THEN CASE WHEN uwp.duration > 0 THEN (uwp.position::FLOAT8 / NULLIF(uwp.duration::FLOAT8, 0)) ELSE NULL END END ASC NULLS LAST,
               CASE WHEN $13::int2 = 23 THEN CASE WHEN uwp.duration > 0 THEN (uwp.position::FLOAT8 / NULLIF(uwp.duration::FLOAT8, 0)) ELSE NULL END END DESC NULLS LAST,
               CASE WHEN $13::int2 = 24 THEN (CASE WHEN ctx.global_watch_ready THEN global_watch.last_completed_at ELSE GREATEST(COALESCE(uwp.last_watched, 0), COALESCE(ucm.completed_at, 0)) END) END ASC NULLS LAST,
               CASE WHEN $13::int2 = 25 THEN (CASE WHEN ctx.global_watch_ready THEN global_watch.last_completed_at ELSE GREATEST(COALESCE(uwp.last_watched, 0), COALESCE(ucm.completed_at, 0)) END) END DESC NULLS LAST,
               msp.title_pos ASC
            "#,
            params.library_id,
            params.genres,
            params.year_min,
            params.year_max,
            params.rating_min,
            params.rating_max,
            params.resolution_min,
            params.resolution_max,
            params.search_like.as_deref(),
            params.user_id,
            params.watch_filter.as_i16(),
            params.recent_epoch,
            params.sort_key
        )
        .fetch_all(self.pool())
        .await
        .map_err(|err| {
            MediaError::Internal(format!(
                "Failed to fetch filtered indices for library {}: {}",
                library_id, err
            ))
        })?;

        Ok(rows_to_indices(rows))
    }
}

#[derive(Debug, Error)]
enum FilterQueryError {
    #[error("user context required for {0}")]
    MissingUserContext(&'static str),
    #[error("unsupported media type {0:?} for filtered indices")]
    UnsupportedMediaType(MediaTypeFilter),
}

fn rows_to_indices(rows: Vec<MovieIndexRow>) -> Vec<u32> {
    rows.into_iter()
        .filter_map(|row| (row.idx >= 0).then_some(row.idx as u32))
        .collect()
}

fn rating_bound(value: RatingValue) -> f32 {
    value as f32 / 10f32.powi(RATING_DECIMAL_SCALE as i32)
}

#[cfg(test)]
mod preparing_retry_tests {
    use super::preparing_retry_delay;
    use std::time::Duration;

    #[test]
    fn preparing_retries_back_off_to_a_capped_jittered_delay() {
        for _ in 0..200 {
            for (retries, base) in [(0, 5), (1, 10), (2, 20), (3, 20), (50, 20)]
            {
                let delay = preparing_retry_delay(retries);
                assert!(
                    delay >= Duration::from_millis(base)
                        && delay <= Duration::from_micros(base * 1250),
                    "retry {retries}: {delay:?}"
                );
            }
        }
    }
}
