//! The native clients' index read, end to end: ferrex-client-core builds each
//! request and checks each answer (`CatalogIndex::decode_answer`) against the
//! real handlers and database. client-core restates the server's `normalize`
//! and the observation's hashes; this turns those restatements into checks.
//! The test gate leaves ferrex-server out, and this needs PostgreSQL, so it
//! runs by hand: `cargo test -p ferrex-server --test client_core_index_routes`.
use anyhow::Result;
use axum::{Router, body::Bytes, http::header};
use axum_test::TestServer;
use ferrex_client_core::{
    ResponseError,
    catalog_index::{
        CatalogIndex, CatalogIndexAnswerError, CatalogIndexCapabilities,
        CatalogIndexQuery, CatalogIndexRequest, CatalogIndexScope,
        CatalogMediaKind, CatalogRange, CatalogSort, CatalogSortOrder,
        CatalogWatchStatus,
    },
};
use ferrex_core::api::{
    routes::v1, types::content_access::UpdateContentAccessRequest,
};
use ferrex_model::LibraryId;
use ferrex_server::infra::startup::NoopStartupHooks;
use sqlx::PgPool;
use std::net::SocketAddr;
use uuid::Uuid;
#[path = "fixtures/catalog.rs"]
mod catalog_fixture;
mod common;

/// One answer as a host hands it to the decoder.
struct Answer {
    status: u16,
    retry_after: Option<String>,
    body: Bytes,
}

impl Answer {
    fn decode(
        &self,
        request: &CatalogIndexRequest,
    ) -> Result<CatalogIndex, CatalogIndexAnswerError> {
        CatalogIndex::decode_answer(
            request,
            self.status,
            self.retry_after.as_deref(),
            &self.body,
        )
    }
}

async fn send(
    pool: &PgPool,
    server: &TestServer,
    auth: &str,
    request: &CatalogIndexRequest,
) -> Answer {
    catalog_fixture::refresh(pool).await.unwrap();
    let response = server
        .post(request.path())
        .add_header("authorization", auth)
        .content_type("application/json")
        .bytes(Bytes::from(request.body()))
        .await;
    Answer {
        status: response.status_code().as_u16(),
        retry_after: response
            .maybe_header(header::RETRY_AFTER)
            .and_then(|value| value.to_str().ok().map(str::to_owned)),
        body: response.as_bytes().clone(),
    }
}

