use super::super::{
    collections::PostgresCollectionRepository,
    content_access::PostgresContentAccessRepository, global_watch_projection,
};
use super::*;
use crate::{
    api::types::collections::{
        CollectionId, CollectionPagination, ListCollectionItemsRequest,
    },
    database::repository_ports::{
        collections::{CollectionReadMode, CollectionRepository},
        content_access::ContentAccessRepository,
    },
    domain::content_access::AuthorizedCorpus,
};
use ferrex_model::{EpisodeID, MovieID, SeriesID};
use futures::TryStreamExt;
use serde_json::Value;
use sqlx::{PgConnection, PgPool, types::Json};
use std::{
    collections::VecDeque,
    sync::Arc,
    time::{Duration, Instant},
};
use tokio::sync::{Mutex, Semaphore};
use uuid::Uuid;

const MAX_INTERESTS: i64 = 64;
const MAX_WORKS: usize = 150_000;
const MAX_CREDITS: usize = 3_000_000;
const MAX_CATALOGS: usize = 3;
const HINT_INTERVAL: Duration = Duration::from_secs(60);

/// Only one full graph is constructed at a time. Hints contain library IDs
/// and times only. They grant no access and cannot satisfy a request.
#[derive(Default)]
struct Builder {
    hints: VecDeque<(Vec<Uuid>, Instant)>,
}

#[derive(PartialEq, Eq)]
struct Stamp {
    libraries: Vec<Uuid>,
    kinds: Vec<String>,
    revisions: Vec<i64>,
    additional: Vec<Uuid>,
    alternates: Vec<Uuid>,
}

#[derive(Clone)]
struct Entry {
    revision: Arc<Stamp>,
    graph: Arc<Catalog>,
    credits: usize,
}

/// One per server. Cache only evidence, keyed by the full set of eligible
/// libraries and their exact source revisions. Never cache requests, history,
/// collection membership, saved interests or rendered pages.
#[derive(Clone)]
pub struct ConnectionRepository {
    pool: PgPool,
    cache: Arc<Mutex<VecDeque<Entry>>>,
    builder: Arc<Mutex<Builder>>,
    slots: Arc<Semaphore>,
}

impl std::fmt::Debug for ConnectionRepository {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ConnectionRepository")
            .finish_non_exhaustive()
    }
}

fn authority(corpus: &AuthorizedCorpus) -> ConnectionAuthority {
    ConnectionAuthority {
        account_id: corpus.account_id(),
        server_id: corpus.server_id(),
        policy_revision: corpus.policy_revision(),
        corpus_revision: corpus.corpus_revision(),
    }
}

fn changed() -> MediaError {
    MediaError::Conflict("The library changed. Try again.".into())
}

fn too_large() -> MediaError {
    MediaError::InvalidMedia(
        "This catalog exceeds the connection index limit.".into(),
    )
}

async fn stamp(
    db: &mut PgConnection,
    corpus: &AuthorizedCorpus,
) -> Result<Stamp> {
    let libs = corpus
        .library_ids()
        .iter()
        .map(|id| id.0)
        .collect::<Vec<_>>();
    Ok(sqlx::query_file_as!(
        Stamp,
        "src/database/repositories/connections/revision.sql",
        &libs
    )
    .fetch_one(db)
    .await?)
}

/// Provider references have no library ID. Resolve only against the
/// playable graph, in the seed's media namespace. No lookup per target.
async fn provider_titles(
    pool: &PgPool,
    graph: &Catalog,
    source: MediaID,
) -> Result<Vec<usize>> {
    let kind = match source {
        MediaID::Movie(_) => "movie",
        MediaID::Series(_) => "series",
        _ => return Ok(vec![]),
    };
    if !graph.ids.contains_key(&source) {
        return Err(unavailable());
    }
    let ids = sqlx::query_file_scalar!(
        "src/database/repositories/connections/related.sql",
        kind,
        source.as_uuid()
    )
    .fetch_all(pool)
    .await?;
    Ok(ids
        .into_iter()
        .filter_map(|id| graph.title_ids.get(&format!("{kind}:{id}")).copied())
        .collect())
}

