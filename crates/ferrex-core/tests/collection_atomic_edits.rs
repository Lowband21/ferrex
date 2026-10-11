//! Complete staged Save: rollback, order/alias integrity, and version fences.
use anyhow::Result;
use ferrex_core::{
    api::types::{collection_authoring::*, collections::*},
    database::{
        repositories::{
            collections::PostgresCollectionRepository,
            content_access::PostgresContentAccessRepository,
        },
        repository_ports::{
            collections::CollectionRepository,
            content_access::ContentAccessRepository,
        },
    },
};
use ferrex_model::{MediaID, MovieID};
use sqlx::PgPool;
use uuid::Uuid;
fn batch(snapshot: &CollectionEditableSnapshot) -> SaveCollectionEditsRequest {
    SaveCollectionEditsRequest {
        schema_version: 1,
        operation_id: Uuid::now_v7(),
        expected: CollectionEditVersion::Manual {
            definition_revision: snapshot.state.definition_revision,
        },
        expected_observation: snapshot.observation.clone(),
        title: None,
        duplicate_policy: None,
        edits: vec![],
        order: None,
    }
}
fn add(key: &str, media: MediaID) -> CollectionEdit {
    CollectionEdit::Add {
        client_key: key.into(),
        media_id: media,
        title_override: None,
    }
}
fn added(key: &str) -> CollectionEditKey {
    CollectionEditKey::Added {
        client_key: key.into(),
    }
}
fn existing(key: &CollectionMemberKey) -> CollectionEditKey {
    CollectionEditKey::Existing {
        item_key: key.clone(),
    }
}
#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn manual_batch_is_atomic_complete_and_recoverable_on_one_connection(
    pool: PgPool,
) -> Result<()> {
    let user = Uuid::now_v7();
    let library = Uuid::now_v7();
    let id = CollectionId::new();
    sqlx::query("INSERT INTO users(id,username,display_name) VALUES($1,$2,'Atomic fixture')").bind(user).bind(format!("atomic-{user}")).execute(&pool).await?;
    sqlx::query("INSERT INTO libraries(id,name,library_type,paths) VALUES($1,'Atomic','movies',ARRAY['/atomic'])").bind(library).execute(&pool).await?;
    sqlx::query("INSERT INTO collection_definitions(id,stable_key,title,owner_type,owner_user_id,kind,source,visibility) VALUES($1,$2,'Original','user',$3,'manual','manual','private')").bind(id.0).bind(id.stable_key()).bind(user).execute(&pool).await?;
    let mut movies = vec![];
    for n in 0..4_i64 {
        let media = Uuid::now_v7();
        let file = Uuid::now_v7();
        sqlx::query("INSERT INTO media_files(id,library_id,media_id,media_type,file_path,filename,file_size) VALUES($1,$2,$3,'movie',$4,'fixture.mkv',100)").bind(file).bind(library).bind(media).bind(format!("/atomic/{media}")).execute(&pool).await?;
        sqlx::query("INSERT INTO movie_references(id,library_id,file_id,tmdb_id,title,batch_id) VALUES($1,$2,$3,$4,$5,1)").bind(media).bind(library).bind(file).bind(n+8000).bind(format!("Movie {n}")).execute(&pool).await?;
        movies.push(MediaID::Movie(MovieID(media)));
    }
    let single = sqlx::postgres::PgPoolOptions::new()
        .max_connections(1)
        .connect_with((*pool.connect_options()).clone())
        .await?;
    let repo = PostgresCollectionRepository::new(single.clone());
    let empty = repo.collection_editable_snapshot(user, id).await?;
    let mut request = batch(&empty);
    request.title = Some("Saved".into());
    request.duplicate_policy =
        Some(CollectionDuplicatePolicy::DeduplicateMedia);
    request.edits = vec![
        add("a", movies[0]),
        add("b", movies[1]),
        add("c", movies[2]),
    ];
    request.order = Some(vec![added("c"), added("a"), added("b")]);
    let mut invalid = request.clone();
    invalid
        .edits
        .push(add("missing", MediaID::Movie(MovieID(Uuid::now_v7()))));
    assert!(
        repo.save_collection_edits(user, id, invalid.clone())
            .await
            .is_err()
    );
    let unchanged = repo.collection_editable_snapshot(user, id).await?;
    assert_eq!(unchanged.observation, empty.observation);
    assert_eq!(unchanged.state.title, "Original");
    assert!(
        repo.collection_authoring_operation(user, invalid.operation_id)
            .await
            .is_err()
    );
    let ack = repo
        .save_collection_edits(user, id, request.clone())
        .await?;
    assert_eq!(ack.outcomes.len(), 3);
    assert_eq!(ack.result_revision, 1);
    assert!(
        repo.save_collection_edits(user, id, request.clone())
            .await?
            .replayed
    );
    request.title = Some("Different payload".into());
    assert!(repo.save_collection_edits(user, id, request).await.is_err());
    let initial = repo.collection_editable_snapshot(user, id).await?;
    assert_eq!(
        initial
            .items
            .iter()
            .map(|v| v.media_id.unwrap())
            .collect::<Vec<_>>(),
        vec![movies[2], movies[0], movies[1]]
    );
    assert_eq!(
        ack.outcomes[0].member_key.as_ref(),
        Some(&initial.items[1].item_key)
    );
    let mut incomplete = batch(&initial);
    incomplete.title = Some("Must not change".into());
    incomplete.order = Some(vec![existing(&initial.items[0].item_key)]);
    assert!(
        repo.save_collection_edits(user, id, incomplete)
            .await
            .is_err()
    );
    assert_eq!(
        repo.collection_editable_snapshot(user, id)
            .await?
            .observation,
        initial.observation
    );
    let mut duplicate = batch(&initial);
    duplicate.duplicate_policy =
        Some(CollectionDuplicatePolicy::RejectDuplicates);
    duplicate.edits = vec![add("dup", movies[0])];
    assert!(
        repo.save_collection_edits(user, id, duplicate)
            .await
            .is_err()
    );
    // Fail after membership/order publication but before receipt commit. Every
    // row and position must roll back, not merely the definition revision.
    sqlx::raw_sql("CREATE FUNCTION reject_atomic_title_fixture() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN IF NEW.title='fail last' THEN RAISE EXCEPTION 'fixture late failure'; END IF; RETURN NEW; END $$; CREATE TRIGGER reject_atomic_title_fixture BEFORE UPDATE ON collection_definitions FOR EACH ROW EXECUTE FUNCTION reject_atomic_title_fixture();").execute(&pool).await?;
    let mut late = batch(&initial);
    late.title = Some("fail last".into());
    late.edits = vec![
        CollectionEdit::Remove {
            item_key: initial.items[2].item_key.clone(),
        },
        add("d", movies[3]),
    ];
    assert!(
        repo.save_collection_edits(user, id, late.clone())
            .await
            .is_err()
    );
    assert_eq!(
        repo.collection_editable_snapshot(user, id)
            .await?
            .observation,
        initial.observation
    );
    assert!(
        repo.collection_authoring_operation(user, late.operation_id)
            .await
            .is_err()
    );
    late.title = Some("Committed".into());
    late.order = Some(vec![
        added("d"),
        existing(&initial.items[1].item_key),
        existing(&initial.items[0].item_key),
    ]);
    let committed = repo.save_collection_edits(user, id, late.clone()).await?;
    assert_eq!(committed.result_revision, 2);
    assert!(
        repo.save_collection_edits(user, id, batch(&initial))
            .await
            .is_err()
    );
    let current = repo.collection_editable_snapshot(user, id).await?;
    let mut x = batch(&current);
    x.title = Some("First".into());
    let mut y = x.clone();
    y.operation_id = Uuid::now_v7();
    y.title = Some("Second".into());
    // Use separate pools for the two competing transactions, while the main
    // path above demonstrated the one-connection repository contract.
    let concurrent = PostgresCollectionRepository::new(pool.clone());
    let (a, b) = tokio::join!(
        concurrent.save_collection_edits(user, id, x),
        concurrent.save_collection_edits(user, id, y)
    );
    assert_eq!(usize::from(a.is_ok()) + usize::from(b.is_ok()), 1);
    let before = repo.collection_editable_snapshot(user, id).await?;
    let legacy = ManualReorderCollectionItemsRequest {
        expected_revision: Some(before.state.definition_revision),
        ordering: vec![],
    };
    assert!(
        repo.manual_reorder_collection_items(id, legacy)
            .await
            .unwrap_err()
            .to_string()
            .contains("atomic_edit_required")
    );
    // A policy writer already in flight wins its authority boundary. The
    // waiting Save must retry/reject, leaving membership and title untouched.
    let mut policy_tx = pool.begin().await?;
    sqlx::query("UPDATE account_content_policies SET revision=revision+1 WHERE account_id=$1").bind(user).execute(&mut *policy_tx).await?;
    let mut blocked_request = batch(&before);
    blocked_request.title = Some("Must not cross policy change".into());
    let blocked_repo = PostgresCollectionRepository::new(pool.clone());
    let blocked = tokio::spawn(async move { blocked_repo.save_collection_edits(user,id,blocked_request).await });
    tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    assert!(!blocked.is_finished());
    policy_tx.commit().await?;
    assert!(blocked.await?.is_err());
    let after_policy = repo.collection_editable_snapshot(user,id).await?;
    assert_eq!(after_policy.state.definition_revision,before.state.definition_revision);
    assert_eq!(after_policy.state.title,before.state.title);
    assert_eq!(after_policy.observation.ordered_membership_hash,before.observation.ordered_membership_hash);
    let access = PostgresContentAccessRepository::new(pool.clone());
    let corpus = access.resolve_corpus(user).await?;
    access.update_policy(user,user,ferrex_core::api::types::content_access::UpdateContentAccessRequest{expected_revision:corpus.policy_revision(),all_libraries:false,library_ids:vec![]}).await?;
    let restricted = repo.collection_editable_snapshot(user, id).await?;
    assert!(
        restricted
            .items
            .iter()
            .all(|v| v.media_id.is_none() && v.title.is_none())
    );
    let mut removal = batch(&restricted);
    removal.edits = vec![CollectionEdit::Remove {
        item_key: restricted.items[0].item_key.clone(),
    }];
    repo.save_collection_edits(user, id, removal).await?;
    assert_eq!(
        repo.collection_editable_snapshot(user, id)
            .await?
            .items
            .len(),
        2
    );
    single.close().await;
    Ok(())
}
