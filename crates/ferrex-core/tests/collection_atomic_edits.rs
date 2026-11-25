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
        live_order_intent: None,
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
    let legacy_noop = repo.manual_reorder_collection_items(id, legacy).await?;
    assert_eq!(
        legacy_noop.version.revision,
        before.state.definition_revision
    );

    // A policy writer already in flight wins its authority boundary. The
    // waiting Save must retry/reject, leaving membership and title untouched.
    let mut policy_tx = pool.begin().await?;
    sqlx::query("UPDATE account_content_policies SET revision=revision+1 WHERE account_id=$1").bind(user).execute(&mut *policy_tx).await?;
    let mut blocked_request = batch(&before);
    blocked_request.title = Some("Must not cross policy change".into());
    let blocked_repo = PostgresCollectionRepository::new(pool.clone());
    let blocked = tokio::spawn(async move {
        blocked_repo
            .save_collection_edits(user, id, blocked_request)
            .await
    });
    tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    assert!(!blocked.is_finished());
    policy_tx.commit().await?;
    assert!(blocked.await?.is_err());
    let after_policy = repo.collection_editable_snapshot(user, id).await?;
    assert_eq!(
        after_policy.state.definition_revision,
        before.state.definition_revision
    );
    assert_eq!(after_policy.state.title, before.state.title);
    assert_eq!(
        after_policy.observation.ordered_membership_hash,
        before.observation.ordered_membership_hash
    );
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

