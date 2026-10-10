//! Persistence/race tests against a migrated disposable PostgreSQL database.
use anyhow::Result;
use chrono::Utc;
use ferrex_core::{
    api::types::history::*,
    database::{
        repositories::{
            content_access::PostgresContentAccessRepository,
            history::{HistoryError, HistoryRepository},
        },
        repository_ports::content_access::ContentAccessRepository,
    },
    domain::content_access::AuthorizedCorpus,
    query::types::MediaFilters,
};
use sqlx::PgPool;
use uuid::Uuid;
async fn account(pool: &PgPool) -> Result<AuthorizedCorpus> {
    let id = Uuid::now_v7();
    sqlx::query("INSERT INTO users(id,username,display_name) VALUES($1,$2,$2)")
        .bind(id)
        .bind(id.to_string())
        .execute(pool)
        .await?;
    Ok(PostgresContentAccessRepository::new(pool.clone())
        .resolve_corpus(id)
        .await?)
}
fn record(id: Uuid) -> HistoryRecord {
    HistoryRecord {
        schema_version: 1,
        id,
        recorded_at: Utc::now(),
        kind: HistoryKind::Search,
        search: HistorySearch {
            query: "private query".into(),
            fields: vec![],
            filters: MediaFilters::default(),
            fuzzy: false,
            library: None,
            series: false,
        },
        discovery: None,
    }
}
fn put(r: HistoryRecord) -> HistoryPut {
    HistoryPut {
        schema_version: 1,
        mutation_id: Uuid::now_v7(),
        epoch: 1,
        expected_revision: None,
        record: r,
    }
}
fn delete() -> HistoryDelete {
    HistoryDelete {
        schema_version: 1,
        mutation_id: Uuid::now_v7(),
        epoch: 1,
    }
}
fn import(records: Vec<HistoryRecord>) -> HistoryImport {
    HistoryImport {
        schema_version: 1,
        mutation_id: Uuid::now_v7(),
        epoch: 1,
        source_id: Uuid::now_v7(),
        entries: records
            .into_iter()
            .map(|record| HistoryImportEntry {
                source_entry_id: record.id,
                record: Some(record),
            })
            .collect(),
    }
}
async fn clear(
    repo: &HistoryRepository,
    c: &AuthorizedCorpus,
) -> Result<HistoryMutationResponse> {
    let p = repo.list(c, Default::default()).await?;
    Ok(repo
        .clear(
            c,
            HistoryClear {
                schema_version: 1,
                mutation_id: Uuid::now_v7(),
                expected_epoch: p.epoch,
                expected_revision: p.revision,
                confirmed: true,
            },
        )
        .await?)
}
#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn replay_delete_clear_and_restart_do_not_retain_or_resurrect_payload(
    pool: PgPool,
) -> Result<()> {
    let c = account(&pool).await?;
    let repo = HistoryRepository::new(pool.clone());
    let id = Uuid::now_v7();
    let request = put(record(id));
    let first = repo.put(&c, id, request.clone()).await?;
    assert_eq!(
        repo.put(&c, id, request.clone()).await?.receipt.revision,
        first.receipt.revision
    );
    let mut mismatch = request.clone();
    mismatch.record.search.query = "changed".into();
    assert!(matches!(
        repo.put(&c, id, mismatch).await,
        Err(HistoryError::Conflict("history_mutation_conflict"))
    ));
    repo.delete(&c, id, delete()).await?;
    let restart = HistoryRepository::new(pool.clone());
    let replay = restart.put(&c, id, request.clone()).await?;
    assert_eq!(replay.receipt.outcome, HistoryOutcome::Superseded);
    assert!(replay.entry.is_none());
    assert!(matches!(
        restart.put(&c, id, put(request.record)).await,
        Err(HistoryError::Deleted)
    ));
    let another = Uuid::now_v7();
    let saved = put(record(another));
    restart.put(&c, another, saved.clone()).await?;
    clear(&restart, &c).await?;
    assert!(restart.put(&c, another, saved).await?.entry.is_none());
    let payloads: Vec<serde_json::Value> =
        sqlx::query_scalar("SELECT receipt FROM native_history_mutations")
            .fetch_all(&pool)
            .await?;
    assert!(!serde_json::to_string(&payloads)?.contains("private query"));
    assert_eq!(
        sqlx::query_scalar::<_, i64>(
            "SELECT count(*) FROM native_history_entries"
        )
        .fetch_one(&pool)
        .await?,
        0
    );
    Ok(())
}
#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn concurrent_writes_delete_and_clear_are_serialized(
    pool: PgPool,
) -> Result<()> {
    let c = account(&pool).await?;
    let repo = HistoryRepository::new(pool.clone());
    let id = Uuid::now_v7();
    let (a, b) = tokio::join!(
        repo.put(&c, id, put(record(id))),
        repo.put(&c, id, put(record(id)))
    );
    assert_eq!(usize::from(a.is_ok()) + usize::from(b.is_ok()), 1);
    let revision = repo.reopen(&c, id).await?.entry.revision;
    let mut update = put(record(id));
    update.expected_revision = Some(revision);
    let (write, del) =
        tokio::join!(repo.put(&c, id, update), repo.delete(&c, id, delete()));
    del?;
    assert!(write.is_ok() || matches!(write, Err(HistoryError::Deleted)));
    assert!(matches!(
        repo.reopen(&c, id).await,
        Err(HistoryError::NotFound)
    ));
    let page = repo.list(&c, Default::default()).await?;
    let another = Uuid::now_v7();
    let (write, cleared) = tokio::join!(
        repo.put(&c, another, put(record(another))),
        repo.clear(
            &c,
            HistoryClear {
                schema_version: 1,
                mutation_id: Uuid::now_v7(),
                expected_epoch: page.epoch,
                expected_revision: page.revision,
                confirmed: true
            }
        )
    );
    match cleared {
        Ok(_) => {
            assert!(matches!(
                write,
                Err(HistoryError::Conflict("history_epoch_conflict"))
            ));
        }
        Err(HistoryError::Conflict("history_revision_conflict")) => {
            write?;
            clear(&repo, &c).await?;
        }
        other => panic!("unexpected clear: {other:?}"),
    }
    assert!(repo.list(&c, Default::default()).await?.entries.is_empty());
    Ok(())
}
#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn imports_keep_identity_are_atomic_and_clear_fences_unseen_devices(
    pool: PgPool,
) -> Result<()> {
    let c = account(&pool).await?;
    let repo = HistoryRepository::new(pool.clone());
    let id = Uuid::now_v7();
    let mut request = import(vec![record(id)]);
    let local = Uuid::now_v7();
    request.entries.push(HistoryImportEntry {
        source_entry_id: local,
        record: None,
    });
    let result = repo.import(&c, request.clone()).await?;
    assert_eq!(result.receipt.imports[1].outcome, HistoryOutcome::LocalOnly);
    assert_eq!(repo.reopen(&c, id).await?.entry.record.id, id);
    request.mutation_id = Uuid::now_v7();
    assert_eq!(
        repo.import(&c, request.clone()).await?.receipt.imports[0].outcome,
        HistoryOutcome::AlreadyImported
    );
    request.entries[0].record.as_mut().unwrap().search.query =
        "conflicting legacy data".into();
    request.mutation_id = Uuid::now_v7();
    let new_id = Uuid::now_v7();
    request.entries.insert(
        0,
        HistoryImportEntry {
            source_entry_id: new_id,
            record: Some(record(new_id)),
        },
    );
    assert!(matches!(
        repo.import(&c, request).await,
        Err(HistoryError::Conflict("history_import_conflict"))
    ));
    assert!(matches!(
        repo.reopen(&c, new_id).await,
        Err(HistoryError::NotFound)
    ));
    let pending = import(vec![record(Uuid::now_v7())]);
    let page = repo.list(&c, Default::default()).await?;
    let (imported, cleared) = tokio::join!(
        repo.import(&c, pending.clone()),
        repo.clear(
            &c,
            HistoryClear {
                schema_version: 1,
                mutation_id: Uuid::now_v7(),
                expected_epoch: page.epoch,
                expected_revision: page.revision,
                confirmed: true
            }
        )
    );
    if cleared.is_err() {
        imported?;
        clear(&repo, &c).await?;
    } else {
        assert!(imported.is_err());
    }
    let mut unseen = import(vec![record(Uuid::now_v7())]);
    unseen.epoch = 2;
    assert!(matches!(
        repo.import(&c, unseen).await,
        Err(HistoryError::Conflict("history_legacy_import_disabled"))
    ));
    assert!(repo.list(&c, Default::default()).await?.entries.is_empty());
    Ok(())
}
#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn pagination_and_account_server_authority_are_fenced(
    pool: PgPool,
) -> Result<()> {
    let c = account(&pool).await?;
    let other = account(&pool).await?;
    let repo = HistoryRepository::new(pool.clone());
    let ids = [Uuid::now_v7(), Uuid::now_v7(), Uuid::now_v7()];
    repo.import(&c, import(ids.map(record).to_vec())).await?;
    let first = repo
        .list(
            &c,
            HistoryListQuery {
                limit: Some(2),
                cursor: None,
            },
        )
        .await?;
    let cursor = first.next_cursor.clone().unwrap();
    let second = repo
        .list(
            &c,
            HistoryListQuery {
                limit: Some(2),
                cursor: Some(cursor.clone()),
            },
        )
        .await?;
    assert_eq!(first.entries.len() + second.entries.len(), 3);
    assert!(!first.entries.iter().any(|r| r.id == second.entries[0].id));
    assert!(matches!(
        repo.list(
            &other,
            HistoryListQuery {
                limit: Some(2),
                cursor: Some(cursor.clone())
            }
        )
        .await,
        Err(HistoryError::NotFound)
    ));
    assert!(matches!(
        repo.reopen(&other, ids[0]).await,
        Err(HistoryError::NotFound)
    ));
    repo.delete(&c, ids[0], delete()).await?;
    assert!(matches!(
        repo.list(
            &c,
            HistoryListQuery {
                limit: Some(2),
                cursor: Some(cursor)
            }
        )
        .await,
        Err(HistoryError::Conflict("history_cursor_stale"))
    ));
    sqlx::query("UPDATE content_access_server SET server_id=$1")
        .bind(Uuid::now_v7())
        .execute(&pool)
        .await?;
    assert!(matches!(
        repo.list(&c, Default::default()).await,
        Err(HistoryError::Conflict("history_authority_changed"))
    ));
    let fresh = PostgresContentAccessRepository::new(pool.clone())
        .resolve_corpus(c.account_id())
        .await?;
    assert!(
        repo.list(&fresh, Default::default())
            .await?
            .entries
            .is_empty()
    );
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn discovery_reopen_checks_authority_without_touching_operation_or_recovery(
    pool: PgPool,
) -> Result<()> {
    use ferrex_core::{
        api::types::semantic_discovery::DiscoveryRequest,
        database::repositories::semantic_discovery::SemanticDiscoveryRepository,
    };
    let c = account(&pool).await?;
    let other = account(&pool).await?;
    let repo = HistoryRepository::new(pool.clone());
    let run = Uuid::now_v7();
    let proposal = Uuid::now_v7();
    let request_id = Uuid::now_v7();
    sqlx::query("INSERT INTO intelligence_runs(id,run_kind,user_id) VALUES($1,'search',$2)").bind(run).bind(c.account_id()).execute(&pool).await?;
    let request = DiscoveryRequest {
        request_id,
        pipeline: Default::default(),
        prompt: "recorded discovery".into(),
        library_ids: vec![],
        filters: Default::default(),
        reference_media_ids: vec![],
        pinned_media_ids: vec![],
        target_count: 8,
        use_watch_history: false,
        language: None,
    };
    SemanticDiscoveryRepository::new(pool.clone())
        .reserve(proposal, run, &c, &request, false)
        .await?;
    let id = Uuid::now_v7();
    let mut rec = record(id);
    rec.kind = HistoryKind::Discovery;
    rec.discovery = Some(HistoryDiscovery {
        request_id,
        proposal_id: proposal,
        run_id: run,
        proposal_revision: None,
    });
    let before: serde_json::Value = sqlx::query_scalar(
        "SELECT to_jsonb(r) FROM semantic_discovery_runs r WHERE id=$1",
    )
    .bind(proposal)
    .fetch_one(&pool)
    .await?;
    repo.put(&c, id, put(rec.clone())).await?;
    assert_eq!(
        repo.reopen(&c, id).await?.discovery_availability,
        HistoryAvailability::Ready
    );
    assert!(matches!(
        repo.put(&other, id, put(rec)).await,
        Err(HistoryError::NotFound)
    ));
    sqlx::query("UPDATE semantic_discovery_runs SET request=request-'pipeline' WHERE id=$1").bind(proposal).execute(&pool).await?;
    assert_eq!(
        repo.reopen(&c, id).await?.discovery_availability,
        HistoryAvailability::Unavailable
    );
    sqlx::query("UPDATE semantic_discovery_runs SET request=$2 WHERE id=$1")
        .bind(proposal)
        .bind(serde_json::to_value(&request)?)
        .execute(&pool)
        .await?;
    sqlx::query("UPDATE account_content_policies SET revision=revision+1 WHERE account_id=$1").bind(c.account_id()).execute(&pool).await?;
    let fresh = PostgresContentAccessRepository::new(pool.clone())
        .resolve_corpus(c.account_id())
        .await?;
    assert_eq!(
        repo.reopen(&fresh, id).await?.discovery_availability,
        HistoryAvailability::AuthorityChanged
    );
    clear(&repo, &fresh).await?;
    let after: serde_json::Value = sqlx::query_scalar(
        "SELECT to_jsonb(r) FROM semantic_discovery_runs r WHERE id=$1",
    )
    .bind(proposal)
    .fetch_one(&pool)
    .await?;
    assert_eq!(before, after);
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT count(*) FROM intelligence_runs")
            .fetch_one(&pool)
            .await?,
        1
    );
    assert_eq!(
        sqlx::query_scalar::<_, i64>(
            "SELECT count(*) FROM intelligence_run_events"
        )
        .fetch_one(&pool)
        .await?,
        0
    );
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn revoked_library_filters_are_not_returned_and_delayed_scope_is_rejected(
    pool: PgPool,
) -> Result<()> {
    let c = account(&pool).await?;
    let library = Uuid::now_v7();
    sqlx::query("INSERT INTO libraries(id,name,library_type,paths) VALUES($1,'History library','movies',ARRAY['/history-fixture'])").bind(library).execute(&pool).await?;
    let authority = PostgresContentAccessRepository::new(pool.clone());
    let c = authority.resolve_corpus(c.account_id()).await?;
    let repo = HistoryRepository::new(pool.clone());
    let id = Uuid::now_v7();
    let mut rec = record(id);
    rec.search.library = Some(ferrex_core::types::LibraryId(library));
    let saved = put(rec);
    repo.put(&c, id, saved.clone()).await?;
    sqlx::query("UPDATE account_content_policies SET all_libraries=false,revision=revision+1 WHERE account_id=$1").bind(c.account_id()).execute(&pool).await?;
    let fresh = authority.resolve_corpus(c.account_id()).await?;
    assert!(matches!(
        repo.reopen(&fresh, id).await,
        Err(HistoryError::NotFound)
    ));
    assert!(repo.put(&fresh, id, saved.clone()).await?.entry.is_none());
    assert!(matches!(
        repo.put(&c, id, saved).await,
        Err(HistoryError::Conflict("history_authority_changed"))
    ));
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn pending_reference_follows_completion_without_history_write_but_pinned_revision_does_not(
    pool: PgPool,
) -> Result<()> {
    use ferrex_core::{
        api::types::semantic_discovery::{
            DiscoveryProposal, DiscoveryRequest, DiscoveryRule,
        },
        application::discovery_refinement::proposal_revision,
        database::repositories::semantic_discovery::SemanticDiscoveryRepository,
    };
    let c = account(&pool).await?;
    let repo = HistoryRepository::new(pool.clone());
    let run = Uuid::now_v7();
    let proposal_id = Uuid::now_v7();
    let request_id = Uuid::now_v7();
    sqlx::query("INSERT INTO intelligence_runs(id,run_kind,user_id) VALUES($1,'search',$2)").bind(run).bind(c.account_id()).execute(&pool).await?;
    let request = DiscoveryRequest {
        request_id,
        pipeline: Default::default(),
        prompt: "pending history".into(),
        library_ids: vec![],
        filters: Default::default(),
        reference_media_ids: vec![],
        pinned_media_ids: vec![],
        target_count: 8,
        use_watch_history: false,
        language: None,
    };
    SemanticDiscoveryRepository::new(pool.clone())
        .reserve(proposal_id, run, &c, &request, false)
        .await?;
    let id = Uuid::now_v7();
    let mut rec = record(id);
    rec.kind = HistoryKind::Discovery;
    rec.discovery = Some(HistoryDiscovery {
        request_id,
        proposal_id,
        run_id: run,
        proposal_revision: None,
    });
    let saved = repo.put(&c, id, put(rec)).await?;
    let history_before: serde_json::Value = sqlx::query_scalar(
        "SELECT to_jsonb(h) FROM native_history_entries h WHERE id=$1",
    )
    .bind(id)
    .fetch_one(&pool)
    .await?;
    assert_eq!(
        repo.reopen(&c, id).await?.discovery_availability,
        HistoryAvailability::Ready
    );
    // Persist a server completion fixture without a runtime/provider or another
    // history PUT. This represents completion while all history clients are away.
    let mut proposal = DiscoveryProposal {
        selection_contract_version: None,
        eligibility: None,
        query_plan: None,
        evaluation: None,
        id: proposal_id,
        run_id: run,
        owner_id: c.account_id(),
        server_id: c.server_id(),
        policy_revision: c.policy_revision(),
        corpus_revision: c.corpus_revision(),
        request: request.clone(),
        candidates: vec![],
        reference_context: vec![],
        coverage: Default::default(),
        choices: vec![],
        notices: vec![],
        model: "fixture-no-provider".into(),
    };
    let mut tx = pool.begin().await?;
    sqlx::query("UPDATE semantic_discovery_runs SET status='succeeded',proposal=$2,finished_at=now() WHERE id=$1").bind(proposal_id).bind(serde_json::to_value(&proposal)?).execute(&mut *tx).await?;
    sqlx::query("UPDATE intelligence_runs SET status='succeeded',finished_at=now() WHERE id=$1").bind(run).execute(&mut *tx).await?;
    tx.commit().await?;
    let restarted = HistoryRepository::new(pool.clone());
    let reopened = restarted.reopen(&c, id).await?;
    assert_eq!(reopened.discovery_availability, HistoryAvailability::Ready);
    assert_eq!(reopened.entry.revision, saved.receipt.revision);
    assert!(
        reopened
            .entry
            .record
            .discovery
            .as_ref()
            .unwrap()
            .proposal_revision
            .is_none()
    );
    let history_after: serde_json::Value = sqlx::query_scalar(
        "SELECT to_jsonb(h) FROM native_history_entries h WHERE id=$1",
    )
    .bind(id)
    .fetch_one(&pool)
    .await?;
    assert_eq!(history_before, history_after);
    let pinned_id = Uuid::now_v7();
    let mut pinned = reopened.entry.record.clone();
    pinned.id = pinned_id;
    let revision = proposal_revision(
        &proposal,
        &DiscoveryRule::from_request(&request).with_eligibility(&proposal),
    )?;
    pinned.discovery.as_mut().unwrap().proposal_revision = Some(revision);
    restarted.put(&c, pinned_id, put(pinned)).await?;
    assert_eq!(
        restarted
            .reopen(&c, pinned_id)
            .await?
            .discovery_availability,
        HistoryAvailability::Ready
    );
    proposal.notices.push("Updated persisted result".into());
    sqlx::query("UPDATE semantic_discovery_runs SET proposal=$2 WHERE id=$1")
        .bind(proposal_id)
        .bind(serde_json::to_value(&proposal)?)
        .execute(&pool)
        .await?;
    assert_eq!(
        restarted
            .reopen(&c, pinned_id)
            .await?
            .discovery_availability,
        HistoryAvailability::Unavailable
    );
    assert_eq!(
        restarted.reopen(&c, id).await?.discovery_availability,
        HistoryAvailability::Ready
    );
    assert_eq!(
        sqlx::query_scalar::<_, i64>(
            "SELECT count(*) FROM intelligence_run_events"
        )
        .fetch_one(&pool)
        .await?,
        0
    );
    Ok(())
}
