//! Persistent authoring contract, canonical-query parity and source consumers.
use anyhow::Result;
use ferrex_core::{
    api::types::{
        channels::*, collection_authoring::*, collections::*, filters::*,
    },
    database::{
        repositories::{
            channels::PostgresChannelRepository,
            collections::PostgresCollectionRepository,
            content_access::PostgresContentAccessRepository,
            query::PostgresQueryRepository,
        },
        repository_ports::{
            collections::{CollectionReadMode, CollectionRepository},
            content_access::ContentAccessRepository,
        },
    },
    query::{expression::*, types::*},
};
use ferrex_model::{LibraryId, MediaID, MovieID};
use serde_json::{Value, json};
use sqlx::PgPool;
use uuid::Uuid;
fn library() -> LibraryId {
    LibraryId(Uuid::parse_str("aaaaaaaa-aaaa-aaaa-aaaa-aaaaaaaaaaaa").unwrap())
}
async fn owner(pool: &PgPool) -> Result<Uuid> {
    let id = Uuid::now_v7();
    sqlx::query("INSERT INTO users(id,username,display_name) VALUES($1,$2,'Browse fixture')").bind(id).bind(format!("browse-{id}")).execute(pool).await?;
    Ok(id)
}
async fn movie(pool: &PgPool, n: i32) -> Result<MediaID> {
    let id = Uuid::now_v7();
    let file = Uuid::now_v7();
    let title = if n % 2 == 0 {
        format!("Alpha {n}")
    } else {
        format!("Beta {n}")
    };
    sqlx::query("INSERT INTO media_files(id,library_id,media_id,media_type,file_path,filename,file_size,technical_metadata) VALUES($1,$2,$3,'movie',$4,'fixture.mkv',$5,$6)")
        .bind(file)
        .bind(library().0)
        .bind(id)
        .bind(format!("/browse/{id}"))
        .bind(i64::from(100 + n))
        .bind(json!({ "height":if n%2==0 { 1080} else{ 720} } ))
        .execute(pool)
        .await?;
    sqlx::query("INSERT INTO movie_references(id,library_id,file_id,tmdb_id,title,batch_id,discovered_at) VALUES($1,$2,$3,$4,$5,1,to_timestamp($6))").bind(id).bind(library().0).bind(file).bind(9000 + i64::from(n)).bind(&title).bind(1000.0 + f64::from(n)).execute(pool).await?;
    let payload = json!({ "title":title, "overview":if n%2==0 { "moon voyage"} else{ "earth garden"} , "release_date":if n%2==0 { "1984-01-01"} else{ "1995-01-01"} , "vote_average":if n%2==0 { 8.0} else{ 5.0} , "runtime":90+n, "popularity":n as f64, "genres":[{ "id":if n%2==0 { 1} else{ 2} , "name":if n%2==0 { "Drama"} else{ "Comedy"} } ], "metadata_coverage":[{ "field":"title", "scope":"movie", "fetched_at":100} , { "field":"release_date", "scope":"movie", "fetched_at":100} , { "field":"genres", "scope":"movie", "fetched_at":100} ]} );
    sqlx::query("INSERT INTO media_metadata_snapshots(media_kind,media_id,tmdb_id,payload,fetched_at) VALUES('movie',$1,$2,$3,now())").bind(id).bind(9000 + i64::from(n)).bind(payload).execute(pool).await?;
    Ok(MediaID::Movie(MovieID(id)))
}
fn filters(sort: SortBy) -> FilterIndicesRequest {
    FilterIndicesRequest {
        media_type: Some(MediaTypeFilter::Movie),
        content_ratings: Vec::new(),
        genres: vec![],
        year_range: None,
        rating_range: None,
        resolution_range: None,
        watch_status: None,
        search: None,
        sort: Some(sort),
        order: Some(SortOrder::Ascending),
    }
}
// These pre-index fixtures exercise historical persisted AST definitions.
// Scalar LibraryControls are covered separately against actual Browse indices.
fn expression_input(
    library: LibraryId,
    filters: FilterIndicesRequest,
) -> BrowseCollectionInput {
    let q = filter_indices_query(
        &filters,
        library,
        filters.media_type.unwrap_or(MediaTypeFilter::Movie),
    )
    .unwrap();
    BrowseCollectionInput::Expression {
        query: CollectionBrowseQuery {
            expression: q.expression,
            filters: q.filters,
            search: q.search,
            sort: q.sort,
        },
    }
}
fn input(filters: FilterIndicesRequest) -> BrowseCollectionInput {
    expression_input(library(), filters)
}
async fn preview(
    repo: &PostgresCollectionRepository,
    user: Uuid,
    input: BrowseCollectionInput,
) -> Result<BrowseCollectionPreview> {
    Ok(repo
        .preview_browse_collection(
            user,
            PreviewBrowseCollectionRequest {
                schema_version: 1,
                input,
            },
        )
        .await?)
}
fn create(
    input: BrowseCollectionInput,
    p: &BrowseCollectionPreview,
) -> CreateBrowseCollectionRequest {
    CreateBrowseCollectionRequest {
        schema_version: 1,
        operation_id: Uuid::now_v7(),
        title: "Saved browse".into(),
        input,
        expected_observation: p.observation.clone(),
    }
}
#[sqlx::test(
    migrator = "ferrex_core::MIGRATOR",
    fixtures(path = "../fixtures", scripts("test_libraries"))
)]
async fn ordinary_filters_and_sorts_preserve_canonical_membership(
    pool: PgPool,
) -> Result<()> {
    let user = owner(&pool).await?;
    let mut ids = vec![];
    for n in 0..8 {
        ids.push(movie(&pool, n).await?);
    }
    sqlx::query("INSERT INTO user_watch_progress(user_id,media_uuid,media_type,position,duration,last_watched,updated_at) VALUES($1,$2,0,10,100,123,123)").bind(user).bind(ids[0].as_uuid()).execute(&pool).await?;
    let corpus = PostgresContentAccessRepository::new(pool.clone())
        .resolve_corpus(user)
        .await?;
    let repo = PostgresCollectionRepository::new(pool.clone());
    let browse = PostgresQueryRepository::new(pool.clone());
    let mut specs = vec![];
    for sort in [
        SortBy::Title,
        SortBy::DateAdded,
        SortBy::CreatedAt,
        SortBy::ReleaseDate,
        SortBy::Rating,
        SortBy::Runtime,
        SortBy::Resolution,
        SortBy::FileSize,
        SortBy::LastWatched,
        SortBy::Popularity,
    ] {
        for order in [SortOrder::Ascending, SortOrder::Descending] {
            let mut f = filters(sort);
            f.order = Some(order);
            specs.push(f);
        }
    }
    let mut f = filters(SortBy::Title);
    f.genres = vec!["Drama".into()];
    specs.push(f.clone());
    f.year_range = Some(ScalarRange::new(1980, 1989));
    f.resolution_range = Some(ScalarRange::new(961, 1344));
    f.search = Some("moon".into());
    specs.push(f);
    let mut f = filters(SortBy::Title);
    f.rating_range = Some(ScalarRange::new(70, 100));
    specs.push(f);
    for watch in [
        ferrex_core::domain::watch::WatchStatusFilter::Unwatched,
        ferrex_core::domain::watch::WatchStatusFilter::InProgress,
        ferrex_core::domain::watch::WatchStatusFilter::Completed,
    ] {
        let mut f = filters(SortBy::Title);
        f.watch_status = Some(watch);
        specs.push(f);
    }
    for spec in specs {
        let canonical =
            filter_indices_query(&spec, library(), MediaTypeFilter::Movie)?;
        let expected = browse
            .query_expression_authorized(&canonical, &corpus)
            .await?
            .into_iter()
            .map(|v| v.id)
            .collect::<Vec<_>>();
        let source = input(spec);
        let p = preview(&repo, user, source.clone()).await?;
        assert_eq!(p.sample, expected);
        assert_eq!(p.observation.member_count, expected.len());
        assert!(p.complete);
        let ack = repo
            .create_browse_collection(user, create(source, &p))
            .await?;
        let state = repo
            .collection_authoring_state(user, ack.collection_id)
            .await?;
        let CollectionAuthoringDefinition::BrowseQuery { query, .. } =
            state.definition
        else {
            panic!("wrong owner")
        };
        assert_eq!(
            serde_json::to_value(query)?,
            serde_json::to_value(p.normalized_query)?
        );
        let members = repo
            .authorized(&corpus)?
            .list_collection_items(
                ack.collection_id,
                ListCollectionItemsRequest::default(),
                CollectionReadMode::Normal,
            )
            .await?;
        assert_eq!(
            members
                .items
                .into_iter()
                .map(|v| v.media_id)
                .collect::<Vec<_>>(),
            expected
        );
    }
    let mut f = filters(SortBy::Title);
    f.genres = vec!["Drama".into()];
    assert_eq!(preview(&repo, user, input(f)).await?.sample.len(), 4);
    Ok(())
}
#[sqlx::test(
    migrator = "ferrex_core::MIGRATOR",
    fixtures(path = "../fixtures", scripts("test_libraries"))
)]
async fn complete_query_roundtrip_single_connection_receipts_and_source_consumers(
    pool: PgPool,
) -> Result<()> {
    let user = owner(&pool).await?;
    for n in 0..35 {
        movie(&pool, n).await?;
    }
    let single = sqlx::postgres::PgPoolOptions::new()
        .max_connections(1)
        .connect_with((*pool.connect_options()).clone())
        .await?;
    let repo = PostgresCollectionRepository::new(single.clone());
    let mut query = preview(&repo, user, input(filters(SortBy::Title)))
        .await?
        .normalized_query;
    query.expression = Some(QueryExpression::All {
        expressions: vec![
            query.expression.clone().unwrap(),
            QueryExpression::Any {
                expressions: vec![
                    QueryExpression::Predicate {
                        predicate: QueryPredicate::Contains {
                            field: QueryField::Title,
                            text: "Alpha".into(),
                        },
                    },
                    QueryExpression::Predicate {
                        predicate: QueryPredicate::Contains {
                            field: QueryField::Description,
                            text: "garden".into(),
                        },
                    },
                ],
            },
        ],
    });
    query.sort.secondary = Some(SortBy::FileSize);
    let source = BrowseCollectionInput::Expression {
        query: query.clone(),
    };
    let p = preview(&repo, user, source.clone()).await?;
    assert_eq!(p.sample.len(), 24);
    assert_eq!(p.observation.member_count, 35);
    let request = create(source, &p);
    let ack = repo.create_browse_collection(user, request.clone()).await?;
    assert!(
        repo.create_browse_collection(user, request.clone())
            .await?
            .replayed
    );
    let state = repo
        .collection_authoring_state(user, ack.collection_id)
        .await?;
    let CollectionAuthoringDefinition::BrowseQuery { query: saved, .. } =
        state.definition
    else {
        panic!("wrong owner")
    };
    assert_eq!(serde_json::to_value(saved)?, serde_json::to_value(query)?);
    let corpus = PostgresContentAccessRepository::new(pool.clone())
        .resolve_corpus(user)
        .await?;
    let members = repo
        .authorized(&corpus)?
        .list_collection_items(
            ack.collection_id,
            ListCollectionItemsRequest {
                page: CollectionPagination {
                    cursor: None,
                    limit: 100,
                },
                availability: None,
            },
            CollectionReadMode::Normal,
        )
        .await?;
    assert_eq!(members.page.total, 35);
    assert_eq!(members.items.len(), 35);
    let home = repo
        .home_source_snapshot(&corpus, ack.collection_id, Some(2))
        .await?
        .unwrap();
    assert_eq!(home.items.len(), 2);
    let channels = PostgresChannelRepository::new(single.clone());
    let cp = channels
        .collection_preview(
            user,
            CollectionChannelPreviewRequest {
                title: "Browse channel".into(),
                collection_id: ack.collection_id,
                policy: ChannelPolicy {
                    max_entries: 2,
                    ..Default::default()
                },
            },
            Some(1),
        )
        .await?;
    assert_eq!(cp.collection_source.as_ref().unwrap().logical_count, 35);
    assert_eq!(cp.entries[0].media_id, members.items[0].media_id);
    let saved_channel = channels
        .save_qualified(
            user,
            SaveChannelRequest {
                preview_id: cp.preview_id,
                command_id: Uuid::now_v7(),
            },
            Some(1),
        )
        .await?;
    let original = channels.session(user, saved_channel.id).await?;
    let mut changed = request.clone();
    changed.title = "Different".into();
    assert!(repo.create_browse_collection(user, changed).await.is_err());
    let newer = movie(&pool, 40).await?;
    let current = preview(&repo, user, request.input.clone()).await?;
    let update = UpdateBrowseCollectionRequest {
        schema_version: 1,
        operation_id: Uuid::now_v7(),
        expected_revision: ack.result_revision,
        title: "Edited".into(),
        input: request.input.clone(),
        expected_observation: current.observation,
    };
    let changed = repo
        .update_browse_collection(user, ack.collection_id, update.clone())
        .await?;
    assert_eq!(changed.member_count, 36);
    assert!(
        repo.update_browse_collection(user, ack.collection_id, update)
            .await?
            .replayed
    );
    assert_eq!(channels.session(user, saved_channel.id).await?, original);
    let members = repo
        .authorized(&corpus)?
        .list_collection_items(
            ack.collection_id,
            ListCollectionItemsRequest {
                page: CollectionPagination {
                    cursor: None,
                    limit: 100,
                },
                availability: None,
            },
            CollectionReadMode::Normal,
        )
        .await?;
    assert!(members.items.iter().any(|v| v.media_id == newer));
    sqlx::query("DELETE FROM collection_definitions WHERE id=$1")
        .bind(ack.collection_id.0)
        .execute(&pool)
        .await?;
    assert!(
        !repo
            .collection_authoring_operation(user, request.operation_id)
            .await?
            .available
    );
    assert!(
        !repo
            .create_browse_collection(user, request)
            .await?
            .available
    );
    single.close().await;
    Ok(())
}
#[sqlx::test(
    migrator = "ferrex_core::MIGRATOR",
    fixtures(path = "../fixtures", scripts("test_libraries"))
)]
async fn drift_concurrent_receipts_and_owner_fences(
    pool: PgPool,
) -> Result<()> {
    let user = owner(&pool).await?;
    let outsider = owner(&pool).await?;
    movie(&pool, 0).await?;
    let repo = PostgresCollectionRepository::new(pool.clone());
    let source = input(filters(SortBy::Title));
    let old = preview(&repo, user, source.clone()).await?;
    movie(&pool, 1).await?;
    assert!(
        repo.create_browse_collection(user, create(source.clone(), &old))
            .await
            .unwrap_err()
            .to_string()
            .contains("source_changed")
    );
    let p = preview(&repo, user, source.clone()).await?;
    let request = create(source, &p);
    let (a, b) = tokio::join!(
        repo.create_browse_collection(user, request.clone()),
        repo.create_browse_collection(user, request.clone())
    );
    let a = a?;
    let b = b?;
    assert_eq!(a.collection_id, b.collection_id);
    assert!(a.replayed != b.replayed);
    assert!(
        repo.collection_authoring_state(outsider, a.collection_id)
            .await
            .is_err()
    );
    assert!(
        repo.collection_authoring_operation(outsider, request.operation_id)
            .await
            .is_err()
    );
    let legacy: UpdateCollectionRequest = serde_json::from_value(
        json!({ "title":"Bypass", "expected_revision":a.result_revision} ),
    )?;
    assert!(
        repo.update_collection(a.collection_id, legacy)
            .await
            .unwrap_err()
            .to_string()
            .contains("upgrade_required")
    );
    let rule = serde_json::to_value(DynamicCollectionRule::default())?;
    assert!(sqlx::query("INSERT INTO collection_dynamic_rules(collection_id,rule_json,rule_schema_version,rule_hash) VALUES($1,$2,1,'bypass')").bind(a.collection_id.0).bind(rule).execute(&pool).await.is_err());
    let update = UpdateBrowseCollectionRequest {
        schema_version: 1,
        operation_id: Uuid::now_v7(),
        expected_revision: a.result_revision,
        title: "CAS".into(),
        input: request.input.clone(),
        expected_observation: request.expected_observation.clone(),
    };
    let mut competing = update.clone();
    competing.operation_id = Uuid::now_v7();
    competing.title = "Other".into();
    let (x, y) = tokio::join!(
        repo.update_browse_collection(user, a.collection_id, update),
        repo.update_browse_collection(user, a.collection_id, competing)
    );
    assert_eq!(usize::from(x.is_ok()) + usize::from(y.is_ok()), 1);
    let access = PostgresContentAccessRepository::new(pool.clone());
    let corpus = access.resolve_corpus(user).await?;
    access.update_policy(user, user, ferrex_core::api::types::content_access::UpdateContentAccessRequest { expected_revision: corpus.policy_revision(), all_libraries: false, library_ids: vec![] }).await?;
    assert!(
        repo.collection_authoring_state(user, a.collection_id)
            .await
            .is_err()
    );
    assert!(
        repo.collection_authoring_operation(user, request.operation_id)
            .await
            .is_err()
    );
    Ok(())
}
#[sqlx::test(
    migrator = "ferrex_core::MIGRATOR",
    fixtures(path = "../fixtures", scripts("test_libraries"))
)]
async fn editable_snapshot_is_complete_and_live_disclosure_is_current(
    pool: PgPool,
) -> Result<()> {
    let user = owner(&pool).await?;
    let first = movie(&pool, 0).await?;
    let second = movie(&pool, 1).await?;
    let repo = PostgresCollectionRepository::new(pool.clone());
    let manual: CreateCollectionRequest = serde_json::from_value(
        json!({ "title":"Manual", "kind":"manual", "owner":{ "owner_type":"user", "user_id":user} , "visibility":"private"} ),
    )?;
    let id = repo.create_collection(manual).await?.summary.identity.id;
    let add: ManualAddCollectionItemsRequest = serde_json::from_value(
        json!({ "items":[{ "media_id":first} , { "media_id":second} ]} ),
    )?;
    repo.manual_add_collection_items(id, add, Some(user))
        .await?;
    sqlx::query("UPDATE media_files SET is_available=false WHERE media_id=$1")
        .bind(second.as_uuid())
        .execute(&pool)
        .await?;
    let snapshot = repo.collection_editable_snapshot(user, id).await?;
    assert!(snapshot.complete);
    assert_eq!(snapshot.observation.member_count, 2);
    assert_eq!(snapshot.items.len(), 2);
    assert_eq!(
        snapshot.items[1].availability,
        CollectionEditableAvailability::Unavailable
    );
    let again = repo.collection_editable_snapshot(user, id).await?;
    assert_eq!(again.observation, snapshot.observation);
    // An obsolete live policy still cannot disclose inaccessible references.
    sqlx::query("INSERT INTO live_collection_heads(collection_id,owner_id,policy_revision,membership_revision,overlay_revision,policy,pinned,excluded,members,generated_members,next_refresh_at) VALUES($1,$2,1,1,1,$3,$4,'[]',$5,$5,now())")
        .bind(id.0)
        .bind(user)
        .bind(json!({ "discovery":{ "library_ids":[library()], "reference_media_ids":[first]} } ))
        .bind(json!([first]))
        .bind(json!([first, second]))
        .execute(&pool)
        .await?;
    let state = repo.collection_authoring_state(user, id).await?;
    assert!(matches!(state.definition, CollectionAuthoringDefinition::Live { policy: ferrex_core::api::types::live_collections::LiveCollectionPolicyState::ReconfigurationRequired, .. }));
    let live = repo.collection_editable_snapshot(user, id).await?;
    assert!(live.observation.live_version.is_some());
    assert_eq!(live.items.len(), 2);
    let rejected = sqlx::query("UPDATE collection_manual_memberships SET position_key=position_key+10 WHERE collection_id=$1 AND media_id=$2").bind(id.0).bind(first.as_uuid()).execute(&pool).await.unwrap_err();
    assert!(
        matches!(rejected, sqlx::Error::Database(ref db) if db.code().as_deref()==Some("40001"))
    );
    // Controlled inconsistent head fixture proves the read refuses an edit base
    // which disagrees with its published ordering.
    sqlx::query(
        "UPDATE live_collection_heads SET members=$2 WHERE collection_id=$1",
    )
    .bind(id.0)
    .bind(json!([second, first]))
    .execute(&pool)
    .await?;
    assert!(
        repo.collection_editable_snapshot(user, id)
            .await
            .unwrap_err()
            .to_string()
            .contains("publication_changed")
    );
    let access = PostgresContentAccessRepository::new(pool.clone());
    let corpus = access.resolve_corpus(user).await?;
    access.update_policy(user, user, ferrex_core::api::types::content_access::UpdateContentAccessRequest { expected_revision: corpus.policy_revision(), all_libraries: false, library_ids: vec![] }).await?;
    let state = repo.collection_authoring_state(user, id).await?;
    assert!(matches!(
        state.definition,
        CollectionAuthoringDefinition::LiveRestricted { .. }
    ));
    sqlx::query(
        "UPDATE live_collection_heads SET members=$2 WHERE collection_id=$1",
    )
    .bind(id.0)
    .bind(json!([first, second]))
    .execute(&pool)
    .await?;
    let restricted = repo.collection_editable_snapshot(user, id).await?;
    assert_eq!(restricted.items.len(), 2);
    assert_eq!(
        restricted
            .items
            .iter()
            .map(|v| &v.item_key)
            .collect::<Vec<_>>(),
        snapshot
            .items
            .iter()
            .map(|v| &v.item_key)
            .collect::<Vec<_>>()
    );
    assert!(restricted.items.iter().all(|v| v.media_id.is_none()
        && v.title.is_none()
        && v.availability == CollectionEditableAvailability::Restricted));
    Ok(())
}
#[sqlx::test(
    migrator = "ferrex_core::MIGRATOR",
    fixtures(path = "../fixtures", scripts("test_libraries"))
)]
async fn full_size_bound_or_timeout_and_lock_timeout_persist_nothing(
    pool: PgPool,
) -> Result<()> {
    let user = owner(&pool).await?;
    let repo = PostgresCollectionRepository::new(pool.clone());
    let empty = preview(&repo, user, input(filters(SortBy::Title))).await?;
    sqlx::query(
        r#"WITH ids AS MATERIALIZED (SELECT uuidv7() mid,uuidv7() fid,n FROM generate_series(1,100001)n),
        files AS(INSERT INTO media_files(id,library_id,media_id,media_type,file_path,filename,file_size)
          SELECT fid,$1,mid,'movie','/browse/'||fid::text,fid::text,10 FROM ids RETURNING id)
        INSERT INTO movie_references(id,library_id,file_id,tmdb_id,title,batch_id)
          SELECT mid,$1,fid,n,'Overflow',1 FROM ids JOIN files ON files.id=ids.fid"#,
    )
    .bind(library().0)
    .execute(&pool)
    .await?;
    let repo = PostgresCollectionRepository::new(pool.clone());
    let started = std::time::Instant::now();
    let error = preview(&repo, user, input(filters(SortBy::Title)))
        .await
        .unwrap_err()
        .to_string();
    assert!(
        error.contains("100000") || error.contains("timeout"),
        "{error}"
    );
    eprintln!(
        "S1_MEASUREMENT candidates=100001 bounded_error={error} elapsed_ms={}",
        started.elapsed().as_millis()
    );
    let mut tx = pool.begin().await?;
    sqlx::query("SELECT id FROM users WHERE id=$1 FOR UPDATE")
        .bind(user)
        .execute(&mut *tx)
        .await?;
    let error = repo
        .create_browse_collection(
            user,
            create(input(filters(SortBy::Title)), &empty),
        )
        .await
        .unwrap_err()
        .to_string();
    assert!(error.contains("timeout"), "{error}");
    tx.rollback().await?;
    let definitions: i64 =
        sqlx::query_scalar("SELECT count(*) FROM collection_browse_queries")
            .fetch_one(&pool)
            .await?;
    let receipts: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM collection_authoring_operations",
    )
    .fetch_one(&pool)
    .await?;
    assert_eq!((definitions, receipts), (0, 0));
    Ok(())
}
#[test]
fn unknown_nested_query_fields_are_rejected_instead_of_discarded() {
    let mut controls =
        serde_json::to_value(input(filters(SortBy::Title))).unwrap();
    controls["filters"]["future_watch_mode"] = json!("all_accounts");
    assert!(serde_json::from_value::<BrowseCollectionInput>(controls).is_err());
    let query = CollectionBrowseQuery {
        filters: MediaFilters {
            library_ids: vec![library().0],
            ..Default::default()
        },
        search: None,
        expression: Some(QueryExpression::All {
            expressions: vec![],
        }),
        sort: SortCriteria::default(),
    };
    let mut value = serde_json::to_value(&query).unwrap();
    value["expression"]["future_constraint"] = json!(true);
    assert!(serde_json::from_value::<CollectionBrowseQuery>(value).is_err());
}
#[sqlx::test(
    migrator = "ferrex_core::MIGRATOR",
    fixtures(path = "../fixtures", scripts("test_libraries"))
)]
async fn series_sort_watch_resolution_and_unknown_negation_are_preserved(
    pool: PgPool,
) -> Result<()> {
    let user = owner(&pool).await?;
    let other = owner(&pool).await?;
    sqlx::query("UPDATE catalog_index_watch_sequence SET global_watch_ready=false WHERE account_id=$1").bind(user).execute(&pool).await?;
    let lib = LibraryId(Uuid::now_v7());
    sqlx::query("INSERT INTO libraries(id,name,library_type,paths) VALUES($1,'Series','tvshows',ARRAY['/series'])").bind(lib.0).execute(&pool).await?;
    let mut series_ids = vec![];
    for n in 0..2 {
        let series = Uuid::now_v7();
        let season = Uuid::now_v7();
        let ep = Uuid::now_v7();
        let file = Uuid::now_v7();
        sqlx::query("INSERT INTO series(id,library_id,tmdb_id,title) VALUES($1,$2,$3,$4)").bind(series).bind(lib.0).bind(9900_i64 + n).bind(if n == 0 { "Alpha" } else { "Beta" }).execute(&pool).await?;
        sqlx::query("INSERT INTO season_references(id,series_id,season_number,tmdb_series_id,library_id) VALUES($1,$2,1,$3,$4)").bind(season).bind(series).bind(9900_i64 + n).bind(lib.0).execute(&pool).await?;
        sqlx::query("INSERT INTO media_files(id,library_id,media_id,media_type,file_path,filename,file_size,technical_metadata) VALUES($1,$2,$3,'episode',$4,'episode.mkv',$5,$6)")
            .bind(file)
            .bind(lib.0)
            .bind(ep)
            .bind(format!("/series/{ep}"))
            .bind(if n == 0 { 400_i64 } else { 50 })
            .bind(json!({ "height":if n==0 { 1080} else{ 720} } ))
            .execute(&pool)
            .await?;
        sqlx::query("INSERT INTO episode_references(id,series_id,season_id,file_id,season_number,episode_number,tmdb_series_id) VALUES($1,$2,$3,$4,1,1,$5)").bind(ep).bind(series).bind(season).bind(file).bind(9900_i64 + n).execute(&pool).await?;
        sqlx::query("INSERT INTO media_metadata_snapshots(media_kind,media_id,tmdb_id,payload,fetched_at) VALUES('series',$1,$2,$3,now())")
            .bind(series)
            .bind(9900_i64 + n)
            .bind(json!({ "name":if n==0 { "Alpha"} else{ "Beta"} , "first_air_date":if n==0 { "1984-01-01"} else{ "2000-01-01"} , "popularity":if n==0 { Value::Null} else{ json!(4)} , "metadata_coverage":[{ "field":"first_air_date", "scope":"series", "fetched_at":100} ]} ))
            .execute(&pool)
            .await?;
        sqlx::query("INSERT INTO user_watch_progress(user_id,media_uuid,media_type,position,duration,last_watched,updated_at) VALUES($1,$2,3,10,100,$3,$3)").bind(if n == 0 { user } else { other }).bind(ep).bind(if n == 0 { 100_i64 } else { 900 }).execute(&pool).await?;
        series_ids.push(MediaID::Series(ferrex_model::SeriesID(series)));
    }
    let repo = PostgresCollectionRepository::new(pool.clone());
    let corpus = PostgresContentAccessRepository::new(pool.clone())
        .resolve_corpus(user)
        .await?;
    for sort in [
        SortBy::FileSize,
        SortBy::LastWatched,
        SortBy::Popularity,
        SortBy::Resolution,
        SortBy::ReleaseDate,
        SortBy::Title,
    ] {
        for order in [SortOrder::Ascending, SortOrder::Descending] {
            let mut f = filters(sort);
            f.media_type = Some(MediaTypeFilter::Series);
            f.order = Some(order);
            let canonical =
                filter_indices_query(&f, lib, MediaTypeFilter::Series)?;
            let expected = PostgresQueryRepository::new(pool.clone())
                .query_expression_authorized(&canonical, &corpus)
                .await?
                .into_iter()
                .map(|v| v.id)
                .collect::<Vec<_>>();
            let p = preview(&repo, user, expression_input(lib, f)).await?;
            assert_eq!(p.sample, expected);
            if sort == SortBy::LastWatched {
                assert_eq!(p.sample[0], series_ids[0]);
            }
            if sort == SortBy::Popularity {
                assert_eq!(p.sample[0], series_ids[1]);
            }
        }
    }
    let mut f = filters(SortBy::Title);
    f.media_type = Some(MediaTypeFilter::Series);
    f.resolution_range = Some(ScalarRange::new(961, 1344));
    f.watch_status =
        Some(ferrex_core::domain::watch::WatchStatusFilter::InProgress);
    f.year_range = Some(ScalarRange::new(1980, 1989));
    assert_eq!(
        preview(&repo, user, expression_input(lib, f)).await?.sample,
        vec![series_ids[0]]
    );
    let query = CollectionBrowseQuery {
        filters: MediaFilters {
            library_ids: vec![lib.0],
            media_type: Some(MediaTypeFilter::Series),
            ..Default::default()
        },
        search: None,
        sort: SortCriteria::default(),
        expression: Some(QueryExpression::Not {
            expression: Box::new(QueryExpression::Predicate {
                predicate: QueryPredicate::Contains {
                    field: QueryField::Description,
                    text: "absent".into(),
                },
            }),
        }),
    };
    let p = preview(
        &repo,
        user,
        BrowseCollectionInput::Expression {
            query: query.clone(),
        },
    )
    .await?;
    assert_eq!(p.observation.member_count, 0);
    let mut fuzzy = query;
    fuzzy.search = Some(SearchQuery {
        text: "Alpa".into(),
        fields: vec![SearchField::Title],
        fuzzy: true,
    });
    assert!(
        preview(
            &repo,
            user,
            BrowseCollectionInput::Expression { query: fuzzy }
        )
        .await
        .unwrap_err()
        .to_string()
        .contains("fuzzy")
    );
    // Canonical global completion and ordinary In Progress coexist. The other
    // account's beta completion must not affect this account's predicates.
    sqlx::query("INSERT INTO user_global_watch_state(owner_id,canonical_media_key,is_watched,completion_count,last_completed_at) VALUES($1,'v1:tmdb:episode:9900:1:1',true,3,1000),($2,'v1:tmdb:episode:9901:1:1',true,9,9000)").bind(user).bind(other).execute(&pool).await?;
    let mut completed_filters = filters(SortBy::Title);
    completed_filters.media_type = Some(MediaTypeFilter::Series);
    completed_filters.watch_status =
        Some(ferrex_core::domain::watch::WatchStatusFilter::Completed);
    let completed_input = || expression_input(lib, completed_filters.clone());
    assert!(
        preview(&repo, user, completed_input())
            .await?
            .sample
            .is_empty()
    );
    sqlx::query("UPDATE catalog_index_watch_sequence SET global_watch_ready=true,sequence=sequence+1 WHERE account_id=$1").bind(user).execute(&pool).await?;
    assert_eq!(
        preview(&repo, user, completed_input()).await?.sample,
        vec![series_ids[0]]
    );
    let metadata = PostgresQueryRepository::new(pool.clone())
        .query_metadata_for_ids(&corpus, &series_ids)
        .await?;
    let alpha = &metadata
        .iter()
        .find(|(id, _)| *id == series_ids[0])
        .unwrap()
        .1;
    assert_eq!(
        alpha.fields[&QueryField::WatchStatus].values,
        vec![
            QueryValue::Text("in_progress".into()),
            QueryValue::Text("completed".into())
        ]
    );
    let beta = &metadata
        .iter()
        .find(|(id, _)| *id == series_ids[1])
        .unwrap()
        .1;
    assert_eq!(
        beta.fields[&QueryField::WatchStatus].values,
        vec![QueryValue::Text("unwatched".into())]
    );
    let expressive = CollectionBrowseQuery {
        filters: MediaFilters {
            library_ids: vec![lib.0],
            media_type: Some(MediaTypeFilter::Series),
            ..Default::default()
        },
        expression: Some(QueryExpression::All {
            expressions: vec![QueryExpression::Predicate {
                predicate: QueryPredicate::Equal {
                    field: QueryField::WatchStatus,
                    value: QueryValue::Text("completed".into()),
                },
            }],
        }),
        search: None,
        sort: SortCriteria {
            primary: SortBy::LastWatched,
            order: SortOrder::Descending,
            secondary: None,
        },
    };
    let expressive_page = preview(
        &repo,
        user,
        BrowseCollectionInput::Expression { query: expressive },
    )
    .await?;
    assert_eq!(expressive_page.sample, vec![series_ids[0]]);
    // Global reads did not manufacture another account's ordinary activity.
    assert_eq!(
        sqlx::query_scalar::<_, i64>(
            "SELECT count(*) FROM user_watch_progress WHERE user_id=$1"
        )
        .bind(user)
        .fetch_one(&pool)
        .await?,
        1
    );
    Ok(())
}

