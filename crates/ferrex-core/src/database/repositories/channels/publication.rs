//! Publish a clean programme without the author's session or watch history.
//! The same template seeds a group run or an individual reader's session.
use super::*;
use crate::application::channels::reconcile_personal_round;
use sqlx::PgConnection;

pub(in crate::database::repositories) fn viewer_template(
    document: &Value,
) -> Result<Value> {
    if document["kind"] == "personal" {
        let mut definition: PersonalChannelDefinitionV2 =
            serde_json::from_value(document["definition"].clone())?;
        // Following and episode selections are personal account preferences.
        definition.follow_role = None;
        for entry in &mut definition.sources {
            if entry.progress_policy == ChannelProgressPolicy::Independent
                && entry.independent_start.is_none()
            {
                entry.independent_start = Some(IndependentStart::FromOrdinary);
            }
        }
        let session = personal::empty_session(&definition);
        return Ok(
            json!({"kind":"personal","definition":definition,"session":session}),
        );
    }
    let mut definition: ChannelDefinition =
        serde_json::from_value(document["definition"].clone())?;
    // Publish only the accepted concrete programme. The rule, proposal,
    // source evidence, diagnostics and watch-derived positions are private.
    definition.collection_source_state = None;
    let preview = &mut definition.preview;
    preview.preview_id = definition.id;
    preview.collection_source = None;
    preview.authoring_provenance = None;
    preview.warnings.clear();
    for entry in &mut preview.entries {
        entry.source_media_id = entry.media_id;
        entry.resume_position_ms = 0;
        entry.duration_ms = None;
    }
    preview.request.source = ChannelSource::Manual {
        media_ids: preview.entries.iter().map(|entry| entry.media_id).collect(),
    };
    preview.content_hash = channel_content_hash(&json!({
        "schema_version": CHANNEL_SCHEMA_VERSION,
        "request": preview.request,
        "lineup_hash": channel_lineup_hash(&preview.entries).map_err(contract_error)?,
        "authoring_provenance": null
    })).map_err(contract_error)?;
    let session = new_channel_session(&definition);
    Ok(serde_json::to_value(StoredChannel {
        definition,
        session,
    })?)
}

pub(super) async fn require_author(
    connection: &mut PgConnection,
    owner: Uuid,
    id: Uuid,
) -> Result<()> {
    sqlx::query_scalar!(
        "SELECT id FROM channels WHERE owner_id=$1 AND id=$2 AND published_by IS NULL FOR UPDATE",
        owner,id
    ).fetch_optional(connection).await?.ok_or_else(not_found)?;
    Ok(())
}

/// A preview, directory, Home, or session read needs no writes. Create the
/// requesting account's row on the first command, before any watch/cursor FK.
/// The author's row lock serializes that first start with audience changes.
pub(in crate::database::repositories) async fn prepare_playback(
    connection: &mut PgConnection,
    account: Uuid,
    id: Uuid,
) -> Result<()> {
    sqlx::query!(
        r#"WITH publication AS (
                SELECT owner_id FROM channels
                WHERE id=$2 AND owner_id<>$1 AND published_by IS NULL AND visibility<>'private'
                FOR SHARE NOWAIT
           )
           INSERT INTO channels(id,owner_id,published_by,document)
           SELECT v.id,v.owner_id,v.published_by,v.document FROM readable_channels v
             JOIN publication p ON p.owner_id=v.published_by
           WHERE v.owner_id=$1 AND v.id=$2
           ON CONFLICT(owner_id,id) DO NOTHING"#,
        account,id,
    ).execute(connection).await.map_err(|error| {
        if error.as_database_error().is_some_and(|error|error.code().as_deref()==Some("55P03")) {
            conflict("channel_authority_changed")
        } else {
            error.into()
        }
    })?;
    Ok(())
}

pub(super) async fn refresh(
    tx: &mut Transaction<'_, Postgres>,
    owner: Uuid,
    id: Uuid,
    document: &Value,
) -> Result<()> {
    let template = viewer_template(document)?;
    sqlx::query!("UPDATE channels SET viewer_template=$3 WHERE owner_id=$1 AND id=$2 AND published_by IS NULL",owner,id,&template)
        .execute(&mut **tx).await?;
    sync_viewers(tx, owner, id, Some(&template)).await
}

