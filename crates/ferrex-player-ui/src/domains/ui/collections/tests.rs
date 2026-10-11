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