#[sqlx::test(
    migrator = "ferrex_core::MIGRATOR",
    fixtures(path = "../fixtures", scripts("test_libraries"))
)]
async fn injected_candidate_bound_rejects_without_returning_a_partial_page(
    pool: PgPool,
) -> Result<()> {
    let user = owner(&pool).await?;
    for n in 0..3 {
        movie(&pool, n).await?;
    }
    let corpus = PostgresContentAccessRepository::new(pool.clone())
        .resolve_corpus(user)
        .await?;
    let query = filter_indices_query(
        &filters(SortBy::Title),
        library(),
        MediaTypeFilter::Movie,
    )?;
    let mut tx = pool.begin().await?;
    let error = ferrex_core::database::repositories::query_expression::connection::evaluate_with_test_bound_on(&mut tx, &query, &corpus, 2).await.unwrap_err();
    assert!(
        error
            .to_string()
            .contains("exceeds 2 authorized candidates"),
        "{error}"
    );
    tx.rollback().await?;
    assert_eq!(
        sqlx::query_scalar::<_, i64>(
            "SELECT count(*) FROM collection_authoring_operations"
        )
        .fetch_one(&pool)
        .await?,
        0
    );
    Ok(())
}

#[sqlx::test(
    migrator = "ferrex_core::MIGRATOR",
    fixtures(path = "../fixtures", scripts("test_libraries"))
)]
async fn receipt_recovery_survives_unrelated_corpus_drift_without_replaying_writes(
    pool: PgPool,
) -> Result<()> {
    let user = owner(&pool).await?;
    movie(&pool, 0).await?;
    let repo = PostgresCollectionRepository::new(pool.clone());
    let p = preview(&repo, user, input(filters(SortBy::Title))).await?;
    let request = create(input(filters(SortBy::Title)), &p);
    let original = repo.create_browse_collection(user, request.clone()).await?;
    sqlx::query("INSERT INTO libraries(id,name,library_type,paths) VALUES($1,'Unrelated','movies',ARRAY['/unrelated'])").bind(Uuid::now_v7()).execute(&pool).await?;
    let access = PostgresContentAccessRepository::new(pool.clone());
    let current = access.resolve_corpus(user).await?;
    assert_ne!(
        current.corpus_revision(),
        p.observation.authority.corpus_revision
    );
    assert_eq!(
        current.policy_revision(),
        p.observation.authority.policy_revision
    );
    let recovered = repo
        .collection_authoring_operation(user, request.operation_id)
        .await?;
    assert!(recovered.available && recovered.replayed);
    assert_eq!(recovered.result_revision, original.result_revision);
    assert_eq!(recovered.membership_hash, original.membership_hash);
    let replay = repo.create_browse_collection(user, request.clone()).await?;
    assert_eq!(replay.collection_id, original.collection_id);
    assert_eq!(
        repo.collection_authoring_state(user, original.collection_id)
            .await?
            .definition_revision,
        original.result_revision
    );
    sqlx::query("DELETE FROM collection_definitions WHERE id=$1")
        .bind(original.collection_id.0)
        .execute(&pool)
        .await?;
    assert!(
        !repo
            .create_browse_collection(user, request.clone())
            .await?
            .available
    );
    assert_eq!(
        sqlx::query_scalar::<_, i64>(
            "SELECT count(*) FROM collection_browse_queries"
        )
        .fetch_one(&pool)
        .await?,
        0
    );
    let outsider = owner(&pool).await?;
    assert!(
        repo.collection_authoring_operation(outsider, request.operation_id)
            .await
            .is_err()
    );
    access.update_policy(user, user, ferrex_core::api::types::content_access::UpdateContentAccessRequest { expected_revision: current.policy_revision(), all_libraries: false, library_ids: vec![] }).await?;
    assert!(
        repo.collection_authoring_operation(user, request.operation_id)
            .await
            .is_err()
    );
    Ok(())
}

