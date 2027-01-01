//! Account-serialized identified watch ledger. Every helper uses the caller's
//! transaction; independent observations never call the ordinary progress writer.
use super::{
    PostgresWatchStatusRepository,
    progress::{self, PreparedProgress},
};
use crate::database::repositories::channels::{
    ChannelScreen, PostgresChannelRepository,
};
use crate::{
    database::{
        repositories::collections::channel_source::corpus_on,
        repository_ports::watch_status::IdentifiedWatchStatusRepository,
    },
    domain::{content_access::AuthorizedCorpus, watch::*},
    error::{MediaError, Result},
};
use async_trait::async_trait;
use chrono::Utc;
use ferrex_model::{EpisodeID, MediaID, MovieID, VideoMediaType};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::{Postgres, Transaction};
use uuid::Uuid;

mod endings;
pub use endings::{FileViewingStart, OrdinaryEnding};

type Tx<'a> = Transaction<'a, Postgres>;

/// Recheck membership after serializing watch writes, including on retries.
/// The caller holds no database or hub locks while waiting for a transaction.
pub(crate) type PartyRegistration =
    std::sync::Arc<dyn Fn() -> Option<Uuid> + Send + Sync>;

fn conflict(code: &str) -> MediaError {
    MediaError::Conflict(code.into())
}
fn invalid(code: &str) -> MediaError {
    MediaError::InvalidMedia(code.into())
}
pub(crate) fn signed(value: u64) -> Result<i64> {
    i64::try_from(value).map_err(|_| conflict("watch_counter_exhausted"))
}
pub(crate) fn unsigned(value: i64) -> Result<u64> {
    u64::try_from(value).map_err(|_| conflict("watch_invalid_counter"))
}
pub(super) fn prepared_media(prepared: &PreparedProgress) -> Result<MediaID> {
    match prepared.progress.media_type {
        VideoMediaType::Movie => {
            Ok(MediaID::Movie(MovieID(prepared.progress.media_id)))
        }
        VideoMediaType::Episode => {
            Ok(MediaID::Episode(EpisodeID(prepared.progress.media_id)))
        }
        _ => Err(invalid("watch_concrete_target_required")),
    }
}
pub(crate) async fn resolve_on(
    tx: &mut Tx<'_>,
    corpus: &AuthorizedCorpus,
    media: MediaID,
) -> Result<(MediaID, CanonicalMediaKey)> {
    let prepared = prepare_target_on(tx, corpus, media).await?;
    Ok((
        prepared_media(&prepared)?,
        prepared
            .canonical_key
            .ok_or_else(|| conflict("channel_source_identity_unavailable"))?,
    ))
}
async fn prepare_target_on(
    tx: &mut Tx<'_>,
    corpus: &AuthorizedCorpus,
    media: MediaID,
) -> Result<PreparedProgress> {
    let kind = match media {
        MediaID::Movie(_) => VideoMediaType::Movie,
        MediaID::Episode(_) => VideoMediaType::Episode,
        _ => return Err(invalid("watch_concrete_target_required")),
    };
    progress::prepare_on(
        tx,
        corpus,
        &WatchProgressInput {
            media_id: *media.as_uuid(),
            media_type: Some(kind),
            position: 0.0,
            duration: 1.0,
            last_media_uuid: None,
            validation: WatchProgressValidation::ExistingStreaming,
        },
    )
    .await
}
pub(crate) async fn watch_revision_on(
    tx: &mut Tx<'_>,
    owner: Uuid,
) -> Result<u64> {
    unsigned(sqlx::query_scalar!("SELECT sequence FROM catalog_index_watch_sequence WHERE account_id=$1" ,owner).fetch_one(&mut **tx).await?)
}
pub(crate) async fn require_ready_on(
    tx: &mut Tx<'_>,
    owner: Uuid,
) -> Result<()> {
    let ready=sqlx::query_scalar!("SELECT global_watch_ready FROM catalog_index_watch_sequence WHERE account_id=$1",owner).fetch_one(&mut **tx).await?;
    if !ready {
        return Err(conflict("watch_state_initialization_required"));
    }
    Ok(())
}
pub(crate) async fn bump_ordinary_on(
    tx: &mut Tx<'_>,
    owner: Uuid,
    key: CanonicalMediaKey,
    action: Option<Uuid>,
    viewing: Option<Uuid>,
) -> Result<u64> {
    // Advance the marker guard on overlapping direct viewings in the same
    // transaction as the bookmark. A manual or channel update still wins.
    // This never renews a delivery. An expired viewing can still earn
    // credit for an already confirmed ending when the sweeper retires it.
    unsigned(sqlx::query_scalar!(
        r#"WITH changed AS (
            INSERT INTO watch_ordinary_mutations AS m
                (owner_id,canonical_media_key,revision,last_action_id,last_viewing_id)
            VALUES ($1,$2,1,$3,$4)
            ON CONFLICT(owner_id,canonical_media_key) DO UPDATE
               SET revision=m.revision+1,last_action_id=EXCLUDED.last_action_id,
                   last_viewing_id=EXCLUDED.last_viewing_id
            RETURNING revision
        ), siblings AS (
            UPDATE watch_viewings v
               SET ending_watch_revision=c.revision
              FROM changed c
             WHERE $4::uuid IS NOT NULL AND v.owner_id=$1 AND v.canonical_media_key=$2
               AND v.channel_id IS NULL AND v.device_id IS NOT NULL
               AND v.ending_file_id IS NOT NULL AND v.viewing_id<>$4
               AND NOT v.playback_closed AND v.ending_watch_revision=c.revision-1
               AND EXISTS (SELECT FROM watch_viewings source
                            WHERE source.owner_id=$1 AND source.viewing_id=$4
                              AND source.canonical_media_key=$2
                              AND source.channel_id IS NULL AND source.channel_screen IS NULL)
        )
        SELECT revision AS "revision!" FROM changed"#,
        owner,key.storage_key(),action,viewing
    ).fetch_one(&mut **tx).await?)
}
pub(crate) async fn global_item_on(
    tx: &mut Tx<'_>,
    owner: Uuid,
    media: MediaID,
    key: CanonicalMediaKey,
) -> Result<GlobalWatchItem> {
    let row=sqlx::query!("SELECT is_watched,completion_count,revision,last_completed_at FROM user_global_watch_state WHERE owner_id=$1 AND canonical_media_key=$2" ,owner,key.storage_key()).fetch_optional(&mut **tx).await?;
    Ok(match row {
        Some(r) => GlobalWatchItem {
            media_id: media,
            canonical_media_key: key,
            is_watched: r.is_watched.clone(),
            completion_count: unsigned(r.completion_count.clone())?,
            revision: unsigned(r.revision.clone())?,
            last_completed_at: r.last_completed_at.clone(),
        },
        None => GlobalWatchItem {
            media_id: media,
            canonical_media_key: key,
            is_watched: false,
            completion_count: 0,
            revision: 0,
            last_completed_at: None,
        },
    })
}
/// Rebuild only the affected canonical aggregate from non-undone contributions.
/// This is compensation, so undoing A never overwrites a later B event.
pub(super) async fn project_on(
    tx: &mut Tx<'_>,
    owner: Uuid,
    key: CanonicalMediaKey,
) -> Result<()> {
    sqlx::query!(r#"INSERT INTO user_global_watch_state(owner_id,canonical_media_key,is_watched,completion_count,revision,latest_status_event_id,last_completed_at)
        SELECT $1,$2,COALESCE((SELECT status_contribution FROM watch_events WHERE owner_id=$1 AND canonical_media_key=$2 AND undone_by IS NULL AND status_contribution IS NOT NULL ORDER BY event_order DESC LIMIT 1),false),
        COALESCE(sum(count_contribution) FILTER(WHERE undone_by IS NULL),0),1,
        (SELECT event_id FROM watch_events WHERE owner_id=$1 AND canonical_media_key=$2 AND undone_by IS NULL AND status_contribution IS NOT NULL ORDER BY event_order DESC LIMIT 1),
        (max((extract(epoch FROM created_at)*1000)::bigint) FILTER(WHERE count_contribution=1 AND undone_by IS NULL))
        FROM watch_events WHERE owner_id=$1 AND canonical_media_key=$2
        ON CONFLICT(owner_id,canonical_media_key) DO UPDATE SET is_watched=EXCLUDED.is_watched,completion_count=EXCLUDED.completion_count,
        revision=user_global_watch_state.revision+1,latest_status_event_id=EXCLUDED.latest_status_event_id,last_completed_at=EXCLUDED.last_completed_at"# ,owner,key.storage_key()).execute(&mut **tx).await?;
    sqlx::query!(
        "SELECT ferrex.refresh_reviewed_watch($1,ARRAY[$2::text])",
        owner,
        key.storage_key()
    )
    .execute(&mut **tx)
    .await?;
    Ok(())
}
/// After deliberate setup, legacy unkeyed writes can establish a floor of one,
/// never infer a rewatch. Before setup, only their ordinary tables are updated:
/// a global row would consume the setup recipe's INSERT-absent baseline gate.
/// A later retry after explicit unwatched also cannot re-arm this baseline.
pub(crate) async fn legacy_status_on(
    tx: &mut Tx<'_>,
    owner: Uuid,
    media: MediaID,
    key: CanonicalMediaKey,
    watched: bool,
) -> Result<()> {
    // Every caller already holds the watch-account lock, shared with setup.
    let ready=sqlx::query_scalar!("SELECT global_watch_ready FROM catalog_index_watch_sequence WHERE account_id=$1",owner).fetch_one(&mut **tx).await?;
    if !ready {
        return Ok(());
    }
    let state = global_item_on(tx, owner, media, key).await?;
    if watched {
        // A watched mark inherited from another cut is no evidence of a
        // completion on this one. Keep a separate legacy floor for a later
        // split, and avoid duplicating the provider's baseline while linked.
        let own = if state.completion_count > 0 {
            sqlx::query!(r#"SELECT EXISTS(SELECT FROM watch_events e
                   WHERE e.owner_id=$1 AND e.canonical_media_key=$2 AND e.undone_by IS NULL AND e.count_contribution>0) AS "counted!",
                coalesce((SELECT status_contribution FROM watch_events e
                   WHERE e.owner_id=$1 AND e.canonical_media_key=$2 AND e.undone_by IS NULL
                     AND e.status_contribution IS NOT NULL ORDER BY event_order DESC LIMIT 1),false) AS "watched!"
                WHERE EXISTS (SELECT FROM ferrex.reviewed_watch_links l WHERE l.source_key=$2 OR l.target_key=$2)"#,
                owner,key.storage_key()).fetch_optional(&mut **tx).await?
        } else {
            None
        };
        if state.completion_count > 0 && own.as_ref().is_none_or(|s| s.counted)
        {
            if !state.is_watched || own.is_some_and(|s| !s.watched) {
                sqlx::query!("INSERT INTO watch_events(owner_id,event_id,canonical_media_key,media_id,kind,count_contribution,status_contribution) VALUES($1,$2,$3,$4,'legacy_watched',0,true)" ,owner,Uuid::now_v7(),key.storage_key(),serde_json::to_value(media)?).execute(&mut **tx).await?;
                project_on(tx, owner, key).await?;
            }
            return Ok(());
        }
        let inserted=sqlx::query!("INSERT INTO watch_events(owner_id,event_id,canonical_media_key,media_id,kind,count_contribution,status_contribution) VALUES($1,$2,$3,$4,'baseline',1,true) ON CONFLICT DO NOTHING" ,owner,Uuid::now_v7(),key.storage_key(),serde_json::to_value(media)?).execute(&mut **tx).await?.rows_affected();
        if inserted > 0 {
            project_on(tx, owner, key).await?;
        }
    } else {
        sqlx::query!("INSERT INTO watch_events(owner_id,event_id,canonical_media_key,media_id,kind,count_contribution,status_contribution) VALUES($1,$2,$3,$4,'legacy_unwatched',0,false)" ,owner,Uuid::now_v7(),key.storage_key(),serde_json::to_value(media)?).execute(&mut **tx).await?;
        project_on(tx, owner, key).await?;
    }
    Ok(())
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct OrdinarySnapshot {
    progress: Vec<Value>,
    completed: Vec<Value>,
    episode: Option<Value>,
    /// Absent on pre-split receipts. An empty list is a real snapshot of a
    /// title with no direct Resume position, even if a channel is mid-item.
    #[serde(default)]
    resume: Option<Vec<Value>>,
}
async fn snapshot_on(
    tx: &mut Tx<'_>,
    owner: Uuid,
    p: &PreparedProgress,
) -> Result<OrdinarySnapshot> {
    let progress=sqlx::query_scalar!("SELECT to_jsonb(r) AS \"snapshot!\" FROM user_watch_progress r WHERE user_id=$1 AND media_uuid=ANY($2)" ,owner,&p.cleanup_ids).fetch_all(&mut **tx).await?;
    let completed=sqlx::query_scalar!("SELECT to_jsonb(r) AS \"snapshot!\" FROM user_completed_media r WHERE user_id=$1 AND media_uuid=ANY($2)" ,owner,&p.cleanup_ids).fetch_all(&mut **tx).await?;
    let episode = if let Some(k) = p.progress.episode {
        sqlx::query_scalar!("SELECT to_jsonb(r) AS \"snapshot!\" FROM user_episode_state r WHERE user_id=$1 AND tmdb_series_id=$2 AND season_number=$3 AND episode_number=$4" ,owner,signed(k.tmdb_series_id)?,i16::try_from(k.season_number).map_err(|_|invalid("watch_episode_bounds"))?,i16::try_from(k.episode_number).map_err(|_|invalid("watch_episode_bounds"))?).fetch_optional(&mut **tx).await?
    } else {
        None
    };
    let resume = if let Some(k) = p.progress.episode {
        sqlx::query_scalar!(r#"SELECT to_jsonb(r) AS "snapshot!" FROM user_resume_episodes r
            WHERE user_id=$1 AND tmdb_series_id=$2 AND season_number=$3 AND episode_number=$4"#,
            owner, signed(k.tmdb_series_id)?, k.season_number as i16, k.episode_number as i16)
            .fetch_all(&mut **tx).await?
    } else if p.progress.media_type == VideoMediaType::Episode {
        sqlx::query_scalar!(
            r#"SELECT to_jsonb(r) AS "snapshot!" FROM user_resume_local_episodes r
            WHERE user_id=$1 AND episode_id=$2"#,
            owner,
            p.progress.media_id
        )
        .fetch_all(&mut **tx)
        .await?
    } else {
        sqlx::query_scalar!(
            r#"SELECT to_jsonb(r) AS "snapshot!" FROM user_resume_movies r
            WHERE user_id=$1 AND media_uuid=ANY($2)"#,
            owner,
            &p.cleanup_ids
        )
        .fetch_all(&mut **tx)
        .await?
    };
    Ok(OrdinarySnapshot {
        progress,
        completed,
        episode,
        resume: Some(resume),
    })
}

/// A channel can already have removed the shared progress row. In that
/// case its DELETE trigger won't run on a subsequent direct clear, and a
/// later Undo must still be able to restore the saved direct bookmark.
async fn clear_uuid_resume_on(
    tx: &mut Tx<'_>,
    owner: Uuid,
    media: MediaID,
    cleanup_ids: &[Uuid],
) -> Result<()> {
    sqlx::query!(
        r#"WITH movies AS (
               DELETE FROM user_resume_movies
               WHERE user_id=$1 AND $3::boolean AND media_uuid=ANY($4)
                 AND current_setting('ferrex.channel_progress',true) IS DISTINCT FROM 'on'
               RETURNING user_id
           ), episodes AS (
               DELETE FROM user_resume_local_episodes
               WHERE user_id=$1 AND NOT $3 AND episode_id=$2
                 AND current_setting('ferrex.channel_progress',true) IS DISTINCT FROM 'on'
               RETURNING user_id
           )
           UPDATE catalog_index_watch_sequence SET sequence=sequence+1
           WHERE account_id=$1 AND (EXISTS (SELECT FROM movies) OR EXISTS (SELECT FROM episodes))"#,
        owner,
        media.as_uuid(),
        matches!(media, MediaID::Movie(_)),
        cleanup_ids
    )
    .execute(&mut **tx)
    .await?;
    Ok(())
}

