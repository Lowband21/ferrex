//! The collection endpoint takes a visible collection ID, title and policy.
//! Its resolved library set belongs to the returned evidence. A selected
//! collection is local to a single editor visit until Preview and Save.
use super::*;
use ferrex_player_api::services::api::ApiService;
use iced::widget::column;
use std::{collections::HashSet, sync::Arc};

#[derive(Debug, Clone)]
pub struct Choice {
    pub id: CollectionId,
    pub title: String,
    count: u32,
}

#[derive(Debug, Default)]
pub(in crate::domains::ui::channels) struct Picker {
    pub(super) visit: Uuid,
    pub(super) query: String,
    labels: Vec<Choice>,
    loading: Option<Uuid>,
    next: Option<String>,
    seen: HashSet<String>,
    failed: bool,
}

#[derive(Debug)]
pub(super) struct Picked {
    pub title: String,
    previous: Box<ChannelDraft>,
}

#[derive(Clone, Debug)]
pub enum Message {
    Begin(Uuid),
    Close(Uuid),
    Query(Uuid, String),
    More(Uuid),
    Page(Uuid, Result<(Vec<Choice>, Option<String>), ()>),
    Use(Uuid, CollectionId),
    Undo(Uuid),
}

fn load(
    s: &mut ChannelsState,
    api: Arc<dyn ApiService>,
    owner: Uuid,
) -> Task<DomainMessage> {
    let Some(overlay) = s.lineup.collections.as_mut() else {
        return Task::none();
    };
    let id = Uuid::new_v4();
    let cursor = overlay.next.clone();
    overlay.loading = Some(id);
    overlay.failed = false;
    task(
        s.epoch,
        async move {
            let page = api
                .list_collections(ListCollectionsRequest {
                    page: CollectionPagination {
                        cursor,
                        limit: DEFAULT_COLLECTION_PAGE_LIMIT
                            .min(MAX_COLLECTION_PAGE_LIMIT),
                    },
                    include_item_counts: true,
                    ..ListCollectionsRequest::default()
                })
                .await
                .map_err(|_| ())?;
            let choices = page
                .collections
                .into_iter()
                .filter(|row| {
                    (match row.visibility {
                        CollectionVisibility::Private => {
                            row.owner.user_id == Some(owner)
                        }
                        CollectionVisibility::Shared
                        | CollectionVisibility::Public => true,
                        CollectionVisibility::System => false,
                    }) && row.kind != CollectionKind::System
                        && row.owner.owner_type == CollectionOwnerType::User
                        && row.timestamps.archived_at.is_none()
                        && !row.identity.id.0.is_nil()
                })
                .map(|row| Choice {
                    id: row.identity.id,
                    title: row.title,
                    count: row.item_count,
                })
                .collect();
            Ok((choices, page.page.next_cursor))
        },
        move |result| ChannelsMessage::Collection(Message::Page(id, result)),
    )
}

pub(in crate::domains::ui::channels) fn update(
    s: &mut ChannelsState,
    owner: Option<Uuid>,
    api: Arc<dyn ApiService>,
    message: Message,
) -> Task<DomainMessage> {
    let Some(owner) = owner else {
        return Task::none();
    };
    if let Message::Close(visit) = message {
        if s.lineup
            .collections
            .as_ref()
            .is_some_and(|p| p.visit == visit)
        {
            s.lineup.collections = None;
        }
        return Task::none();
    }
    if let Message::Page(id, result) = message {
        if let Some(p) = &mut s.lineup.collections
            && p.loading == Some(id)
        {
            p.loading = None;
            match result {
                Err(()) => p.failed = true,
                Ok((rows, cursor)) => {
                    let mut known = p
                        .labels
                        .iter()
                        .map(|row| row.id)
                        .collect::<HashSet<_>>();
                    p.labels.extend(
                        rows.into_iter().filter(|row| known.insert(row.id)),
                    );
                    p.next = cursor
                        .filter(|v| !v.is_empty() && p.seen.insert(v.clone()));
                }
            }
        }
        return Task::none();
    }
    let Some(draft) = &mut s.draft else {
        return Task::none();
    };
    if s.busy
        || s.refresh_request.is_some()
        || s.preview.is_some()
        || s.save_attempt.is_some()
        || s.commands.pending.is_some()
        || s.lineup.pending.is_some()
        || s.archive_request.is_some()
        || s.preview_request.is_some()
    {
        return Task::none();
    }
    if let Message::Undo(token) = message {
        if token == s.draft_generation
            && let Some(picked) = s.lineup.picked.take()
        {
            let title = std::mem::take(&mut draft.title);
            *draft = *picked.previous;
            if !draft.title.trim().is_empty() || title != picked.title {
                draft.title = title;
            }
            s.draft_generation = Uuid::new_v4();
            reset_preview(s);
        }
        return Task::none();
    }
    if !s.collection_supported || draft.protected_source().is_some() {
        return Task::none();
    }
    match message {
        Message::Begin(token)
            if s.draft_generation == token
                && s.lineup.collections.is_none() =>
        {
            s.lineup.collections = Some(Picker {
                visit: Uuid::new_v4(),
                ..Default::default()
            });
            return load(s, api, owner);
        }
        Message::Query(visit, query) => {
            if let Some(p) = s.lineup.collections.as_mut()
                && p.visit == visit
            {
                p.query = query;
            }
        }
        Message::More(visit)
            if s.lineup.collections.as_ref().is_some_and(|p| {
                p.visit == visit
                    && p.loading.is_none()
                    && (p.next.is_some() || p.failed)
            }) =>
        {
            return load(s, api, owner);
        }
        Message::Use(visit, id) => {
            let Some(choice) = s
                .lineup
                .collections
                .as_ref()
                .filter(|p| p.visit == visit)
                .and_then(|p| p.labels.iter().find(|row| row.id == id))
                .cloned()
            else {
                return Task::none();
            };
            choose(s, id, choice.title);
        }
        _ => {}
    }
    Task::none()
}

