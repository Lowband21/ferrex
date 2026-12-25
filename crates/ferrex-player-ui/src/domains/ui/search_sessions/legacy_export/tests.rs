use super::super::Checkpoint;
use super::*;
fn record(scope: &Scope, id: Uuid) -> Checkpoint {
    Checkpoint {
        version: 1,
        id,
        server_url: scope.origin.clone(),
        authority: DiscoveryAuthority {
            owner_id: scope.account_id,
            server_id: scope.server_id,
            policy_revision: 1,
            corpus_revision: 1,
        },
        updated_at: 42,
        search: SearchCheckpoint {
            query: "Recorded".into(),
            fields: vec![],
            filters: Default::default(),
            fuzzy: false,
            library: None,
            series: false,
            scroll_y: 0.,
            card_offsets: Default::default(),
            tab_offsets: [0.; 2],
            selected_group: None,
        },
        journal: None,
        legacy: false,
    }
}
#[tokio::test]
async fn history_b2_actual_source_provenance_delete_clear_and_restart() {
    let temp = tempfile::tempdir().unwrap();
    let scope = Scope {
        origin: "http://localhost:3000".into(),
        account_id: Uuid::new_v4(),
        server_id: Uuid::new_v4(),
    };
    let store = history::Store::at(temp.path().join("history")).unwrap();
    let id = Uuid::new_v4();
    store
        .save(store.ticket(), record(&scope, id))
        .await
        .unwrap();
    let foreign = Uuid::new_v4();
    let mut wrong = record(&scope, foreign);
    wrong.authority.owner_id = Uuid::new_v4();
    store.save(store.ticket(), wrong).await.unwrap();
    let sources = Sources {
        history: Some(store.clone()),
        ..Default::default()
    };
    let page = sources
        .page(&scope, &Default::default(), &Default::default())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(page.admissions.len(), 1);
    assert_eq!(page.admissions[0].id, id);
    assert!(!sources.held.lock().unwrap().is_empty());
    let fence = ImportFence {
        source_id: page.source.id,
        generation: page.generation,
        entry_ids: vec![id],
    };
    assert!(sources.fence(&scope, fence.clone()).await.is_ok());
    let pending_delete = store.remove(vec![id], None, Default::default());
    assert!(
        !page.lease.is_current(),
        "revoke before polling filesystem future"
    );
    pending_delete.await.unwrap();
    assert!(sources.fence(&scope, fence).await.is_err());
    assert!(
        !store
            .save(store.ticket(), record(&scope, id))
            .await
            .unwrap()
    );
    let new = Uuid::new_v4();
    store
        .save(store.ticket(), record(&scope, new))
        .await
        .unwrap();
    let clear = store.remove(
        vec![],
        Some(crate::domains::ui::search_sessions::Workspace::Search),
        Default::default(),
    );
    let after = Uuid::new_v4();
    store
        .save(store.ticket(), record(&scope, after))
        .await
        .unwrap();
    clear.await.unwrap();
    assert_eq!(store.summaries().len(), 1);
    assert_eq!(store.summaries()[0].id, after);
    let reopened = history::Store::at(temp.path().join("history")).unwrap();
    let restart = Sources {
        history: Some(reopened),
        ..Default::default()
    }
    .page(&scope, &Default::default(), &Default::default())
    .await
    .unwrap()
    .unwrap();
    assert_eq!(restart.source.id, page.source.id);
    assert!(restart.deleted_ids.contains(&id));
    assert_eq!(restart.admissions.len(), 1);
}
#[tokio::test]
async fn history_b2_missing_checkpoint_provenance_is_held_without_login_fallback()
 {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("history");
    let scope = Scope {
        origin: "http://localhost:3000".into(),
        account_id: Uuid::new_v4(),
        server_id: Uuid::new_v4(),
    };
    let store = history::Store::at(root.clone()).unwrap();
    let id = Uuid::new_v4();
    store
        .save(store.ticket(), record(&scope, id))
        .await
        .unwrap();
    let mut value = serde_json::to_value(record(&scope, id)).unwrap();
    value.as_object_mut().unwrap().remove("authority");
    let bytes = serde_json::to_vec(&value).unwrap();
    let name = format!("{id}-{:x}.json", Sha256::digest(&bytes));
    std::fs::write(root.join(&name), bytes).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(
            root.join(&name),
            std::fs::Permissions::from_mode(0o600),
        )
        .unwrap();
    }
    let mut index: serde_json::Value = serde_json::from_slice(
        &std::fs::read(root.join("index.json")).unwrap(),
    )
    .unwrap();
    index["entries"][id.to_string()]["checkpoint"] = name.into();
    std::fs::write(
        root.join("index.json"),
        serde_json::to_vec(&index).unwrap(),
    )
    .unwrap();
    let sources = Sources {
        history: Some(history::Store::at(root).unwrap()),
        ..Default::default()
    };
    let page = sources
        .page(&scope, &Default::default(), &Default::default())
        .await
        .unwrap()
        .unwrap();
    assert!(page.admissions.is_empty());
    assert!(!sources.held.lock().unwrap().is_empty());
}
