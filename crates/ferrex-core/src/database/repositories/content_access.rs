use crate::{
    api::types::content_access::UpdateContentAccessRequest,
    database::repository_ports::content_access::{
        BlobAuthorization, ContentAccessRepository,
    },
    domain::content_access::{AccountContentPolicy, AuthorizedCorpus},
    error::{MediaError, Result},
    types::LibraryId,
};
use async_trait::async_trait;
use ferrex_model::{EpisodeID, MediaID, MovieID, SeasonID, SeriesID};
use sqlx::{
    PgPool, Postgres,
    postgres::{PgArguments, PgRow},
    query::QueryScalar,
};
use std::collections::HashSet;
use uuid::Uuid;

/// The corpus is still the account's current authority: same policy revision,
/// active user, same server and corpus revision. Every authority statement
/// below starts from this one predicate, so the currency check and the grant
/// check read one snapshot in one round trip. Parameters $1 account, $2 policy
/// revision, $3 server id and $4 corpus revision are bound by
/// [`corpus_scalar`]; statement-specific parameters start at $5.
macro_rules! corpus_is_current {
    () => {
        "EXISTS (SELECT 1 FROM account_content_policies p JOIN users u ON u.id = p.account_id CROSS JOIN content_access_server s WHERE p.account_id = $1 AND p.revision = $2 AND u.is_active AND s.server_id = $3 AND s.corpus_revision = $4)"
    };
}

// Single-item checks ($5 item, $6 permitted library ids).
const MOVIE_ACCESS: &str = concat!(
    "SELECT ",
    corpus_is_current!(),
    " AND EXISTS (SELECT 1 FROM movie_references WHERE id = $5 AND library_id = ANY($6))"
);
const SERIES_ACCESS: &str = concat!(
    "SELECT ",
    corpus_is_current!(),
    " AND EXISTS (SELECT 1 FROM series WHERE id = $5 AND library_id = ANY($6))"
);
const SEASON_ACCESS: &str = concat!(
    "SELECT ",
    corpus_is_current!(),
    " AND EXISTS (SELECT 1 FROM season_references r JOIN series s ON s.id = r.series_id WHERE r.id = $5 AND r.library_id = ANY($6) AND s.library_id = r.library_id)"
);
const EPISODE_ACCESS: &str = concat!(
    "SELECT ",
    corpus_is_current!(),
    " AND EXISTS (SELECT 1 FROM episode_references r JOIN series s ON s.id = r.series_id JOIN media_files f ON f.id = r.file_id WHERE r.id = $5 AND s.library_id = ANY($6) AND f.library_id = s.library_id)"
);
const FILE_ACCESS: &str = concat!(
    "SELECT ",
    corpus_is_current!(),
    " AND EXISTS (SELECT 1 FROM media_files WHERE (id = $5 OR media_id = $5) AND library_id = ANY($6))"
);
// The SQL functions stay the single authority for image and blob delivery.
const IMAGE_ACCESS: &str = concat!(
    "SELECT ",
    corpus_is_current!(),
    " AND content_account_can_read_image($1, $5)"
);
const BLOB_ACCESS: &str = concat!(
    "SELECT ",
    corpus_is_current!(),
    " AND content_account_can_read_blob($1, $5)"
);

// Batched checks ($5 item array, $6 permitted library ids). The joins and
// library predicates are exactly those of the single-item statements above.
const MOVIES_ACCESS: &str = concat!(
    "SELECT id FROM movie_references WHERE ",
    corpus_is_current!(),
    " AND id = ANY($5) AND library_id = ANY($6)"
);
const SERIES_MANY_ACCESS: &str = concat!(
    "SELECT id FROM series WHERE ",
    corpus_is_current!(),
    " AND id = ANY($5) AND library_id = ANY($6)"
);
const SEASONS_ACCESS: &str = concat!(
    "SELECT r.id FROM season_references r JOIN series s ON s.id = r.series_id WHERE ",
    corpus_is_current!(),
    " AND r.id = ANY($5) AND r.library_id = ANY($6) AND s.library_id = r.library_id"
);
const EPISODES_ACCESS: &str = concat!(
    "SELECT r.id FROM episode_references r JOIN series s ON s.id = r.series_id JOIN media_files f ON f.id = r.file_id WHERE ",
    corpus_is_current!(),
    " AND r.id = ANY($5) AND s.library_id = ANY($6) AND f.library_id = s.library_id"
);
const IMAGES_ACCESS: &str = concat!(
    "SELECT i.iid FROM unnest($5::uuid[]) AS i(iid) WHERE ",
    corpus_is_current!(),
    " AND content_account_can_read_image($1, i.iid)"
);