async fn clear_ordinary_on(
    tx: &mut Tx<'_>,
    owner: Uuid,
    p: &PreparedProgress,
) -> Result<()> {
    sqlx::query!("DELETE FROM user_watch_progress WHERE user_id=$1 AND media_uuid=ANY($2)" ,owner,&p.cleanup_ids).execute(&mut **tx).await?;
    sqlx::query!("DELETE FROM user_completed_media WHERE user_id=$1 AND media_uuid=ANY($2)" ,owner,&p.cleanup_ids).execute(&mut **tx).await?;
    if let Some(k) = p.progress.episode {
        sqlx::query!("DELETE FROM user_episode_state WHERE user_id=$1 AND tmdb_series_id=$2 AND season_number=$3 AND episode_number=$4" ,owner,signed(k.tmdb_series_id)?,k.season_number as i16,k.episode_number as i16).execute(&mut **tx).await?;
    } else {
        clear_uuid_resume_on(tx, owner, prepared_media(p)?, &p.cleanup_ids)
            .await?;
    }
    Ok(())
}
async fn mark_ordinary_on(
    tx: &mut Tx<'_>,
    owner: Uuid,
    p: &PreparedProgress,
    position_ms: u64,
    duration_ms: Option<u64>,
) -> Result<()> {
    clear_ordinary_on(tx, owner, p).await?;
    let now = Utc::now().timestamp_millis();
    sqlx::query!("INSERT INTO user_completed_media(user_id,media_uuid,media_type,completed_at) VALUES($1,$2,$3,$4)" ,owner,p.progress.media_id,p.progress.media_type as i16,now).execute(&mut **tx).await?;
    if let Some(k) = p.progress.episode {
        // Zero means unknown in the legacy identity projection; no invented runtime.
        sqlx::query!("INSERT INTO user_episode_state(user_id,tmdb_series_id,season_number,episode_number,position,duration,last_watched,is_completed,last_media_uuid) VALUES($1,$2,$3,$4,$5,$6,$7,true,$8)" ,owner,signed(k.tmdb_series_id)?,k.season_number as i16,k.episode_number as i16,position_ms as f32/1000.,duration_ms.unwrap_or(0) as f32/1000.,now,p.progress.media_id).execute(&mut **tx).await?;
    }
    Ok(())
}
async fn restore_ordinary_on(
    tx: &mut Tx<'_>,
    owner: Uuid,
    p: &PreparedProgress,
    snapshot: OrdinarySnapshot,
) -> Result<()> {
    clear_ordinary_on(tx, owner, p).await?;
    let direct_only = snapshot.progress.is_empty()
        && snapshot.completed.is_empty()
        && snapshot.episode.is_none();
    if snapshot.resume.is_some() {
        channel_progress_on(tx, true).await?;
    }
    for v in snapshot.progress {
        sqlx::query!("INSERT INTO user_watch_progress SELECT (jsonb_populate_record(NULL::user_watch_progress,$1)).*" ,v).execute(&mut **tx).await?;
    }
    for v in snapshot.completed {
        sqlx::query!("INSERT INTO user_completed_media SELECT (jsonb_populate_record(NULL::user_completed_media,$1)).*" ,v).execute(&mut **tx).await?;
    }
    if let Some(v) = snapshot.episode {
        sqlx::query!("INSERT INTO user_episode_state SELECT (jsonb_populate_record(NULL::user_episode_state,$1)).*" ,v).execute(&mut **tx).await?;
    }
    if let Some(resume) = snapshot.resume {
        channel_progress_on(tx, false).await?;
        // No shared-table trigger advances Home's revision in this case.
        if direct_only && !resume.is_empty() {
            sqlx::query!(
                "UPDATE catalog_index_watch_sequence SET sequence=sequence+1 WHERE account_id=$1",
                owner
            )
            .execute(&mut **tx)
            .await?;
        }
        for v in resume {
            if p.progress.episode.is_some() {
                sqlx::query!("INSERT INTO user_resume_episodes SELECT (jsonb_populate_record(NULL::user_resume_episodes,$1)).*", v).execute(&mut **tx).await?;
            } else if p.progress.media_type == VideoMediaType::Episode {
                sqlx::query!("INSERT INTO user_resume_local_episodes SELECT (jsonb_populate_record(NULL::user_resume_local_episodes,$1)).*", v).execute(&mut **tx).await?;
            } else {
                sqlx::query!("INSERT INTO user_resume_movies SELECT (jsonb_populate_record(NULL::user_resume_movies,$1)).*", v).execute(&mut **tx).await?;
            }
        }
    }
    Ok(())
}

pub(crate) async fn receipt_on<T: serde::de::DeserializeOwned>(
    tx: &mut Tx<'_>,
    owner: Uuid,
    id: Uuid,
    request: &Value,
) -> Result<Option<T>> {
    let row=sqlx::query!("SELECT request,response FROM watch_command_receipts WHERE owner_id=$1 AND command_id=$2" ,owner,id).fetch_optional(&mut **tx).await?;
    if let Some(row) = row {
        if row.request.clone() != *request {
            return Err(conflict("watch_command_id_reused"));
        }
        Ok(Some(serde_json::from_value(row.response.clone())?))
    } else {
        Ok(None)
    }
}
pub(crate) async fn store_receipt_on(
    tx: &mut Tx<'_>,
    corpus: &AuthorizedCorpus,
    id: Uuid,
    request: Value,
    response: &impl Serialize,
) -> Result<()> {
    let hash = crate::application::channels::channel_content_hash(&request)
        .map_err(|e| invalid(&e.to_string()))?;
    sqlx::query!("INSERT INTO watch_command_receipts(owner_id,command_id,request,request_hash,response,policy_revision,corpus_revision) VALUES($1,$2,$3,$4,$5,$6,$7)" ,corpus.account_id(),id,request,hash,serde_json::to_value(response)?,corpus.policy_revision(),corpus.corpus_revision()).execute(&mut **tx).await?;
    Ok(())
}

