//! Walk the same typed requests a player gets, over the authenticated router.
use anyhow::Result;
use axum::http::StatusCode;
use axum_test::TestServer;
use ferrex_core::api::{
    routes::v1::discovery::{CONNECTIONS, INTERESTS},
    types::connections::*,
};
use ferrex_server::infra::startup::NoopStartupHooks;
use serde_json::{Value, json};
use sqlx::PgPool;
use std::net::SocketAddr;

mod common;
#[allow(dead_code)]
#[path = "fixtures/console.rs"]
mod console;
#[allow(dead_code)]
#[path = "fixtures/home_rows.rs"]
mod fixture;
#[path = "connections_routes/scan.rs"]
mod scan;
#[path = "fixtures/scanned.rs"]
mod scanned;
#[path = "fixtures/tmdb.rs"]
mod tmdb;

async fn read(
    server: &TestServer,
    auth: &str,
    request: Value,
) -> Result<ConnectionResponse> {
    let response = server
        .post(CONNECTIONS)
        .add_header("authorization", auth)
        .json(&request)
        .await;
    response.assert_status_ok();
    let body: Value = response.json();
    assert_eq!(body["status"], "success");
    assert!(!body.to_string().contains("PRIVATE HOME TITLE"));
    assert!(!body.to_string().contains("/home-fixture/"));
    Ok(serde_json::from_value(body["data"].clone())?)
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn related_is_optional_follows_real_reasons_and_respects_media_kind(
    pool: PgPool,
) -> Result<()> {
    let app =
        common::build_test_app_with_hooks(pool.clone(), &NoopStartupHooks)
            .await?;
    let (router, state, _dir) = app.into_parts();
    let server = TestServer::builder()
        .http_transport()
        .build(
            router
                .with_state(state.clone())
                .into_make_service_with_connect_info::<SocketAddr>(),
        )
        .map_err(|e| anyhow::anyhow!(e.to_string()))?;
    let (viewer, token) =
        common::create_test_account(&server, &state, "related").await?;
    let auth = format!("Bearer {token}");
    let libs = fixture::Libraries::new();
    fixture::seed(&pool, libs, 5, 3, false).await?;
    sqlx::query("UPDATE account_content_policies SET all_libraries=false WHERE account_id=$1").bind(viewer).execute(&pool).await?;
    for id in [libs.movies, libs.series] {
        sqlx::query("INSERT INTO account_library_grants(account_id,library_id) VALUES($1,$2)").bind(viewer).bind(id).execute(&pool).await?;
    }
    // Movie 2 shares its provider number with series 2. No name matching.
    sqlx::query("UPDATE movie_references SET tmdb_id=1000002 WHERE tmdb_id=2")
        .execute(&pool)
        .await?;
    sqlx::query("UPDATE media_metadata_snapshots SET tmdb_id=1000002 WHERE media_kind='movie' AND tmdb_id=2").execute(&pool).await?;
    sqlx::query("UPDATE media_metadata_snapshots SET payload=jsonb_build_object('id',tmdb_id)").execute(&pool).await?;
    sqlx::query("UPDATE media_metadata_snapshots SET payload=payload||$1::jsonb WHERE media_kind='movie' AND tmdb_id=1")
        .bind(json!({"recommendations":[{"tmdb_id":1000002,"title":"stale text"},{"tmdb_id":900000}]})).execute(&pool).await?;
    sqlx::query("UPDATE media_metadata_snapshots SET payload=payload||$1::jsonb WHERE media_kind='series' AND tmdb_id IN (1000001,1000002,1000003)")
        .bind(json!({"keywords":[{"name":"astronomy"}]})).execute(&pool).await?;
    let movie = json!({"source":{"work":{"Movie":fixture::id(1)}}});
    let series = json!({"source":{"work":{"Series":fixture::id(1)}}});
    let root = read(&server, &auth, movie.clone()).await?;
    assert!(root.related.is_empty());
    assert!(serde_json::to_value(&root)?.get("related").is_none());
    let detail = async |request: Value| {
        let reply = server
            .post(CONNECTIONS)
            .add_query_param("related", "true")
            .add_header("authorization", auth.as_str())
            .json(&request)
            .await;
        reply.assert_status_ok();
        let value: Value = reply.json();
        assert!(!value.to_string().contains("PRIVATE HOME TITLE"));
        assert!(!value.to_string().contains("stale text"));
        serde_json::from_value::<ConnectionResponse>(value["data"].clone())
            .unwrap()
    };
    let mut movies = detail(movie.clone()).await;
    let links = std::mem::take(&mut movies.related);
    assert_eq!(movies, root);
    assert_eq!(links.len(), 1);
    assert_eq!(
        serde_json::to_value(links[0].open.media_id)?,
        json!({"Movie":fixture::id(2)})
    );
    let tv = detail(series.clone()).await;
    assert_eq!(tv.related.len(), 2);
    for link in &tv.related {
        assert_eq!(link.open.library_id, libs.series);
        let reason = link.reason.as_ref().unwrap();
        assert_eq!(reason.label, "Astronomy");
        let matches = detail(serde_json::to_value(&reason.request)?).await;
        assert!(matches.related.is_empty());
        assert!(
            matches
                .groups
                .iter()
                .flat_map(|g| &g.items)
                .any(|c| c.open.as_ref() == Some(&link.open))
        );
    }
    sqlx::query("UPDATE media_files SET is_available=false WHERE media_id IN (SELECT id FROM episode_references WHERE series_id=$1) AND library_id=$2")
        .bind(fixture::id(2)).bind(libs.series).execute(&pool).await?;
    assert_eq!(detail(series).await.related.len(), 1);
    assert_eq!(detail(movie).await.related, links);
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn profiles_only_enrich_an_explicit_authorized_person_read(
    pool: PgPool,
) -> Result<()> {
    use ferrex_core::infra::media::providers::tmdb_api_provider::MetadataChoice;
    let app =
        common::build_test_app_with_hooks(pool.clone(), &NoopStartupHooks)
            .await?;
    let (router, state, _dir) = app.into_parts();
    let server = TestServer::builder()
        .http_transport()
        .build(
            router
                .with_state(state.clone())
                .into_make_service_with_connect_info::<SocketAddr>(),
        )
        .map_err(|e| anyhow::anyhow!(e.to_string()))?;
    let (viewer, token) =
        common::create_test_account(&server, &state, "profiles").await?;
    let bearer = format!("Bearer {token}");
    let libs = fixture::Libraries::new();
    fixture::seed(&pool, libs, 4, 1, false).await?;
    sqlx::query("UPDATE account_content_policies SET all_libraries=false WHERE account_id=$1")
        .bind(viewer).execute(&pool).await?;
    sqlx::query("INSERT INTO account_library_grants(account_id,library_id) VALUES($1,$2)")
        .bind(viewer).bind(libs.movies).execute(&pool).await?;
    let credits = json!({"cast":[{"id":5511,"name":"Jo River","order":1}],
        "crew":[{"id":5512,"name":"Jo River","job":"Director"}]});
    sqlx::query("UPDATE media_metadata_snapshots SET payload=payload||$1::jsonb||jsonb_build_object('id',tmdb_id)
        WHERE media_kind='movie' AND tmdb_id IN (1,3)")
        .bind(credits).execute(&pool).await?;
    sqlx::query("INSERT INTO persons(tmdb_id,name,known_for_department,homepage) VALUES
        (5511,'Jo River','Acting','PRIVATE HOME TITLE'),(5512,'Jo River','Directing',NULL),
        (5599,'Uncredited','Acting',NULL)").execute(&pool).await?;

    let provider = state.metadata_provider();
    let tmdb = tmdb::open(provider).await?;
    tmdb.extra.lock().unwrap().extend([
        ("/person/5511".into(), json!({"id":5511, "biography":"  A stage performer.\n\nA second paragraph.  ",
            "birthday":"1948-07-22","deathday":"2024-07-21","place_of_birth":"  Toronto  ",
            "homepage":"PRIVATE HOME TITLE","known_for_department":"Wrong department"})),
        ("/person/5512".into(), json!({"id":5511,"biography":"Wrong person"})),
        ("/person/5599".into(), json!({"id":5599,"biography":"Inaccessible"})),
    ]);
    let preview = json!({"source":{"person":5511}});
    let explicit = json!({"source":{"person":5511},"view":"profile"});
    server
        .post(CONNECTIONS)
        .json(&explicit)
        .await
        .assert_status(StatusCode::UNAUTHORIZED);
    server
        .post(CONNECTIONS)
        .add_header("authorization", bearer.as_str())
        .json(&json!({"source":{"person":5599},"view":"profile"}))
        .await
        .assert_status(StatusCode::NOT_FOUND);
    let first = read(&server, &bearer, preview.clone()).await?;
    let person = first.profile.as_ref().unwrap();
    assert_eq!((person.id, person.title_count), (5511, 2));
    assert_eq!(person.department.as_deref(), Some("Acting"));
    assert!(person.age.is_none() && person.biography.is_none());
    let about = person.about.as_ref().unwrap();
    assert_eq!(about.view, ConnectionView::Profile);
    let mut invalid = about.clone();
    invalid.expected = Some(first.authority.clone());
    invalid.expected.as_mut().unwrap().policy_revision += 1;
    server
        .post(CONNECTIONS)
        .add_header("authorization", bearer.as_str())
        .json(&invalid)
        .await
        .assert_status(StatusCode::CONFLICT);
    let mut invalid = about.clone();
    invalid.other = Some(ConnectionNode::Person(5512));
    assert!(
        server
            .post(CONNECTIONS)
            .add_header("authorization", bearer.as_str())
            .json(&invalid)
            .await
            .status_code()
            .is_client_error()
    );
    assert!(tmdb.asked.lock().unwrap().is_empty());

    let (a, b) = tokio::try_join!(
        read(&server, &bearer, serde_json::to_value(about)?),
        read(&server, &bearer, explicit.clone())
    )?;
    assert_eq!(a, b);
    let profile = a.profile.unwrap();
    assert!(profile.about.is_none());
    assert_eq!(profile.age, Some(75));
    assert_eq!(profile.born.as_deref(), Some("July 22, 1948"));
    assert_eq!(profile.died.as_deref(), Some("July 21, 2024"));
    assert_eq!(profile.birthplace.as_deref(), Some("Toronto"));
    assert_eq!(profile.department.as_deref(), Some("Acting"));
    assert_eq!(
        profile.biography.as_deref(),
        Some("A stage performer.\n\nA second paragraph.")
    );
    assert_eq!(a.groups, first.groups);
    let again = read(&server, &bearer, preview.clone())
        .await?
        .profile
        .unwrap();
    assert_eq!(again.age, Some(75));
    assert!(again.biography.is_none());
    assert_eq!(*tmdb.asked.lock().unwrap(), ["/person/5511"]);

    let director = read(
        &server,
        &bearer,
        json!({"source":{"person":5512},"view":"profile"}),
    )
    .await?;
    assert_eq!(director.groups[0].items.len(), 2);
    let other = director.profile.unwrap();
    assert_eq!(other.department.as_deref(), Some("Directing"));
    assert!(other.biography.is_none() && other.age.is_none());

    provider.choose(MetadataChoice::default());
    let offline = read(&server, &bearer, explicit.clone()).await?;
    assert!(offline.profile.unwrap().biography.is_none());
    assert_eq!(offline.groups, first.groups);
    sqlx::query("UPDATE persons SET biography='From this server', birthday='1986-02-03' WHERE tmdb_id=5511")
        .execute(&pool).await?;
    let local = read(&server, &bearer, explicit.clone())
        .await?
        .profile
        .unwrap();
    assert_eq!(local.biography.as_deref(), Some("From this server"));
    assert_eq!(local.born.as_deref(), Some("February 3, 1986"));
    // Keep one About read in flight. A regular selection must still finish
    // immediately, and a grant lost before the biography arrives must win.
    let started = std::sync::Arc::new(tokio::sync::Notify::new());
    let release = std::sync::Arc::new(tokio::sync::Notify::new());
    let notify = started.clone();
    let gate = release.clone();
    let delayed = axum::Router::new().route(
        "/person/5511",
        axum::routing::get(move || async move {
            notify.notify_one();
            gate.notified().await;
            axum::Json(json!({"id":5511, "place_of_birth":"After revocation"}))
        }),
    );
    let socket = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    provider.ask_at(&format!("http://{}", socket.local_addr()?));
    provider.choose(MetadataChoice {
        api_key: Some(tmdb::KEY.into()),
        ..MetadataChoice::default()
    });
    let serving =
        tokio::spawn(async move { axum::serve(socket, delayed).await });
    let about = async {
        server
            .post(CONNECTIONS)
            .add_header("authorization", bearer.as_str())
            .json(&explicit)
            .await
    };
    let during = async {
        tokio::time::timeout(
            std::time::Duration::from_secs(6),
            started.notified(),
        )
        .await?;
        let nearby = read(&server, &bearer, preview).await?;
        assert!(nearby.profile.unwrap().birthplace.is_none());
        assert_eq!(nearby.groups, first.groups);
        sqlx::query("DELETE FROM account_library_grants WHERE account_id=$1")
            .bind(viewer)
            .execute(&pool)
            .await?;
        release.notify_one();
        Ok::<_, anyhow::Error>(())
    };
    let (rejected, checked) = tokio::join!(about, during);
    serving.abort();
    checked?;
    assert!(rejected.status_code().is_client_error());
    assert!(!rejected.text().contains("After revocation"));
    assert!(
        server
            .post(CONNECTIONS)
            .add_header("authorization", bearer.as_str())
            .json(&explicit)
            .await
            .status_code()
            .is_client_error()
    );
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn title_to_other_collaborations_and_explicit_interest_round_trip(
    pool: PgPool,
) -> Result<()> {
    let app =
        common::build_test_app_with_hooks(pool.clone(), &NoopStartupHooks)
            .await?;
    let (router, state, _dir) = app.into_parts();
    let server = TestServer::builder()
        .http_transport()
        .build(
            router
                .with_state(state.clone())
                .into_make_service_with_connect_info::<SocketAddr>(),
        )
        .map_err(|e| anyhow::anyhow!(e.to_string()))?;
    let (viewer, token) =
        common::create_test_account(&server, &state, "connections").await?;
    let bearer = format!("Bearer {token}");
    let libs = fixture::Libraries::new();
    fixture::seed(&pool, libs, 4, 1, false).await?;
    // The shared home fixture reuses one payload for every reference.
    // A connections snapshot must identify the actual provider work.
    sqlx::query("UPDATE media_metadata_snapshots SET payload=payload||jsonb_build_object('id',tmdb_id)").execute(&pool).await?;
    sqlx::query("UPDATE account_content_policies SET all_libraries=false WHERE account_id=$1").bind(viewer).execute(&pool).await?;
    for library in [libs.movies, libs.series] {
        sqlx::query("INSERT INTO account_library_grants(account_id,library_id) VALUES($1,$2)").bind(viewer).bind(library).execute(&pool).await?;
    }
    let credits = json!({"cast":[{"id":11,"name":"The Performer","order":1}],"crew":[{"id":12,"name":"The Filmmaker","job":"Director"}]});
    sqlx::query("UPDATE media_metadata_snapshots SET payload=payload||$1::jsonb WHERE media_kind='movie' AND tmdb_id IN (1,3)")
        .bind(credits).execute(&pool).await?;
    let work = json!({"work":{"Movie":fixture::id(1)}});
    server
        .post(CONNECTIONS)
        .json(&json!({"source":work}))
        .await
        .assert_status(StatusCode::UNAUTHORIZED);
    // A real launch may arrive before any Connections request. The lease
    // must return while the index read is blocked, even on a second device.
    let mut block = pool.begin().await?;
    sqlx::query("LOCK TABLE media_credit_entries IN ACCESS EXCLUSIVE MODE")
        .execute(&mut *block)
        .await?;
    let lease = || async {
        server
            .get("/api/v1/users/me/content-access")
            .add_header("authorization", bearer.as_str())
            .add_header("x-ferrex-content-lease", "2")
            .add_header(
                "x-ferrex-verification-nonce",
                uuid::Uuid::new_v4().simple().to_string(),
            )
            .await
            .assert_status_ok();
    };
    tokio::time::timeout(std::time::Duration::from_secs(4), lease()).await?;
    tokio::time::timeout(std::time::Duration::from_secs(8), async {
        loop {
            if sqlx::query_scalar::<_, bool>(
                "SELECT EXISTS(SELECT 1 FROM pg_locks WHERE relation='media_credit_entries'::regclass
                    AND database=(SELECT oid FROM pg_database WHERE datname=current_database())
                    AND mode='AccessShareLock' AND NOT granted)"
            ).fetch_one(&mut *block).await? {
                return Ok::<_, sqlx::Error>(());
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
    }).await??;
    tokio::time::timeout(std::time::Duration::from_secs(4), lease()).await?;
    block.commit().await?;
    // PostgreSQL queues this fence behind the waiting reader. Once we
    // acquire it, that read has finished. A second source query would hang.
    let mut block = pool.begin().await?;
    sqlx::query("LOCK TABLE media_credit_entries IN ACCESS EXCLUSIVE MODE")
        .execute(&mut *block)
        .await?;
    let root = tokio::time::timeout(
        std::time::Duration::from_secs(5),
        read(&server, &bearer, json!({"source":work})),
    )
    .await??;
    block.commit().await?;
    assert_eq!(root.coverage.movies, 4);
    assert_eq!(root.coverage.series, 1);
    assert_eq!(root.coverage.episodes, 3);
    let tap = |action: &ConnectionAction| {
        serde_json::to_value(&action.request).unwrap()
    };
    let people = read(
        &server,
        &bearer,
        tap(root
            .actions
            .iter()
            .find(|a| a.request.view == ConnectionView::Credits)
            .unwrap()),
    )
    .await?;
    let actor = people.groups[0]
        .items
        .iter()
        .find(|c| c.subtitle == "Cast")
        .unwrap();
    let choose = read(&server, &bearer, tap(&actor.actions[0])).await?;
    let both =
        read(&server, &bearer, tap(&choose.groups[0].items[0].actions[0]))
            .await?;
    assert_eq!(both.groups[0].items.len(), 1);
    let matching = &both.groups[0].items[0];
    assert!(matching.reasons.iter().any(|r| r.contains("Director")));
    assert!(matching.reasons.iter().any(|r| r.contains("Cast")));
    let facts = &matching.evidence[0].facts;
    assert!(
        facts
            .iter()
            .any(|f| f.label == "Director" && f.value == "The Filmmaker")
    );
    assert!(
        facts
            .iter()
            .any(|f| f.label == "Cast" && f.value == "The Performer")
    );
    assert!(root.groups.iter().flat_map(|g| &g.shared).any(|b| {
        b.facts
            .iter()
            .any(|f| f.label == "Director" && f.value == "The Filmmaker")
    }));
    assert_eq!(
        serde_json::to_value(matching.open.as_ref().unwrap().media_id)?,
        json!({"Movie":fixture::id(3)})
    );
    let path = read(
        &server,
        &bearer,
        tap(both
            .actions
            .iter()
            .find(|a| a.request.view == ConnectionView::Trace)
            .unwrap()),
    )
    .await?;
    assert_eq!(path.groups[0].items.len(), 3);
    let skip = path.groups[0].items[1]
        .actions
        .iter()
        .find(|a| a.request.omit.len() == 2)
        .unwrap();
    assert!(read(&server, &bearer, tap(skip)).await?.groups.is_empty());
    let following = tap(root
        .actions
        .iter()
        .find(|a| a.request.view == ConnectionView::Following)
        .unwrap());
    assert!(
        read(&server, &bearer, following.clone())
            .await?
            .groups
            .is_empty()
    );
    let mut update =
        root.groups.iter().find_map(|g| g.interest.clone()).unwrap();
    server
        .post(INTERESTS)
        .add_header("authorization", bearer.as_str())
        .json(&update)
        .await
        .assert_status_ok();
    let saved = read(&server, &bearer, following).await?;
    update.follow = false;
    assert_eq!(saved.groups[0].interest.as_ref(), Some(&update));
    server
        .post(INTERESTS)
        .add_header("authorization", bearer.as_str())
        .json(&update)
        .await
        .assert_status_ok();
    let guessed = json!({"source":{"work":{"Movie":fixture::id(900000)}}});
    server
        .post(CONNECTIONS)
        .add_header("authorization", bearer.as_str())
        .json(&guessed)
        .await
        .assert_status(StatusCode::NOT_FOUND);
    Ok(())
}