fn legacy_order(
    revision: Option<u64>,
    pairs: &[(&str, u32)],
) -> ManualReorderCollectionItemsRequest {
    ManualReorderCollectionItemsRequest {
        expected_revision: revision,
        ordering: pairs
            .iter()
            .map(|(key, position)| CollectionManualOrder {
                item_key: CollectionMemberKey::new(*key),
                position: *position,
            })
            .collect(),
    }
}
#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn legacy_manual_reorder_preserves_partial_semantics_and_rolls_back_atomically(
    pool: PgPool,
) -> Result<()> {
    let user = Uuid::now_v7();
    let id = CollectionId::new();
    sqlx::query("INSERT INTO users(id,username,display_name) VALUES($1,$2,'Legacy reorder')").bind(user).bind(format!("legacy-{user}")).execute(&pool).await?;
    sqlx::query("INSERT INTO collection_definitions(id,stable_key,title,owner_type,owner_user_id,kind,source,visibility) VALUES($1,$2,'Fail revision','user',$3,'manual','manual','private')").bind(id.0).bind(id.stable_key()).bind(user).execute(&pool).await?;
    for (key, position) in [("a", 0_i64), ("b", 1)] {
        sqlx::query("INSERT INTO collection_manual_memberships(collection_id,item_key,media_type,media_id,position_key) VALUES($1,$2,'movie',$3,$4::bigint::numeric)").bind(id.0).bind(key).bind(Uuid::now_v7()).bind(position).execute(&pool).await?;
    }
    let single = sqlx::postgres::PgPoolOptions::new()
        .max_connections(1)
        .connect_with((*pool.connect_options()).clone())
        .await?;
    let repo = PostgresCollectionRepository::new(single.clone());
    let read_positions = || async {
        sqlx::query_as::<_,(String,String)>("SELECT item_key,position_key::text FROM collection_manual_memberships WHERE collection_id=$1 ORDER BY item_key").bind(id.0).fetch_all(&pool).await
    };
    let before = read_positions().await?;
    let outsider = Uuid::now_v7();
    sqlx::query("INSERT INTO users(id,username,display_name) VALUES($1,$2,'Foreign reorder')").bind(outsider).bind(format!("foreign-{outsider}")).execute(&pool).await?;
    let foreign = PostgresContentAccessRepository::new(pool.clone())
        .resolve_corpus(outsider)
        .await?;
    assert!(
        repo.authorized(&foreign)?
            .manual_reorder_collection_items(
                id,
                legacy_order(None, &[("a", 2)])
            )
            .await
            .is_err()
    );

    assert!(
        repo.manual_reorder_collection_items(
            id,
            legacy_order(Some(0), &[("a", 2), ("missing", 3)])
        )
        .await
        .is_err()
    );
    assert_eq!(read_positions().await?, before);
    assert!(
        repo.manual_reorder_collection_items(
            id,
            legacy_order(Some(0), &[("a", 1)])
        )
        .await
        .is_err()
    );
    assert_eq!(read_positions().await?, before);
    sqlx::raw_sql("CREATE FUNCTION reject_legacy_revision_fixture() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN IF OLD.title='Fail revision' AND NEW.revision>OLD.revision THEN RAISE EXCEPTION 'late legacy failure'; END IF; RETURN NEW; END $$; CREATE TRIGGER reject_legacy_revision_fixture BEFORE UPDATE ON collection_definitions FOR EACH ROW EXECUTE FUNCTION reject_legacy_revision_fixture();").execute(&pool).await?;
    assert!(
        repo.manual_reorder_collection_items(
            id,
            legacy_order(Some(0), &[("a", 1), ("b", 0)])
        )
        .await
        .is_err()
    );
    assert_eq!(read_positions().await?, before);
    assert_eq!(
        sqlx::query_scalar::<_, i64>(
            "SELECT revision FROM collection_definitions WHERE id=$1"
        )
        .bind(id.0)
        .fetch_one(&pool)
        .await?,
        0
    );
    sqlx::query(
        "UPDATE collection_definitions SET title='Compatible' WHERE id=$1",
    )
    .bind(id.0)
    .execute(&pool)
    .await?;
    let saved = repo
        .manual_reorder_collection_items(
            id,
            legacy_order(Some(0), &[("a", 1), ("b", 0)]),
        )
        .await?;
    assert_eq!(saved.version.revision, 1);
    let concurrent = PostgresCollectionRepository::new(pool.clone());
    let (a, b) = tokio::join!(
        concurrent.manual_reorder_collection_items(
            id,
            legacy_order(Some(1), &[("a", 0), ("b", 1)])
        ),
        concurrent.manual_reorder_collection_items(
            id,
            legacy_order(Some(1), &[("a", 2), ("b", 3)])
        )
    );
    assert_eq!(usize::from(a.is_ok()) + usize::from(b.is_ok()), 1);
    let partial_before = read_positions().await?;
    let partial = repo
        .manual_reorder_collection_items(id, legacy_order(None, &[("a", 42)]))
        .await?;
    let partial_after = read_positions().await?;
    assert_eq!(partial_after[0].1, "42.0000000000000000000");
    assert_eq!(partial_after[1], partial_before[1]);
    let no_op = repo
        .manual_reorder_collection_items(
            id,
            legacy_order(Some(partial.version.revision), &[]),
        )
        .await?;
    assert_eq!(no_op.version, partial.version);
    assert_eq!(
        sqlx::query_scalar::<_, i64>(
            "SELECT count(*) FROM collection_authoring_operations"
        )
        .fetch_one(&pool)
        .await?,
        0
    );
    // Live ownership is checked under the same definition lock and rejected.
    sqlx::query("INSERT INTO live_collection_heads(collection_id,owner_id,policy_revision,membership_revision,overlay_revision,policy) VALUES($1,$2,1,0,0,'{}')").bind(id.0).bind(user).execute(&pool).await?;
    assert!(
        repo.manual_reorder_collection_items(
            id,
            legacy_order(None, &[("a", 2)])
        )
        .await
        .unwrap_err()
        .to_string()
        .contains("live_overlay_edit_required")
    );
    assert_eq!(read_positions().await?, partial_after);
    sqlx::query("DELETE FROM live_collection_heads WHERE collection_id=$1")
        .bind(id.0)
        .execute(&pool)
        .await?;
    sqlx::query("UPDATE collection_definitions SET kind='dynamic_rule',definition_engine='browse_query_v1' WHERE id=$1").bind(id.0).execute(&pool).await?;
    assert!(
        repo.manual_reorder_collection_items(
            id,
            legacy_order(None, &[("a", 2)])
        )
        .await
        .unwrap_err()
        .to_string()
        .contains("owner_aware_edit_required")
    );
    assert_eq!(read_positions().await?, partial_after);
    single.close().await;
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn resolution_edit_save_and_both_pre_mutation_rejections(
    pool: PgPool,
) -> Result<()> {
    let user = Uuid::now_v7();
    let id = CollectionId::new();
    sqlx::query("INSERT INTO users(id,username,display_name) VALUES($1,$2,'Resolve edits')")
        .bind(user)
        .bind(format!("resolve-{user}"))
        .execute(&pool)
        .await?;
    sqlx::query("INSERT INTO collection_definitions(id,stable_key,title,owner_type,owner_user_id,kind,source,visibility) VALUES($1,$2,'Original','user',$3,'manual','manual','private')").bind(id.0).bind(id.stable_key()).bind(user).execute(&pool).await?;
    let repo = PostgresCollectionRepository::new(pool.clone());
    let empty = repo.collection_editable_snapshot(user, id).await?;
    let mut save = batch(&empty);
    save.title = Some("Resolved".into());
    let wrap = |r: &SaveCollectionEditsRequest| {
        ResolveCollectionAuthoringOperationRequest {
            schema_version: 1,
            expected_server_id: r.expected_observation.authority.server_id,
            operation: OriginalCollectionAuthoringOperation::SaveEdits {
                collection_id: id,
                request_json: serde_json::to_string(r).unwrap(),
            },
        }
    };
    let result = repo
        .resolve_collection_authoring_operation(
            user,
            save.operation_id,
            wrap(&save),
        )
        .await?;
    let CollectionAuthoringOperationOutcome::Committed { receipt } =
        result.outcome
    else {
        panic!("expected commit")
    };
    assert_eq!(receipt.result_revision, 1);
    assert!(
        repo.save_collection_edits(user, id, save.clone())
            .await?
            .replayed
    );
    let mut stale = save.clone();
    stale.operation_id = Uuid::now_v7();
    let result = repo
        .resolve_collection_authoring_operation(
            user,
            stale.operation_id,
            wrap(&stale),
        )
        .await?;
    let CollectionAuthoringOperationOutcome::Rejected { rejection } =
        result.outcome
    else {
        panic!("expected observation rejection")
    };
    assert_eq!(
        rejection.reason,
        CollectionAuthoringRejectionReason::EditObservationChanged
    );
    assert!(
        repo.save_collection_edits(user, id, stale.clone())
            .await
            .unwrap_err()
            .to_string()
            .contains("collection_operation_rejected")
    );
    let current = repo.collection_editable_snapshot(user, id).await?;
    let mut wrong_version = batch(&current);
    wrong_version.expected = CollectionEditVersion::Manual {
        definition_revision: 99,
    };
    let result = repo
        .resolve_collection_authoring_operation(
            user,
            wrong_version.operation_id,
            wrap(&wrong_version),
        )
        .await?;
    let CollectionAuthoringOperationOutcome::Rejected { rejection } =
        result.outcome
    else {
        panic!("expected version rejection")
    };
    assert_eq!(
        rejection.reason,
        CollectionAuthoringRejectionReason::EditVersionChanged
    );
    let mut unavailable = stale.clone();
    unavailable.operation_id = Uuid::now_v7();
    unavailable.edits =
        vec![add("unavailable", MediaID::Movie(MovieID(Uuid::now_v7())))];
    assert!(
        repo.resolve_collection_authoring_operation(
            user,
            unavailable.operation_id,
            wrap(&unavailable)
        )
        .await
        .is_err()
    );
    assert!(matches!(
        repo.collection_authoring_outcome(user, unavailable.operation_id)
            .await?
            .outcome,
        CollectionAuthoringOperationOutcome::Unresolved { .. }
    ));
    let mut invalid_order = batch(&current);
    invalid_order.order =
        Some(vec![existing(&CollectionMemberKey::new("not a member"))]);
    assert!(
        repo.resolve_collection_authoring_operation(
            user,
            invalid_order.operation_id,
            wrap(&invalid_order)
        )
        .await
        .is_err()
    );
    assert!(matches!(
        repo.collection_authoring_outcome(user, invalid_order.operation_id)
            .await?
            .outcome,
        CollectionAuthoringOperationOutcome::Unresolved { .. }
    ));
    assert_eq!(
        repo.collection_editable_snapshot(user, id)
            .await?
            .observation,
        current.observation
    );
    Ok(())
}

// Exact pre-intent request shape from accepted root8138a6d9. Keeping this
// decoder strict proves a new field cannot become an old overlay-only write.
#[derive(serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct PreIntentSaveRequest {
    schema_version: u16,
    operation_id: Uuid,
    expected: CollectionEditVersion,
    expected_observation: CollectionEditObservation,
    #[serde(default)]
    title: Option<String>,
    #[serde(default)]
    duplicate_policy: Option<CollectionDuplicatePolicy>,
    edits: Vec<CollectionEdit>,
    #[serde(default)]
    order: Option<Vec<CollectionEditKey>>,
}
#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn live_order_intent_legacy_hashes_decoder_and_unsupported_owners(
    pool: PgPool,
) -> Result<()> {
    let user = Uuid::now_v7();
    let id = CollectionId::new();
    sqlx::query("INSERT INTO users(id,username,display_name) VALUES($1,$2,'Intent compatibility')")
        .bind(user)
        .bind(format!("intent-{user}"))
        .execute(&pool)
        .await?;
    sqlx::query("INSERT INTO collection_definitions(id,stable_key,title,owner_type,owner_user_id,kind,source,visibility) VALUES($1,$2,'Original','user',$3,'manual','manual','private')").bind(id.0).bind(id.stable_key()).bind(user).execute(&pool).await?;
    let repo = PostgresCollectionRepository::new(pool.clone());
    let s = repo.collection_editable_snapshot(user, id).await?;
    let mut r = batch(&s);
    r.title = Some("Legacy bytes".into());
    let old_value = serde_json::to_value(&r)?;
    assert!(old_value.get("live_order_intent").is_none());
    let old: PreIntentSaveRequest = serde_json::from_value(old_value.clone())?;
    assert_eq!(serde_json::to_vec(&old)?, serde_json::to_vec(&r)?);
    let old_hash = ferrex_core::application::lab_selection::canonical_hash(&(
        "collection_edits_v1",
        id,
        &old,
    ))?;
    assert_eq!(
        old_hash,
        ferrex_core::application::lab_selection::canonical_hash(&(
            "collection_edits_v1",
            id,
            &r
        ))?
    );
    let ack = repo.save_collection_edits(user, id, r.clone()).await?;
    assert_eq!(ack.payload_hash, old_hash);
    assert!(
        repo.save_collection_edits(
            user,
            id,
            serde_json::from_value(old_value)?
        )
        .await?
        .replayed
    );
    let current = repo.collection_editable_snapshot(user, id).await?;
    let mut intent = batch(&current);
    intent.live_order_intent =
        Some(LiveOrderIntent::SurvivorsThenAppendV1 { keys: vec![] });
    assert!(
        serde_json::from_value::<PreIntentSaveRequest>(serde_json::to_value(
            &intent
        )?)
        .is_err()
    );
    assert!(
        repo.save_collection_edits(user, id, intent)
            .await
            .unwrap_err()
            .to_string()
            .contains("intent_unsupported")
    );
    assert_eq!(
        repo.collection_editable_snapshot(user, id)
            .await?
            .observation,
        current.observation
    );
    // The live discriminator alone is insufficient: an obsolete/unconfigured
    // policy must also refuse the new mode instead of creating an order record.
    sqlx::query("INSERT INTO live_collection_heads(collection_id,owner_id,policy_revision,membership_revision,overlay_revision,policy,pinned,excluded,members,generated_members,next_refresh_at) VALUES($1,$2,1,1,1,'{\"discovery\":{\"library_ids\":[]}}','[]','[]','[]','[]',now())").bind(id.0).bind(user).execute(&pool).await?;
    let current = repo.collection_editable_snapshot(user, id).await?;
    let mut intent = batch(&current);
    intent.expected = CollectionEditVersion::Live {
        definition_revision: current.state.definition_revision,
        version: current.observation.live_version.unwrap(),
    };
    intent.live_order_intent =
        Some(LiveOrderIntent::SurvivorsThenAppendV1 { keys: vec![] });
    assert!(
        repo.save_collection_edits(user, id, intent)
            .await
            .unwrap_err()
            .to_string()
            .contains("intent_unsupported")
    );
    let cap: CollectionAuthoringCapabilities = serde_json::from_value(
        serde_json::json!({"schema_version":1,"browse_query_v1":true,"atomic_edit_v1":true,"live_order_v1":true,"supported_media_types":[],"supported_sorts":[],"supported_search_modes":[],"max_query_members":100000,"max_batch_edits":512}),
    )?;
    assert!(!cap.live_order_intent_v1);
    assert!(!cap.terminal_operation_resolution_v1);
    assert_eq!(
        sqlx::query_scalar::<_, i64>(
            "SELECT count(*) FROM collection_authoring_rejections"
        )
        .fetch_one(&pool)
        .await?,
        0
    );
    Ok(())
}
