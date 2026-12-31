use std::{
    collections::{HashMap, HashSet},
    fmt,
};

use chrono::{DateTime, Utc};
use ferrex_model::MediaID;
use sqlx::{PgPool, Postgres, Transaction};
use uuid::Uuid;

use crate::database::repositories::{match_verdicts::Was, retitled};
use crate::database::repository_ports::media_references::{
    ANOTHER_LIBRARY_HAS_IT, FoundSeries, IS_A_TRAILER,
};
use crate::database::repository_ports::tmdb_metadata_batch_bulk::load_movie_details_for_batch;
use crate::database::repository_ports::tmdb_metadata_bulk::{
    load_episode_details_bulk, load_movie_details_bulk,
    load_season_details_bulk, load_series_details_bulk,
};
use crate::{
    error::{MediaError, Result},
    traits::prelude::MediaIDLike,
    types::{
        VideoMediaType,
        details::{
            AlternativeTitle, CastMember, CollectionInfo, ContentRating,
            CrewMember, EnhancedMovieDetails, EnhancedSeriesDetails,
            EpisodeDetails, EpisodeGroupMembership, ExternalIds, GenreInfo,
            Keyword, NetworkInfo, PersonExternalIds, ProductionCompany,
            ProductionCountry, RelatedMediaRef, ReleaseDateEntry,
            ReleaseDatesByCountry, SeasonDetails, SpokenLanguage, Translation,
            Video,
        },
        files::{MediaFile, MediaFileMetadata},
        ids::{
            EpisodeID, LibraryId, MovieBatchId, MovieID, SeasonID, SeriesID,
        },
        image::MediaImages,
        media::{EpisodeReference, MovieReference, SeasonReference, Series},
        numbers::{EpisodeNumber, SeasonNumber},
        titles::{MovieTitle, SeriesTitle},
        urls::{EpisodeURL, MovieURL, SeasonURL, SeriesURL, UrlLike},
    },
};

/// Primary entrypoint for TMDB metadata persistence.
pub struct TmdbMetadataRepository<'a> {
    pool: &'a PgPool,
}

impl<'a> fmt::Debug for TmdbMetadataRepository<'a> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TmdbMetadataRepository")
            .field("pool_size", &self.pool.size())
            .field("pool_idle", &self.pool.num_idle())
            .finish()
    }
}

#[derive(Debug, sqlx::FromRow)]
pub struct MovieReferenceRow {
    pub id: Uuid,
    pub tmdb_id: Option<i64>,
    pub title: String,
    pub theme_color: Option<String>,
    pub batch_id: i64,
    pub library_id: Uuid,
    pub file_id: Uuid,
    pub file_path: String,
    pub filename: String,
    pub file_size: i64,
    pub file_discovered_at: DateTime<Utc>,
    pub file_created_at: DateTime<Utc>,
    pub technical_metadata: Option<serde_json::Value>,
}

#[derive(Debug, sqlx::FromRow)]
pub struct SeriesReferenceRow {
    pub id: Uuid,
    pub library_id: Uuid,
    pub tmdb_id: Option<i64>,
    pub title: String,
    pub theme_color: Option<String>,
    pub discovered_at: DateTime<Utc>,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, sqlx::FromRow)]
pub struct SeasonReferenceRow {
    pub id: Uuid,
    pub series_id: Uuid,
    pub season_number: i16,
    pub library_id: Uuid,
    pub tmdb_series_id: Option<i64>,
    pub discovered_at: DateTime<Utc>,
    pub created_at: DateTime<Utc>,
    pub theme_color: Option<String>,
}

#[derive(Debug, sqlx::FromRow)]
pub struct EpisodeReferenceRow {
    pub id: Uuid,
    pub episode_number: i16,
    pub season_number: i16,
    pub season_id: Uuid,
    pub series_id: Uuid,
    pub tmdb_series_id: Option<i64>,
    pub episode_discovered_at: Option<DateTime<Utc>>,
    pub episode_created_at: Option<DateTime<Utc>>,
    pub file_id: Uuid,
    pub library_id: Uuid,
    pub file_path: String,
    pub filename: String,
    pub file_size: i64,
    pub file_discovered_at: DateTime<Utc>,
    pub file_created_at: DateTime<Utc>,
    pub technical_metadata: Option<serde_json::Value>,
}

impl EpisodeReferenceRow {
    // A missing source date must not make reads of the same episode depend
    // on which client requested the archive or when the cache was rebuilt.
    fn timestamps(&self) -> (DateTime<Utc>, DateTime<Utc>) {
        let discovered = self
            .episode_discovered_at
            .unwrap_or(self.file_discovered_at);
        (discovered, self.episode_created_at.unwrap_or(discovered))
    }
}

trait MediaFileRow {
    fn file_id(&self) -> Uuid;
    fn library_id(&self) -> Uuid;
    fn file_path(&self) -> &str;
    fn filename(&self) -> &str;
    fn file_size(&self) -> i64;
    fn file_discovered_at(&self) -> DateTime<Utc>;
    fn file_created_at(&self) -> DateTime<Utc>;
    fn technical_metadata(&self) -> Option<&serde_json::Value>;
}

impl MediaFileRow for MovieReferenceRow {
    fn file_id(&self) -> Uuid {
        self.file_id
    }

    fn library_id(&self) -> Uuid {
        self.library_id
    }

    fn file_path(&self) -> &str {
        &self.file_path
    }

    fn filename(&self) -> &str {
        &self.filename
    }

    fn file_size(&self) -> i64 {
        self.file_size
    }

    fn file_discovered_at(&self) -> DateTime<Utc> {
        self.file_discovered_at
    }

    fn file_created_at(&self) -> DateTime<Utc> {
        self.file_created_at
    }

    fn technical_metadata(&self) -> Option<&serde_json::Value> {
        self.technical_metadata.as_ref()
    }
}

impl MediaFileRow for EpisodeReferenceRow {
    fn file_id(&self) -> Uuid {
        self.file_id
    }

    fn library_id(&self) -> Uuid {
        self.library_id
    }

    fn file_path(&self) -> &str {
        &self.file_path
    }

    fn filename(&self) -> &str {
        &self.filename
    }

    fn file_size(&self) -> i64 {
        self.file_size
    }

    fn file_discovered_at(&self) -> DateTime<Utc> {
        self.file_discovered_at
    }

    fn file_created_at(&self) -> DateTime<Utc> {
        self.file_created_at
    }

    fn technical_metadata(&self) -> Option<&serde_json::Value> {
        self.technical_metadata.as_ref()
    }
}

impl<'a> TmdbMetadataRepository<'a> {
    pub fn new(pool: &'a PgPool) -> Self {
        Self { pool }
    }

    pub async fn store_movie_reference(
        &self,
        movie: &MovieReference,
    ) -> Result<MovieID> {
        self.save_movie(movie, true).await
    }

    /// Adds the file of a film that is as this library has it already. What is
    /// known about the film stays, so nobody has to ask for it again.
    pub async fn join_movie_reference(
        &self,
        movie: &MovieReference,
    ) -> Result<MovieID> {
        self.save_movie(movie, false).await
    }

    async fn save_movie(
        &self,
        movie: &MovieReference,
        with_details: bool,
    ) -> Result<MovieID> {
        let mut tx = self.pool.begin().await.map_err(|e| {
            MediaError::Internal(format!(
                "Failed to begin transaction for movie reference {}: {}",
                movie.id, e
            ))
        })?;

        if movie.tmdb_id == 0 {
            let id = store_local_film(&mut tx, movie).await?;
            tx.commit().await?;
            return Ok(id);
        }
        let change = retitled::film::prepare(&mut tx, movie).await?;
        let actual_file_id =
            store_media_file(&mut tx, &movie.file, change.is_some()).await?;
        let chosen = retitled::film::chosen(&mut tx, movie).await?;

        // This may be a newly generated UUID; if a row already exists for
        // `(tmdb_id, library_id)`, Postgres will keep the existing `id`.
        let id =
            retitled::film::id_for(&mut tx, movie, chosen.as_ref()).await?;
        let canonical =
            upsert_tmdb_movie_reference(&mut tx, movie, id, actual_file_id)
                .await?;

        if let Some(change) = change {
            let film = Was {
                id: canonical.id.to_uuid(),
                tmdb_id: movie.tmdb_id,
            };
            change.finish(&mut tx, film, chosen.as_ref()).await?;
        } else {
            // Ensure the `media_files.media_id` matches the canonical movie
            // reference id. This prevents downstream components (indexing,
            // watch state, etc.) from observing a generated media id that
            // wasn't actually inserted due to an `(tmdb_id, library_id)`
            // conflict.
            sqlx::query!(
                r#"
            UPDATE media_files
            SET media_id = $1
            WHERE id = $2
            "#,
                canonical.id.as_uuid(),
                actual_file_id
            )
            .execute(&mut *tx)
            .await
            .map_err(|e| {
                MediaError::Internal(format!(
                    "Failed to align media_files.media_id for movie: {}",
                    e
                ))
            })?;
        }

        if with_details {
            persist_movie_metadata(
                &mut tx,
                canonical.id,
                movie.tmdb_id,
                &movie.details,
                movie.library_id.as_uuid(),
                canonical.batch_id,
            )
            .await?;
        }

        tx.commit().await.map_err(|e| {
            MediaError::Internal(format!(
                "Failed to commit movie transaction: {}",
                e
            ))
        })?;

        Ok(canonical.id)
    }

    pub async fn store_series_reference(
        &self,
        series: &Series,
    ) -> Result<SeriesID> {
        self.save_series(series, false).await
    }

    pub(crate) async fn publish_reviewed_series(
        &self,
        series: &Series,
    ) -> Result<SeriesID> {
        if series.tmdb_id != 0 {
            return Err(retitled::changed());
        }
        self.save_series(series, true).await
    }

    async fn save_series(
        &self,
        series: &Series,
        reviewed: bool,
    ) -> Result<SeriesID> {
        let mut tx = self.pool.begin().await.map_err(|e| {
            MediaError::Internal(format!(
                "Failed to begin transaction for series reference {}: {}",
                series.id, e
            ))
        })?;

        let series_id =
            write_series(&mut tx, series, series.id.to_uuid(), reviewed)
                .await?;

        persist_series_metadata(
            &mut tx,
            series_id.to_uuid(),
            series.tmdb_id,
            &series.details,
        )
        .await?;

        if reviewed && series.tmdb_id == 0 {
            crate::database::repositories::match_verdicts::attachments::reapply(&mut tx,series.library_id.to_uuid(),series_id.to_uuid(),false).await?;
        }
        tx.commit().await.map_err(|e| {
            MediaError::Internal(format!(
                "Failed to commit series transaction: {}",
                e
            ))
        })?;

        Ok(series_id)
    }

    /// Gives the folder of a series the title that somebody chose for it, with
    /// all its seasons and episodes.
    pub async fn retitle_series(
        &self,
        found: &FoundSeries<'_>,
    ) -> Result<SeriesID> {
        let mut tx = self.pool.begin().await?;
        let id = retitled::series::retitle(&mut tx, found).await?;
        tx.commit().await?;
        Ok(id)
    }

    pub async fn store_season_reference(
        &self,
        season: &SeasonReference,
    ) -> Result<SeasonID> {
        let mut tx = self.pool.begin().await.map_err(|e| {
            MediaError::Internal(format!(
                "Failed to begin transaction for season reference {}: {}",
                season.id, e
            ))
        })?;

        let season_id = upsert_season_reference(&mut tx, season).await?;

        persist_season_metadata(
            &mut tx,
            season_id.to_uuid(),
            season.tmdb_series_id,
            &season.details,
        )
        .await?;

        tx.commit().await.map_err(|e| {
            MediaError::Internal(format!(
                "Failed to commit season transaction: {}",
                e
            ))
        })?;

        Ok(season_id)
    }

    pub async fn store_episode_reference(
        &self,
        episode: &EpisodeReference,
    ) -> Result<EpisodeID> {
        let ids = self
            .store_episode_bundle(std::slice::from_ref(episode), None, None)
            .await?;
        Ok(ids[0])
    }

