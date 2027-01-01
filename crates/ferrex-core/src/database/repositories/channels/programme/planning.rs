use super::*;

async fn resolve(
    channels: &PostgresChannelRepository,
    viewer: &Viewer,
    tx: &mut PgConnection,
    selection: ProgrammeSelection,
) -> Result<(ProgrammePreview, Vec<OrderedCollectionEntry>)> {
    if !selection.valid() {
        return Err(invalid("invalid_programme_selection"));
    }
    let repo = PostgresCollectionRepository::new(channels.pool.clone());
    let count = usize::from(selection.limit);
    let offset = usize::from(selection.offset);
    let mut skip = offset;
    let mut entries = Vec::new();
    let mut source = None;
    let mut next = Some(0);
    let mut visited = HashSet::new();
    let mut more = false;
    'pages: while let Some(start) = next.take() {
        if !visited.insert(start) {
            return Err(conflict("collection_cursor_repeated"));
        }
        let page = repo
            .ordered_page_on(
                tx,
                viewer.owner,
                selection.collection,
                start,
                viewer.features,
            )
            .await?;
        if page.collection_id != selection.collection
            || page.revision != selection.revision
        {
            return Err(conflict("channel_source_changed"));
        }
        let binding = OrderSource {
            collection: Some(selection.collection.0),
            revision: Some(
                i64::try_from(page.revision)
                    .map_err(|_| invalid("channel_source_revision"))?,
            ),
            // Mixed collections can opt out even without a Music station.
            record_history: page.record_listens,
            station: page.access.as_ref().map(|a| a.station),
        };
        if source
            .replace(binding)
            .is_some_and(|prior| prior != binding)
        {
            return Err(conflict("channel_source_changed"));
        }
        next = page.next;
        let required = skip + count + 1 - entries.len();
        let mut ids = Vec::new();
        let mut libraries = Vec::new();
        let mut subjects = Vec::new();
        let mut legacy = Vec::new();
        let mut later = false;
        for row in page.entries.into_iter().take(required) {
            if !row.available || row.target.is_none() {
                later = true;
                break;
            }
            let (library, item, video) =
                match row.target.ok_or_else(not_found)? {
                    CollectionTarget::Video { library, media_id } => {
                        (library, *media_id.as_uuid(), true)
                    }
                    CollectionTarget::Catalog { target } => {
                        (target.library, target.item.0, false)
                    }
                };
            if !viewer.libraries.contains(&library.0) {
                return Err(not_found());
            }
            ids.push(row.id);
            libraries.push(library.0);
            subjects.push(item);
            legacy.push(video);
        }
        if !ids.is_empty() {
            let rows = sqlx::query_file!(
                "src/database/repositories/channels/programme/window.sql",
                viewer.owner,
                &ids,
                &libraries,
                &subjects,
                &legacy,
                required as i64
            )
            .fetch_all(&mut *tx)
            .await?;
            let mut expected = ids.iter();
            let mut current = None;
            for row in rows {
                if entries.len() == count {
                    more = true;
                    break 'pages;
                }
                if current != Some(row.member) {
                    if expected.next() != Some(&row.member) {
                        return Err(not_found());
                    }
                    current = Some(row.member);
                }
                let item = row
                    .item
                    .ok_or_else(|| invalid("channel_unplayable_member"))?;
                if skip > 0 {
                    skip -= 1;
                    continue;
                }
                if row.available != Some(true) {
                    return Err(invalid("channel_unavailable_member"));
                }
                let reference = ItemRef {
                    library: LibraryId(row.library),
                    item: ItemId(item),
                };
                let kind = match (row.family.as_str(), row.kind.as_deref()) {
                    ("tvshows", Some("tv.episode")) => QueueMedia::Episode,
                    ("movies", Some("film.movie")) => QueueMedia::Movie,
                    ("music", Some("music.recording"))
                    | ("mixed_video", Some("tv.episode" | "film.movie"))
                    | ("personal_videos", Some("personal.video"))
                    | ("creator_videos", Some("creator.video"))
                    | ("podcasts", Some("podcast.episode")) => {
                        QueueMedia::Catalog
                    }
                    _ => return Err(invalid("channel_unplayable_member")),
                };
                entries.push(ProgrammeEntry {
                    occurrence_id: Uuid::now_v7(),
                    source_media_id: ProgrammeMember::Saved(row.member),
                    media_id: PlayTarget {
                        reference,
                        kind,
                        version: None,
                    },
                    title: String::new(),
                    duration_ms: None,
                    resume_position_ms: 0,
                    locked: false,
                });
            }
            if expected.next().is_some() {
                return Err(not_found());
            }
        }
        if later {
            if entries.len() == count {
                more = true;
                break;
            }
            return Err(invalid("channel_unavailable_member"));
        }
        if entries.len() == count && next.is_some() {
            more = true;
            break;
        }
    }
    if entries.is_empty() {
        return Err(invalid("channel_empty_selection"));
    }
    let source = source.ok_or_else(not_found)?;
    viewer
        .catalog
        .source_on(tx, viewer.owner, &viewer.libraries, source, true)
        .await?;
    let cards = viewer.cards(tx, &mut entries).await?;
    let evidence = entries
        .iter()
        .map(|e| (e.source_media_id, e.media_id, &e.title))
        .collect::<Vec<_>>();
    let content_hash = channel_content_hash(&(
        PROGRAMME_VERSION,
        &selection,
        source,
        more,
        evidence,
    ))
    .map_err(contract_error)?;
    Ok((
        ProgrammePreview {
            cards: Vec::new(),
            id: Uuid::now_v7(),
            expires_at: (Utc::now() + Duration::minutes(15)).timestamp(),
            selection,
            source,
            entries,
            more,
            content_hash,
        },
        cards,
    ))
}