/// Revoke any affected device in the same transaction as publication. Keep
/// local history and cursor rows for the viewer. A regrant cannot revive an
/// old ticket. Only accounts that actually played have rows to visit here.
pub(in crate::database::repositories) async fn sync_viewers(
    tx: &mut Transaction<'_, Postgres>,
    owner: Uuid,
    id: Uuid,
    template: Option<&Value>,
) -> Result<()> {
    sqlx::query!("SELECT close_unreadable_channels($1,NULL,NULL)", id)
        .execute(&mut **tx)
        .await?;
    let Some(template) = template else {
        return Ok(());
    };
    let revision = template["definition"]["revision"]
        .as_u64()
        .ok_or_else(|| conflict("channel_revision_missing"))?
        .to_string();
    let rows = sqlx::query!(
        "SELECT v.owner_id,v.document FROM channels v JOIN channels a ON a.owner_id=v.published_by AND a.id=v.id
           WHERE v.published_by=$1 AND v.id=$2 AND v.document #>> '{definition,revision}'<>$3
           AND (a.visibility='public' OR (a.visibility='shared' AND EXISTS (
              SELECT 1 FROM channel_recipients r
              WHERE r.owner_id=a.owner_id AND r.channel_id=a.id AND r.user_id=v.owner_id)))
           ORDER BY v.owner_id FOR UPDATE OF v",owner,id,revision
    ).fetch_all(&mut **tx).await?;
    for row in rows {
        let mut document = row.document;
        // As for an author's edit, a finite run keeps its pinned lineup
        // until Start. Personal turns continue from the reader's progress.
        if document["kind"] == "personal" {
            let old: PersonalChannelDefinitionV2 =
                serde_json::from_value(document["definition"].clone())?;
            let next: PersonalChannelDefinitionV2 =
                serde_json::from_value(template["definition"].clone())?;
            let mut session: PersonalChannelSessionV2 =
                serde_json::from_value(document["session"].clone())?;
            reconcile_personal_round(&mut session.round, &old, &next);
            session.definition_revision = next.revision;
            session.scheduler_revision = session
                .scheduler_revision
                .checked_add(1)
                .ok_or_else(|| conflict("channel_revision_exhausted"))?;
            session.future = ChannelForecastV2::default();
            for source in &next.sources {
                if !session
                    .source_states
                    .iter()
                    .any(|state| state.source_id == source.source_id)
                {
                    session.source_states.push(PersonalSourceState {
                        source_id: source.source_id,
                        traversal_revision: 0,
                        state: SourceReadiness::Waiting,
                        suspended_turn_id: None,
                    });
                }
            }
            document["session"] = serde_json::to_value(session)?;
        }
        document["definition"] = template["definition"].clone();
        sqlx::query!("UPDATE channels SET document=$3,updated_at=now() WHERE owner_id=$1 AND id=$2 AND published_by IS NOT NULL",row.owner_id,id,&document)
            .execute(&mut **tx).await?;
    }
    Ok(())
}

/// A saved response can contain a full lineup or committed turn, even
/// when the viewer has left this channel or another device is active.
pub(super) async fn check_receipt(
    connection: &mut PgConnection,
    account: Uuid,
    response: &Value,
) -> Result<()> {
    // A receipt can outlive an operator switch, a changed lineup, or the
    // account's access to a title. Check what is about to be returned, even
    // for the owner of a private channel and even on an idempotent retry.
    for entries in [
        response.pointer("/session/lineup/entries"),
        response.pointer("/preview/entries"),
        response.pointer("/definition/preview/entries"),
    ]
    .into_iter()
    .flatten()
    {
        if !entries.is_array()
            || !sqlx::query_scalar!(
                r#"SELECT content_account_can_read_entries($1,$2) AS "allowed!""#,
                account,
                entries
            )
            .fetch_one(&mut *connection)
            .await?
        {
            return Err(conflict("channel_receipt_reconcile_required"));
        }
    }
    let id = response["session"]["channel_id"]
        .as_str()
        .or_else(|| response["mode"]["active_channel_id"].as_str());
    if let Some(value) = id {
        let channel = Uuid::parse_str(value)
            .map_err(|_| conflict("channel_receipt_reconcile_required"))?;
        if !sqlx::query_scalar!(
            r#"SELECT EXISTS(SELECT 1 FROM readable_channels WHERE owner_id=$1 AND id=$2) AS "allowed!""#,
            account,channel
        ).fetch_one(connection).await? {
            return Err(conflict("channel_receipt_reconcile_required"));
        }
    }
    Ok(())
}

impl PostgresChannelRepository {
    /// Recheck the audience and resolve saved shared titles in one snapshot.
    /// Keep access metadata out of immutable definition versions.
    pub async fn access_for(
        &self,
        reader: Uuid,
        ids: &[Uuid],
    ) -> Result<HashMap<Uuid, ChannelAccess>> {
        let mut tx = self.source_transaction().await?;
        use super::super::{
            collections::channel_source::corpus_on,
            watch_status::programme_identities_on,
        };
        let mut audience = Self::audience_on(&mut tx, reader, ids).await?;
        let group_ids = audience
            .iter()
            .filter_map(|(&id, a)| {
                (a.channel_progress
                    == Some(
                        crate::api::types::sharing::ChannelProgress::Shared,
                    ))
                .then_some(id)
            })
            .collect::<Vec<_>>();
        let snapshots =
            shared::snapshot_on(&mut tx, reader, &group_ids).await?;
        let media = snapshots
            .values()
            .filter_map(|s| s.current.map(|item| item.media))
            .collect::<Vec<_>>();
        let programmes = if media.is_empty() {
            HashMap::new()
        } else {
            let corpus = corpus_on(&mut tx, reader).await?;
            programme_identities_on(&mut tx, &corpus, &media).await?
        };
        for (id, access) in &mut audience {
            access.shared_bookmark =
                snapshots.get(id).and_then(|s| s.bookmark(&programmes));
        }
        tx.commit().await?;
        Ok(audience)
    }

    /// Playback checks only need the audience policy. Building the guide's
    /// shared title and bookmark on every room refresh would resolve it twice.
    pub(super) async fn audience_on(
        tx: &mut Transaction<'_, Postgres>,
        reader: Uuid,
        ids: &[Uuid],
    ) -> Result<HashMap<Uuid, ChannelAccess>> {
        let records=sqlx::query!(
            r#"SELECT id AS "id!", visibility AS "visibility!", published_by IS NULL AS "owned!",
                    channel_shares_progress(id) AS "shared_progress!"
                FROM readable_channels WHERE owner_id=$1 AND id=ANY($2)"#,
            reader,ids
        ).fetch_all(&mut **tx).await?;
        records
            .into_iter()
            .map(|row| {
                Ok((
                    row.id,
                    ChannelAccess {
                        shared_bookmark: None,
                        channel_progress: Some(crate::api::types::sharing::ChannelProgress::from_shared(row.shared_progress)),
                        visibility: super::super::sharing::visibility(
                            &row.visibility,
                        )?,
                        is_owner: row.owned,
                    },
                ))
            })
            .collect()
    }
}