struct Row {
    kind: String,
    id: Uuid,
    library_id: Uuid,
    series_id: Option<Uuid>,
    season_id: Option<Uuid>,
    identity: Option<String>,
    title: String,
    year: Option<i32>,
    minutes: Option<f64>,
    poster: Option<Uuid>,
    franchise: Option<String>,
    overview: String,
    genres: Vec<String>,
    keywords: Vec<String>,
    entries: Option<Json<Vec<catalog::CreditInput>>>,
    previous: Option<Value>,
}

fn previous_credits(previous: &Value) -> Vec<catalog::CreditInput> {
    let mut credits = vec![];
    for (index, role) in [(0, Some("Cast")), (1, None), (2, Some("Guest cast"))]
    {
        let Some(rows) = previous[index].as_array() else {
            continue;
        };
        for row in rows {
            let Some(person) = row["id"].as_i64() else {
                continue;
            };
            let Some(job) = role.or_else(|| row["job"].as_str()) else {
                continue;
            };
            let Some(name) = row["name"].as_str() else {
                continue;
            };
            let order = row["order"].as_i64().and_then(|n| n.try_into().ok());
            credits.push((person, name.into(), job.into(), order));
        }
    }
    credits
}

impl Row {
    fn source(self) -> Result<Source> {
        let media_id = match self.kind.as_str() {
            "movie" => MediaID::Movie(MovieID(self.id)),
            "series" => MediaID::Series(SeriesID(self.id)),
            "episode" => MediaID::Episode(EpisodeID(self.id)),
            _ => return Err(invalid()),
        };
        let credits = if let Some(Json(entries)) = self.entries {
            entries
        } else {
            self.previous
                .as_ref()
                .map(previous_credits)
                .unwrap_or_default()
        };
        Ok(Source {
            link: Link {
                media_id,
                library_id: self.library_id,
                series_id: self.series_id,
                season_id: self.season_id,
                poster_iid: self.poster,
            },
            identity: self.identity,
            title: self.title,
            year: self.year,
            minutes: self
                .minutes
                .filter(|m| (1.0..=65535.0).contains(m))
                .map(|m| m.ceil() as u16),
            keywords: self.keywords,
            genres: self.genres,
            overview: self.overview,
            franchise: self.franchise,
            credits,
        })
    }
}

async fn sources(
    db: &mut PgConnection,
    ids: &[Uuid],
) -> Result<(Vec<Source>, usize)> {
    let mut rows = sqlx::query_file_as!(
        Row,
        "src/database/repositories/connections/sources.sql",
        ids
    )
    .fetch(db);
    let mut result = vec![];
    let mut count = 0;
    while let Some(row) = rows.try_next().await? {
        let source = row.source()?;
        count += source.credits.len();
        if result.len() >= MAX_WORKS || count > MAX_CREDITS {
            return Err(too_large());
        }
        result.push(source);
    }
    Ok((result, count))
}

impl ConnectionRepository {
    pub fn new(pool: PgPool) -> Self {
        Self {
            pool,
            cache: Arc::default(),
            builder: Arc::default(),
            slots: Arc::new(Semaphore::new(4)),
        }
    }

    /// A content lease is a useful head start. Never queue speculative work
    /// behind another build or take one of the four interactive permits.
    /// A skipped or failed hint always leaves the ordinary read path usable.
    pub async fn prepare(&self, corpus: &AuthorizedCorpus) -> Result<bool> {
        let Ok(mut builder) = self.builder.try_lock() else {
            return Ok(false);
        };
        if corpus.library_ids().is_empty()
            || self.pool.options().get_max_connections() < 2
        {
            return Ok(false);
        }
        let ids: Vec<_> = corpus.library_ids().iter().map(|id| id.0).collect();
        // Verification can also run on resume and during a reconnect loop.
        // Debounce only these hints, never the revision checks on a read.
        builder
            .hints
            .retain(|(_, time)| time.elapsed() < HINT_INTERVAL);
        if builder.hints.iter().any(|(scope, _)| *scope == ids) {
            return Ok(false);
        }
        if builder.hints.len() >= MAX_CATALOGS {
            builder.hints.pop_front();
        }
        builder.hints.push_back((ids, Instant::now()));
        Ok(self.populate(corpus, true).await?.is_some())
    }

