//! A saved Browse order may outlive a watch or catalog revision.
use super::*;
use library_surface::SurfaceId;

async fn jump(
    scoped: bool,
    mode: ViewMode,
) -> (State, HttpFixture, SurfaceId, library_surface::MediaKey) {
    let (mut state, server, libraries) = fixture_with_movies(600).await;
    let id = libraries[0].id;
    metadata(&mut state, libraries).await;
    capabilities(&mut state).await;
    *server.first_cards.lock().unwrap() = Prefix::Inline;
    library_surface::retained_mut(&mut state).preferences.browse = mode;
    let (surface, task) = if scoped {
        state.domains.ui.state.scope = Scope::Library(id);
        state.tab_manager.set_active_tab(TabId::Library(id));
        (
            SurfaceId::Library(id),
            scoped_indices::reconcile(&mut state),
        )
    } else {
        (SurfaceId::BrowseAll, reconcile(&mut state))
    };
    drop(apply(&mut state, output(task).await));
    let index = if scoped {
        scoped_indices::applied(&state, id).unwrap().as_ref()
    } else {
        applied(&state).unwrap()
    };
    let target = index.index.movies[150];
    assert!(
        card_summaries::lookup(
            &state,
            target.media_id,
            Some(target.library_id)
        )
        .is_none()
    );
    let g = crate::domains::ui::views::library::geometry(
        &state,
        mode,
        state.window_size.width,
    );
    let y = (150 / g.columns) as f32 * g.row_height
        + if scoped {
            0.
        } else {
            library_surface::SurfaceGeometry::SECTION_HEIGHT
        };
    library_surface::retained_mut(&mut state)
        .surface_mut(surface)
        .scroll_y = y;
    server.watch_sequence.fetch_add(1, Ordering::SeqCst);
    (state, server, surface, target)
}

#[tokio::test]
async fn distant_jump_replaces_stale_index_then_fills_the_same_viewport_once() {
    for mode in [ViewMode::Posters, ViewMode::Wide] {
        for scoped in [true, false] {
            let (mut state, server, surface, target) = jump(scoped, mode).await;
            let before =
                library_surface::retained(&state).surfaces[&surface].scroll_y;
            let stale = output(card_summaries::ensure_browse(&mut state)).await;
            let task = apply(&mut state, stale).task;
            assert!(card_summaries::error(&state).is_none());
            assert!(
                startup_outputs(card_summaries::ensure_browse(&mut state))
                    .await
                    .is_empty()
            );
            drop(apply(&mut state, output(task).await));
            drop(card_summaries::reconcile(&mut state));
            assert_eq!(
                library_surface::retained(&state).surfaces[&surface].scroll_y,
                before
            );
            let fresh = output(card_summaries::ensure_browse(&mut state)).await;
            drop(apply(&mut state, fresh));
            assert!(
                card_summaries::lookup(
                    &state,
                    target.media_id,
                    Some(target.library_id)
                )
                .unwrap()
                .summary
                .is_some()
            );
            assert_no_rich(&server.calls);
            let calls = server.calls.lock().unwrap();
            let indices: Vec<_> = calls
                .iter()
                .filter(|(p, _)| p.ends_with("/indices/all"))
                .collect();
            assert_eq!(indices.len(), 2);
            assert_eq!(indices[0].1["filters"], indices[1].1["filters"]);
            let requests: Vec<_> = calls
                .iter()
                .filter(|(p, _)| p.ends_with("/cards:resolve"))
                .collect();
            assert_eq!(requests.len(), 2);
            assert_eq!(requests[0].1["expected"]["watch_sequence"], 8);
            assert_eq!(requests[1].1["expected"]["watch_sequence"], 9);
        }
    }
}

#[tokio::test]
async fn a_second_conflict_stops_and_explicit_retry_can_resume() {
    let (mut state, server, _, target) = jump(false, ViewMode::Posters).await;
    let stale = output(card_summaries::ensure_browse(&mut state)).await;
    let next = output(apply(&mut state, stale).task).await;
    drop(apply(&mut state, next));
    drop(card_summaries::reconcile(&mut state));
    server.catalog_sequence.fetch_add(1, Ordering::SeqCst);
    let stale = output(card_summaries::ensure_browse(&mut state)).await;
    assert!(
        startup_outputs(apply(&mut state, stale).task)
            .await
            .is_empty()
    );
    assert!(card_summaries::error(&state).is_some());
    assert!(
        startup_outputs(card_summaries::ensure_browse(&mut state))
            .await
            .is_empty()
    );
    assert!(
        card_summaries::lookup(
            &state,
            target.media_id,
            Some(target.library_id)
        )
        .is_none()
    );
    let task =
        card_summaries::update(&mut state, card_summaries::Message::Retry);
    assert!(card_summaries::error(&state).is_none());
    let next = output(task).await;
    drop(apply(&mut state, next));
    drop(card_summaries::reconcile(&mut state));
    let fresh = output(card_summaries::ensure_browse(&mut state)).await;
    drop(apply(&mut state, fresh));
    assert!(
        card_summaries::lookup(
            &state,
            target.media_id,
            Some(target.library_id)
        )
        .unwrap()
        .summary
        .is_some()
    );
    let calls = server.calls.lock().unwrap();
    assert_eq!(
        calls
            .iter()
            .filter(|(p, _)| p.ends_with("/cards:resolve"))
            .count(),
        3
    );
    assert_eq!(
        calls
            .iter()
            .filter(|(p, _)| p.ends_with("/indices/all"))
            .count(),
        3
    );
}