pub(super) async fn preview(
    channels: &PostgresChannelRepository,
    viewer: &Viewer,
    tx: &mut PgConnection,
    selection: ProgrammeSelection,
) -> Result<ProgrammePreview> {
    let (mut preview, cards) = resolve(channels, viewer, tx, selection).await?;
    let expiry = chrono::DateTime::from_timestamp(preview.expires_at, 0)
        .ok_or_else(|| invalid("invalid_programme_expiry"))?;
    sqlx::query!(
        "DELETE FROM channel_previews WHERE owner_id=$1 AND expires_at<now()",
        viewer.owner
    )
    .execute(&mut *tx)
    .await?;
    sqlx::query!(
        "INSERT INTO channel_previews(id,owner_id,document,expires_at) VALUES($1,$2,$3,$4)",
        preview.id,viewer.owner,json!({"kind":KIND,"preview":&preview}),expiry
    ).execute(tx).await?;
    // Attach the presentation only to this response. Keep the stored
    // preview and the definition it can publish independent of artwork.
    preview.cards = cards;
    Ok(preview)
}

pub(super) async fn publish(
    channels: &PostgresChannelRepository,
    viewer: &Viewer,
    tx: &mut PgConnection,
    preview_id: Uuid,
    hash: &str,
    subset: bool,
    replace: Option<ProgrammeVersion>,
) -> Result<Stored> {
    let value = sqlx::query_scalar!(
        r#"SELECT document->'preview' AS "value!" FROM ferrex.channel_previews
            WHERE owner_id=$1 AND id=$2 AND expires_at>now()
              AND document->>'kind'='collection_order' FOR UPDATE"#,
        viewer.owner,
        preview_id
    )
    .fetch_optional(&mut *tx)
    .await?
    .ok_or_else(|| conflict("channel_preview_expired"))?;
    let preview: ProgrammePreview = serde_json::from_value(value)?;
    if preview.id != preview_id
        || preview.content_hash != hash
        || preview.subset() != subset
    {
        return Err(conflict("channel_review_required"));
    }
    let (evaluated, _) =
        resolve(channels, viewer, tx, preview.selection.clone()).await?;
    if evaluated.content_hash != hash {
        return Err(conflict("channel_source_changed"));
    }
    if let Some(expected) = replace {
        let mut record = viewer.read(tx, expected.channel).await?;
        if record.version() != expected
            || record.source.collection != preview.source.collection
        {
            return Err(conflict("channel_revision_changed"));
        }
        record.definition.revision = record
            .definition
            .revision
            .checked_add(1)
            .ok_or_else(|| conflict("channel_revision_exhausted"))?;
        record.definition.preview = preview;
        if !record.session.has_started && record.session.ticket.is_none() {
            record.install();
        }
        return Ok(record);
    }
    let id = Uuid::now_v7();
    Ok(Stored {
        kind: KIND.into(),
        session: new_programme_session(id, 1, &preview.entries),
        source: preview.source,
        independent: preview.independent(),
        definition: Definition {
            id,
            revision: 1,
            archived: false,
            preview,
        },
    })
}
