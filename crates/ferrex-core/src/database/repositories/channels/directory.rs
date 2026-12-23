//! One snapshot for the channel guide. Reading current progress must not
//! acquire a device, generate programming, or advance any watch state.
use super::{
    standard_desktop::{
        collect_source_ids, readable_sources_on, sources_visible,
    },
    *,
};
use crate::database::repositories::{
    collections::channel_source::corpus_on,
    watch_status::programme_identities_on,
};
use ChannelDirectoryKindV1 as Kind;
use ChannelDirectoryStateV1 as DisplayState;

impl PostgresChannelRepository {
    pub async fn directory(&self, owner: Uuid) -> Result<ChannelDirectoryV1> {
        let mut tx = self.source_transaction().await?;
        let result =
            collection_source::bounded(directory_on(&mut tx, owner)).await?;
        tx.commit().await?;
        Ok(result)
    }
}

async fn directory_on(
    tx: &mut Transaction<'_, Postgres>,
    owner: Uuid,
) -> Result<ChannelDirectoryV1> {
    let corpus = corpus_on(&mut **tx, owner).await?;
    let mode: ChannelMode = sqlx::query_scalar!(
        r#"SELECT document AS "document!" FROM channel_modes WHERE owner_id=$1"#,
        owner,
    )
    .fetch_optional(&mut **tx)
    .await?
    .map(serde_json::from_value)
    .transpose()?
    .unwrap_or_default();

    // Apply the finite preview and lineup predicates before reading either.
    // Personal channels are private to the owner. Authorize their sources
    // below and check the committed item against the current catalog.
    let records = sqlx::query!(
        r#"SELECT id, document->>'kind' AS "kind?",
               document->'definition' AS "definition!",
               document->'session' AS "session!"
           FROM channels WHERE owner_id=$1 AND CASE
               WHEN document->>'kind'='personal' THEN true
               ELSE COALESCE(document->>'kind','finite')='finite'
                   AND content_account_can_read_channel_preview($1,document->'definition'->'preview')
                   AND content_account_can_read_entries($1,document->'session'->'lineup'->'entries')
               END
           ORDER BY created_at,id"#,
        owner,
    ).fetch_all(&mut **tx).await?;
    let mut entries = Vec::with_capacity(records.len());
    let mut finite = Vec::new();
    let mut personal = Vec::new();
    let mut series = HashSet::new();
    let mut collections = HashSet::new();
    for record in records {
        if record.kind.as_deref() == Some("personal") {
            let definition: PersonalChannelDefinitionV2 =
                serde_json::from_value(record.definition)?;
            let session: PersonalChannelSessionV2 =
                serde_json::from_value(record.session)?;
            if definition.id != record.id || session.channel_id != record.id {
                return Err(invalid("channel_directory_document_invalid"));
            }
            collect_source_ids(
                &definition.sources,
                &mut series,
                &mut collections,
            )?;
            personal.push((definition, session));
        } else {
            let definition: ChannelDefinition =
                serde_json::from_value(record.definition)?;
            let session: ChannelSession =
                serde_json::from_value(record.session)?;
            if definition.id != record.id || session.channel_id != record.id {
                return Err(invalid("channel_directory_document_invalid"));
            }
            let source = collection_source::saved_collection(
                &corpus,
                &definition.preview,
            )?;
            if let Some(id) = source {
                collections.insert(id.0);
            }
            finite.push((definition, session, source));
        }
    }
    let (series, collections) =
        readable_sources_on(tx, &corpus, series, collections).await?;

    // Preserve the existing list order: finite first, then personal, each in
    // creation order. A removed collection disables its retained finite lineup.
    for (definition, session, source) in finite {
        let state = if source.is_some_and(|id| !collections.contains(&id.0)) {
            DisplayState::CollectionUnavailable
        } else {
            finite_state(&session)
        };
        entries.push(ChannelDirectoryEntryV1 {
            id: definition.id,
            title: definition.preview.request.title,
            revision: definition.revision,
            kind: Kind::Finite,
            count: definition.preview.entries.len(),
            archived: definition.archived,
            selected: mode.active_channel_id == Some(definition.id),
            state,
        });
    }
    personal
        .retain(|(d, _)| sources_visible(&d.sources, &series, &collections));
    let media = personal
        .iter()
        .filter_map(|(_, s)| current(s))
        .map(|item| item.media_id)
        .filter(|media| {
            matches!(media, MediaID::Movie(_) | MediaID::Episode(_))
        })
        .collect::<HashSet<_>>()
        .into_iter()
        .collect::<Vec<_>>();
    let programmes = programme_identities_on(tx, &corpus, &media).await?;
    for (definition, s) in personal {
        let state = match s.status {
            PersonalSessionStatus::Waiting => DisplayState::Waiting,
            PersonalSessionStatus::NeedsAttention => {
                DisplayState::NeedsAttention
            }
            PersonalSessionStatus::Paused | PersonalSessionStatus::Playing => {
                match current(&s) {
                    None => DisplayState::Ready,
                    Some(item)
                        if s.item_withdrawn(item.occurrence_id)
                            || !programmes.get(&item.media_id).is_some_and(
                                |(key, _)| *key == item.canonical_media_key,
                            ) =>
                    {
                        DisplayState::NeedsAttention
                    }
                    Some(item) if item.title.trim().is_empty() => {
                        DisplayState::Ready
                    }
                    Some(item) => DisplayState::Current {
                        media_id: item.media_id,
                        title: item.title.clone(),
                        position_ms: s.position_ms,
                        duration_ms: s.duration_ms.or(item.duration_ms),
                    },
                }
            }
        };
        entries.push(ChannelDirectoryEntryV1 {
            id: definition.id,
            title: definition.title,
            revision: definition.revision,
            kind: if definition.follow_role
                == Some(ChannelFollowRole::NormalPersonal)
            {
                Kind::Following
            } else {
                Kind::Personal
            },
            count: definition.sources.len(),
            archived: definition.archived,
            selected: mode.active_channel_id == Some(definition.id),
            state,
        });
    }
    Ok(ChannelDirectoryV1 {
        version: CHANNEL_DIRECTORY_VERSION,
        entries,
    })
}

fn current(session: &PersonalChannelSessionV2) -> Option<&CommittedTurnItem> {
    if !matches!(
        session.status,
        PersonalSessionStatus::Paused | PersonalSessionStatus::Playing
    ) {
        return None;
    }
    session
        .current_turn
        .as_ref()?
        .items
        .get(usize::from(session.item_index))
}

fn finite_state(session: &ChannelSession) -> DisplayState {
    match session.status {
        ChannelSessionStatus::Exhausted => DisplayState::Exhausted,
        ChannelSessionStatus::NeedsAttention => DisplayState::NeedsAttention,
        ChannelSessionStatus::Playing | ChannelSessionStatus::Paused => session
            .lineup
            .entries
            .get(session.cursor)
            .map_or(DisplayState::Ready, |item| DisplayState::Current {
                media_id: item.media_id,
                title: item.title.clone(),
                position_ms: session.position_ms,
                duration_ms: session.duration_ms.or(item.duration_ms),
            }),
    }
}