#[derive(Debug, Clone, sqlx::FromRow)]
pub(crate) struct ViewingRow {
    pub channel_screen: Option<Value>,
    pub viewing_id: Uuid,
    pub canonical_media_key: String,
    pub media_id: Value,
    pub progress_policy: String,
    pub channel_id: Option<Uuid>,
    pub cursor_id: Option<Uuid>,
    pub cursor_cycle: Option<i64>,
    pub device_id: Option<Uuid>,
    pub delivery_id: Option<Uuid>,
    pub delivery_revision: i64,
    pub server_generation: i64,
    pub local_engine_generation: Option<i64>,
    pub event_sequence: Option<i64>,
    pub revision: i64,
    pub position_ms: i64,
    pub duration_ms: Option<i64>,
    pub completion_recorded: bool,
    pub playback_closed: bool,
    ending_file_id: Option<Uuid>,
    ending_revision: Option<Uuid>,
    ending_duration_ms: Option<i64>,
    finish_at_ms: Option<i64>,
    first_roll_ms: Option<i64>,
    has_confirmed_sample: bool,
    current_watch_revision: bool,
    /// Another direct playback began later and has already made a real
    /// progress write. This delivery can still earn its own completion.
    newer_resume: bool,
    expired: bool,
}
pub(crate) async fn viewing_on(
    tx: &mut Tx<'_>,
    owner: Uuid,
    id: Uuid,
) -> Result<ViewingRow> {
    sqlx::query_as!(
        ViewingRow,
        r#"SELECT channel_screen,viewing_id,canonical_media_key,media_id,progress_policy,
                  channel_id,cursor_id,cursor_cycle,device_id,delivery_id,delivery_revision,
                  server_generation,local_engine_generation,event_sequence,revision,position_ms,
                  duration_ms,completion_recorded,playback_closed,ending_file_id,ending_revision,
                  ending_duration_ms,finish_at_ms,first_roll_ms,
                  last_confirmed_at IS NOT NULL AS "has_confirmed_sample!",
                  coalesce(last_report_at < statement_timestamp()-interval '10 minutes',false) AS "expired!",
                  (ending_file_id IS NULL OR ending_watch_revision=coalesce((
                      SELECT m.revision FROM watch_ordinary_mutations m
                      WHERE m.owner_id=v.owner_id AND m.canonical_media_key=v.canonical_media_key
                  ),0)) AS "current_watch_revision!",
                  EXISTS (
                      SELECT FROM watch_ordinary_mutations m
                      JOIN watch_viewings latest
                        ON latest.owner_id=m.owner_id AND latest.viewing_id=m.last_viewing_id
                       AND latest.canonical_media_key=m.canonical_media_key
                      WHERE m.owner_id=v.owner_id AND m.canonical_media_key=v.canonical_media_key
                        AND v.channel_id IS NULL AND v.channel_screen IS NULL
                        AND latest.channel_id IS NULL AND latest.channel_screen IS NULL
                        AND (latest.created_at,latest.viewing_id)>(v.created_at,v.viewing_id)
                  ) AS "newer_resume!"
           FROM watch_viewings v WHERE owner_id=$1 AND viewing_id=$2 FOR UPDATE"#,
        owner,
        id
    )
    .fetch_optional(&mut **tx)
    .await?
    .ok_or_else(|| conflict("watch_viewing_unavailable"))
}
/// Immutable target supplied only after channel repository validation against
/// the committed turn, not from a request's policy or canonical fields.
pub(crate) struct ChannelViewingTarget {
    pub viewing_id: Uuid,
    pub media_id: MediaID,
    pub canonical_key: CanonicalMediaKey,
    pub policy: ChannelProgressPolicy,
    pub channel_id: Uuid,
    pub cursor_id: Option<Uuid>,
    pub cursor_cycle: Option<u64>,
    pub finite_identity: Option<(Uuid, Uuid, Uuid)>,
}
pub(crate) async fn bind_channel_viewing_on(
    tx: &mut Tx<'_>,
    owner: Uuid,
    target: &ChannelViewingTarget,
    device: Uuid,
    delivery: Uuid,
    generation: u64,
) -> Result<()> {
    sqlx::query!("INSERT INTO watch_viewings(owner_id,viewing_id,canonical_media_key,media_id,progress_policy,channel_id,cursor_id,cursor_cycle,finite_session_id,finite_lineup_id,finite_occurrence_id) VALUES($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11) ON CONFLICT(owner_id,viewing_id) DO NOTHING" ,owner,target.viewing_id,target.canonical_key.storage_key(),serde_json::to_value(target.media_id)?,match target.policy {ChannelProgressPolicy::Ordinary=>"ordinary",ChannelProgressPolicy::Independent=>"independent"},target.channel_id,target.cursor_id,target.cursor_cycle.map(signed).transpose()?,target.finite_identity.map(|x|x.0),target.finite_identity.map(|x|x.1),target.finite_identity.map(|x|x.2)).execute(&mut **tx).await?;
    let row = viewing_on(tx, owner, target.viewing_id).await?;
    let policy = match target.policy {
        ChannelProgressPolicy::Ordinary => "ordinary",
        ChannelProgressPolicy::Independent => "independent",
    };
    if row.canonical_media_key != target.canonical_key.storage_key()
        || row.progress_policy != policy
        || row.channel_id != Some(target.channel_id)
        || row.cursor_id != target.cursor_id
        || row.cursor_cycle != target.cursor_cycle.map(signed).transpose()?
        || row.playback_closed
    {
        return Err(conflict("watch_viewing_binding_changed"));
    }
    sqlx::query!("UPDATE watch_viewings SET device_id=$3,delivery_id=$4,server_generation=$5,local_engine_generation=NULL,event_sequence=NULL,media_id=$6 WHERE owner_id=$1 AND viewing_id=$2" ,owner,target.viewing_id,device,delivery,signed(generation)?,serde_json::to_value(target.media_id)?).execute(&mut **tx).await?;
    Ok(())
}
/// A user-selected channel replay creates a fresh viewing. Retire old delivery
/// authority without adding a completion, resetting progress or rewriting history.
/// Caller holds the channel owner and watch-account locks in the same transaction.
pub(crate) async fn prepare_channel_replay_on(
    tx: &mut Tx<'_>,
    corpus: &AuthorizedCorpus,
    original: &ChannelViewingTarget,
    fresh: &ChannelViewingTarget,
) -> Result<()> {
    let owner = corpus.account_id();
    let (_, key) = resolve_on(tx, corpus, fresh.media_id).await?;
    if key != fresh.canonical_key
        || original.channel_id != fresh.channel_id
        || original.canonical_key != fresh.canonical_key
        || original.policy != fresh.policy
        || original.cursor_id != fresh.cursor_id
        || original.cursor_cycle != fresh.cursor_cycle
        || original.viewing_id == fresh.viewing_id
        || fresh.finite_identity.is_some()
    {
        return Err(conflict("watch_viewing_binding_changed"));
    }
    let row = viewing_on(tx, owner, original.viewing_id).await?;
    if row.channel_id != Some(original.channel_id)
        || row.canonical_media_key != original.canonical_key.storage_key()
        || row.cursor_id != original.cursor_id
        || row.cursor_cycle != original.cursor_cycle.map(signed).transpose()?
    {
        return Err(conflict("watch_viewing_binding_changed"));
    }
    sqlx::query!("UPDATE watch_viewings SET playback_closed=true,delivery_id=NULL,revision=revision+1 WHERE owner_id=$1 AND channel_id=$2 AND canonical_media_key=$3 AND progress_policy=$4 AND cursor_id IS NOT DISTINCT FROM $5 AND cursor_cycle IS NOT DISTINCT FROM $6 AND NOT playback_closed", owner, fresh.channel_id, fresh.canonical_key.storage_key(), match fresh.policy { ChannelProgressPolicy::Ordinary => "ordinary", ChannelProgressPolicy::Independent => "independent" }, fresh.cursor_id, fresh.cursor_cycle.map(signed).transpose()?).execute(&mut **tx).await?;
    bind_channel_viewing_on(tx, owner, fresh, Uuid::nil(), Uuid::nil(), 0)
        .await?;
    if let (Some(cursor), Some(cycle)) = (fresh.cursor_id, fresh.cursor_cycle) {
        // Retain completion/progress facts, but point future scheduling at the fresh
        // open replay instead of trying to rebind its immutable closed predecessor.
        sqlx::query!("UPDATE channel_item_progress SET viewing_id=$5,revision=revision+1 WHERE owner_id=$1 AND cursor_id=$2 AND cycle=$3 AND canonical_media_key=$4", owner, cursor, signed(cycle)?, fresh.canonical_key.storage_key(), fresh.viewing_id).execute(&mut **tx).await?;
    }
    Ok(())
}

#[derive(Clone)]
pub(crate) struct ConfirmedObservation {
    pub device_id: Uuid,
    pub delivery_id: Uuid,
    pub server_generation: u64,
    pub local_engine_generation: u64,
    pub event_sequence: u64,
    pub position_ms: u64,
    pub duration_ms: Option<u64>,
    pub intent: WatchObservationIntent,
}
pub(crate) struct ObservationResult {
    pub viewing_revision: u64,
    pub ordinary_revision: u64,
    pub completion_applied: bool,
    pub playback_closed: bool,
}
/// Caller holds authority and watch account locks and has validated immutable
/// policy binding. Invalid observation rolls back all state through the caller.
pub(crate) async fn observe_on(
    tx: &mut Tx<'_>,
    corpus: &AuthorizedCorpus,
    viewing: Uuid,
    observation: &ConfirmedObservation,
) -> Result<ObservationResult> {
    let owner = corpus.account_id();
    let row = viewing_on(tx, owner, viewing).await?;
    observe_bound_on(tx, corpus, row, observation, None).await
}