fn resolve_create(
    request: &CreateBrowseCollectionRequest,
) -> ResolveCollectionAuthoringOperationRequest {
    ResolveCollectionAuthoringOperationRequest {
        schema_version: 1,
        expected_server_id: request.expected_observation.authority.server_id,
        operation: OriginalCollectionAuthoringOperation::CreateBrowse {
            request_json: serde_json::to_string(request).unwrap(),
        },
    }
}
fn committed(
    outcome: CollectionAuthoringOperationResult,
) -> CollectionAuthoringReceipt {
    match outcome.outcome {
        CollectionAuthoringOperationOutcome::Committed { receipt } => receipt,
        other => panic!("expected committed, got {other:?}"),
    }
}
fn rejected(
    outcome: CollectionAuthoringOperationResult,
) -> CollectionAuthoringRejection {
    match outcome.outcome {
        CollectionAuthoringOperationOutcome::Rejected { rejection } => {
            rejection
        }
        other => panic!("expected rejected, got {other:?}"),
    }
}
async fn wait_authoring_waiters(pool: &PgPool, count: i64) -> Result<()> {
    for _ in 0..150 {
        let waiting: i64 = sqlx::query_scalar("SELECT count(*) FROM pg_stat_activity WHERE datname=current_database() AND wait_event='advisory'").fetch_one(pool).await?;
        if waiting >= count {
            return Ok(());
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    anyhow::bail!("authoring requests did not reach the advisory-lock barrier")
}
async fn resolution_race(pool: PgPool, existing: bool) -> Result<()> {
    let user = owner(&pool).await?;
    movie(&pool, 0).await?;
    let repo = PostgresCollectionRepository::new(pool.clone());
    let spec = input(filters(SortBy::Title));
    let p = preview(&repo, user, spec.clone()).await?;
    let save = create(spec, &p);
    if existing {
        sqlx::query(
            "INSERT INTO collection_authoring_owner_fences VALUES($1,$2)",
        )
        .bind(user)
        .bind(Uuid::now_v7())
        .execute(&pool)
        .await?;
    }
    // Sequence changes survive aborted transactions, proving real restart rather
    // than merely two eventual responses or accidental scheduler serialization.
    sqlx::raw_sql("CREATE SEQUENCE fence_attempts; CREATE FUNCTION count_fence_attempt() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN PERFORM nextval('fence_attempts'); RETURN NEW; END $$; CREATE TRIGGER count_fence_attempt BEFORE INSERT ON collection_authoring_owner_fences FOR EACH ROW EXECUTE FUNCTION count_fence_attempt();").execute(&pool).await?;
    let mut barrier = pool.begin().await?;
    let key = i64::from_be_bytes(user.as_bytes()[..8].try_into().unwrap());
    sqlx::query("SELECT pg_advisory_xact_lock($1)")
        .bind(key)
        .execute(&mut *barrier)
        .await?;
    if existing {
        sqlx::query("UPDATE collection_authoring_owner_fences SET fence=$2 WHERE owner_id=$1")
            .bind(user)
            .bind(Uuid::now_v7())
            .execute(&mut *barrier)
            .await?;
    }
    let a_pool = pool.clone();
    let a_save = save.clone();
    let original = tokio::spawn(async move {
        PostgresCollectionRepository::new(a_pool)
            .create_browse_collection(user, a_save)
            .await
    });
    wait_authoring_waiters(&pool, 1).await?;
    let b_pool = pool.clone();
    let b_save = save.clone();
    let resolve = tokio::spawn(async move {
        PostgresCollectionRepository::new(b_pool)
            .resolve_collection_authoring_operation(
                user,
                b_save.operation_id,
                resolve_create(&b_save),
            )
            .await
    });
    wait_authoring_waiters(&pool, 2).await?;
    assert!(matches!(
        repo.collection_authoring_outcome(user, save.operation_id)
            .await?
            .outcome,
        CollectionAuthoringOperationOutcome::Unresolved { .. }
    ));
    assert!(
        repo.collection_authoring_operation(user, save.operation_id)
            .await
            .is_err()
    );
    barrier.commit().await?;
    let a = original.await??;
    let b = committed(resolve.await??);
    assert_eq!(a.collection_id, b.collection_id);
    assert_eq!(a.payload_hash, b.payload_hash);
    let attempts: i64 =
        sqlx::query_scalar("SELECT last_value FROM fence_attempts")
            .fetch_one(&pool)
            .await?;
    assert!(
        attempts >= if existing { 4 } else { 3 },
        "no empirical RR retry: {attempts}"
    );
    let definitions: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM collection_definitions WHERE owner_user_id=$1",
    )
    .bind(user)
    .fetch_one(&pool)
    .await?;
    assert_eq!(definitions, 1);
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
#[sqlx::test(
    migrator = "ferrex_core::MIGRATOR",
    fixtures(path = "../fixtures", scripts("test_libraries"))
)]
async fn resolution_first_fence_insert_restarts_original_and_resolve(
    pool: PgPool,
) -> Result<()> {
    resolution_race(pool, false).await
}
#[sqlx::test(
    migrator = "ferrex_core::MIGRATOR",
    fixtures(path = "../fixtures", scripts("test_libraries"))
)]
async fn resolution_existing_fence_refreshes_waiter_snapshots(
    pool: PgPool,
) -> Result<()> {
    resolution_race(pool, true).await
}

