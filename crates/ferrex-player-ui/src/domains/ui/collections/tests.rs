use super::{
    commands::CollectionWorkspaceCommand as Command,
    model::{CollectionViewOrder, PublishedCollection},
    state::CollectionWorkspace,
};
use ferrex_core::api::types::collections::*;
use ferrex_player_api::{services::api::ApiService, testing::TestApiService};

async fn fixture() -> PublishedCollection {
    let api = TestApiService::new("http://127.0.0.1:9");
    let id = api
        .list_collections(ListCollectionsRequest::default())
        .await
        .unwrap()
        .collections
        .into_iter()
        .find(|c| c.kind == CollectionKind::Manual)
        .unwrap()
        .identity
        .id;
    let detail = api
        .get_collection_detail(
            id,
            GetCollectionDetailRequest {
                include_rule: true,
                include_items_preview: true,
                include_shelf_placements: true,
            },
        )
        .await
        .unwrap()
        .collection;
    let mut members = detail.items_preview.clone();
    assert!(members.len() >= 2);
    members[0].title = "Zulu".into();
    members[1].title = "Alpha".into();
    PublishedCollection {
        detail,
        members,
        complete: true,
    }
}

#[tokio::test]
async fn alphabetical_order_matches_browse_without_changing_title_search_or_saved_order()
 {
    let mut published = fixture().await;
    published.members.truncate(2);
    published.members[0].title = "Lake".into();
    published.members[1].title = "The  Harbour".into();
    let mut w = CollectionWorkspace::default();
    w.observe(published).unwrap();
    w.update(Command::Order(CollectionViewOrder::TitleAscending))
        .unwrap();
    assert_eq!(w.library_input().unwrap().rows[0].title, "The  Harbour");
    w.update(Command::Order(CollectionViewOrder::TitleDescending))
        .unwrap();
    assert_eq!(w.library_input().unwrap().rows[0].title, "Lake");
    w.update(Command::Query("The  H".into())).unwrap();
    assert_eq!(w.library_input().unwrap().rows.len(), 1);
    assert_eq!(w.library_input().unwrap().rows[0].title, "The  Harbour");
    w.reset_view();
    assert_eq!(w.library_input().unwrap().rows[0].title, "Lake");
}

#[tokio::test]
async fn filtering_sorting_and_cancel_preserve_hidden_members_and_server_definition()
 {
    let published = fixture().await;
    let mut workspace = CollectionWorkspace::default();
    workspace.observe(published.clone()).unwrap();
    workspace.update(Command::Query("Zulu".into())).unwrap();
    workspace.begin_edit().unwrap();
    let key = workspace.library_input().unwrap().rows[0].item_key.clone();
    workspace.stage_remove(&key).unwrap();
    assert_eq!(workspace.library_input().unwrap().rows.len(), 0);
    workspace.reset_view();
    assert_eq!(
        workspace.library_input().unwrap().rows.len(),
        published.members.len() - 1
    );
    workspace
        .update(Command::Order(CollectionViewOrder::TitleAscending))
        .unwrap();
    assert!(
        workspace
            .stage_move(&published.members[1].item_key, true)
            .is_err()
    );
    assert_eq!(workspace.published(), Some(&published));
    workspace.cancel_edit();
    assert_eq!(workspace.view.title_query, "Zulu");
    workspace.reset_view();
    let input = workspace.library_input().unwrap();
    assert_eq!(
        input.rows.iter().collect::<Vec<_>>(),
        published.members.iter().collect::<Vec<_>>()
    );
    assert_eq!(input.definition, &published.detail);
}

#[tokio::test]
async fn incomplete_reads_and_new_publications_do_not_rebase_drafts() {
    let mut published = fixture().await;
    let mut workspace = CollectionWorkspace::default();
    published.complete = false;
    workspace.observe(published.clone()).unwrap();
    assert!(workspace.begin_edit().is_err());
    published.complete = true;
    workspace.observe(published.clone()).unwrap();
    workspace.begin_edit().unwrap();
    let key = published.members[0].item_key.clone();
    workspace.stage_move(&key, false).unwrap();
    let staged = workspace
        .library_input()
        .unwrap()
        .rows
        .into_iter()
        .cloned()
        .collect::<Vec<_>>();
    published.detail.summary.version.revision += 1;
    workspace.observe(published.clone()).unwrap();
    assert!(workspace.draft_is_stale());
    assert!(!workspace.library_input().unwrap().can_reorder);
    assert!(workspace.stage_remove(&key).is_err());
    assert_eq!(
        workspace
            .library_input()
            .unwrap()
            .rows
            .iter()
            .collect::<Vec<_>>(),
        staged.iter().collect::<Vec<_>>()
    );
    workspace.cancel_edit();
    assert_eq!(
        workspace
            .library_input()
            .unwrap()
            .rows
            .iter()
            .collect::<Vec<_>>(),
        published.members.iter().collect::<Vec<_>>()
    );
}