async fn observe_bound_on(
    tx: &mut Tx<'_>,
    corpus: &AuthorizedCorpus,
    row: ViewingRow,
    observation: &ConfirmedObservation,
    party_completion: Option<Uuid>,
) -> Result<ObservationResult> {
    let mut observation = observation.clone();
    let duration = observation
        .duration_ms
        .or(row.duration_ms.map(unsigned).transpose()?)
        .or(row.ending_duration_ms.map(unsigned).transpose()?);
    if matches!(observation.intent, WatchObservationIntent::Eof) {
        if let Some(duration) = duration {
            observation.position_ms = observation.position_ms.min(duration);
        }
    }
    let observation = &observation;
    if row.playback_closed
        || row.device_id != Some(observation.device_id)
        || row.delivery_id != Some(observation.delivery_id)
        || row.server_generation != signed(observation.server_generation)?
    {
        return Err(conflict("watch_stale_observation"));
    }
    if row.local_engine_generation.is_some_and(|g| {
        g != signed(observation.local_engine_generation).unwrap_or(-1)
    }) {
        return Err(conflict("watch_engine_generation_changed"));
    }
    if row.event_sequence.is_some_and(|seq| {
        let incoming = signed(observation.event_sequence).unwrap_or(-1);
        let same_control = matches!(
            observation.intent,
            WatchObservationIntent::Skip
                | WatchObservationIntent::Stop
                | WatchObservationIntent::Eof
        ) && seq == incoming
            && row.position_ms == signed(observation.position_ms).unwrap_or(-1)
            && observation
                .duration_ms
                .map(signed)
                .transpose()
                .ok()
                .flatten()
                .is_none_or(|d| Some(d) == row.duration_ms);
        seq > incoming || (seq == incoming && !same_control)
    }) {
        return Err(conflict("watch_duplicate_observation"));
    }
    signed(observation.position_ms)?;
    signed(observation.local_engine_generation)?;
    signed(observation.event_sequence)?;
    if duration.is_some_and(|d| {
        d == 0 || d > i64::MAX as u64 || observation.position_ms > d
    }) {
        return Err(invalid("watch_observation_bounds"));
    }
    apply_observation_on(tx, corpus, row, observation, true, party_completion)
        .await
}

/// Finish a pending channel viewing from its acknowledged saved cursor on
/// Resume. This is server resume policy, so it preserves engine counters.
pub(crate) async fn finish_saved_channel_viewing_on(
    tx: &mut Tx<'_>,
    corpus: &AuthorizedCorpus,
    viewing: Uuid,
    position_ms: u64,
    duration_ms: Option<u64>,
) -> Result<()> {
    let row = viewing_on(tx, corpus.account_id(), viewing).await?;
    if row.channel_id.is_none() {
        return Err(conflict("watch_viewing_binding_changed"));
    }
    if row.playback_closed {
        return Ok(());
    }
    let observation = ConfirmedObservation {
        device_id: row.device_id.unwrap_or_default(),
        delivery_id: row.delivery_id.unwrap_or_default(),
        server_generation: unsigned(row.server_generation)?,
        local_engine_generation: row
            .local_engine_generation
            .map(unsigned)
            .transpose()?
            .unwrap_or(0),
        event_sequence: row
            .event_sequence
            .map(unsigned)
            .transpose()?
            .unwrap_or(0),
        position_ms: duration_ms.map_or(position_ms, |d| position_ms.min(d)),
        duration_ms,
        intent: WatchObservationIntent::Eof,
    };
    apply_observation_on(tx, corpus, row, &observation, false, None).await?;
    Ok(())
}

/// A single command may checkpoint a channel and start direct playback. Scope
/// the shared writer's origin to those writes, never to the whole transaction.
/// Failures roll back the transaction (including its local setting).
pub(crate) async fn channel_progress_on(
    tx: &mut Tx<'_>,
    enabled: bool,
) -> Result<()> {
    sqlx::query!(
        "SELECT set_config('ferrex.channel_progress',$1,true)",
        if enabled { "on" } else { "off" }
    )
    .fetch_one(&mut **tx)
    .await?;
    Ok(())
}

pub(crate) async fn record_channel_playback_on(
    tx: &mut Tx<'_>,
    owner: Uuid,
    channel_id: Uuid,
) -> Result<()> {
    sqlx::query!("UPDATE channels SET last_watched_ms=GREATEST(last_watched_ms,$3) WHERE owner_id=$1 AND id=$2",
        owner, channel_id, Utc::now().timestamp_millis())
        .execute(&mut **tx).await?;
    Ok(())
}

async fn apply_observation_on(
    tx: &mut Tx<'_>,
    corpus: &AuthorizedCorpus,
    row: ViewingRow,
    observation: &ConfirmedObservation,
    record_signal: bool,
    party_completion: Option<Uuid>,
) -> Result<ObservationResult> {
    let owner = corpus.account_id();
    let viewing = row.viewing_id;
    let media: MediaID = serde_json::from_value(row.media_id.clone())?;
    let (resolved, key) = resolve_on(tx, corpus, media).await?;
    if key.storage_key() != row.canonical_media_key {
        return Err(conflict("watch_identity_changed"));
    }
    if let Some(ending) = row.ending()
        && party_completion.is_none()
    {
        return endings::apply_on(
            tx,
            corpus,
            &row,
            ending,
            observation,
            resolved,
            key,
        )
        .await;
    }
    let duration = observation
        .duration_ms
        .or(row.duration_ms.map(unsigned).transpose()?);
    let screen = row
        .channel_screen
        .map(serde_json::from_value::<ChannelScreen>)
        .transpose()?;
    let from_channel = row.channel_id.is_some() || screen.is_some();
    let channel_event =
        screen.map(|s| Uuid::new_v5(&s.occurrence, owner.as_bytes()));
    if let Some(screen) = screen
        && screen.shared
        && party_completion == channel_event
    {
        // A retired delivery can still finish its own ledger entry, but
        // cannot move a newer title or an inaccessible channel's bookmark.
        sqlx::query!(
            "UPDATE channels SET shared_position_ms=$3 WHERE id=$1 AND published_by IS NULL
             AND shared_progress AND (shared_run->>'occurrence')::uuid=$2
             AND EXISTS (SELECT 1 FROM readable_channels c WHERE c.owner_id=$4 AND c.id=$1)",
            screen.channel,screen.occurrence,signed(observation.position_ms)?,owner
        ).execute(&mut **tx).await?;
    }
    let records = screen.is_none_or(|s| s.record_history);
    let completes = records
        && observation.intent.qualifies_completion(
            observation.position_ms,
            duration,
            PostgresWatchStatusRepository::watch_policy(),
        );
    let mut ordinary_revision = 0;
    if !records {
        // Independent reruns and a second screen of an individual host
        // still acknowledge ordered native signals and close the delivery.
    } else if row.progress_policy == "ordinary" {
        let mut prepared = prepare_target_on(tx, corpus, resolved).await?;
        // Skip at a threshold cannot enter a legacy ratio-based projection.
        let skip_threshold =
            matches!(observation.intent, WatchObservationIntent::Skip)
                && WatchObservationIntent::Heartbeat.qualifies_completion(
                    observation.position_ms,
                    duration,
                    PostgresWatchStatusRepository::watch_policy(),
                );
        if !skip_threshold && !row.newer_resume {
            if from_channel {
                channel_progress_on(tx, true).await?;
            }
            if completes || row.completion_recorded {
                mark_ordinary_on(
                    tx,
                    owner,
                    &prepared,
                    observation.position_ms,
                    duration,
                )
                .await?;
            } else if let Some(duration) = duration {
                prepared.progress.position =
                    observation.position_ms as f32 / 1000.;
                prepared.progress.duration = duration as f32 / 1000.;
                PostgresWatchStatusRepository::apply_prepared_on(
                    tx, owner, &prepared, None,
                )
                .await?;
            }
            if from_channel {
                channel_progress_on(tx, false).await?;
            }
            ordinary_revision =
                bump_ordinary_on(tx, owner, key, None, Some(viewing)).await?;
        }
    } else if row.progress_policy == "independent" {
        let cursor = row
            .cursor_id
            .ok_or_else(|| conflict("watch_viewing_binding_changed"))?;
        let cycle = row
            .cursor_cycle
            .ok_or_else(|| conflict("watch_viewing_binding_changed"))?;
        sqlx::query!("INSERT INTO channel_item_progress(owner_id,cursor_id,cycle,canonical_media_key,viewing_id,position_ms,duration_ms,is_completed,revision) VALUES($1,$2,$3,$4,$5,$6,$7,$8,1) ON CONFLICT(owner_id,cursor_id,cycle,canonical_media_key) DO UPDATE SET viewing_id=EXCLUDED.viewing_id,position_ms=EXCLUDED.position_ms,duration_ms=COALESCE(EXCLUDED.duration_ms,channel_item_progress.duration_ms),is_completed=channel_item_progress.is_completed OR EXCLUDED.is_completed,revision=channel_item_progress.revision+1" ,owner,cursor,cycle,key.storage_key(),viewing,signed(observation.position_ms)?,duration.map(signed).transpose()?,completes).execute(&mut **tx).await?;
        sqlx::query!("UPDATE channel_shared_cursors SET revision=revision+1 WHERE owner_id=$1 AND cursor_id=$2" ,owner,cursor).execute(&mut **tx).await?;
    } else {
        return Err(conflict("watch_viewing_binding_changed"));
    }
    // Finishing a saved item on Resume and reusing the preceding sample
    // to pause/exit are not new viewing activity.
    // A shared screening belongs on this viewer's Resume shelf. A guest
    // following someone else's individual programme keeps their own shelf.
    let resume_channel = row
        .channel_id
        .or_else(|| screen.filter(|s| s.shared).map(|s| s.channel));
    if let Some(channel_id) = resume_channel
        && record_signal
        && row.event_sequence != Some(signed(observation.event_sequence)?)
    {
        record_channel_playback_on(tx, owner, channel_id).await?;
    }
    let mut applied = false;
    if completes && !row.completion_recorded {
        // Only the completion contribution is shared. A second screen still
        // closes its own viewing, advances its revision and earns its receipt.
        let event_id = channel_event
            .or(party_completion)
            .unwrap_or_else(Uuid::now_v7);
        applied=sqlx::query!("INSERT INTO watch_events(owner_id,event_id,canonical_media_key,media_id,kind,count_contribution,status_contribution,viewing_id) VALUES($1,$2,$3,$4,'completion',1,true,$5) ON CONFLICT DO NOTHING" ,owner,event_id,key.storage_key(),serde_json::to_value(media)?,viewing).execute(&mut **tx).await?.rows_affected()>0;
        if applied {
            project_on(tx, owner, key).await?;
        }
    }
    let revision=sqlx::query_scalar!("UPDATE watch_viewings SET local_engine_generation=$3,event_sequence=$4,position_ms=$5,duration_ms=COALESCE($6,duration_ms),completion_recorded=completion_recorded OR $7,playback_closed=$8,revision=revision+1 WHERE owner_id=$1 AND viewing_id=$2 RETURNING revision" ,owner,viewing,if record_signal {Some(signed(observation.local_engine_generation)?)} else {row.local_engine_generation},if record_signal {Some(signed(observation.event_sequence)?)} else {row.event_sequence},signed(observation.position_ms)?,duration.map(signed).transpose()?,completes,matches!(observation.intent,WatchObservationIntent::Eof | WatchObservationIntent::Stop)).fetch_one(&mut **tx).await?;
    Ok(ObservationResult {
        viewing_revision: unsigned(revision)?,
        ordinary_revision,
        completion_applied: applied,
        playback_closed: matches!(
            observation.intent,
            WatchObservationIntent::Eof | WatchObservationIntent::Stop
        ),
    })
}