#[sqlx::test(
    migrator = "ferrex_core::MIGRATOR",
    fixtures(path = "../fixtures", scripts("test_libraries"))
)]
async fn resolution_rejection_fences_delayed_original_after_source_returns(
    pool: PgPool,
) -> Result<()> {
    let user = owner(&pool).await?;
    let id = movie(&pool, 0).await?;
    let repo = PostgresCollectionRepository::new(pool.clone());
    let mut f = filters(SortBy::Title);
    f.search = Some("Alpha".into());
    let spec = input(f);
    let p = preview(&repo, user, spec.clone()).await?;
    let save = create(spec, &p);
    resolution_title(&pool, id, "Beta").await?;
    // Ordinary stale retries do not create terminal records.
    assert!(
        repo.create_browse_collection(user, save.clone())
            .await
            .is_err()
    );
    assert_eq!(
        sqlx::query_scalar::<_, i64>(
            "SELECT count(*) FROM collection_authoring_rejections"
        )
        .fetch_one(&pool)
        .await?,
        0
    );
    let mut barrier = pool.begin().await?;
    sqlx::query("SELECT pg_advisory_xact_lock($1)")
        .bind(i64::from_be_bytes(user.as_bytes()[..8].try_into().unwrap()))
        .execute(&mut *barrier)
        .await?;
    let b_pool = pool.clone();
    let b_save = save.clone();
    let resolving = tokio::spawn(async move {
        PostgresCollectionRepository::new(b_pool)
            .resolve_collection_authoring_operation(
                user,
                b_save.operation_id,
                resolve_create(&b_save),
            )
            .await
    });
    wait_authoring_waiters(&pool, 1).await?;
    let a_pool = pool.clone();
    let a_save = save.clone();
    let delayed = tokio::spawn(async move {
        PostgresCollectionRepository::new(a_pool)
            .create_browse_collection(user, a_save)
            .await
    });
    wait_authoring_waiters(&pool, 2).await?;
    barrier.commit().await?;
    // Simulate losing the terminal acknowledgement; recover through a fresh repository.
    let _ = resolving.await??;
    let closed = rejected(
        PostgresCollectionRepository::new(pool.clone())
            .collection_authoring_outcome(user, save.operation_id)
            .await?,
    );
    assert_eq!(
        closed.reason,
        CollectionAuthoringRejectionReason::QuerySourceChanged
    );
    assert!(
        delayed
            .await?
            .unwrap_err()
            .to_string()
            .contains("collection_operation_rejected")
    );
    resolution_title(&pool, id, "Alpha 0").await?;
    assert_eq!(
        preview(&repo, user, save.input.clone()).await?.observation,
        save.expected_observation
    );
    assert!(
        repo.create_browse_collection(user, save.clone())
            .await
            .unwrap_err()
            .to_string()
            .contains("collection_operation_rejected")
    );
    assert_eq!(
        rejected(
            repo.collection_authoring_outcome(user, save.operation_id)
                .await?
        )
        .payload_hash,
        closed.payload_hash
    );
    assert_eq!(
        rejected(
            repo.resolve_collection_authoring_operation(
                user,
                save.operation_id,
                resolve_create(&save)
            )
            .await?
        )
        .reason,
        closed.reason
    );
    assert_eq!(
        sqlx::query_scalar::<_, i64>(
            "SELECT count(*) FROM collection_definitions WHERE owner_user_id=$1"
        )
        .bind(user)
        .fetch_one(&pool)
        .await?,
        0
    );
    let mut altered = save.clone();
    altered.title = "different".into();
    assert!(
        repo.create_browse_collection(user, altered.clone())
            .await
            .unwrap_err()
            .to_string()
            .contains("collection_operation_payload_changed")
    );
    assert!(
        repo.resolve_collection_authoring_operation(
            user,
            altered.operation_id,
            resolve_create(&altered)
        )
        .await
        .unwrap_err()
        .to_string()
        .contains("collection_operation_payload_changed")
    );
    let foreign = owner(&pool).await?;
    assert!(matches!(
        repo.collection_authoring_outcome(foreign, save.operation_id)
            .await?
            .outcome,
        CollectionAuthoringOperationOutcome::Unresolved { .. }
    ));
    let access = PostgresContentAccessRepository::new(pool.clone());
    let current = access.resolve_corpus(user).await?;
    access
        .update_policy(
            user,
            user,
            ferrex_core::api::types::content_access::UpdateContentAccessRequest {
                expected_revision: current.policy_revision(),
                all_libraries: true,
                library_ids: vec![],
            },
        )
        .await?;
    assert!(
        repo.collection_authoring_outcome(user, save.operation_id)
            .await
            .unwrap_err()
            .to_string()
            .contains("collection_authority_changed")
    );
    assert_eq!(
        sqlx::query_scalar::<_, i64>(
            "SELECT count(*) FROM collection_authoring_rejections"
        )
        .fetch_one(&pool)
        .await?,
        1
    );
    Ok(())
}