#[tokio::test]
async fn same_media_distinct_occurrences_remain_separate() {
    let mut published = fixture().await;
    let mut duplicate = published.members[0].clone();
    duplicate.item_key = "independent-occurrence".into();
    published.members.push(duplicate.clone());
    let mut workspace = CollectionWorkspace::default();
    workspace.observe(published.clone()).unwrap();
    workspace.begin_edit().unwrap();
    workspace.stage_remove(&duplicate.item_key).unwrap();
    assert!(
        workspace
            .library_input()
            .unwrap()
            .rows
            .iter()
            .any(|m| m.item_key == published.members[0].item_key)
    );
    workspace.cancel_edit();
    assert_eq!(
        workspace.library_input().unwrap().rows.len(),
        published.members.len()
    );
}

#[tokio::test]
async fn hidden_selected_members_are_not_removed_by_visible_batch_action() {
    let published = fixture().await;
    let mut workspace = CollectionWorkspace::default();
    workspace.observe(published.clone()).unwrap();
    workspace.begin_edit().unwrap();
    workspace.select_visible();
    workspace.update(Command::Query("Zulu".into())).unwrap();
    assert_eq!(workspace.selected_visible_count(), 1);
    workspace.stage_remove_selected().unwrap();
    workspace.reset_view();
    let rows = workspace.library_input().unwrap().rows;
    assert_eq!(rows.len(), published.members.len() - 1);
    assert!(
        rows.iter()
            .any(|member| member.item_key == published.members[1].item_key)
    );
    workspace.cancel_edit();
    assert_eq!(workspace.selected_visible_count(), 0);
    assert_eq!(workspace.published(), Some(&published));
}

async fn hidden_availability_fixture() -> PublishedCollection {
    use ferrex_core::player_prelude::{MediaID, MovieID};
    let mut published = fixture().await;
    published.members.truncate(2);
    for member in &mut published.members {
        member.availability.status =
            CollectionMemberAvailabilityStatus::Available;
    }
    for (index, status) in [
        CollectionMemberAvailabilityStatus::Missing,
        CollectionMemberAvailabilityStatus::Unavailable,
        CollectionMemberAvailabilityStatus::Tombstoned,
        CollectionMemberAvailabilityStatus::Archived,
        CollectionMemberAvailabilityStatus::Pending,
    ]
    .into_iter()
    .enumerate()
    {
        let mut member = published.members[0].clone();
        member.item_key =
            CollectionMemberKey::new(format!("availability:{index}"));
        member.media_id = MediaID::Movie(MovieID(uuid::Uuid::from_u128(
            1000 + index as u128,
        )));
        member.position = published.members.len() as u32;
        member.title = if status == CollectionMemberAvailabilityStatus::Pending
        {
            "Alpha pending".into()
        } else {
            format!("Zulu hidden {index}")
        };
        member.availability.status = status;
        published.members.push(member);
    }
    published.detail.summary.item_count = published.members.len() as u32;
    published.detail.items_preview = published.members.clone();
    published
}