/// Shared by the manual picker and a verified channel-builder selection.
pub(in crate::domains::ui::channels) fn choose(
    s: &mut ChannelsState,
    id: CollectionId,
    title: String,
) {
    let Some(draft) = s.draft.as_mut() else {
        return;
    };
    let previous = Box::new(draft.clone());
    if draft.title.trim().is_empty() {
        draft.title.clone_from(&title);
    }
    draft.original_source =
        Some(ChannelSource::Collection { collection_id: id });
    draft.manual = false;
    s.lineup.collections = None;
    s.lineup.picked = Some(Picked { title, previous });
    s.reset_picker();
    s.draft_generation = Uuid::new_v4();
    reset_preview(s);
}

/// In every other mode the server must echo the complete request. A fixed
/// collection can resolve into a different set of libraries on every preview.
pub(in crate::domains::ui::channels) fn accepts(
    draft: &ChannelDraft,
    preview: &ChannelPreview,
    owner: Option<Uuid>,
    grant: Option<&ferrex_player_api::content_access::ContentAccessReceipt>,
) -> bool {
    let Ok(request) = draft.request() else {
        return false;
    };
    let ChannelSource::Collection { collection_id } = request.source else {
        return request == preview.request;
    };
    let (Some(source), Some(grant)) =
        (preview.collection_source.as_ref(), grant)
    else {
        return false;
    };
    let resolved = &preview.request;
    grant.is_current(crate::host_now())
        && grant.account_id == source.owner_id
        && grant.server_id == source.server_id
        && source.corpus_revision == grant.corpus_revision
        && source.policy_revision == grant.policy_revision
        && source
            .libraries
            .iter()
            .all(|lib| grant.permitted_library_ids.contains(lib))
        && preview.schema_version == CHANNEL_SCHEMA_VERSION
        && !preview.preview_id.is_nil()
        && preview.entries.len() <= usize::from(request.policy.max_entries)
        && source.version == COLLECTION_SOURCE_VERSION
        && source.complete
        && source.collection_id == collection_id
        && source.kind != CollectionKind::System
        && source.expansion_version == 1
        && source.definition_revision > 0
        && (source.logical_count as usize) <= MAX_SOURCE_MEMBERS
        && (source.expanded_count as usize) <= MAX_SOURCE_EXPANSION
        && source.expanded_count as usize >= preview.entries.len()
        && !preview.content_hash.is_empty()
        && preview
            .entries
            .iter()
            .all(|entry| !entry.occurrence_id.is_nil())
        && preview
            .entries
            .iter()
            .map(|e| e.occurrence_id)
            .collect::<HashSet<_>>()
            .len()
            == preview.entries.len()
        && !source.owner_id.is_nil()
        && Some(source.owner_id) == owner
        && request.source == resolved.source
        && request.title == resolved.title
        && request.policy == resolved.policy
        && source.libraries.len() <= MAX_SOURCE_LIBRARIES
        && !source.libraries.iter().any(|lib| lib.0.is_nil())
        && source
            .libraries
            .iter()
            .copied()
            .eq(std::iter::once(resolved.library_id)
                .chain(resolved.additional_library_ids.iter().copied()))
        && source.libraries.iter().collect::<HashSet<_>>().len()
            == source.libraries.len()
}

