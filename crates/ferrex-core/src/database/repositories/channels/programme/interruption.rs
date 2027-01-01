//! The schedule is immutable while a one-time insertion is active.
//! No extra selection claims a source position or changes the definition.
use super::*;
use crate::application::channels::programme_lineup_hash;

pub(super) async fn playable(
    tx: &mut PgConnection,
    target: PlayTarget,
) -> Result<bool> {
    let reference = target.reference;
    let families: &[&str] = match target.kind {
        QueueMedia::Episode => &["tvshows"],
        QueueMedia::Movie => &["movies"],
        QueueMedia::Catalog => &[
            "mixed_video",
            "music",
            "personal_videos",
            "creator_videos",
            "podcasts",
        ],
    };
    let families = families
        .iter()
        .map(|value| value.to_string())
        .collect::<Vec<_>>();
    Ok(sqlx::query_scalar!(
        r#"SELECT EXISTS(
            SELECT FROM ferrex.catalog_entries e JOIN ferrex.catalog_directory l ON l.library_id=e.library_id
             WHERE e.library_id=$1 AND e.id=$2 AND e.available AND l.enabled
               AND l.library_type=ANY($4::text[])
               AND ($3::uuid IS NULL OR EXISTS(SELECT FROM ferrex.catalog_manifest_parts p
                  WHERE p.library_id=e.library_id AND p.item_id=e.id
                    AND p.rendition_id=$3 AND p.available))
        ) AS "ready!""#,
        reference.library.0,reference.item.0,target.version,
        &families
    ).fetch_one(tx).await?)
}

fn renew(session: &mut ProgrammeSession) -> Result<()> {
    session.lineup.id = Uuid::now_v7();
    session.lineup.content_hash =
        programme_lineup_hash(&session.lineup.entries)
            .map_err(contract_error)?;
    Ok(())
}

pub(super) async fn insert(
    viewer: &Viewer,
    tx: &mut Transaction<'_, Postgres>,
    selection: presence::Selection,
    change: ProgrammeInsertion,
) -> Result<ProgrammeReply> {
    let owner = viewer.owner;
    let mut mode = selection.mode;
    let id = change.ticket.channel_id;
    let mut record = viewer.read(tx, id).await?;
    let session = &mut record.session;
    if mode.device_id != Some(change.device)
        || mode.active_channel_id != Some(id)
        || mode.generation != change.ticket.server_generation
        || change.mode_revision != mode.revision
        || record.definition.revision != change.definition_revision
        || session.revision != change.session_revision
        || !matches!(
            session.status,
            ChannelSessionStatus::Playing | ChannelSessionStatus::Paused
        )
        || session.ticket.as_ref() != Some(&change.ticket)
        || session
            .lineup
            .entries
            .get(session.cursor)
            .is_none_or(|e| e.occurrence_id != change.ticket.occurrence_id)
        || session
            .lineup
            .entries
            .iter()
            .any(|e| e.source_media_id == ProgrammeMember::Once)
    {
        return Err(conflict("programme_occurrence_changed"));
    }
    let item = change.item;
    if !viewer.libraries.contains(&item.reference.library.0)
        || item.version.is_some_and(|v| v.is_nil())
        || !playable(tx, item).await?
    {
        return Err(not_found());
    }
    PostgresCatalogRepository::order_titles(tx, owner, &[item], true).await?;
    // Never take labels, durations, progress or a stream from this request.
    let title =
        PostgresCatalogRepository::order_titles(tx, owner, &[item], false)
            .await?
            .pop()
            .ok_or_else(not_found)?;
    let at = session.cursor + 1;
    session.lineup.entries.insert(
        at,
        ProgrammeEntry {
            occurrence_id: Uuid::now_v7(),
            media_id: item,
            source_media_id: ProgrammeMember::Once,
            resume_position_ms: 0,
            duration_ms: None,
            title,
            locked: true,
        },
    );
    renew(session)?;
    mode.revision = mode
        .revision
        .checked_add(1)
        .ok_or_else(|| conflict("channel_mode_revision_exhausted"))?;
    session.revision = session
        .revision
        .checked_add(1)
        .ok_or_else(|| conflict("channel_session_revision_exhausted"))?;
    record.save(tx, owner).await?;
    // Changing an upcoming item does not change the renderer or issue
    // playback. Keep the same active ticket and its observed generation.
    presence::save(
        tx,
        owner,
        &mode,
        Some(presence::Renderer::observed(&change.ticket, &mode)),
    )
    .await?;
    viewer.project(tx, &mut record.session).await?;
    Ok(ProgrammeReply::Controlled(Box::new(ProgrammeReceipt {
        mode,
        session: Some(record.session),
        directive: None,
    })))
}

/// When moving off an interruption, collapse the ephemeral slot and
/// retain the correct scheduled occurrence and its decoder ticket.
pub(super) fn retire(
    session: &mut ProgrammeSession,
    previous: Option<Uuid>,
) -> Result<()> {
    let Some(at) = session.lineup.entries.iter().position(|entry| {
        entry.source_media_id == ProgrammeMember::Once
            && previous == Some(entry.occurrence_id)
    }) else {
        return Ok(());
    };
    if session.cursor == at {
        return Ok(());
    }
    session.lineup.entries.remove(at);
    if session.cursor > at {
        session.cursor -= 1;
    }
    renew(session)
}