fn assert_bulk_remove_request(
    workspace: &CollectionWorkspace,
    published: &PublishedCollection,
    expected_removed: &[CollectionMemberKey],
) {
    use ferrex_player_api::collection_authoring::{
        CollectionEdit, CollectionEditKey,
    };
    let request = workspace.edit_request(uuid::Uuid::new_v4()).unwrap();
    let removed: std::collections::HashSet<_> = request
        .edits
        .iter()
        .map(|edit| {
            let CollectionEdit::Remove { item_key } = edit else {
                panic!("bulk removal emitted another edit: {edit:?}");
            };
            item_key.clone()
        })
        .collect();
    assert_eq!(
        removed,
        expected_removed
            .iter()
            .cloned()
            .collect::<std::collections::HashSet<_>>(),
        "only currently rendered members may enter submitted Remove"
    );
    assert_eq!(request.edits.len(), expected_removed.len());
    assert!(
        request.order.is_none(),
        "bulk removal must not submit a replacement order"
    );
    let source = workspace.edit_source.as_ref().unwrap();
    assert_eq!(request.expected_observation, source.observation);
    let expected_order: Vec<_> = source
        .items
        .iter()
        .filter(|member| {
            workspace.draft.as_ref().unwrap().is_live()
                || !expected_removed.contains(&member.item_key)
        })
        .map(|member| CollectionEditKey::Existing {
            item_key: member.item_key.clone(),
        })
        .collect();
    let draft = workspace.draft.as_ref().unwrap();
    assert_eq!(
        draft.ordered_keys, expected_order,
        "all hidden/restricted keys retain their relative order"
    );
    assert_eq!(
        draft.members,
        published
            .members
            .iter()
            .filter(|member| workspace.draft.as_ref().unwrap().is_live()
                || !expected_removed.contains(&member.item_key))
            .cloned()
            .collect::<Vec<_>>()
    );
    assert_eq!(workspace.published(), Some(published));
    assert_eq!(
        serde_json::to_value(&draft.authoring).unwrap(),
        serde_json::to_value(&source.state).unwrap()
    );
    assert!(
        source
            .items
            .iter()
            .any(|member| member.item_key.as_str() == "opaque-no-media-id"
                && member.media_id.is_none())
    );
}

#[tokio::test]
async fn bulk_selection_preserves_hidden_availability_and_restricted_members() {
    let published = hidden_availability_fixture().await;
    // Available and Pending remain visible; each hidden availability status
    // and the restricted opaque occurrence must survive the submitted batch.
    let expected_removed: Vec<_> = [0, 1, 6]
        .into_iter()
        .map(|index| published.members[index].item_key.clone())
        .collect();
    assert_eq!(
        crate::domains::ui::views::collections::collection_item_rows(
            &published.members
        )
        .into_iter()
        .map(|row| row.item_key)
        .collect::<Vec<_>>(),
        expected_removed,
        "rendering and visible selection must expose the same occurrences"
    );
    for live in [false, true] {
        let mut workspace = CollectionWorkspace::default();
        workspace.observe(published.clone()).unwrap();
        workspace.edit_source = Some(edit_source(&published, true, live));
        workspace.begin_edit().unwrap();
        workspace.update(Command::SelectVisible).unwrap();
        let selected_count = workspace.selected_visible_count();
        workspace.update(Command::RemoveSelected).unwrap();
        assert_bulk_remove_request(&workspace, &published, &expected_removed);
        assert_eq!(selected_count, 3);
        assert_eq!(workspace.selected_visible_count(), 0);
        assert_eq!(
            workspace.library_input().unwrap().total_members,
            if live { 8 } else { 5 }
        );
        for member in &published.members[2..6] {
            assert!(!workspace.is_selected(&member.item_key));
            assert!(workspace.select(member.item_key.clone(), true).is_err());
        }
    }
}

#[tokio::test]
async fn bulk_selection_preserves_stale_hidden_and_title_filtered_selection() {
    let published = hidden_availability_fixture().await;
    for live in [false, true] {
        let mut workspace = CollectionWorkspace::default();
        workspace.observe(published.clone()).unwrap();
        workspace.edit_source = Some(edit_source(&published, true, live));
        workspace.begin_edit().unwrap();
        workspace.update(Command::SelectVisible).unwrap();
        // Retained pre-correction selection may contain keys that the current
        // surface never renders, including an opaque restricted occurrence.
        workspace.selected.extend(
            published.members[2..6]
                .iter()
                .map(|member| member.item_key.clone()),
        );
        workspace
            .selected
            .insert(CollectionMemberKey::new("opaque-no-media-id"));
        workspace.update(Command::Query(" zULu ".into())).unwrap();
        workspace.update(Command::SelectVisible).unwrap();
        let selected_count = workspace.selected_visible_count();
        workspace.update(Command::RemoveSelected).unwrap();
        assert_bulk_remove_request(
            &workspace,
            &published,
            &[published.members[0].item_key.clone()],
        );
        assert_eq!(selected_count, 1);
        assert_eq!(workspace.selected_visible_count(), 0);
        for member in &published.members[1..] {
            assert!(workspace.is_selected(&member.item_key));
        }
        workspace.update(Command::ResetView).unwrap();
        let input = workspace.library_input().unwrap();
        assert_eq!(
            input
                .rows
                .iter()
                .map(|member| &member.item_key)
                .collect::<Vec<_>>(),
            if live {
                vec![
                    &published.members[0].item_key,
                    &published.members[1].item_key,
                    &published.members[6].item_key,
                ]
            } else {
                vec![
                    &published.members[1].item_key,
                    &published.members[6].item_key,
                ]
            }
        );
        assert_eq!(input.total_members, if live { 8 } else { 7 });
        assert_eq!(workspace.selected_visible_count(), 2);
    }
}