    async fn cached(&self, revision: &Stamp) -> Option<Entry> {
        self.cache
            .lock()
            .await
            .iter()
            .find(|e| *e.revision == *revision)
            .cloned()
    }

    async fn catalog(&self, corpus: &AuthorizedCorpus) -> Result<Entry> {
        // An unrelated, large library may still be loading. A hit needs only
        // the single-statement stamp and never waits for that build.
        if !self.cache.lock().await.is_empty() {
            let revision = {
                let mut db = self.pool.acquire().await?;
                stamp(&mut db, corpus).await?
            };
            if let Some(entry) = self.cached(&revision).await {
                return Ok(entry);
            }
        }
        // No pool connection is held while waiting. If a launch hint or
        // another reader got here first, reuse its result only after reading
        // a fresh stamp in the same snapshot we would use for a rebuild.
        let _builder = self.builder.lock().await;
        self.populate(corpus, false).await?.ok_or_else(changed)
    }

    /// Only the builder calls this. Return None when an optional fill would
    /// displace another library's index. A foreground miss always gets space.
    async fn populate(
        &self,
        corpus: &AuthorizedCorpus,
        optional: bool,
    ) -> Result<Option<Entry>> {
        let mut tx = self.pool.begin().await?;
        sqlx::query!(
            "SET TRANSACTION ISOLATION LEVEL REPEATABLE READ READ ONLY"
        )
        .execute(&mut *tx)
        .await?;
        let revision = stamp(&mut tx, corpus).await?;
        if let Some(entry) = self.cached(&revision).await {
            tx.commit().await?;
            return Ok(Some(entry));
        }
        if optional {
            let cache = self.cache.lock().await;
            if revision.libraries.is_empty()
                || cache.len() >= MAX_CATALOGS
                    && !cache
                        .iter()
                        .any(|e| e.revision.libraries == revision.libraries)
            {
                return Ok(None);
            }
        }
        sqlx::query!(
            "SELECT set_config('statement_timeout', $1, true)",
            "30000ms"
        )
        .fetch_one(&mut *tx)
        .await?;
        let (rows, credits) = sources(&mut tx, &revision.libraries).await?;
        tx.commit().await?;
        let mut retired = vec![];
        {
            let mut cache = self.cache.lock().await;
            let mut total = credits
                + cache
                    .iter()
                    .filter(|e| e.revision.libraries != revision.libraries)
                    .map(|e| e.credits)
                    .sum::<usize>();
            if optional && total > MAX_CREDITS {
                return Ok(None);
            }
            if let Some(i) = cache
                .iter()
                .position(|e| e.revision.libraries == revision.libraries)
                && let Some(old) = cache.remove(i)
            {
                retired.push(old);
            }
            while cache.len() >= MAX_CATALOGS || total > MAX_CREDITS {
                let Some(old) = cache.pop_front() else { break };
                total -= old.credits;
                retired.push(old);
            }
        }
        let graph = tokio::task::spawn_blocking(move || {
            // Destruction of a large graph can itself take appreciable time.
            drop(retired);
            Catalog::build(rows)
        })
        .await
        .map_err(|_| {
            MediaError::Internal("Could not build the connection index".into())
        })?;
        let entry = Entry {
            revision: Arc::new(revision),
            graph: Arc::new(graph),
            credits,
        };
        self.cache.lock().await.push_back(entry.clone());
        Ok(Some(entry))
    }

    async fn verify(
        &self,
        corpus: &AuthorizedCorpus,
        entry: &Entry,
    ) -> Result<()> {
        let mut db = self.pool.acquire().await?;
        if stamp(&mut db, corpus).await? != *entry.revision {
            return Err(changed());
        }
        drop(db);
        let now = PostgresContentAccessRepository::new(self.pool.clone())
            .resolve_corpus(corpus.account_id())
            .await?;
        if now.server_id() != corpus.server_id()
            || now.policy_revision() != corpus.policy_revision()
            || now.corpus_revision() != corpus.corpus_revision()
            || now.library_ids() != corpus.library_ids()
        {
            return Err(changed());
        }
        Ok(())
    }

