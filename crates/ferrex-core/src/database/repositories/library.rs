use std::path::PathBuf;

use async_trait::async_trait;
use ferrex_model::{MovieReferenceBatchSize, catalog::LibraryFamily};
use serde_json::{Value, json};
use sqlx::{PgExecutor, PgPool};
use uuid::Uuid;

use super::{known_titles, match_verdicts};
use crate::{
    database::repository_ports::library::LibraryRepository,
    domain::server_changes::{Author, Change, Target},
    error::{MediaError, Result},
    types::{
        details::LibraryReference,
        ids::LibraryId,
        library::{Library, LibraryType},
    },
};

#[derive(Clone, Debug)]
pub struct PostgresLibraryRepository {
    pool: PgPool,
    author: Author,
    anime: Option<(bool, bool)>,
}

impl PostgresLibraryRepository {
    pub fn new(pool: PgPool) -> Self {
        Self {
            pool,
            author: Author::default(),
            anime: None,
        }
    }

    /// Who creates, changes and removes libraries, for the record of changes.
    pub fn by(mut self, author: Author) -> Self {
        self.author = author;
        self
    }

    /// Compare and save this preference under the same lock as the name
    /// and folders. Missing means that the caller does not manage profiles.
    pub fn with_anime(mut self, change: Option<(bool, bool)>) -> Self {
        self.anime = change;
        self
    }

    /// The initial scan must see the same matching policy as every rescan.
    async fn save_anime(
        tx: &mut sqlx::PgConnection,
        id: LibraryId,
        seen: bool,
        wanted: bool,
    ) -> Result<()> {
        let saved = sqlx::query!(
            "UPDATE libraries SET anime_profile = $2
                 WHERE id = $1 AND anime_profile = $3
                    AND library_type IN ('movies', 'tvshows')",
            id.as_uuid(),
            wanted,
            seen,
        )
        .execute(&mut *tx)
        .await?;
        if saved.rows_affected() != 1 {
            return Err(MediaError::Conflict(
                "Anime matching changed. Look at the library again before saving".into(),
            ));
        }
        Ok(())
    }

    /// Only called for an enabled operator console.
    pub async fn anime_libraries(&self, reader: Uuid) -> Result<Vec<Uuid>> {
        Ok(sqlx::query_scalar!(
            "SELECT id FROM libraries WHERE anime_profile
                AND ferrex.content_account_can_read_library($1, id)",
            reader,
        )
        .fetch_all(&self.pool)
        .await?)
    }

    fn pool(&self) -> &PgPool {
        &self.pool
    }

    fn encode_type(library_type: LibraryType) -> &'static str {
        LibraryFamily::from(library_type).code()
    }

    fn decode_type(value: &str) -> Option<LibraryType> {
        LibraryFamily::from_code(value)?.video_library()
    }

    async fn find<'e>(
        store: impl PgExecutor<'e>,
        id: LibraryId,
    ) -> Result<Option<Library>> {
        let row = sqlx::query!(
            r#"
            SELECT
                id,
                name,
                library_type,
                paths,
                scan_interval_minutes,
                last_scan,
                enabled,
                auto_scan,
                watch_for_changes,
                analyze_on_scan,
                max_retry_attempts,
                movie_ref_batch_size,
                created_at,
                updated_at
            FROM libraries
            WHERE id = $1
            "#,
            id.as_uuid()
        )
        .fetch_optional(store)
        .await
        .map_err(|e| {
            MediaError::Internal(format!("Database query failed: {}", e))
        })?;

        let Some(row) = row else {
            return Ok(None);
        };

        let Some(library_type) = Self::decode_type(&row.library_type) else {
            // This repository hydrates the film/TV scanner configuration.
            return Ok(None);
        };

        Ok(Some(Library {
            id: LibraryId(row.id),
            name: row.name,
            library_type,
            paths: row.paths.into_iter().map(PathBuf::from).collect(),
            scan_interval_minutes: row.scan_interval_minutes as u32,
            last_scan: row.last_scan,
            enabled: row.enabled,
            auto_scan: row.auto_scan,
            watch_for_changes: row.watch_for_changes,
            analyze_on_scan: row.analyze_on_scan,
            max_retry_attempts: row.max_retry_attempts as u32,
            movie_ref_batch_size: MovieReferenceBatchSize::new(
                row.movie_ref_batch_size as u32,
            )
            .map_err(|e| {
                MediaError::InvalidMedia(format!(
                    "Invalid movie_ref_batch_size for library {}: {}",
                    row.id, e
                ))
            })?,
            created_at: row.created_at,
            updated_at: row.updated_at,
            media: None,
        }))
    }
}