impl PostgresWatchStatusRepository {
    async fn identified_tx(&self, corpus: &AuthorizedCorpus) -> Result<Tx<'_>> {
        let mut tx = self.pool.begin().await?;
        Self::lock_identified_on(&mut tx, corpus).await?;
        Ok(tx)
    }

    async fn lock_identified_on(
        tx: &mut Tx<'_>,
        corpus: &AuthorizedCorpus,
    ) -> Result<()> {
        Self::lock_watch_account(tx, corpus.account_id()).await?;
        let current = corpus_on(tx, corpus.account_id()).await?;
        if current.policy_revision() != corpus.policy_revision()
            || current.corpus_revision() != corpus.corpus_revision()
            || current.library_ids() != corpus.library_ids()
        {
            return Err(MediaError::NotFound("content access changed".into()));
        }
        Ok(())
    }
}

async fn open_ordinary_on(
    tx: &mut Tx<'_>,
    owner: Uuid,
    key: CanonicalMediaKey,
    device: Uuid,
) -> Result<Option<Uuid>> {
    Ok(sqlx::query_scalar!("SELECT viewing_id FROM watch_viewings WHERE owner_id=$1 AND canonical_media_key=$2 AND device_id=$3 AND channel_id IS NULL AND NOT playback_closed FOR UPDATE" ,owner,key.storage_key(),device).fetch_optional(&mut **tx).await?)
}

impl PostgresWatchStatusRepository {
    /// A party can start around a movie which already has an ordinary
    /// delivery. Capture its identity without resuming or reissuing playback.
    /// On a channel it has to belong to that very `play`.
    pub(crate) async fn current_ordinary_delivery(
        &self,
        corpus: &AuthorizedCorpus,
        device: Uuid,
        media: MediaID,
        play: Option<Uuid>,
    ) -> Result<Option<(Uuid, Uuid)>> {
        let mut tx = self.pool.begin().await?;
        Self::lock_identified_on(&mut tx, corpus).await?;
        let (resolved, key) = resolve_on(&mut tx, corpus, media).await?;
        let owner = corpus.account_id();
        let result = if let Some(id) =
            open_ordinary_on(&mut tx, owner, key, device).await?
        {
            let row = viewing_on(&mut tx, owner, id).await?;
            let screen: Option<ChannelScreen> = row
                .channel_screen
                .as_ref()
                .map(|value| serde_json::from_value(value.clone()))
                .transpose()?;
            let matches = screen.map(|s| s.occurrence) == play
                && resolved == media
                && row.media_id == serde_json::to_value(media)?;
            row.delivery_id
                .filter(|_| matches)
                .map(|delivery| (id, delivery))
        } else {
            None
        };
        tx.commit().await?;
        Ok(result)
    }
}

/// Apply an ordinary watch operation in the caller's transaction.
///
/// The caller must lock users and auth/device authority before channel mode or
/// this hook. Current corpus authority and the watch-account fence are checked
/// here, including receipt replay. Caller alone commits or rolls back; no pool
/// transaction or post-commit callback is created by this hook.
pub(crate) async fn begin_ordinary_viewing_in_transaction(
    tx: &mut Tx<'_>,
    corpus: &AuthorizedCorpus,
    device: Uuid,
    request: &BeginOrdinaryViewingRequest,
) -> Result<OrdinaryViewingBinding> {
    begin_screen_on(tx, corpus, device, request, None, None)
        .await
        .map(|(binding, _)| binding)
}

#[derive(Clone, Copy)]
struct SelectedFile {
    file_id: Uuid,
    ending: Option<OrdinaryEnding>,
}

async fn begin_screen_on(
    tx: &mut Tx<'_>,
    corpus: &AuthorizedCorpus,
    device: Uuid,
    request: &BeginOrdinaryViewingRequest,
    screen: Option<ChannelScreen>,
    selected: Option<SelectedFile>,
) -> Result<(OrdinaryViewingBinding, Option<OrdinaryEnding>)> {
    let policy = screen.map(serde_json::to_value).transpose()?;
    PostgresWatchStatusRepository::lock_identified_on(tx, corpus).await?;
    if let Some(screen) = screen.filter(|s| s.shared) {
        crate::database::repositories::channels::publication::prepare_playback(
            tx,
            corpus.account_id(),
            screen.channel,
        )
        .await?;
    }
    let (media, key) = resolve_on(tx, corpus, request.media_id).await?;
    let mut input =
        json!({"begin_ordinary_viewing":request,"device_id":device});
    // Only the selector is client input. A marker can arrive, disappear
    // or be edited between a committed start and its transport retry.
    let ending = selected.and_then(|file| file.ending);
    if let Some(file) = selected {
        if screen.is_some() {
            return Err(conflict("watch_ending_changed"));
        }
        if let Some(end) = ending
            && (end.file_id != file.file_id
                || !endings::current_cut_on(tx, media, end).await?)
        {
            return Err(conflict("watch_ending_changed"));
        }
        input["cue_file_id"] = json!(file.file_id);
    }
    if let Some(response) = receipt_on::<OrdinaryViewingBinding>(
        tx,
        corpus.account_id(),
        request.command_id,
        &input,
    )
    .await?
    {
        require_ready_on(tx, corpus.account_id()).await?;
        let current =
            viewing_on(tx, corpus.account_id(), response.viewing_id).await?;
        let pinned = current.ending();
        if current.delivery_id != Some(response.delivery_id)
            || response.media_id != media
            || response.canonical_media_key != key
            || current.playback_closed
            || current.expired
            || !current.current_watch_revision
            || (pinned.is_some()
                && pinned.map(OrdinaryEnding::source)
                    != ending.map(OrdinaryEnding::source))
            || (policy.is_some() && current.channel_screen != policy)
        {
            return Err(conflict("watch_receipt_reconcile_required"));
        }
        // A retry of an unbound start stays unbound even if the selected
        // file now has a map. Never grant a seek on its new clock.
        return Ok((response, pinned));
    }
    require_ready_on(tx, corpus.account_id()).await?;
    let owner = corpus.account_id();
    if request.intent == OrdinaryViewingStartIntent::ReplayFromBeginning
        && request.resume_viewing_id.is_some()
    {
        return Err(invalid("watch_replay_resume_conflict"));
    }
    let mut existing = if let Some(id) = request.resume_viewing_id {
        Some(id)
    } else {
        open_ordinary_on(tx, owner, key, device).await?
    };
    // Only a live viewing of the same presentation may rotate delivery.
    let mut pinned = ending;
    if let Some(id) = existing {
        let row = viewing_on(tx, owner, id).await?;
        if row.channel_id.is_some()
            || row.progress_policy != "ordinary"
            || row.canonical_media_key != key.storage_key()
            || row.playback_closed
        {
            return Err(conflict("watch_viewing_resume_unavailable"));
        }
        if row.device_id.is_some_and(|id| id != device) {
            return Err(conflict("watch_playback_owned_by_another_device"));
        }
        if row.channel_screen != policy
            || request.intent == OrdinaryViewingStartIntent::ReplayFromBeginning
            || row.ending().map(OrdinaryEnding::source)
                != ending.map(OrdinaryEnding::source)
            || row.expired
            || !row.current_watch_revision
            || (ending.is_some()
                && row.media_id != serde_json::to_value(media)?)
        {
            // An explicit recovery must rotate this exact viewing or fail.
            // Issuing a different one would create a receipt the recovering
            // player cannot install, even on an identical retry.
            if request.resume_viewing_id.is_some() {
                return Err(conflict("watch_viewing_resume_unavailable"));
            }
            endings::retire_on(tx, corpus, &row).await?;
            existing = None;
        } else {
            pinned = row.ending();
        }
    }
    if screen.is_none() {
        endings::retire_replaced_on(tx, corpus, device, existing).await?;
    }
    let viewing = existing.unwrap_or_else(Uuid::now_v7);
    // Capture the instant of admission after the account lock. A retried
    // start, file switch or delivery handoff retains the original ordering.
    sqlx::query!("INSERT INTO watch_viewings(owner_id,viewing_id,canonical_media_key,media_id,progress_policy,device_id,created_at) VALUES($1,$2,$3,$4,'ordinary',$5,clock_timestamp()) ON CONFLICT DO NOTHING" ,owner,viewing,key.storage_key(),serde_json::to_value(media)?,device).execute(&mut **tx).await?;
    let delivery = Uuid::now_v7();
    let revision=sqlx::query!("UPDATE watch_viewings SET media_id=$3,device_id=$4,delivery_id=$5,channel_screen=$6,server_generation=server_generation+1,revision=revision+1,delivery_revision=revision+1,local_engine_generation=NULL,event_sequence=NULL WHERE owner_id=$1 AND viewing_id=$2 RETURNING server_generation,revision" ,owner,viewing,serde_json::to_value(media)?,device,delivery,policy).fetch_one(&mut **tx).await?;
    if let Some(end) = pinned {
        endings::bind_on(tx, owner, viewing, end).await?;
    }
    let response = OrdinaryViewingBinding {
        version: 1,
        viewing_id: viewing,
        media_id: media,
        canonical_media_key: key,
        device_id: device,
        delivery_id: delivery,
        server_generation: unsigned(revision.server_generation.clone())?,
        revision: unsigned(revision.revision.clone())?,
        progress_policy: ChannelProgressPolicy::Ordinary,
    };
    store_receipt_on(tx, corpus, request.command_id, input, &response).await?;
    Ok((response, pinned))
}