fn query(sort: CatalogSort, order: CatalogSortOrder) -> CatalogIndexQuery {
    CatalogIndexQuery {
        sort,
        order,
        content_ratings: Vec::new(),
        genres: Vec::new(),
        year_range: None,
        rating_range: None,
        resolution_range: None,
        watch_status: None,
        search: None,
    }
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn client_core_requests_and_checks_every_index_read(
    pool: PgPool,
) -> Result<()> {
    let app =
        common::build_test_app_with_hooks(pool.clone(), &NoopStartupHooks)
            .await?;
    let (router, state, _temp) = app.into_parts();
    let router: Router<()> = router.with_state(state.clone());
    let server = TestServer::builder()
        .http_transport()
        .build(router.into_make_service_with_connect_info::<SocketAddr>())
        .map_err(|e| anyhow::anyhow!(e.to_string()))?;
    let (owner, token) =
        common::create_test_account(&server, &state, "client_core_owner")
            .await?;
    let auth = format!("Bearer {token}");
    let (movies, series, hidden, empty) = (
        Uuid::now_v7(),
        Uuid::now_v7(),
        Uuid::now_v7(),
        Uuid::now_v7(),
    );
    catalog_fixture::seed(&pool, movies, series, hidden).await?;
    sqlx::query("INSERT INTO libraries(id,name,library_type,paths,auto_scan,watch_for_changes) VALUES($1,'Empty','movies',ARRAY['empty'],false,false)")
        .bind(empty).execute(&pool).await?;
    let readable = [movies, series, empty];
    state
        .unit_of_work()
        .content_access
        .update_policy(
            owner,
            owner,
            UpdateContentAccessRequest {
                expected_revision: 1,
                all_libraries: false,
                library_ids: readable.iter().copied().map(LibraryId).collect(),
            },
        )
        .await?;

    let capabilities = server
        .get(v1::libraries::INDEX_CAPABILITIES)
        .add_header("authorization", &auth)
        .await;
    let capabilities = CatalogIndexCapabilities::decode(
        capabilities.status_code().as_u16(),
        None,
        capabilities.as_bytes(),
    )?;
    assert!(capabilities.library_reads && capabilities.all_library_reads);

    // Every sort the server offers, the default query, and a query with every
    // filter (each filter value matches part of the fixture).
    let mut queries: Vec<CatalogIndexQuery> = capabilities
        .sorts
        .iter()
        .map(|sort| query(*sort, CatalogSortOrder::Descending))
        .collect();
    queries.push(query(CatalogSort::Title, CatalogSortOrder::Ascending));
    queries.push(CatalogIndexQuery {
        content_ratings: vec![" pg ".into(), "PG".into()],
        genres: vec![" Action".into(), "ACTION".into(), "drama".into()],
        year_range: Some(CatalogRange {
            min: 2005,
            max: 2015,
        }),
        rating_range: Some(CatalogRange { min: 20, max: 80 }),
        resolution_range: Some(CatalogRange {
            min: 1000,
            max: 1100,
        }),
        watch_status: Some(CatalogWatchStatus::Unwatched),
        search: Some(" Catalogue 1 ".into()),
        ..query(CatalogSort::Rating, CatalogSortOrder::Descending)
    });
    queries.push(CatalogIndexQuery {
        watch_status: Some(CatalogWatchStatus::RecentlyWatched { days: 30 }),
        ..query(CatalogSort::LastWatched, CatalogSortOrder::Descending)
    });
    // As a host may hold them: out of order, one twice, one upper case.
    // The server answers over its own sorted list, which client-core
    // rebuilds.
    let readable_ids: Vec<String> = vec![
        empty.to_string(),
        series.to_string().to_uppercase(),
        movies.to_string(),
        empty.to_string(),
    ];
    let scopes = [
        CatalogIndexScope::Library {
            library_id: movies.to_string(),
            kind: CatalogMediaKind::Movie,
        },
        CatalogIndexScope::Library {
            library_id: series.to_string(),
            kind: CatalogMediaKind::Series,
        },
        CatalogIndexScope::Library {
            library_id: empty.to_string(),
            kind: CatalogMediaKind::Movie,
        },
        CatalogIndexScope::AllLibraries {
            kind: None,
            library_ids: readable_ids.clone(),
        },
        CatalogIndexScope::AllLibraries {
            kind: Some(CatalogMediaKind::Movie),
            library_ids: readable_ids.clone(),
        },
        CatalogIndexScope::AllLibraries {
            kind: Some(CatalogMediaKind::Series),
            library_ids: readable_ids.clone(),
        },
    ];
    let mut read = 0;
    let mut keys = 0;
    for scope in &scopes {
        for query in &queries {
            let request = CatalogIndexRequest::new(
                &Uuid::new_v4().to_string(),
                scope.clone(),
                query.clone(),
                &capabilities,
                None,
            )?;
            let answer = send(&pool, &server, &auth, &request).await;
            let index = answer.decode(&request).unwrap_or_else(|error| {
                panic!(
                    "{scope:?} {query:?}: HTTP {} {error:?}: {}",
                    answer.status,
                    String::from_utf8_lossy(
                        &answer.body[..answer.body.len().min(600)]
                    )
                )
            });
            read += 1;
            keys += index.summary().total;
            // Read again at the stamp it answered with.
            let again = CatalogIndexRequest::new(
                &Uuid::new_v4().to_string(),
                scope.clone(),
                query.clone(),
                &capabilities,
                Some(index.summary().stamp),
            )?;
            let answer = send(&pool, &server, &auth, &again).await;
            assert_eq!(
                answer.decode(&again)?.window(0, 256),
                index.window(0, 256),
                "{scope:?} {query:?} at its stamp"
            );
        }
    }
    assert_eq!(read, scopes.len() * queries.len());
    assert!(keys > 0, "the reads found keys");

    // An answer to another request does not answer this one.
    let request = |scope: &CatalogIndexScope| {
        CatalogIndexRequest::new(
            &Uuid::new_v4().to_string(),
            scope.clone(),
            query(CatalogSort::Title, CatalogSortOrder::Ascending),
            &capabilities,
            None,
        )
    };
    let (movie_read, series_read) =
        (request(&scopes[0])?, request(&scopes[1])?);
    let answer = send(&pool, &server, &auth, &movie_read).await;
    assert!(answer.decode(&movie_read).is_ok());
    assert_eq!(
        answer.decode(&series_read).unwrap_err(),
        CatalogIndexAnswerError::Mismatch
    );
    // A library the session may not read is refused by the server.
    let denied = CatalogIndexRequest::new(
        &Uuid::new_v4().to_string(),
        CatalogIndexScope::Library {
            library_id: hidden.to_string(),
            kind: CatalogMediaKind::Movie,
        },
        query(CatalogSort::Title, CatalogSortOrder::Ascending),
        &capabilities,
        None,
    )?;
    assert_eq!(
        send(&pool, &server, &auth, &denied)
            .await
            .decode(&denied)
            .unwrap_err(),
        CatalogIndexAnswerError::Unusable {
            error: ResponseError::NotFound {
                code: Some("index_scope_unavailable".into())
            }
        }
    );

    // A session that may read no library.
    let (nobody, nobody_token) =
        common::create_test_account(&server, &state, "client_core_nobody")
            .await?;
    state
        .unit_of_work()
        .content_access
        .update_policy(
            nobody,
            owner,
            UpdateContentAccessRequest {
                expected_revision: 1,
                all_libraries: false,
                library_ids: Vec::new(),
            },
        )
        .await?;
    let nothing = CatalogIndexRequest::new(
        &Uuid::new_v4().to_string(),
        CatalogIndexScope::AllLibraries {
            kind: None,
            library_ids: Vec::new(),
        },
        query(CatalogSort::Title, CatalogSortOrder::Ascending),
        &capabilities,
        None,
    )?;
    let answer =
        send(&pool, &server, &format!("Bearer {nobody_token}"), &nothing).await;
    assert_eq!(answer.decode(&nothing)?.summary().total, 0);
    Ok(())
}
