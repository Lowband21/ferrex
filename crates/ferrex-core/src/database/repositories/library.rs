use std::path::PathBuf;

use async_trait::async_trait;
use ferrex_model::{MovieReferenceBatchSize, catalog::LibraryFamily};
use sqlx::PgPool;
use uuid::Uuid;

use crate::{
    database::repository_ports::library::LibraryRepository,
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
}

impl PostgresLibraryRepository {
    pub fn new(pool: PgPool) -> Self {
        Self { pool }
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
}

#[async_trait]
impl LibraryRepository for PostgresLibraryRepository {
    async fn create_library(&self, library: Library) -> Result<LibraryId> {
        let paths: Vec<String> = library
            .paths
            .iter()
            .map(|p| p.to_string_lossy().to_string())
            .collect();

        let library_type = Self::encode_type(library.library_type);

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
        .execute(self.pool())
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

        Ok(library.id)
    }

    async fn get_library(&self, id: LibraryId) -> Result<Option<Library>> {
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
        .fetch_optional(self.pool())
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
        id: LibraryId,
        library: Library,
    ) -> Result<()> {
        let paths: Vec<String> = library
            .paths
            .iter()
            .map(|p| p.to_string_lossy().to_string())
            .collect();

        let library_type = Self::encode_type(library.library_type);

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
        .execute(self.pool())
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

        Ok(())
    }

    async fn delete_library(&self, id: LibraryId) -> Result<()> {
        sqlx::query!("DELETE FROM libraries WHERE id = $1", id.as_uuid())
            .execute(self.pool())
            .await
            .map_err(|e| {
                MediaError::Internal(format!("Delete failed: {}", e))
            })?;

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
