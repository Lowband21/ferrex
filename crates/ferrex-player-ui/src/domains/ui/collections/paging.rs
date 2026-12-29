//! The collection owns membership pages. The library still requests only the
//! cards in the visible window, even when a search needs the whole membership.
use super::{
    CollectionId, CollectionItemsLoadState, CollectionItemsPayload,
    CollectionsTabState, State, collections_tab, model::CollectionViewOrder,
};
#[cfg(test)]
use crate::domains::ui::views::{
    collections,
    library_surface::{self, SurfaceId},
};

#[derive(Clone, Debug)]
pub(super) struct Read {
    version: super::CollectionVersion,
    cursors: std::collections::HashSet<String>,
}

/// Every accepted continuation must advance. Keep the previous page intact
/// on a broken cursor so the same request can be retried.
pub(super) fn validate(
    tab: &mut CollectionsTabState,
    id: CollectionId,
    payload: CollectionItemsPayload,
    append: bool,
) -> Result<CollectionItemsPayload, String> {
    let reads = &mut tab.async_state.item_cursors;
    if !append {
        reads.remove(&id);
    }
    if reads
        .get(&id)
        .is_some_and(|read| read.version != payload.version)
    {
        // A fresh first page is required. Retain the readable prefix until
        // the viewer retries, but never append a different saved order.
        reads.remove(&id);
        if let Some(items) = tab.item_states.get_mut(&id) {
            items.page = None;
        }
        return Err("This collection changed. Reload its titles.".into());
    }
    if let Some(next) = &payload.page.next_cursor {
        if next.trim().is_empty()
            || payload.items.is_empty()
            || !reads
                .entry(id)
                .or_insert_with(|| Read {
                    version: payload.version.clone(),
                    cursors: Default::default(),
                })
                .cursors
                .insert(next.clone())
        {
            return Err(
                "The server did not advance to the next page of titles.".into(),
            );
        }
    } else {
        reads.remove(&id);
    }
    Ok(payload)
}

/// A normal continuation can extend the observed source in place. Edits,
/// saves, reordered pages and newer definitions go through the full observer.
pub(super) fn extend(
    tab: &mut CollectionsTabState,
    id: CollectionId,
    offset: usize,
) -> bool {
    let Some(super::CollectionDetailLoadState::Loaded(detail)) =
        tab.detail_states.get(&id)
    else {
        return false;
    };
    let Some(w) = tab.workspaces.get_mut(&id) else {
        return false;
    };
    if w.is_editing()
        || w.edit_loading
        || w.saved_context.is_some()
        || w.edit_source.is_some()
    {
        return false;
    }
    let Some(published) = w.published.as_mut() else {
        return false;
    };
    if published.complete
        || published.members.len() != offset
        || &published.detail != detail
    {
        return false;
    }
    published
        .members
        .extend_from_slice(&tab.item_states[&id].items[offset..]);
    w.source_changed();
    true
}

/// Called only after verifying that the member grid is on screen.
pub(super) fn needs_page(state: &State, id: CollectionId) -> bool {
    let Some(tab) = collections_tab(state) else {
        return false;
    };
    if !tab.item_states.get(&id).is_some_and(|items| {
        matches!(items.load_state, CollectionItemsLoadState::Loaded)
            && items.has_more()
    }) {
        return false;
    }
    let Some(workspace) = tab.workspaces.get(&id) else {
        return false;
    };
    if workspace.edit_loading
        || workspace.is_editing()
        || workspace.candidates.is_some()
        || workspace.published().is_none_or(|p| p.complete)
    {
        return false;
    }
    // A filter can hide an entire page. An unseen title can sort ahead of
    // every visible one. Both cases need all the remaining *keys*, not art.
    if workspace.view.filtered()
        || workspace.view.order != CollectionViewOrder::Saved
    {
        return true;
    }
    let Some(input) = workspace.library_input() else {
        return false;
    };
    // The shared grid already overscans two rows. Start one additional row
    // ahead, including a short page that never gets a scroll event.
    let count = input.rows.len();
    let (visible, columns) = super::member_media::window(state, id, count);
    visible.end.saturating_add(columns) >= count
}

#[cfg(test)]
mod tests {
    use super::super::{DomainMessage, Task};
    use super::*;
    use crate::domains::ui::collections::{
        self as feature, CollectionsMessage as Message, collections_tab_mut,
        commands::CollectionWorkspaceCommand as Command, update_collections_ui,
    };
    use ferrex_core::api::types::collections::{
        CollectionMediaKind, DEFAULT_COLLECTION_PAGE_LIMIT,
        MAX_COLLECTION_PAGE_LIMIT,
    };
    use ferrex_player_api::testing::TestApiService;
    use futures::StreamExt;
    use std::sync::Arc;

