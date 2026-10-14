//! Accepted Skip facts and permission-safe reads. Played admission stays gated.
use super::*;
use crate::database::repositories::collections::channel_source::corpus_on;
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};

#[derive(Clone)]
pub(super) struct SkipScope {
    channel: Uuid,
    kind: &'static str,
    session: Uuid,
    lineup: Option<Uuid>,
    occurrence: Uuid,
    viewing: Option<Uuid>,
    turn: Option<Uuid>,
    source: Option<Uuid>,
    canonical: Option<String>,
    media: MediaID,
}
pub(super) fn personal_skip(
    stored: &personal::StoredPersonal,
) -> Result<SkipScope> {
    let turn = stored
        .session
        .current_turn
        .as_ref()
        .ok_or_else(|| conflict("channel_turn_missing"))?;
    let item = turn
        .items
        .get(stored.session.item_index as usize)
        .ok_or_else(|| conflict("channel_turn_corrupt"))?;
    Ok(SkipScope {
        channel: stored.definition.id,
        kind: "personal",
        session: stored.session.id,
        lineup: None,
        occurrence: item.occurrence_id,
        viewing: Some(item.viewing_id),
        turn: Some(turn.turn_id),
        source: Some(turn.source_id),
        canonical: Some(item.canonical_media_key.storage_key()),
        media: item.media_id,
    })
}
pub(super) async fn finite_skip(
    tx: &mut Transaction<'_, Postgres>,
    owner: Uuid,
    stored: &StoredChannel,
    ticket: &ChannelPlaybackTicket,
) -> Result<SkipScope> {
    let item = stored
        .session
        .lineup
        .entries
        .get(stored.session.cursor)
        .ok_or_else(|| conflict("channel_occurrence_missing"))?;
    if item.occurrence_id != ticket.occurrence_id {
        return Err(conflict("channel_ticket_mismatch"));
    }
    let viewer:Option<(Uuid,String)>=sqlx::query_as("SELECT viewing_id,canonical_media_key FROM watch_viewings WHERE owner_id=$1 AND channel_id=$2 AND finite_session_id=$3 AND finite_lineup_id=$4 AND finite_occurrence_id=$5")
        .bind(owner).bind(stored.definition.id).bind(stored.session.id).bind(stored.session.lineup.id).bind(item.occurrence_id).fetch_optional(&mut **tx).await?;
    let (viewing, canonical) =
        viewer.map_or((None, None), |(id, key)| (Some(id), Some(key)));
    Ok(SkipScope {
        channel: stored.definition.id,
        kind: "finite",
        session: stored.session.id,
        lineup: Some(stored.session.lineup.id),
        occurrence: item.occurrence_id,
        viewing,
        turn: None,
        source: None,
        canonical,
        media: item.media_id,
    })
}
/// Call only after canonical validation and raw receipt persistence, before commit.
pub(super) async fn append_skip_on(
    tx: &mut Transaction<'_, Postgres>,
    owner: Uuid,
    command: Uuid,
    scope: &SkipScope,
) -> Result<()> {
    sqlx::query("INSERT INTO channel_activity_facts(owner_id,channel_id,event_id,kind,channel_kind,session_id,lineup_id,occurrence_id,viewing_id,turn_id,source_id,canonical_media_key,media_id,channel_command_id) VALUES($1,$2,$3,'skipped',$4,$5,$6,$7,$8,$9,$10,$11,$12,$13) ON CONFLICT DO NOTHING")
        .bind(owner).bind(scope.channel).bind(Uuid::now_v7()).bind(scope.kind).bind(scope.session).bind(scope.lineup).bind(scope.occurrence).bind(scope.viewing).bind(scope.turn).bind(scope.source).bind(&scope.canonical).bind(serde_json::to_value(scope.media)?).bind(command).execute(&mut **tx).await?;
    Ok(())
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Cursor {
    owner: Uuid,
    channel: Uuid,
    upper: i64,
    before: i64,
}
#[derive(sqlx::FromRow)]
struct Fact {
    event_id: Uuid,
    event_order: i64,
    recorded_at_ms: i64,
    kind: String,
    occurrence_id: Uuid,
    viewing_id: Option<Uuid>,
    turn_id: Option<Uuid>,
    source_id: Option<Uuid>,
    media_id: Value,
    canonical_media_key: Option<String>,
}
impl PostgresChannelRepository {
    pub async fn channel_activity(
        &self,
        owner: Uuid,
        channel: Uuid,
        query: SelectionActivityQueryV1,
    ) -> Result<ChannelActivityPageV1> {
        independent_selection::validate_query(
            &query,
            CHANNEL_ACTIVITY_VERSION,
            true,
        )?;
        let limit = query.limit.unwrap_or(20) as usize;
        let mut tx = self.source_transaction().await?;
        let corpus = corpus_on(&mut tx, owner).await?;
        let owned: bool = sqlx::query_scalar(
            "SELECT EXISTS(SELECT 1 FROM channels WHERE owner_id=$1 AND id=$2)",
        )
        .bind(owner)
        .bind(channel)
        .fetch_one(&mut *tx)
        .await?;
        if !owned {
            return Err(not_found());
        }
        let (upper, before) = if let Some(cursor) = query.cursor {
            if cursor.len() > 2048 {
                return Err(conflict("channel_reconcile_required"));
            }
            let cursor: Cursor = serde_json::from_slice(
                &URL_SAFE_NO_PAD
                    .decode(cursor)
                    .map_err(|_| conflict("channel_reconcile_required"))?,
            )
            .map_err(|_| conflict("channel_reconcile_required"))?;
            if cursor.owner != owner
                || cursor.channel != channel
                || cursor.upper < 0
                || cursor.before < 0
                || cursor.before > cursor.upper
            {
                return Err(conflict("channel_reconcile_required"));
            }
            (cursor.upper, cursor.before)
        } else {
            let upper:i64=sqlx::query_scalar("SELECT COALESCE(max(event_order),0) FROM channel_activity_facts WHERE owner_id=$1 AND channel_id=$2").bind(owner).bind(channel).fetch_one(&mut *tx).await?;
            (upper, upper.saturating_add(1))
        };
        let mut facts:Vec<Fact>=sqlx::query_as("SELECT event_id,event_order,(extract(epoch FROM recorded_at)*1000)::bigint AS recorded_at_ms,kind,occurrence_id,viewing_id,turn_id,source_id,media_id,canonical_media_key FROM channel_activity_facts WHERE owner_id=$1 AND channel_id=$2 AND event_order<=$3 AND event_order<$4 ORDER BY event_order DESC LIMIT $5")
            .bind(owner).bind(channel).bind(upper).bind(before).bind(limit as i64+1).fetch_all(&mut *tx).await?;
        let has_more = facts.len() > limit;
        facts.truncate(limit);
        let next_cursor = if has_more {
            Some(URL_SAFE_NO_PAD.encode(serde_json::to_vec(&Cursor {
                owner,
                channel,
                upper,
                before: facts.last().ok_or_else(not_found)?.event_order,
            })?))
        } else {
            None
        };
        let mut items = Vec::new();
        for fact in facts {
            let media: MediaID = serde_json::from_value(fact.media_id)?;
            let expected = fact.canonical_media_key.as_deref().map(|text| {
                // Existing canonical parser is deliberately not inferred from a
                // label: resolve this identity under the current authority first.
                text.to_string()
            });
            let mut item = standard_desktop::item_on(
                &mut tx,
                &corpus,
                media,
                None,
                Some(fact.occurrence_id),
                fact.turn_id,
                fact.source_id,
            )
            .await?;
            if expected.as_ref().is_some_and(|expected| {
                item.as_ref()
                    .and_then(|item| item.canonical_media_key)
                    .is_none_or(|key| key.storage_key() != *expected)
            }) {
                item = None;
            }
            items.push(ChannelActivityItemV1 {
                event_id: fact.event_id,
                recorded_at_ms: fact.recorded_at_ms,
                kind: match fact.kind.as_str() {
                    "skipped" => ChannelActivityKindV1::Skipped,
                    "played" => ChannelActivityKindV1::Played,
                    _ => return Err(conflict("channel_activity_invalid")),
                },
                occurrence_id: fact.occurrence_id,
                viewing_id: fact.viewing_id,
                turn_id: fact.turn_id,
                source_id: fact.source_id,
                item,
            });
        }
        tx.commit().await?;
        Ok(ChannelActivityPageV1 {
            version: CHANNEL_ACTIVITY_VERSION,
            channel_id: channel,
            items,
            next_cursor,
        })
    }
}