#[sqlx::test(
    migrator = "ferrex_core::MIGRATOR",
    fixtures(path = "../fixtures", scripts("test_libraries"))
)]
async fn resolution_lost_ack_deleted_receipt_and_nonterminal_boundaries(
    pool: PgPool,
) -> Result<()> {
    let user = owner(&pool).await?;
    movie(&pool, 0).await?;
    let repo = PostgresCollectionRepository::new(pool.clone());
    let spec = input(filters(SortBy::Title));
    let p = preview(&repo, user, spec.clone()).await?;
    let save = create(spec, &p);
    // Discard the returned acknowledgement, then recover solely by operation ID.
    let _ = repo
        .resolve_collection_authoring_operation(
            user,
            save.operation_id,
            resolve_create(&save),
        )
        .await?;
    let receipt = committed(
        repo.collection_authoring_outcome(user, save.operation_id)
            .await?,
    );
    assert_eq!(
        repo.create_browse_collection(user, save.clone())
            .await?
            .collection_id,
        receipt.collection_id
    );
    sqlx::query("DELETE FROM collection_definitions WHERE id=$1")
        .bind(receipt.collection_id.0)
        .execute(&pool)
        .await?;
    assert!(
        !committed(
            repo.resolve_collection_authoring_operation(
                user,
                save.operation_id,
                resolve_create(&save)
            )
            .await?
        )
        .available
    );
    assert!(
        !repo
            .collection_authoring_operation(user, save.operation_id)
            .await?
            .available
    );
    let foreign = owner(&pool).await?;
    assert!(matches!(
        repo.collection_authoring_outcome(foreign, save.operation_id)
            .await?
            .outcome,
        CollectionAuthoringOperationOutcome::Unresolved { .. }
    ));
    let mut fresh = save.clone();
    fresh.operation_id = Uuid::now_v7();
    let mut wrong_server = resolve_create(&fresh);
    wrong_server.expected_server_id = Uuid::now_v7();
    assert!(
        repo.resolve_collection_authoring_operation(
            user,
            fresh.operation_id,
            wrong_server
        )
        .await
        .is_err()
    );
    assert!(
        repo.resolve_collection_authoring_operation(
            user,
            Uuid::now_v7(),
            resolve_create(&fresh)
        )
        .await
        .is_err()
    );
    let mut unsupported = resolve_create(&fresh);
    unsupported.schema_version = 99;
    assert!(
        repo.resolve_collection_authoring_operation(
            user,
            fresh.operation_id,
            unsupported
        )
        .await
        .is_err()
    );
    let mut malformed = resolve_create(&fresh);
    malformed.operation = OriginalCollectionAuthoringOperation::CreateBrowse {
        request_json: "{\"extra\":true}".into(),
    };
    assert!(
        repo.resolve_collection_authoring_operation(
            user,
            fresh.operation_id,
            malformed
        )
        .await
        .is_err()
    );
    // Inaccessible retained library with otherwise matching current authority
    // must fail scope preflight, not become a source/revision rejection.
    let mut outside = fresh.clone();
    outside.input = BrowseCollectionInput::LibraryControls {
        library_id: LibraryId(Uuid::now_v7()),
        filters: filters(SortBy::Title),
    };
    assert!(
        repo.resolve_collection_authoring_operation(
            user,
            outside.operation_id,
            resolve_create(&outside)
        )
        .await
        .is_err()
    );
    let access = PostgresContentAccessRepository::new(pool.clone());
    let current = access.resolve_corpus(user).await?;
    access
        .update_policy(
            user,
            user,
            ferrex_core::api::types::content_access::UpdateContentAccessRequest {
                expected_revision: current.policy_revision(),
                all_libraries: false,
                library_ids: vec![],
            },
        )
        .await?;
    assert!(
        repo.resolve_collection_authoring_operation(
            user,
            fresh.operation_id,
            resolve_create(&fresh)
        )
        .await
        .unwrap_err()
        .to_string()
        .contains("collection_authority_changed")
    );
    assert!(
        repo.collection_authoring_outcome(user, save.operation_id)
            .await
            .unwrap_err()
            .to_string()
            .contains("collection_authority_changed")
    );
    assert_eq!(
        sqlx::query_scalar::<_, i64>(
            "SELECT count(*) FROM collection_authoring_rejections"
        )
        .fetch_one(&pool)
        .await?,
        0
    );
    assert_eq!(
        sqlx::query_scalar::<_, i64>(
            "SELECT count(*) FROM collection_definitions WHERE owner_user_id=$1"
        )
        .bind(user)
        .fetch_one(&pool)
        .await?,
        0
    );
    Ok(())
}