fn edit_source(
    published: &PublishedCollection,
    restricted: bool,
    live: bool,
) -> ferrex_player_api::collection_authoring::CollectionEditableSnapshot {
    use ferrex_core::api::types::live_collections::*;
    use ferrex_player_api::collection_authoring::*;
    let authority = CollectionAuthoringAuthority {
        server_id: uuid::Uuid::from_u128(12),
        policy_revision: 4,
        corpus_revision: 9,
    };
    let version = LiveCollectionVersion {
        policy: 2,
        membership: 3,
        overlay: 4,
    };
    let mut items: Vec<_> = published
        .members
        .iter()
        .map(|m| CollectionEditableMember {
            item_key: m.item_key.clone(),
            position: m.position,
            media_id: Some(m.media_id),
            title: Some(m.title.clone()),
            availability: match m.availability.status {
                CollectionMemberAvailabilityStatus::Available
                | CollectionMemberAvailabilityStatus::Pending => {
                    CollectionEditableAvailability::Available
                }
                _ => CollectionEditableAvailability::Unavailable,
            },
        })
        .collect();
    if restricted {
        items.insert(
            1,
            CollectionEditableMember {
                item_key: CollectionMemberKey::new("opaque-no-media-id"),
                position: 1,
                media_id: None,
                title: None,
                availability: CollectionEditableAvailability::Restricted,
            },
        );
    }
    CollectionEditableSnapshot {
        schema_version: 1,
        state: CollectionAuthoringState {
            schema_version: 1,
            collection_id: published.detail.summary.identity.id,
            definition_revision: published.detail.summary.version.revision,
            title: published.detail.summary.title.clone(),
            duplicate_policy: CollectionDuplicatePolicy::default(),
            definition: if live {
                CollectionAuthoringDefinition::Live {
                    version,
                    policy: LiveCollectionPolicyState::Configured {policy:serde_json::from_value(serde_json::json!({"discovery":{"request_id":uuid::Uuid::from_u128(99),"pipeline":ferrex_core::api::types::semantic_discovery::DiscoveryPipelineOptions::default(),"prompt":"fixture","language":null},"refresh_interval_minutes":60,"automatic":false})).unwrap()},
                    pinned: vec![],
                    excluded: vec![],
                    order: vec![],
                }
            } else {
                CollectionAuthoringDefinition::Manual
            },
            authority: authority.clone(),
        },
        observation: CollectionEditObservation {
            definition_revision: published.detail.summary.version.revision,
            authority,
            live_version: live.then_some(version),
            ordered_membership_hash: "complete-ordered-source".into(),
            member_count: items.len(),
        },
        items,
        complete: true,
    }
}
#[tokio::test]
async fn restricted_members_stay_in_complete_observation_when_visible_members_are_removed()
 {
    use ferrex_player_api::collection_authoring::CollectionEdit;
    let published = fixture().await;
    let mut workspace = CollectionWorkspace::default();
    workspace.observe(published.clone()).unwrap();
    workspace.edit_source = Some(edit_source(&published, true, false));
    workspace.begin_edit().unwrap();
    workspace.update(Command::Query("Zulu".into())).unwrap();
    workspace.select_visible();
    workspace.stage_remove_selected().unwrap();
    let request = workspace.edit_request(uuid::Uuid::new_v4()).unwrap();
    assert_eq!(
        request.expected_observation.member_count,
        published.members.len() + 1
    );
    assert!(request.order.is_none());
    assert_eq!(request.edits.len(), 1);
    assert!(
        matches!(&request.edits[0],CollectionEdit::Remove {item_key} if item_key==&published.members[0].item_key)
    );
    workspace.reset_view();
    assert!(
        workspace
            .stage_move(&published.members[1].item_key, true)
            .is_ok()
    );
    assert!(
        workspace
            .edit_source
            .as_ref()
            .unwrap()
            .items
            .iter()
            .any(|m| m.item_key.as_str() == "opaque-no-media-id"
                && m.media_id.is_none())
    );
    assert_eq!(workspace.published(), Some(&published));
}
#[tokio::test]
async fn live_remove_is_exclude_and_clear_is_explicit_neutral_overlay() {
    use ferrex_player_api::collection_authoring::{
        CollectionEdit, CollectionEditVersion,
    };
    let published = fixture().await;
    let mut workspace = CollectionWorkspace::default();
    workspace.observe(published.clone()).unwrap();
    workspace.edit_source = Some(edit_source(&published, false, true));
    workspace.begin_edit().unwrap();
    let definition =
        serde_json::to_value(&workspace.draft.as_ref().unwrap().authoring)
            .unwrap();
    workspace
        .stage_remove(&published.members[0].item_key)
        .unwrap();
    workspace
        .update(Command::Order(CollectionViewOrder::TitleAscending))
        .unwrap();
    let request = workspace.edit_request(uuid::Uuid::new_v4()).unwrap();
    assert!(matches!(
        request.expected,
        CollectionEditVersion::Live { .. }
    ));
    assert!(request.order.is_none());
    assert!(matches!(
        request.edits.as_slice(),
        [CollectionEdit::Remove { .. }]
    ));
    workspace
        .stage_clear_overlay(published.members[0].media_id)
        .unwrap();
    let request = workspace.edit_request(uuid::Uuid::new_v4()).unwrap();
    assert!(
        matches!(request.edits.last(),Some(CollectionEdit::ClearOverlay {media_id}) if *media_id==published.members[0].media_id)
    );
    assert_eq!(
        serde_json::to_value(&workspace.draft.as_ref().unwrap().authoring)
            .unwrap(),
        definition,
        "unexposed policy/order fields remain untouched"
    );
}

