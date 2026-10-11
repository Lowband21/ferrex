use super::*;
use crate::domains::ui::collections::{
    self as collections, model::PublishedCollection, state::CollectionWorkspace,
};
use crate::domains::ui::{
    types::ViewState,
    views::library_surface::{self, SurfaceGeometry, SurfaceId},
};
use ferrex_core::{
    api::types::collections::*, domain::content_access::ContentAccessSnapshot,
};
use ferrex_model::{Library, LibraryLikeMut, LibraryType, Media, MovieBatchId};
use ferrex_player_api::{
    media_references::HydratedReference,
    services::api::ApiService,
    testing::{TestApiService, media_fixtures::movie_reference},
};
use ferrex_player_repository::{CatalogueOrigin, CatalogueReceipt, MediaRepo};
use std::sync::Arc;

async fn fixture(count: usize) -> (State, CollectionId, Vec<Media>) {
    let api = Arc::new(TestApiService::new("http://127.0.0.1:9"));
    let summary = api
        .list_collections(ListCollectionsRequest::default())
        .await
        .unwrap()
        .collections
        .remove(0);
    let mut detail = api
        .get_collection_detail(
            summary.identity.id,
            GetCollectionDetailRequest::default(),
        )
        .await
        .unwrap()
        .collection;
    detail.summary.media_scope = CollectionMediaScope::Types {
        media_types: vec![CollectionMediaKind::Movie],
    };
    let library =
        Library::new("Reference fixture".into(), LibraryType::Movies, vec![]);
    let media: Vec<_> = (1..=count as u64)
        .map(|i| {
            Media::Movie(Box::new(movie_reference(
                library.id,
                MovieBatchId::new(1).unwrap(),
                i,
            )))
        })
        .collect();
    let members: Vec<_> = media
        .iter()
        .enumerate()
        .map(|(i, m)| {
            let mut member = CollectionMember::new(
                ferrex_core::player_prelude::MediaOps::media_id(m),
                format!("Saved title {i}"),
                i as u32,
            );
            member.item_key = format!("saved-occurrence-{i}").into();
            member.availability.status = Availability::Available;
            member
        })
        .collect();
    detail.items_preview = members.clone();
    let id = detail.summary.identity.id;
    let mut state = State::new("http://127.0.0.1:9".into());
    let user = api.fetch_current_user().await.unwrap();
    state.is_authenticated = true;
    state.domains.auth.state.is_authenticated = true;
    state.domains.auth.state.auth_flow =
        ferrex_player_auth::AuthenticationFlow::Authenticated {
            user: user.clone(),
            mode: ferrex_player_auth::types::AuthenticationMode::Online,
        };
    state.api_service = api;
    let now = chrono::Utc::now();
    let grant = ContentAccessSnapshot {
        account_id: user.id,
        server_id: Uuid::new_v4(),
        policy_revision: 1,
        corpus_revision: 1,
        permitted_library_ids: vec![library.id],
        verified_at: now,
        expires_at: now + chrono::Duration::hours(1),
    };
    let mut repo = MediaRepo::new(
        rkyv::to_bytes::<rkyv::rancor::Error>(&vec![library.clone()]).unwrap(),
    )
    .unwrap();
    repo.set_catalogue_receipts(HashMap::from([(
        library.id,
        CatalogueReceipt {
            origin: CatalogueOrigin::Online,
            authority: Some(grant.clone()),
            ..Default::default()
        },
    )]));
    *state.media_repo.write() = Some(repo);
    state.content_access = Some(grant);
    state.window_size = iced::Size::new(1280.0, 900.0);
    collections::sync_collection_account(&mut state);
    let mut workspace = CollectionWorkspace::default();
    workspace
        .observe(PublishedCollection {
            detail: detail.clone(),
            members,
            complete: true,
        })
        .unwrap();
    let tab = collections_tab_mut(&mut state);
    tab.summaries.push(detail.summary);
    tab.workspaces.insert(id, workspace);
    state.domains.ui.state.view =
        ViewState::CollectionDetail { collection_id: id };
    (state, id, media)
}
fn flight(state: &State, id: CollectionId) -> HydrationFlight {
    collections_tab(state).unwrap().workspaces[&id]
        .media_hydration
        .flight
        .clone()
        .expect("bounded request")
}
fn response(
    flight: &HydrationFlight,
    media: &[Media],
) -> ReferenceHydrationResponse {
    let items = flight
        .request
        .media_ids
        .iter()
        .map(|id| {
            let m = media
                .iter()
                .find(|m| {
                    ferrex_core::player_prelude::MediaOps::media_id(*m) == *id
                })
                .unwrap()
                .clone();
            let library_id = match &m {
                Media::Movie(m) => m.library_id,
                _ => unreachable!(),
            };
            HydratedReference {
                media_id: *id,
                library_id: Some(library_id),
                media: Some(m),
            }
        })
        .collect();
    ReferenceHydrationResponse {
        request_id: flight.request.request_id,
        authority: flight.request.authority.clone(),
        items,
        session_fence: None,
    }
}
fn lookup(state: &State, id: MediaID) -> bool {
    state
        .domains
        .ui
        .state
        .repo_accessor
        .qualified_media(
            state.content_access.as_ref().unwrap(),
            None,
            &[QualifiedMediaQuery {
                media_id: id,
                expected_library: None,
            }],
        )
        .unwrap()
        .records[0]
        .is_some()
}
fn full_window(state: &mut State, id: CollectionId) {
    library_surface::retained_mut(state)
        .surface_mut(SurfaceId::Collection(id))
        .viewport_height = 40_000.0;
}