#[tokio::test]
async fn a_late_conflict_never_replaces_a_newer_query_or_a_different_view() {
    let (mut state, server, _, _) = jump(false, ViewMode::Wide).await;
    let stale = output(card_summaries::ensure_browse(&mut state)).await;
    let newer = submit(&mut state, false);
    let pending = pending_request(&state).unwrap();
    assert!(
        startup_outputs(apply(&mut state, stale).task)
            .await
            .is_empty()
    );
    assert_eq!(pending_request(&state), Some(pending));
    drop(apply(&mut state, output(newer).await));
    drop(card_summaries::reconcile(&mut state));
    server.watch_sequence.fetch_add(1, Ordering::SeqCst);
    let stale = output(card_summaries::ensure_browse(&mut state)).await;
    state.domains.ui.state.scope = Scope::Home;
    assert!(
        startup_outputs(apply(&mut state, stale).task)
            .await
            .is_empty()
    );
    assert!(card_summaries::error(&state).is_none());
    assert!(pending_request(&state).is_none());
}

#[tokio::test]
async fn failed_replacement_keeps_loaded_rows_and_a_working_retry() {
    for scoped in [true, false] {
        let (mut state, _server, surface, target) =
            jump(scoped, ViewMode::Posters).await;
        let first = match surface {
            SurfaceId::BrowseAll => applied(&state).unwrap().index.movies[0],
            SurfaceId::Library(id) => {
                scoped_indices::keys(&state, id).unwrap()[0]
            }
            _ => unreachable!(),
        };
        let stale = output(card_summaries::ensure_browse(&mut state)).await;
        let mut replacement = output(apply(&mut state, stale).task).await;
        let DomainMessage::Ui(UiMessage::Library(message)) = &mut replacement
        else {
            panic!("index reply")
        };
        match message {
            LibraryUiMessage::AllLibrariesLoaded(_, _, result)
            | LibraryUiMessage::ScopedIndexLoaded(_, _, _, result) => {
                *result = Err("disconnected".into())
            }
            _ => panic!("index reply"),
        }
        drop(apply(&mut state, replacement));
        assert!(card_summaries::error(&state).is_some());
        assert!(
            card_summaries::lookup(
                &state,
                first.media_id,
                Some(first.library_id)
            )
            .unwrap()
            .summary
            .is_some()
        );
        let retry =
            card_summaries::update(&mut state, card_summaries::Message::Retry);
        assert!(
            startup_outputs(card_summaries::update(
                &mut state,
                card_summaries::Message::Retry
            ))
            .await
            .is_empty()
        );
        drop(apply(&mut state, output(retry).await));
        drop(card_summaries::reconcile(&mut state));
        let fresh = output(card_summaries::ensure_browse(&mut state)).await;
        drop(apply(&mut state, fresh));
        assert!(
            card_summaries::lookup(
                &state,
                target.media_id,
                Some(target.library_id)
            )
            .unwrap()
            .summary
            .is_some()
        );
    }
}

#[tokio::test]
async fn a_late_conflict_cannot_issue_a_read_on_the_next_login() {
    let (mut state, server, _, _) = jump(true, ViewMode::Posters).await;
    let stale = output(card_summaries::ensure_browse(&mut state)).await;
    let grant = state.content_access.as_deref().cloned().unwrap();
    drop(crate::connection::testing::relogin(&mut state, grant));
    assert!(
        startup_outputs(apply(&mut state, stale).task)
            .await
            .is_empty()
    );
    assert_eq!(
        server
            .calls
            .lock()
            .unwrap()
            .iter()
            .filter(|(p, _)| p.ends_with("/indices/all"))
            .count(),
        1
    );
    assert!(card_summaries::error(&state).is_none());
}
