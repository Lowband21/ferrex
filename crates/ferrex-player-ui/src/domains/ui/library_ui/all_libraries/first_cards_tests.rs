//! Exercise the real HTTP hint, fallback and the index-to-card handoff.
use super::*;
use library_surface::SurfaceId;

#[tokio::test]
async fn cold_first_cards_cover_all_and_single_library_in_both_layouts() {
    for mode in [ViewMode::Posters, ViewMode::Wide] {
        for scoped in [false, true] {
            let (mut state, server, libraries) = fixture().await;
            let id = libraries[0].id;
            metadata(&mut state, libraries).await;
            capabilities(&mut state).await;
            *server.first_cards.lock().unwrap() = Prefix::Inline;
            library_surface::retained_mut(&mut state).preferences.browse = mode;
            let task = if scoped {
                state.domains.ui.state.scope = Scope::Library(id);
                state.tab_manager.set_active_tab(TabId::Library(id));
                scoped_indices::reconcile(&mut state)
            } else {
                reconcile(&mut state)
            };
            let count = card_summaries::first_cards(&state);
            assert!((1..=MEDIA_CARDS_LIMIT).contains(&count));
            drop(apply(&mut state, output(task).await));
            let first = if scoped {
                scoped_indices::keys(&state, id).unwrap()[0]
            } else {
                applied(&state).unwrap().index.movies[0]
            };
            let card = card_summaries::lookup(
                &state,
                first.media_id,
                Some(first.library_id),
            )
            .unwrap();
            assert_eq!(
                card.summary.unwrap().title,
                format!("Distinct summary {}", first.media_id)
            );
            assert_eq!(card_summaries::first_cards(&state), 0);
            assert!(
                startup_outputs(card_summaries::ensure_browse(&mut state))
                    .await
                    .is_empty()
            );
            assert_no_rich(&server.calls);
            let calls = server.calls.lock().unwrap();
            assert_eq!(
                calls
                    .iter()
                    .filter(|(p, _)| p.ends_with("/indices/all"))
                    .count(),
                1
            );
            assert!(!calls.iter().any(|(p, _)| p.ends_with("/cards:resolve")));
        }
    }
}

#[tokio::test]
async fn cold_first_cards_are_bounded_and_do_not_starve_later_rows() {
    let (mut state, server, libraries) = fixture_with_movies(200).await;
    metadata(&mut state, libraries).await;
    capabilities(&mut state).await;
    *server.first_cards.lock().unwrap() = Prefix::Inline;
    let surface = library_surface::retained_mut(&mut state)
        .surface_mut(SurfaceId::BrowseAll);
    surface.viewport_height = 20000.;
    surface.scroll_y = 1000.;
    assert_eq!(card_summaries::first_cards(&state), 0);
    library_surface::retained_mut(&mut state)
        .surface_mut(SurfaceId::BrowseAll)
        .scroll_y = 0.;
    assert_eq!(card_summaries::first_cards(&state), MEDIA_CARDS_LIMIT);
    let message = output(reconcile(&mut state)).await;
    drop(apply(&mut state, message));
    let more = applied(&state).unwrap().index.movies[MEDIA_CARDS_LIMIT];
    let next = output(card_summaries::ensure_browse(&mut state)).await;
    drop(apply(&mut state, next));
    assert!(
        card_summaries::lookup(&state, more.media_id, Some(more.library_id))
            .unwrap()
            .summary
            .is_some()
    );
    let calls = server.calls.lock().unwrap();
    let batches = calls
        .iter()
        .filter(|(p, _)| p.ends_with("/cards:resolve"))
        .collect::<Vec<_>>();
    assert_eq!(batches.len(), 1);
    assert_eq!(
        batches[0].1["media_ids"][0],
        serde_json::json!(more.media_id)
    );
}

#[tokio::test]
async fn broken_or_oversized_prefix_leaves_the_index_available() {
    for prefix in [Prefix::Broken, Prefix::Oversized] {
        let (mut state, server, libraries) = fixture().await;
        metadata(&mut state, libraries).await;
        capabilities(&mut state).await;
        *server.first_cards.lock().unwrap() = prefix;
        let message = output(reconcile(&mut state)).await;
        drop(apply(&mut state, message));
        let first = applied(&state).unwrap().index.movies[0];
        assert!(card_summaries::has_no_published_data(&state));
        let next = output(card_summaries::ensure_browse(&mut state)).await;
        drop(apply(&mut state, next));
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
    }
}

#[tokio::test]
async fn invalid_first_cards_fall_back_without_discarding_an_accepted_index() {
    for failure in [
        "order", "owner", "stamp", "request", "session", "scope", "index",
    ] {
        let (mut state, server, libraries) = fixture().await;
        let ids = [libraries[0].id, libraries[1].id];
        metadata(&mut state, libraries).await;
        capabilities(&mut state).await;
        *server.first_cards.lock().unwrap() = Prefix::Inline;
        let mut message = output(reconcile(&mut state)).await;
        let DomainMessage::Ui(UiMessage::Library(
            LibraryUiMessage::AllLibrariesLoaded(_, _, Ok(page)),
        )) = &mut message
        else {
            panic!("expected Browse page")
        };
        let cards = &mut page.first_cards.as_mut().unwrap().wire;
        match failure {
            "order" => cards.items.swap(0, 1),
            "owner" => {
                cards.items[0].library_id = ids
                    .into_iter()
                    .find(|&id| Some(id) != cards.items[0].library_id)
            }
            "stamp" => cards.stamp.watch_sequence += 1,
            "request" => cards.request_id = Uuid::new_v4(),
            "session" => {
                let grant = state.content_access.as_deref().cloned().unwrap();
                drop(crate::connection::testing::relogin(&mut state, grant));
            }
            "scope" => state.domains.ui.state.scope = Scope::Home,
            "index" => page.index.request_id = Uuid::new_v4(),
            _ => unreachable!(),
        }
        drop(apply(&mut state, message));
        assert!(card_summaries::has_no_published_data(&state), "{failure}");
        if matches!(failure, "session" | "scope" | "index") {
            continue;
        }
        let key = applied(&state).unwrap().index.movies[0];
        let reply = output(card_summaries::ensure_browse(&mut state)).await;
        drop(apply(&mut state, reply));
        assert!(
            card_summaries::lookup(&state, key.media_id, Some(key.library_id))
                .unwrap()
                .summary
                .is_some()
        );
    }
}