/// Reconcile only a fresh first ordinary issuance with proven no native dispatch.
/// Services validates the original Full receiver/execution proof and captures
/// this request before calling, after users/auth/receiver/mode locks. Absence of
/// watch observations never establishes that proof. Caller alone commits this
/// fact atomically with its positive failure report; unknown effects stay open.
pub(crate) async fn cancel_unobserved_ordinary_in_transaction(
    tx: &mut Tx<'_>,
    corpus: &AuthorizedCorpus,
    request: &CancelUnobservedOrdinaryViewingRequest,
) -> Result<CancelUnobservedOrdinaryViewingReceipt> {
    if request.command_id.is_nil()
        || request.start_command_id.is_nil()
        || request.command_id == request.start_command_id
        || request.device_id.is_nil()
        || request.binding.version != 1
        || request.binding.device_id != request.device_id
        || request.binding.progress_policy != ChannelProgressPolicy::Ordinary
    {
        return Err(invalid("watch_cancellation_request_invalid"));
    }
    if request.dispatch_evidence
        != OrdinaryStartDispatchEvidence::NoDispatchProven
    {
        return Err(conflict("watch_no_dispatch_proof_required"));
    }
    PostgresWatchStatusRepository::lock_identified_on(tx, corpus).await?;
    let owner = corpus.account_id();
    let (media, key) = resolve_on(tx, corpus, request.binding.media_id).await?;
    if media != request.binding.media_id
        || key != request.binding.canonical_media_key
    {
        return Err(conflict("watch_start_receipt_mismatch"));
    }
    let start: Option<(Value, Value)> = sqlx::query!("SELECT request,response FROM watch_command_receipts WHERE owner_id=$1 AND command_id=$2",
        owner, request.start_command_id).fetch_optional(&mut **tx).await?.map(|r| (r.request, r.response));
    let (saved_request, saved_binding) =
        start.ok_or_else(|| conflict("watch_start_receipt_unavailable"))?;
    let original: BeginOrdinaryViewingRequest = serde_json::from_value(
        saved_request
            .get("begin_ordinary_viewing")
            .cloned()
            .ok_or_else(|| conflict("watch_start_receipt_mismatch"))?,
    )
    .map_err(|_| conflict("watch_start_receipt_mismatch"))?;
    if original.command_id != request.start_command_id
        || saved_request
            != json!({"begin_ordinary_viewing":original,"device_id":request.device_id})
        || saved_binding != serde_json::to_value(&request.binding)?
    {
        return Err(conflict("watch_start_receipt_mismatch"));
    }
    // Existing 053 guards retain this domain receipt without another schema.
    let input =
        json!({"playback_domain":{"cancel_unobserved_ordinary":request}});
    if let Some(receipt) =
        receipt_on(tx, owner, request.command_id, &input).await?
    {
        return Ok(receipt);
    }
    // Begin also reissues existing Resume viewings and clears their native fields.
    // Only first issuance (051 counters start at zero) proves no older observation.
    if original.resume_viewing_id.is_some()
        || request.binding.server_generation != 1
        || request.binding.revision != 1
        || request.initial_viewing_revision != 1
    {
        return Err(conflict("watch_unobserved_viewing_changed"));
    }
    let row = viewing_on(tx, owner, request.binding.viewing_id).await?;
    if row.channel_id.is_some()
        || row.cursor_id.is_some()
        || row.cursor_cycle.is_some()
        || row.progress_policy != "ordinary"
        || row.canonical_media_key != key.storage_key()
        || row.media_id != serde_json::to_value(media)?
        || row.device_id != Some(request.device_id)
        || row.delivery_id != Some(request.binding.delivery_id)
        || row.server_generation != 1
        || row.delivery_revision != 1
        || row.revision != 1
        || row.local_engine_generation.is_some()
        || row.event_sequence.is_some()
        || row.position_ms != 0
        || row.duration_ms.is_some()
        || row.completion_recorded
        || row.playback_closed
    {
        return Err(conflict("watch_unobserved_viewing_changed"));
    }
    let revision: i64 = sqlx::query_scalar!("UPDATE watch_viewings SET playback_closed=true,delivery_id=NULL,server_generation=server_generation+1,revision=revision+1 WHERE owner_id=$1 AND viewing_id=$2 AND revision=$3 AND delivery_id=$4 RETURNING revision",
        owner, row.viewing_id, row.revision, request.binding.delivery_id).fetch_one(&mut **tx).await?;
    let receipt = CancelUnobservedOrdinaryViewingReceipt {
        command_id: request.command_id,
        start_command_id: request.start_command_id,
        viewing_id: row.viewing_id,
        device_id: request.device_id,
        delivery_id: request.binding.delivery_id,
        server_generation: request.binding.server_generation,
        delivery_revision: request.binding.revision,
        closed_viewing_revision: unsigned(revision)?,
    };
    store_receipt_on(tx, corpus, request.command_id, input, &receipt).await?;
    Ok(receipt)
}

/// Apply an ordinary watch operation in the caller's transaction.
///
/// The caller must lock users and auth/device authority before channel mode or
/// this hook. Current corpus authority and the watch-account fence are checked
/// here, including receipt replay. Caller alone commits or rolls back; no pool
/// transaction or post-commit callback is created by this hook.
pub(crate) async fn observe_ordinary_viewing_in_transaction(
    tx: &mut Tx<'_>,
    corpus: &AuthorizedCorpus,
    device: Uuid,
    viewing: Uuid,
    request: &OrdinaryViewingObservationRequest,
) -> Result<OrdinaryViewingReceipt> {
    observe_ordinary_on(tx, corpus, device, viewing, request, None).await
}

async fn observe_ordinary_on(
    tx: &mut Tx<'_>,
    corpus: &AuthorizedCorpus,
    device: Uuid,
    viewing: Uuid,
    request: &OrdinaryViewingObservationRequest,
    party: Option<(PostgresChannelRepository, PartyRegistration)>,
) -> Result<OrdinaryViewingReceipt> {
    PostgresWatchStatusRepository::lock_identified_on(tx, corpus).await?;
    let party = party.and_then(|(repo, registration)| {
        registration().map(|event| (repo, event))
    });
    let owner = corpus.account_id();
    let input = json!({"ordinary_observation":request,"device_id":device,"viewing_id":viewing});
    // Current authority must be checked even for a historical receipt.
    let (_, key) = resolve_on(tx, corpus, request.binding.media_id).await?;
    if let Some(response) =
        receipt_on(tx, owner, request.command_id, &input).await?
    {
        return Ok(response);
    }
    require_ready_on(tx, owner).await?;
    let row = viewing_on(tx, owner, viewing).await?;
    if request.binding.version != 1
        || request.binding.progress_policy != ChannelProgressPolicy::Ordinary
        || row.channel_id.is_some()
        || request.binding.viewing_id != viewing
        || request.binding.device_id != device
        || request.binding.canonical_media_key != key
        || row.canonical_media_key != key.storage_key()
        || request.binding.revision != unsigned(row.delivery_revision)?
        || serde_json::to_value(request.binding.media_id)? != row.media_id
        || request.expected_viewing_revision != unsigned(row.revision)?
    {
        return Err(conflict("watch_viewing_binding_changed"));
    }
    let screen = row
        .channel_screen
        .as_ref()
        .map(|value| serde_json::from_value::<ChannelScreen>(value.clone()))
        .transpose()?;
    let result = observe_bound_on(
        tx,
        corpus,
        row,
        &ConfirmedObservation {
            device_id: device,
            delivery_id: request.binding.delivery_id,
            server_generation: request.binding.server_generation,
            local_engine_generation: request.local_engine_generation,
            event_sequence: request.event_sequence,
            position_ms: request.position_ms,
            duration_ms: request.duration_ms,
            intent: match request.terminal {
                OrdinaryViewingTerminal::Heartbeat => {
                    WatchObservationIntent::Heartbeat
                }
                OrdinaryViewingTerminal::Eof => WatchObservationIntent::Eof,
                OrdinaryViewingTerminal::Stop => WatchObservationIntent::Stop,
            },
        },
        party.as_ref().map(|(_, event)| *event),
    )
    .await?;
    if let Some((repo, event)) = party
        && let Some(screen) = screen
        && screen.private_room.is_some()
        && event == Uuid::new_v5(&screen.occurrence, owner.as_bytes())
    {
        repo.checkpoint_private_on(tx, corpus, screen, request)
            .await?;
    }
    let response = OrdinaryViewingReceipt {
        command_id: request.command_id,
        viewing_id: viewing,
        accepted_event_sequence: request.event_sequence,
        viewing_revision: result.viewing_revision,
        ordinary_watch_revision: result.ordinary_revision,
        global_watch_revision: watch_revision_on(tx, owner).await?,
        completion_applied: result.completion_applied,
        playback_closed: result.playback_closed,
    };
    store_receipt_on(tx, corpus, request.command_id, input, &response).await?;
    Ok(response)
}

impl PostgresWatchStatusRepository {
    pub(crate) async fn begin_screen(
        &self,
        corpus: &AuthorizedCorpus,
        device: Uuid,
        request: &BeginOrdinaryViewingRequest,
        screen: Option<ChannelScreen>,
    ) -> Result<OrdinaryViewingBinding> {
        use super::super::transaction_retry::{
            TransactionIsolation, retry_transaction,
        };
        retry_transaction(
            &self.pool,
            TransactionIsolation::ReadCommitted,
            "watch_retry",
            |tx| {
                let corpus = corpus.clone();
                let request = request.clone();
                Box::pin(async move {
                    begin_screen_on(tx, &corpus, device, &request, screen, None)
                        .await
                        .map(|(binding, _)| binding)
                })
            },
        )
        .await
    }
    pub(crate) async fn observe_ordinary_with_completion(
        &self,
        corpus: &AuthorizedCorpus,
        device: Uuid,
        viewing: Uuid,
        request: &OrdinaryViewingObservationRequest,
        completion: Option<PartyRegistration>,
    ) -> Result<OrdinaryViewingReceipt> {
        use super::super::transaction_retry::{
            TransactionIsolation, retry_transaction,
        };
        retry_transaction(
            &self.pool,
            if completion.is_some() {
                // A channel checkpoint composes the source-aware channel
                // reducer in the same snapshot as this decoder receipt.
                TransactionIsolation::RepeatableRead
            } else {
                TransactionIsolation::ReadCommitted
            },
            "watch_retry",
            |tx| {
                let corpus = corpus.clone();
                let request = request.clone();
                let party = completion.clone().map(|event| {
                    (PostgresChannelRepository::new(self.pool.clone()), event)
                });
                Box::pin(async move {
                    observe_ordinary_on(
                        tx, &corpus, device, viewing, &request, party,
                    )
                    .await
                })
            },
        )
        .await
    }
}

