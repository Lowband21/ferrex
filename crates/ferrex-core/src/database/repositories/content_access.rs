use crate::{
    api::types::content_access::UpdateContentAccessRequest,
    database::repository_ports::content_access::{
        BlobAuthorization, ContentAccessRepository,
    },
    domain::{
        content_access::{
            AccountContentPolicy, AuthorizedCorpus, LibraryAccess,
        },
        server_changes::{Author, Change, Target},
    },
    error::{MediaError, Result},
    types::LibraryId,
};
use async_trait::async_trait;
use ferrex_model::{EpisodeID, MediaID, MovieID, SeasonID, SeriesID};
use serde_json::json;
use sqlx::{PgConnection, PgExecutor, PgPool};
use std::collections::HashSet;
use uuid::Uuid;

/// The corpus is still the account's current authority: same policy revision,
/// active user, same server and corpus revision. Every authority statement
/// below starts from this one predicate, so the currency check and the grant
/// check read one snapshot in one round trip. Parameters $1 account, $2 policy
/// revision, $3 server id and $4 corpus revision are bound by this macro;
/// statement-specific parameters start at $5.
///
/// Expands to `sqlx::$mac!($head + <currency predicate> + $tail, ...)` so each
/// statement stays a compile-checked literal.
macro_rules! corpus_query {
    ($mac:ident, $corpus:expr, $head:tt, $tail:tt $(, $arg:expr)* $(,)?) => {
        sqlx::$mac!(
            $head
                + "EXISTS (SELECT 1 FROM account_content_policies p JOIN users u ON u.id = p.account_id CROSS JOIN content_access_server s WHERE p.account_id = $1 AND p.revision = $2 AND u.is_active AND s.server_id = $3 AND s.corpus_revision = $4)"
                + $tail,
            $corpus.account_id(),
            $corpus.policy_revision(),
            $corpus.server_id(),
            $corpus.corpus_revision()
            $(, $arg)*
        )
    };
}

/// Upper bound on items bound into one batched authority statement.
const AUTHORITY_BATCH: usize = 512;

/// Batched authority statement families ($5 item array, $6 permitted library
/// ids). The joins and library predicates are exactly those of the
/// single-item statements in `ensure_media_access`.
#[derive(Clone, Copy)]
enum BatchKind {
    Movies,
    Series,
    Seasons,
    Episodes,
}

fn sorted_unique(mut ids: Vec<Uuid>) -> Vec<Uuid> {
    ids.sort_unstable();
    ids.dedup();
    ids
}