#[tokio::test]
async fn partial_catalogue_hydrates_saved_identity_without_replacing_membership()
 {
    let (mut state, id, media) = fixture(21).await;
    full_window(&mut state, id);
    for m in &media[..3] {
        let Media::Movie(m) = m else { unreachable!() };
        state
            .domains
            .library
            .state
            .repo_accessor
            .upsert(Media::Movie(m.clone()), &m.library_id)
            .unwrap();
    }
    let original = collections_tab(&state).unwrap().workspaces[&id]
        .published()
        .unwrap()
        .clone();
    let _ = start_passive(&mut state, id);
    let first = flight(&state, id);
    assert_eq!(first.request.media_ids.len(), 18);
    let _ = start_passive(&mut state, id);
    assert_eq!(
        flight(&state, id).request.request_id,
        first.request.request_id,
        "scroll/re-render demand coalesces"
    );
    let reply = response(&first, &media);
    let _ = loaded(&mut state, id, first, Ok(reply));
    for m in &media {
        assert!(lookup(
            &state,
            ferrex_core::player_prelude::MediaOps::media_id(m)
        ));
    }
    let workspace = &collections_tab(&state).unwrap().workspaces[&id];
    assert_eq!(workspace.published(), Some(&original));
    assert!(workspace.media_hydration.flight.is_none());
    assert!(workspace.media_hydration.failures.is_empty());
}

#[tokio::test]
async fn viewport_keeps_pending_occurrence_positions_and_large_batches_advance()
{
    let (mut state, id, media) = fixture(63).await;
    state.window_size.width = 400.0;
    for member in &mut collections_tab_mut(&mut state)
        .workspaces
        .get_mut(&id)
        .unwrap()
        .published
        .as_mut()
        .unwrap()
        .members[..20]
    {
        member.availability.status = Availability::Pending;
    }
    let _ = start_passive(&mut state, id);
    assert!(
        collections_tab(&state).unwrap().workspaces[&id]
            .media_hydration
            .flight
            .is_none(),
        "available members beyond pending rows are not the rendered window"
    );
    let layout = &state.domains.ui.state.scaled_layout;
    let geometry = SurfaceGeometry::new(
        library_surface::ViewMode::Wide,
        state.window_size.width - 32.0,
        layout.scale,
        layout.container_width,
        layout.poster_total_height + 2.0 * layout.v_animation_padding,
    );
    library_surface::retained_mut(&mut state)
        .surface_mut(SurfaceId::Collection(id))
        .scroll_y = 20.0 * geometry.row_height;
    let _ = start_passive(&mut state, id);
    let first = flight(&state, id);
    assert!(
        !first.request.media_ids.contains(
            &ferrex_core::player_prelude::MediaOps::media_id(&media[0])
        )
    );
    assert!(first.request.media_ids.contains(
        &ferrex_core::player_prelude::MediaOps::media_id(&media[20])
    ));
    let reply = response(&first, &media);
    let _ = loaded(&mut state, id, first, Ok(reply));

    let (mut state, id, media) = fixture(63).await;
    full_window(&mut state, id);
    let _ = start_passive(&mut state, id);
    let first = flight(&state, id);
    assert_eq!(first.request.media_ids.len(), 50);
    let reply = response(&first, &media);
    let _ = loaded(&mut state, id, first, Ok(reply));
    let second = flight(&state, id);
    assert_eq!(second.request.media_ids.len(), 13);
    let reply = response(&second, &media);
    let _ = loaded(&mut state, id, second, Ok(reply));
    assert!(
        collections_tab(&state).unwrap().workspaces[&id]
            .media_hydration
            .flight
            .is_none()
    );
}