#[tokio::test]
async fn live_pin_preserves_existing_identity_and_sends_no_title_override() {
    use ferrex_player_api::collection_authoring::{
        CollectionEdit, CollectionEditKey,
    };
    let published = fixture().await;
    let mut workspace = CollectionWorkspace::default();
    workspace.observe(published.clone()).unwrap();
    workspace.edit_source = Some(edit_source(&published, false, true));
    workspace.begin_edit().unwrap();
    let mut picked = published.members[0].clone();
    picked.item_key = CollectionMemberKey::new("added:pin-existing");
    workspace.stage_add(picked).unwrap();
    assert!(
        workspace
            .stage_move(&published.members[0].item_key, false)
            .is_err(),
        "older server keeps overlay-only draft and refuses mixed ranking"
    );
    let request = workspace.edit_request(uuid::Uuid::new_v4()).unwrap();
    assert!(matches!(
        request.edits.as_slice(),
        [CollectionEdit::Add {
            title_override: None,
            ..
        }]
    ));
    assert!(request.order.is_none());
    let order = workspace.draft.as_ref().unwrap().ordered_keys.clone();
    assert_eq!(order.len(), published.members.len());
    assert!(
        order
            .iter()
            .all(|key| matches!(key, CollectionEditKey::Existing { .. }))
    );
    assert_eq!(
        workspace.draft.as_ref().unwrap().members.len(),
        published.members.len()
    );
}

