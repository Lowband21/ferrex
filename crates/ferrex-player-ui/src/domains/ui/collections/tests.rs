use super::{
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
async fn filtering_sorting_and_cancel_preserve_hidden_members_and_server_definition()
 {
    let published = fixture().await;
    let mut workspace = CollectionWorkspace::default();
    workspace.observe(published.clone()).unwrap();
    workspace.view.title_query = "Zulu".into();
    workspace.begin_edit().unwrap();
    let key = workspace.library_input().unwrap().rows[0].item_key.clone();
    workspace.stage_remove(&key).unwrap();
    assert_eq!(workspace.library_input().unwrap().rows.len(), 0);
    workspace.reset_view();
    assert_eq!(
        workspace.library_input().unwrap().rows.len(),
        published.members.len() - 1
    );
    workspace.view.order = CollectionViewOrder::TitleAscending;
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
    assert_eq!(input.rows, published.members.iter().collect::<Vec<_>>());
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
        workspace.library_input().unwrap().rows,
        staged.iter().collect::<Vec<_>>()
    );
    workspace.cancel_edit();
    assert_eq!(
        workspace.library_input().unwrap().rows,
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
    workspace.view.title_query = "Zulu".into();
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
            availability: CollectionEditableAvailability::Available,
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
                    policy: LiveCollectionPolicyState::ReconfigurationRequired,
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
    workspace.view.title_query = "Zulu".into();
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
            .is_err()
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
async fn live_remove_is_exclude_and_clear_is_only_an_explicit_undo() {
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
    workspace.view.order = CollectionViewOrder::TitleAscending;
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
    workspace
        .stage_move(&published.members[0].item_key, false)
        .unwrap();
    let request = workspace.edit_request(uuid::Uuid::new_v4()).unwrap();
    assert!(matches!(
        request.edits.as_slice(),
        [CollectionEdit::Add {
            title_override: None,
            ..
        }]
    ));
    let order = request.order.unwrap();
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