#[tokio::test]
async fn explicit_play_hydrates_only_clicked_occurrence_across_generation_retry()
 {
    use iced::futures::StreamExt;
    let (mut state, id, media) = fixture(63).await;
    let original = collections_tab(&state).unwrap().workspaces[&id]
        .published()
        .unwrap()
        .clone();
    let key = original.members[62].item_key.clone();
    let target = ferrex_core::player_prelude::MediaOps::media_id(&media[62]);
    let _ = collections::update_collections_ui(
        &mut state,
        M::MemberAction {
            collection_id: id,
            item_key: key.clone(),
            play: true,
        },
    );
    let first = flight(&state, id);
    assert_eq!(first.request.media_ids, vec![target]);
    assert_eq!(first.occurrences.len(), 1);
    assert_eq!(first.occurrences.get(&key), Some(&target));
    let library = first.request.authority.permitted_library_ids[0];
    state
        .domains
        .library
        .state
        .repo_accessor
        .upsert(
            Media::Movie(Box::new(movie_reference(
                library,
                MovieBatchId::new(1).unwrap(),
                999,
            ))),
            &library,
        )
        .unwrap();
    let reply = response(&first, &media);
    let _ = loaded(&mut state, id, first.clone(), Ok(reply));
    assert!(
        !lookup(&state, target),
        "generation-stale payload was not installed"
    );
    let retry = flight(&state, id);
    assert_ne!(retry.request.request_id, first.request.request_id);
    assert_eq!(retry.request.media_ids, vec![target]);
    let reply = response(&retry, &media);
    let result = loaded(&mut state, id, retry, Ok(reply));
    let workspace = &collections_tab(&state).unwrap().workspaces[&id];
    assert_eq!(workspace.published(), Some(&original));
    assert!(
        workspace.media_hydration.flight.is_none(),
        "action completion must not start passive full reads"
    );
    assert!(lookup(&state, target));
    for item in &media[..62] {
        assert!(!lookup(
            &state,
            ferrex_core::player_prelude::MediaOps::media_id(item)
        ));
    }
    let mut messages = iced_runtime::task::into_stream(result.task)
        .expect("fenced Play continuation");
    assert!(
        matches!(messages.next().await, Some(iced_runtime::Action::Output(DomainMessage::Ui(crate::domains::ui::messages::UiMessage::Collections(M::HydratedMemberAction { collection_id, item_key, play: true, .. })))) if collection_id == id && item_key == key)
    );
}