/// One statement for the blob GET: currency, then a readable attached upload
/// (served from its bytes, as `PostgresArtworkRepository::blob` does), then
/// the catalog check, which is only evaluated when no upload matched. The
/// union of both arms is exactly `content_account_can_read_blob`.
const AUTHORIZE_BLOB: &str = concat!(
    "WITH authority AS MATERIALIZED (SELECT ",
    corpus_is_current!(),
    " AS is_current), ",
    "artwork AS MATERIALIZED (SELECT a.jpeg FROM artwork_uploads a, authority WHERE authority.is_current AND a.token = $5 AND artwork_account_can_read_asset($1, a.iid) LIMIT 1) ",
    "SELECT (SELECT jpeg FROM artwork) AS jpeg, ",
    "CASE WHEN authority.is_current AND NOT EXISTS (SELECT 1 FROM artwork) THEN content_account_can_read_catalog_blob($1, $5) ELSE false END AS catalog ",
    "FROM authority"
);

/// Upper bound on items bound into one batched authority statement.
const AUTHORITY_BATCH: usize = 512;

/// A scalar authority statement with the corpus currency parameters bound.
fn corpus_scalar<'q, O>(
    sql: &'q str,
    corpus: &AuthorizedCorpus,
) -> QueryScalar<'q, Postgres, O, PgArguments>
where
    O: Send + Unpin,
    (O,): for<'r> sqlx::FromRow<'r, PgRow>,
{
    sqlx::query_scalar(sql)
        .bind(corpus.account_id())
        .bind(corpus.policy_revision())
        .bind(corpus.server_id())
        .bind(corpus.corpus_revision())
}

fn sorted_unique(mut ids: Vec<Uuid>) -> Vec<Uuid> {
    ids.sort_unstable();
    ids.dedup();
    ids
}

