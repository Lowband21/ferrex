//! Exercise the desktop reducer and embedded player against this exact router.
//! The separate binary keeps GUI dependencies out of server and headless builds.
mod common;
#[path = "fixtures/feature_library.rs"]
mod feature_library;
#[path = "fixtures/home_rows.rs"]
mod fixture;
#[path = "fixtures/isolated_server.rs"]
mod isolated_server;
use anyhow::{Context, Result};
use axum::http::header;
use axum_test::TestServer;
use ferrex_core::api::{
    routes::v1::catalog as routes,
    types::{ApiResponse, catalog::*},
};
use ferrex_server::infra::startup::NoopStartupHooks;
use sqlx::PgPool;
use std::{
    fs,
    io::Write,
    process::{Command, Stdio},
    time::{Duration, Instant},
};

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
#[ignore = "run with the ferrex-player-ui mpv test executable as FERREX_CATALOG_TRIAL"]
async fn desktop_client_catalog_trial(pool: PgPool) -> Result<()> {
    let test = std::env::var_os("FERREX_CATALOG_TRIAL")
        .context("desktop test executable required")?;
    let tmp = tempfile::tempdir()?;
    let work = tmp.path().canonicalize()?;
    let root = work.join("media");
    fs::create_dir(&root)?;
    let home = root.join("Family");
    let sound = root.join("Sound");
    fs::create_dir(&home)?;
    fs::create_dir(&sound)?;
    let clip = home.join("Lake.mp4");
    let recording = sound.join("Piano.flac");
    let made = Command::new("ffmpeg")
        .args([
            "-v",
            "error",
            "-nostdin",
            "-f",
            "lavfi",
            "-i",
            "testsrc2=size=256x144:rate=12:duration=32",
            "-f",
            "lavfi",
            "-i",
            "sine=frequency=440:duration=32",
            "-c:v",
            "mpeg4",
            "-threads",
            "1",
            "-c:a",
            "aac",
            "-movflags",
            "+faststart",
        ])
        .arg(&clip)
        .status()?;
    assert!(made.success());
    let made = Command::new("ffmpeg")
        .args([
            "-v",
            "error",
            "-nostdin",
            "-f",
            "lavfi",
            "-i",
            "sine=frequency=330:duration=18",
            "-c:a",
            "flac",
        ])
        .arg(&recording)
        .status()?;
    assert!(made.success());
    let original = fs::read(&clip)?;
    let audio = fs::read(&recording)?;
    for path in [&clip, &recording] {
        let mut permissions = fs::metadata(path)?.permissions();
        permissions.set_readonly(true);
        fs::set_permissions(path, permissions)?;
    }
    let poster = home.join("Lake-poster.png");
    image::RgbImage::from_pixel(48, 64, image::Rgb([132, 10, 190]))
        .save(&poster)?;
    let app = common::build_test_app_with_media_root(
        pool.clone(),
        &NoopStartupHooks,
        root.clone(),
    )
    .await?;
    let (router, state, _tempdir) = app.into_parts();
    let router = router.with_state(state.clone());
    let server = TestServer::new(router.clone())
        .map_err(|e| anyhow::anyhow!(e.to_string()))?;
    let (owner, token) =
        common::create_test_account(&server, &state, "private_owner").await?;
    let (other, viewer) =
        common::create_test_account(&server, &state, "invited").await?;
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

    // Use the same offline movie and TV references as the shared parity
    // test. Keep these roots separate from the personal source chooser.
    let libraries = feature_library::seed_feature_library(&pool).await?;
    for (id, name) in [
        (libraries.movies, "Offline films"),
        (libraries.series, "Offline TV"),
        (libraries.hidden, "Unused films"),
        (libraries.empty, "Unused library"),
    ] {
        let folder = root.join(name);
        fs::create_dir_all(&folder)?;
        sqlx::query("UPDATE libraries SET name=$1,paths=ARRAY[$2] WHERE id=$3")
            .bind(name)
            .bind(folder.to_str().unwrap())
            .bind(id)
            .execute(&pool)
            .await?;
    }
    fixture::movie_progress(&pool, owner, fixture::id(1), 125.0, 950.0, 110, 0)
        .await?;
    fixture::episode_progress(
        &pool,
        owner,
        1,
        1,
        34.0,
        600.0,
        112,
        false,
        fixture::episode(1, 1),
    )
    .await?;
    let ledger = feature_library::history(&pool, owner).await?;

    // The simple audio read surface uses a pre-existing local recording.
    let login=server.post(ferrex_core::api::routes::v1::auth::LOGIN)
        .json(&serde_json::json!({"username":"private_owner","password":"Password#123"})).await;
    login.assert_status_ok();
    let reply: serde_json::Value = login.json();
    let independent = reply["data"]["access_token"].as_str().unwrap();
    assert!(independent != token);
    let bearer = format!("Bearer {token}");
    let added = server
        .post(routes::LIBRARIES)
        .add_header(header::AUTHORIZATION, bearer.as_str())
        .add_header(VERSION_HEADER, VERSION)
        .json(&RegisterLibrary {
            name: "Sound".into(),
            family: LibraryFamily::Music,
            roots: vec!["Sound".into()],
            watch_for_changes: false,
        })
        .await;
    added.assert_status_ok();
    let library = added
        .json::<ApiResponse<CatalogReply<CatalogLibrary>>>()
        .data
        .unwrap()
        .value
        .id;
    let path = routes::SCAN.replace("{library}", &library.0.to_string());
    server
        .post(&path)
        .add_header(header::AUTHORIZATION, bearer.as_str())
        .add_header(VERSION_HEADER, VERSION)
        .await
        .assert_status_ok();
    let service = isolated_server::Running::start(
        &pool,
        &root,
        &_tempdir.path().join("test.env"),
        &token,
        true,
    )
    .await?;
    let endpoint = &service.endpoint;
    let observations = work.join("observations");
    fs::create_dir(&observations)?;
    let mut client = Command::new(test)
        .args([
            "--ignored",
            "--exact",
            "domains::ui::catalog::tests::desktop_client_catalog_trial",
            "--nocapture",
        ])
        .env("FERREX_TEST_NULL_OUTPUT", "1")
        .env("FERREX_CATALOG_OBSERVATIONS", &observations)
        .env_remove("DATABASE_URL")
        .env_remove("DATABASE_URL_ADMIN")
        .env("XDG_CONFIG_HOME", work.join("client/config"))
        .env("XDG_DATA_HOME", work.join("client/data"))
        .env("XDG_CACHE_HOME", work.join("client/cache"))
        .env("XDG_STATE_HOME", work.join("client/state"))
        .stdin(Stdio::piped())
        .spawn()?;
    // Opaque throwaway logins go only to the child's standard input.
    writeln!(
        client.stdin.take().unwrap(),
        "{endpoint} {owner} {token} {other} {viewer} {independent}"
    )?;
    let started = Instant::now();
    let mut replaced = false;
    let mut rescan = false;
    loop {
        if let Some(status) = client.try_wait()? {
            assert!(status.success(), "desktop catalog client failed");
            break;
        }
        if started.elapsed() > Duration::from_secs(160) {
            let _ = client.kill();
            let _ = client.wait();
            panic!("desktop catalog client timed out");
        }
        if !replaced {
            let saved:bool=sqlx::query_scalar("SELECT EXISTS (SELECT FROM ferrex.catalog_positions p JOIN ferrex.libraries l ON l.id=p.library_id WHERE p.account_id=$1 AND l.library_type='personal_videos' AND (p.location->>'offset_ms')::bigint>=1500)")
                .bind(owner).fetch_one(&pool).await?;
            if saved {
                let next = root.join("replacement.png");
                image::RgbImage::from_pixel(72, 64, image::Rgb([0, 155, 89]))
                    .save(&next)?;
                fs::rename(next, &poster)?;
                replaced = true;
            }
        }
        // The test owns the originals. The client can only signal that
        // the first watcher update is visible and a rescan can begin.
        if replaced && !rescan && observations.join("watcher").exists() {
            let next = root.join("rescan.png");
            image::RgbImage::from_pixel(84, 64, image::Rgb([199, 70, 0]))
                .save(&next)?;
            fs::rename(next, &poster)?;
            fs::File::create_new(observations.join("rescan"))?;
            rescan = true;
        }
        tokio::time::sleep(Duration::from_millis(120)).await;
    }
    drop(service);
    state
        .scan_control()
        .orchestrator()
        .shutdown_filesystem_watchers()
        .await;
    assert!(replaced, "desktop client never saved a decoder observation");
    assert_eq!(fs::read(clip)?, original);
    assert_eq!(fs::read(recording)?, audio);
    assert!(rescan);
    assert_eq!(image::image_dimensions(poster)?, (84, 64));
    let entries: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM ferrex.catalog_positions WHERE account_id=$1",
    )
    .bind(owner)
    .fetch_one(&pool)
    .await?;
    assert_eq!(entries, 2);
    assert_eq!(ledger, feature_library::history(&pool, owner).await?);
    Ok(())
}