#[tokio::test]
async fn action_queued_behind_passive_flight_stays_targeted_and_failure_does_not_expand()
 {
    let (mut state, id, media) = fixture(63).await;
    let key = collections_tab(&state).unwrap().workspaces[&id]
        .published()
        .unwrap()
        .members[62]
        .item_key
        .clone();
    let target = ferrex_core::player_prelude::MediaOps::media_id(&media[62]);
    let _ = super::super::member_media::ensure_presentation(&mut state, id);
    let passive = flight(&state, id);
    assert!(!passive.request.media_ids.contains(&target));
    let _ = start_action(&mut state, id, key, false);
    assert_eq!(
        flight(&state, id).request.request_id,
        passive.request.request_id,
        "action coalesces behind existing read"
    );
    let reply = response(&passive, &media);
    let _ = loaded(&mut state, id, passive, Ok(reply));
    let action = flight(&state, id);
    assert_eq!(action.request.media_ids, vec![target]);
    let result = loaded(&mut state, id, action, Err("target failed".into()));
    assert!(iced_runtime::task::into_stream(result.task).is_none());
    let hydration =
        &collections_tab(&state).unwrap().workspaces[&id].media_hydration;
    assert!(hydration.flight.is_none());
    assert!(hydration.action.is_none());
    assert!(hydration.failures.contains_key(&target));
    assert!(!lookup(&state, target));

    // A removed or newly unavailable click cannot fall back to other visible titles.
    let key = collections_tab(&state).unwrap().workspaces[&id]
        .published()
        .unwrap()
        .members[61]
        .item_key
        .clone();
    collections_tab_mut(&mut state)
        .workspaces
        .get_mut(&id)
        .unwrap()
        .published
        .as_mut()
        .unwrap()
        .members[61]
        .availability
        .status = Availability::Pending;
    let result = start_action(&mut state, id, key, true);
    assert!(iced_runtime::task::into_stream(result).is_none());
    assert!(
        collections_tab(&state).unwrap().workspaces[&id]
            .media_hydration
            .flight
            .is_none()
    );
    assert!(
        collections_tab(&state).unwrap().workspaces[&id]
            .media_hydration
            .action
            .is_none()
    );
}

#[tokio::test]
async fn failure_is_retryable_and_generation_change_discards_then_redemands() {
    let (mut state, id, media) = fixture(1).await;
    let _ = start_passive(&mut state, id);
    let first = flight(&state, id);
    let _ = loaded(&mut state, id, first, Err("isolated read failure".into()));
    assert_eq!(
        label(
            &state,
            id,
            ferrex_core::player_prelude::MediaOps::media_id(&media[0])
        ),
        "Details could not be loaded"
    );
    assert!(
        collections_tab(&state).unwrap().workspaces[&id]
            .media_hydration
            .flight
            .is_none()
    );
    let key = collections_tab(&state).unwrap().workspaces[&id]
        .published()
        .unwrap()
        .members[0]
        .item_key
        .clone();
    let _ = start_action(&mut state, id, key, false);
    let retry = flight(&state, id);
    let library = retry.request.authority.permitted_library_ids[0];
    let unrelated =
        movie_reference(library, MovieBatchId::new(1).unwrap(), 999);
    state
        .domains
        .library
        .state
        .repo_accessor
        .upsert(Media::Movie(Box::new(unrelated)), &library)
        .unwrap();
    let reply = response(&retry, &media);
    let _ = loaded(&mut state, id, retry.clone(), Ok(reply));
    assert!(
        !lookup(&state, retry.request.media_ids[0]),
        "stale generation response was discarded"
    );
    let fresh = flight(&state, id);
    assert_ne!(fresh.request.request_id, retry.request.request_id);
    assert!(
        collections_tab(&state).unwrap().workspaces[&id]
            .media_hydration
            .action
            .is_some()
    );
    let reply = response(&fresh, &media);
    let _ = loaded(&mut state, id, fresh, Ok(reply));
    assert!(lookup(&state, retry.request.media_ids[0]));
}

#[tokio::test]
async fn removed_or_replaced_occurrence_and_changed_authority_cannot_install_old_reply()
 {
    let (mut state, id, media) = fixture(2).await;
    let _ = start_passive(&mut state, id);
    let first = flight(&state, id);
    collections_tab_mut(&mut state)
        .workspaces
        .get_mut(&id)
        .unwrap()
        .published
        .as_mut()
        .unwrap()
        .members
        .remove(0);
    let reply = response(&first, &media);
    let _ = loaded(&mut state, id, first.clone(), Ok(reply));
    assert!(!lookup(&state, first.request.media_ids[0]));
    assert!(lookup(&state, first.request.media_ids[1]));
    let (mut state, id, media) = fixture(1).await;
    let _ = start_passive(&mut state, id);
    let first = flight(&state, id);
    state.content_access.as_mut().unwrap().policy_revision += 1;
    let reply = response(&first, &media);
    let _ = loaded(&mut state, id, first, Ok(reply));
    assert!(
        collections_tab(&state).unwrap().workspaces[&id]
            .media_hydration
            .flight
            .is_none()
    );
    assert!(
        state
            .domains
            .ui
            .state
            .repo_accessor
            .qualified_media(
                state.content_access.as_ref().unwrap(),
                None,
                &[QualifiedMediaQuery {
                    media_id: ferrex_core::player_prelude::MediaOps::media_id(
                        &media[0]
                    ),
                    expected_library: None
                }]
            )
            .unwrap()
            .records[0]
            .is_none()
    );
}