    async fn listing(count: usize) -> (State, CollectionId) {
        let (mut state, id, _) =
            feature::hydration::tests::fixture(count).await;
        let source = collections_tab(&state).unwrap().workspaces[&id]
            .published()
            .unwrap()
            .clone();
        let api = Arc::new(TestApiService::new("http://127.0.0.1:9"));
        api.upsert_collection(source.detail.clone(), source.members);
        state.api_service = api;
        feature::sync_collection_account(&mut state);
        collections_tab_mut(&mut state).mark_detail_loaded(source.detail);
        state.window_size = iced::Size::new(960.0, 680.0);
        (state, id)
    }
    async fn page(
        state: &mut State,
        task: Task<DomainMessage>,
    ) -> Task<DomainMessage> {
        let mut outputs =
            iced_runtime::task::into_stream(task).expect("page pending");
        while let Some(action) = outputs.next().await {
            if let iced_runtime::Action::Output(DomainMessage::Ui(
                crate::domains::ui::messages::UiMessage::Collections(
                    message @ Message::RequestCompleted { .. },
                ),
            )) = action
            {
                return update_collections_ui(state, message).task;
            }
        }
        panic!("no collection page");
    }

    #[tokio::test]
    async fn scrolling_the_native_grid_reaches_the_last_page_in_both_layouts() {
        use crate::domains::ui::{
            messages::UiMessage, views::library_surface::ViewMode,
        };
        use crate::testing::stage::Stage;
        let first = usize::from(DEFAULT_COLLECTION_PAGE_LIMIT);
        let second = first + usize::from(MAX_COLLECTION_PAGE_LIMIT);
        let total = second + 17;
        for mode in [ViewMode::Posters, ViewMode::Wide] {
            let (mut state, id) = listing(total).await;
            let surface = SurfaceId::Collection(id);
            let library = library_surface::retained_mut(&mut state);
            library.preferences.set(surface, mode);
            library.surface_mut(surface);
            let start = update_collections_ui(
                &mut state,
                Message::RetryDetailItems(id),
            );
            drop(page(&mut state, start.task).await);
            let mut stage =
                Stage::new(state.window_size.width, state.window_size.height);
            stage.point(
                collections::view_collection_detail(&state, id),
                470.,
                490.,
            );
            for count in [first, second, total] {
                assert_eq!(
                    collections_tab(&state).unwrap().item_states[&id]
                        .items
                        .len(),
                    count
                );
                let messages = stage.wheel(
                    collections::view_collection_detail(&state, id),
                    10000.,
                );
                let moved = messages
                    .into_iter()
                    .find_map(|message| match message {
                        UiMessage::Collections(
                            m @ Message::MemberMediaScrolled(..),
                        ) => Some(m),
                        _ => None,
                    })
                    .expect("wheel in the grid moved the viewport");
                let next = update_collections_ui(&mut state, moved);
                let tab = collections_tab(&state).unwrap();
                assert_eq!(
                    matches!(
                        tab.item_states[&id].load_state,
                        CollectionItemsLoadState::LoadingMore
                    ),
                    count < total
                );
                if count < total {
                    drop(page(&mut state, next.task).await);
                }
            }
            let last = format!("Saved title {}", total - 1);
            assert!(
                stage
                    .find(
                        collections::view_collection_detail(&state, id),
                        last.as_str()
                    )
                    .is_some(),
                "{mode:?}"
            );
        }
    }

    #[tokio::test]
    async fn near_end_prefetches_once_and_preserves_the_scroll_origin() {
        let n = usize::from(DEFAULT_COLLECTION_PAGE_LIMIT);
        let (mut state, id) = listing(n + 7).await;
        let start =
            update_collections_ui(&mut state, Message::RetryDetailItems(id));
        drop(page(&mut state, start.task).await);
        assert!(!needs_page(&state, id));
        let surface = SurfaceId::Collection(id);
        let geometry = collections::geometry(
            &state,
            library_surface::retained(&state).preferences.mode(surface),
        );
        let offset = (n / geometry.columns - 1) as f32 * geometry.row_height;
        library_surface::retained_mut(&mut state)
            .surface_mut(surface)
            .scroll_y = offset;
        assert!(needs_page(&state, id));
        let task = feature::presentation_changed(&mut state);
        assert!(!needs_page(&state, id));
        drop(page(&mut state, task).await);
        assert!(!needs_page(&state, id));
        let input = collections_tab(&state).unwrap().workspaces[&id]
            .library_input()
            .unwrap();
        assert_eq!(input.rows.len(), n + 7);
        assert_eq!(input.rows[n].title, format!("Saved title {n}"));
        assert!(!input.complete, "browsing does not authorize edits");
        assert_eq!(
            library_surface::retained(&state).surfaces[&surface].scroll_y,
            offset
        );
    }

