//! Set-based bulk writes. Resolution, canonical events, ordinary state and the
//! immutable command receipt share the same account-serialized transaction.
use super::{PostgresWatchStatusRepository, ledger};
use crate::{
    database::repositories::{
        collections::channel_source::corpus_on,
        transaction_retry::{TransactionIsolation, retry_transaction},
    },
    domain::{content_access::AuthorizedCorpus, watch::*},
    error::{MediaError, Result},
};
use ferrex_model::{EpisodeID, MediaID, MovieID};
use serde::Serialize;
use serde_json::json;
use sqlx::{Postgres, Transaction};
use uuid::Uuid;

#[derive(sqlx::FromRow, Serialize)]
struct Target {
    id: Uuid,
    kind: String,
    provider_id: Option<i64>,
    season: i16,
    episode: i16,
    canonical_key: String,
    cleanup_ids: Vec<Uuid>,
    watched: bool,
    has_state: bool,
    global_watched: bool,
}
fn validate(version: u16, scope: &BulkWatchScope) -> Result<()> {
    if version != BULK_WATCH_VERSION {
        return Err(MediaError::Conflict("watch_upgrade_required".into()));
    }
    if let BulkWatchScope::Items { ids } = scope {
        if ids.is_empty() || ids.len() > MAX_BULK_WATCH_ITEMS {
            return Err(MediaError::InvalidMedia(
                "watch_bulk_item_limit".into(),
            ));
        }
        if ids
            .iter()
            .any(|id| !matches!(id, MediaID::Movie(_) | MediaID::Episode(_)))
        {
            return Err(MediaError::InvalidMedia(
                "watch_concrete_target_required".into(),
            ));
        }
    }
    Ok(())
}
async fn lock_on(
    tx: &mut Transaction<'_, Postgres>,
    corpus: &AuthorizedCorpus,
) -> Result<()> {
    PostgresWatchStatusRepository::lock_watch_account(tx, corpus.account_id())
        .await?;
    let current = corpus_on(tx, corpus.account_id()).await?;
    if current.policy_revision() != corpus.policy_revision()
        || current.corpus_revision() != corpus.corpus_revision()
        || current.library_ids() != corpus.library_ids()
    {
        return Err(MediaError::NotFound(
            "watch_content_access_changed".into(),
        ));
    }
    Ok(())
}
async fn targets_on(
    tx: &mut Transaction<'_, Postgres>,
    corpus: &AuthorizedCorpus,
    scope: &BulkWatchScope,
) -> Result<Vec<Target>> {
    let (mut series, mut season) = (None, None);
    let (mut movies, mut episodes) = (Vec::new(), Vec::new());
    match scope {
        BulkWatchScope::Series { id } => series = Some(*id),
        BulkWatchScope::Season { id } => season = Some(*id),
        BulkWatchScope::Items { ids } => {
            for id in ids {
                match id {
                    MediaID::Movie(id) => movies.push(id.0),
                    MediaID::Episode(id) => episodes.push(id.0),
                    _ => unreachable!(),
                }
            }
        }
    }
    let libraries =
        corpus.library_ids().iter().map(|l| l.0).collect::<Vec<_>>();
    let rows = sqlx::query_file_as!(
        Target,
        "src/database/repositories/watch_status/bulk_targets.sql",
        corpus.account_id(),
        &libraries,
        series,
        season,
        &movies,
        &episodes
    )
    .fetch_all(&mut **tx)
    .await?;
    // Permission/identity failures reject the entire selection. Authorized but
    // unavailable items are excluded before the preview count, like a series.
    if let BulkWatchScope::Items { ids } = scope {
        let authorized=sqlx::query_scalar!(r#"
            SELECT er.id AS "id!" FROM episode_references er JOIN series s ON s.id=er.series_id
            JOIN media_files f ON f.id=er.file_id AND f.library_id=s.library_id AND (f.media_id=er.id OR EXISTS (SELECT 1 FROM episode_file_memberships m WHERE m.file_id=f.id AND m.episode_id=er.id)) AND f.media_type='episode'
            WHERE s.library_id=ANY($1) AND er.id=ANY($3) AND (er.tmdb_series_id=s.tmdb_id OR (s.local_watch_id IS NOT NULL AND s.tmdb_id IS NULL AND er.tmdb_series_id IS NULL))
            UNION ALL SELECT mr.id FROM movie_references mr WHERE mr.library_id=ANY($1) AND mr.id=ANY($2)
        "#,&libraries,&movies,&episodes).fetch_all(&mut **tx).await?;
        if ids.iter().any(|id| !authorized.contains(id.as_uuid())) {
            return Err(MediaError::NotFound(
                "watch_bulk_target_unavailable".into(),
            ));
        }
    }
    if rows.is_empty() {
        return Err(MediaError::NotFound(
            "watch_bulk_target_unavailable".into(),
        ));
    }
    Ok(rows)
}
fn counts(
    targets: &[Target],
    watched: bool,
    revision: u64,
) -> BulkWatchResponse {
    let changed = targets
        .iter()
        .filter(|t| {
            if watched {
                !t.watched
            } else {
                t.watched || t.has_state
            }
        })
        .count() as u32;
    BulkWatchResponse {
        resolved: targets.len() as u32,
        changed,
        unchanged: targets.len() as u32 - changed,
        ordinary_watch_revision: revision,
    }
}
impl PostgresWatchStatusRepository {
    pub async fn preview_bulk_watch_authorized(
        &self,
        corpus: &AuthorizedCorpus,
        request: &BulkWatchPreviewRequest,
    ) -> Result<BulkWatchResponse> {
        validate(request.version, &request.scope)?;
        retry_transaction(
            &self.pool,
            TransactionIsolation::RepeatableRead,
            "watch_retry",
            |tx| {
                let corpus = corpus.clone();
                let request = request.clone();
                Box::pin(async move {
                    Self::preview_bulk_watch_on(tx, &corpus, &request).await
                })
            },
        )
        .await
    }
    pub async fn apply_bulk_watch_authorized(
        &self,
        corpus: &AuthorizedCorpus,
        request: &BulkWatchRequest,
    ) -> Result<BulkWatchResponse> {
        validate(request.version, &request.scope)?;
        retry_transaction(
            &self.pool,
            TransactionIsolation::RepeatableRead,
            "watch_retry",
            |tx| {
                let corpus = corpus.clone();
                let request = request.clone();
                Box::pin(async move {
                    Self::apply_bulk_watch_on(tx, &corpus, &request).await
                })
            },
        )
        .await
    }

    async fn preview_bulk_watch_on(
        tx: &mut Transaction<'_, Postgres>,
        corpus: &AuthorizedCorpus,
        request: &BulkWatchPreviewRequest,
    ) -> Result<BulkWatchResponse> {
        validate(request.version, &request.scope)?;
        lock_on(tx, corpus).await?;
        let rows = targets_on(tx, corpus, &request.scope).await?;
        let response = counts(
            &rows,
            request.watched,
            ledger::watch_revision_on(tx, corpus.account_id()).await?,
        );
        Ok(response)
    }
    async fn apply_bulk_watch_on(
        tx: &mut Transaction<'_, Postgres>,
        corpus: &AuthorizedCorpus,
        request: &BulkWatchRequest,
    ) -> Result<BulkWatchResponse> {
        validate(request.version, &request.scope)?;
        lock_on(tx, corpus).await?;
        let input = json!({"bulk_watch":request});
        if let Some(receipt) = ledger::receipt_on(
            tx,
            corpus.account_id(),
            request.command_id,
            &input,
        )
        .await?
        {
            return Ok(receipt);
        }
        // A no-op still commits a receipt. Give its existing account lock an
        // MVCC version without changing the public revision: a repeatable-read
        // waiter must restart with a fresh snapshot even when no watch trigger
        // runs. Otherwise it can miss this receipt and hit its unique key.
        sqlx::query!("UPDATE catalog_index_watch_sequence SET sequence=sequence WHERE account_id=$1",corpus.account_id())
            .execute(&mut **tx).await?;
        ledger::require_ready_on(tx, corpus.account_id()).await?;
        let targets = targets_on(tx, corpus, &request.scope).await?;
        let mut response = counts(&targets, request.watched, 0);
        if request
            .expected_resolved
            .is_some_and(|n| n != response.resolved)
        {
            return Err(MediaError::Conflict(
                "watch_bulk_scope_changed".into(),
            ));
        }
        let changed = targets
            .into_iter()
            .filter(|t| {
                if request.watched {
                    !t.watched
                } else {
                    t.watched || t.has_state
                }
            })
            .collect::<Vec<_>>();
        let rows=changed.iter().map(|t| {
            let media=if t.kind=="movie" {MediaID::Movie(MovieID(t.id))}else{MediaID::Episode(EpisodeID(t.id))};
            json!({"id":t.id,"media":media,"media_type":if t.kind=="movie" {0}else{3},"provider_id":t.provider_id,"season":t.season,"episode":t.episode,"key":t.canonical_key,"aliases":t.cleanup_ids,"global_watched":t.global_watched})
        }).collect::<Vec<_>>();
        let data = serde_json::to_value(rows)?;
        let owner = corpus.account_id();
        // Separate statements have ordered visibility; all use a set, never a
        // per-episode writer, and remain inside this transaction.
        sqlx::query!("DELETE FROM user_watch_progress p USING jsonb_to_recordset($2) t(aliases uuid[]) WHERE p.user_id=$1 AND p.media_uuid=ANY(t.aliases)",owner,&data).execute(&mut **tx).await?;
        sqlx::query!("DELETE FROM user_completed_media p USING jsonb_to_recordset($2) t(aliases uuid[]) WHERE p.user_id=$1 AND p.media_uuid=ANY(t.aliases)",owner,&data).execute(&mut **tx).await?;
        sqlx::query!("DELETE FROM user_episode_state p USING jsonb_to_recordset($2) t(media_type smallint,provider_id bigint,season smallint,episode smallint) WHERE p.user_id=$1 AND t.media_type=3 AND p.tmdb_series_id=t.provider_id AND p.season_number=t.season AND p.episode_number=t.episode",owner,&data).execute(&mut **tx).await?;
        if !request.watched && !changed.is_empty() {
            // A channel reset may already have deleted every row whose
            // trigger normally clears direct Resume. Remove only leftovers
            // for this selection and invalidate the same Home snapshot.
            sqlx::query!(
                r#"WITH selected AS (
                    SELECT * FROM jsonb_to_recordset($2) AS t(
                        media_type smallint, aliases uuid[], provider_id bigint,
                        season smallint, episode smallint)
                ), movies AS (
                    DELETE FROM user_resume_movies r USING selected s
                    WHERE r.user_id=$1 AND s.media_type=0 AND r.media_uuid=ANY(s.aliases)
                    RETURNING r.user_id
                ), local_episodes AS (
                    DELETE FROM user_resume_local_episodes r USING selected s
                    WHERE r.user_id=$1 AND s.media_type=3 AND s.provider_id IS NULL
                      AND r.episode_id=ANY(s.aliases)
                    RETURNING r.user_id
                ), episodes AS (
                    DELETE FROM user_resume_episodes r USING selected s
                    WHERE r.user_id=$1 AND s.media_type=3 AND r.tmdb_series_id=s.provider_id
                      AND r.season_number=s.season AND r.episode_number=s.episode
                    RETURNING r.user_id
                )
                UPDATE catalog_index_watch_sequence SET sequence=sequence+1
                WHERE account_id=$1 AND (EXISTS (SELECT FROM movies)
                    OR EXISTS (SELECT FROM local_episodes) OR EXISTS (SELECT FROM episodes))"#,
                owner,
                &data
            )
            .execute(&mut **tx)
            .await?;
        }
        if request.watched {
            sqlx::query!("INSERT INTO user_completed_media(user_id,media_uuid,media_type,completed_at) SELECT $1,id,media_type,$3 FROM jsonb_to_recordset($2) t(id uuid,media_type smallint)",owner,&data,chrono::Utc::now().timestamp_millis()).execute(&mut **tx).await?;
            sqlx::query!("INSERT INTO user_episode_state(user_id,tmdb_series_id,season_number,episode_number,position,duration,last_watched,is_completed,last_media_uuid) SELECT $1,provider_id,season,episode,0,0,$3,true,id FROM jsonb_to_recordset($2) t(id uuid,media_type smallint,provider_id bigint,season smallint,episode smallint) WHERE media_type=3 AND provider_id IS NOT NULL",owner,&data,chrono::Utc::now().timestamp_millis()).execute(&mut **tx).await?;
        }
        sqlx::query!("INSERT INTO watch_ordinary_mutations(owner_id,canonical_media_key,revision,last_action_id,last_viewing_id) SELECT $1,key,1,NULL,NULL FROM jsonb_to_recordset($2) t(key text) ON CONFLICT(owner_id,canonical_media_key) DO UPDATE SET revision=watch_ordinary_mutations.revision+1,last_action_id=NULL,last_viewing_id=NULL",owner,&data).execute(&mut **tx).await?;
        sqlx::query!("INSERT INTO watch_events(owner_id,event_id,canonical_media_key,media_id,kind,count_contribution,status_contribution,command_id) SELECT $1,gen_random_uuid(),key,media,CASE WHEN $3 THEN 'legacy_watched' ELSE 'legacy_unwatched' END,CASE WHEN $3 AND NOT global_watched THEN 1 ELSE 0 END,$3,$4 FROM jsonb_to_recordset($2) t(key text,media jsonb,global_watched boolean)",owner,&data,request.watched,request.command_id).execute(&mut **tx).await?;
        sqlx::query!(r#"INSERT INTO user_global_watch_state(owner_id,canonical_media_key,is_watched,completion_count,revision,latest_status_event_id,last_completed_at)
            SELECT $1,t.key,$3,COALESCE(sum(e.count_contribution) FILTER(WHERE e.undone_by IS NULL),0),1,
                (SELECT event_id FROM watch_events WHERE owner_id=$1 AND canonical_media_key=t.key AND undone_by IS NULL AND status_contribution IS NOT NULL ORDER BY event_order DESC LIMIT 1),
                max((extract(epoch FROM e.created_at)*1000)::bigint) FILTER(WHERE e.count_contribution=1 AND e.undone_by IS NULL)
            FROM jsonb_to_recordset($2) t(key text) JOIN watch_events e ON e.owner_id=$1 AND e.canonical_media_key=t.key GROUP BY t.key
            ON CONFLICT(owner_id,canonical_media_key) DO UPDATE SET is_watched=EXCLUDED.is_watched,completion_count=EXCLUDED.completion_count,revision=user_global_watch_state.revision+1,latest_status_event_id=EXCLUDED.latest_status_event_id,last_completed_at=EXCLUDED.last_completed_at"#,owner,&data,request.watched).execute(&mut **tx).await?;
        sqlx::query!("SELECT ferrex.refresh_reviewed_watch($1,ARRAY(SELECT key FROM jsonb_to_recordset($2) a(key text)))",owner,&data)
            .execute(&mut **tx).await?;
        response.ordinary_watch_revision =
            ledger::watch_revision_on(tx, owner).await?;
        ledger::store_receipt_on(
            tx,
            corpus,
            request.command_id,
            input,
            &response,
        )
        .await?;
        Ok(response)
    }
}