#[tokio::test]
async fn leave_and_return_revokes_delayed_action_but_allows_current_authorized_metadata()
 {
    let (mut state, id, media) = fixture(1).await;
    let key = collections_tab(&state).unwrap().workspaces[&id]
        .published()
        .unwrap()
        .members[0]
        .item_key
        .clone();
    let _ = start_action(&mut state, id, key.clone(), false);
    let first = flight(&state, id);
    let visit = collections_tab(&state).unwrap().workspaces[&id]
        .media_hydration
        .visit;
    collections::member_media_route_left(&mut state);
    state.domains.ui.state.view = ViewState::Library;
    state.domains.ui.state.view =
        ViewState::CollectionDetail { collection_id: id };
    let reply = response(&first, &media);
    let update = loaded(&mut state, id, first, Ok(reply));
    assert!(
        iced_runtime::task::into_stream(update.task).is_none(),
        "completion did not queue an action from an earlier visit"
    );
    assert!(lookup(
        &state,
        ferrex_core::player_prelude::MediaOps::media_id(&media[0])
    ));
    let update = collections::update_collections_ui(
        &mut state,
        M::HydratedMemberAction {
            collection_id: id,
            item_key: key,
            play: true,
            visit,
        },
    );
    assert!(iced_runtime::task::into_stream(update.task).is_none());
    assert!(
        matches!(state.domains.ui.state.view,ViewState::CollectionDetail {collection_id} if collection_id==id)
    );
}

#[tokio::test]
async fn early_demand_waits_for_repository_then_deduplicates_occurrences() {
    let (mut state, id, media) = fixture(1).await;
    let retained = state.media_repo.write().take();
    let _ = start_passive(&mut state, id);
    assert!(
        collections_tab(&state).unwrap().workspaces[&id]
            .media_hydration
            .flight
            .is_none()
    );
    *state.media_repo.write() = retained;
    let workspace = collections_tab_mut(&mut state)
        .workspaces
        .get_mut(&id)
        .unwrap();
    let mut duplicate =
        workspace.published.as_ref().unwrap().members[0].clone();
    duplicate.item_key = "second-occurrence".into();
    workspace
        .published
        .as_mut()
        .unwrap()
        .members
        .push(duplicate);
    let update = collections::update_collections_ui(
        &mut state,
        M::EnsureMemberMedia(id),
    );
    assert!(iced_runtime::task::into_stream(update.task).is_some());
    let requested = flight(&state, id);
    assert_eq!(requested.request.media_ids.len(), 1);
    assert_eq!(requested.occurrences.len(), 2);
    let reply = response(&requested, &media);
    let _ = loaded(&mut state, id, requested, Ok(reply));
    assert_eq!(
        collections_tab(&state).unwrap().workspaces[&id]
            .published()
            .unwrap()
            .members
            .len(),
        2
    );
}