/// Exercise the UI consumer through real qualification and immutable snapshot
/// acquisition; this fixture accepts only three GETs and cannot mutate a library.
pub(super) async fn qualified_workspace(
    live: bool,
    intent: bool,
    legacy: bool,
) -> CollectionWorkspace {
    use ferrex_core::{
        domain::content_access::ContentAccessSnapshot,
        player_prelude::AuthToken,
    };
    use ferrex_player_api::ApiClient;
    use std::{
        io::{Read, Write},
        net::TcpListener,
        time::{Duration, Instant},
    };
    let published = fixture().await;
    let snapshot = edit_source(&published, false, live);
    let account = uuid::Uuid::from_u128(13);
    let now = chrono::Utc::now();
    let authority = &snapshot.state.authority;
    let grant = ContentAccessSnapshot {
        account_id: account,
        server_id: authority.server_id,
        policy_revision: authority.policy_revision,
        corpus_revision: authority.corpus_revision,
        permitted_library_ids: vec![],
        verified_at: now,
        expires_at: now + chrono::Duration::hours(1),
    };
    let replies = vec![
        serde_json::to_value(&grant).unwrap(),
        serde_json::json!({"schema_version":1,"browse_query_v1":true,"atomic_edit_v1":true,"live_order_v1":legacy,"live_order_intent_v1":intent,"supported_media_types":[],"supported_sorts":[],"supported_search_modes":[],"max_query_members":1000,"max_batch_edits":512}),
        serde_json::to_value(&snapshot).unwrap(),
    ];
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let client =
        ApiClient::new(format!("http://{}", listener.local_addr().unwrap()));
    let server = std::thread::spawn(move || {
        for data in replies {
            let deadline = Instant::now() + Duration::from_secs(10);
            let mut stream = loop {
                match listener.accept() {
                    Ok((s, _)) => break s,
                    Err(e)
                        if e.kind() == std::io::ErrorKind::WouldBlock
                            && Instant::now() < deadline =>
                    {
                        std::thread::sleep(Duration::from_millis(5))
                    }
                    Err(e) => panic!("fixture accept: {e}"),
                }
            };
            stream
                .set_read_timeout(Some(Duration::from_secs(5)))
                .unwrap();
            let mut bytes = vec![];
            while !bytes.windows(4).any(|b| b == b"\r\n\r\n") {
                let mut buf = [0; 2048];
                let n = stream.read(&mut buf).unwrap();
                assert!(n > 0);
                bytes.extend_from_slice(&buf[..n]);
            }
            assert!(bytes.starts_with(b"GET "));
            let body =
                serde_json::json!({"status":"success","data":data}).to_string();
            write!(stream,"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",body.len()).unwrap();
        }
    });
    client
        .set_token(Some(AuthToken {
            access_token: "edit035-fixture".into(),
            refresh_token: "fixture".into(),
            expires_in: 3600,
            session_id: None,
            device_session_id: None,
            user_id: None,
            scope: Default::default(),
        }))
        .await;
    let session = client
        .collection_authoring_session(account, grant.server_id)
        .await
        .unwrap();
    let qualified = session
        .qualified_snapshot(snapshot.state.collection_id)
        .await
        .unwrap();
    server.join().unwrap();
    let mut workspace = CollectionWorkspace::default();
    workspace.observe(published).unwrap();
    workspace
        .install_edit_snapshot(qualified.snapshot().clone(), session)
        .unwrap();
    workspace.qualified_source = Some(qualified);
    workspace.begin_edit().unwrap();
    workspace
}

#[tokio::test]
async fn repeat_undo_replays_pin_move_clear_without_predicting_live_membership()
{
    use super::draft_actions::Overlay;
    use ferrex_player_api::collection_authoring::CollectionEdit;
    let mut w = qualified_workspace(true, true, false).await;
    let base = w.draft.as_ref().unwrap().clone();
    let first = base.members[0].clone();
    let mut added = first.clone();
    added.item_key = "added:new-pin".into();
    added.media_id = ferrex_model::MediaID::Movie(ferrex_model::MovieID(
        uuid::Uuid::from_u128(777),
    ));
    w.stage_add(added.clone()).unwrap();
    w.stage_move(&first.item_key, false).unwrap();
    w.stage_clear_overlay(added.media_id).unwrap();
    assert_eq!(
        w.draft.as_ref().unwrap().overlay(added.media_id),
        Some(Overlay::Clear)
    );
    assert_eq!(w.library_input().unwrap().total_members, base.members.len());
    assert_eq!(w.draft.as_ref().unwrap().members.len(), base.members.len());
    let request = w.edit_request(uuid::Uuid::new_v4()).unwrap();
    assert!(request.order.is_none());
    assert!(request.live_order_intent.is_some());
    w.authoring_session
        .as_ref()
        .unwrap()
        .prepare_edits_with_snapshot(
            w.qualified_source.as_ref().unwrap(),
            request,
        )
        .unwrap();
    w.undo_last_change().unwrap();
    assert_eq!(
        w.draft.as_ref().unwrap().overlay(added.media_id),
        Some(Overlay::Pin)
    );
    assert!(w.draft.as_ref().unwrap().order_changed);
    w.undo_last_change().unwrap();
    assert_eq!(w.draft.as_ref().unwrap().members, base.members);
    w.undo_last_change().unwrap();
    let d = w.draft.as_ref().unwrap();
    assert!(d.edits.is_empty());
    assert!(d.actions.is_empty());
    assert_eq!(d.ordered_keys, base.ordered_keys);
    assert!(
        !d.edits
            .iter()
            .any(|e| matches!(e, CollectionEdit::Remove { .. }))
    );
    assert!(w.undo_last_change().is_err());
}

