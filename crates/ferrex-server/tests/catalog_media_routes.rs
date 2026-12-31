//! The complete protected HTTP boundary with two authenticated principals,
//! a real scan and a real range read. Nothing is loaded from the network.
mod common;
use anyhow::Result;
use axum::http::{StatusCode, header};
use axum_test::TestServer;
use ferrex_core::api::{
    routes::v1::catalog as routes,
    types::{ApiResponse, catalog::*},
};
use ferrex_server::infra::startup::NoopStartupHooks;
use futures_util::StreamExt;
use sqlx::PgPool;
use std::{fs, process::Command};
use tower::ServiceExt;
use uuid::Uuid;

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn versioned_private_clip_and_revocation(pool: PgPool) -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let root = tmp.path().canonicalize()?;
    let home = root.join("home");
    let music = root.join("music");
    fs::create_dir(&home)?;
    fs::create_dir(&music)?;
    let path = home.join("Clip.avi");
    let made = Command::new("ffmpeg")
        .args([
            "-hide_banner",
            "-v",
            "error",
            "-nostdin",
            "-f",
            "lavfi",
            "-i",
            "color=blue:size=320x240:rate=1:duration=42",
            "-c:v",
            "rawvideo",
            "-pix_fmt",
            "yuv420p",
            "-threads",
            "1",
        ])
        .arg(&path)
        .output()?;
    assert!(
        made.status.success(),
        "{}",
        String::from_utf8_lossy(&made.stderr)
    );
    let file = fs::read(&path)?;
    image::RgbImage::from_pixel(48, 64, image::Rgb([128, 0, 190]))
        .save(home.join("Clip-poster.png"))?;
    let song = music.join("Song.flac");
    assert!(
        Command::new("ffmpeg")
            .args([
                "-v",
                "error",
                "-nostdin",
                "-f",
                "lavfi",
                "-i",
                "sine=frequency=440:duration=1",
                "-c:a",
                "flac"
            ])
            .arg(&song)
            .status()?
            .success()
    );
    let app = common::build_test_app_with_media_root(
        pool.clone(),
        &NoopStartupHooks,
        root,
    )
    .await?;
    let (router, state, _tempdir) = app.into_parts();
    let router = router.with_state(state.clone());
    let server = TestServer::new(router.clone())
        .map_err(|e| anyhow::anyhow!(e.to_string()))?;
    let (owner, token) =
        common::create_test_account(&server, &state, "catalog_admin").await?;
    let (other, guest) =
        common::create_test_account(&server, &state, "catalog_viewer").await?;
    let role = state
        .unit_of_work()
        .rbac
        .get_all_roles()
        .await?
        .into_iter()
        .find(|r| r.name == "admin")
        .unwrap();
    state
        .unit_of_work()
        .rbac
        .assign_user_role(owner, role.id, owner)
        .await?;
    let bearer = format!("Bearer {token}");
    let viewer = format!("Bearer {guest}");
    let auth = |request: axum_test::TestRequest, login: &str| {
        request
            .add_header(header::AUTHORIZATION, login)
            .add_header(VERSION_HEADER, VERSION)
    };
    server
        .get(routes::LIBRARIES)
        .add_header(header::AUTHORIZATION, bearer.as_str())
        .await
        .assert_status(StatusCode::UPGRADE_REQUIRED);
    server
        .get(routes::LIBRARIES)
        .add_header(header::AUTHORIZATION, bearer.as_str())
        .add_header(VERSION_HEADER, "2")
        .await
        .assert_status(StatusCode::UPGRADE_REQUIRED);
    let create = RegisterLibrary {
        name: "Home".into(),
        family: LibraryFamily::PersonalVideos,
        roots: vec!["home".into()],
        watch_for_changes: true,
    };
    auth(server.post(routes::LIBRARIES), &viewer)
        .json(&create)
        .await
        .assert_status(StatusCode::FORBIDDEN);
    let created = auth(server.post(routes::LIBRARIES), &bearer)
        .json(&create)
        .await;
    created.assert_status_ok();
    let library = created
        .json::<ApiResponse<CatalogReply<CatalogLibrary>>>()
        .data
        .unwrap()
        .value;
    assert!(library.private);
    let library = library.id;
    let scan_path = routes::SCAN.replace("{library}", &library.0.to_string());
    let scanned = auth(server.post(&scan_path), &bearer).await;
    scanned.assert_status_ok();
    assert_eq!(
        scanned
            .json::<ApiResponse<CatalogReply<ScanReport>>>()
            .data
            .unwrap()
            .value
            .published,
        1
    );
    let denied = auth(server.get(routes::LIBRARIES), &viewer).await;
    assert!(
        !String::from_utf8_lossy(denied.as_bytes())
            .contains(&library.0.to_string())
    );
    let input = PageRequest {
        filter: None,
        library,
        cursor: None,
        limit: 1,
    };
    auth(server.post(routes::PAGE), &viewer)
        .json(&input)
        .await
        .assert_status(StatusCode::NOT_FOUND);
    let response = auth(server.post(routes::PAGE), &bearer).json(&input).await;
    response.assert_status_ok();
    assert_eq!(response.header(header::CACHE_CONTROL), "private, no-store");
    assert!(
        !String::from_utf8_lossy(response.as_bytes())
            .contains(home.to_str().unwrap())
    );
    let page = response
        .json::<ApiResponse<CatalogReply<Page>>>()
        .data
        .unwrap()
        .value;
    let clip = &page.entries[0];
    let target = clip.target;
    let detail = auth(server.post(routes::DETAIL), &bearer)
        .json(&target)
        .await
        .json::<ApiResponse<CatalogReply<Detail>>>()
        .data
        .unwrap()
        .value;
    assert_eq!(detail.summary, *clip);
    assert_eq!(detail.artwork[0].width, 48);
    let image = ArtworkRequest {
        target,
        slot: ArtSlot::Cover,
        revision: clip.cover_revision.unwrap(),
    }
    .path();
    auth(server.get(&image), &viewer)
        .await
        .assert_status(StatusCode::NOT_FOUND);
    let cover = auth(server.get(&image), &bearer).await;
    cover.assert_status_ok();
    assert_eq!(cover.header(header::CONTENT_TYPE), "image/jpeg");
    // Exercise a real filesystem notification and durable watcher dispatch.
    // Wait for subscription before replacing the image. Poll the database
    // without forcing a manual scan and verify the former URL is invalid.
    let orchestrator = state.scan_control().orchestrator();
    tokio::time::timeout(std::time::Duration::from_secs(10), async {
        loop {
            let stats = orchestrator.incremental_status().await.unwrap();
            if stats.active_watch_roots == 1 {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        }
    })
    .await?;
    image::RgbImage::from_pixel(56, 64, image::Rgb([0, 48, 178]))
        .save(home.join("Clip-poster.png"))?;
    let latest =
        tokio::time::timeout(std::time::Duration::from_secs(40), async {
            loop {
                let row: Option<(i32, i64)> = sqlx::query_as(
                    "SELECT width,revision FROM catalog_artwork
                WHERE library_id=$1 AND item_id=$2 AND slot='cover'",
                )
                .bind(library.0)
                .bind(target.item.0)
                .fetch_optional(&pool)
                .await
                .unwrap();
                if let Some((56, revision)) = row {
                    break revision;
                }
                tokio::time::sleep(std::time::Duration::from_millis(80)).await;
            }
        })
        .await?;
    auth(server.get(&image), &bearer)
        .await
        .assert_status(StatusCode::NOT_FOUND);
    let image = ArtworkRequest {
        target,
        slot: ArtSlot::Cover,
        revision: latest,
    }
    .path();
    auth(server.get(&image), &bearer).await.assert_status_ok();
    let after = auth(server.post(&scan_path), &bearer).await;
    assert_eq!(
        after
            .json::<ApiResponse<CatalogReply<ScanReport>>>()
            .data
            .unwrap()
            .value
            .unchanged,
        1
    );
    orchestrator.shutdown_filesystem_watchers().await;
    let mut share = SetMembership {
        library,
        account_id: other,
        shared: true,
    };
    auth(server.put(routes::MEMBERSHIP), &bearer)
        .json(&share)
        .await
        .assert_status(StatusCode::NO_CONTENT);
    let open = OpenRequest {
        target,
        edition: None,
        rendition: None,
        presentation: Presentation::Video,
        outputs: Outputs {
            video: true,
            ..Outputs::default()
        },
    };
    // A library that somebody may see is not yet one they may play.
    let rbac = state.unit_of_work().rbac.clone();
    for (allowed, status) in
        [(false, StatusCode::FORBIDDEN), (true, StatusCode::OK)]
    {
        rbac.override_user_permission(
            other,
            "media:stream",
            allowed,
            owner,
            None,
        )
        .await?;
        auth(server.post(routes::OPEN), &viewer)
            .json(&open)
            .await
            .assert_status(status);
    }
    let response = auth(server.post(routes::OPEN), &viewer).json(&open).await;
    response.assert_status_ok();
    let reply = response
        .json::<ApiResponse<CatalogReply<OpenPlan>>>()
        .data
        .unwrap();
    let plan = reply.value;
    let m = plan.manifest;
    assert_eq!(m.parts[0].duration_ms, Some(42_000));
    let part = &m.parts[0];
    let resource = ResourceRequest {
        lease_id: plan.lease.unwrap().id,
        target,
        edition: m.edition,
        rendition: m.rendition,
        part: part.id,
        manifest_revision: m.revision,
        asset_revision: part.asset_revision,
    };
    let url = resource.path();
    let fetch = || {
        auth(server.get(&url), &viewer)
            .add_header(LEASE_HEADER, resource.lease_id.to_string())
    };
    auth(server.get(&url), &viewer)
        .await
        .assert_status(StatusCode::NOT_FOUND);
    auth(server.get(&url), &bearer)
        .add_header(LEASE_HEADER, resource.lease_id.to_string())
        .await
        .assert_status(StatusCode::NOT_FOUND);
    let slice = fetch().add_header(header::RANGE, "bytes=8-23").await;
    slice.assert_status(StatusCode::PARTIAL_CONTENT);
    assert_eq!(slice.as_bytes().as_ref(), &file[8..24]);
    let tail = fetch().add_header(header::RANGE, "bytes=-5").await;
    assert_eq!(tail.as_bytes().as_ref(), &file[file.len() - 5..]);
    fetch()
        .add_header(header::RANGE, "bytes=99999999-")
        .await
        .assert_status(StatusCode::RANGE_NOT_SATISFIABLE);
    let save = SavePosition {
        operation_id: Uuid::new_v4(),
        expected_revision: 0,
        rendition: m.rendition,
        bookmark: Bookmark {
            target,
            edition: m.edition,
            manifest_revision: m.revision,
            location: Locator::Time {
                part: part.id,
                offset_ms: 20_000,
            },
        },
    };
    let save = ScopedPosition {
        evidence: None,
        expected: reply.scope,
        command: save,
    };
    auth(server.post(routes::POSITION), &bearer)
        .json(&save)
        .await
        .assert_status(StatusCode::CONFLICT);
    let mut stale = save.clone();
    stale.expected.corpus_revision += 1;
    auth(server.post(routes::POSITION), &viewer)
        .json(&stale)
        .await
        .assert_status(StatusCode::CONFLICT);
    for _ in 0..2 {
        let result = auth(server.post(routes::POSITION), &viewer)
            .json(&save)
            .await;
        result.assert_status_ok();
        assert_eq!(
            result
                .json::<ApiResponse<CatalogReply<PositionReceipt>>>()
                .data
                .unwrap()
                .value
                .revision,
            1
        );
    }
    // Membership never shares a viewing history. Check the actual open path,
    // including a repeat of the same operation by the guest above.
    for (login, expected) in [(&viewer, Some(1)), (&bearer, None)] {
        let response = auth(server.post(routes::OPEN), login).json(&open).await;
        response.assert_status_ok();
        let result = response
            .json::<ApiResponse<CatalogReply<OpenPlan>>>()
            .data
            .unwrap();
        assert_eq!(result.value.position.map(|p| p.revision), expected);
    }
    // Hold the actual HTTP body across a policy change. Read-ahead can
    // already have a second chunk ready. It must not outrun reauthorization.
    let response = router
        .clone()
        .oneshot(
            axum::http::Request::get(&url)
                .header(header::AUTHORIZATION, &viewer)
                .header(VERSION_HEADER, VERSION)
                .header(LEASE_HEADER, resource.lease_id.to_string())
                .body(axum::body::Body::empty())?,
        )
        .await?;
    assert_eq!(response.status(), StatusCode::OK);
    let mut body = response.into_body().into_data_stream();
    let first = body.next().await.unwrap()?;
    assert!(!first.is_empty() && first.len() < file.len());
    assert_eq!(first.as_ref(), &file[..first.len()]);
    share.shared = false;
    auth(server.put(routes::MEMBERSHIP), &bearer)
        .json(&share)
        .await
        .assert_status(StatusCode::NO_CONTENT);
    tokio::time::sleep(std::time::Duration::from_millis(5100)).await;
    assert!(matches!(body.next().await, Some(Err(_))));
    assert!(body.next().await.is_none());
    fetch().await.assert_status(StatusCode::NOT_FOUND);
    auth(server.get(&image), &viewer)
        .await
        .assert_status(StatusCode::NOT_FOUND);
    auth(server.post(routes::POSITION), &viewer)
        .json(&save)
        .await
        .assert_status(StatusCode::CONFLICT);

    let directory = auth(server.get(routes::LIBRARIES), &viewer)
        .await
        .json::<ApiResponse<CatalogReply<Directory>>>()
        .data
        .unwrap();
    assert!(
        directory
            .value
            .libraries
            .iter()
            .all(|entry| entry.id != library)
    );
    // Re-authenticating with a fresh policy stamp must not recover an old
    // receipt or bookmark, even when the full request and IDs are known.
    let replay = ScopedPosition {
        expected: directory.scope,
        ..save
    };
    for request in [
        server.post(routes::POSITION).json(&replay),
        server.post(routes::DETAIL).json(&target),
        server.post(routes::OPEN).json(&open),
        server.post(routes::PAGE).json(&input),
        server.post(routes::GRID).json(&GridRequest {
            library,
            query: CatalogGridQuery {
                view: "all".into(),
                sort: "title".into(),
                limit: 1,
                ..Default::default()
            },
        }),
        server.post(routes::CHANGES).json(&ChangesRequest {
            library,
            after: 0,
            limit: 1,
        }),
        server.post(routes::CHILDREN).json(&ChildrenRequest {
            parent: target,
            scheme: "default".into(),
            cursor: None,
            limit: 1,
        }),
    ] {
        let denied = auth(request, &viewer).await;
        denied.assert_status(StatusCode::NOT_FOUND);
        assert!(denied.as_bytes().is_empty());
    }
    assert_eq!(fs::read(&path)?, file);

    // A recording uses the same route and supports audio without a video output.
    let record = RegisterLibrary {
        name: "Music".into(),
        family: LibraryFamily::Music,
        roots: vec!["music".into()],
        watch_for_changes: false,
    };
    let response = auth(server.post(routes::LIBRARIES), &bearer)
        .json(&record)
        .await;
    response.assert_status_ok();
    let library = response
        .json::<ApiResponse<CatalogReply<CatalogLibrary>>>()
        .data
        .unwrap()
        .value
        .id;
    auth(
        server.post(&routes::SCAN.replace("{library}", &library.0.to_string())),
        &bearer,
    )
    .await
    .assert_status_ok();
    let page = auth(server.post(routes::PAGE), &viewer)
        .json(&PageRequest {
            filter: None,
            library,
            limit: 1,
            cursor: None,
        })
        .await
        .json::<ApiResponse<CatalogReply<Page>>>()
        .data
        .unwrap()
        .value;
    let target = page.entries[0].target;
    let mut request = OpenRequest {
        target,
        presentation: Presentation::Visualize,
        outputs: Outputs {
            audio: true,
            ..Outputs::default()
        },
        edition: None,
        rendition: None,
    };
    auth(server.post(routes::OPEN), &viewer)
        .json(&request)
        .await
        .assert_status(StatusCode::UNPROCESSABLE_ENTITY);
    request.presentation = Presentation::Audio;
    let plan = auth(server.post(routes::OPEN), &viewer)
        .json(&request)
        .await
        .json::<ApiResponse<CatalogReply<OpenPlan>>>()
        .data
        .unwrap()
        .value;
    let m = plan.manifest;
    let part = &m.parts[0];
    let resource = ResourceRequest {
        lease_id: plan.lease.unwrap().id,
        target,
        edition: m.edition,
        rendition: m.rendition,
        part: part.id,
        manifest_revision: m.revision,
        asset_revision: part.asset_revision,
    };
    let audio = auth(server.get(&resource.path()), &viewer)
        .add_header(LEASE_HEADER, resource.lease_id.to_string())
        .await;
    assert_eq!(audio.header(header::CONTENT_TYPE), "audio/flac");
    assert_eq!(audio.as_bytes().as_ref(), fs::read(&song)?);
    sqlx::query("UPDATE catalog_leases SET expires_at=now() WHERE id=$1")
        .bind(resource.lease_id)
        .execute(&pool)
        .await?;
    auth(server.get(&resource.path()), &viewer)
        .add_header(LEASE_HEADER, resource.lease_id.to_string())
        .await
        .assert_status(StatusCode::NOT_FOUND);
    client_round_trip(&server, &viewer, library).await?;
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn ordinary_startup_keeps_catalog_operations_closed(
    pool: PgPool,
) -> Result<()> {
    let (router, state, _tempdir) =
        common::build_test_app_with_hooks(pool.clone(), &NoopStartupHooks)
            .await?
            .into_parts();
    assert!(!state.config().media.catalog_rehearsal);
    let server = TestServer::new(router.with_state(state.clone()))
        .map_err(|e| anyhow::anyhow!(e.to_string()))?;
    let (_, token) =
        common::create_test_account(&server, &state, "ordinary").await?;
    let auth = format!("Bearer {token}");
    server
        .get(routes::LIBRARIES)
        .add_header(header::AUTHORIZATION, auth.as_str())
        .add_header(VERSION_HEADER, VERSION)
        .await
        .assert_status(StatusCode::NOT_FOUND);
    let invalid = serde_json::json!({"name":"Example","family":"personal_videos","roots":["Example"]});
    for path in [
        routes::LIBRARIES,
        routes::PAGE,
        routes::GRID,
        routes::OPEN,
        routes::POSITION,
    ] {
        server
            .post(path)
            .add_header(header::AUTHORIZATION, auth.as_str())
            .add_header(VERSION_HEADER, VERSION)
            .json(&invalid)
            .await
            .assert_status(StatusCode::NOT_FOUND);
    }
    let created:i64=sqlx::query_scalar("SELECT count(*) FROM ferrex.libraries WHERE private_owner_id IS NOT NULL")
       .fetch_one(&pool).await?;
    assert_eq!(created, 0);
    Ok(())
}

// A directory can confirm access but cannot mint a verified grant. Obtain
// the snapshot through the normal account route before opening the recording.
use ferrex_client_core::{
    catalog::{CatalogCall, CatalogData, CatalogLocation, CatalogOptions},
    feature::{FeatureGrant, FeatureMethod},
};

async fn exchange(
    server: &TestServer,
    auth: &str,
    grant: &FeatureGrant,
    call: CatalogCall,
) -> Result<CatalogData> {
    let request = call.request(grant)?;
    let (header, version) = ferrex_client_core::catalog::catalog_version();
    let mut outgoing = match request.method {
        FeatureMethod::Get => server.get(&request.path),
        FeatureMethod::Post => server.post(&request.path),
        _ => panic!("unexpected catalog method"),
    }
    .add_header("authorization", auth)
    .add_header(header, version.as_str());
    if let Some(body) = request.body {
        outgoing = outgoing.content_type("application/json").bytes(body.into());
    }
    let response = outgoing.await;
    response.assert_status_ok();
    assert!(response.as_bytes().len() <= request.maximum_bytes as usize);
    Ok(call
        .decode(
            grant,
            chrono::Utc::now().timestamp_millis(),
            response.status_code().as_u16(),
            None,
            response.as_bytes(),
        )?
        .data)
}

async fn client_round_trip(
    server: &TestServer,
    auth: &str,
    library: LibraryId,
) -> Result<()> {
    let snapshot =
        server
            .get("/api/v1/users/me/content-access")
            .add_header("authorization", auth)
            .await
            .json::<ApiResponse<
                ferrex_core::domain::content_access::ContentAccessSnapshot,
            >>()
            .data
            .unwrap();
    let grant = FeatureGrant {
        account_id: snapshot.account_id.to_string(),
        server_id: snapshot.server_id.to_string(),
        policy_revision: snapshot.policy_revision,
        corpus_revision: snapshot.corpus_revision,
        permitted_libraries: snapshot
            .permitted_library_ids
            .iter()
            .map(|l| l.0.to_string())
            .collect(),
    };
    let CatalogData::Directory(session) =
        exchange(server, auth, &grant, CatalogCall::directory(&grant)?).await?
    else {
        panic!()
    };
    let library = library.0.to_string();
    assert!(
        session
            .libraries(&grant)?
            .iter()
            .all(|l| l.family != "personal_videos")
    );
    let CatalogData::Page(page) =
        exchange(server, auth, &grant, session.page(&library, 1)?).await?
    else {
        panic!()
    };
    assert!(page.grid.is_none());
    let query = CatalogGridQuery {
        view: "songs".into(),
        sort: "title".into(),
        limit: 1,
        ..Default::default()
    };
    let CatalogData::Page(window) =
        exchange(server, auth, &grant, session.grid(&library, &query)?).await?
    else {
        panic!()
    };
    assert_eq!(window.titles, page.titles);
    let grid = window.grid.unwrap();
    assert_eq!(grid.total, 1);
    assert!(grid.viewer_revision.is_some());
    assert_eq!(grid.cards.len(), 1);
    assert!(!grid.cards[0].video);
    let song = &page.titles[0];
    assert_eq!(song.kind, "music.recording");
    let CatalogData::Detail(detail) =
        exchange(server, auth, &grant, session.detail(&song.target)?).await?
    else {
        panic!()
    };
    assert_eq!(detail.summary, *song);
    let options = CatalogOptions {
        outputs: Outputs {
            audio: true,
            ..Outputs::default()
        },
        presentation: Presentation::Audio,
        edition: Some(detail.choices[0].edition.clone()),
        rendition: None,
    };
    let call = session.open(song, options)?;
    let CatalogData::Opened(plan) =
        exchange(server, auth, &grant, call.clone()).await?
    else {
        panic!()
    };
    let part = plan.parts(&grant, 0, 1)?.pop().unwrap();
    let clock = plan.timeline(&grant, &part.id)?;
    assert!(clock.audio && !clock.video_surface && !clock.visualize);
    let at = plan.time_location(&grant, &part.id, 300)?;
    assert_eq!(
        at,
        CatalogLocation::Time {
            part: part.id.clone(),
            offset_ms: 300
        }
    );
    let stream =
        plan.resource(&grant, &part.id, chrono::Utc::now().timestamp_millis())?;
    let response = server
        .get(&stream.path)
        .add_header("authorization", auth)
        .add_header(VERSION_HEADER, VERSION)
        .add_header(LEASE_HEADER, stream.lease_value.as_str())
        .add_header("range", "bytes=0-3")
        .await;
    response.assert_status(StatusCode::PARTIAL_CONTENT);
    assert_eq!(response.as_bytes().as_ref(), b"fLaC");
    let save = plan.position(&Uuid::new_v4().to_string(), 0, at.clone())?;
    for _ in 0..2 {
        let CatalogData::Receipt(receipt) =
            exchange(server, auth, &grant, save.clone()).await?
        else {
            panic!()
        };
        assert_eq!(receipt.revision, 1);
    }
    let CatalogData::Opened(updated) =
        exchange(server, auth, &grant, call).await?
    else {
        panic!()
    };
    assert_eq!(updated.summary(&grant)?.resume, Some(at));
    assert_eq!(
        updated.timeline(&grant, &part.id)?.resume_source_ms,
        Some(300)
    );
    let CatalogData::Changes(delta) = exchange(
        server,
        auth,
        &grant,
        session.changes(&library, page.revision)?,
    )
    .await?
    else {
        panic!()
    };
    assert_eq!(delta.through, page.revision);
    assert!(delta.entries.is_empty());
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn anime_watch_is_personal_and_rechecks_the_login(
    pool: PgPool,
) -> Result<()> {
    use ferrex_settings::{Layer, Value, catalog::experimental};
    let tmp = tempfile::tempdir()?;
    let mut layer = Layer::default();
    layer.set(experimental::ANIME.setting(), Some(Value::Switch(true)));
    let app = common::build_test_app_with_presets(
        pool.clone(),
        &NoopStartupHooks,
        tmp.path().canonicalize()?,
        layer,
    )
    .await?;
    let (router, state, _tempdir) = app.into_parts();
    let server = TestServer::new(router.with_state(state.clone()))
        .map_err(|e| anyhow::anyhow!(e.to_string()))?;
    let (viewer, token) =
        common::create_test_account(&server, &state, "anime_viewer").await?;
    let (_, other) =
        common::create_test_account(&server, &state, "anime_other").await?;
    let target = ItemRef {
        library: LibraryId::new(),
        item: ItemId::generate(),
    };
    sqlx::query("INSERT INTO libraries(id,name,library_type,paths,auto_scan,watch_for_changes)
        VALUES($1,'Films','mixed_video',ARRAY['/test'],false,false)")
        .bind(target.library.0).execute(&pool).await?;
    sqlx::query(
        "INSERT INTO catalog_items(library_id,id,kind,family,title)
        VALUES($1,$2,'film.movie','mixed_video','Arrival')",
    )
    .bind(target.library.0)
    .bind(target.item.0)
    .execute(&pool)
    .await?;
    sqlx::query(
        "INSERT INTO catalog_editions(library_id,item_id,id) VALUES($1,$2,$2)",
    )
    .bind(target.library.0)
    .bind(target.item.0)
    .execute(&pool)
    .await?;
    sqlx::query("INSERT INTO catalog_renditions(library_id,edition_id,id,content) VALUES($1,$2,$2,'video')")
        .bind(target.library.0).bind(target.item.0).execute(&pool).await?;
    sqlx::query("INSERT INTO catalog_assets(library_id,id,root_path,relative_path,byte_len,modified_ns,content,duration_ms)
        VALUES($1,$2,'/test','film.mkv',123,456,'video',42000)")
        .bind(target.library.0).bind(target.item.0).execute(&pool).await?;
    sqlx::query("INSERT INTO catalog_parts(library_id,rendition_id,id,position,asset_id)
        VALUES($1,$2,$2,0,$2)").bind(target.library.0).bind(target.item.0).execute(&pool).await?;
    let auth = |request: axum_test::TestRequest, token: &str| {
        request
            .add_header(header::AUTHORIZATION, format!("Bearer {token}"))
            .add_header(VERSION_HEADER, VERSION)
    };
    let directory = auth(server.get(routes::LIBRARIES), &token)
        .await
        .json::<ApiResponse<CatalogReply<Directory>>>()
        .data
        .unwrap();
    assert!(directory.value.controls.unwrap().video_watch);
    let mut request = VideoWatchRequest {
        expected: directory.scope,
        target,
        watched: true,
        confirmation: None,
    };
    let post = |token: &str, body: &VideoWatchRequest| {
        auth(server.post(routes::VIDEO_WATCH), token).json(body)
    };
    let response = post(&token, &request).await;
    response.assert_status_ok();
    let preview = response
        .json::<ApiResponse<CatalogReply<VideoWatchResult>>>()
        .data
        .unwrap();
    assert_eq!(preview.scope.account_id, viewer);
    assert_eq!((preview.value.resolved, preview.value.changed), (1, 1));
    request.confirmation = preview.value.confirmation;
    assert!(request.confirmation.is_some());
    post(&other, &request)
        .await
        .assert_status(StatusCode::CONFLICT);
    let applied = post(&token, &request).await;
    applied.assert_status_ok();
    assert!(
        applied
            .json::<ApiResponse<CatalogReply<VideoWatchResult>>>()
            .data
            .unwrap()
            .value
            .confirmation
            .is_none()
    );
    for (login, watched) in [(&token, true), (&other, false)] {
        let response =
            auth(server.post(routes::DETAIL), login).json(&target).await;
        let detail = response
            .json::<ApiResponse<CatalogReply<Detail>>>()
            .data
            .unwrap();
        assert_eq!(
            detail.value.media.unwrap().viewer.unwrap().finished,
            watched
        );
    }
    Ok(())
}