#[async_trait]
impl IdentifiedWatchStatusRepository for PostgresWatchStatusRepository {
    async fn query_global_watch_authorized(
        &self,
        corpus: &AuthorizedCorpus,
        query: &GlobalWatchQuery,
    ) -> Result<GlobalWatchResponse> {
        if query.version != GLOBAL_WATCH_VERSION {
            return Err(conflict("watch_upgrade_required"));
        }
        if query.media_ids.len() > GLOBAL_WATCH_MAX_TARGETS {
            return Err(invalid("watch_target_limit_exceeded"));
        }
        let mut tx = self.identified_tx(corpus).await?;
        require_ready_on(&mut tx, corpus.account_id()).await?;
        let mut items = Vec::new();
        for media in &query.media_ids {
            let (media, key) = resolve_on(&mut tx, corpus, *media).await?;
            items.push(
                global_item_on(&mut tx, corpus.account_id(), media, key)
                    .await?,
            );
        }
        let response = GlobalWatchResponse {
            version: GLOBAL_WATCH_VERSION,
            items,
            watch_revision: watch_revision_on(&mut tx, corpus.account_id())
                .await?,
        };
        tx.commit().await?;
        Ok(response)
    }
    async fn begin_ordinary_viewing_authorized(
        &self,
        corpus: &AuthorizedCorpus,
        device: Uuid,
        request: &BeginOrdinaryViewingRequest,
    ) -> Result<OrdinaryViewingBinding> {
        self.begin_screen(corpus, device, request, None).await
    }
    async fn observe_ordinary_viewing_authorized(
        &self,
        corpus: &AuthorizedCorpus,
        device: Uuid,
        viewing: Uuid,
        request: &OrdinaryViewingObservationRequest,
    ) -> Result<OrdinaryViewingReceipt> {
        self.observe_ordinary_with_completion(
            corpus, device, viewing, request, None,
        )
        .await
    }
    async fn apply_watch_command_authorized(
        &self,
        corpus: &AuthorizedCorpus,
        request: &WatchCommandRequest,
    ) -> Result<WatchCommandResponse> {
        if request.version != WATCH_COMMAND_VERSION {
            return Err(conflict("watch_upgrade_required"));
        }
        let mut tx = self.identified_tx(corpus).await?;
        let owner = corpus.account_id();
        let input = json!({"watch_command":request});
        // Derive the locator from the original event for Undo, then authorize it.
        let media = match request.command {
            WatchCommand::MarkWatched { media_id, .. }
            | WatchCommand::MarkUnwatched { media_id, .. } => media_id,
            WatchCommand::Undo { action_id } => {
                let value=sqlx::query_scalar!("SELECT media_id FROM watch_events WHERE owner_id=$1 AND event_id=$2 AND kind IN ('manual_watched','manual_unwatched')" ,owner,action_id).fetch_optional(&mut *tx).await?.ok_or_else(||conflict("watch_undo_unavailable"))?;
                serde_json::from_value(value)?
            }
        };
        let prepared = prepare_target_on(&mut tx, corpus, media).await?;
        let key = prepared
            .canonical_key
            .ok_or_else(|| conflict("channel_source_identity_unavailable"))?;
        if let Some(response) =
            receipt_on(&mut tx, owner, request.command_id, &input).await?
        {
            return Ok(response);
        }
        require_ready_on(&mut tx, owner).await?;
        let action = Uuid::now_v7();
        let mut undone = None;
        let count_delta;
        let mut ordinary_revision = 0;
        match request.command {
            WatchCommand::MarkWatched {
                expected_revision, ..
            }
            | WatchCommand::MarkUnwatched {
                expected_revision, ..
            } => {
                let current =
                    global_item_on(&mut tx, owner, media, key).await?;
                let watched =
                    matches!(request.command, WatchCommand::MarkWatched { .. });
                if current.revision != expected_revision {
                    // A Stop/EOF or expiry can win the Finish race. Reconcile
                    // only the very next revision of the same mapped viewing.
                    // Never count it twice or present it as a manual Undo.
                    if watched
                        && current.is_watched
                        && expected_revision.checked_add(1)
                            == Some(current.revision)
                        && let Some(event) = sqlx::query_scalar!(
                            r#"SELECT e.event_id FROM user_global_watch_state g
                               JOIN watch_events e ON e.owner_id=g.owner_id
                                 AND e.event_id=g.latest_status_event_id AND e.kind='completion'
                               JOIN watch_ordinary_mutations m ON m.owner_id=g.owner_id
                                 AND m.canonical_media_key=g.canonical_media_key
                                 AND m.last_viewing_id=e.viewing_id
                               JOIN watch_viewings v ON v.owner_id=g.owner_id AND v.viewing_id=e.viewing_id
                               WHERE g.owner_id=$1 AND g.canonical_media_key=$2 AND v.media_id=$3
                                 AND v.ending_file_id IS NOT NULL AND v.playback_closed AND v.completion_recorded"#,
                            owner, key.storage_key(), serde_json::to_value(media)?
                        )
                        .fetch_optional(&mut *tx)
                        .await?
                    {
                        let response = WatchCommandResponse {
                            command_id: request.command_id,
                            action_id: event,
                            undone_action_id: None,
                            items: vec![current],
                            ordinary_watch_revision: 0,
                            count_delta: 0,
                            committed: true,
                        };
                        store_receipt_on(
                            &mut tx, corpus, request.command_id, input, &response,
                        )
                        .await?;
                        tx.commit().await?;
                        return Ok(response);
                    }
                    return Err(conflict("watch_revision_changed"));
                }
                let before = snapshot_on(&mut tx, owner, &prepared).await?;
                // A manual decision supersedes any unclosed mapped sample.
                // The compensating event can restore its snapshot, never
                // the old delivery's authority to publish further reports.
                sqlx::query!(
                    r#"UPDATE watch_viewings SET playback_closed=true,revision=revision+1
                       WHERE owner_id=$1 AND canonical_media_key=$2 AND ending_file_id IS NOT NULL
                         AND NOT playback_closed"#,
                    owner,
                    key.storage_key()
                )
                .execute(&mut *tx)
                .await?;
                if watched {
                    mark_ordinary_on(&mut tx, owner, &prepared, 0, None)
                        .await?;
                } else {
                    clear_ordinary_on(&mut tx, owner, &prepared).await?;
                }
                ordinary_revision =
                    bump_ordinary_on(&mut tx, owner, key, Some(action), None)
                        .await?;
                sqlx::query!("INSERT INTO watch_events(owner_id,event_id,canonical_media_key,media_id,kind,count_contribution,status_contribution,command_id,ordinary_before,ordinary_after_revision) VALUES($1,$2,$3,$4,$5,$6,$7,$8,$9,$10)" ,owner,action,key.storage_key(),serde_json::to_value(media)?,if watched {"manual_watched"}else{"manual_unwatched"},if watched {1i16}else{0i16},watched,request.command_id,serde_json::to_value(before)?,signed(ordinary_revision)?).execute(&mut *tx).await?;
                count_delta = if watched { 1 } else { 0 };
            }
            WatchCommand::Undo { action_id } => {
                let original=sqlx::query!("SELECT kind,count_contribution,undone_by,ordinary_before,ordinary_after_revision FROM watch_events WHERE owner_id=$1 AND event_id=$2 FOR UPDATE" ,owner,action_id).fetch_one(&mut *tx).await?;
                if let Some(already) = original.undone_by.clone() {
                    // A distinct command can reconcile the one compensation, never apply it twice.
                    let response = WatchCommandResponse {
                        command_id: request.command_id,
                        action_id: already,
                        undone_action_id: Some(action_id),
                        items: vec![
                            global_item_on(&mut tx, owner, media, key).await?,
                        ],
                        ordinary_watch_revision: 0,
                        count_delta: 0,
                        committed: true,
                    };
                    store_receipt_on(
                        &mut tx,
                        corpus,
                        request.command_id,
                        input,
                        &response,
                    )
                    .await?;
                    tx.commit().await?;
                    return Ok(response);
                }
                count_delta = -(original.count_contribution.clone() as i64);
                undone = Some(action_id);
                sqlx::query!("INSERT INTO watch_events(owner_id,event_id,canonical_media_key,media_id,kind,count_contribution,undo_of,command_id) VALUES($1,$2,$3,$4,'undo',0,$5,$6)" ,owner,action,key.storage_key(),serde_json::to_value(media)?,action_id,request.command_id).execute(&mut *tx).await?;
                sqlx::query!("UPDATE watch_events SET undone_by=$3 WHERE owner_id=$1 AND event_id=$2" ,owner,action_id,action).execute(&mut *tx).await?;
                let mutation=sqlx::query!("SELECT revision,last_action_id FROM watch_ordinary_mutations WHERE owner_id=$1 AND canonical_media_key=$2" ,owner,key.storage_key()).fetch_optional(&mut *tx).await?;
                if mutation.is_some_and(|r| {
                    r.last_action_id.clone() == Some(action_id)
                        && Some(r.revision.clone())
                            == original.ordinary_after_revision
                }) {
                    let before: OrdinarySnapshot = serde_json::from_value(
                        original.ordinary_before.clone().ok_or_else(|| {
                            conflict("watch_undo_snapshot_unavailable")
                        })?,
                    )?;
                    restore_ordinary_on(&mut tx, owner, &prepared, before)
                        .await?;
                    ordinary_revision = bump_ordinary_on(
                        &mut tx,
                        owner,
                        key,
                        Some(action),
                        None,
                    )
                    .await?;
                }
            }
        }
        project_on(&mut tx, owner, key).await?;
        let response = WatchCommandResponse {
            command_id: request.command_id,
            action_id: action,
            undone_action_id: undone,
            items: vec![global_item_on(&mut tx, owner, media, key).await?],
            ordinary_watch_revision: ordinary_revision,
            count_delta,
            committed: true,
        };
        store_receipt_on(&mut tx, corpus, request.command_id, input, &response)
            .await?;
        tx.commit().await?;
        Ok(response)
    }
}