#[tokio::test]
async fn bulk_removal_undo_restores_one_action_and_hidden_positions() {
    let published = hidden_availability_fixture().await;
    let mut w = CollectionWorkspace::default();
    w.observe(published.clone()).unwrap();
    w.edit_source = Some(edit_source(&published, true, false));
    w.begin_edit().unwrap();
    let base = w.draft.as_ref().unwrap().clone();
    w.select_visible();
    w.stage_remove_selected().unwrap();
    assert_eq!(w.draft.as_ref().unwrap().actions.len(), 1);
    assert!(w.draft.as_ref().unwrap().edits.len() > 1);
    w.undo_last_change().unwrap();
    assert_eq!(w.draft.as_ref().unwrap().members, base.members);
    assert_eq!(w.draft.as_ref().unwrap().ordered_keys, base.ordered_keys);
    w.stage_move(&published.members[0].item_key, false).unwrap();
    let rank = &w.draft.as_ref().unwrap().ordered_keys;
    assert_eq!(
        rank[1], base.ordered_keys[1],
        "opaque slot must remain exactly in place"
    );
    assert_eq!(rank[0], base.ordered_keys[2]);
    assert_eq!(rank[2], base.ordered_keys[0]);
    assert_eq!(
        &rank[3..],
        &base.ordered_keys[3..],
        "unavailable slots remain in place"
    );
}

#[tokio::test]
async fn capability_absence_keeps_legacy_saves_and_refused_mixed_draft() {
    for live in [false, true] {
        let mut w = qualified_workspace(live, false, true).await;
        let first = w.draft.as_ref().unwrap().members[0].clone();
        w.stage_remove(&first.item_key).unwrap();
        let before = w.draft.as_ref().unwrap().edits.clone();
        if live {
            assert!(w.stage_move(&first.item_key, false).is_err());
        }
        assert_eq!(
            serde_json::to_value(&w.draft.as_ref().unwrap().edits).unwrap(),
            serde_json::to_value(before).unwrap()
        );
        let request = w.edit_request(uuid::Uuid::new_v4()).unwrap();
        assert!(request.live_order_intent.is_none());
        w.authoring_session
            .as_ref()
            .unwrap()
            .prepare_edits_with_snapshot(
                w.qualified_source.as_ref().unwrap(),
                request,
            )
            .unwrap();
    }
}

#[tokio::test]
async fn receipt_attribution_requires_matching_revision_version_hash_and_actual_count()
 {
    use super::readback::{ReadbackStatus, classify};
    use ferrex_player_api::collection_authoring::CollectionAuthoringReceipt;
    let published = fixture().await;
    let snapshot = edit_source(&published, false, true);
    let o = &snapshot.observation;
    let receipt = CollectionAuthoringReceipt {
        schema_version: 1,
        operation_id: uuid::Uuid::new_v4(),
        payload_hash: "payload".into(),
        collection_id: snapshot.state.collection_id,
        base_revision: None,
        result_revision: o.definition_revision,
        definition_hash: "definition".into(),
        membership_hash: o.ordered_membership_hash.clone(),
        member_count: o.member_count,
        outcomes: vec![],
        live_version: o.live_version,
        available: true,
        replayed: false,
    };
    assert_eq!(classify(&receipt, &snapshot), Ok(ReadbackStatus::Matched));
    let mut changed = snapshot.clone();
    changed.items.pop();
    assert!(classify(&receipt, &changed).is_err());
    let mut changed = snapshot.clone();
    changed.observation.ordered_membership_hash = "different".into();
    assert!(classify(&receipt, &changed).is_err());
    let mut changed = snapshot.clone();
    changed
        .observation
        .live_version
        .as_mut()
        .unwrap()
        .membership += 1;
    assert_eq!(classify(&receipt, &changed), Ok(ReadbackStatus::Later));
    let mut changed = snapshot.clone();
    changed.observation.definition_revision += 1;
    assert_eq!(classify(&receipt, &changed), Ok(ReadbackStatus::Later));
}