#[sqlx::test(
    migrator = "ferrex_core::MIGRATOR",
    fixtures(path = "../fixtures", scripts("test_libraries"))
)]
async fn resolution_late_failure_rolls_back_success_and_rejection(
    pool: PgPool,
) -> Result<()> {
    let user = owner(&pool).await?;
    let id = movie(&pool, 0).await?;
    let repo = PostgresCollectionRepository::new(pool.clone());
    let mut f = filters(SortBy::Title);
    f.search = Some("Alpha".into());
    let spec = input(f);
    let p = preview(&repo, user, spec.clone()).await?;
    let save = create(spec, &p);
    sqlx::raw_sql("CREATE FUNCTION fail_resolution_outcome() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN RAISE EXCEPTION 'fixture final outcome failure'; END $$; CREATE TRIGGER fail_success BEFORE INSERT ON collection_authoring_operations FOR EACH ROW EXECUTE FUNCTION fail_resolution_outcome(); CREATE TRIGGER fail_rejection BEFORE INSERT ON collection_authoring_rejections FOR EACH ROW EXECUTE FUNCTION fail_resolution_outcome();").execute(&pool).await?;
    assert!(
        repo.resolve_collection_authoring_operation(
            user,
            save.operation_id,
            resolve_create(&save)
        )
        .await
        .is_err()
    );
    assert_eq!(
        sqlx::query_scalar::<_, i64>(
            "SELECT count(*) FROM collection_definitions WHERE owner_user_id=$1"
        )
        .bind(user)
        .fetch_one(&pool)
        .await?,
        0
    );
    resolution_title(&pool, id, "Beta").await?;
    assert!(
        repo.resolve_collection_authoring_operation(
            user,
            save.operation_id,
            resolve_create(&save)
        )
        .await
        .is_err()
    );
    assert!(matches!(
        repo.collection_authoring_outcome(user, save.operation_id)
            .await?
            .outcome,
        CollectionAuthoringOperationOutcome::Unresolved { .. }
    ));
    assert_eq!(
        sqlx::query_scalar::<_, i64>(
            "SELECT count(*) FROM collection_authoring_owner_fences WHERE owner_id=$1"
        )
        .bind(user)
        .fetch_one(&pool)
        .await?,
        0
    );
    sqlx::raw_sql("DROP TRIGGER fail_success ON collection_authoring_operations; DROP TRIGGER fail_rejection ON collection_authoring_rejections;").execute(&pool).await?;
    resolution_title(&pool, id, "Alpha 0").await?;
    repo.create_browse_collection(user, save).await?;
    Ok(())
}