    async fn watched(
        &self,
        corpus: &AuthorizedCorpus,
        entry: &Entry,
    ) -> Result<HashSet<MediaID>> {
        let mut tx = self.pool.begin().await?;
        sqlx::query!(
            "SET TRANSACTION ISOLATION LEVEL REPEATABLE READ READ ONLY"
        )
        .execute(&mut *tx)
        .await?;
        let watched = if global_watch_projection::is_ready_on(
            &mut tx,
            corpus.account_id(),
        )
        .await?
        {
            let ids = entry
                .graph
                .ids
                .keys()
                .filter(|id| !matches!(id, MediaID::Episode(_)))
                .copied()
                .collect::<Vec<_>>();
            global_watch_projection::read_on(&mut tx, corpus, &ids)
                .await?
                .into_iter()
                .filter_map(|(id, v)| v.watched.then_some(id))
                .collect()
        } else {
            sqlx::query_file!(
                "src/database/repositories/connections/ordinary_watched.sql",
                &entry.revision.libraries,
                corpus.account_id()
            )
            .fetch_all(&mut *tx)
            .await?
            .into_iter()
            .map(|r| {
                if r.series {
                    MediaID::Series(SeriesID(r.id))
                } else {
                    MediaID::Movie(MovieID(r.id))
                }
            })
            .collect()
        };
        tx.commit().await?;
        Ok(watched)
    }

    pub async fn explore(
        &self,
        corpus: &AuthorizedCorpus,
        request: Request,
    ) -> Result<Response> {
        self.explore_with_metadata(corpus, request, None, false)
            .await
    }

    /// Only a deliberate About request may ask the configured metadata
    /// provider. A regular person read never waits for a provider response.
    pub async fn explore_with_metadata(
        &self,
        corpus: &AuthorizedCorpus,
        mut request: Request,
        metadata: Option<&crate::infra::media::providers::TmdbApiProvider>,
        include_related: bool,
    ) -> Result<Response> {
        validate(&request)?;
        if request
            .expected
            .take()
            .is_some_and(|v| v != authority(corpus))
        {
            return Err(changed());
        }
        let permit = self.slots.clone().try_acquire_owned().map_err(|_| {
            MediaError::ConcurrencyLimit(
                "Connections is busy. Try again.".into(),
            )
        })?;
        let mut viewer = Viewer::new(authority(corpus));
        let mut shelf_check = None;
        if let Node::Collection(id) = request.source {
            let id = CollectionId(id);
            let repo = PostgresCollectionRepository::new(self.pool.clone())
                .authorized(corpus)?;
            let summary = repo
                .visible_summary(id)
                .await?
                .filter(|s| s.timestamps.archived_at.is_none())
                .ok_or_else(unavailable)?;
            let mut members = Vec::new();
            let mut cursor = None;
            for _ in 0..40 {
                let page = repo
                    .list_collection_items(
                        id,
                        ListCollectionItemsRequest {
                            page: CollectionPagination { cursor, limit: 250 },
                            availability: None,
                        },
                        CollectionReadMode::Normal,
                    )
                    .await?;
                if page.version.revision != summary.version.revision {
                    return Err(changed());
                }
                members.extend(page.items.into_iter().map(|m| m.media_id));
                cursor = page.page.next_cursor;
                if cursor.is_none() {
                    break;
                }
            }
            if cursor.is_some() {
                return Err(too_large());
            }
            shelf_check = Some((repo, id, summary.version));
            viewer.shelf = Some((summary.title, members));
        }
        let entry = self.catalog(corpus).await?;
        // Only the initial title read can carry the optional carousel.
        // Use the actual edition for metadata, even when a different copy
        // represents this work in Connections.
        if include_related
            && let Node::Work(id @ (MediaID::Movie(_) | MediaID::Series(_))) =
                request.source
            && request == Request::new(request.source)
        {
            viewer.related = Some((
                id,
                provider_titles(&self.pool, &entry.graph, id).await?,
            ));
        }
        if request.filters.hide_watched && request.view == View::Explore {
            viewer.watched = self.watched(corpus, &entry).await?;
        }
        let interests = sqlx::query!("SELECT id,topic FROM ferrex.connection_interests WHERE account_id=$1 ORDER BY id",corpus.account_id())
            .fetch_all(&self.pool).await?;
        for interest in interests {
            if request.view == View::Following
                && entry.graph.pattern(&interest.topic).is_none()
            {
                viewer.unavailable_interests.push(interest.id);
            } else {
                viewer.following.insert(interest.topic);
            }
        }
        let graph = entry.graph.clone();
        let mut response = tokio::task::spawn_blocking(move || {
            let _permit = permit;
            graph.explore(request, &viewer)
        })
        .await
        .map_err(|_| {
            MediaError::Internal("Could not load connections".into())
        })??;
        if let Some((repo, id, version)) = shelf_check
            && repo.visible_summary(id).await?.is_none_or(|s| {
                s.version != version || s.timestamps.archived_at.is_some()
            })
        {
            return Err(changed());
        }
        if let Some(person) = &mut response.profile {
            // No provider contact before resolving the person in *this*
            // catalog and rechecking the grant. Do not hold a DB handle or
            // an interactive permit while waiting for biography metadata.
            if person.about.is_none() {
                self.verify(corpus, &entry).await?;
            }
            profile::fill(&self.pool, person, metadata).await?;
        }
        self.verify(corpus, &entry).await?;
        Ok(response)
    }