    pub async fn store_episode_bundle(
        &self,
        episodes: &[EpisodeReference],
        source: Option<&serde_json::Value>,
        local_key: Option<&str>,
    ) -> Result<Vec<EpisodeID>> {
        let Some(first) = episodes.first() else {
            return Err(MediaError::InvalidMedia(
                "empty episode bundle".into(),
            ));
        };
        if episodes.iter().any(|episode| {
            episode.library_id != first.library_id
                || episode.tmdb_series_id != first.tmdb_series_id
                || episode.series_id != first.series_id
                || episode.file.path != first.file.path
        }) {
            return Err(MediaError::InvalidMedia(
                "episode bundle must share one file and show".into(),
            ));
        }

        // Consistent canonical ordering also applies to concurrent scans of
        // files with overlapping episode ranges.
        let mut indexes: Vec<usize> = (0..episodes.len()).collect();
        indexes.sort_by_key(|&index| {
            let episode = &episodes[index];
            (
                episode.season_number.value(),
                episode.episode_number.value(),
            )
        });
        let mut tx = self.pool.begin().await?;
        let library = first.library_id.to_uuid();
        let path = first.file.path.to_string_lossy();
        let require_episode_approval = if first.tmdb_series_id == 0 {
            true
        } else if local_key.is_some() {
            sqlx::query_scalar!(r#"SELECT (anime_profile AND
                  coalesce(current_setting('ferrex.catalog_anime',true)='on',false)) AS "review!"
                  FROM ferrex.libraries WHERE id=$1 AND enabled FOR SHARE"#,library)
                .fetch_optional(&mut *tx).await?.ok_or_else(retitled::changed)?
        } else {
            false
        };
        if require_episode_approval {
            let proof = source
                .and_then(|source| source.get("approval"))
                .and_then(|id| id.as_str())
                .and_then(|id| Uuid::parse_str(id).ok())
                .ok_or_else(retitled::changed)?;
            let approved=sqlx::query_scalar!(r#"SELECT true AS "ok!"
                FROM ferrex.match_verdicts v WHERE v.library_id=$1 AND v.verdict='local'
                  AND v.id=ferrex.place_id($1,$2) AND v.path=$2
                  AND v.before #>> '{decision,said,local_item}'=$3::uuid::text
                  AND v.before #>> '{decision,said,local_episode_of}'=$4::uuid::text
                FOR SHARE"#,library,path.as_ref(),proof,first.series_id.to_uuid())
                .fetch_optional(&mut *tx).await?;
            if approved != Some(true) {
                return Err(retitled::changed());
            }
        }
        let series = Some(first.series_id.to_uuid());
        let arrival =
            retitled::series::take_over(&mut tx, library, series, &path)
                .await?;
        let actual_file_id =
            store_media_file(&mut tx, &first.file, arrival.is_some()).await?;
        // The series can have got another title since its episodes were
        // looked up.
        let is_same = sqlx::query_scalar!(
            r#"
            SELECT (library_id=$3 AND COALESCE(tmdb_id, 0) = $2 AND
                ($2>0 OR (local_watch_id IS NOT NULL AND current_setting('ferrex.catalog_anime',true)='on'
                 AND ferrex.hold_local_verdict($3,$1,'series',NULL)
                 AND EXISTS (SELECT FROM ferrex.libraries l WHERE l.id=$3 AND l.enabled AND l.anime_profile
                     AND l.library_type='tvshows' AND l.private_owner_id IS NULL)))) IS TRUE AS "same!"
            FROM ferrex.series
            WHERE id = $1
            FOR SHARE
            "#,
            first.series_id.to_uuid(),
            first.tmdb_series_id as i64,
            library,
        )
        .fetch_optional(&mut *tx)
        .await?;
        if is_same != Some(true) {
            return Err(retitled::changed());
        }

        let mut ids = vec![first.id; episodes.len()];
        for index in indexes {
            let episode = &episodes[index];
            let episode_id =
                Self::upsert_episode_for_file(&mut tx, episode, actual_file_id)
                    .await?;
            // Reject an automatic match that would reuse a local special as
            // a provider episode, or replace a provider episode with a local one.
            let accepted = sqlx::query_scalar!(
                r#"
                WITH identity AS (
                    INSERT INTO local_episode_keys (series_id, local_key, episode_id)
                    SELECT $3, $6::text, $2 WHERE $6::text IS NOT NULL
                    ON CONFLICT (series_id, local_key) DO UPDATE
                    SET local_key = EXCLUDED.local_key
                    WHERE local_episode_keys.episode_id = EXCLUDED.episode_id
                    RETURNING episode_id
                ), linked AS (
                    INSERT INTO episode_file_memberships (file_id, episode_id, position, source)
                    SELECT $1, $2, $4, $5::jsonb
                    WHERE ($6::text IS NULL OR EXISTS (SELECT 1 FROM identity))
                      AND NOT EXISTS (
                        SELECT 1 FROM episode_metadata
                        WHERE episode_id = $2 AND (coalesce(tmdb_id,0) = 0) <> ($6::text IS NOT NULL OR $7::boolean)
                      )
                    ON CONFLICT (file_id, episode_id) DO UPDATE SET
                        position = EXCLUDED.position, source = COALESCE(EXCLUDED.source, episode_file_memberships.source)
                    RETURNING episode_id
                )
                SELECT EXISTS(SELECT 1 FROM linked) AS "accepted!"
                "#,
                actual_file_id,
                episode_id,
                episode.series_id.to_uuid(),
                index as i32,
                source,
                local_key,
                episode.tmdb_series_id==0,
            )
            .fetch_one(&mut *tx)
            .await
            .map_err(|error| match error {
                sqlx::Error::Database(ref cause) if cause.is_unique_violation() => {
                    MediaError::Conflict("episode_identity_conflict".into())
                }
                error => MediaError::from(error),
            })?;
            if !accepted {
                return Err(MediaError::Conflict(
                    "episode_identity_conflict".into(),
                ));
            }
            persist_episode_metadata(
                &mut tx,
                episode_id,
                episode.tmdb_series_id,
                &episode.details,
            )
            .await?;
            ids[index] = EpisodeID(episode_id);
        }

        let member_ids: Vec<_> = ids.iter().map(|id| id.to_uuid()).collect();
        let compatible = sqlx::query_scalar!(
            r#"
            SELECT NOT EXISTS (
                SELECT 1 FROM episode_file_memberships
                WHERE file_id = $1 AND episode_id <> ALL($2)
            ) AS "compatible!"
            "#,
            actual_file_id,
            &member_ids,
        )
        .fetch_one(&mut *tx)
        .await?;
        if !compatible {
            return Err(MediaError::Conflict(
                "episode_identity_conflict".into(),
            ));
        }

        if let Some(arrival) = arrival {
            arrival.finish(&mut tx, episodes, &ids).await?;
        }

        // The legacy file field identifies the primary member. Every member
        // links back to the same file through its episode reference.
        let episode_id = ids[0].to_uuid();
        sqlx::query!(
            r#"
            UPDATE media_files
            SET media_id = $1
            WHERE id = $2
            "#,
            episode_id,
            actual_file_id
        )
        .execute(&mut *tx)
        .await
        .map_err(|e| {
            MediaError::Internal(format!(
                "Failed to align media_files.media_id for episode: {}",
                e
            ))
        })?;

        tx.commit().await?;
        Ok(ids)
    }

    async fn upsert_episode_for_file(
        tx: &mut Transaction<'_, Postgres>,
        episode: &EpisodeReference,
        actual_file_id: Uuid,
    ) -> Result<Uuid> {
        let episode_uuid = episode.id.to_uuid();
        let episode_id = sqlx::query_scalar!(
            r#"
            INSERT INTO episode_references (
                id, season_id, series_id, tmdb_series_id,
                episode_number, season_number, file_id
            )
            VALUES ($1, $2, $3, $4, $5, $6, $7)
            ON CONFLICT (series_id, season_number, episode_number) DO UPDATE SET
                tmdb_series_id = EXCLUDED.tmdb_series_id,
                file_id = ferrex.file_that_plays(
                    episode_references.file_id, EXCLUDED.file_id),
                updated_at = NOW()
            WHERE (EXCLUDED.tmdb_series_id IS NOT NULL AND episode_references.tmdb_series_id IS NOT NULL)
               OR (episode_references.tmdb_series_id IS NULL AND EXCLUDED.tmdb_series_id IS NULL
                   AND (episode_references.file_id=EXCLUDED.file_id OR NOT EXISTS (
                      SELECT FROM media_files f WHERE f.id=episode_references.file_id AND f.is_available AND f.tombstoned_at IS NULL)))
            RETURNING id
            "#,
            episode_uuid,
            episode.season_id.to_uuid(),
            episode.series_id.to_uuid(),
            (episode.tmdb_series_id>0).then_some(episode.tmdb_series_id as i64),
            episode.episode_number.value() as i32,
            episode.season_number.value() as i32,
            actual_file_id
        )
        .fetch_optional(&mut **tx)
        .await?
        .ok_or_else(||MediaError::Conflict("episode_identity_conflict".into()))?;

        Ok(episode_id)
    }

    pub async fn load_movie_reference(
        &self,
        row: MovieReferenceRow,
    ) -> Result<MovieReference> {
        let movie_id = row.id;
        let file_id = row.file_id;
        let tmdb_id = row.tmdb_id;
        let media_file =
            hydrate_media_file_row(&row, MediaID::Movie(MovieID(movie_id)))?;
        let title = row.title;
        let theme_color = row.theme_color;
        let batch_id = crate::types::ids::MovieBatchId::new(
            row.batch_id as u32,
        )
        .map_err(|e| {
            MediaError::Internal(format!(
                "Invalid movie batch id {} for movie {}: {}",
                row.batch_id, movie_id, e
            ))
        })?;

        let details = load_movie_details(self.pool, movie_id).await?;

        Ok(MovieReference {
            id: MovieID(movie_id),
            library_id: media_file.library_id,
            batch_id: Some(batch_id),
            tmdb_id: tmdb_id.unwrap_or_default() as u64,
            title: MovieTitle::new(title.clone()).map_err(|e| {
                MediaError::Internal(format!(
                    "Invalid stored movie title '{}': {}",
                    title, e
                ))
            })?,
            details,
            endpoint: MovieURL::from_string(format!("/stream/{}", file_id)),
            file: media_file,
            theme_color,
        })
    }

    pub async fn load_series_reference(
        &self,
        row: SeriesReferenceRow,
    ) -> Result<Series> {
        let series_id = row.id;
        let library_id = row.library_id;
        let tmdb_id = row.tmdb_id;
        let title = row.title;
        let theme_color = row.theme_color;
        let discovered_at = row.discovered_at;
        let created_at = row.created_at;

        let details = load_series_details(self.pool, series_id).await?;

        Ok(Series {
            id: SeriesID(series_id),
            library_id: LibraryId(library_id),
            tmdb_id: tmdb_id.unwrap_or_default() as u64,
            title: SeriesTitle::new(title.clone()).map_err(|e| {
                MediaError::Internal(format!(
                    "Invalid stored series title '{}': {}",
                    title, e
                ))
            })?,
            details,
            endpoint: SeriesURL::from_string(format!("/series/{}", series_id)),
            discovered_at,
            created_at,
            theme_color,
        })
    }

    pub async fn load_season_reference(
        &self,
        row: SeasonReferenceRow,
    ) -> Result<SeasonReference> {
        let season_id = row.id;
        let series_id = row.series_id;
        let library_id = row.library_id;
        let season_number = row.season_number as u16;
        let tmdb_series_id = row.tmdb_series_id;
        let discovered_at = row.discovered_at;
        let created_at = row.created_at;
        let theme_color = row.theme_color;

        let details = load_season_details(self.pool, season_id).await?;

        Ok(SeasonReference {
            id: SeasonID(season_id),
            library_id: LibraryId(library_id),
            season_number: SeasonNumber::new(season_number),
            series_id: SeriesID(series_id),
            tmdb_series_id: tmdb_series_id.unwrap_or_default() as u64,
            details,
            endpoint: SeasonURL::from_string(format!("/media/{}", season_id)),
            discovered_at,
            created_at,
            theme_color,
        })
    }

    pub async fn load_episode_reference(
        &self,
        row: EpisodeReferenceRow,
    ) -> Result<EpisodeReference> {
        let episode_id = row.id;
        let season_id = row.season_id;
        let series_id = row.series_id;
        let episode_number = row.episode_number as u16;
        let season_number = row.season_number as u16;
        let tmdb_series_id = row.tmdb_series_id;
        // Episode-level timestamps (distinct from media file timestamps)
        let (discovered_at, created_at) = row.timestamps();

        let media_file = hydrate_media_file_row(
            &row,
            MediaID::Episode(EpisodeID(episode_id)),
        )?;

        let details = load_episode_details(self.pool, episode_id).await?;

        Ok(EpisodeReference {
            id: EpisodeID(episode_id),
            library_id: media_file.library_id,
            episode_number: EpisodeNumber::new(episode_number),
            season_number: SeasonNumber::new(season_number),
            season_id: SeasonID(season_id),
            series_id: SeriesID(series_id),
            tmdb_series_id: tmdb_series_id.unwrap_or_default() as u64,
            details,
            endpoint: EpisodeURL::from_string(format!(
                "/stream/{}",
                media_file.id
            )),
            file: media_file,
            discovered_at,
            created_at,
        })
    }

    pub async fn load_movie_references_bulk(
        &self,
        rows: Vec<MovieReferenceRow>,
    ) -> Result<Vec<MovieReference>> {
        if rows.is_empty() {
            return Ok(Vec::new());
        }

        let movie_ids: Vec<Uuid> = rows.iter().map(|row| row.id).collect();
        let mut details_map =
            load_movie_details_bulk(self.pool, &movie_ids).await?;

        let mut movies = Vec::with_capacity(rows.len());
        for row in rows {
            let movie_id = row.id;
            let file_id = row.file_id;
            let tmdb_id = row.tmdb_id;
            let media_file = hydrate_media_file_row(
                &row,
                MediaID::Movie(MovieID(movie_id)),
            )?;
            let details = details_map.remove(&movie_id).ok_or_else(|| {
                MediaError::NotFound(format!(
                    "Movie metadata not found for id {:#?}",
                    movie_id
                ))
            })?;
            let title = row.title;
            let theme_color = row.theme_color;
            let batch_id =
                MovieBatchId::new(row.batch_id as u32).map_err(|e| {
                    MediaError::Internal(format!(
                        "Invalid movie batch id {} for movie {}: {}",
                        row.batch_id, movie_id, e
                    ))
                })?;

            movies.push(MovieReference {
                id: MovieID(movie_id),
                library_id: media_file.library_id,
                batch_id: Some(batch_id),
                tmdb_id: tmdb_id.unwrap_or_default() as u64,
                title: MovieTitle::new(title.clone()).map_err(|e| {
                    MediaError::Internal(format!(
                        "Invalid stored movie title '{}': {}",
                        title, e
                    ))
                })?,
                details,
                endpoint: MovieURL::from_string(format!("/stream/{}", file_id)),
                file: media_file,
                theme_color,
            });
        }

        Ok(movies)
    }

    pub async fn load_movie_references_for_batch(
        &self,
        library_id: &LibraryId,
        batch_id: MovieBatchId,
        rows: Vec<MovieReferenceRow>,
    ) -> Result<Vec<MovieReference>> {
        if rows.is_empty() {
            return Ok(Vec::new());
        }

        let movie_ids: Vec<Uuid> = rows.iter().map(|row| row.id).collect();
        let mut details_map = load_movie_details_for_batch(
            self.pool, library_id, batch_id, &movie_ids,
        )
        .await?;

        let mut movies = Vec::with_capacity(rows.len());
        for row in rows {
            if row.library_id != library_id.to_uuid() {
                return Err(MediaError::Internal(format!(
                    "Batch movie reference row has unexpected library id {} (expected {}) for movie {}",
                    row.library_id, library_id, row.id
                )));
            }
            if row.batch_id != batch_id.as_i64() {
                return Err(MediaError::Internal(format!(
                    "Batch movie reference row has unexpected batch id {} (expected {}) for movie {}",
                    row.batch_id, batch_id, row.id
                )));
            }

            let movie_id = row.id;
            let file_id = row.file_id;
            let tmdb_id = row.tmdb_id;
            let media_file = hydrate_media_file_row(
                &row,
                MediaID::Movie(MovieID(movie_id)),
            )?;
            let details = details_map.remove(&movie_id).ok_or_else(|| {
                MediaError::NotFound(format!(
                    "Movie metadata not found for id {:#?} in library {} batch {}",
                    movie_id, library_id, batch_id
                ))
            })?;
            let title = row.title;
            let theme_color = row.theme_color;

            movies.push(MovieReference {
                id: MovieID(movie_id),
                library_id: media_file.library_id,
                batch_id: Some(batch_id),
                tmdb_id: tmdb_id.unwrap_or_default() as u64,
                title: MovieTitle::new(title.clone()).map_err(|e| {
                    MediaError::Internal(format!(
                        "Invalid stored movie title '{}': {}",
                        title, e
                    ))
                })?,
                details,
                endpoint: MovieURL::from_string(format!("/stream/{}", file_id)),
                file: media_file,
                theme_color,
            });
        }

        Ok(movies)
    }

    pub async fn load_series_bulk(
        &self,
        rows: Vec<SeriesReferenceRow>,
    ) -> Result<Vec<Series>> {
        if rows.is_empty() {
            return Ok(Vec::new());
        }

        let series_ids: Vec<Uuid> = rows.iter().map(|row| row.id).collect();
        let mut details_map =
            load_series_details_bulk(self.pool, &series_ids).await?;

        let mut series_list = Vec::with_capacity(rows.len());
        for row in rows {
            let series_id = row.id;
            let library_id = row.library_id;
            let tmdb_id = row.tmdb_id;
            let title = row.title;
            let theme_color = row.theme_color;
            let discovered_at = row.discovered_at;
            let created_at = row.created_at;
            let details = details_map.remove(&series_id).ok_or_else(|| {
                MediaError::NotFound(format!(
                    "Series metadata not found for id {:#?}",
                    series_id
                ))
            })?;

            series_list.push(Series {
                id: SeriesID(series_id),
                library_id: LibraryId(library_id),
                tmdb_id: tmdb_id.unwrap_or_default() as u64,
                title: SeriesTitle::new(title.clone()).map_err(|e| {
                    MediaError::Internal(format!(
                        "Invalid stored series title '{}': {}",
                        title, e
                    ))
                })?,
                details,
                endpoint: SeriesURL::from_string(format!(
                    "/series/{}",
                    series_id
                )),
                discovered_at,
                created_at,
                theme_color,
            });
        }

        Ok(series_list)
    }

    pub async fn load_season_references_bulk(
        &self,
        rows: Vec<SeasonReferenceRow>,
    ) -> Result<Vec<SeasonReference>> {
        if rows.is_empty() {
            return Ok(Vec::new());
        }

        let season_ids: Vec<Uuid> = rows.iter().map(|row| row.id).collect();
        let mut details_map =
            load_season_details_bulk(self.pool, &season_ids).await?;

        let mut seasons = Vec::with_capacity(rows.len());
        for row in rows {
            let season_id = row.id;
            let series_id = row.series_id;
            let library_id = row.library_id;
            let season_number = row.season_number as u16;
            let tmdb_series_id = row.tmdb_series_id;
            let discovered_at = row.discovered_at;
            let created_at = row.created_at;
            let theme_color = row.theme_color;
            let details = details_map.remove(&season_id).ok_or_else(|| {
                MediaError::NotFound(format!(
                    "Season metadata not found for id {:#?}",
                    season_id
                ))
            })?;

            seasons.push(SeasonReference {
                id: SeasonID(season_id),
                library_id: LibraryId(library_id),
                season_number: SeasonNumber::new(season_number),
                series_id: SeriesID(series_id),
                tmdb_series_id: tmdb_series_id.unwrap_or_default() as u64,
                details,
                endpoint: SeasonURL::from_string(format!(
                    "/media/{}",
                    season_id
                )),
                discovered_at,
                created_at,
                theme_color,
            });
        }

        Ok(seasons)
    }

    pub async fn load_episode_references_bulk(
        &self,
        rows: Vec<EpisodeReferenceRow>,
    ) -> Result<Vec<EpisodeReference>> {
        if rows.is_empty() {
            return Ok(Vec::new());
        }

        let episode_ids: Vec<Uuid> = rows.iter().map(|row| row.id).collect();
        let mut details_map =
            load_episode_details_bulk(self.pool, &episode_ids).await?;

        let mut episodes = Vec::with_capacity(rows.len());
        for row in rows {
            let episode_id = row.id;
            let season_id = row.season_id;
            let series_id = row.series_id;
            let episode_number = row.episode_number as u16;
            let season_number = row.season_number as u16;
            let tmdb_series_id = row.tmdb_series_id;
            let (discovered_at, created_at) = row.timestamps();

            let media_file = hydrate_media_file_row(
                &row,
                MediaID::Episode(EpisodeID(episode_id)),
            )?;
            let details = details_map.remove(&episode_id).ok_or_else(|| {
                MediaError::NotFound(format!(
                    "Episode metadata not found for id {:#?}",
                    episode_id
                ))
            })?;

            episodes.push(EpisodeReference {
                id: EpisodeID(episode_id),
                library_id: media_file.library_id,
                episode_number: EpisodeNumber::new(episode_number),
                season_number: SeasonNumber::new(season_number),
                season_id: SeasonID(season_id),
                series_id: SeriesID(series_id),
                tmdb_series_id: tmdb_series_id.unwrap_or_default() as u64,
                details,
                endpoint: EpisodeURL::from_string(format!(
                    "/stream/{}",
                    media_file.id
                )),
                file: media_file,
                discovered_at,
                created_at,
            });
        }

        Ok(episodes)
    }
}

/// Persist movie metadata and associations.
async fn persist_movie_metadata(
    tx: &mut Transaction<'_, Postgres>,
    mid: MovieID,
    tmdb_id: u64,
    details: &EnhancedMovieDetails,
    library_id: &Uuid,
    batch_id: i64,
) -> Result<()> {
    sqlx::query!(
        r#"
        INSERT INTO movie_metadata (
            movie_id, library_id, batch_id,
            tmdb_id, title, original_title, overview, release_date, runtime,
            vote_average, vote_count, popularity, primary_certification, homepage, status,
            tagline, budget, revenue, poster_path, backdrop_path,
            primary_poster_image_id, primary_backdrop_image_id,
            logo_path, collection_id, collection_name, collection_poster_path,
            collection_backdrop_path, imdb_id, facebook_id, instagram_id, twitter_id,
            wikidata_id, tiktok_id, youtube_id
        )
        VALUES (
            $1, $2, $3,
            $4, $5, $6, $7, $8, $9,
            $10, $11, $12, $13, $14, $15,
            $16, $17, $18, $19, $20,
            $21, $22,
            $23, $24, $25, $26,
            $27, $28, $29, $30, $31,
            $32, $33, $34
        )
        ON CONFLICT (movie_id) DO UPDATE SET
            library_id = EXCLUDED.library_id,
            batch_id = EXCLUDED.batch_id,
            tmdb_id = EXCLUDED.tmdb_id,
            title = EXCLUDED.title,
            original_title = EXCLUDED.original_title,
            overview = EXCLUDED.overview,
            release_date = EXCLUDED.release_date,
            runtime = EXCLUDED.runtime,
            vote_average = EXCLUDED.vote_average,
            vote_count = EXCLUDED.vote_count,
            popularity = EXCLUDED.popularity,
            primary_certification = EXCLUDED.primary_certification,
            homepage = EXCLUDED.homepage,
            status = EXCLUDED.status,
            tagline = EXCLUDED.tagline,
            budget = EXCLUDED.budget,
            revenue = EXCLUDED.revenue,
            poster_path = EXCLUDED.poster_path,
            backdrop_path = EXCLUDED.backdrop_path,
            primary_poster_image_id = EXCLUDED.primary_poster_image_id,
            primary_backdrop_image_id = EXCLUDED.primary_backdrop_image_id,
            logo_path = EXCLUDED.logo_path,
            collection_id = EXCLUDED.collection_id,
            collection_name = EXCLUDED.collection_name,
            collection_poster_path = EXCLUDED.collection_poster_path,
            collection_backdrop_path = EXCLUDED.collection_backdrop_path,
            imdb_id = EXCLUDED.imdb_id,
            facebook_id = EXCLUDED.facebook_id,
            instagram_id = EXCLUDED.instagram_id,
            twitter_id = EXCLUDED.twitter_id,
            wikidata_id = EXCLUDED.wikidata_id,
            tiktok_id = EXCLUDED.tiktok_id,
            youtube_id = EXCLUDED.youtube_id,
            updated_at = NOW()
        "#,
        mid.to_uuid(),
        *library_id,
        batch_id,
        (tmdb_id>0).then_some(tmdb_id as i64),
        details.title,
        details.original_title,
        details.overview,
        details
            .release_date
            .as_ref()
            .and_then(|d| chrono::NaiveDate::parse_from_str(d, "%Y-%m-%d").ok()),
        details.runtime.map(|r| r as i32),
        details.vote_average,
        details.vote_count.map(|c| c as i32),
        details.popularity,
        details.content_rating,
        details.homepage,
        details.status,
        details.tagline,
        details.budget.map(|b| b as i64),
        details.revenue.map(|r| r as i64),
        details.poster_path,
        details.backdrop_path,
        details.primary_poster_iid,
        details.primary_backdrop_iid,
        details.logo_path,
        details.collection.as_ref().map(|c| c.id as i64),
        details.collection.as_ref().map(|c| c.name.clone()),
        details
            .collection
            .as_ref()
            .and_then(|c| c.poster_path.clone()),
        details
            .collection
            .as_ref()
            .and_then(|c| c.backdrop_path.clone()),
        details.external_ids.imdb_id.clone(),
        details.external_ids.facebook_id.clone(),
        details.external_ids.instagram_id.clone(),
        details.external_ids.twitter_id.clone(),
        details.external_ids.wikidata_id.clone(),
        details.external_ids.tiktok_id.clone(),
        details.external_ids.youtube_id.clone()
    )
    .execute(&mut **tx)
    .await
    .map_err(|e| MediaError::Internal(format!("Failed to upsert movie metadata: {}", e)))?;

    sync_movie_child_tables(tx, mid.to_uuid(), library_id, batch_id, details)
        .await?;
    persist_metadata_snapshot(
        tx,
        "movie",
        mid.to_uuid(),
        details.id,
        details,
        &details.metadata_coverage,
    )
    .await
}

pub(crate) async fn persist_series_metadata(
    tx: &mut Transaction<'_, Postgres>,
    series_id: Uuid,
    tmdb_id: u64,
    details: &EnhancedSeriesDetails,
) -> Result<()> {
    sqlx::query!(
        r#"
        INSERT INTO series_metadata (
            series_id, tmdb_id, name, original_name, overview, first_air_date, last_air_date,
            number_of_seasons, number_of_episodes, vote_average, vote_count, popularity,
            primary_content_rating, homepage, status, tagline, in_production,
            poster_path, backdrop_path, primary_poster_image_id, primary_backdrop_image_id,
            logo_path, imdb_id, tvdb_id, facebook_id, instagram_id, twitter_id, wikidata_id,
            tiktok_id, youtube_id
        )
        VALUES (
            $1, $2, $3, $4, $5, $6, $7,
            $8, $9, $10, $11, $12,
            $13, $14, $15, $16, $17,
            $18, $19, $20, $21,
            $22, $23, $24, $25, $26, $27, $28,
            $29, $30
        )
        ON CONFLICT (series_id) DO UPDATE SET
            tmdb_id = EXCLUDED.tmdb_id,
            name = EXCLUDED.name,
            original_name = EXCLUDED.original_name,
            overview = EXCLUDED.overview,
            first_air_date = EXCLUDED.first_air_date,
            last_air_date = EXCLUDED.last_air_date,
            number_of_seasons = EXCLUDED.number_of_seasons,
            number_of_episodes = EXCLUDED.number_of_episodes,
            vote_average = EXCLUDED.vote_average,
            vote_count = EXCLUDED.vote_count,
            popularity = EXCLUDED.popularity,
            primary_content_rating = EXCLUDED.primary_content_rating,
            homepage = EXCLUDED.homepage,
            status = EXCLUDED.status,
            tagline = EXCLUDED.tagline,
            in_production = EXCLUDED.in_production,
            poster_path = EXCLUDED.poster_path,
            backdrop_path = EXCLUDED.backdrop_path,
            primary_poster_image_id = EXCLUDED.primary_poster_image_id,
            primary_backdrop_image_id = EXCLUDED.primary_backdrop_image_id,
            logo_path = EXCLUDED.logo_path,
            imdb_id = EXCLUDED.imdb_id,
            tvdb_id = EXCLUDED.tvdb_id,
            facebook_id = EXCLUDED.facebook_id,
            instagram_id = EXCLUDED.instagram_id,
            twitter_id = EXCLUDED.twitter_id,
            wikidata_id = EXCLUDED.wikidata_id,
            tiktok_id = EXCLUDED.tiktok_id,
            youtube_id = EXCLUDED.youtube_id,
            updated_at = NOW()
        "#,
        series_id,
        (tmdb_id>0).then_some(tmdb_id as i64),
        details.name,
        details.original_name,
        details.overview,
        details
            .first_air_date
            .as_ref()
            .and_then(|d| chrono::NaiveDate::parse_from_str(d, "%Y-%m-%d").ok()),
        details
            .last_air_date
            .as_ref()
            .and_then(|d| chrono::NaiveDate::parse_from_str(d, "%Y-%m-%d").ok()),
        details.number_of_seasons.map(|n| n as i32),
        details.number_of_episodes.map(|n| n as i32),
        details.vote_average,
        details.vote_count.map(|v| v as i32),
        details.popularity,
        details.content_rating,
        details.homepage,
        details.status,
        details.tagline,
        details.in_production,
        details.poster_path,
        details.backdrop_path,
        details.primary_poster_iid,
        details.primary_backdrop_iid,
        details.logo_path,
        details.external_ids.imdb_id.clone(),
        details.external_ids.tvdb_id.map(|id| id as i64),
        details.external_ids.facebook_id.clone(),
        details.external_ids.instagram_id.clone(),
        details.external_ids.twitter_id.clone(),
        details.external_ids.wikidata_id.clone(),
        details.external_ids.tiktok_id.clone(),
        details.external_ids.youtube_id.clone()
    )
    .execute(&mut **tx)
    .await
    .map_err(|e| MediaError::Internal(format!("Failed to upsert series metadata: {}", e)))?;

    sync_series_child_tables(tx, series_id, details).await?;
    persist_metadata_snapshot(
        tx,
        "series",
        series_id,
        details.id,
        details,
        &details.metadata_coverage,
    )
    .await
}

pub(crate) async fn persist_season_metadata(
    tx: &mut Transaction<'_, Postgres>,
    season_id: Uuid,
    tmdb_series_id: u64,
    details: &SeasonDetails,
) -> Result<()> {
    sqlx::query!(
        r#"
        INSERT INTO season_metadata (
            season_id, tmdb_id, series_tmdb_id, name, overview, air_date,
            episode_count, poster_path, primary_poster_image_id,
            runtime, vote_average, vote_count, imdb_id,
            facebook_id, instagram_id, twitter_id, wikidata_id
        )
        VALUES (
            $1, $2, $3, $4, $5, $6,
            $7, $8, $9,
            $10, $11, $12, $13,
            $14, $15, $16, $17
        )
        ON CONFLICT (season_id) DO UPDATE SET
            tmdb_id = EXCLUDED.tmdb_id,
            series_tmdb_id = EXCLUDED.series_tmdb_id,
            name = EXCLUDED.name,
            overview = EXCLUDED.overview,
            air_date = EXCLUDED.air_date,
            episode_count = EXCLUDED.episode_count,
            poster_path = EXCLUDED.poster_path,
            primary_poster_image_id = EXCLUDED.primary_poster_image_id,
            runtime = EXCLUDED.runtime,
            vote_average = EXCLUDED.vote_average,
            vote_count = EXCLUDED.vote_count,
            imdb_id = EXCLUDED.imdb_id,
            facebook_id = EXCLUDED.facebook_id,
            instagram_id = EXCLUDED.instagram_id,
            twitter_id = EXCLUDED.twitter_id,
            wikidata_id = EXCLUDED.wikidata_id,
            updated_at = NOW()
        "#,
        season_id,
        (details.id>0).then_some(details.id as i64),
        (tmdb_series_id>0).then_some(tmdb_series_id as i64),
        details.name,
        details.overview,
        details
            .air_date
            .as_ref()
            .and_then(|d| chrono::NaiveDate::parse_from_str(d, "%Y-%m-%d").ok()),
        details.episode_count as i32,
        details.poster_path.clone(),
        details.primary_poster_iid,
        details.runtime.map(|r| r as i32),
        None::<f32>,
        None::<i32>,
        details.external_ids.imdb_id.clone(),
        details.external_ids.facebook_id.clone(),
        details.external_ids.instagram_id.clone(),
        details.external_ids.twitter_id.clone(),
        details.external_ids.wikidata_id.clone()
    )
    .execute(&mut **tx)
    .await
    .map_err(|e| MediaError::Internal(format!("Failed to upsert season metadata: {}", e)))?;

    sqlx::query!(
        "DELETE FROM season_keywords WHERE season_id = $1",
        season_id
    )
    .execute(&mut **tx)
    .await
    .map_err(|e| {
        MediaError::Internal(format!("Failed to clear season keywords: {}", e))
    })?;

    for keyword in &details.keywords {
        sqlx::query!(
            "INSERT INTO season_keywords (season_id, keyword_id, name) VALUES ($1, $2, $3)",
            season_id,
            keyword.id as i64,
            keyword.name
        )
        .execute(&mut **tx)
        .await
        .map_err(|e| MediaError::Internal(format!("Failed to insert season keyword: {}", e)))?;
    }

    sqlx::query!("DELETE FROM season_videos WHERE season_id = $1", season_id)
        .execute(&mut **tx)
        .await
        .map_err(|e| {
            MediaError::Internal(format!(
                "Failed to clear season videos: {}",
                e
            ))
        })?;

    for video in &details.videos {
        sqlx::query!(
            r#"INSERT INTO season_videos (
                season_id, video_key, site, name, video_type, official,
                iso_639_1, iso_3166_1, published_at, size
            ) VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10)"#,
            season_id,
            video.key,
            video.site,
            video.name,
            video.video_type,
            video.official,
            video.iso_639_1,
            video.iso_3166_1,
            video
                .published_at
                .as_ref()
                .and_then(|p| chrono::DateTime::parse_from_rfc3339(p).ok())
                .map(|dt| dt.with_timezone(&chrono::Utc)),
            video.size.map(|s| s as i32)
        )
        .execute(&mut **tx)
        .await
        .map_err(|e| {
            MediaError::Internal(format!(
                "Failed to insert season video: {}",
                e
            ))
        })?;
    }

    sqlx::query!(
        "DELETE FROM season_translations WHERE season_id = $1",
        season_id
    )
    .execute(&mut **tx)
    .await
    .map_err(|e| {
        MediaError::Internal(format!(
            "Failed to clear season translations: {}",
            e
        ))
    })?;

    for translation in &details.translations {
        sqlx::query!(
            r#"INSERT INTO season_translations (
                season_id, iso_3166_1, iso_639_1, name, english_name, title, overview, homepage, tagline
            ) VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9)"#,
            season_id,
            translation.iso_3166_1,
            translation.iso_639_1,
            translation.name,
            translation.english_name,
            translation.title,
            translation.overview,
            translation.homepage,
            translation.tagline
        )
        .execute(&mut **tx)
        .await
        .map_err(|e| MediaError::Internal(format!("Failed to insert season translation: {}", e)))?;
    }

    Ok(())
}