async fn resolution_title(
    pool: &PgPool,
    id: MediaID,
    title: &str,
) -> Result<()> {
    sqlx::query("UPDATE movie_references SET title=$2 WHERE id=$1")
        .bind(id.as_uuid())
        .bind(title)
        .execute(pool)
        .await?;
    sqlx::query("UPDATE media_metadata_snapshots SET payload=jsonb_set(payload,'{title}',to_jsonb($2::text)) WHERE media_id=$1").bind(id.as_uuid()).bind(title).execute(pool).await?;
    Ok(())
}

#[sqlx::test(
    migrator = "ferrex_core::MIGRATOR",
    fixtures(path = "../fixtures", scripts("test_libraries"))
)]
async fn resolution_browse_update_revision_rejection_preserves_definition(
    pool: PgPool,
) -> Result<()> {
    let user = owner(&pool).await?;
    movie(&pool, 0).await?;
    let repo = PostgresCollectionRepository::new(pool.clone());
    let spec = input(filters(SortBy::Title));
    let p = preview(&repo, user, spec.clone()).await?;
    let receipt = repo
        .create_browse_collection(user, create(spec.clone(), &p))
        .await?;
    let update = UpdateBrowseCollectionRequest {
        schema_version: 1,
        operation_id: Uuid::now_v7(),
        expected_revision: receipt.result_revision,
        title: "Updated".into(),
        input: spec,
        expected_observation: p.observation.clone(),
    };
    let wrap = |r: &UpdateBrowseCollectionRequest| {
        ResolveCollectionAuthoringOperationRequest {
            schema_version: 1,
            expected_server_id: r.expected_observation.authority.server_id,
            operation: OriginalCollectionAuthoringOperation::UpdateBrowse {
                collection_id: receipt.collection_id,
                request_json: serde_json::to_string(r).unwrap(),
            },
        }
    };
    assert_eq!(
        committed(
            repo.resolve_collection_authoring_operation(
                user,
                update.operation_id,
                wrap(&update)
            )
            .await?
        )
        .result_revision,
        2
    );
    assert!(
        repo.update_browse_collection(
            user,
            receipt.collection_id,
            update.clone()
        )
        .await?
        .replayed
    );
    let mut stale = update.clone();
    stale.operation_id = Uuid::now_v7();
    stale.title = "Must not save".into();
    assert_eq!(
        rejected(
            repo.resolve_collection_authoring_operation(
                user,
                stale.operation_id,
                wrap(&stale)
            )
            .await?
        )
        .reason,
        CollectionAuthoringRejectionReason::RevisionChanged
    );
    assert!(
        repo.update_browse_collection(
            user,
            receipt.collection_id,
            stale.clone()
        )
        .await
        .unwrap_err()
        .to_string()
        .contains("collection_operation_rejected")
    );
    // Cross-action reuse of an operation cannot bypass its payload binding.
    let mut create_again = create(update.input.clone(), &p);
    create_again.operation_id = stale.operation_id;
    assert!(
        repo.create_browse_collection(user, create_again)
            .await
            .unwrap_err()
            .to_string()
            .contains("collection_operation_payload_changed")
    );
    let state = repo
        .collection_authoring_state(user, receipt.collection_id)
        .await?;
    assert_eq!(state.definition_revision, 2);
    assert_eq!(state.title, "Updated");
    Ok(())
}

