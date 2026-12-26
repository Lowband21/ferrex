//! One snapshot for the channel guide. Reading current progress must not
//! acquire a device, generate programming, or advance any watch state.
use super::*;
use crate::database::repositories::{
    artwork::PostgresArtworkRepository, collections::channel_source::corpus_on,
    watch_status::programme_identities_on,
};
use crate::{
    api::types::artwork::ArtworkPresentation,
    domain::content_access::AuthorizedCorpus,
};
use ChannelDirectoryKindV1 as Kind;
use ChannelDirectoryStateV1 as DisplayState;

// Optional artwork never holds the source snapshot open and cannot fail
// the guide. Only a short prefix with bounded direct sources is eligible.
// Collection members need a separate rule evaluation on the artwork route.
const MAX_COVERS: usize = 24;
const MAX_MEDIA: usize = 64;
const COVER_BUDGET: std::time::Duration = std::time::Duration::from_millis(25);

#[derive(Default)]
struct Covers {
    positions: Vec<usize>,
    requests: Vec<(ArtworkPresentation, Vec<Uuid>)>,
}

impl Covers {
    fn push(
        &mut self,
        index: usize,
        stored: Value,
        media: impl Iterator<Item = MediaID>,
    ) {
        if index >= MAX_COVERS {
            return;
        }
        let mut ids = media
            .take(MAX_MEDIA + 1)
            .map(|m| *m.as_uuid())
            .collect::<Vec<_>>();
        if ids.len() > MAX_MEDIA {
            return;
        }
        ids.sort_unstable();
        ids.dedup();
        if let Ok(art) = PostgresArtworkRepository::channel_presentation(stored)
        {
            self.positions.push(index);
            self.requests.push((art, ids));
        }
    }

    async fn fill(
        mut self,
        pool: &PgPool,
        corpus: &AuthorizedCorpus,
        entries: &mut [ChannelDirectoryEntryV1],
    ) {
        if self.requests.is_empty() {
            return;
        }
        let repo = PostgresArtworkRepository::new(pool.clone());
        // This is the same access, variant and automatic-cover projection
        // used by a standalone read. Never send unprojected stored slots,
        // even if only the last of the permission or source lookups fails.
        let project = repo.project_many_from_media(corpus, &mut self.requests);
        if let Ok(Ok(())) = tokio::time::timeout(COVER_BUDGET, project).await {
            for (pos, (art, _)) in self.positions.into_iter().zip(self.requests)
            {
                entries[pos].artwork = Some(art);
            }
        }
    }
}

impl PostgresChannelRepository {
    pub async fn directory(&self, owner: Uuid) -> Result<ChannelDirectoryV1> {
        let mut tx = self.source_transaction().await?;
        let (mut directory, corpus, covers) =
            collection_source::bounded(directory_on(&mut tx, owner)).await?;
        tx.commit().await?;
        covers
            .fill(&self.pool, &corpus, &mut directory.entries)
            .await;
        Ok(directory)
    }
}