    #[tokio::test]
    async fn a_failed_continuation_waits_for_retry_and_keeps_the_readable_prefix()
     {
        let n = usize::from(DEFAULT_COLLECTION_PAGE_LIMIT);
        let (mut state, id) = listing(n + 3).await;
        let start =
            update_collections_ui(&mut state, Message::RetryDetailItems(id));
        drop(page(&mut state, start.task).await);
        let surface = SurfaceId::Collection(id);
        library_surface::retained_mut(&mut state)
            .surface_mut(surface)
            .scroll_y = 50000.;
        assert!(needs_page(&state, id));
        drop(update_collections_ui(
            &mut state,
            Message::ItemsLoaded {
                collection_id: id,
                append: true,
                result: Err("Offline".into()),
            },
        ));
        assert!(!needs_page(&state, id));
        let items = &collections_tab(&state).unwrap().item_states[&id];
        let before = items.items.clone();
        assert_eq!(before.len(), n);
        let crate::domains::ui::messages::UiMessage::Collections(retry) =
            feature::retry_items(id, items)
        else {
            panic!("expected a collection retry")
        };
        assert!(matches!(retry, Message::LoadMoreItems(_)));
        let next = update_collections_ui(&mut state, retry);
        assert_eq!(
            collections_tab(&state).unwrap().item_states[&id].items,
            before
        );
        drop(page(&mut state, next.task).await);
        let items = &collections_tab(&state).unwrap().item_states[&id];
        assert_eq!(&items.items[..n], before);
        assert_eq!(items.items.len(), n + 3);
        assert!(!items.has_more());
    }

    #[tokio::test]
    async fn search_reaches_matches_beyond_an_entire_nonmatching_page() {
        let last = usize::from(
            DEFAULT_COLLECTION_PAGE_LIMIT + MAX_COLLECTION_PAGE_LIMIT,
        );
        let (mut state, id) = listing(last + 1).await;
        let start =
            update_collections_ui(&mut state, Message::RetryDetailItems(id));
        drop(page(&mut state, start.task).await);
        let command = |command| Message::Workspace {
            collection_id: id,
            command,
        };
        let query = format!("title {last}");
        let search =
            update_collections_ui(&mut state, command(Command::Query(query)));
        let next = page(&mut state, search.task).await;
        drop(page(&mut state, next).await);
        let workspace = &collections_tab(&state).unwrap().workspaces[&id];
        let input = workspace.library_input().unwrap();
        assert_eq!(input.rows.len(), 1);
        assert_eq!(input.rows[0].position, last as u32);
        assert_eq!(input.total_members, last + 1);
        drop(update_collections_ui(
            &mut state,
            command(Command::MediaKind(Some(CollectionMediaKind::Series))),
        ));
        assert!(
            collections_tab(&state).unwrap().workspaces[&id]
                .library_input()
                .unwrap()
                .rows
                .is_empty()
        );
        drop(update_collections_ui(
            &mut state,
            command(Command::ResetView),
        ));
        let workspace = &collections_tab(&state).unwrap().workspaces[&id];
        assert_eq!(workspace.library_input().unwrap().rows.len(), last + 1);
        assert!(workspace.view.permits_reorder());
    }

    #[tokio::test]
    async fn a_cycle_or_changed_revision_cannot_append_the_same_prefix_again() {
        let (mut state, id) = listing(80).await;
        let payload =
            feature::load_collection_items(state.api_service.clone(), id, None)
                .await
                .unwrap();
        let apply = |state: &mut State, append, page| {
            drop(update_collections_ui(
                state,
                Message::ItemsLoaded {
                    collection_id: id,
                    append,
                    result: Ok(page),
                },
            ));
        };
        apply(&mut state, false, payload.clone());
        apply(&mut state, true, payload.clone());
        let items = &collections_tab(&state).unwrap().item_states[&id];
        assert!(matches!(
            items.load_state,
            CollectionItemsLoadState::Error(_)
        ));
        assert!(items.has_more());
        assert_eq!(items.items, payload.items);
        assert!(!needs_page(&state, id));
        let mut changed = payload.clone();
        changed.version.revision += 1;
        changed.page.next_cursor = None;
        apply(&mut state, true, changed);
        let items = &collections_tab(&state).unwrap().item_states[&id];
        assert!(!items.has_more());
        assert_eq!(items.items, payload.items);
    }
}