#[tokio::test]
async fn retained_projection_slices_fifty_thousand_unique_members_without_prefix_work()
 {
    use ferrex_model::{MediaID, MovieID};
    let mut published = fixture().await;
    published.members = (0..50_000)
        .map(|i| {
            let mut member = CollectionMember::new(
                MediaID::Movie(MovieID(uuid::Uuid::from_u128(1_000 + i))),
                format!("Title {i:05}"),
                i as u32,
            );
            member.item_key = format!("occurrence:{i}").into();
            member.availability.status =
                CollectionMemberAvailabilityStatus::Available;
            member
        })
        .collect();
    let mut w = CollectionWorkspace::default();
    w.observe(published).unwrap();
    assert_eq!(w.library_input().unwrap().rows.len(), 50_000);
    assert_eq!(w.projection_work(), (1, 50_000, 0));
    for start in [0, 10_000, 49_950, 42_000] {
        for _ in 0..25 {
            let input = w.library_input().unwrap();
            let window =
                input.rows.window(start..start + 50).collect::<Vec<_>>();
            assert_eq!(window.len(), 50);
            assert_eq!(
                window[0].item_key.as_str(),
                format!("occurrence:{start}")
            );
            assert_eq!(
                input.rows.get_by_key(&window[49].item_key),
                Some(window[49])
            );
        }
    }
    eprintln!(
        "retained collection: 50_000 unique members, 100 windows of 50 plus key lookup, counters={:?}",
        w.projection_work()
    );
    assert_eq!(w.projection_work(), (1, 50_000, 5_100));
    w.update(Command::Query("Title 499".into())).unwrap();
    assert_eq!(w.library_input().unwrap().rows.len(), 100);
    assert_eq!(w.projection_work().0, 2);
    w.update(Command::Order(CollectionViewOrder::TitleDescending))
        .unwrap();
    assert_eq!(
        w.library_input().unwrap().rows.get(0).unwrap().title,
        "Title 49999"
    );
    assert_eq!(w.projection_work().0, 3);
    let counters = w.projection_work();
    for _ in 0..100 {
        assert!(!w.library_input().unwrap().rows.is_empty());
    }
    assert_eq!(w.projection_work(), counters);
}

#[tokio::test]
async fn retained_projection_invalidates_equal_length_edits_undo_and_authoritative_refresh()
 {
    let mut published = hidden_availability_fixture().await;
    published.members[0].title = "Duplicate".into();
    published.members[1].title = "Duplicate".into();
    let keys = |w: &CollectionWorkspace| {
        w.library_input()
            .unwrap()
            .rows
            .iter()
            .map(|m| m.item_key.clone())
            .collect::<Vec<_>>()
    };
    let original: Vec<_> = published
        .members
        .iter()
        .filter(|m| super::model::is_collection_member_visible(m))
        .map(|m| m.item_key.clone())
        .collect();
    let hidden: Vec<_> = published
        .members
        .iter()
        .filter(|m| !super::model::is_collection_member_visible(m))
        .map(|m| m.item_key.clone())
        .collect();
    let mut w = CollectionWorkspace::default();
    w.observe(published.clone()).unwrap();
    assert_eq!(keys(&w), original);
    w.begin_edit().unwrap();
    w.update(Command::Order(CollectionViewOrder::TitleAscending))
        .unwrap();
    let ordered = keys(&w);
    assert!(
        ordered.iter().position(|k| k == &original[0])
            < ordered.iter().position(|k| k == &original[1]),
        "duplicate titles retain distinct occurrence order"
    );
    w.reset_view();
    w.stage_move(&original[1], true).unwrap();
    assert_eq!(&keys(&w)[..2], &[original[1].clone(), original[0].clone()]);
    w.undo_last_change().unwrap();
    assert_eq!(keys(&w), original);
    w.stage_remove(&original[0]).unwrap();
    assert!(!keys(&w).contains(&original[0]));
    w.undo_last_change().unwrap();
    let mut added = published.members[0].clone();
    added.item_key = "new-occurrence".into();
    added.media_id = ferrex_model::MediaID::Movie(ferrex_model::MovieID(
        uuid::Uuid::from_u128(99999),
    ));
    w.stage_add(added.clone()).unwrap();
    assert!(keys(&w).contains(&added.item_key));
    w.undo_last_change().unwrap();
    assert_eq!(keys(&w), original);
    assert!(
        hidden.iter().all(|key| w
            .draft
            .as_ref()
            .unwrap()
            .members
            .iter()
            .any(|m| &m.item_key == key)),
        "hidden slots survive edits and Undo"
    );
    published.members.swap(0, 1); // same allocation length and duplicate titles
    published.detail.summary.version.revision += 1;
    w.observe(published.clone()).unwrap();
    assert!(w.draft_is_stale());
    assert_eq!(
        keys(&w),
        original,
        "new publication never silently rebases a draft"
    );
    assert!(!w.library_input().unwrap().can_reorder);
    w.cancel_edit();
    assert_eq!(&keys(&w)[..2], &[original[1].clone(), original[0].clone()]);
}