async fn directory_on(
    tx: &mut Transaction<'_, Postgres>,
    owner: Uuid,
) -> Result<(ChannelDirectoryV1, AuthorizedCorpus, Covers)> {
    let corpus = corpus_on(&mut **tx, owner).await?;
    let mode = read::mode_on(tx, owner).await?;

    // Apply the finite preview and lineup predicates before reading either.
    // Personal sessions belong to the reader. Authorize their sources
    // below and check the committed item against the current catalog.
    let records = sqlx::query!(
        r#"SELECT id AS "id!", document->>'kind' AS "kind?",
               document->'definition' AS "definition!",
               document->'session' AS "session!", artwork AS "artwork!",
               visibility AS "visibility!", published_by IS NULL AS "owned!",
               channel_shares_progress(id) AS "shared_progress!"
           FROM readable_channels WHERE owner_id=$1 AND CASE
               WHEN document->>'kind'='personal' THEN true
               ELSE COALESCE(document->>'kind','finite')='finite'
                   AND content_account_can_read_channel_preview($1,document->'definition'->'preview')
                   AND content_account_can_read_entries($1,document->'session'->'lineup'->'entries')
               END
           ORDER BY created_at,id"#,
        owner,
    ).fetch_all(&mut **tx).await?;
    let mut entries = Vec::with_capacity(records.len());
    let mut covers = Covers::default();
    let shared_ids: Vec<_> = records
        .iter()
        .filter(|r| r.shared_progress)
        .map(|r| r.id)
        .collect();
    let shared = shared::snapshot_on(tx, owner, &shared_ids).await?;
    let mut finite = Vec::new();
    let mut personal = Vec::new();
    let mut query = read::SourceQuery::default();
    for record in records {
        let access = ChannelAccess {
            shared_bookmark: None,
            channel_progress: Some(
                crate::api::types::sharing::ChannelProgress::from_shared(
                    record.shared_progress,
                ),
            ),
            visibility: super::super::sharing::visibility(&record.visibility)?,
            is_owner: record.owned,
        };
        if record.kind.as_deref() == Some("personal") {
            let definition: PersonalChannelDefinitionV2 =
                serde_json::from_value(record.definition)?;
            let session: PersonalChannelSessionV2 =
                serde_json::from_value(record.session)?;
            if definition.id != record.id || session.channel_id != record.id {
                return Err(invalid("channel_directory_document_invalid"));
            }
            query.include(&definition.sources).map_err(contract_error)?;
            personal.push((definition, session, record.artwork, access));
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
                query.add_collection(id.0);
            }
            finite.push((definition, session, source, record.artwork, access));
        }
    }
    let readable = query.readable_on(tx, &corpus).await?;

    // Preserve the existing list order: finite first, then personal, each in
    // creation order. A removed collection disables its retained finite lineup.
    for (definition, session, source, artwork, access) in finite {
        if source.is_none() {
            covers.push(
                entries.len(),
                artwork,
                definition
                    .preview
                    .entries
                    .iter()
                    .flat_map(|e| [e.media_id, e.source_media_id]),
            );
        }
        let state = if source.is_some_and(|id| !readable.has_collection(id.0)) {
            DisplayState::CollectionUnavailable
        } else {
            finite_state(&session)
        };
        entries.push(ChannelDirectoryEntryV1 {
            access: Some(access),
            id: definition.id,
            title: definition.preview.request.title,
            revision: definition.revision,
            kind: Kind::Finite,
            count: definition.preview.entries.len(),
            archived: definition.archived,
            selected: mode.active_channel_id == Some(definition.id),
            state,
            artwork: None,
        });
    }
    personal.retain(|(d, _, _, _)| readable.includes(&d.sources));
    let media = personal
        .iter()
        .filter_map(|(_, s, _, _)| current(s))
        .map(|item| item.media_id)
        .chain(
            shared
                .values()
                .filter_map(|row| row.current.map(|item| item.media)),
        )
        .filter(|media| {
            matches!(media, MediaID::Movie(_) | MediaID::Episode(_))
        })
        .collect::<HashSet<_>>()
        .into_iter()
        .collect::<Vec<_>>();
    let programmes = programme_identities_on(tx, &corpus, &media).await?;
    for (definition, s, artwork, access) in personal {
        if entries.len() < MAX_COVERS
            && definition.sources.iter().all(|entry| {
                matches!(entry.source, PersonalChannelSource::Series { .. })
            })
        {
            covers.push(
                entries.len(),
                artwork,
                definition.sources.iter().filter_map(|s| match s.source {
                    PersonalChannelSource::Series { media_id } => {
                        Some(media_id)
                    }
                    PersonalChannelSource::Collection { .. } => None,
                }),
            );
        }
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
            access: Some(access),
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
            artwork: None,
        });
    }
    for entry in &mut entries {
        if let Some(snapshot) = shared.get(&entry.id) {
            entry.selected = false;
            let bookmark = snapshot.bookmark(&programmes);
            if let Some(access) = &mut entry.access {
                access.shared_bookmark = bookmark.clone();
            }
            entry.state = match snapshot.current {
                Some(item) => match bookmark {
                    Some(bookmark) => DisplayState::Current {
                        media_id: item.media,
                        title: bookmark.title,
                        position_ms: bookmark.position_ms,
                        duration_ms: None,
                    },
                    None => DisplayState::NeedsAttention,
                },
                None if snapshot.occurrence.is_none() => DisplayState::Ready,
                None if entry.kind == Kind::Finite => DisplayState::Exhausted,
                None => DisplayState::Waiting,
            };
        }
    }
    Ok((
        ChannelDirectoryV1 {
            version: CHANNEL_DIRECTORY_VERSION,
            entries,
        },
        corpus,
        covers,
    ))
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
