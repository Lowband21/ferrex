use crate::{
    api::types::content_access::UpdateContentAccessRequest,
    database::repository_ports::content_access::ContentAccessRepository,
    domain::content_access::{AccountContentPolicy, AuthorizedCorpus},
    error::{MediaError, Result},
    types::LibraryId,
};
use async_trait::async_trait;
use ferrex_model::MediaID;
use sqlx::PgPool;
use uuid::Uuid;

#[derive(Debug, Clone)]
pub struct PostgresContentAccessRepository {
    pool: PgPool,
}
impl PostgresContentAccessRepository {
    pub fn new(pool: PgPool) -> Self {
        Self { pool }
    }
    async fn current(&self, corpus: &AuthorizedCorpus) -> Result<bool> {
        Ok(sqlx::query_scalar!(r#"SELECT EXISTS (SELECT 1 FROM account_content_policies p JOIN users u ON u.id = p.account_id CROSS JOIN content_access_server s WHERE p.account_id = $1 AND p.revision = $2 AND u.is_active AND s.server_id = $3 AND s.corpus_revision = $4) AS "current!""#,
            corpus.account_id(), corpus.policy_revision(), corpus.server_id(), corpus.corpus_revision()).fetch_one(&self.pool).await?)
    }
    fn ids(corpus: &AuthorizedCorpus) -> Vec<Uuid> {
        corpus.library_ids().iter().map(|id| id.0).collect()
    }
}
#[async_trait]
impl ContentAccessRepository for PostgresContentAccessRepository {
    async fn resolve_corpus(
        &self,
        account_id: Uuid,
    ) -> Result<AuthorizedCorpus> {
        // One statement snapshots identity, revisions and grants atomically.
        let row = sqlx::query!(r#"SELECT s.server_id, p.revision, s.corpus_revision, ARRAY(SELECT l.id FROM libraries l WHERE p.all_libraries OR EXISTS (SELECT 1 FROM account_library_grants g WHERE g.account_id = p.account_id AND g.library_id = l.id) ORDER BY l.id) AS "library_ids!" FROM account_content_policies p JOIN users u ON u.id = p.account_id CROSS JOIN content_access_server s WHERE p.account_id = $1 AND u.is_active"#, account_id)
            .fetch_optional(&self.pool).await?.ok_or_else(|| MediaError::NotFound("Account not found".into()))?;
        Ok(AuthorizedCorpus::from_policy(
            account_id,
            row.server_id,
            row.revision,
            row.corpus_revision,
            row.library_ids.into_iter().map(LibraryId).collect(),
        ))
    }
    async fn get_policy(
        &self,
        account_id: Uuid,
    ) -> Result<AccountContentPolicy> {
        let row = sqlx::query!(r#"SELECT p.account_id, p.all_libraries, p.revision, p.updated_at, p.updated_by, ARRAY(SELECT library_id FROM account_library_grants g WHERE g.account_id = p.account_id ORDER BY library_id) AS "library_ids!" FROM account_content_policies p WHERE p.account_id = $1"#, account_id)
            .fetch_optional(&self.pool).await?.ok_or_else(|| MediaError::NotFound("Account not found".into()))?;
        Ok(AccountContentPolicy {
            account_id,
            all_libraries: row.all_libraries,
            library_ids: row.library_ids.into_iter().map(LibraryId).collect(),
            revision: row.revision,
            updated_at: row.updated_at,
            updated_by: row.updated_by,
        })
    }
    async fn update_policy(
        &self,
        account_id: Uuid,
        updated_by: Uuid,
        request: UpdateContentAccessRequest,
    ) -> Result<AccountContentPolicy> {
        if request.expected_revision < 1
            || request.library_ids.len() > 1024
            || (request.all_libraries && !request.library_ids.is_empty())
        {
            return Err(MediaError::InvalidMedia("Use all_libraries or an explicit library list, with the current policy revision".into()));
        }
        let mut ids: Vec<Uuid> =
            request.library_ids.iter().map(|id| id.0).collect();
        ids.sort();
        ids.dedup();
        let mut tx = self.pool.begin().await?;
        let revision = sqlx::query_scalar!("SELECT revision FROM account_content_policies WHERE account_id = $1 FOR UPDATE", account_id).fetch_optional(&mut *tx).await?.ok_or_else(|| MediaError::NotFound("Account not found".into()))?;
        if revision != request.expected_revision {
            return Err(MediaError::Conflict(
                "Content policy has changed; reload it before saving".into(),
            ));
        }
        let existing = sqlx::query_scalar!("SELECT id FROM libraries WHERE id = ANY($1) ORDER BY id FOR KEY SHARE", &ids).fetch_all(&mut *tx).await?;
        if existing.len() != ids.len() {
            return Err(MediaError::InvalidMedia(
                "One or more libraries do not exist".into(),
            ));
        }
        sqlx::query!(
            "DELETE FROM account_library_grants WHERE account_id = $1",
            account_id
        )
        .execute(&mut *tx)
        .await?;
        sqlx::query!("INSERT INTO account_library_grants (account_id, library_id) SELECT $1, unnest($2::uuid[])", account_id, &ids).execute(&mut *tx).await?;
        let row = sqlx::query!("UPDATE account_content_policies SET all_libraries = $2, revision = revision + 1, updated_at = now(), updated_by = $3 WHERE account_id = $1 RETURNING revision, updated_at, updated_by", account_id, request.all_libraries, updated_by).fetch_one(&mut *tx).await?;
        let policy = AccountContentPolicy {
            account_id,
            all_libraries: request.all_libraries,
            library_ids: ids.into_iter().map(LibraryId).collect(),
            revision: row.revision,
            updated_at: row.updated_at,
            updated_by: row.updated_by,
        };
        tx.commit().await?;
        Ok(policy)
    }
    async fn ensure_media_access(
        &self,
        corpus: &AuthorizedCorpus,
        media_id: MediaID,
    ) -> Result<bool> {
        if !self.current(corpus).await? {
            return Ok(false);
        }
        let ids = Self::ids(corpus);
        Ok(match media_id {
            MediaID::Movie(id) => sqlx::query_scalar!(r#"SELECT EXISTS (SELECT 1 FROM movie_references WHERE id = $1 AND library_id = ANY($2)) AS "allowed!""#, id.as_uuid(), &ids).fetch_one(&self.pool).await?,
            MediaID::Series(id) => sqlx::query_scalar!(r#"SELECT EXISTS (SELECT 1 FROM series WHERE id = $1 AND library_id = ANY($2)) AS "allowed!""#, id.as_uuid(), &ids).fetch_one(&self.pool).await?,
            MediaID::Season(id) => sqlx::query_scalar!(r#"SELECT EXISTS (SELECT 1 FROM season_references r JOIN series s ON s.id = r.series_id WHERE r.id = $1 AND r.library_id = ANY($2) AND s.library_id = r.library_id) AS "allowed!""#, id.as_uuid(), &ids).fetch_one(&self.pool).await?,
            MediaID::Episode(id) => sqlx::query_scalar!(r#"SELECT EXISTS (SELECT 1 FROM episode_references r JOIN series s ON s.id = r.series_id JOIN media_files f ON f.id = r.file_id WHERE r.id = $1 AND s.library_id = ANY($2) AND f.library_id = s.library_id) AS "allowed!""#, id.as_uuid(), &ids).fetch_one(&self.pool).await?,
        })
    }
    async fn ensure_file_access(
        &self,
        corpus: &AuthorizedCorpus,
        file_id: Uuid,
    ) -> Result<bool> {
        if !self.current(corpus).await? {
            return Ok(false);
        }
        Ok(sqlx::query_scalar!(r#"SELECT EXISTS (SELECT 1 FROM media_files WHERE (id = $1 OR media_id = $1) AND library_id = ANY($2)) AS "allowed!""#, file_id, &Self::ids(corpus)).fetch_one(&self.pool).await?)
    }
    async fn ensure_image_access(
        &self,
        corpus: &AuthorizedCorpus,
        iid: Uuid,
    ) -> Result<bool> {
        if !self.current(corpus).await? {
            return Ok(false);
        }
        Ok(sqlx::query_scalar!(
            r#"SELECT content_account_can_read_image($1, $2) AS "allowed!""#,
            corpus.account_id(),
            iid
        )
        .fetch_one(&self.pool)
        .await?)
    }
    async fn ensure_blob_access(
        &self,
        corpus: &AuthorizedCorpus,
        token: &str,
    ) -> Result<bool> {
        if !self.current(corpus).await? {
            return Ok(false);
        }
        Ok(sqlx::query_scalar!(
            r#"SELECT content_account_can_read_blob($1, $2) AS "allowed!""#,
            corpus.account_id(),
            token
        )
        .fetch_one(&self.pool)
        .await?)
    }
}