/// What people set for a library, as the record of changes shows it.
fn settings(library: &Library) -> Value {
    // Names every field, so that a new setting cannot be left out.
    let Library {
        id: _,
        name,
        library_type,
        paths,
        scan_interval_minutes,
        last_scan: _,
        enabled,
        auto_scan,
        watch_for_changes,
        analyze_on_scan,
        max_retry_attempts,
        movie_ref_batch_size,
        created_at: _,
        updated_at: _,
        media: _,
    } = library;
    let paths = paths.iter().map(|path| path.to_string_lossy());
    json!({
        "name": name,
        "library_type": PostgresLibraryRepository::encode_type(*library_type),
        "paths": paths.collect::<Vec<_>>(),
        "scan_interval_minutes": scan_interval_minutes,
        "enabled": enabled,
        "auto_scan": auto_scan,
        "watch_for_changes": watch_for_changes,
        "analyze_on_scan": analyze_on_scan,
        "max_retry_attempts": max_retry_attempts,
        "movie_ref_batch_size": movie_ref_batch_size.get(),
    })
}

#[async_trait]
impl LibraryRepository for PostgresLibraryRepository {
    async fn create_library(&self, mut library: Library) -> Result<LibraryId> {
        let paths: Vec<String> = library
            .paths
            .iter()
            .map(|p| p.to_string_lossy().to_string())
            .collect();

        let library_type = Self::encode_type(library.library_type);
        let known = known_titles::library_id(
            self.pool(),
            library_type,
            &library.name,
            &paths,
        )
        .await?;
        library.id = known.unwrap_or(library.id);
        let mut tx = self.pool().begin().await?;

        sqlx::query!(
            r#"
            INSERT INTO libraries (
                id,
                name,
                library_type,
                paths,
                scan_interval_minutes,
                enabled,
                auto_scan,
                watch_for_changes,
                analyze_on_scan,
                max_retry_attempts,
                movie_ref_batch_size
            )
            VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11)
            "#,
            library.id.as_uuid(),
            library.name,
            library_type,
            &paths,
            library.scan_interval_minutes as i32,
            library.enabled,
            library.auto_scan,
            library.watch_for_changes,
            library.analyze_on_scan,
            library.max_retry_attempts as i32,
            library.movie_ref_batch_size.get() as i32,
        )
        .execute(&mut *tx)
        .await
        .map_err(|e| {
            if e.as_database_error()
                .is_some_and(|db| db.constraint() == Some("libraries_name_key"))
            {
                return MediaError::Conflict(
                    "A library with this name already exists".into(),
                );
            }
            MediaError::Internal(format!("Failed to create library: {}", e))
        })?;
        let mut next = settings(&library);
        if let Some((_, wanted)) = self.anime {
            Self::save_anime(&mut tx, library.id, false, wanted).await?;
            next["anime_profile"] = json!(wanted);
        }
        let change = Change::new(
            "library.create",
            Target::library(library.id, &library.name),
            format!("Added the library {}", library.name),
        )
        .after(next);
        self.author.record(&mut *tx, change).await?;
        match_verdicts::come_along(&mut tx, library.id.to_uuid()).await?;
        tx.commit().await?;