#[sqlx::test(
    migrator = "ferrex_core::MIGRATOR",
    fixtures(path = "../fixtures", scripts("test_libraries"))
)]
async fn resolution_retry_exhaustion_and_timeout_are_nonterminal(
    pool: PgPool,
) -> Result<()> {
    let user = owner(&pool).await?;
    movie(&pool, 0).await?;
    let repo = PostgresCollectionRepository::new(pool.clone());
    let spec = input(filters(SortBy::Title));
    let p = preview(&repo, user, spec.clone()).await?;
    let save = create(spec, &p);
    sqlx::raw_sql("CREATE SEQUENCE forced_resolution_retries; CREATE FUNCTION force_resolution_retry() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN PERFORM nextval('forced_resolution_retries'); RAISE EXCEPTION 'fixture serialization conflict' USING ERRCODE='40001'; END $$; CREATE TRIGGER force_resolution_retry BEFORE INSERT ON collection_authoring_owner_fences FOR EACH ROW EXECUTE FUNCTION force_resolution_retry();").execute(&pool).await?;
    assert!(
        repo.resolve_collection_authoring_operation(
            user,
            save.operation_id,
            resolve_create(&save)
        )
        .await
        .unwrap_err()
        .to_string()
        .contains("collection_authoring_changed")
    );
    assert_eq!(
        sqlx::query_scalar::<_, i64>(
            "SELECT last_value FROM forced_resolution_retries"
        )
        .fetch_one(&pool)
        .await?,
        3
    );
    assert!(matches!(
        repo.collection_authoring_outcome(user, save.operation_id)
            .await?
            .outcome,
        CollectionAuthoringOperationOutcome::Unresolved { .. }
    ));
    sqlx::raw_sql("DROP TRIGGER force_resolution_retry ON collection_authoring_owner_fences")
        .execute(&pool)
        .await?;
    let mut barrier = pool.begin().await?;
    sqlx::query("SELECT pg_advisory_xact_lock($1)")
        .bind(i64::from_be_bytes(user.as_bytes()[..8].try_into().unwrap()))
        .execute(&mut *barrier)
        .await?;
    assert!(
        repo.resolve_collection_authoring_operation(
            user,
            save.operation_id,
            resolve_create(&save)
        )
        .await
        .unwrap_err()
        .to_string()
        .contains("collection_authoring_timeout")
    );
    barrier.commit().await?;
    assert!(matches!(
        repo.collection_authoring_outcome(user, save.operation_id)
            .await?
            .outcome,
        CollectionAuthoringOperationOutcome::Unresolved { .. }
    ));
    assert_eq!(
        sqlx::query_scalar::<_, i64>(
            "SELECT count(*) FROM collection_authoring_rejections"
        )
        .fetch_one(&pool)
        .await?,
        0
    );
    repo.create_browse_collection(user, save).await?;
    Ok(())
}

async fn publish_fixture_catalog(pool: &PgPool) -> Result<()> {
    use ferrex_core::database::catalog_projection::{publish, stage_next};
    loop {
        let staged = {
            let mut conn = pool.acquire().await?;
            stage_next(&mut conn)
                .await
                .map_err(|e| anyhow::anyhow!("projection fixture: {:?}", e))?
        };
        let Some(staged) = staged else { break };
        publish(pool, staged).await?;
    }
    Ok(())
}
#[sqlx::test(
    migrator = "ferrex_core::MIGRATOR",
    fixtures(path = "../fixtures", scripts("test_libraries"))
)]
async fn scalar_library_controls_match_indexed_browse_and_fence_atomic_save(
    pool: PgPool,
) -> Result<()> {
    use ferrex_core::{
        api::types::{ApiResponse, catalog_indices::*},
        database::{
            repositories::indices::PostgresIndicesRepository,
            repository_ports::indices::IndicesRepository,
        },
    };
    let user = owner(&pool).await?;
    for n in 0..35 {
        movie(&pool, n).await?;
    }
    let repo = PostgresCollectionRepository::new(pool.clone());
    let controls = |f| BrowseCollectionInput::LibraryControls {
        library_id: library(),
        filters: f,
    };
    // Missing projection reports preparation, never a rich extraction fallback.
    let unavailable = preview(&repo, user, controls(filters(SortBy::Title)))
        .await
        .unwrap_err();
    assert!(unavailable.to_string().contains("catalog_index_preparing"));
    publish_fixture_catalog(&pool).await?;
    let corpus = PostgresContentAccessRepository::new(pool.clone())
        .resolve_corpus(user)
        .await?;
    let indices = PostgresIndicesRepository::new(pool.clone());
    let mut specs = Vec::new();
    for sort in [
        SortBy::Title,
        SortBy::DateAdded,
        SortBy::CreatedAt,
        SortBy::ReleaseDate,
        SortBy::Rating,
        SortBy::Runtime,
        SortBy::Resolution,
        SortBy::FileSize,
        SortBy::LastWatched,
        SortBy::Popularity,
        SortBy::Bitrate,
        SortBy::ContentRating,
    ] {
        for order in [SortOrder::Ascending, SortOrder::Descending] {
            let mut f = filters(sort);
            f.order = Some(order);
            specs.push(f);
        }
    }
    for watch in [
        ferrex_core::domain::watch::WatchStatusFilter::Unwatched,
        ferrex_core::domain::watch::WatchStatusFilter::InProgress,
        ferrex_core::domain::watch::WatchStatusFilter::Completed,
    ] {
        let mut f = filters(SortBy::Title);
        f.watch_status = Some(watch);
        specs.push(f);
    }
    let mut ranges = filters(SortBy::Title);
    ranges.year_range = Some(ScalarRange::new(1980, 1989));
    ranges.rating_range = Some(ScalarRange::new(70, 100));
    ranges.resolution_range = Some(ScalarRange::new(961, 1344));
    specs.push(ranges);
    let mut filtered = filters(SortBy::Title);
    filtered.genres = vec![" Drama ".into(), "drama".into()];
    filtered.search = Some(" moon ".into());
    specs.push(filtered);
    for f in specs {
        let bytes = indices
            .prepare_all_indices_authorized(
                &corpus,
                AllLibraryIndicesRequest {
                    schema_version: 1,
                    request_id: Uuid::now_v7(),
                    library_id: Some(library()),
                    filters: f.clone(),
                    expected: None,
                },
            )
            .await?;
        let browse: ApiResponse<AllLibraryIndicesResponse> =
            serde_json::from_slice(&bytes)?;
        let browse = browse.data.unwrap();
        let p = preview(&repo, user, controls(f.clone())).await?;
        assert!(p.normalized_query.expression.is_none());
        assert_eq!(
            serde_json::to_value(&p.normalized_query)?,
            serde_json::to_value(&browse.normalized_query)?
        );
        assert_eq!(p.observation, browse.observation.unwrap());
        assert_eq!(
            p.sample,
            browse
                .items
                .iter()
                .take(24)
                .map(|v| v.media_id)
                .collect::<Vec<_>>()
        );
        let receipt = repo
            .create_browse_collection(user, create(controls(f), &p))
            .await?;
        let saved = repo
            .authorized(&corpus)?
            .list_collection_items(
                receipt.collection_id,
                ListCollectionItemsRequest::default(),
                CollectionReadMode::Normal,
            )
            .await?;
        assert_eq!(
            saved
                .items
                .into_iter()
                .map(|v| v.media_id)
                .collect::<Vec<_>>(),
            browse
                .items
                .into_iter()
                .map(|v| v.media_id)
                .collect::<Vec<_>>()
        );
    }
    let p = preview(&repo, user, controls(filters(SortBy::Title))).await?;
    let before: i64 =
        sqlx::query_scalar("SELECT count(*) FROM collection_definitions")
            .fetch_one(&pool)
            .await?;
    movie(&pool, 99).await?;
    publish_fixture_catalog(&pool).await?;
    assert!(
        repo.create_browse_collection(
            user,
            create(controls(filters(SortBy::Title)), &p)
        )
        .await
        .unwrap_err()
        .to_string()
        .contains("collection_query_source_changed")
    );
    assert_eq!(
        before,
        sqlx::query_scalar::<_, i64>(
            "SELECT count(*) FROM collection_definitions"
        )
        .fetch_one(&pool)
        .await?
    );
    let unauthorized = BrowseCollectionInput::LibraryControls {
        library_id: LibraryId(Uuid::now_v7()),
        filters: filters(SortBy::Title),
    };
    assert!(preview(&repo, user, unauthorized).await.is_err());
    Ok(())
}