    pub async fn set_interest(
        &self,
        corpus: &AuthorizedCorpus,
        update: &InterestUpdate,
    ) -> Result<()> {
        if update.expected != authority(corpus) {
            return Err(changed());
        }
        if update.topic.is_empty()
            || update.topic.len() > 256
            || update.topic.contains('\0')
        {
            return Err(invalid());
        }
        let _permit = self.slots.clone().try_acquire_owned().map_err(|_| {
            MediaError::ConcurrencyLimit(
                "Connections is busy. Try again.".into(),
            )
        })?;
        let account = corpus.account_id();
        if !update.follow {
            // Give an account a way to remove an old reason after losing
            // access, without returning the label or any provider key.
            if let Some(id) = update.topic.strip_prefix("saved:") {
                let id = Uuid::parse_str(id).map_err(|_| invalid())?;
                sqlx::query!("DELETE FROM ferrex.connection_interests WHERE account_id=$1 AND id=$2",account,id).execute(&self.pool).await?;
                return Ok(());
            }
            sqlx::query!("DELETE FROM ferrex.connection_interests WHERE account_id=$1 AND topic=$2",
                account,update.topic).execute(&self.pool).await?;
            return Ok(());
        }
        let entry = self.catalog(corpus).await?;
        if entry.graph.pattern(&update.topic).is_none() {
            return Err(unavailable());
        }
        self.verify(corpus, &entry).await?;
        let mut tx = self.pool.begin().await?;
        sqlx::query!("SELECT account_id FROM account_content_policies WHERE account_id=$1 AND revision=$2 FOR UPDATE",account,corpus.policy_revision())
            .fetch_optional(&mut *tx).await?.ok_or_else(changed)?;
        let count = sqlx::query_scalar!(r#"SELECT count(*) AS "n!" FROM ferrex.connection_interests WHERE account_id=$1 AND topic<>$2"#,
            account,update.topic).fetch_one(&mut *tx).await?;
        if count >= MAX_INTERESTS {
            return Err(MediaError::InvalidMedia(
                "Unfollow an interest before saving another.".into(),
            ));
        }
        sqlx::query!("INSERT INTO ferrex.connection_interests(account_id,topic) VALUES($1,$2) ON CONFLICT DO NOTHING",account,update.topic)
            .execute(&mut *tx).await?;
        tx.commit().await?;
        Ok(())
    }
}
