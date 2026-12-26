//! The database can verify the programme selected on a particular screen.
//! Only the live playback coordinator can tell whether the screen is still
//! rendering it. Neither fact alone is sufficient to admit a viewer.
use super::*;
use crate::{
    database::repositories::watch_status::programme_identities_on,
    domain::content_access::AuthorizedCorpus,
};

/// No playback ticket, watch binding, saved position or future selections
/// leave the channel repository through this read.
#[derive(Debug, PartialEq, Eq)]
pub struct ChannelProgramme {
    pub record_history: bool,
    pub title: String,
    pub revision: u64,
    pub media_id: MediaID,
    /// Stable for a retained pause or a renderer restart. Neither an
    /// executable directive nor the underlying viewing id crosses accounts.
    pub occurrence_id: Uuid,
}

impl PostgresChannelRepository {
    /// Check the current audience and both library grants in one snapshot.
    /// The published document is account-scoped even when the originating
    /// screen belongs to a recipient rather than the channel's author.
    pub async fn channel_programme_for(
        &self,
        source: &AuthorizedCorpus,
        device: Uuid,
        channel: Uuid,
        viewer: &AuthorizedCorpus,
    ) -> Result<Option<ChannelProgramme>> {
        if channel.is_nil()
            || device.is_nil()
            || source.server_id() != viewer.server_id()
        {
            return Ok(None);
        }
        let mut tx = self.source_transaction().await?;
        let account = source.account_id();
        let mode = read::mode_on(&mut tx, account).await?;
        if mode.device_id != Some(device)
            || mode.active_channel_id != Some(channel)
            || shared::shares_progress_on(&mut tx, channel).await?
        {
            return Ok(None);
        }
        read::check_corpus_on(&mut tx, source).await?;
        if account != viewer.account_id()
            && self
                .authorized_channel_ids_in_transaction(
                    &mut tx,
                    viewer,
                    &[channel],
                )
                .await?
                .is_empty()
        {
            return Ok(None);
        }
        let Some(document) = read::documents_on(&mut tx, account, &[channel])
            .await?
            .remove(&channel)
        else {
            return Ok(None);
        };
        let programme = if document["kind"] == "personal" {
            personal_programme(
                &mut tx,
                source,
                &mode,
                serde_json::from_value(document)?,
            )
            .await?
        } else {
            finite_programme(
                &mut tx,
                source,
                &mode,
                serde_json::from_value(document)?,
            )
            .await?
        };
        tx.commit().await?;
        Ok(programme)
    }
}

fn matches_ticket(
    mode: &ChannelMode,
    ticket: &ChannelPlaybackTicket,
    session: Uuid,
    occurrence: Uuid,
    media: MediaID,
) -> bool {
    mode.active_channel_id == Some(ticket.channel_id)
        && mode.generation == ticket.server_generation
        && session == ticket.session_id
        && occurrence == ticket.occurrence_id
        && media == ticket.media_id
}

async fn finite_programme(
    tx: &mut Transaction<'_, Postgres>,
    source: &AuthorizedCorpus,
    mode: &ChannelMode,
    stored: StoredChannel,
) -> Result<Option<ChannelProgramme>> {
    let d = stored.definition;
    let s = stored.session;
    let Some(item) = s.lineup.entries.get(s.cursor) else {
        return Ok(None);
    };
    if d.archived
        || mode.active_channel_id != Some(d.id)
        || s.channel_id != d.id
        || !s.has_started
        || !matches!(
            s.status,
            ChannelSessionStatus::Playing | ChannelSessionStatus::Paused
        )
        || !s.ticket.as_ref().is_some_and(|ticket| {
            matches_ticket(
                mode,
                ticket,
                s.id,
                item.occurrence_id,
                item.media_id,
            )
        })
    {
        return Ok(None);
    }
    if let Some(id) = collection_source::saved_collection(source, &d.preview)? {
        let mut query = read::SourceQuery::default();
        query.add_collection(id.0);
        let readable = query.readable_on(tx, source).await?;
        if !readable.has_collection(id.0) {
            return Ok(None);
        }
    }
    Ok(Some(ChannelProgramme {
        record_history: true,
        title: d.preview.request.title,
        revision: d.revision,
        media_id: item.media_id,
        occurrence_id: Uuid::new_v5(
            &s.lineup.id,
            item.occurrence_id.as_bytes(),
        ),
    }))
}

async fn personal_programme(
    tx: &mut Transaction<'_, Postgres>,
    source: &AuthorizedCorpus,
    mode: &ChannelMode,
    stored: personal::StoredPersonal,
) -> Result<Option<ChannelProgramme>> {
    let d = stored.definition;
    let s = stored.session;
    let Some(item) = s
        .current_turn
        .as_ref()
        .and_then(|turn| turn.items.get(usize::from(s.item_index)))
    else {
        return Ok(None);
    };
    // A retained personal pause retires the executable ticket while keeping
    // the selected device and committed occurrence. Exit clears the mode.
    let selected = match (&s.status, &s.ticket) {
        (PersonalSessionStatus::Playing, Some(t)) => matches_ticket(
            mode,
            &t.ticket,
            s.id,
            item.occurrence_id,
            item.media_id,
        ),
        (PersonalSessionStatus::Paused, None) => true,
        _ => false,
    };
    if !selected
        || d.archived
        || mode.active_channel_id != Some(d.id)
        || s.channel_id != d.id
        || s.item_withdrawn(item.occurrence_id)
    {
        return Ok(None);
    }
    let mut query = read::SourceQuery::default();
    query.include(&d.sources).map_err(contract_error)?;
    let readable = query.readable_on(tx, source).await?;
    if !readable.includes(&d.sources)
        || programme_identities_on(tx, source, &[item.media_id])
            .await?
            .get(&item.media_id)
            .is_none_or(|(key, _)| *key != item.canonical_media_key)
    {
        return Ok(None);
    }
    Ok(Some(ChannelProgramme {
        record_history: item.progress_policy == ChannelProgressPolicy::Ordinary,
        title: d.title,
        revision: d.revision,
        media_id: item.media_id,
        occurrence_id: Uuid::new_v5(
            &item.viewing_id,
            item.occurrence_id.as_bytes(),
        ),
    }))
}