        Ok(library.id)
    }

    async fn get_library(&self, id: LibraryId) -> Result<Option<Library>> {
        Self::find(self.pool(), id).await
    }

    async fn anime_profile(&self, id: LibraryId) -> Result<bool> {
        Ok(sqlx::query_scalar!(
            "SELECT anime_profile FROM libraries WHERE id = $1",
            id.as_uuid(),
        )
        .fetch_optional(&self.pool)
        .await?
        .unwrap_or(false))
    }

    async fn refresh_film_names(
        &self,
        library: LibraryId,
        files: &[(String, Vec<String>)],
    ) -> Result<()> {
        for chunk in files.chunks(256) {
            let paths = chunk
                .iter()
                .map(|(path, _)| path.clone())
                .collect::<Vec<_>>();
            let names = chunk
                .iter()
                .map(|(_, names)| json!(names))
                .collect::<Vec<_>>();
            sqlx::query!(
                "WITH inputs AS MATERIALIZED (
                    SELECT f.id,ARRAY(SELECT jsonb_array_elements_text(v.labels)) AS names
                      FROM unnest($2::text[],$3::jsonb[]) v(path,labels)
                      JOIN ferrex.media_files f ON f.library_id=$1 AND f.file_path=v.path AND f.media_type='movie'
                      JOIN ferrex.libraries l ON l.id=f.library_id AND l.enabled AND l.anime_profile
                           AND l.library_type='movies' AND l.private_owner_id IS NULL
                     WHERE current_setting('ferrex.catalog_anime',true)='on'
                 ), removed AS (
                    DELETE FROM ferrex.profile_film_names n USING inputs i
                     WHERE n.file_id=i.id AND cardinality(i.names)=0 RETURNING n.file_id
                 ), changed AS (
                    INSERT INTO ferrex.profile_film_names AS n(file_id,names)
                    SELECT id,names FROM inputs WHERE cardinality(names)>0
                    ON CONFLICT(file_id) DO UPDATE SET names=excluded.names
                      WHERE n.names IS DISTINCT FROM excluded.names RETURNING file_id
                 )
                 INSERT INTO ferrex.catalog_publications AS p(library_id,revision)
                 SELECT $1,1 WHERE EXISTS(SELECT FROM removed) OR EXISTS(SELECT FROM changed)
                 ON CONFLICT(library_id) DO UPDATE SET revision=p.revision+1",
                library.0, &paths,&names as &[Value]
            ).execute(&self.pool).await?;
        }
        Ok(())
    }

    async fn refresh_episode_orders(
        &self,
        library: LibraryId,
        files: &[(Uuid, crate::api::types::catalog::AnimeTags)],
    ) -> Result<()> {
        if files.is_empty() {
            return Ok(());
        }
        let mut tx = self.pool.begin().await?;
        for chunk in files.chunks(256) {
            let ids = chunk.iter().map(|(id, _)| *id).collect::<Vec<_>>();
            let tags = chunk
                .iter()
                .map(|(_, tags)| serde_json::to_value(tags))
                .collect::<std::result::Result<Vec<_>, _>>()?;
            sqlx::query!(
                "WITH changed AS (
                    UPDATE ferrex.episode_file_memberships m
                       SET source=coalesce(nullif(m.source,'null'::jsonb),'{}'::jsonb) ||
                         jsonb_build_object('sidecar',
                           coalesce(nullif(m.source->'sidecar','null'::jsonb),'{}'::jsonb) ||
                           jsonb_build_object('anime',input.tags))
                      FROM unnest($2::uuid[],$3::jsonb[]) input(id,tags)
                      JOIN ferrex.media_files f ON f.id=input.id AND f.library_id=$1 AND f.media_type='episode'
                      JOIN ferrex.libraries l ON l.id=f.library_id AND l.enabled AND l.anime_profile
                           AND l.library_type='tvshows' AND l.private_owner_id IS NULL
                      JOIN ferrex.episode_references e ON e.file_id=f.id
                      JOIN ferrex.series s ON s.id=e.series_id AND s.library_id=l.id
                     WHERE current_setting('ferrex.catalog_anime',true)='on'
                       AND m.file_id=input.id AND m.episode_id=e.id
                       AND m.source #> '{sidecar,anime}' IS DISTINCT FROM input.tags
                 RETURNING m.episode_id
                )
                INSERT INTO ferrex.catalog_publications AS p(library_id,revision)
                SELECT $1,1 WHERE EXISTS(SELECT FROM changed)
                ON CONFLICT(library_id) DO UPDATE SET revision=p.revision+1",
                library.0, &ids, &tags as &[Value]
            ).execute(&mut *tx).await?;
        }
        tx.commit().await?;
        Ok(())
    }

    async fn list_libraries(&self) -> Result<Vec<Library>> {
        let rows = sqlx::query!(
            r#"
            SELECT
                id,
                name,
                library_type,
                paths,
                scan_interval_minutes,
                last_scan,
                enabled,
                auto_scan,
                watch_for_changes,
                analyze_on_scan,
                max_retry_attempts,
                movie_ref_batch_size,
                created_at,
                updated_at
            FROM libraries
            ORDER BY name
            "#
        )
        .fetch_all(self.pool())
        .await
        .map_err(|e| {
            MediaError::Internal(format!("Database query failed: {}", e))
        })?;

        let mut libraries = Vec::with_capacity(rows.len());
        for row in rows {
            let Some(library_type) = Self::decode_type(&row.library_type)
            else {
                continue;
            };

            libraries.push(Library {
                id: LibraryId(row.id),
                name: row.name,
                library_type,
                paths: row.paths.into_iter().map(PathBuf::from).collect(),
                scan_interval_minutes: row.scan_interval_minutes as u32,
                last_scan: row.last_scan,
                enabled: row.enabled,
                auto_scan: row.auto_scan,
                watch_for_changes: row.watch_for_changes,
                analyze_on_scan: row.analyze_on_scan,
                max_retry_attempts: row.max_retry_attempts as u32,
                movie_ref_batch_size: MovieReferenceBatchSize::new(
                    row.movie_ref_batch_size as u32,
                )
                .map_err(|e| {
                    MediaError::InvalidMedia(format!(
                        "Invalid movie_ref_batch_size for library {}: {}",
                        row.id, e
                    ))
                })?,
                created_at: row.created_at,
                updated_at: row.updated_at,
                media: None,
            });
        }

        Ok(libraries)
    }

    async fn update_library(
        &self,
        was: &Library,
        library: Library,
    ) -> Result<()> {
        let id = library.id;
        let paths: Vec<String> = library
            .paths
            .iter()
            .map(|p| p.to_string_lossy().to_string())
            .collect();

        let library_type = Self::encode_type(library.library_type);
        let mut tx = self.pool().begin().await?;
        sqlx::query!(
            "SELECT id FROM libraries WHERE id = $1 FOR UPDATE",
            id.as_uuid()
        )
        .fetch_optional(&mut *tx)
        .await?;
        let before = Self::find(&mut *tx, id)
            .await?
            .ok_or_else(|| MediaError::NotFound("Library not found".into()))?;
        if settings(&before) != settings(was) {
            return Err(MediaError::Conflict(
                "This library was changed meanwhile. Look at it again before \
                 you save"
                    .into(),
            ));
        }

        sqlx::query!(
            r#"
            UPDATE libraries
            SET
                name = $1,
                library_type = $2,
                paths = $3,
                scan_interval_minutes = $4,
                enabled = $5,
                auto_scan = $6,
                watch_for_changes = $7,
                analyze_on_scan = $8,
                max_retry_attempts = $9,
                movie_ref_batch_size = $10,
                updated_at = NOW()
            WHERE id = $11
            "#,
            library.name,
            library_type,
            &paths,
            library.scan_interval_minutes as i32,
            library.enabled,
            library.auto_scan,
            library.watch_for_changes,
            library.analyze_on_scan,
            library.max_retry_attempts as i32,
            library.movie_ref_batch_size.get() as i32,
            id.as_uuid(),
        )
        .execute(&mut *tx)
        .await
        .map_err(|e| {
            if e.as_database_error()
                .is_some_and(|db| db.constraint() == Some("libraries_name_key"))
            {
                return MediaError::Conflict(
                    "A library with this name already exists".into(),
                );
            }
            MediaError::Internal(format!("Failed to update library: {}", e))
        })?;
        let (mut previous, mut next) = (settings(&before), settings(&library));
        if let Some((seen, wanted)) = self.anime {
            Self::save_anime(&mut tx, id, seen, wanted).await?;
            previous["anime_profile"] = json!(seen);
            next["anime_profile"] = json!(wanted);
        }
        let change = Change::edit(
            "library.update",
            Target::library(id, &library.name),
            previous,
            next,
            |names| format!("Changed the library {}: {names}", library.name),
        );
        self.author.record(&mut *tx, change).await?;
        let new = library.paths.iter();
        let new = new.filter(|folder| !before.paths.contains(folder));
        let new: Vec<_> = new
            .map(|folder| folder.to_string_lossy())
            .map(|folder| format!("{}/", folder.trim_end_matches('/')))
            .collect();
        if !new.is_empty() {
            match_verdicts::come_along(&mut tx, id.to_uuid()).await?;
            // The library can have had them before. What is in them can have
            // been in another one since, or nowhere.
            sqlx::query!(
                "DELETE FROM scan_cursors
                 WHERE library_id = $1
                   AND (folder_path_norm || '/') ^@ ANY($2::text[])",
                id.as_uuid(),
                &new,
            )
            .execute(&mut *tx)
            .await?;
        }
        tx.commit().await?;

        Ok(())
    }

    async fn delete_library(&self, id: LibraryId) -> Result<()> {
        let mut tx = self.pool().begin().await?;
        // Takes the locks in the order that everybody keeps to.
        known_titles::remember_library(&mut tx, id).await?;
        let library = sqlx::query!(
            "SELECT name FROM libraries WHERE id = $1 FOR UPDATE",
            id.as_uuid()
        )
        .fetch_optional(&mut *tx)
        .await?;
        let Some(library) = library else {
            return Ok(());
        };
        // Recorded first: afterwards nothing tells whether it was private.
        let change = Change::new(
            "library.delete",
            Target::library(id, &library.name),
            format!("Removed the library {}", library.name),
        );
        let change = match Self::find(&mut *tx, id).await? {
            Some(library) => change.before(settings(&library)),
            None => change,
        };
        self.author.record(&mut *tx, change).await?;
        sqlx::query!("DELETE FROM libraries WHERE id = $1", id.as_uuid())
            .execute(&mut *tx)
            .await
            .map_err(|e| {
                MediaError::Internal(format!("Delete failed: {}", e))
            })?;
        tx.commit().await?;

        Ok(())
    }

    async fn update_library_last_scan(&self, id: LibraryId) -> Result<()> {
        sqlx::query!(
            "UPDATE libraries SET last_scan = NOW(), updated_at = NOW() WHERE id = $1",
            id.as_uuid()
        )
            .execute(self.pool())
            .await
            .map_err(|e| MediaError::Internal(format!("Update failed: {}", e)))?;

        Ok(())
    }

    async fn list_library_references(&self) -> Result<Vec<LibraryReference>> {
        let rows = sqlx::query!(
            "SELECT id, name, library_type, paths FROM libraries WHERE enabled = true ORDER BY name"
        )
            .fetch_all(self.pool())
            .await
            .map_err(|e| MediaError::Internal(format!("Database query failed: {}", e)))?;

        let mut libraries = Vec::with_capacity(rows.len());
        for row in rows {
            let Some(library_type) = Self::decode_type(&row.library_type)
            else {
                continue;
            };

            libraries.push(LibraryReference {
                id: LibraryId(row.id),
                name: row.name,
                library_type,
                paths: row.paths.into_iter().map(PathBuf::from).collect(),
            });
        }

        Ok(libraries)
    }

    async fn catalog_directory(
        &self,
        corpus: &crate::domain::content_access::AuthorizedCorpus,
    ) -> Result<Vec<ferrex_model::catalog::CatalogLibrary>> {
        let scope: Vec<_> =
            corpus.library_ids().iter().map(|id| id.0).collect();
        let rows = sqlx::query!(
            r#"SELECT id, name, library_type, private_owner_id IS NOT NULL AS "private!", enabled
               FROM libraries WHERE id = ANY($1) AND ferrex.content_account_can_read_library($2,id)
               ORDER BY lower(name),id"#,
            &scope, corpus.account_id()
        ).fetch_all(self.pool()).await?;
        rows.into_iter()
            .map(|row| {
                let family = LibraryFamily::from_code(&row.library_type)
                    .ok_or_else(|| {
                        MediaError::InvalidMedia(
                            "Unknown catalog family".into(),
                        )
                    })?;
                Ok(ferrex_model::catalog::CatalogLibrary {
                    id: LibraryId(row.id),
                    name: row.name,
                    family,
                    private: row.private,
                    enabled: row.enabled,
                })
            })
            .collect()
    }

    async fn video_references_in(
        &self,
        corpus: &crate::domain::content_access::AuthorizedCorpus,
    ) -> Result<Vec<LibraryReference>> {
        let scope: Vec<_> =
            corpus.library_ids().iter().map(|id| id.0).collect();
        let rows = sqlx::query!(
            "SELECT id, name, library_type, paths FROM libraries WHERE id = ANY($1) AND library_type IN ('movies','tvshows') AND ferrex.content_account_can_read_library($2,id) ORDER BY id",
            &scope, corpus.account_id()
        ).fetch_all(self.pool()).await?;
        rows.into_iter()
            .map(|row| {
                Ok(LibraryReference {
                    id: LibraryId(row.id),
                    name: row.name,
                    library_type: Self::decode_type(&row.library_type)
                        .ok_or_else(|| {
                            MediaError::InvalidMedia(
                                "Expected film or series library".into(),
                            )
                        })?,
                    paths: row.paths.into_iter().map(PathBuf::from).collect(),
                })
            })
            .collect()
    }

    async fn get_library_reference(
        &self,
        id: Uuid,
    ) -> Result<LibraryReference> {
        let row = sqlx::query!(
            "SELECT id, name, library_type, paths FROM libraries WHERE id = $1",
            id
        )
        .fetch_optional(self.pool())
        .await
        .map_err(|e| {
            MediaError::Internal(format!("Database query failed: {}", e))
        })?;

        let Some(row) = row else {
            return Err(MediaError::NotFound("Library not found".to_string()));
        };

        let library_type =
            Self::decode_type(&row.library_type).ok_or_else(|| {
                MediaError::NotFound("Film or series library not found".into())
            })?;

        Ok(LibraryReference {
            id: LibraryId(row.id),
            name: row.name,
            library_type,
            paths: row.paths.into_iter().map(PathBuf::from).collect(),
        })
    }
}