pub(crate) async fn persist_episode_metadata(
    tx: &mut Transaction<'_, Postgres>,
    episode_id: Uuid,
    series_tmdb_id: u64,
    details: &EpisodeDetails,
) -> Result<()> {
    sqlx::query!(
        r#"
        INSERT INTO episode_metadata (
            episode_id, tmdb_id, series_tmdb_id, season_tmdb_id,
            season_number, episode_number, name, overview, air_date,
            runtime, still_path, primary_thumbnail_image_id,
            vote_average, vote_count, production_code, imdb_id,
            tvdb_id, facebook_id, instagram_id, twitter_id, wikidata_id
        )
        VALUES (
            $1, $2, $3, $4,
            $5, $6, $7, $8, $9,
            $10, $11, $12, $13, $14,
            $15, $16, $17, $18, $19, $20, $21
        )
        ON CONFLICT (episode_id) DO UPDATE SET
            tmdb_id = EXCLUDED.tmdb_id,
            series_tmdb_id = EXCLUDED.series_tmdb_id,
            season_tmdb_id = EXCLUDED.season_tmdb_id,
            season_number = EXCLUDED.season_number,
            episode_number = EXCLUDED.episode_number,
            name = EXCLUDED.name,
            overview = EXCLUDED.overview,
            air_date = EXCLUDED.air_date,
            runtime = EXCLUDED.runtime,
            still_path = EXCLUDED.still_path,
            primary_thumbnail_image_id = EXCLUDED.primary_thumbnail_image_id,
            vote_average = EXCLUDED.vote_average,
            vote_count = EXCLUDED.vote_count,
            production_code = EXCLUDED.production_code,
            imdb_id = EXCLUDED.imdb_id,
            tvdb_id = EXCLUDED.tvdb_id,
            facebook_id = EXCLUDED.facebook_id,
            instagram_id = EXCLUDED.instagram_id,
            twitter_id = EXCLUDED.twitter_id,
            wikidata_id = EXCLUDED.wikidata_id,
            updated_at = NOW()
        "#,
        episode_id,
        (details.id>0).then_some(details.id as i64),
        (series_tmdb_id>0).then_some(series_tmdb_id as i64),
        None::<i64>,
        details.season_number as i32,
        details.episode_number as i32,
        details.name,
        details.overview,
        details
            .air_date
            .as_ref()
            .and_then(|d| chrono::NaiveDate::parse_from_str(d, "%Y-%m-%d").ok()),
        details.runtime.map(|r| r as i32),
        details.still_path.clone(),
        details.primary_still_iid,
        details.vote_average,
        details.vote_count.map(|v| v as i32),
        details.production_code.clone(),
        details.external_ids.imdb_id.clone(),
        details.external_ids.tvdb_id.map(|id| id as i64),
        details.external_ids.facebook_id.clone(),
        details.external_ids.instagram_id.clone(),
        details.external_ids.twitter_id.clone(),
        details.external_ids.wikidata_id.clone()
    )
    .execute(&mut **tx)
    .await
    .map_err(|e| MediaError::Internal(format!("Failed to upsert episode metadata: {}", e)))?;

    sync_episode_child_tables(tx, episode_id, details).await?;
    persist_metadata_snapshot(
        tx,
        "episode",
        episode_id,
        details.id,
        details,
        &details.metadata_coverage,
    )
    .await
}

// async fn purge_movie_metadata(
//     tx: &mut Transaction<'_, Postgres>,
//     movie_id: Uuid,
// ) -> Result<()> {
//     sqlx::query!("DELETE FROM movie_metadata WHERE movie_id = $1", movie_id)
//         .execute(&mut **tx)
//         .await
//         .map_err(|e| {
//             MediaError::Internal(format!(
//                 "Failed to purge movie metadata: {}",
//                 e
//             ))
//         })?;
//     Ok(())
// }

// async fn purge_series_metadata(
//     tx: &mut Transaction<'_, Postgres>,
//     series_id: Uuid,
// ) -> Result<()> {
//     sqlx::query!(
//         "DELETE FROM series_metadata WHERE series_id = $1",
//         series_id
//     )
//     .execute(&mut **tx)
//     .await
//     .map_err(|e| {
//         MediaError::Internal(format!("Failed to purge series metadata: {}", e))
//     })?;
//     Ok(())
// }

// async fn purge_season_metadata(
//     tx: &mut Transaction<'_, Postgres>,
//     season_id: Uuid,
// ) -> Result<()> {
//     sqlx::query!(
//         "DELETE FROM season_metadata WHERE season_id = $1",
//         season_id
//     )
//     .execute(&mut **tx)
//     .await
//     .map_err(|e| {
//         MediaError::Internal(format!("Failed to purge season metadata: {}", e))
//     })?;
//     Ok(())
// }

// async fn purge_episode_metadata(
//     tx: &mut Transaction<'_, Postgres>,
//     episode_id: Uuid,
// ) -> Result<()> {
//     sqlx::query!(
//         "DELETE FROM episode_metadata WHERE episode_id = $1",
//         episode_id
//     )
//     .execute(&mut **tx)
//     .await
//     .map_err(|e| {
//         MediaError::Internal(format!("Failed to purge episode metadata: {}", e))
//     })?;
//     Ok(())
// }

async fn sync_movie_child_tables(
    tx: &mut Transaction<'_, Postgres>,
    movie_id: Uuid,
    library_id: &Uuid,
    batch_id: i64,
    details: &EnhancedMovieDetails,
) -> Result<()> {
    sqlx::query!("DELETE FROM movie_genres WHERE movie_id = $1", movie_id)
        .execute(&mut **tx)
        .await
        .map_err(|e| {
            MediaError::Internal(format!("Failed to clear movie genres: {}", e))
        })?;

    for genre in &details.genres {
        sqlx::query!(
            r#"INSERT INTO movie_genres (movie_id, library_id, batch_id, genre_id, name)
               VALUES ($1, $2, $3, $4, $5)
               ON CONFLICT (movie_id, genre_id) DO NOTHING"#,
            movie_id,
            *library_id,
            batch_id,
            genre.id as i64,
            genre.name
        )
        .execute(&mut **tx)
        .await
        .map_err(|e| {
            MediaError::Internal(format!("Failed to insert movie genre: {}", e))
        })?;
    }

    sqlx::query!(
        "DELETE FROM movie_spoken_languages WHERE movie_id = $1",
        movie_id
    )
    .execute(&mut **tx)
    .await
    .map_err(|e| {
        MediaError::Internal(format!(
            "Failed to clear movie spoken languages: {}",
            e
        ))
    })?;

    for language in &details.spoken_languages {
        sqlx::query!(
            r#"INSERT INTO movie_spoken_languages (movie_id, library_id, batch_id, iso_639_1, name)
               VALUES ($1, $2, $3, $4, $5)
               ON CONFLICT (movie_id, name) DO NOTHING"#,
            movie_id,
            *library_id,
            batch_id,
            language.iso_639_1.clone(),
            language.name
        )
        .execute(&mut **tx)
        .await
        .map_err(|e| {
            MediaError::Internal(format!(
                "Failed to insert movie language: {}",
                e
            ))
        })?;
    }

    sqlx::query!(
        "DELETE FROM movie_production_companies WHERE movie_id = $1",
        movie_id
    )
    .execute(&mut **tx)
    .await
    .map_err(|e| {
        MediaError::Internal(format!("Failed to clear movie companies: {}", e))
    })?;

    for company in &details.production_companies {
        sqlx::query!(
            r#"INSERT INTO movie_production_companies (movie_id, library_id, batch_id, company_id, name, origin_country)
               VALUES ($1, $2, $3, $4, $5, $6)
               ON CONFLICT (movie_id, name) DO NOTHING"#,
            movie_id,
            *library_id,
            batch_id,
            company.id as i64,
            company.name,
            company.origin_country
        )
        .execute(&mut **tx)
        .await
        .map_err(|e| MediaError::Internal(format!("Failed to insert movie company: {}", e)))?;
    }

    sqlx::query!(
        "DELETE FROM movie_production_countries WHERE movie_id = $1",
        movie_id
    )
    .execute(&mut **tx)
    .await
    .map_err(|e| {
        MediaError::Internal(format!("Failed to clear movie countries: {}", e))
    })?;

    for country in &details.production_countries {
        sqlx::query!(
            r#"INSERT INTO movie_production_countries (movie_id, library_id, batch_id, iso_3166_1, name)
               VALUES ($1, $2, $3, $4, $5)
               ON CONFLICT (movie_id, iso_3166_1) DO NOTHING"#,
            movie_id,
            *library_id,
            batch_id,
            country.iso_3166_1,
            country.name
        )
        .execute(&mut **tx)
        .await
        .map_err(|e| MediaError::Internal(format!("Failed to insert movie country: {}", e)))?;
    }

    sqlx::query!(
        "DELETE FROM movie_release_dates WHERE movie_id = $1",
        movie_id
    )
    .execute(&mut **tx)
    .await
    .map_err(|e| {
        MediaError::Internal(format!(
            "Failed to clear movie release dates: {}",
            e
        ))
    })?;

    for country in &details.release_dates {
        for entry in &country.release_dates {
            sqlx::query!(
                r#"INSERT INTO movie_release_dates (
                    movie_id, library_id, batch_id, iso_3166_1, iso_639_1, certification,
                    release_date, release_type, note, descriptors
                ) VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10)
                ON CONFLICT (movie_id, iso_3166_1, release_type, release_date) DO NOTHING"#,
                movie_id,
                *library_id,
                batch_id,
                country.iso_3166_1,
                entry.iso_639_1,
                entry.certification,
                entry
                    .release_date
                    .as_ref()
                    .and_then(|d| chrono::DateTime::parse_from_rfc3339(d).ok())
                    .map(|dt| dt.with_timezone(&chrono::Utc)),
                entry.release_type.map(|t| t as i16),
                entry.note,
                &entry.descriptors
            )
            .execute(&mut **tx)
            .await
            .map_err(|e| {
                MediaError::Internal(format!("Failed to insert movie release date: {}", e))
            })?;
        }
    }

    sqlx::query!(
        "DELETE FROM movie_alternative_titles WHERE movie_id = $1",
        movie_id
    )
    .execute(&mut **tx)
    .await
    .map_err(|e| {
        MediaError::Internal(format!(
            "Failed to clear alternative titles: {}",
            e
        ))
    })?;

    let mut seen_alternative_titles: HashSet<(String, String, String)> =
        HashSet::new();

    for title in &details.alternative_titles {
        let iso = title
            .iso_3166_1
            .as_ref()
            .map(|val| val.trim())
            .filter(|val| !val.is_empty())
            .map(|val| val.to_string());

        let title_type = title
            .title_type
            .as_ref()
            .map(|val| val.trim())
            .filter(|val| !val.is_empty())
            .map(|val| val.to_string());

        let title_value = title.title.trim();
        if title_value.is_empty() {
            continue;
        }

        let title_value = title_value.to_string();
        let key = (
            iso.clone().unwrap_or_default(),
            title_type.clone().unwrap_or_default(),
            title_value.clone(),
        );

        if !seen_alternative_titles.insert(key) {
            continue;
        }

        sqlx::query!(
            r#"INSERT INTO movie_alternative_titles (movie_id, library_id, batch_id, iso_3166_1, title, title_type)
               VALUES ($1, $2, $3, $4, $5, $6)
               ON CONFLICT DO NOTHING"#,
            movie_id,
            *library_id,
            batch_id,
            iso.as_deref(),
            &title_value,
            title_type.as_deref()
        )
        .execute(&mut **tx)
        .await
        .map_err(|e| MediaError::Internal(format!("Failed to insert alternative title: {}", e)))?;
    }

    sqlx::query!(
        "DELETE FROM movie_translations WHERE movie_id = $1",
        movie_id
    )
    .execute(&mut **tx)
    .await
    .map_err(|e| {
        MediaError::Internal(format!(
            "Failed to clear movie translations: {}",
            e
        ))
    })?;

    for translation in &details.translations {
        sqlx::query!(
            r#"INSERT INTO movie_translations (
                movie_id, library_id, batch_id,
                iso_3166_1, iso_639_1, name, english_name,
                title, overview, homepage, tagline
            ) VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11)
            ON CONFLICT (movie_id, iso_3166_1, iso_639_1) DO NOTHING"#,
            movie_id,
            *library_id,
            batch_id,
            translation.iso_3166_1,
            translation.iso_639_1,
            translation.name,
            translation.english_name,
            translation.title,
            translation.overview,
            translation.homepage,
            translation.tagline
        )
        .execute(&mut **tx)
        .await
        .map_err(|e| {
            MediaError::Internal(format!(
                "Failed to insert movie translation: {}",
                e
            ))
        })?;
    }

    sqlx::query!("DELETE FROM movie_videos WHERE movie_id = $1", movie_id)
        .execute(&mut **tx)
        .await
        .map_err(|e| {
            MediaError::Internal(format!("Failed to clear movie videos: {}", e))
        })?;

    for video in &details.videos {
        sqlx::query!(
            r#"INSERT INTO movie_videos (
                movie_id, library_id, batch_id,
                video_key, site, name, video_type, official,
                iso_639_1, iso_3166_1, published_at, size)
            VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12)
            ON CONFLICT (movie_id, video_key, site) DO NOTHING"#,
            movie_id,
            *library_id,
            batch_id,
            video.key,
            video.site,
            video.name,
            video.video_type,
            video.official,
            video.iso_639_1,
            video.iso_3166_1,
            video
                .published_at
                .as_ref()
                .and_then(|d| chrono::DateTime::parse_from_rfc3339(d).ok())
                .map(|dt| dt.with_timezone(&chrono::Utc)),
            video.size.map(|s| s as i32)
        )
        .execute(&mut **tx)
        .await
        .map_err(|e| {
            MediaError::Internal(format!("Failed to insert movie video: {}", e))
        })?;
    }

    sqlx::query!("DELETE FROM movie_keywords WHERE movie_id = $1", movie_id)
        .execute(&mut **tx)
        .await
        .map_err(|e| {
            MediaError::Internal(format!(
                "Failed to clear movie keywords: {}",
                e
            ))
        })?;

    for keyword in &details.keywords {
        sqlx::query!(
            r#"INSERT INTO movie_keywords (movie_id, library_id, batch_id, keyword_id, name)
               VALUES ($1, $2, $3, $4, $5)
               ON CONFLICT (movie_id, keyword_id) DO NOTHING"#,
            movie_id,
            *library_id,
            batch_id,
            keyword.id as i64,
            keyword.name
        )
        .execute(&mut **tx)
        .await
        .map_err(|e| {
            MediaError::Internal(format!(
                "Failed to insert movie keyword: {}",
                e
            ))
        })?;
    }

    sqlx::query!(
        "DELETE FROM movie_recommendations WHERE movie_id = $1",
        movie_id
    )
    .execute(&mut **tx)
    .await
    .map_err(|e| {
        MediaError::Internal(format!(
            "Failed to clear movie recommendations: {}",
            e
        ))
    })?;

    for recommendation in &details.recommendations {
        sqlx::query!(
            r#"INSERT INTO movie_recommendations (movie_id, library_id, batch_id, recommended_tmdb_id, title)
               VALUES ($1, $2, $3, $4, $5)
               ON CONFLICT (movie_id, recommended_tmdb_id) DO NOTHING"#,
            movie_id,
            *library_id,
            batch_id,
            recommendation.tmdb_id as i64,
            recommendation.title
        )
        .execute(&mut **tx)
        .await
        .map_err(|e| {
            MediaError::Internal(format!("Failed to insert movie recommendation: {}", e))
        })?;
    }

    sqlx::query!("DELETE FROM movie_similar WHERE movie_id = $1", movie_id)
        .execute(&mut **tx)
        .await
        .map_err(|e| {
            MediaError::Internal(format!(
                "Failed to clear similar movies: {}",
                e
            ))
        })?;

    for similar in &details.similar {
        sqlx::query!(
            r#"INSERT INTO movie_similar (movie_id, library_id, batch_id, similar_tmdb_id, title)
               VALUES ($1, $2, $3, $4, $5)
               ON CONFLICT (movie_id, similar_tmdb_id) DO NOTHING"#,
            movie_id,
            *library_id,
            batch_id,
            similar.tmdb_id as i64,
            similar.title
        )
        .execute(&mut **tx)
        .await
        .map_err(|e| {
            MediaError::Internal(format!(
                "Failed to insert similar movie: {}",
                e
            ))
        })?;
    }

    if let Some(collection) = &details.collection {
        sqlx::query!(
            r#"INSERT INTO movie_collection_membership (
                movie_id, library_id, batch_id, collection_id, name, poster_path, backdrop_path
            ) VALUES ($1, $2, $3, $4, $5, $6, $7)
            ON CONFLICT (movie_id) DO UPDATE SET
                collection_id = EXCLUDED.collection_id,
                library_id = EXCLUDED.library_id,
                batch_id = EXCLUDED.batch_id,
                name = EXCLUDED.name,
                poster_path = EXCLUDED.poster_path,
                backdrop_path = EXCLUDED.backdrop_path
            "#,
            movie_id,
            *library_id,
            batch_id,
            collection.id as i64,
            collection.name,
            collection.poster_path,
            collection.backdrop_path
        )
        .execute(&mut **tx)
        .await
        .map_err(|e| {
            MediaError::Internal(format!(
                "Failed to upsert movie collection: {}",
                e
            ))
        })?;
    } else {
        sqlx::query!(
            "DELETE FROM movie_collection_membership WHERE movie_id = $1",
            movie_id
        )
        .execute(&mut **tx)
        .await
        .map_err(|e| {
            MediaError::Internal(format!(
                "Failed to clear movie collection membership: {}",
                e
            ))
        })?;
    }

    sync_movie_people(
        tx,
        movie_id,
        library_id,
        batch_id,
        &details.cast,
        &details.crew,
    )
    .await
}

async fn upsert_profile_image_id(
    tx: &mut Transaction<'_, Postgres>,
    person_id: Uuid,
    tmdb_path: &str,
) -> Result<Option<Uuid>> {
    let record = sqlx::query!(
        r#"
        INSERT INTO tmdb_image_variants (
            image_variant, tmdb_path, media_id, media_type,
            width, height, iso_lang, vote_avg, vote_cnt, is_primary
        )
        VALUES (
            'profile'::image_variant, $1, $2, 'person'::media_type,
            0, 0, NULL, 0, 0, true
        )
        ON CONFLICT (tmdb_path) DO UPDATE SET
            media_id = EXCLUDED.media_id,
            media_type = EXCLUDED.media_type,
            image_variant = EXCLUDED.image_variant,
            is_primary = EXCLUDED.is_primary
        RETURNING id
        "#,
        tmdb_path,
        person_id
    )
    .fetch_one(&mut **tx)
    .await
    .map_err(|e| {
        MediaError::Internal(format!(
            "Failed to upsert profile image variant: {}",
            e
        ))
    })?;

    Ok(Some(record.id))
}