pub(crate) fn view(state: &State) -> Option<Element<'_, UiMessage>> {
    let s = &state.domains.ui.state.channels;
    let p = s.lineup.collections.as_ref()?;
    let c = Context::new(state);
    let visit = p.visit;
    let query = p.query.trim().to_lowercase();
    let header = row![
        control(
            c,
            "Back to lineup",
            ChannelsMessage::Collection(Message::Close(visit)),
            true,
            false
        ),
        c.label("Choose a collection", 22.)
    ]
    .align_y(Alignment::Center)
    .spacing(c.scale(14.))
    .wrap();
    let mut body = column![
        header,
        c.muted("The saved lineup keeps the order you review.", 15.),
        tv::input(
            c,
            tv::Field::Collection(visit),
            !s.busy,
            text_input("Find a collection", &p.query)
                .style(crate::domains::ui::theme::TextInput::style())
                .on_input(move |value| ChannelsMessage::Collection(
                    Message::Query(visit, value)
                )
                .into())
                .padding(c.scale(10.))
        )
    ]
    .spacing(c.scale(14.))
    .width(Length::Fill);
    let mut matches = 0;
    for row in p
        .labels
        .iter()
        .filter(|r| r.title.to_lowercase().contains(&query))
    {
        matches += 1;
        let units = if row.count == 1 { "item" } else { "items" };
        let caption = column![
            c.label(&row.title, 17.),
            c.muted(format!("{} {units}", row.count), 14.)
        ]
        .width(Length::Fill)
        .spacing(c.scale(4.));
        body = body.push(panel(
            c,
            row![
                caption,
                control(
                    c,
                    "Choose",
                    ChannelsMessage::Collection(Message::Use(visit, row.id)),
                    !s.busy,
                    false
                )
            ]
            .align_y(Alignment::Center)
            .spacing(c.scale(14.)),
        ));
    }
    if p.loading.is_some() {
        body = body.push(c.muted("Loading collections…", 15.));
    } else if p.failed {
        body=body.push(c.muted("Couldn’t load collections. You can try again without losing the draft.",15.))
            .push(helper(c,Icon::RefreshCw,"Try again",ChannelsMessage::Collection(Message::More(visit)),!s.busy));
    } else if p.next.is_some() {
        if matches == 0 {
            body = body.push(
                c.muted("No matches in the collections loaded so far.", 15.),
            );
        }
        body = body.push(helper(
            c,
            Icon::ArrowDown,
            "Load more collections",
            ChannelsMessage::Collection(Message::More(visit)),
            !s.busy,
        ));
    } else if matches == 0 {
        body=body.push(c.muted(if query.is_empty(){"No available collections yet. You can add individual titles or use filters."}else{"No matching collections. Try another name."},15.));
    }
    let inner = container(body)
        .width(Length::Fill)
        .max_width(c.scale(830.))
        .padding(c.scale(22.));
    Some(
        scrollable(container(inner).center_x(Length::Fill))
            .id("lineup-collection-picker")
            .height(Length::Fill)
            .into(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use ferrex_player_api::testing::TestApiService;

    fn sample() -> (ChannelsState, CollectionId) {
        let collection_id = CollectionId(Uuid::new_v4());
        let draft = ChannelDraft {
            item_libraries: Default::default(),
            editing: None,
            title: "Friday nights".into(),
            library_id: LibraryId(Uuid::new_v4()),
            additional_library_ids: vec![],
            manual: false,
            items: vec![],
            genre: "Drama".into(),
            max_runtime: String::new(),
            filter_title: String::new(),
            policy: ChannelPolicy::default(),
            original_source: None,
        };
        (
            ChannelsState {
                epoch: Uuid::new_v4(),
                collection_supported: true,
                draft_generation: Uuid::new_v4(),
                draft: Some(draft),
                ..Default::default()
            },
            collection_id,
        )
    }

    #[tokio::test]
    async fn the_collection_picker_is_scoped_to_a_visit_and_a_choice_can_be_undone()
     {
        let (mut state, id) = sample();
        let api = Arc::new(TestApiService::new("http://127.0.0.1:9"));
        let user = Some(Uuid::new_v4());
        let original = state.draft.as_ref().unwrap().request().unwrap();
        let token = state.draft_generation;
        let send =
            |s: &mut ChannelsState, m| drop(update(s, user, api.clone(), m));
        let rows = || {
            Ok((
                vec![Choice {
                    id,
                    title: "Double features".into(),
                    count: 4,
                }],
                None,
            ))
        };
        send(&mut state, Message::Begin(token));
        let first = state.lineup.collections.as_ref().unwrap();
        let old = first.visit;
        let pending = first.loading.unwrap();
        send(&mut state, Message::Close(old));
        send(&mut state, Message::Begin(token));
        send(&mut state, Message::Page(pending, rows()));
        let active = state.lineup.collections.as_ref().unwrap();
        assert!(active.labels.is_empty());
        let visit = active.visit;
        let new = active.loading.unwrap();
        send(&mut state, Message::Page(new, rows()));
        send(&mut state, Message::Use(old, id));
        assert_eq!(state.draft.as_ref().unwrap().request().unwrap(), original);
        send(&mut state, Message::Use(visit, id));
        let request = state.draft.as_ref().unwrap().request().unwrap();
        assert_eq!(
            request.source,
            ChannelSource::Collection { collection_id: id }
        );
        assert_eq!(request.title, original.title);
        assert!(state.preview.is_none());
        assert!(state.save_attempt.is_none());
        let token = state.draft_generation;
        send(&mut state, Message::Undo(token));
        assert_eq!(state.draft.as_ref().unwrap().request().unwrap(), original);
    }

    #[test]
    fn only_complete_collection_evidence_can_change_preview_libraries() {
        let (mut state, collection_id) = sample();
        let draft = state.draft.as_mut().unwrap();
        draft.original_source =
            Some(ChannelSource::Collection { collection_id });
        let owner = Uuid::new_v4();
        let mut request = draft.request().unwrap();
        request.library_id = LibraryId(Uuid::new_v4());
        request.additional_library_ids = vec![LibraryId(Uuid::new_v4())];
        let mut preview = ChannelPreview {
            collection_source: Some(CollectionSourceEvidence {
                version: COLLECTION_SOURCE_VERSION,
                server_id: Uuid::new_v4(),
                owner_id: owner,
                collection_id,
                definition_revision: 1,
                kind: CollectionKind::Manual,
                rule_hash: None,
                published_revision: None,
                policy_revision: 1,
                corpus_revision: 1,
                libraries: vec![
                    request.library_id,
                    request.additional_library_ids[0],
                ],
                logical_count: 0,
                logical_hash: "rows".into(),
                expanded_count: 0,
                expansion_hash: "expanded".into(),
                programming_hash: "programming".into(),
                expansion_version: 1,
                complete: true,
                evaluated_at: 1,
            }),
            preview_id: Uuid::new_v4(),
            schema_version: CHANNEL_SCHEMA_VERSION,
            expires_at: i64::MAX,
            content_hash: "preview".into(),
            request,
            entries: vec![],
            warnings: vec![],
            authoring_provenance: None,
        };
        let source = preview.collection_source.as_ref().unwrap();
        let now = chrono::Utc::now();
        let grant = ferrex_player_api::testing::stubs::api::access_receipt(
            ferrex_core::domain::content_access::ContentAccessSnapshot {
                account_id: owner,
                server_id: source.server_id,
                corpus_revision: 1,
                policy_revision: 1,
                permitted_library_ids: source.libraries.clone(),
                verified_at: now,
                expires_at: now + chrono::Duration::hours(1),
            },
        );
        assert!(accepts(draft, &preview, Some(owner), Some(&grant)));
        assert!(!accepts(draft, &preview, Some(owner), None));
        let mut stale = preview.clone();
        stale.collection_source.as_mut().unwrap().policy_revision += 1;
        assert!(!accepts(draft, &stale, Some(owner), Some(&grant)));
        assert!(!accepts(
            draft,
            &preview,
            Some(Uuid::new_v4()),
            Some(&grant)
        ));
        let mut changed = preview.clone();
        changed.request.source = ChannelSource::Collection {
            collection_id: CollectionId(Uuid::new_v4()),
        };
        assert!(!accepts(draft, &changed, Some(owner), Some(&grant)));
        preview.collection_source.as_mut().unwrap().complete = false;
        assert!(!accepts(draft, &preview, Some(owner), Some(&grant)));
        preview.collection_source.as_mut().unwrap().complete = true;
        preview.request.additional_library_ids.clear();
        assert!(!accepts(draft, &preview, Some(owner), Some(&grant)));
    }
}