#[tokio::test]
async fn repeated_generation_churn_stops_automatic_action_retry_until_explicit_demand()
 {
    let (mut state, id, media) = fixture(1).await;
    let key = collections_tab(&state).unwrap().workspaces[&id]
        .published()
        .unwrap()
        .members[0]
        .item_key
        .clone();
    let _ = start_action(&mut state, id, key.clone(), false);
    for index in 0..3 {
        let pending = flight(&state, id);
        let library = pending.request.authority.permitted_library_ids[0];
        state
            .domains
            .library
            .state
            .repo_accessor
            .upsert(
                Media::Movie(Box::new(movie_reference(
                    library,
                    MovieBatchId::new(1).unwrap(),
                    100 + index,
                ))),
                &library,
            )
            .unwrap();
        let reply = response(&pending, &media);
        let _ = loaded(&mut state, id, pending, Ok(reply));
    }
    let workspace = &collections_tab(&state).unwrap().workspaces[&id];
    assert!(workspace.media_hydration.flight.is_none());
    assert!(workspace.media_hydration.action.is_none());
    assert_eq!(workspace.media_hydration.failures.len(), 1);
    let _ = start_passive(&mut state, id);
    assert!(
        collections_tab(&state).unwrap().workspaces[&id]
            .media_hydration
            .flight
            .is_none()
    );
    let _ = start_action(&mut state, id, key, false);
    assert_eq!(
        collections_tab(&state).unwrap().workspaces[&id]
            .media_hydration
            .generation_retries,
        0
    );
    let requested = flight(&state, id);
    let reply = response(&requested, &media);
    let _ = loaded(&mut state, id, requested, Ok(reply));
    assert!(lookup(
        &state,
        ferrex_core::player_prelude::MediaOps::media_id(&media[0])
    ));
}

#[tokio::test]
async fn fresh_authority_demand_supersedes_old_flight_and_old_reply_preserves_new_request()
 {
    let (mut state, id, media) = fixture(1).await;
    let _ = start_passive(&mut state, id);
    let old = flight(&state, id);
    let grant = state.content_access.as_mut().unwrap();
    grant.policy_revision += 1;
    let grant = grant.clone();
    state
        .media_repo
        .write()
        .as_mut()
        .unwrap()
        .set_catalogue_receipts(
            grant
                .permitted_library_ids
                .iter()
                .map(|library| {
                    (
                        *library,
                        CatalogueReceipt {
                            origin: CatalogueOrigin::Online,
                            authority: Some(grant.clone()),
                            ..Default::default()
                        },
                    )
                })
                .collect(),
        );
    let _ = start_passive(&mut state, id);
    let new = flight(&state, id);
    assert_ne!(new.request.request_id, old.request.request_id);
    let reply = response(&old, &media);
    let _ = loaded(&mut state, id, old, Ok(reply));
    assert_eq!(
        flight(&state, id).request.request_id,
        new.request.request_id
    );
    let reply = response(&new, &media);
    let _ = loaded(&mut state, id, new, Ok(reply));
    assert!(lookup(
        &state,
        ferrex_core::player_prelude::MediaOps::media_id(&media[0])
    ));
}

#[tokio::test]
async fn concurrently_installed_action_completes_through_visit_fence_without_another_read()
 {
    use iced::futures::StreamExt;
    let (mut state, id, media) = fixture(1).await;
    let key = collections_tab(&state).unwrap().workspaces[&id]
        .published()
        .unwrap()
        .members[0]
        .item_key
        .clone();
    let _ = start_action(&mut state, id, key.clone(), false);
    let requested = flight(&state, id);
    let Media::Movie(movie) = &media[0] else {
        unreachable!()
    };
    state
        .domains
        .library
        .state
        .repo_accessor
        .upsert(media[0].clone(), &movie.library_id)
        .unwrap();
    let reply = response(&requested, &media);
    let update = loaded(&mut state, id, requested, Ok(reply));
    assert!(
        collections_tab(&state).unwrap().workspaces[&id]
            .media_hydration
            .flight
            .is_none()
    );
    let mut messages = iced_runtime::task::into_stream(update.task)
        .expect("pending Details must be completed");
    let Some(iced_runtime::Action::Output(DomainMessage::Ui(
        crate::domains::ui::messages::UiMessage::Collections(
            M::HydratedMemberAction {
                collection_id,
                item_key,
                play,
                visit,
            },
        ),
    ))) = messages.next().await
    else {
        panic!("expected fenced action");
    };
    assert_eq!(collection_id, id);
    assert_eq!(item_key, key);
    assert!(!play);
    collections::member_media_route_left(&mut state);
    let update = collections::update_collections_ui(
        &mut state,
        M::HydratedMemberAction {
            collection_id,
            item_key,
            play,
            visit,
        },
    );
    assert!(
        iced_runtime::task::into_stream(update.task).is_none(),
        "resolved action remains fenced at final consumption"
    );
}