async fn ensure_profile_image_id(
    tx: &mut Transaction<'_, Postgres>,
    cache: &mut HashMap<u64, Option<Uuid>>,
    person_id: Uuid,
    member: &impl PersonLike,
) -> Result<Option<Uuid>> {
    if let Some(cached) = cache.get(&member.id()) {
        return Ok(*cached);
    }

    let image_id = match member.profile_path() {
        Some(path) => {
            let trimmed = path.trim();
            if trimmed.is_empty() {
                None
            } else {
                upsert_profile_image_id(tx, person_id, trimmed).await?
            }
        }
        None => None,
    };

    cache.insert(member.id(), image_id);
    Ok(image_id)
}

async fn sync_movie_people(
    tx: &mut Transaction<'_, Postgres>,
    movie_id: Uuid,
    library_id: &Uuid,
    batch_id: i64,
    cast: &[CastMember],
    crew: &[CrewMember],
) -> Result<()> {
    let mut profile_cache: HashMap<u64, Option<Uuid>> = HashMap::new();
    let mut person_ids: HashMap<u64, Uuid> = HashMap::new();
    let mut seen_cast: HashSet<(u64, String)> = HashSet::new();
    let mut seen_crew: HashSet<(u64, String, String)> = HashSet::new();

    for member in cast {
        ensure_person_id(tx, &mut person_ids, member).await?;
    }
    for member in crew {
        ensure_person_id(tx, &mut person_ids, member).await?;
    }

    sqlx::query!("DELETE FROM movie_cast WHERE movie_id = $1", movie_id)
        .execute(&mut **tx)
        .await
        .map_err(|e| {
            MediaError::Internal(format!("Failed to clear movie cast: {}", e))
        })?;

    for member in cast {
        let character = member.character.trim().to_string();
        if !seen_cast.insert((member.id, character.clone())) {
            continue;
        }

        let person_id =
            person_ids.get(&member.id).copied().ok_or_else(|| {
                MediaError::Internal(format!(
                    "Missing person id for movie cast member {}",
                    member.id
                ))
            })?;
        let profile_image_id =
            ensure_profile_image_id(tx, &mut profile_cache, person_id, member)
                .await?;
        sqlx::query!(
            r#"INSERT INTO movie_cast (
                movie_id, library_id, batch_id,
                person_tmdb_id, person_id, credit_id, cast_id, character, order_index, profile_image_id
            ) VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10)
            ON CONFLICT (movie_id, person_tmdb_id, character) DO NOTHING"#,
            movie_id,
            *library_id,
            batch_id,
            member.id as i64,
            person_id,
            member.credit_id.clone(),
            member.cast_id.map(|id| id as i64),
            &character,
            member.order as i32,
            profile_image_id
        )
        .execute(&mut **tx)
        .await
        .map_err(|e| MediaError::Internal(format!("Failed to insert movie cast member: {}", e)))?;
    }

    sqlx::query!("DELETE FROM movie_crew WHERE movie_id = $1", movie_id)
        .execute(&mut **tx)
        .await
        .map_err(|e| {
            MediaError::Internal(format!("Failed to clear movie crew: {}", e))
        })?;

    for member in crew {
        let department = member.department.trim().to_string();
        let job = member.job.trim().to_string();
        if !seen_crew.insert((member.id, department.clone(), job.clone())) {
            continue;
        }

        let person_id =
            person_ids.get(&member.id).copied().ok_or_else(|| {
                MediaError::Internal(format!(
                    "Missing person id for movie crew member {}",
                    member.id
                ))
            })?;
        sqlx::query!(
            r#"INSERT INTO movie_crew (
                movie_id, library_id, batch_id,
                person_tmdb_id, person_id, credit_id, department, job
            ) VALUES ($1, $2, $3, $4, $5, $6, $7, $8)
            ON CONFLICT (movie_id, person_tmdb_id, department, job) DO NOTHING"#,
            movie_id,
            *library_id,
            batch_id,
            member.id as i64,
            person_id,
            member.credit_id.clone(),
            &department,
            &job
        )
        .execute(&mut **tx)
        .await
        .map_err(|e| MediaError::Internal(format!("Failed to insert movie crew member: {}", e)))?;
    }

    Ok(())
}

async fn sync_series_child_tables(
    tx: &mut Transaction<'_, Postgres>,
    series_id: Uuid,
    details: &EnhancedSeriesDetails,
) -> Result<()> {
    sqlx::query!("DELETE FROM series_genres WHERE series_id = $1", series_id)
        .execute(&mut **tx)
        .await
        .map_err(|e| {
            MediaError::Internal(format!(
                "Failed to clear series genres: {}",
                e
            ))
        })?;

    for genre in &details.genres {
        sqlx::query!(
            "INSERT INTO series_genres (series_id, genre_id, name) VALUES ($1, $2, $3)",
            series_id,
            genre.id as i64,
            genre.name
        )
        .execute(&mut **tx)
        .await
        .map_err(|e| MediaError::Internal(format!("Failed to insert series genre: {}", e)))?;
    }

    sqlx::query!(
        "DELETE FROM series_origin_countries WHERE series_id = $1",
        series_id
    )
    .execute(&mut **tx)
    .await
    .map_err(|e| {
        MediaError::Internal(format!(
            "Failed to clear series origin countries: {}",
            e
        ))
    })?;

    for country in &details.origin_countries {
        sqlx::query!(
            "INSERT INTO series_origin_countries (series_id, iso_3166_1) VALUES ($1, $2)",
            series_id,
            country
        )
        .execute(&mut **tx)
        .await
        .map_err(|e| {
            MediaError::Internal(format!("Failed to insert series origin country: {}", e))
        })?;
    }

    sqlx::query!(
        "DELETE FROM series_spoken_languages WHERE series_id = $1",
        series_id
    )
    .execute(&mut **tx)
    .await
    .map_err(|e| {
        MediaError::Internal(format!("Failed to clear series languages: {}", e))
    })?;

    for language in &details.spoken_languages {
        sqlx::query!(
            "INSERT INTO series_spoken_languages (series_id, iso_639_1, name) VALUES ($1, $2, $3)",
            series_id,
            language.iso_639_1.clone(),
            language.name
        )
        .execute(&mut **tx)
        .await
        .map_err(|e| MediaError::Internal(format!("Failed to insert series language: {}", e)))?;
    }

    sqlx::query!(
        "DELETE FROM series_production_companies WHERE series_id = $1",
        series_id
    )
    .execute(&mut **tx)
    .await
    .map_err(|e| {
        MediaError::Internal(format!("Failed to clear series companies: {}", e))
    })?;

    for company in &details.production_companies {
        sqlx::query!(
            "INSERT INTO series_production_companies (series_id, company_id, name, origin_country)
               VALUES ($1, $2, $3, $4)
               ON CONFLICT (series_id, name, company_id) DO NOTHING",
            series_id,
            company.id as i64,
            company.name,
            company.origin_country
        )
        .execute(&mut **tx)
        .await
        .map_err(|e| MediaError::Internal(format!("Failed to insert series company: {}", e)))?;
    }

    sqlx::query!(
        "DELETE FROM series_production_countries WHERE series_id = $1",
        series_id
    )
    .execute(&mut **tx)
    .await
    .map_err(|e| {
        MediaError::Internal(format!(
            "Failed to clear series production countries: {}",
            e
        ))
    })?;

    for country in &details.production_countries {
        sqlx::query!(
            "INSERT INTO series_production_countries (series_id, iso_3166_1, name) VALUES ($1, $2, $3)",
            series_id,
            country.iso_3166_1,
            country.name
        )
        .execute(&mut **tx)
        .await
        .map_err(|e| MediaError::Internal(format!("Failed to insert series production country: {}", e)))?;
    }

    sqlx::query!(
        "DELETE FROM series_networks WHERE series_id = $1",
        series_id
    )
    .execute(&mut **tx)
    .await
    .map_err(|e| {
        MediaError::Internal(format!("Failed to clear series networks: {}", e))
    })?;

    for network in &details.networks {
        sqlx::query!(
            "INSERT INTO series_networks (series_id, network_id, name, origin_country) VALUES ($1, $2, $3, $4)",
            series_id,
            network.id as i64,
            network.name,
            network.origin_country
        )
        .execute(&mut **tx)
        .await
        .map_err(|e| MediaError::Internal(format!("Failed to insert series network: {}", e)))?;
    }

    sqlx::query!(
        "DELETE FROM series_content_ratings WHERE series_id = $1",
        series_id
    )
    .execute(&mut **tx)
    .await
    .map_err(|e| {
        MediaError::Internal(format!(
            "Failed to clear series content ratings: {}",
            e
        ))
    })?;

    for rating in &details.content_ratings {
        sqlx::query!(
            "INSERT INTO series_content_ratings (series_id, iso_3166_1, rating, rating_system, descriptors) VALUES ($1, $2, $3, $4, $5)",
            series_id,
            rating.iso_3166_1,
            rating.rating,
            rating.rating_system,
            &rating.descriptors
        )
        .execute(&mut **tx)
        .await
        .map_err(|e| MediaError::Internal(format!("Failed to insert series content rating: {}", e)))?;
    }

    sqlx::query!(
        "DELETE FROM series_keywords WHERE series_id = $1",
        series_id
    )
    .execute(&mut **tx)
    .await
    .map_err(|e| {
        MediaError::Internal(format!("Failed to clear series keywords: {}", e))
    })?;

    for keyword in &details.keywords {
        sqlx::query!(
            "INSERT INTO series_keywords (series_id, keyword_id, name) VALUES ($1, $2, $3)",
            series_id,
            keyword.id as i64,
            keyword.name
        )
        .execute(&mut **tx)
        .await
        .map_err(|e| MediaError::Internal(format!("Failed to insert series keyword: {}", e)))?;
    }

    sqlx::query!(
        "DELETE FROM series_episode_groups WHERE series_id = $1",
        series_id
    )
    .execute(&mut **tx)
    .await
    .map_err(|e| {
        MediaError::Internal(format!(
            "Failed to clear series episode groups: {}",
            e
        ))
    })?;

    for group in &details.episode_groups {
        sqlx::query!(
            "INSERT INTO series_episode_groups (series_id, group_id, name, description, group_type) VALUES ($1, $2, $3, $4, $5)",
            series_id,
            group.id,
            group.name,
            group.description,
            group.group_type
        )
        .execute(&mut **tx)
        .await
        .map_err(|e| MediaError::Internal(format!("Failed to insert series episode group: {}", e)))?;
    }

    sqlx::query!(
        "DELETE FROM series_translations WHERE series_id = $1",
        series_id
    )
    .execute(&mut **tx)
    .await
    .map_err(|e| {
        MediaError::Internal(format!(
            "Failed to clear series translations: {}",
            e
        ))
    })?;

    for translation in &details.translations {
        sqlx::query!(
            r#"INSERT INTO series_translations (
                series_id, iso_3166_1, iso_639_1, name, english_name,
                title, overview, homepage, tagline
            ) VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9)"#,
            series_id,
            translation.iso_3166_1,
            translation.iso_639_1,
            translation.name,
            translation.english_name,
            translation.title,
            translation.overview,
            translation.homepage,
            translation.tagline
        )
        .execute(&mut **tx)
        .await
        .map_err(|e| {
            MediaError::Internal(format!(
                "Failed to insert series translation: {}",
                e
            ))
        })?;
    }

    sqlx::query!("DELETE FROM series_videos WHERE series_id = $1", series_id)
        .execute(&mut **tx)
        .await
        .map_err(|e| {
            MediaError::Internal(format!(
                "Failed to clear series videos: {}",
                e
            ))
        })?;

    for video in &details.videos {
        sqlx::query!(
            r#"INSERT INTO series_videos (
                series_id, video_key, site, name, video_type, official,
                iso_639_1, iso_3166_1, published_at, size
            ) VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10)"#,
            series_id,
            video.key,
            video.site,
            video.name,
            video.video_type,
            video.official,
            video.iso_639_1,
            video.iso_3166_1,
            video
                .published_at
                .as_ref()
                .and_then(|d| chrono::DateTime::parse_from_rfc3339(d).ok())
                .map(|dt| dt.with_timezone(&chrono::Utc)),
            video.size.map(|s| s as i32)
        )
        .execute(&mut **tx)
        .await
        .map_err(|e| {
            MediaError::Internal(format!(
                "Failed to insert series video: {}",
                e
            ))
        })?;
    }

    sqlx::query!(
        "DELETE FROM series_recommendations WHERE series_id = $1",
        series_id
    )
    .execute(&mut **tx)
    .await
    .map_err(|e| {
        MediaError::Internal(format!(
            "Failed to clear series recommendations: {}",
            e
        ))
    })?;

    for recommendation in &details.recommendations {
        sqlx::query!(
            "INSERT INTO series_recommendations (series_id, recommended_tmdb_id, title) VALUES ($1, $2, $3)",
            series_id,
            recommendation.tmdb_id as i64,
            recommendation.title
        )
        .execute(&mut **tx)
        .await
        .map_err(|e| MediaError::Internal(format!("Failed to insert series recommendation: {}", e)))?;
    }

    sqlx::query!("DELETE FROM series_similar WHERE series_id = $1", series_id)
        .execute(&mut **tx)
        .await
        .map_err(|e| {
            MediaError::Internal(format!(
                "Failed to clear similar series: {}",
                e
            ))
        })?;

    for similar in &details.similar {
        sqlx::query!(
            "INSERT INTO series_similar (series_id, similar_tmdb_id, title) VALUES ($1, $2, $3)",
            series_id,
            similar.tmdb_id as i64,
            similar.title
        )
        .execute(&mut **tx)
        .await
        .map_err(|e| MediaError::Internal(format!("Failed to insert similar series: {}", e)))?;
    }

    sync_series_people(tx, series_id, &details.cast, &details.crew).await
}

async fn sync_series_people(
    tx: &mut Transaction<'_, Postgres>,
    series_id: Uuid,
    cast: &[CastMember],
    crew: &[CrewMember],
) -> Result<()> {
    let mut profile_cache: HashMap<u64, Option<Uuid>> = HashMap::new();
    let mut person_ids: HashMap<u64, Uuid> = HashMap::new();
    let mut seen_cast: HashSet<(u64, String)> = HashSet::new();
    let mut seen_crew: HashSet<(u64, String, String)> = HashSet::new();

    for member in cast {
        ensure_person_id(tx, &mut person_ids, member).await?;
    }
    for member in crew {
        ensure_person_id(tx, &mut person_ids, member).await?;
    }

    sqlx::query!("DELETE FROM series_cast WHERE series_id = $1", series_id)
        .execute(&mut **tx)
        .await
        .map_err(|e| {
            MediaError::Internal(format!("Failed to clear series cast: {}", e))
        })?;

    for member in cast {
        let character = member.character.trim().to_string();
        if !seen_cast.insert((member.id, character.clone())) {
            continue;
        }

        let person_id =
            person_ids.get(&member.id).copied().ok_or_else(|| {
                MediaError::Internal(format!(
                    "Missing person id for series cast member {}",
                    member.id
                ))
            })?;
        let profile_image_id =
            ensure_profile_image_id(tx, &mut profile_cache, person_id, member)
                .await?;
        sqlx::query!(
            r#"INSERT INTO series_cast (
                series_id, person_tmdb_id, person_id, credit_id, character, total_episode_count, order_index, profile_image_id
            ) VALUES ($1, $2, $3, $4, $5, $6, $7, $8)
            ON CONFLICT (series_id, person_tmdb_id, character) DO NOTHING"#,
            series_id,
            member.id as i64,
            person_id,
            member.credit_id.clone(),
            &character,
            member.total_episode_count.map(|v| v as i32),
            member.order as i32,
            profile_image_id
        )
        .execute(&mut **tx)
        .await
        .map_err(|e| MediaError::Internal(format!("Failed to insert series cast member: {}", e)))?;
        sqlx::query!("UPDATE series_cast SET episode_count=$1 WHERE series_id=$2 AND person_tmdb_id=$3 AND character=$4" , member.episode_count.map(|v| v as i32), series_id, member.id as i64, &character)
            .execute(&mut **tx).await.map_err(|e| MediaError::Internal(format!("Failed to store role count: {e}")))?;
    }

    sqlx::query!("DELETE FROM series_crew WHERE series_id = $1", series_id)
        .execute(&mut **tx)
        .await
        .map_err(|e| {
            MediaError::Internal(format!("Failed to clear series crew: {}", e))
        })?;

    for member in crew {
        let department = member.department.trim().to_string();
        let job = member.job.trim().to_string();
        if !seen_crew.insert((member.id, department.clone(), job.clone())) {
            continue;
        }

        let person_id =
            person_ids.get(&member.id).copied().ok_or_else(|| {
                MediaError::Internal(format!(
                    "Missing person id for series crew member {}",
                    member.id
                ))
            })?;
        sqlx::query!(
            r#"INSERT INTO series_crew (
                series_id, person_tmdb_id, person_id, credit_id, department, job
            ) VALUES ($1, $2, $3, $4, $5, $6)
            ON CONFLICT (series_id, person_tmdb_id, department, job) DO NOTHING"#,
            series_id,
            member.id as i64,
            person_id,
            member.credit_id.clone(),
            &department,
            &job
        )
        .execute(&mut **tx)
        .await
        .map_err(|e| MediaError::Internal(format!("Failed to insert series crew member: {}", e)))?;
        sqlx::query!("UPDATE series_crew SET episode_count=$1,total_episode_count=$2 WHERE series_id=$3 AND person_tmdb_id=$4 AND department=$5 AND job=$6" , member.episode_count.map(|v| v as i32), member.total_episode_count.map(|v| v as i32), series_id, member.id as i64, &department, &job)
            .execute(&mut **tx).await.map_err(|e| MediaError::Internal(format!("Failed to store job count: {e}")))?;
    }

    Ok(())
}

async fn sync_episode_child_tables(
    tx: &mut Transaction<'_, Postgres>,
    episode_id: Uuid,
    details: &EpisodeDetails,
) -> Result<()> {
    let mut profile_cache: HashMap<u64, Option<Uuid>> = HashMap::new();
    let mut person_ids: HashMap<u64, Uuid> = HashMap::new();

    sqlx::query!(
        "DELETE FROM episode_keywords WHERE episode_id = $1",
        episode_id
    )
    .execute(&mut **tx)
    .await
    .map_err(|e| {
        MediaError::Internal(format!("Failed to clear episode keywords: {}", e))
    })?;

    for keyword in &details.keywords {
        sqlx::query!(
            "INSERT INTO episode_keywords (episode_id, keyword_id, name) VALUES ($1, $2, $3)",
            episode_id,
            keyword.id as i64,
            keyword.name
        )
        .execute(&mut **tx)
        .await
        .map_err(|e| MediaError::Internal(format!("Failed to insert episode keyword: {}", e)))?;
    }

    sqlx::query!(
        "DELETE FROM episode_videos WHERE episode_id = $1",
        episode_id
    )
    .execute(&mut **tx)
    .await
    .map_err(|e| {
        MediaError::Internal(format!("Failed to clear episode videos: {}", e))
    })?;

    for video in &details.videos {
        sqlx::query!(
            r#"INSERT INTO episode_videos (
                episode_id, video_key, site, name, video_type, official,
                iso_639_1, iso_3166_1, published_at, size
            ) VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10)"#,
            episode_id,
            video.key,
            video.site,
            video.name,
            video.video_type,
            video.official,
            video.iso_639_1,
            video.iso_3166_1,
            video
                .published_at
                .as_ref()
                .and_then(|d| chrono::DateTime::parse_from_rfc3339(d).ok())
                .map(|dt| dt.with_timezone(&chrono::Utc)),
            video.size.map(|s| s as i32)
        )
        .execute(&mut **tx)
        .await
        .map_err(|e| {
            MediaError::Internal(format!(
                "Failed to insert episode video: {}",
                e
            ))
        })?;
    }

    sqlx::query!(
        "DELETE FROM episode_translations WHERE episode_id = $1",
        episode_id
    )
    .execute(&mut **tx)
    .await
    .map_err(|e| {
        MediaError::Internal(format!(
            "Failed to clear episode translations: {}",
            e
        ))
    })?;

    for translation in &details.translations {
        sqlx::query!(
            r#"INSERT INTO episode_translations (
                episode_id, iso_3166_1, iso_639_1, name, english_name,
                title, overview, homepage, tagline
            ) VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9)"#,
            episode_id,
            translation.iso_3166_1,
            translation.iso_639_1,
            translation.name,
            translation.english_name,
            translation.title,
            translation.overview,
            translation.homepage,
            translation.tagline
        )
        .execute(&mut **tx)
        .await
        .map_err(|e| {
            MediaError::Internal(format!(
                "Failed to insert episode translation: {}",
                e
            ))
        })?;
    }

    sqlx::query!(
        "DELETE FROM episode_content_ratings WHERE episode_id = $1",
        episode_id
    )
    .execute(&mut **tx)
    .await
    .map_err(|e| {
        MediaError::Internal(format!(
            "Failed to clear episode content ratings: {}",
            e
        ))
    })?;

    for rating in &details.content_ratings {
        sqlx::query!(
            "INSERT INTO episode_content_ratings (episode_id, iso_3166_1, rating, rating_system, descriptors) VALUES ($1, $2, $3, $4, $5)",
            episode_id,
            rating.iso_3166_1,
            rating.rating,
            rating.rating_system,
            &rating.descriptors
        )
        .execute(&mut **tx)
        .await
        .map_err(|e| MediaError::Internal(format!("Failed to insert episode content rating: {}", e)))?;
    }

    for member in details.cast.iter().chain(&details.guest_stars) {
        ensure_person_id(tx, &mut person_ids, member).await?;
    }
    for member in &details.crew {
        ensure_person_id(tx, &mut person_ids, member).await?;
    }

    sqlx::query!("DELETE FROM episode_cast WHERE episode_id = $1", episode_id)
        .execute(&mut **tx)
        .await
        .map_err(|e| {
            MediaError::Internal(format!("Failed to clear episode cast: {}", e))
        })?;

    for member in &details.cast {
        let person_id =
            person_ids.get(&member.id).copied().ok_or_else(|| {
                MediaError::Internal(format!(
                    "Missing person id for episode cast member {}",
                    member.id
                ))
            })?;
        let profile_image_id =
            ensure_profile_image_id(tx, &mut profile_cache, person_id, member)
                .await?;
        sqlx::query!(
            "INSERT INTO episode_cast (episode_id, person_tmdb_id, person_id, credit_id, character, order_index, profile_image_id) VALUES ($1, $2, $3, $4, $5, $6, $7)",
            episode_id,
            member.id as i64,
            person_id,
            member.credit_id.clone(),
            member.character,
            member.order as i32,
            profile_image_id
        )
        .execute(&mut **tx)
        .await
        .map_err(|e| MediaError::Internal(format!("Failed to insert episode cast: {}", e)))?;
    }

    sqlx::query!(
        "DELETE FROM episode_guest_stars WHERE episode_id = $1",
        episode_id
    )
    .execute(&mut **tx)
    .await
    .map_err(|e| {
        MediaError::Internal(format!(
            "Failed to clear episode guest stars: {}",
            e
        ))
    })?;

    for member in &details.guest_stars {
        let person_id =
            person_ids.get(&member.id).copied().ok_or_else(|| {
                MediaError::Internal(format!(
                    "Missing person id for episode guest star {}",
                    member.id
                ))
            })?;
        let profile_image_id =
            ensure_profile_image_id(tx, &mut profile_cache, person_id, member)
                .await?;
        sqlx::query!(
            "INSERT INTO episode_guest_stars (episode_id, person_tmdb_id, person_id, credit_id, character, order_index, profile_image_id) VALUES ($1, $2, $3, $4, $5, $6, $7)",
            episode_id,
            member.id as i64,
            person_id,
            member.credit_id.clone(),
            member.character,
            member.order as i32,
            profile_image_id
        )
        .execute(&mut **tx)
        .await
        .map_err(|e| MediaError::Internal(format!("Failed to insert episode guest star: {}", e)))?;
    }

    sqlx::query!("DELETE FROM episode_crew WHERE episode_id = $1", episode_id)
        .execute(&mut **tx)
        .await
        .map_err(|e| {
            MediaError::Internal(format!("Failed to clear episode crew: {}", e))
        })?;

    for member in &details.crew {
        let person_id =
            person_ids.get(&member.id).copied().ok_or_else(|| {
                MediaError::Internal(format!(
                    "Missing person id for episode crew member {}",
                    member.id
                ))
            })?;
        sqlx::query!(
            "INSERT INTO episode_crew (episode_id, person_tmdb_id, person_id, credit_id, department, job) VALUES ($1, $2, $3, $4, $5, $6)",
            episode_id,
            member.id as i64,
            person_id,
            member.credit_id.clone(),
            member.department,
            member.job
        )
        .execute(&mut **tx)
        .await
        .map_err(|e| MediaError::Internal(format!("Failed to insert episode crew: {}", e)))?;
    }

    Ok(())
}