#[derive(Debug, Clone)]
pub struct PostgresContentAccessRepository {
    pool: PgPool,
    author: Author,
}
impl PostgresContentAccessRepository {
    pub fn new(pool: PgPool) -> Self {
        Self {
            pool,
            author: Author::default(),
        }
    }
    /// Where changes of a policy come from, for the record of changes.
    pub fn by(mut self, author: Author) -> Self {
        self.author = author;
        self
    }
    /// Lets an account see other libraries, for a transaction that records the
    /// change as well. `seen` is the revision that somebody looked at.
    pub(crate) async fn set_access(
        connection: &mut PgConnection,
        account_id: Uuid,
        updated_by: Uuid,
        seen: Option<i64>,
        access: &LibraryAccess,
    ) -> Result<(AccountContentPolicy, Option<Change>)> {
        let all = *access == LibraryAccess::Everything;
        let mut ids: Vec<Uuid> = match access {
            LibraryAccess::Everything => Vec::new(),
            LibraryAccess::Only(some) => some.iter().map(|id| id.0).collect(),
        };
        ids.sort();
        ids.dedup();
        let revision = sqlx::query_scalar!("SELECT revision FROM account_content_policies WHERE account_id = $1 AND ferrex.content_can_review_policy($2,account_id) FOR UPDATE", account_id,updated_by).fetch_optional(&mut *connection).await?.ok_or_else(|| MediaError::NotFound("Account not found".into()))?;
        if seen.is_some_and(|seen| seen != revision) {
            return Err(MediaError::Conflict(
                "Content policy has changed; reload it before saving".into(),
            ));
        }
        // Nobody else can change it now, so this is what the change replaces.
        let before =
            Self::policy(&mut *connection, account_id, updated_by).await?;
        let granted = sqlx::query!("SELECT l.id, l.name FROM account_library_grants g JOIN libraries l ON l.id = g.library_id WHERE g.account_id = $1 ORDER BY l.id", account_id).fetch_all(&mut *connection).await?;
        let existing = sqlx::query!("SELECT id, name FROM libraries WHERE id = ANY($1) AND (private_owner_id IS NULL OR ferrex.content_account_can_read_library($2,id)) ORDER BY id FOR KEY SHARE", &ids,updated_by).fetch_all(&mut *connection).await?;
        if existing.len() != ids.len() {
            return Err(MediaError::InvalidMedia(
                "One or more libraries do not exist".into(),
            ));
        }
        sqlx::query!(
            "DELETE FROM account_library_grants WHERE account_id = $1",
            account_id
        )
        .execute(&mut *connection)
        .await?;
        sqlx::query!("INSERT INTO account_library_grants (account_id, library_id) SELECT $1, unnest($2::uuid[])", account_id, &ids).execute(&mut *connection).await?;
        let row = sqlx::query!("UPDATE account_content_policies SET all_libraries = $2, revision = revision + 1, updated_at = now(), updated_by = $3 WHERE account_id = $1 RETURNING revision, updated_at, updated_by", account_id, all, updated_by).fetch_one(&mut *connection).await?;
        let policy = AccountContentPolicy {
            account_id,
            all_libraries: all,
            library_ids: ids.into_iter().map(LibraryId).collect(),
            revision: row.revision,
            updated_at: row.updated_at,
            updated_by: row.updated_by,
        };
        let named = granted.iter().map(|library| library.id);
        let named = named.chain(existing.iter().map(|library| library.id));
        let named = named.map(LibraryId).collect::<Vec<_>>();
        let was = granted.iter().map(|library| library.name.as_str());
        let is = existing.iter().map(|library| library.name.as_str());
        let user = Target::find_user(&mut *connection, account_id).await?;
        let summary =
            format!("Changed which libraries {} may see", user.name());
        let change = Change::edit(
            "user.library_access",
            user,
            json!({"all_libraries": before.all_libraries, "libraries": was.collect::<Vec<_>>()}),
            json!({"all_libraries": all, "libraries": is.collect::<Vec<_>>()}),
            |_| summary,
        );
        Ok((policy, change.map(|change| change.naming(named))))
    }

    /// What the accounts see that somebody adds who decides nothing else about
    /// them: no more than that person.
    pub(crate) async fn passed_on(
        connection: &mut PgConnection,
        account_id: Uuid,
    ) -> Result<LibraryAccess> {
        let own = sqlx::query!(
            r#"
            SELECT p.all_libraries, ARRAY(
                SELECT l.id FROM libraries l
                WHERE l.private_owner_id IS NULL
                  AND ferrex.content_account_can_read_library($1, l.id)
            ) AS "libraries!"
            FROM account_content_policies p
            WHERE p.account_id = $1
            "#,
            account_id
        )
        .fetch_one(connection)
        .await?;
        if own.all_libraries {
            return Ok(LibraryAccess::Everything);
        }
        let some = own.libraries.into_iter().map(LibraryId);
        Ok(LibraryAccess::Only(some.collect()))
    }