#[derive(Debug, Clone)]
pub struct PostgresContentAccessRepository {
    pool: PgPool,
}
impl PostgresContentAccessRepository {
    pub fn new(pool: PgPool) -> Self {
        Self { pool }
    }
    fn ids(corpus: &AuthorizedCorpus) -> Vec<Uuid> {
        corpus.library_ids().iter().map(|id| id.0).collect()
    }
    /// Allowed members of `ids` (sorted, unique) for one batched statement.
    async fn allowed_ids(
        &self,
        sql: &str,
        corpus: &AuthorizedCorpus,
        ids: &[Uuid],
        libraries: &[Uuid],
    ) -> Result<Vec<Uuid>> {
        let mut allowed = Vec::new();
        for chunk in ids.chunks(AUTHORITY_BATCH) {
            allowed.extend(
                corpus_scalar::<Uuid>(sql, corpus)
                    .bind(chunk)
                    .bind(libraries)
                    .fetch_all(&self.pool)
                    .await?,
            );
        }
        Ok(allowed)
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
        let sql = match media_id {
            MediaID::Movie(_) => MOVIE_ACCESS,
            MediaID::Series(_) => SERIES_ACCESS,
            MediaID::Season(_) => SEASON_ACCESS,
            MediaID::Episode(_) => EPISODE_ACCESS,
        };
        Ok(corpus_scalar::<bool>(sql, corpus)
            .bind(*media_id.as_uuid())
            .bind(Self::ids(corpus))
            .fetch_one(&self.pool)
            .await?)
    }
    async fn ensure_media_access_many(
        &self,
        corpus: &AuthorizedCorpus,
        ids: &[MediaID],
    ) -> Result<HashSet<MediaID>> {
        let (mut movies, mut series, mut seasons, mut episodes) =
            (Vec::new(), Vec::new(), Vec::new(), Vec::new());
        for id in ids {
            match id {
                MediaID::Movie(id) => movies.push(id.0),
                MediaID::Series(id) => series.push(id.0),
                MediaID::Season(id) => seasons.push(id.0),
                MediaID::Episode(id) => episodes.push(id.0),
            }
        }
        let libraries = Self::ids(corpus);
        let mut allowed = HashSet::new();
        let kinds: [(&str, Vec<Uuid>, fn(Uuid) -> MediaID); 4] = [
            (MOVIES_ACCESS, movies, |id| MediaID::Movie(MovieID(id))),
            (SERIES_MANY_ACCESS, series, |id| {
                MediaID::Series(SeriesID(id))
            }),
            (SEASONS_ACCESS, seasons, |id| MediaID::Season(SeasonID(id))),
            (EPISODES_ACCESS, episodes, |id| {
                MediaID::Episode(EpisodeID(id))
            }),
        ];
        for (sql, kind_ids, wrap) in kinds {
            let kind_ids = sorted_unique(kind_ids);
            allowed.extend(
                self.allowed_ids(sql, corpus, &kind_ids, &libraries)
                    .await?
                    .into_iter()
                    .map(wrap),
            );
        }
        Ok(allowed)
    }
    async fn ensure_file_access(
        &self,
        corpus: &AuthorizedCorpus,
        file_id: Uuid,
    ) -> Result<bool> {
        Ok(corpus_scalar::<bool>(FILE_ACCESS, corpus)
            .bind(file_id)
            .bind(Self::ids(corpus))
            .fetch_one(&self.pool)
            .await?)
    }
    async fn ensure_image_access(
        &self,
        corpus: &AuthorizedCorpus,
        iid: Uuid,
    ) -> Result<bool> {
        Ok(corpus_scalar::<bool>(IMAGE_ACCESS, corpus)
            .bind(iid)
            .fetch_one(&self.pool)
            .await?)
    }
    async fn ensure_images_access(
        &self,
        corpus: &AuthorizedCorpus,
        iids: &[Uuid],
    ) -> Result<HashSet<Uuid>> {
        let iids = sorted_unique(iids.to_vec());
        let mut allowed = HashSet::with_capacity(iids.len());
        for chunk in iids.chunks(AUTHORITY_BATCH) {
            allowed.extend(
                corpus_scalar::<Uuid>(IMAGES_ACCESS, corpus)
                    .bind(chunk)
                    .fetch_all(&self.pool)
                    .await?,
            );
        }
        Ok(allowed)
    }
    async fn ensure_blob_access(
        &self,
        corpus: &AuthorizedCorpus,
        token: &str,
    ) -> Result<bool> {
        Ok(corpus_scalar::<bool>(BLOB_ACCESS, corpus)
            .bind(token)
            .fetch_one(&self.pool)
            .await?)
    }
    async fn authorize_blob(
        &self,
        corpus: &AuthorizedCorpus,
        token: &str,
    ) -> Result<BlobAuthorization> {
        let (jpeg, catalog): (Option<Vec<u8>>, bool) =
            sqlx::query_as(AUTHORIZE_BLOB)
                .bind(corpus.account_id())
                .bind(corpus.policy_revision())
                .bind(corpus.server_id())
                .bind(corpus.corpus_revision())
                .bind(token)
                .fetch_one(&self.pool)
                .await?;
        Ok(match (jpeg, catalog) {
            (Some(jpeg), _) => BlobAuthorization::Artwork(jpeg),
            (None, true) => BlobAuthorization::Catalog,
            (None, false) => BlobAuthorization::Denied,
        })
    }
}