async fn ensure_person_id(
    tx: &mut Transaction<'_, Postgres>,
    cache: &mut HashMap<u64, Uuid>,
    member: &impl PersonLike,
) -> Result<Uuid> {
    if let Some(existing) = cache.get(&member.id()).copied() {
        return Ok(existing);
    }

    let person_id = upsert_person(tx, member.id(), member).await?;
    cache.insert(member.id(), person_id);
    Ok(person_id)
}

async fn upsert_person(
    tx: &mut Transaction<'_, Postgres>,
    tmdb_id: u64,
    member: &impl PersonLike,
) -> Result<Uuid> {
    let gender = member.gender().map(|g| g as i16);
    let record = sqlx::query!(
        r#"
        INSERT INTO persons (
            tmdb_id, name, original_name, gender, known_for_department, profile_path,
            adult, popularity, biography, birthday, deathday, place_of_birth, homepage,
            imdb_id, facebook_id, instagram_id, twitter_id, wikidata_id, tiktok_id, youtube_id
        )
        VALUES (
            $1, $2, $3, $4, $5, $6,
            $7, $8, $9, $10, $11, $12, $13,
            $14, $15, $16, $17, $18, $19, $20
        )
        ON CONFLICT (tmdb_id) DO UPDATE SET
            name = EXCLUDED.name,
            original_name = EXCLUDED.original_name,
            gender = EXCLUDED.gender,
            known_for_department = EXCLUDED.known_for_department,
            profile_path = EXCLUDED.profile_path,
            adult = EXCLUDED.adult,
            popularity = EXCLUDED.popularity,
            imdb_id = EXCLUDED.imdb_id,
            facebook_id = EXCLUDED.facebook_id,
            instagram_id = EXCLUDED.instagram_id,
            twitter_id = EXCLUDED.twitter_id,
            wikidata_id = EXCLUDED.wikidata_id,
            tiktok_id = EXCLUDED.tiktok_id,
            youtube_id = EXCLUDED.youtube_id,
            updated_at = NOW()
        RETURNING id
        "#,
        tmdb_id as i64,
        member.name(),
        member.original_name(),
        gender,
        member.known_for_department(),
        member.profile_path(),
        member.adult(),
        member.popularity(),
        None::<String>,
        None::<chrono::NaiveDate>,
        None::<chrono::NaiveDate>,
        None::<String>,
        None::<String>,
        member.external_ids().imdb_id.clone(),
        member.external_ids().facebook_id.clone(),
        member.external_ids().instagram_id.clone(),
        member.external_ids().twitter_id.clone(),
        member.external_ids().wikidata_id.clone(),
        member.external_ids().tiktok_id.clone(),
        member.external_ids().youtube_id.clone()
    )
    .fetch_one(&mut **tx)
    .await
    .map_err(|e| MediaError::Internal(format!("Failed to upsert person {}: {}", tmdb_id, e)))?;

    let person_id = record.id;
    sqlx::query!("DELETE FROM person_aliases WHERE person_id = $1", person_id)
        .execute(&mut **tx)
        .await
        .map_err(|e| {
            MediaError::Internal(format!(
                "Failed to clear person aliases: {}",
                e
            ))
        })?;

    for alias in member.aliases() {
        sqlx::query!(
            "INSERT INTO person_aliases (tmdb_id, person_id, alias) VALUES ($1, $2, $3)",
            tmdb_id as i64,
            person_id,
            alias
        )
        .execute(&mut **tx)
        .await
        .map_err(|e| {
            MediaError::Internal(format!(
                "Failed to insert person alias: {}",
                e
            ))
        })?;
    }

    Ok(person_id)
}

/// Helper trait to provide shared accessors for cast/crew data.
trait PersonLike {
    fn id(&self) -> u64;
    fn name(&self) -> String;
    fn original_name(&self) -> Option<String>;
    fn known_for_department(&self) -> Option<String>;
    fn profile_path(&self) -> Option<String>;
    fn gender(&self) -> Option<u8>;
    fn adult(&self) -> Option<bool>;
    fn popularity(&self) -> Option<f32>;
    fn external_ids(&self) -> &PersonExternalIds;
    fn aliases(&self) -> &[String];
}

impl PersonLike for CastMember {
    fn id(&self) -> u64 {
        self.id
    }
    fn name(&self) -> String {
        self.name.clone()
    }
    fn original_name(&self) -> Option<String> {
        self.original_name.clone()
    }
    fn known_for_department(&self) -> Option<String> {
        self.known_for_department.clone()
    }
    fn profile_path(&self) -> Option<String> {
        self.profile_path.clone()
    }
    fn gender(&self) -> Option<u8> {
        self.gender
    }
    fn adult(&self) -> Option<bool> {
        self.adult
    }
    fn popularity(&self) -> Option<f32> {
        self.popularity
    }
    fn external_ids(&self) -> &PersonExternalIds {
        &self.external_ids
    }
    fn aliases(&self) -> &[String] {
        &self.also_known_as
    }
}

impl PersonLike for CrewMember {
    fn id(&self) -> u64 {
        self.id
    }
    fn name(&self) -> String {
        self.name.clone()
    }
    fn original_name(&self) -> Option<String> {
        self.original_name.clone()
    }
    fn known_for_department(&self) -> Option<String> {
        self.known_for_department.clone()
    }
    fn profile_path(&self) -> Option<String> {
        self.profile_path.clone()
    }
    fn gender(&self) -> Option<u8> {
        self.gender
    }
    fn adult(&self) -> Option<bool> {
        self.adult
    }
    fn popularity(&self) -> Option<f32> {
        self.popularity
    }
    fn external_ids(&self) -> &PersonExternalIds {
        &self.external_ids
    }
    fn aliases(&self) -> &[String] {
        &self.also_known_as
    }
}

/// Store or update media file row. Unless it `comes` from another library, that
/// one keeps what it has.
async fn store_media_file(
    tx: &mut Transaction<'_, Postgres>,
    media_file: &MediaFile,
    comes: bool,
) -> Result<Uuid> {
    let technical_metadata = media_file
        .media_file_metadata
        .as_ref()
        .map(serde_json::to_value)
        .transpose()
        .map_err(|e| {
            MediaError::InvalidMedia(format!(
                "Failed to serialize metadata: {}",
                e
            ))
        })?;

    let parsed_info = technical_metadata
        .as_ref()
        .and_then(|m| m.get("parsed_info"))
        .cloned();

    let file_path_str = media_file.path.to_string_lossy().to_string();

    let media_type: VideoMediaType = media_file.media_id.media_type();

    let actual = sqlx::query!(
        r#"
        INSERT INTO media_files (
            id, media_id, media_type, library_id, file_path, filename, file_size, created_at,
            technical_metadata, parsed_info
        )
        VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10)
        ON CONFLICT (file_path) DO UPDATE SET
            filename = EXCLUDED.filename,
            file_size = EXCLUDED.file_size,
            technical_metadata = EXCLUDED.technical_metadata,
            parsed_info = EXCLUDED.parsed_info,
            updated_at = NOW()
        RETURNING id, library_id
        "#,
        media_file.id,
        media_file.media_id.as_uuid(),
        media_type as VideoMediaType,
        media_file.library_id.as_uuid(),
        file_path_str,
        media_file.filename,
        media_file.size as i64,
        media_file.created_at,
        technical_metadata,
        parsed_info
    )
    .fetch_one(&mut **tx)
    .await
    .map_err(|e| {
        MediaError::Internal(format!("Failed to upsert media file: {}", e))
    })?;
    let actual_id = actual.id;
    if !comes && actual.library_id != media_file.library_id.to_uuid() {
        return Err(MediaError::Conflict(ANOTHER_LIBRARY_HAS_IT.into()));
    }
    let is_trailer = sqlx::query_scalar!(
        r#"SELECT EXISTS (
               SELECT FROM ferrex.trailers WHERE file_id = $1
           ) AS "is_trailer!""#,
        actual_id,
    )
    .fetch_one(&mut **tx)
    .await?;
    if is_trailer {
        return Err(MediaError::Conflict(IS_A_TRAILER.into()));
    }

    sqlx::query!(
        r#"
        UPDATE media_files
        SET is_available = TRUE,
            tombstoned_at = NULL,
            tombstone_reason = NULL,
            missing_since = NULL,
            updated_at = NOW()
        WHERE id = $1
        "#,
        actual_id
    )
    .execute(&mut **tx)
    .await
    .map_err(|e| {
        MediaError::Internal(format!(
            "Failed to mark media file available after upsert: {}",
            e
        ))
    })?;

    Ok(actual_id)
}

#[derive(Debug, Clone, Copy)]
struct CanonicalMovieReferenceRow {
    id: Uuid,
    batch_id: i64,
}

#[derive(Debug, Clone, Copy)]
struct CanonicalMovieReference {
    id: MovieID,
    batch_id: i64,
}