/// Canonical status hook for legacy explicit actions. Availability is not a
/// requirement for marking an authorized catalog item watched/unwatched.
/// Missing provider identity keeps old ordinary behavior without guessing a key.
pub(crate) async fn legacy_raw_on(
    tx: &mut Tx<'_>,
    corpus: &AuthorizedCorpus,
    raw: Uuid,
    kind: Option<VideoMediaType>,
    watched: Option<bool>,
) -> Result<()> {
    let libraries =
        corpus.library_ids().iter().map(|l| l.0).collect::<Vec<_>>();
    let rows=sqlx::query!(r#"WITH target AS(SELECT COALESCE(f.media_id,$1) id FROM (VALUES(1)) x(n) LEFT JOIN media_files f ON f.id=$1)
        SELECT mr.id AS "id!",'movie'::text AS "kind!",mr.tmdb_id AS "provider_id?",mr.local_watch_id AS "local_id?",0::smallint AS "season!",0::smallint AS "episode!" FROM movie_references mr JOIN target t ON t.id=mr.id
        WHERE mr.library_id=ANY($2) AND ($3::text IS NULL OR $3='movie')
        UNION ALL SELECT er.id,'episode',er.tmdb_series_id,s.local_watch_id,er.season_number,er.episode_number FROM episode_references er JOIN target t ON t.id=er.id
        JOIN series s ON s.id=er.series_id AND (er.tmdb_series_id=s.tmdb_id OR (s.local_watch_id IS NOT NULL AND s.tmdb_id IS NULL AND er.tmdb_series_id IS NULL))
        WHERE s.library_id=ANY($2) AND ($3::text IS NULL OR $3='episode')"# ,raw,&libraries,kind.map(|k|k.to_string().to_ascii_lowercase())).fetch_all(&mut **tx).await?;
    if rows.len() != 1 {
        return Ok(());
    }
    let r = &rows[0];
    let Some((provider, id)) =
        ferrex_model::channels::CanonicalProvider::resolve(
            r.provider_id,
            r.local_id,
        )
    else {
        return Ok(());
    };
    let season: i16 = r.season.clone();
    let episode: i16 = r.episode.clone();
    if season < 0 || episode < 0 {
        return Ok(());
    }
    let (media, key) = if r.kind.clone() == "movie" {
        (
            MediaID::Movie(MovieID(r.id.clone())),
            CanonicalMediaKey::Movie {
                provider,
                movie_id: id,
            },
        )
    } else {
        (
            MediaID::Episode(EpisodeID(r.id.clone())),
            CanonicalMediaKey::Episode {
                provider,
                series_id: id,
                season_number: season as u16,
                episode_number: episode as u16,
            },
        )
    };
    bump_ordinary_on(tx, corpus.account_id(), key, None, None).await?;
    if watched == Some(false)
        && (matches!(media, MediaID::Movie(_)) || r.provider_id.is_none())
    {
        clear_uuid_resume_on(tx, corpus.account_id(), media, &[raw, r.id])
            .await?;
    }
    if let Some(watched) = watched {
        legacy_status_on(tx, corpus.account_id(), media, key, watched).await?;
    }
    Ok(())
}
pub(crate) async fn legacy_episode_on(
    tx: &mut Tx<'_>,
    corpus: &AuthorizedCorpus,
    key: &EpisodeKey,
    watched: Option<bool>,
) -> Result<()> {
    let libraries =
        corpus.library_ids().iter().map(|l| l.0).collect::<Vec<_>>();
    let media=sqlx::query_scalar!("SELECT er.id FROM episode_references er JOIN series s ON s.id=er.series_id AND s.tmdb_id=er.tmdb_series_id WHERE s.library_id=ANY($1) AND er.tmdb_series_id=$2 AND er.season_number=$3 AND er.episode_number=$4 ORDER BY er.id LIMIT 1" ,&libraries,signed(key.tmdb_series_id)?,i16::try_from(key.season_number).map_err(|_|invalid("watch_episode_bounds"))?,i16::try_from(key.episode_number).map_err(|_|invalid("watch_episode_bounds"))?).fetch_optional(&mut **tx).await?;
    if let Some(id) = media {
        legacy_raw_on(tx, corpus, id, Some(VideoMediaType::Episode), watched)
            .await?;
    }
    Ok(())
}
pub(crate) async fn legacy_series_on(
    tx: &mut Tx<'_>,
    corpus: &AuthorizedCorpus,
    series: u64,
    watched: bool,
) -> Result<()> {
    let libraries =
        corpus.library_ids().iter().map(|l| l.0).collect::<Vec<_>>();
    let ids=sqlx::query_scalar!("SELECT DISTINCT ON(er.tmdb_series_id,er.season_number,er.episode_number) er.id FROM episode_references er JOIN series s ON s.id=er.series_id AND s.tmdb_id=er.tmdb_series_id WHERE s.library_id=ANY($1) AND er.tmdb_series_id=$2 ORDER BY er.tmdb_series_id,er.season_number,er.episode_number,er.id LIMIT 100001" ,&libraries,signed(series)?).fetch_all(&mut **tx).await?;
    if ids.len() > 100_000 {
        return Err(conflict("watch_target_limit_exceeded"));
    }
    for id in ids {
        legacy_raw_on(
            tx,
            corpus,
            id,
            Some(VideoMediaType::Episode),
            Some(watched),
        )
        .await?;
    }
    Ok(())
}

/// Finite Restart identity is its persisted lineup ID, not a retry or delivery.
pub(crate) async fn finite_viewing_on(
    tx: &mut Tx<'_>,
    corpus: &AuthorizedCorpus,
    session: &crate::api::types::channels::ChannelSession,
    ticket: &ferrex_model::channels::ChannelPlaybackTicket,
    device: Uuid,
) -> Result<Option<Uuid>> {
    let ready=sqlx::query_scalar!("SELECT global_watch_ready FROM catalog_index_watch_sequence WHERE account_id=$1",corpus.account_id()).fetch_one(&mut **tx).await?;
    if !ready {
        return Ok(None);
    } // Preserve finite legacy playback without exact rewatch claims.
    let prepared = prepare_target_on(tx, corpus, ticket.media_id).await?;
    let Some(key) = prepared.canonical_key else {
        return Ok(None);
    };
    let owner = corpus.account_id();
    let id=sqlx::query_scalar!("SELECT viewing_id FROM watch_viewings WHERE owner_id=$1 AND finite_session_id=$2 AND finite_lineup_id=$3 AND finite_occurrence_id=$4" ,owner,session.id,session.lineup.id,ticket.occurrence_id).fetch_optional(&mut **tx).await?.unwrap_or_else(Uuid::now_v7);
    if let Ok(row) = viewing_on(tx, owner, id).await {
        if row.delivery_id == Some(ticket.directive_id)
            && row.server_generation == signed(ticket.server_generation)?
            && !row.playback_closed
        {
            return Ok(Some(id));
        }
    }
    bind_channel_viewing_on(
        tx,
        owner,
        &ChannelViewingTarget {
            viewing_id: id,
            media_id: ticket.media_id,
            canonical_key: key,
            policy: ChannelProgressPolicy::Ordinary,
            channel_id: session.channel_id,
            cursor_id: None,
            cursor_cycle: None,
            finite_identity: Some((
                session.id,
                session.lineup.id,
                ticket.occurrence_id,
            )),
        },
        device,
        ticket.directive_id,
        ticket.server_generation,
    )
    .await?;
    Ok(Some(id))
}

/// Strict identified finite lookup: no creation, resume, or rebind fallback.
pub(crate) async fn open_finite_viewing_on(
    tx: &mut Tx<'_>,
    owner: Uuid,
    session: &crate::api::types::channels::ChannelSession,
    ticket: &ferrex_model::channels::ChannelPlaybackTicket,
    device: Uuid,
) -> Result<ViewingRow> {
    let id: Option<Uuid> = sqlx::query_scalar!(
        "SELECT viewing_id FROM watch_viewings WHERE owner_id=$1 AND finite_session_id=$2 AND finite_lineup_id=$3 AND finite_occurrence_id=$4 FOR UPDATE",
        owner, session.id, session.lineup.id, ticket.occurrence_id)
        .fetch_optional(&mut **tx).await?;
    let row = viewing_on(
        tx,
        owner,
        id.ok_or_else(|| conflict("playback_domain_unsupported"))?,
    )
    .await?;
    if row.playback_closed
        || row.channel_id != Some(session.channel_id)
        || row.progress_policy != "ordinary"
        || row.cursor_id.is_some()
        || row.media_id != serde_json::to_value(ticket.media_id)?
        || row.device_id != Some(device)
        || row.delivery_id != Some(ticket.directive_id)
        || row.server_generation != signed(ticket.server_generation)?
    {
        return Err(conflict("playback_domain_unsupported"));
    }
    Ok(row)
}

/// Revoke execution without closing/counting the open viewing.
pub(crate) async fn suspend_viewing_on(
    tx: &mut Tx<'_>,
    owner: Uuid,
    id: Uuid,
) -> Result<()> {
    let row = viewing_on(tx, owner, id).await?;
    if row.playback_closed {
        return Err(conflict("playback_domain_superseded"));
    }
    sqlx::query!("UPDATE watch_viewings SET delivery_id=NULL,server_generation=server_generation+1,revision=revision+1,local_engine_generation=NULL,event_sequence=NULL WHERE owner_id=$1 AND viewing_id=$2",
        owner, id).execute(&mut **tx).await?;
    Ok(())
}

/// At transfer commit, supersede a different suspended ordinary viewing of
/// this title on the destination. Keep its observations and device attribution;
/// closing this playback slot does not record completion or invent a Stop.
/// Callers have already established source quiescence and destination authority.
pub(crate) async fn supersede_inactive_ordinary_slot_on(
    tx: &mut Tx<'_>,
    owner: Uuid,
    incoming_viewing: Uuid,
    destination: Uuid,
) -> Result<()> {
    let incoming = viewing_on(tx, owner, incoming_viewing).await?;
    if incoming.playback_closed {
        return Err(conflict("playback_domain_superseded"));
    }
    if incoming.channel_id.is_some() {
        return Ok(());
    }
    let existing: Option<(Uuid, Option<Uuid>)> = sqlx::query!("SELECT viewing_id,delivery_id FROM watch_viewings WHERE owner_id=$1 AND device_id=$2 AND canonical_media_key=$3 AND channel_id IS NULL AND NOT playback_closed AND viewing_id<>$4 FOR UPDATE",
        owner, destination, &incoming.canonical_media_key, incoming_viewing).fetch_optional(&mut **tx).await?.map(|r| (r.viewing_id, r.delivery_id));
    if let Some((viewing, delivery)) = existing {
        // A domain ownership move cannot silently replace a live executor.
        if delivery.is_some() {
            return Err(conflict("playback_domain_superseded"));
        }
        sqlx::query!("UPDATE watch_viewings SET playback_closed=true,revision=revision+1 WHERE owner_id=$1 AND viewing_id=$2",
            owner, viewing).execute(&mut **tx).await?;
    }
    Ok(())
}

/// One nonterminal ownership/delivery rotation. Immutable viewing identity stays.
pub(crate) async fn rotate_delivery_on(
    tx: &mut Tx<'_>,
    owner: Uuid,
    id: Uuid,
    device: Uuid,
    generation: Option<u64>,
) -> Result<ViewingRow> {
    let row = viewing_on(tx, owner, id).await?;
    if row.playback_closed {
        return Err(conflict("playback_domain_unsupported"));
    }
    let generation = generation.map(signed).transpose()?.unwrap_or(
        row.server_generation
            .checked_add(1)
            .ok_or_else(|| conflict("watch_counter_exhausted"))?,
    );
    if generation <= row.server_generation {
        return Err(conflict("playback_domain_superseded"));
    }
    sqlx::query!("UPDATE watch_viewings SET device_id=$3,delivery_id=$4,server_generation=$5,delivery_revision=revision+1,revision=revision+1,local_engine_generation=NULL,event_sequence=NULL WHERE owner_id=$1 AND viewing_id=$2",
        owner, id, device, Uuid::now_v7(), generation).execute(&mut **tx).await?;
    viewing_on(tx, owner, id).await
}

/// Existing channel issuance does not expose a row revision; capture it explicitly.
pub(crate) async fn acknowledge_channel_issue_on(
    tx: &mut Tx<'_>,
    owner: Uuid,
    id: Uuid,
) -> Result<ViewingRow> {
    sqlx::query!("UPDATE watch_viewings SET delivery_revision=revision+1,revision=revision+1 WHERE owner_id=$1 AND viewing_id=$2 AND NOT playback_closed AND delivery_id IS NOT NULL",
        owner, id).execute(&mut **tx).await?;
    viewing_on(tx, owner, id).await
}