    /// What an account may see, for somebody who may know it.
    async fn policy<'e>(
        store: impl PgExecutor<'e>,
        account_id: Uuid,
        reviewer: Uuid,
    ) -> Result<AccountContentPolicy> {
        let row = sqlx::query!(r#"SELECT p.account_id, p.all_libraries, p.revision, p.updated_at, p.updated_by, ARRAY(SELECT library_id FROM account_library_grants g WHERE g.account_id = p.account_id ORDER BY library_id) AS "library_ids!" FROM account_content_policies p WHERE p.account_id = $1 AND ferrex.content_can_review_policy($2,p.account_id)"#, account_id,reviewer)
            .fetch_optional(store).await?.ok_or_else(|| MediaError::NotFound("Account not found".into()))?;
        Ok(AccountContentPolicy {
            account_id,
            all_libraries: row.all_libraries,
            library_ids: row.library_ids.into_iter().map(LibraryId).collect(),
            revision: row.revision,
            updated_at: row.updated_at,
            updated_by: row.updated_by,
        })
    }

    fn ids(corpus: &AuthorizedCorpus) -> Vec<Uuid> {
        corpus.library_ids().iter().map(|id| id.0).collect()
    }
    /// Allowed members of `ids` (sorted, unique) for one batched statement.
    async fn allowed_ids(
        &self,
        kind: BatchKind,
        corpus: &AuthorizedCorpus,
        ids: &[Uuid],
        libraries: &[Uuid],
    ) -> Result<Vec<Uuid>> {
        let mut allowed = Vec::new();
        for chunk in ids.chunks(AUTHORITY_BATCH) {
            allowed.extend(match kind {
                BatchKind::Movies => {
                    corpus_query!(
                        query_scalar,
                        corpus,
                        "SELECT id FROM movie_references WHERE ",
                        " AND id = ANY($5) AND library_id = ANY($6)",
                        chunk,
                        libraries
                    )
                    .fetch_all(&self.pool)
                    .await?
                }
                BatchKind::Series => {
                    corpus_query!(
                        query_scalar,
                        corpus,
                        "SELECT id FROM series WHERE ",
                        " AND id = ANY($5) AND library_id = ANY($6)",
                        chunk,
                        libraries
                    )
                    .fetch_all(&self.pool)
                    .await?
                }
                BatchKind::Seasons => {
                    corpus_query!(
                        query_scalar,
                        corpus,
                        "SELECT r.id FROM season_references r JOIN series s ON s.id = r.series_id WHERE ",
                        " AND r.id = ANY($5) AND r.library_id = ANY($6) AND s.library_id = r.library_id",
                        chunk,
                        libraries
                    )
                    .fetch_all(&self.pool)
                    .await?
                }
                BatchKind::Episodes => {
                    corpus_query!(
                        query_scalar,
                        corpus,
                        "SELECT r.id FROM episode_references r JOIN series s ON s.id = r.series_id JOIN media_files f ON f.id = r.file_id WHERE ",
                        " AND r.id = ANY($5) AND s.library_id = ANY($6) AND f.library_id = s.library_id",
                        chunk,
                        libraries
                    )
                    .fetch_all(&self.pool)
                    .await?
                }
            });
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
        let row = sqlx::query!(r#"SELECT s.server_id, p.revision, s.corpus_revision, ferrex.content_library_ids(p.account_id) AS "library_ids!" FROM account_content_policies p JOIN users u ON u.id = p.account_id CROSS JOIN content_access_server s WHERE p.account_id = $1 AND u.is_active"#, account_id)
            .fetch_optional(&self.pool).await?.ok_or_else(|| MediaError::NotFound("Account not found".into()))?;
        Ok(AuthorizedCorpus::from_policy(
            account_id,
            row.server_id,
            row.revision,
            row.corpus_revision,
            row.library_ids.into_iter().map(LibraryId).collect(),
        ))
    }
    async fn can_read_all_libraries(&self, account_id: Uuid) -> Result<bool> {
        Ok(sqlx::query_scalar!(
            r#"SELECT ferrex.content_can_read_all_libraries($1) AS "allowed!""#,
            account_id
        )
        .fetch_one(&self.pool)
        .await?)
    }
    async fn get_policy(
        &self,
        account_id: Uuid,
        reviewer: Uuid,
    ) -> Result<AccountContentPolicy> {
        Self::policy(&self.pool, account_id, reviewer).await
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
        let access = if request.all_libraries {
            LibraryAccess::Everything
        } else {
            LibraryAccess::Only(request.library_ids)
        };
        let mut tx = self.pool.begin().await?;
        let (policy, change) = Self::set_access(
            &mut tx,
            account_id,
            updated_by,
            Some(request.expected_revision),
            &access,
        )
        .await?;
        self.author
            .with_account(Some(updated_by))
            .record(&mut *tx, change)
            .await?;
        tx.commit().await?;
        Ok(policy)
    }
    async fn ensure_media_access(
        &self,
        corpus: &AuthorizedCorpus,
        media_id: MediaID,
    ) -> Result<bool> {
        // Single-item checks ($5 item, $6 permitted library ids).
        let item = *media_id.as_uuid();
        let libraries = Self::ids(corpus);
        Ok(match media_id {
            MediaID::Movie(_) => {
                corpus_query!(
                    query_scalar,
                    corpus,
                    "SELECT ",
                    r#" AND EXISTS (SELECT 1 FROM movie_references WHERE id = $5 AND library_id = ANY($6)) AS "allowed!""#,
                    item,
                    &libraries
                )
                .fetch_one(&self.pool)
                .await?
            }
            MediaID::Series(_) => {
                corpus_query!(
                    query_scalar,
                    corpus,
                    "SELECT ",
                    r#" AND EXISTS (SELECT 1 FROM series WHERE id = $5 AND library_id = ANY($6)) AS "allowed!""#,
                    item,
                    &libraries
                )
                .fetch_one(&self.pool)
                .await?
            }
            MediaID::Season(_) => {
                corpus_query!(
                    query_scalar,
                    corpus,
                    "SELECT ",
                    r#" AND EXISTS (SELECT 1 FROM season_references r JOIN series s ON s.id = r.series_id WHERE r.id = $5 AND r.library_id = ANY($6) AND s.library_id = r.library_id) AS "allowed!""#,
                    item,
                    &libraries
                )
                .fetch_one(&self.pool)
                .await?
            }
            MediaID::Episode(_) => {
                corpus_query!(
                    query_scalar,
                    corpus,
                    "SELECT ",
                    r#" AND EXISTS (SELECT 1 FROM episode_references r JOIN series s ON s.id = r.series_id JOIN media_files f ON f.id = r.file_id WHERE r.id = $5 AND s.library_id = ANY($6) AND f.library_id = s.library_id) AS "allowed!""#,
                    item,
                    &libraries
                )
                .fetch_one(&self.pool)
                .await?
            }
        })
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
        let kinds: [(BatchKind, Vec<Uuid>, fn(Uuid) -> MediaID); 4] = [
            (BatchKind::Movies, movies, |id| MediaID::Movie(MovieID(id))),
            (BatchKind::Series, series, |id| {
                MediaID::Series(SeriesID(id))
            }),
            (BatchKind::Seasons, seasons, |id| {
                MediaID::Season(SeasonID(id))
            }),
            (BatchKind::Episodes, episodes, |id| {
                MediaID::Episode(EpisodeID(id))
            }),
        ];
        for (kind, kind_ids, wrap) in kinds {
            let kind_ids = sorted_unique(kind_ids);
            allowed.extend(
                self.allowed_ids(kind, corpus, &kind_ids, &libraries)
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
        Ok(corpus_query!(
            query_scalar,
            corpus,
            "SELECT ",
            r#" AND EXISTS (SELECT 1 FROM media_files WHERE (id = $5 OR media_id = $5) AND library_id = ANY($6)) AS "allowed!""#,
            file_id,
            &Self::ids(corpus)
        )
        .fetch_one(&self.pool)
        .await?)
    }
    async fn ensure_image_access(
        &self,
        corpus: &AuthorizedCorpus,
        iid: Uuid,
    ) -> Result<bool> {
        // The SQL functions stay the single authority for image and blob delivery.
        Ok(corpus_query!(
            query_scalar,
            corpus,
            "SELECT ",
            r#" AND content_account_can_read_image($1, $5) AS "allowed!""#,
            iid
        )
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
                corpus_query!(
                    query_scalar,
                    corpus,
                    r#"SELECT i.iid AS "iid!" FROM unnest($5::uuid[]) AS i(iid) WHERE "#,
                    " AND content_account_can_read_image($1, i.iid)",
                    chunk
                )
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
        Ok(corpus_query!(
            query_scalar,
            corpus,
            "SELECT ",
            r#" AND content_account_can_read_blob($1, $5) AS "allowed!""#,
            token
        )
        .fetch_one(&self.pool)
        .await?)
    }
    async fn authorize_blob(
        &self,
        corpus: &AuthorizedCorpus,
        token: &str,
    ) -> Result<BlobAuthorization> {
        // One statement for the blob GET: currency, then a readable attached
        // upload (served from its bytes, as `PostgresArtworkRepository::blob`
        // does), then the catalog check, which is only evaluated when no upload
        // matched. The union of both arms is exactly
        // `content_account_can_read_blob`.
        let row = corpus_query!(
            query,
            corpus,
            "WITH authority AS MATERIALIZED (SELECT ",
            r#" AS is_current), artwork AS MATERIALIZED (SELECT a.jpeg FROM artwork_uploads a, authority WHERE authority.is_current AND a.token = $5 AND artwork_account_can_read_asset($1, a.iid) LIMIT 1) SELECT (SELECT jpeg FROM artwork) AS jpeg, CASE WHEN authority.is_current AND NOT EXISTS (SELECT 1 FROM artwork) THEN content_account_can_read_catalog_blob($1, $5) ELSE false END AS "catalog!" FROM authority"#,
            token
        )
        .fetch_one(&self.pool)
        .await?;
        let (jpeg, catalog): (Option<Vec<u8>>, bool) = (row.jpeg, row.catalog);
        Ok(match (jpeg, catalog) {
            (Some(jpeg), _) => BlobAuthorization::Artwork(jpeg),
            (None, true) => BlobAuthorization::Catalog,
            (None, false) => BlobAuthorization::Denied,
        })
    }
}