/// A path-bound film stays in its own library. Never relabel somebody
/// else's file, a trailer, a corrected film or a provider match.
async fn store_local_film(
    tx: &mut Transaction<'_, Postgres>,
    movie: &MovieReference,
) -> Result<MovieID> {
    if movie.file.library_id != movie.library_id
        || movie.file.media_id != MediaID::Movie(movie.id)
    {
        return Err(retitled::changed());
    }
    let file = store_media_file(tx, &movie.file, false).await?;
    retitled::film::chosen(tx, movie).await?;
    let id = movie.id.to_uuid();
    let library = movie.library_id.to_uuid();
    let canonical=sqlx::query_as!(CanonicalMovieReferenceRow,r#"
        INSERT INTO ferrex.movie_references AS saved (id,library_id,file_id,tmdb_id,title,theme_color,local_watch_id)
        SELECT $1,$2,$3,NULL,$4::text,$5,ferrex.local_subject($1)
          FROM ferrex.media_files f JOIN ferrex.libraries l ON l.id=f.library_id
         WHERE f.id=$3 AND f.library_id=$2 AND f.media_type='movie' AND f.media_id=$1
           AND l.enabled AND l.library_type='movies' AND l.anime_profile AND l.private_owner_id IS NULL
           AND current_setting('ferrex.catalog_anime',true)='on'
           AND ferrex.hold_local_verdict($2,$1,'film',$4)
           AND NOT EXISTS (SELECT FROM ferrex.movie_references other WHERE other.file_id=$3 AND other.id<>$1)
        ON CONFLICT (id) DO UPDATE SET title=excluded.title,updated_at=now()
          WHERE saved.library_id=excluded.library_id AND saved.file_id=excluded.file_id
            AND saved.tmdb_id IS NULL AND saved.local_watch_id=excluded.local_watch_id
        RETURNING id,batch_id"#,id,library,file,movie.title.as_str(),movie.theme_color.as_deref())
        .fetch_optional(&mut **tx).await?.ok_or_else(retitled::changed)?;
    persist_movie_metadata(
        tx,
        MovieID(canonical.id),
        0,
        &movie.details,
        &library,
        canonical.batch_id,
    )
    .await?;
    crate::database::repositories::match_verdicts::attachments::reapply(
        tx,
        library,
        canonical.id,
        true,
    )
    .await?;
    Ok(MovieID(canonical.id))
}

async fn upsert_tmdb_movie_reference(
    tx: &mut Transaction<'_, Postgres>,
    movie: &MovieReference,
    id: Uuid,
    file_id: Uuid,
) -> Result<CanonicalMovieReference> {
    let canonical = sqlx::query_as!(
        CanonicalMovieReferenceRow,
        r#"
        INSERT INTO movie_references (id, library_id, file_id, tmdb_id, title, theme_color)
        VALUES ($1, $2, $3, $4, $5, $6)
        ON CONFLICT (tmdb_id, library_id) DO UPDATE SET
            file_id = ferrex.file_that_plays(
                movie_references.file_id, EXCLUDED.file_id),
            title = EXCLUDED.title,
            theme_color = EXCLUDED.theme_color,
            updated_at = NOW()
        RETURNING id, batch_id
        "#,
        id,
        movie.library_id.as_uuid(),
        file_id,
        movie.tmdb_id as i64,
        movie.title.as_str(),
        movie.theme_color.as_deref()
    )
    .fetch_one(&mut **tx)
    .await
    .map_err(|e| MediaError::Internal(format!("Failed to store movie reference: {}", e)))?;

    Ok(CanonicalMovieReference {
        id: MovieID::from(canonical.id),
        batch_id: canonical.batch_id,
    })
}

pub(crate) async fn upsert_series(
    tx: &mut Transaction<'_, Postgres>,
    series: &Series,
    id: Uuid,
) -> Result<SeriesID> {
    write_series(tx, series, id, false).await
}

async fn write_series(
    tx: &mut Transaction<'_, Postgres>,
    series: &Series,
    id: Uuid,
    reviewed: bool,
) -> Result<SeriesID> {
    let tmdb_id = if series.tmdb_id == 0 {
        None
    } else {
        Some(series.tmdb_id as i64)
    };

    let result_id = if let Some(tmdb_value) = tmdb_id {
        let row = sqlx::query!(
            r#"
            INSERT INTO series (
                id,
                library_id,
                tmdb_id,
                title,
                theme_color,
                created_at
            )
            VALUES ($1, $2, $3, $4, $5, $6)
            ON CONFLICT (tmdb_id, library_id) WHERE (tmdb_id IS NOT NULL) DO UPDATE SET
                title = EXCLUDED.title,
                theme_color = EXCLUDED.theme_color,
                updated_at = NOW()
            RETURNING id
            "#,
            id,
            series.library_id.as_uuid(),
            tmdb_value,
            series.title.as_str(),
            series.theme_color.as_deref(),
            series.created_at
        )
        .fetch_one(&mut **tx)
        .await
        .map_err(|e: sqlx::Error| {
            MediaError::Internal(format!("Failed to upsert series: {}", e))
        })?;

        row.id
    } else {
        let row = sqlx::query!(
            r#"
            INSERT INTO series (id, library_id, tmdb_id, title, theme_color, created_at, local_watch_id)
            SELECT $1, $2, NULL, $3::text, $4, $5,
                CASE WHEN $6::boolean THEN ferrex.local_subject($1) END
              FROM ferrex.libraries l
             WHERE l.id=$2 AND (
                (NOT $6 AND NOT l.anime_profile) OR
                ($6 AND current_setting('ferrex.catalog_anime',true)='on'
                    AND l.enabled AND l.library_type='tvshows' AND l.anime_profile
                    AND l.private_owner_id IS NULL
                    AND ferrex.hold_local_verdict($2,$1,'series',$3)))
            ON CONFLICT (id) DO UPDATE SET
                title = EXCLUDED.title,
                theme_color = EXCLUDED.theme_color,
                local_watch_id = coalesce(series.local_watch_id, EXCLUDED.local_watch_id),
                updated_at = NOW()
            WHERE series.library_id=EXCLUDED.library_id AND series.tmdb_id IS NULL
              AND series.local_watch_id IS NOT DISTINCT FROM EXCLUDED.local_watch_id
            RETURNING id
            "#,
            id,
            series.library_id.as_uuid(),
            series.title.as_str(),
            series.theme_color.as_deref(),
            series.created_at,
            reviewed,
        )
        .fetch_optional(&mut **tx)
        .await?
        .ok_or_else(retitled::changed)?;

        row.id
    };

    Ok(SeriesID(result_id))
}

async fn upsert_season_reference(
    tx: &mut Transaction<'_, Postgres>,
    season: &SeasonReference,
) -> Result<SeasonID> {
    // Avoid needless write-amplification: in scans we may upsert the same season reference
    // multiple times. Only update when a value actually changes, or when we can fill in
    // a previously-missing theme color.
    //
    // Note: `theme_color` may be persisted as an empty string by older paths, so treat
    // empty as missing (via NULLIF).
    let maybe_id = sqlx::query_scalar!(
        r#"
        INSERT INTO season_references (
            id,
            season_number,
            series_id,
            library_id,
            tmdb_series_id,
            created_at,
            theme_color
        )
        VALUES ($1, $2, $3, $4, $5, $6, $7)
        ON CONFLICT (series_id, season_number) DO UPDATE SET
            tmdb_series_id = EXCLUDED.tmdb_series_id,
            theme_color = COALESCE(NULLIF(season_references.theme_color, ''), EXCLUDED.theme_color)
        WHERE
            season_references.tmdb_series_id IS DISTINCT FROM EXCLUDED.tmdb_series_id
            OR (
                COALESCE(NULLIF(season_references.theme_color, ''), NULL) IS NULL
                AND EXCLUDED.theme_color IS NOT NULL
                AND EXCLUDED.theme_color <> ''
            )
        RETURNING season_references.id
        "#,
        season.id.to_uuid(),
        season.season_number.value() as i32,
        season.series_id.to_uuid(),
        season.library_id.as_uuid(),
        (season.tmdb_series_id>0).then_some(season.tmdb_series_id as i64),
        season.created_at,
        season.theme_color.clone()
    )
    .fetch_optional(&mut **tx)
    .await
    .map_err(|e| {
        MediaError::Internal(format!(
            "Failed to upsert season reference: {}",
            e
        ))
    })?;

    let id = match maybe_id {
        Some(id) => id,
        None => {
            // Conflict occurred but no update was necessary; fetch the existing id.
            sqlx::query_scalar!(
                r#"
                SELECT id
                FROM season_references
                WHERE series_id = $1
                  AND season_number = $2
                "#,
                season.series_id.to_uuid(),
                season.season_number.value() as i32
            )
            .fetch_one(&mut **tx)
            .await
            .map_err(|e| {
                MediaError::Internal(format!(
                    "Failed to fetch existing season reference id: {}",
                    e
                ))
            })?
        }
    };

    Ok(SeasonID(id))
}

fn hydrate_media_file_row(
    row: &impl MediaFileRow,
    media_id: MediaID,
) -> Result<MediaFile> {
    let media_file_metadata = row.technical_metadata().cloned();
    let parsed = media_file_metadata.as_ref().and_then(|tm| {
        serde_json::from_value::<MediaFileMetadata>(tm.clone()).ok()
    });

    let library_id = LibraryId(row.library_id());

    Ok(MediaFile {
        id: row.file_id(),
        media_id,
        path: std::path::PathBuf::from(row.file_path()),
        filename: row.filename().to_string(),
        size: row.file_size() as u64,
        discovered_at: row.file_discovered_at(),
        created_at: row.file_created_at(),
        media_file_metadata: parsed,
        library_id,
    })
}

async fn load_series_details(
    pool: &PgPool,
    series_id: Uuid,
) -> Result<EnhancedSeriesDetails> {
    if let Some(details) =
        load_metadata_snapshot(pool, "series", series_id).await?
    {
        return Ok(details);
    }
    let metadata = sqlx::query!(
        r#"SELECT
                tmdb_id,
                name,
                original_name,
                overview,
                first_air_date,
                last_air_date,
                number_of_seasons,
                number_of_episodes,
                vote_average,
                vote_count,
                popularity,
                primary_content_rating,
                homepage,
                status,
                tagline,
                in_production,
                poster_path,
                backdrop_path,
                primary_poster_image_id,
                primary_backdrop_image_id,
                logo_path,
                imdb_id,
                tvdb_id,
                facebook_id,
                instagram_id,
                twitter_id,
                wikidata_id,
                tiktok_id,
                youtube_id
            FROM series_metadata
            WHERE series_id = $1"#,
        series_id
    )
    .fetch_optional(pool)
    .await
    .map_err(|e| {
        MediaError::Internal(format!("Failed to load series metadata: {}", e))
    })?;

    let Some(row) = metadata else {
        return Err(MediaError::NotFound(format!(
            "Series metadata not found for id {:#?}",
            series_id
        )));
    };

    let genres = sqlx::query!(
        "SELECT genre_id, name FROM series_genres WHERE series_id = $1",
        series_id
    )
    .fetch_all(pool)
    .await
    .map_err(|e| {
        MediaError::Internal(format!("Failed to load series genres: {}", e))
    })?
    .into_iter()
    .map(|record| GenreInfo {
        id: record.genre_id as u64,
        name: record.name,
    })
    .collect();

    let origin_countries = sqlx::query!(
        "SELECT iso_3166_1 FROM series_origin_countries WHERE series_id = $1",
        series_id
    )
    .fetch_all(pool)
    .await
    .map_err(|e| {
        MediaError::Internal(format!(
            "Failed to load series origin countries: {}",
            e
        ))
    })?
    .into_iter()
    .map(|record| record.iso_3166_1)
    .collect();

    let spoken_languages = sqlx::query!(
        "SELECT iso_639_1, name FROM series_spoken_languages WHERE series_id = $1",
        series_id
    )
    .fetch_all(pool)
    .await
    .map_err(|e| MediaError::Internal(format!("Failed to load series spoken languages: {}", e)))?
    .into_iter()
    .map(|record| SpokenLanguage {
        iso_639_1: record.iso_639_1,
        name: record.name,
    })
    .collect();

    let production_companies = sqlx::query!(
        "SELECT company_id, name, origin_country FROM series_production_companies
         WHERE series_id = $1 ORDER BY name, company_id",
        series_id
    )
    .fetch_all(pool)
    .await
    .map_err(|e| MediaError::Internal(format!("Failed to load series production companies: {}", e)))?
    .into_iter()
    .map(|record| ProductionCompany {
        id: record.company_id.unwrap_or_default() as u64,
        name: record.name,
        origin_country: record.origin_country,
    })
    .collect();

    let production_countries = sqlx::query!(
        "SELECT iso_3166_1, name FROM series_production_countries WHERE series_id = $1",
        series_id
    )
    .fetch_all(pool)
    .await
    .map_err(|e| {
        MediaError::Internal(format!("Failed to load series production countries: {}", e))
    })?
    .into_iter()
    .map(|record| ProductionCountry {
        iso_3166_1: record.iso_3166_1,
        name: record.name,
    })
    .collect();

    let networks = sqlx::query!(
        "SELECT network_id, name, origin_country FROM series_networks WHERE series_id = $1",
        series_id
    )
    .fetch_all(pool)
    .await
    .map_err(|e| MediaError::Internal(format!("Failed to load series networks: {}", e)))?
    .into_iter()
    .map(|record| NetworkInfo {
        id: record.network_id as u64,
        name: record.name,
        origin_country: record.origin_country,
    })
    .collect();

    let content_ratings = sqlx::query!(
        "SELECT iso_3166_1, rating, rating_system, descriptors FROM series_content_ratings WHERE series_id = $1",
        series_id
    )
    .fetch_all(pool)
    .await
    .map_err(|e| MediaError::Internal(format!("Failed to load series content ratings: {}", e)))?
    .into_iter()
    .map(|record| ContentRating {
        iso_3166_1: record.iso_3166_1,
        rating: record.rating,
        rating_system: record.rating_system,
        descriptors: record.descriptors.unwrap_or_default(),
    })
    .collect();

    let keywords = sqlx::query!(
        "SELECT keyword_id, name FROM series_keywords WHERE series_id = $1",
        series_id
    )
    .fetch_all(pool)
    .await
    .map_err(|e| {
        MediaError::Internal(format!("Failed to load series keywords: {}", e))
    })?
    .into_iter()
    .map(|record| Keyword {
        id: record.keyword_id as u64,
        name: record.name,
    })
    .collect();

    let videos = sqlx::query!(
        r#"SELECT video_key, site, name, video_type, official, iso_639_1, iso_3166_1, published_at, size
            FROM series_videos WHERE series_id = $1"#,
        series_id
    )
    .fetch_all(pool)
    .await
    .map_err(|e| MediaError::Internal(format!("Failed to load series videos: {}", e)))?
    .into_iter()
    .map(|record| Video {
        key: record.video_key,
        name: record.name,
        site: record.site,
        video_type: record.video_type,
        official: record.official,
        iso_639_1: record.iso_639_1,
        iso_3166_1: record.iso_3166_1,
        published_at: record
            .published_at
            .map(|dt| dt.with_timezone(&chrono::Utc).to_rfc3339()),
        size: record.size.map(|s| s as u32),
    })
    .collect();

    let translations = sqlx::query!(
        r#"SELECT iso_3166_1, iso_639_1, name, english_name, title, overview, homepage, tagline
            FROM series_translations WHERE series_id = $1"#,
        series_id
    )
    .fetch_all(pool)
    .await
    .map_err(|e| MediaError::Internal(format!("Failed to load series translations: {}", e)))?
    .into_iter()
    .map(|record| Translation {
        iso_3166_1: record.iso_3166_1,
        iso_639_1: record.iso_639_1,
        name: record.name,
        english_name: record.english_name,
        title: record.title,
        overview: record.overview,
        homepage: record.homepage,
        tagline: record.tagline,
    })
    .collect();

    let episode_groups = sqlx::query!(
        "SELECT group_id, name, description, group_type FROM series_episode_groups WHERE series_id = $1",
        series_id
    )
    .fetch_all(pool)
    .await
    .map_err(|e| MediaError::Internal(format!("Failed to load series episode groups: {}", e)))?
    .into_iter()
    .map(|record| EpisodeGroupMembership {
        id: record.group_id,
        name: record.name,
        description: record.description,
        group_type: record.group_type,
    })
    .collect();

    let recommendations = sqlx::query!(
        "SELECT recommended_tmdb_id, title FROM series_recommendations WHERE series_id = $1",
        series_id
    )
    .fetch_all(pool)
    .await
    .map_err(|e| MediaError::Internal(format!("Failed to load series recommendations: {}", e)))?
    .into_iter()
    .map(|record| RelatedMediaRef {
        tmdb_id: record.recommended_tmdb_id as u64,
        title: record.title,
    })
    .collect();

    let similar = sqlx::query!(
        "SELECT similar_tmdb_id, title FROM series_similar WHERE series_id = $1",
        series_id
    )
    .fetch_all(pool)
    .await
    .map_err(|e| MediaError::Internal(format!("Failed to load similar series: {}", e)))?
    .into_iter()
    .map(|record| RelatedMediaRef {
        tmdb_id: record.similar_tmdb_id as u64,
        title: record.title,
    })
    .collect();

    let cast = load_series_cast(pool, series_id).await?;
    let crew = load_series_crew(pool, series_id).await?;

    let primary_poster_iid = row.primary_poster_image_id;
    let primary_backdrop_iid = row.primary_backdrop_image_id;

    let details = EnhancedSeriesDetails {
        episode_run_time: Vec::new(),
        original_language: None,
        metadata_coverage: Vec::new(),
        id: row.tmdb_id.unwrap_or_default() as u64,
        name: row.name.clone(),
        original_name: row.original_name.clone(),
        overview: row.overview.clone(),
        first_air_date: row.first_air_date.map(|d| d.to_string()),
        last_air_date: row.last_air_date.map(|d| d.to_string()),
        number_of_seasons: row.number_of_seasons.map(|n| n as u16),
        number_of_episodes: row.number_of_episodes.map(|n| n as u16),
        available_seasons: None,
        available_episodes: None,
        vote_average: row.vote_average,
        vote_count: row.vote_count.map(|v| v as u32),
        popularity: row.popularity,
        content_rating: row.primary_content_rating.clone(),
        content_ratings,
        release_dates: Vec::new(),
        genres,
        networks,
        origin_countries,
        spoken_languages,
        production_companies,
        production_countries,
        homepage: row.homepage.clone(),
        status: row.status.clone(),
        tagline: row.tagline.clone(),
        in_production: row.in_production,
        poster_path: row.poster_path.clone(),
        backdrop_path: row.backdrop_path.clone(),
        logo_path: row.logo_path.clone(),
        primary_poster_iid,
        primary_backdrop_iid,
        images: MediaImages::default(),
        cast,
        crew,
        videos,
        keywords,
        external_ids: ExternalIds {
            imdb_id: row.imdb_id.clone(),
            tvdb_id: row.tvdb_id.map(|id| id as u32),
            facebook_id: row.facebook_id.clone(),
            instagram_id: row.instagram_id.clone(),
            twitter_id: row.twitter_id.clone(),
            wikidata_id: row.wikidata_id.clone(),
            tiktok_id: row.tiktok_id.clone(),
            youtube_id: row.youtube_id.clone(),
            freebase_id: None,
            freebase_mid: None,
        },
        alternative_titles: Vec::new(),
        translations,
        episode_groups,
        recommendations,
        similar,
    };

    Ok(details)
}

async fn load_movie_details(
    pool: &PgPool,
    movie_id: Uuid,
) -> Result<EnhancedMovieDetails> {
    if let Some(details) =
        load_metadata_snapshot(pool, "movie", movie_id).await?
    {
        return Ok(details);
    }
    let metadata = sqlx::query!(
        r#"
        SELECT * FROM movie_metadata WHERE movie_id = $1
        "#,
        movie_id
    )
    .fetch_optional(pool)
    .await
    .map_err(|e| {
        MediaError::Internal(format!("Failed to load movie metadata: {}", e))
    })?;

    let Some(row) = metadata else {
        return Err(MediaError::NotFound(format!(
            "Movie with id {:#?} not found",
            movie_id,
        )));
    };

    let primary_poster_iid = row.primary_poster_image_id;
    let primary_backdrop_iid = row.primary_backdrop_image_id;

    let genres = sqlx::query!(
        "SELECT genre_id, name FROM movie_genres WHERE movie_id = $1",
        movie_id
    )
    .fetch_all(pool)
    .await
    .map_err(|e| {
        MediaError::Internal(format!("Failed to load movie genres: {}", e))
    })?
    .into_iter()
    .map(|record| GenreInfo {
        id: record.genre_id as u64,
        name: record.name,
    })
    .collect();

    let spoken_languages = sqlx::query!(
        "SELECT iso_639_1, name FROM movie_spoken_languages WHERE movie_id = $1",
        movie_id
    )
    .fetch_all(pool)
    .await
    .map_err(|e| MediaError::Internal(format!("Failed to load movie languages: {}", e)))?
    .into_iter()
    .map(|record| SpokenLanguage {
        iso_639_1: record.iso_639_1,
        name: record.name,
    })
    .collect();

    let production_companies = sqlx::query!(
        "SELECT company_id, name, origin_country FROM movie_production_companies WHERE movie_id = $1",
        movie_id
    )
    .fetch_all(pool)
    .await
    .map_err(|e| MediaError::Internal(format!("Failed to load movie companies: {}", e)))?
    .into_iter()
    .map(|record| ProductionCompany {
        id: record.company_id.unwrap_or_default() as u64,
        name: record.name,
        origin_country: record.origin_country,
    })
    .collect();

    let production_countries = sqlx::query!(
        "SELECT iso_3166_1, name FROM movie_production_countries WHERE movie_id = $1",
        movie_id
    )
    .fetch_all(pool)
    .await
    .map_err(|e| MediaError::Internal(format!("Failed to load movie countries: {}", e)))?
    .into_iter()
    .map(|record| ProductionCountry {
        iso_3166_1: record.iso_3166_1,
        name: record.name,
    })
    .collect();

    let release_dates_rows = sqlx::query!(
        r#"SELECT iso_3166_1, iso_639_1, certification, release_date, release_type, note, descriptors
             FROM movie_release_dates WHERE movie_id = $1"#,
        movie_id
    )
    .fetch_all(pool)
    .await
    .map_err(|e| MediaError::Internal(format!("Failed to load movie release dates: {}", e)))?;

    let mut release_map: HashMap<String, Vec<ReleaseDateEntry>> =
        HashMap::new();
    for record in release_dates_rows {
        release_map.entry(record.iso_3166_1).or_default().push(
            ReleaseDateEntry {
                certification: record.certification,
                release_date: Some(
                    record
                        .release_date
                        .with_timezone(&chrono::Utc)
                        .to_rfc3339(),
                ),
                release_type: Some(i32::from(record.release_type)),
                note: record.note,
                iso_639_1: record.iso_639_1,
                descriptors: record.descriptors.unwrap_or_default(),
            },
        );
    }

    let release_dates: Vec<ReleaseDatesByCountry> = release_map
        .into_iter()
        .map(|(iso, entries)| ReleaseDatesByCountry {
            iso_3166_1: iso,
            release_dates: entries,
        })
        .collect();

    let content_ratings = build_movie_content_ratings(
        &release_dates,
        row.primary_certification.clone(),
    );

    let alternative_titles = sqlx::query!(
        "SELECT iso_3166_1, title, title_type FROM movie_alternative_titles WHERE movie_id = $1",
        movie_id
    )
    .fetch_all(pool)
    .await?
    .into_iter()
    .map(|record| AlternativeTitle {
        title: record.title,
        iso_3166_1: record.iso_3166_1,
        title_type: record.title_type,
    })
    .collect();

    let translations = sqlx::query!(
        r#"SELECT iso_3166_1, iso_639_1, name, english_name, title, overview, homepage, tagline
            FROM movie_translations WHERE movie_id = $1"#,
        movie_id
    )
    .fetch_all(pool)
    .await?
    .into_iter()
    .map(|record| Translation {
        iso_3166_1: record.iso_3166_1,
        iso_639_1: record.iso_639_1,
        name: record.name,
        english_name: record.english_name,
        title: record.title,
        overview: record.overview,
        homepage: record.homepage,
        tagline: record.tagline,
    })
    .collect();

    let videos = sqlx::query!(
        r#"SELECT video_key, site, name, video_type, official, iso_639_1, iso_3166_1, published_at, size
             FROM movie_videos WHERE movie_id = $1"#,
        movie_id
    )
    .fetch_all(pool)
    .await?
    .into_iter()
    .map(|record| Video {
        key: record.video_key,
        name: record.name,
        site: record.site,
        video_type: record.video_type,
        official: record.official,
        iso_639_1: record.iso_639_1,
        iso_3166_1: record.iso_3166_1,
        published_at: record
            .published_at
            .map(|dt| dt.with_timezone(&chrono::Utc).to_rfc3339()),
        size: record.size.map(|s| s as u32),
    })
    .collect();

    let keywords = sqlx::query!(
        "SELECT keyword_id, name FROM movie_keywords WHERE movie_id = $1",
        movie_id
    )
    .fetch_all(pool)
    .await?
    .into_iter()
    .map(|record| Keyword {
        id: record.keyword_id as u64,
        name: record.name,
    })
    .collect();

    let recommendations = sqlx::query!(
        "SELECT recommended_tmdb_id, title FROM movie_recommendations WHERE movie_id = $1",
        movie_id
    )
    .fetch_all(pool)
    .await?
    .into_iter()
    .map(|record| RelatedMediaRef {
        tmdb_id: record.recommended_tmdb_id as u64,
        title: record.title,
    })
    .collect();

    let similar = sqlx::query!(
        "SELECT similar_tmdb_id, title FROM movie_similar WHERE movie_id = $1",
        movie_id
    )
    .fetch_all(pool)
    .await?
    .into_iter()
    .map(|record| RelatedMediaRef {
        tmdb_id: record.similar_tmdb_id as u64,
        title: record.title,
    })
    .collect();

    let collection = sqlx::query!(
        "SELECT collection_id, name, poster_path, backdrop_path FROM movie_collection_membership WHERE movie_id = $1",
        movie_id
    )
    .fetch_optional(pool)
    .await?
    .map(|record| CollectionInfo {
        id: record.collection_id as u64,
        name: record.name,
        poster_path: record.poster_path,
        backdrop_path: record.backdrop_path,
    });

    let cast = load_cast(pool, movie_id).await?;
    let crew = load_crew(pool, movie_id).await?;

    let details = EnhancedMovieDetails {
        original_language: None,
        metadata_coverage: Vec::new(),
        id: row.tmdb_id.unwrap_or_default() as u64,
        title: row.title.clone(),
        original_title: row.original_title.clone(),
        overview: row.overview.clone(),
        release_date: row.release_date.map(|d| d.to_string()),
        runtime: row.runtime.map(|r| r as u32),
        vote_average: row.vote_average,
        vote_count: row.vote_count.map(|c| c as u32),
        popularity: row.popularity,
        content_rating: row.primary_certification.clone(),
        content_ratings,
        release_dates,
        genres,
        spoken_languages,
        production_companies,
        production_countries,
        homepage: row.homepage.clone(),
        status: row.status.clone(),
        tagline: row.tagline.clone(),
        budget: row.budget.map(|b| b as u64),
        revenue: row.revenue.map(|r| r as u64),
        poster_path: row.poster_path.clone(),
        backdrop_path: row.backdrop_path.clone(),
        logo_path: row.logo_path.clone(),
        primary_poster_iid,
        primary_backdrop_iid,
        images: MediaImages::default(),
        cast,
        crew,
        videos,
        keywords,
        external_ids: ExternalIds {
            imdb_id: row.imdb_id.clone(),
            tvdb_id: None,
            facebook_id: row.facebook_id.clone(),
            instagram_id: row.instagram_id.clone(),
            twitter_id: row.twitter_id.clone(),
            wikidata_id: row.wikidata_id.clone(),
            tiktok_id: row.tiktok_id.clone(),
            youtube_id: row.youtube_id.clone(),
            freebase_id: None,
            freebase_mid: None,
        },
        alternative_titles,
        translations,
        collection,
        recommendations,
        similar,
    };

    Ok(details)
}

async fn load_season_details(
    pool: &PgPool,
    season_id: Uuid,
) -> Result<SeasonDetails> {
    let row = sqlx::query!(
        r#"
        SELECT
            sm.tmdb_id,
            sm.name,
            sm.overview,
            sm.air_date,
            sm.episode_count,
            sm.poster_path,
            sm.primary_poster_image_id,
            sm.runtime,
            sm.imdb_id,
            sm.facebook_id,
            sm.instagram_id,
            sm.twitter_id,
            sm.wikidata_id,
            sr.season_number
        FROM season_metadata sm
        JOIN season_references sr ON sr.id = sm.season_id
        WHERE sm.season_id = $1
        "#,
        season_id
    )
    .fetch_optional(pool)
    .await
    .map_err(|e| {
        MediaError::Internal(format!("Failed to load season metadata: {}", e))
    })?;

    let Some(row) = row else {
        return Err(MediaError::NotFound(format!(
            "Season metadata not found for id {:#?}",
            season_id
        )));
    };

    let videos = sqlx::query!(
        r#"SELECT video_key, site, name, video_type, official, iso_639_1, iso_3166_1, published_at, size
            FROM season_videos WHERE season_id = $1"#,
        season_id
    )
    .fetch_all(pool)
    .await
    .map_err(|e| MediaError::Internal(format!("Failed to load season videos: {}", e)))?
    .into_iter()
    .map(|record| Video {
        key: record.video_key,
        name: record.name,
        site: record.site,
        video_type: record.video_type,
        official: record.official,
        iso_639_1: record.iso_639_1,
        iso_3166_1: record.iso_3166_1,
        published_at: record
            .published_at
            .map(|dt| dt.with_timezone(&chrono::Utc).to_rfc3339()),
        size: record.size.map(|s| s as u32),
    })
    .collect();

    let keywords = sqlx::query!(
        "SELECT keyword_id, name FROM season_keywords WHERE season_id = $1",
        season_id
    )
    .fetch_all(pool)
    .await
    .map_err(|e| {
        MediaError::Internal(format!("Failed to load season keywords: {}", e))
    })?
    .into_iter()
    .map(|record| Keyword {
        id: record.keyword_id as u64,
        name: record.name,
    })
    .collect();

    let translations = sqlx::query!(
        r#"SELECT iso_3166_1, iso_639_1, name, english_name, title, overview, homepage, tagline
            FROM season_translations WHERE season_id = $1"#,
        season_id
    )
    .fetch_all(pool)
    .await
    .map_err(|e| MediaError::Internal(format!("Failed to load season translations: {}", e)))?
    .into_iter()
    .map(|record| Translation {
        iso_3166_1: record.iso_3166_1,
        iso_639_1: record.iso_639_1,
        name: record.name,
        english_name: record.english_name,
        title: record.title,
        overview: record.overview,
        homepage: record.homepage,
        tagline: record.tagline,
    })
    .collect();

    let raw_season_number = row.season_number;
    let season_number = u16::try_from(raw_season_number).unwrap_or_default();
    let details = SeasonDetails {
        id: row.tmdb_id.unwrap_or_default() as u64,
        season_number,
        name: row
            .name
            .clone()
            .unwrap_or_else(|| format!("Season {}", season_number)),
        overview: row.overview.clone(),
        air_date: row.air_date.map(|d| d.to_string()),
        episode_count: row.episode_count.unwrap_or_default() as u16,
        poster_path: row.poster_path.clone(),
        primary_poster_iid: row.primary_poster_image_id,
        runtime: row.runtime.map(|r| r as u32),
        external_ids: ExternalIds {
            imdb_id: row.imdb_id.clone(),
            tvdb_id: None,
            facebook_id: row.facebook_id.clone(),
            instagram_id: row.instagram_id.clone(),
            twitter_id: row.twitter_id.clone(),
            wikidata_id: row.wikidata_id.clone(),
            tiktok_id: None,
            youtube_id: None,
            freebase_id: None,
            freebase_mid: None,
        },
        images: MediaImages::default(),
        videos,
        keywords,
        translations,
    };

    Ok(details)
}

async fn load_episode_details(
    pool: &PgPool,
    episode_id: Uuid,
) -> Result<EpisodeDetails> {
    if let Some(details) =
        load_metadata_snapshot(pool, "episode", episode_id).await?
    {
        return Ok(details);
    }
    let row = sqlx::query!(
        r#"
        SELECT
            tmdb_id,
            season_number,
            episode_number,
            name,
            overview,
            air_date,
            runtime,
            still_path,
            primary_thumbnail_image_id,
            vote_average,
            vote_count,
            production_code,
            imdb_id,
            tvdb_id,
            facebook_id,
            instagram_id,
            twitter_id,
            wikidata_id
        FROM episode_metadata
        WHERE episode_id = $1
        "#,
        episode_id
    )
    .fetch_optional(pool)
    .await
    .map_err(|e| {
        MediaError::Internal(format!("Failed to load episode metadata: {}", e))
    })?;

    let Some(row) = row else {
        return Err(MediaError::NotFound(format!(
            "Episode not found with id {:#?}",
            episode_id
        )));
    };

    let videos = sqlx::query!(
        r#"SELECT video_key, site, name, video_type, official, iso_639_1, iso_3166_1, published_at, size
            FROM episode_videos WHERE episode_id = $1"#,
        episode_id
    )
    .fetch_all(pool)
    .await
    .map_err(|e| MediaError::Internal(format!("Failed to load episode videos: {}", e)))?
    .into_iter()
    .map(|record| Video {
        key: record.video_key,
        name: record.name,
        site: record.site,
        video_type: record.video_type,
        official: record.official,
        iso_639_1: record.iso_639_1,
        iso_3166_1: record.iso_3166_1,
        published_at: record
            .published_at
            .map(|dt| dt.with_timezone(&chrono::Utc).to_rfc3339()),
        size: record.size.map(|s| s as u32),
    })
    .collect();

    let keywords = sqlx::query!(
        "SELECT keyword_id, name FROM episode_keywords WHERE episode_id = $1",
        episode_id
    )
    .fetch_all(pool)
    .await
    .map_err(|e| {
        MediaError::Internal(format!("Failed to load episode keywords: {}", e))
    })?
    .into_iter()
    .map(|record| Keyword {
        id: record.keyword_id as u64,
        name: record.name,
    })
    .collect();

    let translations = sqlx::query!(
        r#"SELECT iso_3166_1, iso_639_1, name, english_name, title, overview, homepage, tagline
            FROM episode_translations WHERE episode_id = $1"#,
        episode_id
    )
    .fetch_all(pool)
    .await
    .map_err(|e| MediaError::Internal(format!("Failed to load episode translations: {}", e)))?
    .into_iter()
    .map(|record| Translation {
        iso_3166_1: record.iso_3166_1,
        iso_639_1: record.iso_639_1,
        name: record.name,
        english_name: record.english_name,
        title: record.title,
        overview: record.overview,
        homepage: record.homepage,
        tagline: record.tagline,
    })
    .collect();

    let content_ratings = sqlx::query!(
        "SELECT iso_3166_1, rating, rating_system, descriptors FROM episode_content_ratings WHERE episode_id = $1",
        episode_id
    )
    .fetch_all(pool)
    .await
    .map_err(|e| MediaError::Internal(format!("Failed to load episode content ratings: {}", e)))?
    .into_iter()
    .map(|record| ContentRating {
        iso_3166_1: record.iso_3166_1,
        rating: record.rating,
        rating_system: record.rating_system,
        descriptors: record.descriptors.unwrap_or_default(),
    })
    .collect();

    let mut guest_map: HashMap<u64, CastMember> = HashMap::new();

    let primary_cast = sqlx::query!(
        r#"SELECT
                ec.person_tmdb_id,
                ec.credit_id,
                COALESCE(ec.character, '') AS "character!",
                ec.order_index,
                ec.profile_image_id AS profile_iid,
                p.id,
                p.name,
                p.original_name,
                p.profile_path,
                p.gender,
                p.known_for_department,
                p.adult,
                p.popularity,
                p.imdb_id,
                p.facebook_id,
                p.instagram_id,
                p.twitter_id,
                p.wikidata_id,
                p.tiktok_id,
                p.youtube_id,
                COALESCE(alias_data.aliases, ARRAY[]::TEXT[]) AS "aliases!: Vec<String>"
            FROM episode_cast ec
            JOIN persons p ON p.id = ec.person_id
            LEFT JOIN (
                SELECT person_id, ARRAY_AGG(alias ORDER BY alias) AS aliases
                FROM person_aliases
                GROUP BY person_id
            ) alias_data ON alias_data.person_id = p.id
            WHERE ec.episode_id = $1
            ORDER BY ec.order_index"#,
        episode_id
    )
    .fetch_all(pool)
    .await
    .map_err(|e| MediaError::Internal(format!("Failed to load episode cast: {}", e)))?;

    for record in primary_cast {
        let image_slot = record.order_index.unwrap_or_default() as u32;
        let member = CastMember {
            episode_count: None,
            total_episode_count: None,
            id: record.person_tmdb_id as u64,
            person_id: Some(record.id),
            credit_id: record.credit_id,
            cast_id: None,
            name: record.name.clone(),
            original_name: record.original_name,
            character: record.character,
            profile_path: record.profile_path.clone(),
            order: image_slot,
            gender: record.gender.map(|g| g as u8),
            known_for_department: record.known_for_department.clone(),
            adult: record.adult,
            popularity: record.popularity,
            also_known_as: record.aliases.clone(),
            external_ids: build_person_external_ids(
                record.imdb_id,
                record.facebook_id,
                record.instagram_id,
                record.twitter_id,
                record.wikidata_id,
                record.tiktok_id,
                record.youtube_id,
            ),
            image_slot,
            image_id: record.profile_iid,
        };
        guest_map.insert(member.id, member);
    }

    let guest_rows = sqlx::query!(
        r#"SELECT
                eg.person_tmdb_id,
                eg.credit_id,
                COALESCE(eg.character, '') AS "character!",
                eg.order_index,
                eg.profile_image_id AS profile_iid,
                p.name,
                p.id,
                p.original_name,
                p.profile_path,
                p.gender,
                p.known_for_department,
                p.adult,
                p.popularity,
                p.imdb_id,
                p.facebook_id,
                p.instagram_id,
                p.twitter_id,
                p.wikidata_id,
                p.tiktok_id,
                p.youtube_id,
                COALESCE(alias_data.aliases, ARRAY[]::TEXT[]) AS "aliases!: Vec<String>"
            FROM episode_guest_stars eg
            JOIN persons p ON p.id = eg.person_id
            LEFT JOIN (
                SELECT person_id, ARRAY_AGG(alias ORDER BY alias) AS aliases
                FROM person_aliases
                GROUP BY person_id
            ) alias_data ON alias_data.person_id = p.id
            WHERE eg.episode_id = $1
            ORDER BY eg.order_index"#,
        episode_id
    )
    .fetch_all(pool)
    .await
    .map_err(|e| MediaError::Internal(format!("Failed to load episode guest stars: {}", e)))?;

    for record in guest_rows {
        let image_slot = record.order_index.unwrap_or_default() as u32;
        let member = CastMember {
            episode_count: None,
            total_episode_count: None,
            id: record.person_tmdb_id as u64,
            person_id: Some(record.id),
            credit_id: record.credit_id,
            cast_id: None,
            name: record.name.clone(),
            original_name: record.original_name,
            character: record.character,
            profile_path: record.profile_path.clone(),
            order: image_slot,
            gender: record.gender.map(|g| g as u8),
            known_for_department: record.known_for_department.clone(),
            adult: record.adult,
            popularity: record.popularity,
            also_known_as: record.aliases.clone(),
            external_ids: build_person_external_ids(
                record.imdb_id,
                record.facebook_id,
                record.instagram_id,
                record.twitter_id,
                record.wikidata_id,
                record.tiktok_id,
                record.youtube_id,
            ),
            image_slot,
            image_id: record.profile_iid,
        };
        guest_map.entry(member.id).or_insert(member);
    }

    let mut guest_stars: Vec<CastMember> = guest_map.into_values().collect();
    guest_stars.sort_by_key(|member| member.image_slot);

    let crew_rows = sqlx::query!(
        r#"SELECT
                ec.person_tmdb_id,
                ec.credit_id,
                ec.department,
                ec.job,
                p.id,
                p.name,
                p.original_name,
                p.profile_path,
                p.gender,
                p.known_for_department,
                p.adult,
                p.popularity,
                p.imdb_id,
                p.facebook_id,
                p.instagram_id,
                p.twitter_id,
                p.wikidata_id,
                p.tiktok_id,
                p.youtube_id,
                COALESCE(alias_data.aliases, ARRAY[]::TEXT[]) AS "aliases!: Vec<String>"
            FROM episode_crew ec
            JOIN persons p ON p.id = ec.person_id
            LEFT JOIN (
                SELECT person_id, ARRAY_AGG(alias ORDER BY alias) AS aliases
                FROM person_aliases
                GROUP BY person_id
            ) alias_data ON alias_data.person_id = p.id
            WHERE ec.episode_id = $1
        "#,
        episode_id
    )
    .fetch_all(pool)
    .await
    .map_err(|e| MediaError::Internal(format!("Failed to load episode crew: {}", e)))?;

    let crew = crew_rows
        .into_iter()
        .map(|record| CrewMember {
            episode_count: None,
            total_episode_count: None,
            id: record.person_tmdb_id as u64,
            person_id: Some(record.id),
            credit_id: record.credit_id,
            name: record.name.clone(),
            job: record.job,
            department: record.department,
            profile_path: record.profile_path.clone(),
            gender: record.gender.map(|g| g as u8),
            known_for_department: record.known_for_department.clone(),
            adult: record.adult,
            popularity: record.popularity,
            original_name: record.original_name,
            also_known_as: record.aliases,
            external_ids: build_person_external_ids(
                record.imdb_id,
                record.facebook_id,
                record.instagram_id,
                record.twitter_id,
                record.wikidata_id,
                record.tiktok_id,
                record.youtube_id,
            ),
            profile_iid: None,
        })
        .collect();

    let details = EpisodeDetails {
        cast: Vec::new(),
        metadata_coverage: Vec::new(),
        id: row.tmdb_id.unwrap_or_default() as u64,
        episode_number: row.episode_number.unwrap_or_default() as u16,
        season_number: row.season_number.unwrap_or_default() as u16,
        name: row
            .name
            .clone()
            .unwrap_or_else(|| "Untitled Episode".to_string()),
        overview: row.overview.clone(),
        air_date: row.air_date.map(|d| d.to_string()),
        runtime: row.runtime.map(|r| r as u32),
        still_path: row.still_path.clone(),
        primary_still_iid: row.primary_thumbnail_image_id,
        vote_average: row.vote_average,
        vote_count: row.vote_count.map(|v| v as u32),
        production_code: row.production_code.clone(),
        external_ids: ExternalIds {
            imdb_id: row.imdb_id.clone(),
            tvdb_id: row.tvdb_id.map(|id| id as u32),
            facebook_id: row.facebook_id.clone(),
            instagram_id: row.instagram_id.clone(),
            twitter_id: row.twitter_id.clone(),
            wikidata_id: row.wikidata_id.clone(),
            tiktok_id: None,
            youtube_id: None,
            freebase_id: None,
            freebase_mid: None,
        },
        images: MediaImages::default(),
        videos,
        keywords,
        translations,
        guest_stars,
        crew,
        content_ratings,
    };

    Ok(details)
}

pub(crate) fn build_movie_content_ratings(
    release_dates: &[ReleaseDatesByCountry],
    primary_certification: Option<String>,
) -> Vec<ContentRating> {
    fn release_type_priority(release_type: Option<i32>) -> i32 {
        match release_type {
            Some(3) => 0, // Theatrical (primary)
            Some(4) => 1, // Digital
            Some(2) => 2, // Limited
            Some(1) => 3, // Premiere
            Some(5) => 4, // Physical
            Some(6) => 5, // TV
            _ => 6,
        }
    }

    let mut ratings = Vec::new();
    let mut seen_countries: HashSet<&str> = HashSet::new();

    for country in release_dates {
        let best_entry = country
            .release_dates
            .iter()
            .filter(|entry| {
                entry
                    .certification
                    .as_ref()
                    .map(|c| !c.trim().is_empty())
                    .unwrap_or(false)
            })
            .min_by(|a, b| {
                release_type_priority(a.release_type)
                    .cmp(&release_type_priority(b.release_type))
                    .then_with(|| a.release_date.cmp(&b.release_date))
            });

        if let Some(entry) = best_entry {
            ratings.push(ContentRating {
                iso_3166_1: country.iso_3166_1.clone(),
                rating: entry.certification.clone(),
                rating_system: None,
                descriptors: entry.descriptors.clone(),
            });
            seen_countries.insert(country.iso_3166_1.as_str());
        }
    }

    if let Some(cert) = primary_certification
        .as_ref()
        .filter(|c| !c.trim().is_empty())
        && !seen_countries.contains("US")
    {
        ratings.push(ContentRating {
            iso_3166_1: "US".to_string(),
            rating: Some(cert.clone()),
            rating_system: None,
            descriptors: Vec::new(),
        });
    }

    ratings
}

pub(crate) fn build_person_external_ids(
    imdb_id: Option<String>,
    facebook_id: Option<String>,
    instagram_id: Option<String>,
    twitter_id: Option<String>,
    wikidata_id: Option<String>,
    tiktok_id: Option<String>,
    youtube_id: Option<String>,
) -> PersonExternalIds {
    PersonExternalIds {
        imdb_id,
        facebook_id,
        instagram_id,
        twitter_id,
        wikidata_id,
        tiktok_id,
        youtube_id,
    }
}

async fn load_cast(pool: &PgPool, movie_id: Uuid) -> Result<Vec<CastMember>> {
    let cast_rows = sqlx::query!(
        r#"SELECT
                mc.person_tmdb_id,
                mc.credit_id,
                mc.cast_id,
                COALESCE(mc.character, '') AS "character!",
                mc.order_index,
                mc.profile_image_id AS profile_iid,
                p.id,
                p.name,
                p.original_name,
                p.profile_path,
                p.gender,
                p.known_for_department,
                p.adult,
                p.popularity,
                p.imdb_id,
                p.facebook_id,
                p.instagram_id,
                p.twitter_id,
                p.wikidata_id,
                p.tiktok_id,
                p.youtube_id,
                COALESCE(alias_data.aliases, ARRAY[]::TEXT[]) AS "aliases!: Vec<String>"
            FROM movie_cast mc
            JOIN persons p ON p.id = mc.person_id
            LEFT JOIN (
                SELECT person_id, ARRAY_AGG(alias ORDER BY alias) AS aliases
                FROM person_aliases
                GROUP BY person_id
            ) alias_data ON alias_data.person_id = mc.person_id
            WHERE mc.movie_id = $1
            ORDER BY mc.order_index"#,
        movie_id
    )
    .fetch_all(pool)
    .await
    .map_err(|e| MediaError::Internal(format!("Failed to load movie cast: {}", e)))?;

    Ok(cast_rows
        .into_iter()
        .map(|record| {
            let image_slot = record.order_index.unwrap_or_default() as u32;

            CastMember {
                episode_count: None,
                total_episode_count: None,
                id: record.person_tmdb_id as u64,
                person_id: Some(record.id),
                credit_id: record.credit_id,
                cast_id: record.cast_id.map(|c| c as u64),
                name: record.name.clone(),
                original_name: record.original_name,
                character: record.character,
                profile_path: record.profile_path.clone(),
                order: image_slot,
                gender: record.gender.map(|g| g as u8),
                known_for_department: record.known_for_department.clone(),
                adult: record.adult,
                popularity: record.popularity,
                also_known_as: record.aliases,
                external_ids: build_person_external_ids(
                    record.imdb_id,
                    record.facebook_id,
                    record.instagram_id,
                    record.twitter_id,
                    record.wikidata_id,
                    record.tiktok_id,
                    record.youtube_id,
                ),
                image_slot,
                image_id: record.profile_iid,
            }
        })
        .collect())
}

async fn load_crew(pool: &PgPool, movie_id: Uuid) -> Result<Vec<CrewMember>> {
    let crew_rows = sqlx::query!(
        r#"SELECT
                mc.person_tmdb_id,
                mc.credit_id,
                mc.department,
                mc.job,
                p.id,
                p.name,
                p.original_name,
                p.profile_path,
                p.gender,
                p.known_for_department,
                p.adult,
                p.popularity,
                p.imdb_id,
                p.facebook_id,
                p.instagram_id,
                p.twitter_id,
                p.wikidata_id,
                p.tiktok_id,
                p.youtube_id,
                COALESCE(alias_data.aliases, ARRAY[]::TEXT[]) AS "aliases!: Vec<String>"
            FROM movie_crew mc
            JOIN persons p ON p.id = mc.person_id
            LEFT JOIN (
                SELECT person_id, ARRAY_AGG(alias ORDER BY alias) AS aliases
                FROM person_aliases
                GROUP BY person_id
            ) alias_data ON alias_data.person_id = p.id
            WHERE mc.movie_id = $1"#,
        movie_id
    )
    .fetch_all(pool)
    .await
    .map_err(|e| MediaError::Internal(format!("Failed to load movie crew: {}", e)))?;

    Ok(crew_rows
        .into_iter()
        .map(|record| CrewMember {
            episode_count: None,
            total_episode_count: None,
            id: record.person_tmdb_id as u64,
            person_id: Some(record.id),
            credit_id: record.credit_id,
            name: record.name.clone(),
            job: record.job,
            department: record.department,
            profile_path: record.profile_path.clone(),
            gender: record.gender.map(|g| g as u8),
            known_for_department: record.known_for_department.clone(),
            adult: record.adult,
            popularity: record.popularity,
            original_name: record.original_name,
            also_known_as: record.aliases,
            external_ids: build_person_external_ids(
                record.imdb_id,
                record.facebook_id,
                record.instagram_id,
                record.twitter_id,
                record.wikidata_id,
                record.tiktok_id,
                record.youtube_id,
            ),
            profile_iid: None,
        })
        .collect())
}

async fn load_series_cast(
    pool: &PgPool,
    series_id: Uuid,
) -> Result<Vec<CastMember>> {
    let cast_rows = sqlx::query!(
        r#"SELECT
                sc.person_tmdb_id,
                sc.credit_id,
                COALESCE(sc.character, '') AS "character!",
                sc.total_episode_count,
                sc.order_index,
                sc.profile_image_id AS profile_iid,
                p.name,
                p.id,
                p.original_name,
                p.profile_path,
                p.gender,
                p.known_for_department,
                p.adult,
                p.popularity,
                p.imdb_id,
                p.facebook_id,
                p.instagram_id,
                p.twitter_id,
                p.wikidata_id,
                p.tiktok_id,
                p.youtube_id,
                COALESCE(alias_data.aliases, ARRAY[]::TEXT[]) AS "aliases!: Vec<String>"
            FROM series_cast sc
            JOIN persons p ON p.id = sc.person_id
            LEFT JOIN (
                SELECT person_id, ARRAY_AGG(alias ORDER BY alias) AS aliases
                FROM person_aliases
                GROUP BY person_id
            ) alias_data ON alias_data.person_id = sc.person_id
            WHERE sc.series_id = $1
            ORDER BY sc.order_index"#,
        series_id
    )
    .fetch_all(pool)
    .await
    .map_err(|e| MediaError::Internal(format!("Failed to load series cast: {}", e)))?;

    Ok(cast_rows
        .into_iter()
        .map(|record| {
            let image_slot = record.order_index.unwrap_or_default() as u32;

            CastMember {
                episode_count: None,
                total_episode_count: None,
                id: record.person_tmdb_id as u64,
                person_id: Some(record.id),
                credit_id: record.credit_id,
                cast_id: None,
                name: record.name.clone(),
                original_name: record.original_name,
                character: record.character,
                profile_path: record.profile_path.clone(),
                order: image_slot,
                gender: record.gender.map(|g| g as u8),
                known_for_department: record.known_for_department.clone(),
                adult: record.adult,
                popularity: record.popularity,
                also_known_as: record.aliases,
                external_ids: build_person_external_ids(
                    record.imdb_id,
                    record.facebook_id,
                    record.instagram_id,
                    record.twitter_id,
                    record.wikidata_id,
                    record.tiktok_id,
                    record.youtube_id,
                ),
                image_slot,
                image_id: record.profile_iid,
            }
        })
        .collect())
}

async fn load_series_crew(
    pool: &PgPool,
    series_id: Uuid,
) -> Result<Vec<CrewMember>> {
    let crew_rows = sqlx::query!(
        r#"SELECT
                sc.person_tmdb_id,
                sc.credit_id,
                sc.department,
                sc.job,
                p.id,
                p.name,
                p.original_name,
                p.profile_path,
                p.gender,
                p.known_for_department,
                p.adult,
                p.popularity,
                p.imdb_id,
                p.facebook_id,
                p.instagram_id,
                p.twitter_id,
                p.wikidata_id,
                p.tiktok_id,
                p.youtube_id,
                COALESCE(alias_data.aliases, ARRAY[]::TEXT[]) AS "aliases!: Vec<String>"
            FROM series_crew sc
            JOIN persons p ON p.id = sc.person_id
            LEFT JOIN (
                SELECT person_id, ARRAY_AGG(alias ORDER BY alias) AS aliases
                FROM person_aliases
                GROUP BY person_id
            ) alias_data ON alias_data.person_id = p.id
            WHERE sc.series_id = $1"#,
        series_id
    )
    .fetch_all(pool)
    .await
    .map_err(|e| MediaError::Internal(format!("Failed to load series crew: {}", e)))?;

    Ok(crew_rows
        .into_iter()
        .map(|record| CrewMember {
            episode_count: None,
            total_episode_count: None,
            id: record.person_tmdb_id as u64,
            person_id: Some(record.id),
            credit_id: record.credit_id,
            name: record.name.clone(),
            job: record.job,
            department: record.department,
            profile_path: record.profile_path.clone(),
            gender: record.gender.map(|g| g as u8),
            known_for_department: record.known_for_department.clone(),
            adult: record.adult,
            popularity: record.popularity,
            original_name: record.original_name,
            also_known_as: record.aliases,
            external_ids: build_person_external_ids(
                record.imdb_id,
                record.facebook_id,
                record.instagram_id,
                record.twitter_id,
                record.wikidata_id,
                record.tiktok_id,
                record.youtube_id,
            ),
            profile_iid: None,
        })
        .collect())
}

/// Exact rich metadata retained at ingestion; absent snapshots have unknown
/// coverage. Callers must apply their freshness policy before proving absence.
pub async fn load_metadata_snapshot<T: serde::de::DeserializeOwned>(
    pool: &PgPool,
    media_kind: &str,
    media_id: Uuid,
) -> Result<Option<T>> {
    let payload = sqlx::query_scalar!("SELECT payload FROM media_metadata_snapshots WHERE media_kind = $1 AND media_id = $2" , media_kind, media_id)
    .fetch_optional(pool)
    .await
    .map_err(|e| MediaError::Internal(format!("Failed to load rich metadata: {e}")))?;
    payload
        .map(serde_json::from_value)
        .transpose()
        .map_err(|e| {
            MediaError::Internal(format!("Invalid stored rich metadata: {e}"))
        })
}

pub async fn load_metadata_coverage(
    pool: &PgPool,
    media_kind: &str,
    media_id: Uuid,
) -> Result<Vec<ferrex_model::details::MetadataCoverage>> {
    let rows = sqlx::query!("SELECT field, scope, fetched_at FROM media_metadata_coverage WHERE media_kind = $1 AND media_id = $2 ORDER BY field, scope" , media_kind, media_id).fetch_all(pool).await
        .map_err(|e| MediaError::Internal(format!("Failed to load metadata coverage: {e}")))?;
    Ok(rows
        .into_iter()
        .map(|record| ferrex_model::details::MetadataCoverage {
            field: record.field,
            scope: record.scope,
            fetched_at: record.fetched_at.timestamp(),
        })
        .collect())
}

async fn persist_metadata_snapshot<T: serde::Serialize>(
    tx: &mut Transaction<'_, Postgres>,
    media_kind: &str,
    media_id: Uuid,
    tmdb_id: u64,
    details: &T,
    coverage: &[ferrex_model::details::MetadataCoverage],
) -> Result<()> {
    // Unmatched local media has no provider-backed completeness claim.
    if tmdb_id == 0 {
        return Ok(());
    }
    let mut payload = serde_json::to_value(details).map_err(|e| {
        MediaError::Internal(format!("Failed to serialize rich metadata: {e}"))
    })?;
    let mut ids = Vec::new();
    for field in ["cast", "guest_stars", "crew"] {
        if let Some(members) = payload.get(field).and_then(|v| v.as_array()) {
            ids.extend(members.iter().filter_map(|m| m.get("id")?.as_i64()));
        }
    }
    let people: HashMap<i64, (Uuid, Option<Uuid>)> = sqlx::query!(
        "SELECT p.tmdb_id,p.id,(SELECT i.id FROM tmdb_image_variants i WHERE i.tmdb_path=p.profile_path) AS profile_iid FROM persons p WHERE p.tmdb_id=ANY($1)",
        &ids
    )
    .fetch_all(&mut **tx)
    .await
    .map_err(|e| {
        MediaError::Internal(format!("Failed to hydrate metadata people: {e}"))
    })?
    .into_iter()
    .map(|r| (r.tmdb_id, (r.id, r.profile_iid)))
    .collect();
    for field in ["cast", "guest_stars", "crew"] {
        if let Some(members) =
            payload.get_mut(field).and_then(|v| v.as_array_mut())
        {
            for member in members {
                if let Some(id) = member
                    .get("id")
                    .and_then(|v| v.as_i64())
                    .and_then(|id| people.get(&id))
                {
                    member["person_id"] = serde_json::json!(id.0);
                    let profile_field = if field == "crew" {
                        "profile_iid"
                    } else {
                        "image_id"
                    };
                    if let Some(iid) = id.1 {
                        member[profile_field] = serde_json::json!(iid);
                    }
                }
            }
        }
    }
    let fetched_at = coverage
        .iter()
        .map(|c| c.fetched_at)
        .max()
        .and_then(|t| DateTime::from_timestamp(t, 0))
        .unwrap_or_else(Utc::now);
    sqlx::query!("INSERT INTO media_metadata_snapshots (media_kind, media_id, tmdb_id, payload, fetched_at) VALUES ($1,$2,$3,$4,$5) ON CONFLICT (media_kind,media_id) DO UPDATE SET tmdb_id=EXCLUDED.tmdb_id,payload=EXCLUDED.payload,fetched_at=EXCLUDED.fetched_at" , media_kind, media_id, tmdb_id as i64, &payload, fetched_at)
        .execute(&mut **tx).await
        .map_err(|e| MediaError::Internal(format!("Failed to store rich metadata: {e}")))?;
    sqlx::query!(
        "DELETE FROM media_credit_entries WHERE media_kind=$1 AND media_id=$2",
        media_kind,
        media_id
    )
    .execute(&mut **tx)
    .await
    .map_err(|e| MediaError::Internal(e.to_string()))?;
    for credit_kind in ["cast", "guest_stars", "crew"] {
        if let Some(members) =
            payload.get(credit_kind).and_then(|v| v.as_array())
        {
            for (index, member) in members.iter().enumerate() {
                let person_tmdb_id = member
                    .get("id")
                    .and_then(|v| v.as_i64())
                    .ok_or_else(|| {
                        MediaError::InvalidMedia(
                            "Credit person ID missing".into(),
                        )
                    })?;
                let person_id = people
                    .get(&person_tmdb_id)
                    .map(|p| &p.0)
                    .ok_or_else(|| {
                        MediaError::InvalidMedia(
                            "Canonical credit person missing".into(),
                        )
                    })?;
                let text = |field: &str| {
                    member
                        .get(field)
                        .and_then(|v| v.as_str())
                        .map(str::to_owned)
                };
                let count = |field: &str| {
                    member.get(field).and_then(|v| v.as_i64()).map(|v| v as i32)
                };
                sqlx::query!("INSERT INTO media_credit_entries(media_kind,media_id,credit_kind,entry_index,person_tmdb_id,person_id,credit_id,character,department,job,order_index,episode_count,total_episode_count) VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12,$13)" , media_kind, media_id, credit_kind, index as i32, person_tmdb_id, person_id, text("credit_id"), text("character"), text("department"), text("job"), count("order"), count("episode_count"), count("total_episode_count"))
                    .execute(&mut **tx).await.map_err(|e|MediaError::Internal(format!("Failed to store complete credit: {e}")))?;
            }
        }
    }
    sqlx::query!("DELETE FROM media_metadata_coverage WHERE media_kind=$1 AND media_id=$2" , media_kind, media_id).execute(&mut **tx).await
        .map_err(|e| MediaError::Internal(format!("Failed to replace metadata coverage: {e}")))?;
    for item in coverage {
        let time =
            DateTime::from_timestamp(item.fetched_at, 0).ok_or_else(|| {
                MediaError::Internal("Invalid metadata coverage time".into())
            })?;
        sqlx::query!("INSERT INTO media_metadata_coverage (media_kind,media_id,field,scope,fetched_at) VALUES ($1,$2,$3,$4,$5) ON CONFLICT (media_kind,media_id,field,scope) DO UPDATE SET fetched_at=EXCLUDED.fetched_at" , media_kind, media_id, &item.field, &item.scope, time)
            .execute(&mut **tx).await
            .map_err(|e| MediaError::Internal(format!("Failed to store metadata coverage: {e}")))?;
    }
    Ok(())
}

/// Refresh an already-authorized canonical local item. The caller supplies the
/// authorized ID; this transaction independently fences its current TMDB ID.
/// Unknown/failed optional endpoints retain prior data with its original age.
pub async fn refresh_metadata_snapshot(
    pool: &PgPool,
    media_kind: &str,
    media_id: Uuid,
    tmdb_id: u64,
    mut payload: serde_json::Value,
) -> Result<()> {
    if payload.get("id").and_then(|v| v.as_u64()) != Some(tmdb_id)
        || tmdb_id == 0
    {
        return Err(MediaError::InvalidMedia(
            "Rich metadata identity mismatch".into(),
        ));
    }
    let mut tx = pool
        .begin()
        .await
        .map_err(|e| MediaError::Internal(e.to_string()))?;
    // Match the source DML fence before taking any canonical/snapshot row lock.
    // Otherwise another writer can own the epoch while waiting for this row,
    // and our first persisted write would wait for that writer's epoch.
    crate::database::catalog_projection::lock_source_writer_on(&mut tx)
        .await
        .map_err(|e| MediaError::Internal(e.to_string()))?;
    // Preserve canonical -> snapshot ordering within the shared epoch fence.
    let canonical = match media_kind {
        "movie" => {
            let row=sqlx::query!("SELECT tmdb_id,library_id,batch_id FROM movie_references WHERE id=$1 FOR UPDATE",media_id)
                .fetch_optional(&mut *tx).await.map_err(|e|MediaError::Internal(e.to_string()))?
                .ok_or_else(||MediaError::NotFound("Canonical movie missing".into()))?;
            (
                row.tmdb_id.ok_or_else(|| {
                    MediaError::NotFound("Film has no TMDB match".into())
                })?,
                Some(row.library_id),
                Some(row.batch_id),
                0,
                None,
                None,
            )
        }
        "series" => {
            let row = sqlx::query_scalar!(
                "SELECT tmdb_id FROM series WHERE id=$1 FOR UPDATE",
                media_id
            )
            .fetch_optional(&mut *tx)
            .await
            .map_err(|e| MediaError::Internal(e.to_string()))?
            .flatten()
            .ok_or_else(|| {
                MediaError::NotFound("Canonical series missing".into())
            })?;
            (row, None, None, 0, None, None)
        }
        "episode" => {
            let row=sqlx::query!("SELECT em.tmdb_id,er.tmdb_series_id,er.season_number,er.episode_number FROM episode_references er JOIN episode_metadata em ON em.episode_id=er.id WHERE er.id=$1 FOR UPDATE OF er",media_id)
                .fetch_optional(&mut *tx).await.map_err(|e|MediaError::Internal(e.to_string()))?
                .ok_or_else(||MediaError::NotFound("Canonical episode missing".into()))?;
            (
                row.tmdb_id.ok_or_else(|| {
                    MediaError::NotFound("Episode has no TMDB match".into())
                })?,
                None,
                None,
                row.tmdb_series_id.ok_or_else(|| {
                    MediaError::NotFound("Series has no TMDB match".into())
                })?,
                Some(row.season_number),
                Some(row.episode_number),
            )
        }
        _ => {
            return Err(MediaError::InvalidMedia(
                "Unsupported rich metadata refresh kind".into(),
            ));
        }
    };
    if canonical.0 != tmdb_id as i64 {
        return Err(MediaError::InvalidMedia(
            "Canonical TMDB identity changed".into(),
        ));
    }
    let old=sqlx::query_scalar!("SELECT payload FROM media_metadata_snapshots WHERE media_kind=$1 AND media_id=$2 FOR UPDATE",media_kind,media_id)
        .fetch_optional(&mut *tx).await.map_err(|e|MediaError::Internal(e.to_string()))?;

    if let Some(old) = old {
        // Fetching factual metadata does not reset existing artwork or extras.
        for field in [
            "primary_poster_iid",
            "primary_backdrop_iid",
            "primary_still_iid",
            "images",
            "logo_path",
            "videos",
            "alternative_titles",
            "translations",
            "episode_groups",
            "recommendations",
            "similar",
        ] {
            if let Some(value) = old.get(field) {
                payload[field] = value.clone();
            }
        }
        let mut new_coverage: Vec<ferrex_model::details::MetadataCoverage> =
            serde_json::from_value(
                payload
                    .get("metadata_coverage")
                    .cloned()
                    .unwrap_or_else(|| serde_json::json!([])),
            )
            .map_err(|e| {
                MediaError::Internal(format!("Invalid metadata coverage: {e}"))
            })?;
        let old_coverage: Vec<ferrex_model::details::MetadataCoverage> =
            serde_json::from_value(
                old.get("metadata_coverage")
                    .cloned()
                    .unwrap_or_else(|| serde_json::json!([])),
            )
            .map_err(|e| {
                MediaError::Internal(format!(
                    "Invalid stored metadata coverage: {e}"
                ))
            })?;
        if old_coverage.iter().map(|c| c.fetched_at).max()
            > new_coverage.iter().map(|c| c.fetched_at).max()
        {
            return Ok(());
        }
        for field in [
            "cast",
            "guest_stars",
            "crew",
            "keywords",
            "external_ids",
            "release_dates",
            "content_ratings",
            "certification",
        ] {
            if !new_coverage.iter().any(|c| c.field == field) {
                if let Some(value) = old.get(field) {
                    payload[field] = value.clone();
                }
                if field == "certification" {
                    if let Some(value) = old.get("content_rating") {
                        payload["content_rating"] = value.clone();
                    }
                }
                new_coverage.extend(
                    old_coverage.iter().filter(|c| c.field == field).cloned(),
                );
            }
        }
        payload["metadata_coverage"] = serde_json::to_value(new_coverage)
            .map_err(|e| MediaError::Internal(e.to_string()))?;
    }
    match media_kind {
        "movie" => {
            let mut details: EnhancedMovieDetails =
                serde_json::from_value(payload).map_err(|e| {
                    MediaError::InvalidMedia(format!(
                        "Invalid movie metadata: {e}"
                    ))
                })?;
            if details.primary_poster_iid.is_none() {
                let ids=sqlx::query!("SELECT primary_poster_image_id,primary_backdrop_image_id FROM movie_metadata WHERE movie_id=$1" , media_id).fetch_optional(&mut *tx).await.map_err(|e|MediaError::Internal(e.to_string()))?;
                if let Some(ids) = ids {
                    details.primary_poster_iid = ids.primary_poster_image_id;
                    details.primary_backdrop_iid =
                        ids.primary_backdrop_image_id;
                }
            }
            persist_movie_metadata(
                &mut tx,
                MovieID(media_id),
                tmdb_id,
                &details,
                &canonical.1.ok_or_else(|| {
                    MediaError::Internal("Missing canonical library".into())
                })?,
                canonical.2.ok_or_else(|| {
                    MediaError::Internal("Missing canonical batch".into())
                })?,
            )
            .await?;
        }
        "series" => {
            let mut details: EnhancedSeriesDetails =
                serde_json::from_value(payload).map_err(|e| {
                    MediaError::InvalidMedia(format!(
                        "Invalid series metadata: {e}"
                    ))
                })?;
            if details.primary_poster_iid.is_none() {
                let ids=sqlx::query!("SELECT primary_poster_image_id,primary_backdrop_image_id FROM series_metadata WHERE series_id=$1" , media_id).fetch_optional(&mut *tx).await.map_err(|e|MediaError::Internal(e.to_string()))?;
                if let Some(ids) = ids {
                    details.primary_poster_iid = ids.primary_poster_image_id;
                    details.primary_backdrop_iid =
                        ids.primary_backdrop_image_id;
                }
            }
            persist_series_metadata(&mut tx, media_id, tmdb_id, &details)
                .await?;
        }
        "episode" => {
            let mut details: EpisodeDetails = serde_json::from_value(payload)
                .map_err(|e| {
                MediaError::InvalidMedia(format!(
                    "Invalid episode metadata: {e}"
                ))
            })?;
            if canonical.4 != Some(details.season_number as i16)
                || canonical.5 != Some(details.episode_number as i16)
            {
                return Err(MediaError::InvalidMedia(
                    "Canonical episode identity/scope changed".into(),
                ));
            }
            if details.primary_still_iid.is_none() {
                details.primary_still_iid=sqlx::query_scalar!("SELECT primary_thumbnail_image_id FROM episode_metadata WHERE episode_id=$1",media_id)
                    .fetch_optional(&mut *tx).await.map_err(|e|MediaError::Internal(e.to_string()))?.flatten();
            }
            persist_episode_metadata(
                &mut tx,
                media_id,
                canonical.3 as u64,
                &details,
            )
            .await?;
        }
        _ => {
            return Err(MediaError::InvalidMedia(
                "Unsupported rich metadata refresh kind".into(),
            ));
        }
    }
    tx.commit().await.map_err(|e| {
        MediaError::Internal(format!("Failed to commit metadata refresh: {e}"))
    })?;
    Ok(())
}

#[cfg(test)]
mod rich_metadata_db_tests {
    use super::*;

    fn cast(
        id: u64,
        character: &str,
        credit: &str,
        order: u32,
        count: u32,
    ) -> CastMember {
        serde_json::from_value(serde_json::json!({
            "id":id,"name":format!("Person {id}"),"credit_id":credit,"character":character,
            "order":order,"episode_count":count,"total_episode_count":47,"image_slot":u32::MAX,
        })).unwrap()
    }

    #[sqlx::test(migrator = "crate::MIGRATOR")]
    async fn rich_series_round_trip_preserves_counts_links_scope_and_all_entries(
        pool: PgPool,
    ) {
        let library_id = Uuid::now_v7();
        let series_id = Uuid::now_v7();
        let poster = Uuid::now_v7();
        sqlx::query("INSERT INTO libraries(id,name,library_type,paths) VALUES ($1,'Rich series','tvshows',ARRAY['/test'])")
            .bind(library_id).execute(&pool).await.unwrap();
        sqlx::query("INSERT INTO series(id,library_id,tmdb_id,title,created_at) VALUES ($1,$2,42,'Rich series',now())")
            .bind(series_id).bind(library_id).execute(&pool).await.unwrap();
        sqlx::query("INSERT INTO tmdb_image_variants(id,image_variant,tmdb_path,media_id,media_type,width,height,vote_avg,vote_cnt,is_primary) VALUES ($1,'poster','/rich-test-poster.jpg',$2,'series',400,600,0,0,true)")
            .bind(poster).bind(series_id).execute(&pool).await.unwrap();
        let mut cast_members = (0..31)
            .map(|i| {
                cast(
                    100 + i,
                    &format!("Character {i}"),
                    &format!("credit-{i}"),
                    i as u32,
                    7,
                )
            })
            .collect::<Vec<_>>();
        cast_members[30].profile_path = Some("/rich-cast-profile.jpg".into());
        // Distinct provider credit links for an identical person/character must
        // survive even though the compatibility index deduplicates that pair.
        cast_members.push(cast(130, "Character 30", "alternate-credit", 30, 3));
        let crew=vec![
            serde_json::from_value::<CrewMember>(serde_json::json!({"id":500,"name":"Writer","credit_id":"write","job":"Writer","department":"Writing","episode_count":9,"total_episode_count":15})).unwrap(),
            serde_json::from_value::<CrewMember>(serde_json::json!({"id":500,"name":"Writer","credit_id":"edit","job":"Story Editor","department":"Writing","episode_count":11,"total_episode_count":15})).unwrap(),
        ];
        let details:EnhancedSeriesDetails=serde_json::from_value(serde_json::json!({
            "id":42,"name":"Rich series","primary_poster_iid":poster,"images":MediaImages::default(),"external_ids":{},
            "cast":cast_members,"crew":crew,"episode_run_time":[43,57],"original_language":"de",
            "metadata_coverage":[{"field":"cast","scope":"series_aggregate","fetched_at":1700000000},{"field":"crew","scope":"series_aggregate","fetched_at":1700000000},{"field":"keywords","scope":"series","fetched_at":1700000000}],
        })).unwrap();
        let mut tx = pool.begin().await.unwrap();
        persist_series_metadata(&mut tx, series_id, 42, &details)
            .await
            .unwrap();
        tx.commit().await.unwrap();
        let normalized:(Option<i32>,Option<i32>,Option<i32>)=sqlx::query_as("SELECT episode_count,total_episode_count,order_index FROM series_cast WHERE series_id=$1 AND person_tmdb_id=130")
            .bind(series_id).fetch_one(&pool).await.unwrap();
        assert_eq!(normalized, (Some(7), Some(47), Some(30)));
        let job_counts:Vec<(String,Option<i32>,Option<i32>)>=sqlx::query_as("SELECT job,episode_count,total_episode_count FROM series_crew WHERE series_id=$1 ORDER BY job")
            .bind(series_id).fetch_all(&pool).await.unwrap();
        assert_eq!(
            job_counts,
            vec![
                ("Story Editor".into(), Some(11), Some(15)),
                ("Writer".into(), Some(9), Some(15))
            ]
        );
        let exact_count:i64=sqlx::query_scalar("SELECT count(*) FROM media_credit_entries WHERE media_kind='series' AND media_id=$1 AND credit_kind='cast'")
            .bind(series_id).fetch_one(&pool).await.unwrap();
        assert_eq!(exact_count, 32);
        let loaded = load_series_details(&pool, series_id).await.unwrap();
        assert_eq!(loaded.cast.len(), 32);
        assert_eq!(loaded.crew.len(), 2);
        assert_eq!(
            loaded.cast[31].credit_id.as_deref(),
            Some("alternate-credit")
        );
        assert_eq!(loaded.cast[31].episode_count, Some(3));
        assert!(loaded.cast[30].image_id.is_some());
        assert!(loaded.cast.iter().all(|c| c.person_id.is_some()));
        assert_eq!(loaded.episode_run_time, vec![43, 57]);
        assert_eq!(loaded.original_language.as_deref(), Some("de"));
        let coverage = load_metadata_coverage(&pool, "series", series_id)
            .await
            .unwrap();
        assert!(!coverage.iter().any(|c| c.scope == "episode_guest"));
        assert!(coverage.iter().any(|c| c.field == "keywords"));
        assert!(loaded.keywords.is_empty()); // known empty, unlike missing guests
        let bulk = load_series_details_bulk(&pool, &[series_id]).await.unwrap();
        assert_eq!(bulk[&series_id].cast, loaded.cast);
        // Cache refresh fences identity and rolls back before changing facts.
        let wrong = serde_json::to_value(&loaded).unwrap();
        assert!(
            refresh_metadata_snapshot(&pool, "series", series_id, 99, wrong)
                .await
                .is_err()
        );
        assert_eq!(
            load_series_details(&pool, series_id)
                .await
                .unwrap()
                .cast
                .len(),
            32
        );
        let mut partial = serde_json::to_value(&loaded).unwrap();
        partial["cast"] = serde_json::json!([]);
        partial["metadata_coverage"] = serde_json::json!([{"field":"keywords","scope":"series","fetched_at":1700000001}]);
        refresh_metadata_snapshot(&pool, "series", series_id, 42, partial)
            .await
            .unwrap();
        let retained = load_series_details(&pool, series_id).await.unwrap();
        assert_eq!(retained.cast.len(), 32);
        assert!(
            retained
                .metadata_coverage
                .iter()
                .any(|c| c.field == "cast" && c.fetched_at == 1700000000)
        );
        sqlx::query("DELETE FROM series WHERE id=$1")
            .bind(series_id)
            .execute(&pool)
            .await
            .unwrap();
        assert!(
            load_metadata_snapshot::<serde_json::Value>(
                &pool, "series", series_id
            )
            .await
            .unwrap()
            .is_none()
        );
    }
}
