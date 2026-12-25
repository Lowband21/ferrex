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

pub(crate) async fn fixture(count: usize) -> (State, CollectionId, Vec<Media>) {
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
    // Model the signed-in viewer’s manual collection. The generic sample is
    // system-owned, so it cannot exercise Add titles or the TV editor handoff.
    detail.summary.owner.owner_type = CollectionOwnerType::User;
    detail.summary.owner.user_id = Some(user.id);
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
    state.content_access = Some(
        ferrex_player_api::testing::stubs::api::access_receipt(grant),
    );
    crate::connection::testing::bind(&mut state);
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
    capability(&mut state, Ok(false)).await;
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
    collections_tab_mut(&mut state)
        .workspaces
        .get_mut(&id)
        .unwrap()
        .source_changed();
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
    collections_tab_mut(&mut state)
        .workspaces
        .get_mut(&id)
        .unwrap()
        .source_changed();
    let reply = response(&first, &media);
    let _ = loaded(&mut state, id, first.clone(), Ok(reply));
    assert!(!lookup(&state, first.request.media_ids[0]));
    assert!(lookup(&state, first.request.media_ids[1]));
    let (mut state, id, media) = fixture(1).await;
    let _ = start_passive(&mut state, id);
    let first = flight(&state, id);
    ferrex_player_api::testing::stubs::api::edit_receipt(
        state.content_access.as_mut().unwrap(),
        |a| a.policy_revision += 1,
    );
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
    workspace.source_changed();
    let update = start_passive(&mut state, id);
    assert!(iced_runtime::task::into_stream(update).is_some());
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
    ferrex_player_api::testing::stubs::api::edit_receipt(grant, |a| {
        a.policy_revision += 1
    });
    // A changed policy is a new session of the lifecycle (D6).
    crate::connection::testing::bind(&mut state);
    let grant = state.content_access.clone().unwrap();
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
                            authority: Some(grant.snapshot().clone()),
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

async fn next_output(task: Task<DomainMessage>) -> DomainMessage {
    use futures::StreamExt;
    let mut stream =
        iced_runtime::task::into_stream(task).expect("expected task output");
    while let Some(action) = stream.next().await {
        if let iced_runtime::Action::Output(message) = action {
            return message;
        }
    }
    panic!("task completed without output")
}
async fn capability(state: &mut State, value: Result<bool, String>) {
    use crate::domains::ui::{
        library_ui::LibraryUiMessage, messages::UiMessage,
    };
    use library_surface::card_summaries as cards;
    library_surface::retained_mut(state).card_summaries = Default::default();
    let message = next_output(cards::reconcile(state)).await;
    let DomainMessage::Ui(UiMessage::Library(LibraryUiMessage::CardSummaries(
        cards::Message::CapabilitiesLoaded(request, login, _),
    ))) = message
    else {
        panic!("capability output");
    };
    drop(cards::update(
        state,
        cards::Message::CapabilitiesLoaded(
            request,
            login,
            value.map(|supported| {
                ferrex_player_api::media_cards::CardCapabilities {
                    supported,
                    library_scoped_indices: true,
                    session_fence: None,
                    home_row_windows: false,
                }
            }),
        ),
    ));
}

#[tokio::test]
async fn production_passive_seam_distinguishes_unknown_failed_legacy_and_supported_capability()
 {
    use library_surface::card_summaries as cards;
    let (mut state, id, _) = fixture(3).await;
    library_surface::retained_mut(&mut state).card_summaries =
        Default::default();
    assert_eq!(cards::support(&state), None);
    assert!(
        iced_runtime::task::into_stream(collections::presentation_changed(
            &mut state
        ))
        .is_none()
    );
    assert!(
        collections_tab(&state).unwrap().workspaces[&id]
            .media_hydration
            .flight
            .is_none()
    );
    capability(&mut state, Err("capability transport unavailable".into()))
        .await;
    assert_eq!(cards::support(&state), None);
    assert!(
        iced_runtime::task::into_stream(collections::presentation_changed(
            &mut state
        ))
        .is_none()
    );
    capability(&mut state, Ok(true)).await;
    let summary = collections::presentation_changed(&mut state);
    assert!(iced_runtime::task::into_stream(summary).is_some());
    assert!(
        collections_tab(&state).unwrap().workspaces[&id]
            .media_hydration
            .flight
            .is_none(),
        "summary path never starts rich hydration"
    );
    capability(&mut state, Ok(false)).await;
    assert!(
        iced_runtime::task::into_stream(collections::presentation_changed(
            &mut state
        ))
        .is_some()
    );
    assert_eq!(flight(&state, id).request.media_ids.len(), 3);
    state.domains.ui.state.view = ViewState::Library;
    assert!(
        iced_runtime::task::into_stream(collections::presentation_changed(
            &mut state
        ))
        .is_none()
    );
}

/// Local bounded HTTP fixture exercises the real adapter, shared cache and
/// collection reducer. Its request journal distinguishes summaries from full I/O.
fn card_http_fixture(
    grant: ferrex_core::domain::content_access::ContentAccessSnapshot,
    media: Vec<Media>,
    count: usize,
) -> (
    String,
    std::thread::JoinHandle<Vec<(String, serde_json::Value)>>,
) {
    use std::io::{Read, Write};
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let worker = std::thread::spawn(move || {
        let mut journal = Vec::new();
        let deadline =
            std::time::Instant::now() + std::time::Duration::from_secs(10);
        while journal.len() < count {
            let (mut socket, _) = match listener.accept() {
                Ok(socket) => socket,
                Err(error)
                    if error.kind() == std::io::ErrorKind::WouldBlock =>
                {
                    assert!(
                        std::time::Instant::now() < deadline,
                        "missing HTTP request: {journal:?}"
                    );
                    std::thread::sleep(std::time::Duration::from_millis(5));
                    continue;
                }
                Err(error) => panic!("fixture accept: {error}"),
            };
            socket
                .set_read_timeout(Some(std::time::Duration::from_secs(2)))
                .unwrap();
            let mut bytes = Vec::new();
            let mut buffer = [0; 8192];
            let (path, body) = loop {
                let size = socket.read(&mut buffer).unwrap();
                assert!(size > 0);
                bytes.extend_from_slice(&buffer[..size]);
                if let Some(header) =
                    bytes.windows(4).position(|w| w == b"\r\n\r\n")
                {
                    let text = String::from_utf8_lossy(&bytes[..header]);
                    let length = text
                        .lines()
                        .find_map(|line| {
                            line.to_ascii_lowercase()
                                .strip_prefix("content-length:")
                                .and_then(|s| s.trim().parse::<usize>().ok())
                        })
                        .unwrap_or(0);
                    if bytes.len() >= header + 4 + length {
                        let path =
                            text.split_whitespace().nth(1).unwrap().to_owned();
                        let body: serde_json::Value = if length == 0 {
                            serde_json::Value::Null
                        } else {
                            serde_json::from_slice(
                                &bytes[header + 4..header + 4 + length],
                            )
                            .unwrap()
                        };
                        break (path, body);
                    }
                }
            };
            let value = if path.ends_with("/capabilities") {
                serde_json::json!({"schema_version":1,"all_libraries_v1":true,"card_summaries_v1":true,"library_scoped_indices_v1":true,"supported_sorts":[],"supported_filter_modes":[],"max_members":50_000})
            } else if path.ends_with("cards:resolve") {
                let request: ferrex_core::api::types::media_cards::ResolveMediaCardsRequest = serde_json::from_value(body.clone()).unwrap();
                let stamp = ferrex_core::api::types::catalog_indices::AllLibraryIndexStamp { account_id:grant.account_id, server_id:grant.server_id, policy_revision:grant.policy_revision, corpus_revision:grant.corpus_revision, catalog_sequence:1, watch_sequence:1 };
                let items: Vec<_> = request.media_ids.iter().enumerate().map(|(i, id)| ferrex_core::api::types::media_cards::ResolvedMediaCard {
                    media_id:*id, library_id: (i != 1).then_some(grant.permitted_library_ids[0]),
                    summary:(i != 1).then(|| ferrex_core::api::types::media_cards::MediaCardSummary { title:"Server card title".into(), year:None, synopsis:Some("Bounded source synopsis 界".into()), poster_iid:None, backdrop_iid:None, theme_color: None, available_seasons: None, number_of_seasons: None, }),
                }).collect();
                serde_json::to_value(ferrex_core::api::types::media_cards::ResolveMediaCardsResponse { schema_version:1, request_id:request.request_id, stamp, items }).unwrap()
            } else {
                assert!(
                    path.ends_with("references:resolve"),
                    "unexpected read {path}"
                );
                let request: ferrex_core::api::types::media_references::ResolveMediaReferencesRequest = serde_json::from_value(body.clone()).unwrap();
                let items = request.media_ids.iter().map(|id| ferrex_core::api::types::media_references::ResolvedMediaReference {
                    media_id:*id, library_id:Some(grant.permitted_library_ids[0]), reference: media.iter().find(|m| ferrex_core::player_prelude::MediaOps::media_id(*m) == *id).cloned(),
                }).collect();
                serde_json::to_value(ferrex_core::api::types::media_references::ResolveMediaReferencesResponse { schema_version:1, request_id:request.request_id, authority:request.expected.unwrap(), items }).unwrap()
            };
            journal.push((path, body));
            let envelope = serde_json::to_vec(
                &ferrex_core::api::types::ApiResponse::success(value),
            )
            .unwrap();
            write!(socket, "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", envelope.len()).unwrap();
            socket.write_all(&envelope).unwrap();
        }
        journal
    });
    (url, worker)
}

#[tokio::test]
async fn real_shared_summary_consumer_keeps_cold_and_full_actions_separate() {
    use crate::domains::ui::{
        library_ui::LibraryUiMessage, messages::UiMessage,
    };
    use library_surface::card_summaries as cards;
    for full in [false, true] {
        let (mut state, id, media) = fixture(3).await;
        let original = collections_tab(&state).unwrap().workspaces[&id]
            .published()
            .unwrap()
            .clone();
        if full {
            for item in &media {
                let library = state
                    .content_access
                    .as_ref()
                    .unwrap()
                    .permitted_library_ids[0];
                state
                    .domains
                    .library
                    .state
                    .repo_accessor
                    .upsert(item.clone(), &library)
                    .unwrap();
            }
        }
        let (url, server) = card_http_fixture(
            state.content_access.clone().unwrap().snapshot().clone(),
            media.clone(),
            if full { 1 } else { 3 },
        );
        let client = Arc::new(ferrex_player_api::ApiClient::new(url.clone()));
        client
            .set_token(Some(ferrex_core::player_prelude::AuthToken {
                access_token: "consumer-fixture".into(),
                refresh_token: "fixture".into(),
                expires_in: 900,
                session_id: None,
                device_session_id: None,
                user_id: None,
                scope: Default::default(),
            }))
            .await;
        state.server_url = url;
        state.api_service = Arc::new(ferrex_player_api::adapters::api_client_adapter::ApiClientAdapter::new(client));
        collections::sync_collection_account(&mut state);
        let mut workspace = CollectionWorkspace::default();
        workspace.observe(original.clone()).unwrap();
        let tab = collections_tab_mut(&mut state);
        tab.summaries.push(original.detail.summary.clone());
        tab.workspaces.insert(id, workspace);
        library_surface::retained_mut(&mut state).card_summaries =
            Default::default();
        let caps = next_output(cards::reconcile(&mut state)).await;
        let DomainMessage::Ui(UiMessage::Library(
            LibraryUiMessage::CardSummaries(message),
        )) = caps
        else {
            panic!("capability message");
        };
        drop(cards::update(&mut state, message));
        assert_eq!(cards::support(&state), Some(true));
        // Opening a collection from Home keeps Home as the return scope.
        // Its visit-only display policy must not force another request here.
        state.domains.ui.state.scope =
            crate::domains::ui::shell_ui::Scope::Home;
        assert_eq!(lookup(&state, original.members[0].media_id), full);
        let presentation = collections::presentation_changed(&mut state);
        if full {
            assert!(iced_runtime::task::into_stream(presentation).is_none());
        } else {
            let output = next_output(presentation).await;
            let DomainMessage::Ui(UiMessage::Library(
                LibraryUiMessage::CardSummaries(message),
            )) = output
            else {
                panic!("summary message");
            };
            drop(cards::update(&mut state, message));
            assert!(
                iced_runtime::task::into_stream(
                    collections::presentation_changed(&mut state)
                )
                .is_none(),
                "cached and negative results coalesce"
            );
            assert!(!lookup(&state, original.members[0].media_id));
            assert!(
                cards::lookup(&state, original.members[0].media_id, None)
                    .unwrap()
                    .summary
                    .is_some()
            );
            assert!(
                cards::lookup(&state, original.members[1].media_id, None)
                    .unwrap()
                    .summary
                    .is_none()
            );
        }
        assert!(
            collections_tab(&state).unwrap().workspaces[&id]
                .media_hydration
                .flight
                .is_none()
        );
        assert_eq!(
            collections_tab(&state).unwrap().workspaces[&id].published(),
            Some(&original)
        );
        let target = &original.members[1]; // negative summary still exposes a current Available action
        let action = collections::update_collections_ui(
            &mut state,
            M::MemberAction {
                collection_id: id,
                item_key: target.item_key.clone(),
                play: true,
            },
        );
        if full {
            assert!(iced_runtime::task::into_stream(action.task).is_some());
            assert!(
                collections_tab(&state).unwrap().workspaces[&id]
                    .media_hydration
                    .flight
                    .is_none()
            );
        } else {
            assert_eq!(
                flight(&state, id).request.media_ids,
                vec![target.media_id]
            );
            let output = next_output(action.task).await;
            let DomainMessage::Ui(UiMessage::Collections(
                M::MemberMediaLoaded {
                    collection_id,
                    flight,
                    result,
                },
            )) = output
            else {
                panic!("action completion");
            };
            let completion = loaded(&mut state, collection_id, flight, result);
            assert!(
                matches!(next_output(completion.task).await, DomainMessage::Ui(UiMessage::Collections(M::HydratedMemberAction { item_key, play:true, .. })) if item_key == target.item_key)
            );
            assert!(lookup(&state, target.media_id));
            assert!(!lookup(&state, original.members[0].media_id));
        }
        let journal = server.join().unwrap();
        assert_eq!(
            journal
                .iter()
                .filter(|(path, _)| path.ends_with("cards:resolve"))
                .count(),
            usize::from(!full)
        );
        let references: Vec<_> = journal
            .iter()
            .filter(|(path, _)| path.ends_with("references:resolve"))
            .collect();
        assert_eq!(references.len(), usize::from(!full));
        if !full {
            assert_eq!(
                references[0].1["media_ids"],
                serde_json::to_value(vec![target.media_id]).unwrap()
            );
        }
    }
}

#[tokio::test]
async fn candidate_open_results_query_and_back_invalidate_retained_rows_and_selection()
 {
    use collections::{
        candidates::{self, CandidateAction},
        commands::CollectionWorkspaceCommand as C,
    };
    let (mut state, id, _) = fixture(2).await;
    state.domains.auth.state.user_permissions =
        Some(state.api_service.fetch_my_permissions().await.unwrap());
    let original = collections_tab(&state).unwrap().workspaces[&id]
        .published()
        .unwrap()
        .clone();
    assert!(collections::can_edit_collection(
        &state,
        &original.detail.summary
    ));
    let w = collections_tab_mut(&mut state)
        .workspaces
        .get_mut(&id)
        .unwrap();
    w.begin_edit().unwrap();
    w.select(original.members[0].item_key.clone(), true)
        .unwrap();
    w.update(C::Query("Saved title 1".into())).unwrap();
    assert_eq!(
        w.selected_visible_count(),
        0,
        "selected outside the filter is retained but not counted"
    );
    w.reset_view();
    assert_eq!(w.selected_visible_count(), 1);
    let _ = candidates::update(&mut state, id, CandidateAction::Open);
    let w = &collections_tab(&state).unwrap().workspaces[&id];
    let generation =
        w.candidates.as_ref().expect("candidate picker").generation;
    let _ = w.library_input().unwrap();
    let items = original
        .members
        .iter()
        .map(|m| crate::domains::ui::tabs::CollectionPickerItem {
            media_id: m.media_id,
            title: "Duplicate".into(),
            subtitle: None,
            media_kind: CollectionMediaKind::Movie,
            library_id: Some(
                state.content_access.as_ref().unwrap().permitted_library_ids[0],
            ),
        })
        .collect();
    let _ = candidates::loaded(
        &mut state,
        id,
        generation,
        String::new(),
        Ok(items),
    );
    let w = collections_tab_mut(&mut state)
        .workspaces
        .get_mut(&id)
        .unwrap();
    let rows = w.library_input().unwrap().rows;
    assert_eq!(rows.len(), 2);
    assert_ne!(rows[0].item_key, rows[1].item_key);
    let key = rows[1].item_key.clone();
    w.select(key, true).unwrap();
    assert_eq!(w.selected_visible_count(), 1);
    w.update(C::Order(
        collections::model::CollectionViewOrder::TitleDescending,
    ))
    .unwrap();
    assert_eq!(w.library_input().unwrap().rows.len(), 2);
    w.update(C::Query("missing".into())).unwrap();
    assert_eq!(w.library_input().unwrap().rows.len(), 0);
    assert_eq!(w.selected_visible_count(), 0);
    let _ = candidates::search(&mut state, id);
    let w = &collections_tab(&state).unwrap().workspaces[&id];
    let generation = w.candidates.as_ref().unwrap().generation;
    let _ = candidates::loaded(
        &mut state,
        id,
        generation,
        "missing".into(),
        Ok(vec![]),
    );
    assert_eq!(
        collections_tab(&state).unwrap().workspaces[&id]
            .library_input()
            .unwrap()
            .rows
            .len(),
        0
    );
    let _ = candidates::update(&mut state, id, CandidateAction::Back);
    let w = &collections_tab(&state).unwrap().workspaces[&id];
    assert!(w.candidates.is_none());
    assert_eq!(
        w.library_input()
            .unwrap()
            .rows
            .iter()
            .cloned()
            .collect::<Vec<_>>(),
        original.members
    );
    assert_eq!(
        w.selected_visible_count(),
        1,
        "saved selection survives the picker"
    );
}
