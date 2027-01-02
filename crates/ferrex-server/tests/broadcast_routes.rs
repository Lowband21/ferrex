//! Synthetic linear TV service through the real Ferrex router. Never contacts
//! an outside service. The test owns its cluster, recording folder and signal.
use anyhow::{Context, Result};
use axum::{Router, body::Body, http::StatusCode, routing::get};
use axum_test::TestServer;
use chrono::Utc;
use ferrex_core::api::{
    routes::{utils::replace_param, v1},
    types::broadcast::*,
};
use ferrex_server::infra::{
    app_state::AppState, broadcast, startup::NoopStartupHooks,
};
use serde::de::DeserializeOwned;
use serde_json::Value;
use sqlx::PgPool;
use std::{
    net::SocketAddr,
    process::Stdio,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};
use tempfile::TempDir;
use tokio::{net::TcpListener, process::Command as Process, time::sleep};
use tokio_util::{io::ReaderStream, sync::CancellationToken};
use uuid::Uuid;
#[allow(dead_code)]
#[path = "fixtures/home_rows.rs"]
mod catalog;
mod common;
#[allow(dead_code)]
#[path = "fixtures/console.rs"]
mod console;
#[path = "broadcast_routes/lineups.rs"]
mod lineups;
#[allow(dead_code)]
#[path = "fixtures/screens.rs"]
mod screens;
use ferrex_remote_core::{party::*, wire::Action};
use serde_json::json;

fn serve(app: common::TestApp) -> Result<(TestServer, AppState, TempDir)> {
    let (router, state, temp) = app.into_parts();
    let router: Router<()> = router.with_state(state.clone());
    let server = TestServer::builder()
        .http_transport()
        .build(router.into_make_service_with_connect_info::<SocketAddr>())
        .map_err(|e| anyhow::anyhow!(e.to_string()))?;
    Ok((server, state, temp))
}

fn payload<T: DeserializeOwned>(response: axum_test::TestResponse) -> T {
    response.assert_status_ok();
    let mut body: Value = response.json();
    serde_json::from_value(body["data"].take()).unwrap()
}

async fn guide(server: &TestServer, auth: &str) -> Guide {
    payload(
        server
            .get("/api/v1/live/guide")
            .add_header("authorization", auth)
            .await,
    )
}
async fn shortcuts(server: &TestServer, auth: &str) -> GuideAccess {
    let page: Guide = payload(
        server
            .get("/api/v1/live/guide?limit=0")
            .add_header("authorization", auth)
            .await,
    );
    assert!(page.channels.is_empty() && page.total == 0);
    page.access()
}
async fn recorder(server: &TestServer, auth: &str) -> Recorder {
    payload(
        server
            .get("/api/v1/live/recordings")
            .add_header("authorization", auth)
            .await,
    )
}
async fn change(server: &TestServer, auth: &str, command: Command) -> Recorder {
    payload(
        server
            .post("/api/v1/live/recordings")
            .add_header("authorization", auth)
            .json(&command)
            .await,
    )
}
async fn tune(server: &TestServer, auth: &str, target: Tune) -> Screen {
    payload(
        server
            .post("/api/v1/live/screens")
            .add_header("authorization", auth)
            .json(&target)
            .await,
    )
}
async fn collect_episode(
    server: &TestServer,
    auth: &str,
    episode: Uuid,
) -> Result<String> {
    use ferrex_core::{
        api::types::collections::*,
        types::{EpisodeID, MediaID},
    };
    let create = CreateCollectionRequest {
        title: "Weekend broadcasts".into(),
        description: None,
        kind: CollectionKind::Manual,
        source: CollectionSource::Manual,
        owner: CollectionOwner::default(),
        scope: CollectionScope::User,
        visibility: CollectionVisibility::Private,
        presentation: CollectionPresentationMode::Grid,
        media_scope: CollectionMediaScope::All,
        duplicate_policy: CollectionDuplicatePolicy::DeduplicateMedia,
        artwork: Default::default(),
        theme: Default::default(),
        provenance: None,
        rule: None,
    };
    let created: Value = payload(
        server
            .post(v1::collections::COLLECTION)
            .add_header("authorization", auth)
            .json(&create)
            .await,
    );
    let id = created["collection"]["summary"]["identity"]["id"]
        .as_str()
        .context("collection identity")?;
    let add = ManualAddCollectionItemsRequest {
        items: vec![CollectionManualAddItem {
            media_id: MediaID::Episode(EpisodeID(episode)),
            title_override: None,
            position: None,
        }],
        expected_revision: Some(0),
        duplicate_policy: None,
    };
    let ack: Value = payload(
        server
            .post(&format!("/api/v1/collections/{id}/items:manual-add"))
            .add_header("authorization", auth)
            .json(&add)
            .await,
    );
    assert_eq!(ack["results"][0]["status"], "added", "{ack}");
    Ok(format!(
        "/api/v1/collections/{id}/items?availability=available"
    ))
}

/// Exercise the decoder-facing HLS routes together, including relative segment
/// URLs and the per-screen key. Compare actual samples at two timeline points
/// without depending on a particular encoder's output bytes.
async fn first_frame(
    server: &TestServer,
    screen: &Screen,
    at: u64,
) -> Result<Vec<u8>> {
    let mut url = server
        .server_address()
        .context("loopback player")?
        .join(&screen.manifest)?;
    url.query_pairs_mut().append_pair("cursor", &at.to_string());
    let frame = tokio::time::timeout(
        Duration::from_secs(16),
        Process::new("ffmpeg")
            .kill_on_drop(true)
            .args([
                "-nostdin",
                "-v",
                "error",
                "-protocol_whitelist",
                "http,tcp",
                "-live_start_index",
                "0",
                "-probesize",
                "256k",
                "-analyzeduration",
                "600000",
                "-threads",
                "1",
                "-i",
            ])
            .arg(url.as_str())
            .args([
                "-map",
                "0:v:0",
                "-frames:v",
                "1",
                "-threads",
                "1",
                "-pix_fmt",
                "gray",
                "-f",
                "rawvideo",
                "pipe:1",
            ])
            .output(),
    )
    .await
    .context("waiting for a frame from the HLS decoder")??;
    // A decoder diagnostic could include the capability URL. Report only
    // the selected cursor and exit status.
    assert!(
        frame.status.success(),
        "decode at {at} ms: {}",
        frame.status
    );
    assert_eq!(frame.stdout.len(), 256 * 144);
    Ok(frame.stdout)
}

async fn signal() -> Body {
    let mut process = Process::new("ffmpeg")
        .kill_on_drop(true)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .args([
            "-nostdin",
            "-re",
            "-f",
            "lavfi",
            "-i",
            "testsrc2=size=256x144:rate=20",
            "-f",
            "lavfi",
            "-i",
            "anullsrc=sample_rate=48000",
            "-t",
            "150",
            "-map",
            "0:v",
            "-map",
            "1:a",
            "-c:v",
            "mpeg2video",
            "-threads",
            "1",
            "-g",
            "20",
            "-c:a",
            "mp2",
            "-f",
            "mpegts",
            "pipe:1",
        ])
        .spawn()
        .unwrap();
    let stream = process.stdout.take().unwrap();
    tokio::spawn(async move {
        let _ = process.wait().await;
    });
    Body::from_stream(ReaderStream::new(stream))
}

async fn feed(at: i64, tunes: Arc<AtomicUsize>) -> Result<String> {
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let address = format!("http://{}", listener.local_addr()?);
    let time = |delta| {
        chrono::DateTime::<Utc>::from_timestamp(at + delta, 0)
            .unwrap()
            .format("%Y%m%d%H%M%S +0000")
            .to_string()
    };
    let mut guide = String::from(
        r#"<tv><channel id="a"><display-name>Local</display-name></channel>"#,
    );
    // Exercise the default resume policy on a real capture. At least
    // thirty seconds must have played with a full minute still to go.
    for (i, start, end) in [(0, 0, 108), (1, 111, 130), (1, 133, 155)] {
        guide.push_str(&format!(r#"<programme channel="a" start="{}" stop="{}"><title>Harbour</title><sub-title>Report {i}</sub-title><category>Documentary</category><new/><episode-num system="xmltv_ns">0.{i}.</episode-num></programme>"#,time(start),time(end)));
    }
    guide.push_str(&format!(r#"<programme channel="a" start="{}" stop="{}"><title>Coastal birds</title><desc>Local species</desc><category>Nature</category></programme>"#,time(3*86400),time(3*86400+1800)));
    guide.push_str("</tv>");
    let app=Router::new()
        .route("/channels",get(||async{"#EXTM3U\n#EXTINF:-1 tvg-id=\"a\",Local\n/one\n#EXTINF:-1 tvg-id=\"b\",Extra\n/two\n"}))
        .route("/guide",get(move||{let xml=guide.clone();async move{xml}}))
        .route("/one",get(move||{tunes.fetch_add(1,Ordering::Relaxed);signal()}))
        .route("/two",get(signal));
    tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    Ok(address)
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
#[ignore = "requires disposable PostgreSQL, FFmpeg and real time for two short broadcasts"]
async fn schedules_survive_restart_and_record_without_a_player(
    pool: PgPool,
) -> Result<()> {
    let (server, state, temp) = serve(
        common::build_test_app_with_hooks(pool.clone(), &NoopStartupHooks)
            .await?,
    )?;
    let (owner, token) =
        common::create_test_account(&server, &state, "anna").await?;
    let (other, outsider) =
        common::create_test_account(&server, &state, "other_viewer").await?;
    common::give_role(&state, owner, "admin").await?;
    common::give_role(&state, other, "user").await?;
    let (viewer, read_login) =
        common::create_test_account(&server, &state, "household").await?;
    common::give_role(&state, viewer, "user").await?;
    let household = format!("Bearer {read_login}");
    let auth = format!("Bearer {token}");
    let denied = format!("Bearer {outsider}");
    let shows = Uuid::new_v4();
    sqlx::query("INSERT INTO libraries(id,name,library_type,paths) VALUES($1,'Shows','tvshows',ARRAY['/media/tv'])")
        .bind(shows).execute(&pool).await?;
    let disabled = guide(&server, &auth).await;
    assert_eq!(shortcuts(&server, &auth).await, GuideAccess::None);
    assert!(
        !disabled.initializing
            && disabled.sources.is_empty()
            && disabled.channels.is_empty()
    );
    std::fs::create_dir_all(state.settings_store().home())?;
    use ferrex_console::broadcast::{
        ACTIVATE, Activate, Change, Field, SETUP, Setup,
    };
    let stop = CancellationToken::new();
    let runner = broadcast::start(&state, stop.clone())
        .await
        .context("recorder supervisor")?;
    server
        .get(SETUP)
        .add_header("authorization", denied.as_str())
        .await
        .assert_status(StatusCode::FORBIDDEN);
    let original: Setup = payload(
        server
            .get(SETUP)
            .add_header("authorization", auth.as_str())
            .await,
    );
    assert!(!original.configured);
    assert!(original.libraries.iter().any(|item| item.id == shows));
    let mut storage = original.storage;
    storage
        .values
        .insert(Field::Directory, temp.path().display().to_string());
    storage.values.insert(Field::Reserve, "16".into());
    let settings = Change {
        revision: original.revision,
        form: storage,
        remove: false,
    };
    server
        .put(SETUP)
        .add_header("authorization", denied.as_str())
        .json(&settings)
        .await
        .assert_status(StatusCode::FORBIDDEN);
    let setup: Setup = payload(
        server
            .put(SETUP)
            .add_header("authorization", auth.as_str())
            .json(&settings)
            .await,
    );
    assert!(setup.configured && setup.restart);
    let storage_revision = Activate {
        revision: setup.revision.clone(),
    };
    server
        .post(ACTIVATE)
        .add_header("authorization", denied.as_str())
        .json(&storage_revision)
        .await
        .assert_status(StatusCode::FORBIDDEN);
    let applied: Setup = payload(
        server
            .post(ACTIVATE)
            .add_header("authorization", auth.as_str())
            .json(&storage_revision)
            .await,
    );
    assert!(!applied.restart && applied.sources.is_empty());
    server
        .put(SETUP)
        .add_header("authorization", auth.as_str())
        .json(&settings)
        .await
        .assert_status(StatusCode::CONFLICT);
    let tunes = Arc::new(AtomicUsize::new(0));
    let at = Utc::now().timestamp() + 13;
    let address = feed(at, tunes.clone()).await?;
    let mut playlist = ferrex_console::broadcast::Form::new(
        ferrex_console::broadcast::Kind::Playlist,
        None,
    );
    playlist.values.extend([
        (Field::Name, "Local".into()),
        (Field::Location, format!("{address}/channels")),
        (Field::Guide, format!("{address}/guide")),
        (Field::Streams, "1".into()),
        (Field::Convert, "true".into()),
    ]);
    let access = playlist.access.as_mut().unwrap();
    access.viewers.extend([owner, viewer]);
    access.recorders = Some([owner].into());
    let change_source = Change {
        revision: setup.revision,
        form: playlist,
        remove: false,
    };
    let setup: Setup = payload(
        server
            .put(SETUP)
            .add_header("authorization", auth.as_str())
            .json(&change_source)
            .await,
    );
    assert_eq!(setup.sources.len(), 1);
    assert!(!serde_json::to_string(&setup)?.contains(&address));
    server
        .post(ACTIVATE)
        .add_header("authorization", auth.as_str())
        .json(&storage_revision)
        .await
        .assert_status(StatusCode::CONFLICT);
    let source_revision = Activate {
        revision: setup.revision,
    };
    let applied: Setup = payload(
        server
            .post(ACTIVATE)
            .add_header("authorization", auth.as_str())
            .json(&source_revision)
            .await,
    );
    assert!(!applied.restart);
    let guide_ready = tokio::time::timeout(Duration::from_secs(6), async {
        loop {
            let g = guide(&server, &auth).await;
            if g.total == 2
                && g.channels.iter().any(|s| !s.programmes.is_empty())
            {
                return g;
            }
            sleep(Duration::from_millis(150)).await;
        }
    })
    .await?;
    assert!(!serde_json::to_string(&guide_ready)?.contains(&address));
    let setup: Setup = payload(
        server
            .get(SETUP)
            .add_header("authorization", auth.as_str())
            .await,
    );
    assert!(!setup.restart);
    assert!(setup.sources[0].status.starts_with("2 channels"));
    assert!(setup.sources[0].status.contains("with listings"));
    assert!(!serde_json::to_string(&setup)?.contains(&address));
    assert_eq!(guide(&server, &denied).await.total, 0);
    assert_eq!(shortcuts(&server, &denied).await, GuideAccess::None);
    assert_eq!(shortcuts(&server, &auth).await, GuideAccess::Live);
    assert_eq!(shortcuts(&server, &household).await, GuideAccess::Live);
    let local = guide_ready
        .channels
        .iter()
        .find(|s| s.name == "Local")
        .context("Local channel")?;
    let other_channel = guide_ready
        .channels
        .iter()
        .find(|s| s.id != local.id)
        .unwrap()
        .id;
    let channel = local.id;
    assert_eq!(local.programmes.len(), 3);
    use ferrex_console::broadcast::{Choice, LOOKUP, Lookup};
    let query = Lookup {
        source: setup.sources[0].form.source.clone().unwrap(),
        account: false,
        query: "loc".into(),
    };
    server
        .post(LOOKUP)
        .add_header("authorization", denied.as_str())
        .json(&query)
        .await
        .assert_status(StatusCode::FORBIDDEN);
    let found: Vec<Choice> = payload(
        server
            .post(LOOKUP)
            .add_header("authorization", auth.as_str())
            .json(&query)
            .await,
    );
    assert_eq!(found.len(), 1);
    assert!(
        found[0].listed
            && found[0].id == local.id
            && found[0].label.contains("Local")
    );
    assert!(!serde_json::to_string(&found)?.contains(&address));
    let search: Guide = payload(
        server
            .get("/api/v1/live/guide?q=birds")
            .add_header("authorization", auth.as_str())
            .await,
    );
    assert_eq!(search.end - search.start, 7 * 86400);
    assert_eq!(search.total, 1);
    assert_eq!(search.channels[0].programmes.len(), 1);
    assert_eq!(search.channels[0].programmes[0].title, "Coastal birds");
    let by_name: Guide = payload(
        server
            .get("/api/v1/live/guide?q=local")
            .add_header("authorization", auth.as_str())
            .await,
    );
    assert_eq!(
        by_name.channels[0].programmes,
        search.channels[0].programmes
    );
    let limited: Guide = payload(
        server
            .get(&format!("/api/v1/live/guide?q=birds&start={at}"))
            .add_header("authorization", auth.as_str())
            .await,
    );
    assert_eq!(limited.total, 0);
    let pin = |id, favourite, hidden| Command::Preference {
        channel: id,
        preference: Preference {
            favourite,
            hidden,
            order: Some(1),
        },
    };
    change(&server, &auth, pin(channel, true, false)).await;
    change(&server, &auth, pin(other_channel, false, true)).await;
    assert_eq!(guide(&server, &auth).await.total, 1);
    let personal: Guide = payload(
        server
            .get("/api/v1/live/guide?show_hidden=true")
            .add_header("authorization", auth.as_str())
            .await,
    );
    assert!(personal.channels[0].hidden);
    assert_eq!(personal.channels[0].id, other_channel);
    assert_eq!(personal.channels[1].order, Some(2));
    change(&server, &auth, pin(other_channel, false, false)).await;
    let favourites: Guide = payload(
        server
            .get("/api/v1/live/guide?favourites=true")
            .add_header("authorization", auth.as_str())
            .await,
    );
    assert_eq!(favourites.total, 1);
    assert_eq!(favourites.channels[0].id, channel);
    let shown = AirTime::from(&local.programmes[0]);
    let schedule = Command::Schedule {
        expected_airing: Some(shown.clone()),
        request: Uuid::new_v4(),
        channel,
        schedule: Schedule::Series {
            programme: local.programmes[0].id,
            new_only: true,
        },
        options: Options {
            priority: 5,
            keep_latest: Some(3),
            ..Default::default()
        },
    };
    // Slot IDs survive an episode correction at the same station and time.
    // Reject the stale draft before consuming its idempotency key.
    let mut corrected = shown;
    corrected.episode = Some(corrected.episode.unwrap_or(0).wrapping_add(1));
    let mut stale = schedule.clone();
    if let Command::Schedule {
        expected_airing, ..
    } = &mut stale
    {
        *expected_airing = Some(corrected);
    }
    server
        .post("/api/v1/live/recordings")
        .add_header("authorization", auth.as_str())
        .json(&stale)
        .await
        .assert_status(StatusCode::CONFLICT);
    let planned = change(&server, &auth, schedule.clone()).await;
    assert_eq!(planned.recordings.len(), 2, "duplicate episode suppressed");
    let same = change(&server, &auth, schedule).await;
    assert_eq!(same.recordings, planned.recordings);
    assert_eq!(planned.saved_rule, Some(planned.recordings[0].rule));
    assert_eq!(same.saved_rule, planned.saved_rule);
    assert!(recorder(&server, &auth).await.saved_rule.is_none());
    let first = planned.recordings[0].id;
    let protection = |protected| Command::Protect {
        recording: first,
        protected,
    };
    let marked = change(&server, &auth, protection(true)).await;
    assert!(
        marked
            .recordings
            .iter()
            .any(|row| row.id == first && row.protected)
    );
    let collision = change(
        &server,
        &auth,
        Command::Schedule {
            expected_airing: None,
            request: Uuid::new_v4(),
            channel: other_channel,
            schedule: Schedule::Timer {
                start: at,
                end: at + 15,
                title: "Other".into(),
                weekdays: vec![],
                zone: None,
            },
            options: Options::default(),
        },
    )
    .await;
    let losing = collision
        .recordings
        .iter()
        .find(|j| j.status == Status::Conflict)
        .context("forecast conflict")?;
    assert_eq!(losing.channel, other_channel);
    assert_eq!(losing.overlaps, vec![first]);
    assert!(collision.choices.is_empty(), "protected airing");
    let offered = change(&server, &auth, protection(false)).await;
    let choice = *offered.choices.first().context("personal airing choice")?;
    assert_eq!((choice.record.id, choice.skip.id), (losing.id, first));
    let choose = Command::RecordInstead { choice };
    change(&server, &auth, protection(true)).await;
    server
        .post("/api/v1/live/recordings")
        .add_header("authorization", auth.as_str())
        .json(&choose)
        .await
        .assert_status(StatusCode::CONFLICT);
    let original = change(&server, &auth, protection(false)).await;
    let picked = change(&server, &auth, choose).await;
    assert_eq!(picked.rules, original.rules);
    assert!(picked.choices.is_empty());
    assert!(
        picked
            .recordings
            .iter()
            .any(|j| j.id == losing.id && j.status == Status::Upcoming)
    );
    assert!(
        picked
            .recordings
            .iter()
            .any(|j| j.id == first && j.status == Status::Cancelled)
    );
    let corrected =
        change(&server, &auth, Command::CancelRule { rule: losing.rule }).await;
    assert!(
        !corrected
            .recordings
            .iter()
            .any(|j| j.status == Status::Conflict)
    );
    assert!(corrected.destinations.is_empty());
    change(&server, &auth, Command::Retry { recording: first }).await;
    let restored = change(&server, &auth, protection(true)).await;
    assert!(
        restored.recordings.iter().any(|j| j.id == first
            && j.status == Status::Upcoming
            && j.protected)
    );
    let mut resize = setup.storage;
    resize.values.insert(Field::Quota, "117".into());
    let resize = Change {
        revision: setup.revision,
        form: resize,
        remove: false,
    };
    let staged: Setup = payload(
        server
            .put(SETUP)
            .add_header("authorization", auth.as_str())
            .json(&resize)
            .await,
    );
    assert!(staged.restart);
    let resize_revision = Activate {
        revision: staged.revision,
    };
    server
        .post(ACTIVATE)
        .add_header("authorization", auth.as_str())
        .json(&resize_revision)
        .await
        .assert_status(StatusCode::CONFLICT);
    assert_eq!(guide(&server, &auth).await.total, 2);
    stop.cancel();
    runner.await?;
    drop(server);
    drop(state);
    assert_eq!(tunes.load(Ordering::Relaxed), 0);

    // New app and router. Nobody tunes the channel to start the capture.
    let app =
        common::build_test_app_again(pool.clone(), &NoopStartupHooks, temp)
            .await?;
    let console = console::Console::start(&pool, app).await?;
    let (server, state) = (&console.server, &console.state);
    let stop = CancellationToken::new();
    let runner = broadcast::start(state, stop.clone())
        .await
        .context("recorder restart")?;
    sleep(Duration::from_secs(
        (at + 7 - Utc::now().timestamp()).max(0) as u64,
    ))
    .await;
    assert_eq!(tunes.load(Ordering::Relaxed), 1);
    let restored = guide(server, &auth).await;
    assert_eq!(restored.channels[0].id, other_channel);
    assert!(restored.channels[1].favourite);
    let active = recorder(server, &auth).await;
    assert!(
        active.recordings.iter().any(|r| r.id == first
            && r.status == Status::Recording
            && r.protected),
        "{active:?}"
    );
    // A view-only account sees the station, without learning about a
    // personal booking until it is published in a library they can read.
    let access = guide(server, &household).await;
    assert!(!access.sources[0].can_record);
    let before = recorder(server, &household).await;
    assert!(before.rules.is_empty() && before.recordings.is_empty());
    let restricted = recorder(server, &denied).await;
    assert!(restricted.recordings.is_empty());
    assert_eq!(restricted.storage, Storage::default());
    let target = Tune::Recording { recording: first };
    server
        .post("/api/v1/live/screens")
        .add_header("authorization", denied.as_str())
        .json(&target)
        .await
        .assert_status(StatusCode::NOT_FOUND);
    let screen = tune(server, &auth, target).await;
    assert!(screen.start_at_beginning);
    let list = server.get(&screen.manifest).await;
    list.assert_status_ok();
    let text = list.text();
    assert!(text.contains("#EXT-X-PLAYLIST-TYPE:EVENT"));
    let first_uri = text
        .lines()
        .find(|s| s.starts_with("0.ts?"))
        .context("beginning of growing recording")?;
    let segment = format!("{ROOT}/screens/{}/{first_uri}", screen.id);
    let result = server.get(&segment).await;
    result.assert_status_ok();
    assert_eq!(result.as_bytes().first(), Some(&0x47));
    // Check the growing HTTP response independently of the metadata that
    // the server will eventually attach to the completed Matroska file.
    let sample = TempDir::new()?;
    let part = sample.path().join("beginning.ts");
    tokio::fs::write(&part, result.as_bytes()).await?;
    let decoded = Process::new("ffprobe")
        .args([
            "-v",
            "error",
            "-count_frames",
            "-show_entries",
            "stream=codec_name,codec_type,nb_read_frames",
            "-of",
            "json",
        ])
        .arg(&part)
        .output()
        .await?;
    assert!(
        decoded.status.success(),
        "{}",
        String::from_utf8_lossy(&decoded.stderr)
    );
    let report: Value = serde_json::from_slice(&decoded.stdout)?;
    let tracks = report["streams"]
        .as_array()
        .context("tracks in first segment")?;
    for (kind, codec) in [("audio", "aac"), ("video", "h264")] {
        assert!(
            tracks.iter().any(|track| {
                track["codec_type"] == kind
                    && track["codec_name"] == codec
                    && track["nb_read_frames"]
                        .as_str()
                        .and_then(|s| s.parse::<u64>().ok())
                        .is_some_and(|frames| frames > 1)
            }),
            "Missing decoded {kind}: {tracks:?}"
        );
    }
    let from_start = first_frame(server, &screen, 0).await?;
    let live = tune(server, &auth, Tune::Channel { channel }).await;
    assert_eq!(tunes.load(Ordering::Relaxed), 1);
    server
        .get(&segment)
        .await
        .assert_status(StatusCode::NOT_FOUND);
    let playlist =
        |cursor: u64| server.get(&format!("{}&cursor={cursor}", live.manifest));
    let media_sequence = |body: &str| -> Result<u64> {
        Ok(body
            .lines()
            .find_map(|line| line.strip_prefix("#EXT-X-MEDIA-SEQUENCE:"))
            .context("playlist sequence")?
            .parse()?)
    };
    let initial = playlist(0).await;
    initial.assert_status_ok();
    let beginning = media_sequence(&initial.text())?;
    let edge = tokio::time::timeout(Duration::from_secs(20), async {
        loop {
            let response = playlist(u64::MAX).await;
            response.assert_status_ok();
            let sequence = media_sequence(&response.text()).unwrap();
            if sequence > beginning {
                break sequence;
            }
            sleep(Duration::from_millis(300)).await;
        }
    })
    .await
    .context("advancing live edge")?;
    assert_eq!(media_sequence(&playlist(0).await.text())?, beginning);
    assert!(media_sequence(&playlist(u64::MAX).await.text())? >= edge);
    let rewound = first_frame(server, &live, 0).await?;
    let latest = first_frame(server, &live, u64::MAX).await?;
    assert!(
        from_start == rewound,
        "rewind did not reach the first recorded frame"
    );
    assert!(rewound != latest, "jump to live returned the old picture");

    let path = format!("{ROOT}/screens/{}", live.id);
    let reception: Reception = payload(
        server
            .post(&path)
            .add_header("authorization", auth.as_str())
            .await,
    );
    assert!(reception.duration_ms >= 2000);
    let live_labels =
        reception.air.context("Now and next on an active screen")?;
    assert_eq!(live_labels.channel, channel);
    assert!(live_labels.can_record);
    assert_ne!(live_labels.own_recording, Some(false));
    assert!(
        live_labels
            .listings
            .iter()
            .any(|item| item.title == planned.recordings[0].programme.title
                && item.start <= live_labels.now
                && item.end > live_labels.now)
    );
    // A recording also holds this tune. A refused switch must not stop
    // either consumer or consume the only upstream a second time.
    server
        .post("/api/v1/live/screens")
        .add_header("authorization", auth.as_str())
        .json(&Tune::Channel {
            channel: other_channel,
        })
        .await
        .assert_status(StatusCode::CONFLICT);
    server.get(&live.manifest).await.assert_status_ok();
    assert_eq!(tunes.load(Ordering::Relaxed), 1);
    server
        .delete(&path)
        .add_header("authorization", auth.as_str())
        .await
        .assert_status(StatusCode::NO_CONTENT);
    server
        .get(&live.manifest)
        .await
        .assert_status(StatusCode::NOT_FOUND);
    // Stop watching the first episode before it has a file. A renewal
    // supplies one position and the last close supersedes it. The server
    // must not count decoder prefetch or the rejected viewer's clock.
    let growing = tune(server, &auth, target).await;
    let path = format!("{ROOT}/screens/{}", growing.id);
    sleep(Duration::from_secs(
        (at + 46 - Utc::now().timestamp()).max(0) as u64,
    ))
    .await;
    tokio::time::timeout(Duration::from_secs(22), async {
        loop {
            let on_air: Reception = payload(
                server
                    .post(&format!("{path}?position_ms=32000"))
                    .add_header("authorization", auth.as_str())
                    .await,
            );
            assert!(on_air.air.is_none(), "a recording has no live actions");
            if on_air.duration_ms >= 36_000 {
                break;
            }
            sleep(Duration::from_millis(750)).await;
        }
    })
    .await
    .context("enough captured media for an ordinary resume")?;
    server
        .post(&format!("{path}?position_ms=40000"))
        .add_header("authorization", household.as_str())
        .await
        .assert_status(StatusCode::NOT_FOUND);
    server
        .delete(&format!("{path}?position_ms=36000"))
        .add_header("authorization", auth.as_str())
        .await
        .assert_status(StatusCode::NO_CONTENT);
    server
        .post(&format!("{path}?position_ms=3000"))
        .add_header("authorization", auth.as_str())
        .await
        .assert_status(StatusCode::NOT_FOUND);
    assert_eq!(tunes.load(Ordering::Relaxed), 1);

    // Leave the entire subsequent episode unattended.
    sleep(Duration::from_secs(
        (at + 131 - Utc::now().timestamp()).max(0) as u64,
    ))
    .await;
    let saved = tokio::time::timeout(Duration::from_secs(24), async {
        loop {
            let saved = recorder(server, &auth).await;
            if !saved.recordings.iter().any(|j| {
                matches!(
                    j.status,
                    Status::Recording | Status::Finalizing | Status::Upcoming
                )
            }) {
                break saved;
            }
            sleep(Duration::from_millis(300)).await;
        }
    })
    .await?;
    assert_eq!(tunes.load(Ordering::Relaxed), 2);
    let episodes = saved
        .recordings
        .iter()
        .filter(|j| j.status == Status::Completed)
        .collect::<Vec<_>>();
    assert_eq!(episodes.len(), 2, "{saved:?}");
    // Protection follows just the chosen airing across restart and
    // publication. Removing it must leave both watch identities intact.
    assert!(episodes.iter().all(|e| e.protected == (e.id == first)));
    let available = recorder(server, &household).await;
    assert!(available.rules.is_empty() && available.destinations.is_empty());
    assert_eq!(available.recordings.len(), 2);
    assert_eq!(available.shelf.len(), 1);
    let family = &available.shelf[0];
    assert_eq!(family.editions.len(), 2);
    assert_eq!(family.lead, first);
    assert!(
        family
            .editions
            .iter()
            .all(|m| { m.position_ms == 0 && !m.resume && !m.watched })
    );
    for item in &available.recordings {
        assert!(item.shared && item.rule.is_nil() && !item.protected);
        assert!(item.overlaps.is_empty() && item.problem.is_none());
        assert!(
            episodes
                .iter()
                .any(|e| e.id == item.id && e.media == item.media)
        );
    }
    for command in [protection(false), Command::Delete { recording: first }] {
        server
            .post(&format!("{ROOT}/recordings"))
            .add_header("authorization", household.as_str())
            .json(&command)
            .await
            .assert_status(StatusCode::NOT_FOUND);
    }
    let private = recorder(server, &denied).await;
    assert!(private.recordings.is_empty() && private.shelf.is_empty());
    let unmarked = change(server, &auth, protection(false)).await;
    assert!(episodes.iter().all(|e| {
        unmarked
            .recordings
            .iter()
            .any(|u| u.id == e.id && !u.protected && u.media == e.media)
    }));
    for episode in &episodes {
        assert!(
            episode.duration_ms
                >= if episode.id == first { 105_000 } else { 16_000 },
            "Capture was truncated: {episode:?}"
        );
    }
    let published = episodes
        .iter()
        .find(|j| j.id == first)
        .unwrap()
        .media
        .unwrap();
    assert!(published.series.is_some());
    let technical: Value = sqlx::query_scalar(
        "SELECT technical_metadata FROM ferrex.media_files WHERE id=$1",
    )
    .bind(published.file)
    .fetch_one(&pool)
    .await?;
    assert_eq!(technical["broadcast"]["recording"], json!(first));
    let metadata: ferrex_model::MediaFileMetadata =
        serde_json::from_value(technical)?;
    assert!(metadata.file_size > 0);
    assert_eq!((metadata.width, metadata.height), (Some(256), Some(144)));
    // The console explicitly enabled conversion of the MPEG-2/MP2 source.
    assert_eq!(metadata.video_codec.as_deref(), Some("h264"));
    assert_eq!(metadata.audio_codec.as_deref(), Some("aac"));
    catalog::refresh(&pool).await?;
    // A guide category participates in ordinary Browse and collection
    // filtering, including for local series without a metadata provider.
    let documentary: ferrex_core::api::types::catalog_indices::AllLibraryIndicesResponse =
        payload(
            server.post(v1::libraries::ALL_INDICES)
                .add_header("authorization", auth.as_str())
                .json(&json!({
                    "schema_version":1,"request_id":Uuid::now_v7(),
                    "filters":{"genres":["Documentary"],"sort":"title","order":"ascending"},
                    "expected":null
                }))
                .await,
        );
    assert_eq!(documentary.items.len(), 1);
    assert_eq!(
        documentary.items[0].media_id,
        ferrex_model::MediaID::Series(ferrex_model::SeriesID(
            published.series.unwrap()
        ))
    );
    let search:Value=payload(server.post(v1::media::SEARCH).add_header("authorization",auth.as_str())
        .json(&json!({"text":"Harbour","fields":["title"],"group_type":"series","page_size":5})).await);
    assert_eq!(
        search["groups"][0]["card"]["media_id"],
        json!({"Series":published.series}),
        "{search}"
    );
    let second = episodes
        .iter()
        .find(|j| j.id != first)
        .unwrap()
        .media
        .unwrap();
    assert_eq!(second.series, published.series);
    let ticket_path = replace_param(
        v1::stream::PLAYBACK_TICKET,
        "{id}",
        published.file.to_string(),
    );
    let unauthorised = server
        .get(&ticket_path)
        .add_header("authorization", denied.as_str())
        .await;
    assert!(unauthorised.status_code().is_client_error());
    server
        .get(&ticket_path)
        .add_header("authorization", household.as_str())
        .await
        .assert_status_ok();
    let ticket: Value = payload(
        server
            .get(&ticket_path)
            .add_header("authorization", auth.as_str())
            .await,
    );
    let playback = ticket["access_token"]
        .as_str()
        .context("normal playback ticket")?;
    let stream =
        replace_param(v1::stream::PLAY, "{id}", published.file.to_string());
    let data = server
        .get(&stream)
        .add_header("authorization", format!("Bearer {playback}"))
        .add_header("range", "bytes=0-3")
        .await;
    data.assert_status(StatusCode::PARTIAL_CONTENT);
    assert_eq!(data.as_bytes().as_ref(), &[0x1a, 0x45, 0xdf, 0xa3]);
    // The next cleanup cycle sees this original being played. Lowering
    // the episode limit must leave both this and the newest episode alone.
    let rule = planned.recordings[0].rule;
    let retention = |count| Command::Revise {
        rule,
        options: Options {
            priority: 5,
            keep_latest: Some(count),
            ..Default::default()
        },
        new_only: None,
    };
    change(server, &auth, retention(1)).await;
    sleep(Duration::from_millis(1250)).await;
    let while_watching = recorder(server, &auth).await;
    assert_eq!(
        while_watching
            .recordings
            .iter()
            .filter(|r| r.rule == rule
                && !r.protected
                && r.status == Status::Completed)
            .count(),
        2,
        "{while_watching:?}"
    );
    change(server, &auth, retention(3)).await;
    // A second device resolves the ordinary episode, including its next
    // episode, without knowing the recording service exists.
    let phone = screens::device_login(&console, "anna").await?;
    let collection = collect_episode(server, &auth, first).await?;
    let members = || {
        server
            .get(&collection)
            .add_header("authorization", phone.as_str())
    };
    let items: Value = payload(members().await);
    assert_eq!(items["items"].as_array().unwrap().len(), 1, "{items}");
    assert!(items["items"][0].to_string().contains(&first.to_string()));
    let duration = episodes.iter().find(|r| r.id == first).unwrap().duration_ms
        as f64
        / 1000.0;
    let report = |position: f64| {
        server.post(v1::watch::UPDATE_PROGRESS)
        .add_header("authorization",auth.as_str())
        .json(&json!({"media_id":published.file,"position":position,"duration":duration}))
    };
    let resume = || {
        server
            .get(v1::watch::CONTINUE)
            .add_header("authorization", phone.as_str())
    };
    // No ordinary progress write has been made for this edition.
    assert_eq!(sqlx::query_scalar::<_,f32>(
        "SELECT position FROM user_watch_progress WHERE user_id=$1 AND media_uuid=$2"
    ).bind(owner).bind(first).fetch_one(&pool).await?, 36.);
    let progress: Value = payload(resume().await);
    assert_eq!(progress[0]["media_id"], json!(first), "{progress}");
    assert_eq!(progress[0]["action_hint"], "resume");
    let personal = recorder(server, &phone).await;
    let card = &personal.shelf[0];
    assert_eq!(card.lead, first);
    let mark = card.editions.iter().find(|m| m.id == first).unwrap();
    assert!(mark.resume && !mark.watched, "{mark:?}");
    assert_eq!(mark.position_ms, 36_000);
    assert_eq!(recorder(server, &household).await.shelf[0], *family);
    report(duration).await.assert_status(StatusCode::NO_CONTENT);
    let next: Value = payload(resume().await);
    assert_eq!(next[0]["media_id"], json!(second.item), "{next}");
    assert_eq!(next[0]["action_hint"], "next_episode");
    let finished = recorder(server, &phone).await;
    let card = &finished.shelf[0];
    assert_eq!(card.lead, second.item);
    let played = card.editions.iter().find(|m| m.id == first).unwrap();
    assert!(played.watched && !played.resume, "{played:?}");
    let watched = replace_param(
        v1::watch::EPISODE_WATCHED,
        "{media_id}",
        published.file.to_string(),
    );
    server
        .delete(&watched)
        .add_header("authorization", auth.as_str())
        .await
        .assert_status(StatusCode::NO_CONTENT);
    report(36.).await.assert_status(StatusCode::NO_CONTENT);
    server
        .post("/api/v1/live/recordings")
        .add_header("authorization", auth.as_str())
        .json(&Command::Retain {
            recording: first,
            library: shows,
        })
        .await
        .assert_status(StatusCode::CONFLICT);
    sqlx::query("UPDATE account_content_policies SET all_libraries=false WHERE account_id=$1").bind(other).execute(&pool).await?;
    let filed = change(
        server,
        &auth,
        Command::Retain {
            recording: first,
            library: shows,
        },
    )
    .await;
    let kept = filed.recordings.iter().find(|j| j.id == first).unwrap();
    assert!(kept.permanent);
    let retained = kept.media.context("filed episode")?;
    assert_eq!(retained.library, shows);
    assert_eq!(retained.file, published.file);
    assert_eq!(retained.item, published.item);
    let edition = filed
        .shelf
        .iter()
        .flat_map(|g| &g.editions)
        .find(|e| e.id == first)
        .context("filed episode on the recording shelf")?;
    assert!(edition.resume && !edition.watched);
    assert_eq!(edition.position_ms, 36_000);
    server
        .post("/api/v1/live/recordings")
        .add_header("authorization", auth.as_str())
        .json(&Command::Delete { recording: first })
        .await
        .assert_status(StatusCode::CONFLICT);
    catalog::refresh(&pool).await?;
    // The two editions still use the recording disk. Only the original
    // source library should be managed by the recorder in the console.
    let inventory: ferrex_console::libraries::Libraries = payload(
        server
            .get(ferrex_console::libraries::LIBRARIES)
            .add_header("authorization", auth.as_str())
            .await,
    );
    let original = inventory
        .all
        .iter()
        .find(|l| l.id == published.library)
        .context("recordings in the console")?;
    let destination = inventory
        .all
        .iter()
        .find(|l| l.id == shows)
        .context("destination in the console")?;
    assert!(
        original.recordings
            && original.folders.is_empty()
            && original.bytes > 0
    );
    assert!(
        !destination.recordings
            && destination.bytes >= kept.bytes
            && kept.bytes > 0
    );
    let kept_items: Value = payload(members().await);
    assert_eq!(
        kept_items["items"].as_array().unwrap().len(),
        1,
        "{kept_items}"
    );
    assert!(
        kept_items["items"][0]
            .to_string()
            .contains(&first.to_string())
    );
    let after: Value = payload(resume().await);
    assert!(
        after
            .as_array()
            .unwrap()
            .iter()
            .any(|item| item["media_id"] == json!(first)
                && item["position"].as_f64() == Some(36.)
                && item["action_hint"] == "resume"),
        "{after}"
    );

    // A disconnected source can still serve all its saved editions. No
    // guide or channel is advertised while only recordings are enabled.
    let setup: Setup = payload(
        server
            .get(SETUP)
            .add_header("authorization", auth.as_str())
            .await,
    );
    let mut form = setup.sources[0].form.clone();
    form.values.insert(Field::RecordingsOnly, "true".into());
    let paused: Setup = payload(
        server
            .put(SETUP)
            .add_header("authorization", auth.as_str())
            .json(&Change {
                form,
                revision: setup.revision,
                remove: false,
            })
            .await,
    );
    let archived: Setup = payload(
        server
            .post(ACTIVATE)
            .add_header("authorization", auth.as_str())
            .json(&Activate {
                revision: paused.revision,
            })
            .await,
    );
    assert!(archived.sources[0].status.contains("Recordings only"));
    let empty = guide(server, &auth).await;
    assert!(
        !empty.initializing
            && empty.channels.is_empty()
            && empty.sources.is_empty()
    );
    assert!(empty.recordings_available);
    assert_eq!(shortcuts(server, &auth).await, GuideAccess::Recordings);
    let shared = recorder(server, &household).await;
    assert_eq!(
        shared.recordings.len(),
        1,
        "filed editions leave the shared recorder"
    );
    assert_eq!(shared.recordings[0].media, Some(second));
    sqlx::query("UPDATE account_content_policies SET all_libraries=false, revision=revision+1 WHERE account_id=$1")
        .bind(viewer).execute(&pool).await?;
    assert!(recorder(server, &household).await.recordings.is_empty());
    assert_eq!(shortcuts(server, &household).await, GuideAccess::None);
    assert!(
        recorder(server, &auth)
            .await
            .recordings
            .iter()
            .any(|r| r.media == Some(second))
    );
    assert_eq!(tunes.load(Ordering::Relaxed), 2);
    let mut host =
        screens::Screen::connect(&console, "anna", PARTY_VERSION).await?;
    let mut guest =
        screens::Screen::connect(&console, "anna", PARTY_VERSION).await?;
    host.request(PartyRequest::Create {
        target: PartyTarget {
            item: published.item,
            file: published.file,
            episode: true,
        },
        position_us: 36_000_000,
        shared: false,
    })
    .await?;
    let initial = host.snapshot(|_| true).await?;
    let room = initial.room;
    guest.request(PartyRequest::JoinOwn { room }).await?;
    let both = guest.snapshot(|s| s.members.len() == 2).await?;
    assert_eq!(both.media.as_ref().unwrap().file, published.file);
    for screen in [&mut host, &mut guest] {
        screen
            .request(PartyRequest::Report {
                room,
                revision: both.revision,
                health: PartyHealth::Ready,
            })
            .await?;
    }
    let ready = host
        .snapshot(|s| {
            s.members.len() == 2
                && s.members.iter().all(|m| m.health == PartyHealth::Ready)
        })
        .await?;
    host.request(PartyRequest::Control {
        room,
        revision: ready.revision,
        action: Action::Play,
    })
    .await?;
    let sync = guest.snapshot(|s| s.timeline.rate_ppm > 0).await?;
    assert_eq!(sync.timeline.position_us, edition.position_ms * 1000);
    // The optional two-decoder test consumes exactly what the second login
    // can play after filing. No server paths, session or ticket leave here.
    if let Some(folder) = std::env::var_os("FERREX_TEST_FILED_EPISODE") {
        let folder = std::path::PathBuf::from(folder);
        std::fs::create_dir(&folder)?;
        let access: Value = payload(
            server
                .get(&ticket_path)
                .add_header("authorization", phone.as_str())
                .await,
        );
        let token =
            access["access_token"].as_str().context("filed playback")?;
        let video = server
            .get(&stream)
            .add_header("authorization", format!("Bearer {token}"))
            .await;
        video.assert_status_ok();
        assert_eq!(video.as_bytes().len() as u64, kept.bytes);
        std::fs::write(folder.join("episode.mkv"), video.as_bytes())?;
        std::fs::write(
            folder.join("edition.json"),
            serde_json::to_vec(&(retained, edition))?,
        )?;
    }
    stop.cancel();
    runner.await?;
    screens::disconnect([host, guest], console, pool).await
}

/// A real interrupted capture, with a receiver limited to two streams.
/// The second tuner returns busy throughout its requested window.
#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
#[ignore = "requires disposable PostgreSQL, FFmpeg and a live clock"]
async fn a_receiver_restarts_mid_capture_and_a_busy_slot_fails_independently(
    pool: PgPool,
) -> Result<()> {
    let socket = TcpListener::bind("127.0.0.1:0").await?;
    let addr = socket.local_addr()?;
    let calls = Arc::new(AtomicUsize::new(0));
    let hits = calls.clone();
    let on_air = Arc::new(tokio::sync::Notify::new());
    let waiting = on_air.clone();
    let guide_gate = Arc::new(tokio::sync::Notify::new());
    let respond = guide_gate.clone();
    let device=Router::new()
        .route("/tuner/epg",get(move||async move{
            respond.notified().await;
            "<tv/>"
        }))
        .route("/tuner/discover.json",get(||async{r#"{"TunerCount":"2","LineupURL":"lineup.json"}"#}))
        .route("/tuner/lineup.json",get(||async{r#"[
            {"GuideNumber":"2.1","GuideName":"Weather","URL":"stream"},
            {"GuideNumber":8,"GuideName":"City","URL":"busy"},
            {"GuideNumber":"9","GuideName":"Off air"},
            {"GuideNumber":"10","GuideName":"Encrypted","URL":"excluded","DRM":1}
        ]"#}))
        .route("/tuner/stream",get(move||{
            if hits.fetch_add(1,Ordering::SeqCst)==1 {waiting.notify_one();}
            signal()
        }))
        .route("/tuner/busy",get(||async{StatusCode::SERVICE_UNAVAILABLE}));
    tokio::spawn(async move {
        let _ = axum::serve(socket, device).await;
    });

    let (server, state, temp) = serve(
        common::build_test_app_with_hooks(pool.clone(), &NoopStartupHooks)
            .await?,
    )?;
    let (owner, token) =
        common::create_test_account(&server, &state, "receiver").await?;
    common::give_role(&state, owner, "user").await?;
    let first_target = Uuid::new_v4();
    let second_target = Uuid::new_v4();
    sqlx::query("INSERT INTO libraries(id,name,library_type,paths) VALUES($1,'Films','movies','{/media/films}'), ($2,'Archive','movies','{/media/archive}')")
        .bind(first_target).bind(second_target).execute(&pool).await?;
    let auth = format!("Bearer {token}");
    std::fs::create_dir_all(state.settings_store().home())?;
    let disk = temp.path().join("antenna");
    std::fs::create_dir(&disk)?;
    std::fs::write(
        state.settings_store().home().join("live-tv.toml"),
        format!(
            r#"
[storage]
directory="{}"
reserve_mib=16
[[sources]]
id="roof"
name="Roof antenna"
kind="hdhomerun"
location="http://{addr}/tuner"
all_users=true
file_into=["{first_target}"]
"#,
            disk.display()
        ),
    )?;
    let stop = CancellationToken::new();
    let runner = broadcast::start(&state, stop.clone())
        .await
        .context("tuner startup")?;
    let channels = tokio::time::timeout(Duration::from_secs(8), async {
        loop {
            let data = guide(&server, &auth).await;
            if data.total == 2 {
                break data;
            }
            sleep(Duration::from_millis(100)).await;
        }
    })
    .await
    .context("discover both emulated channels")?;
    assert!(channels.checks_airing);
    assert_eq!(channels.sources[0].streams, Some(2));
    assert!(channels.channels.iter().all(|s| s.programmes.is_empty()));
    let book = |number: &str, seconds| Command::Schedule {
        expected_airing: None,
        request: Uuid::new_v4(),
        channel: channels
            .channels
            .iter()
            .find(|s| s.number == number)
            .unwrap()
            .id,
        schedule: Schedule::Now {
            seconds: Some(seconds),
        },
        options: Options::default(),
    };
    // If a listing disappeared between the confirmation and the request,
    // the server must not substitute a fresh hour-long capture.
    let mut stale = book("2.1", 38);
    if let Command::Schedule {
        expected_airing, ..
    } = &mut stale
    {
        *expected_airing = Some(AirTime {
            start: 0,
            end: 60,
            end_inferred: false,
            title: "Earlier news".into(),
            subtitle: None,
            season: None,
            episode: None,
        });
    }
    server
        .post("/api/v1/live/recordings")
        .add_header("authorization", auth.as_str())
        .json(&stale)
        .await
        .assert_status(StatusCode::CONFLICT);
    assert!(recorder(&server, &auth).await.recordings.is_empty());
    let mut request = book("2.1", 38);
    if let Command::Schedule { options, .. } = &mut request {
        options.destination = Some(first_target);
    }
    let planned = change(&server, &auth, request).await;
    assert_eq!(
        planned
            .destinations
            .iter()
            .map(|d| d.id)
            .collect::<Vec<_>>(),
        vec![first_target]
    );
    let id = planned.recordings[0].id;
    change(&server, &auth, book("8", 5)).await;
    let initial = tokio::time::timeout(Duration::from_secs(22), async {
        loop {
            let list = recorder(&server, &auth).await;
            let job = list.recordings.iter().find(|j| j.id == id).unwrap();
            if job.duration_ms >= 3000
                && let Some(failed) = list
                    .recordings
                    .iter()
                    .find(|j| j.id != id && j.status == Status::Failed)
            {
                assert!(
                    failed
                        .problem
                        .as_deref()
                        .is_some_and(|p| p.contains("tuner")),
                    "{failed:?}"
                );
                assert!(failed.media.is_none());
                break job.duration_ms;
            }
            sleep(Duration::from_millis(250)).await;
        }
    })
    .await
    .context("first receiver segment and failed second slot")?;
    let before = tune(&server, &auth, Tune::Recording { recording: id }).await;
    server
        .post(&format!("{ROOT}/screens/{}?position_ms=1500", before.id))
        .add_header("authorization", auth.as_str())
        .await
        .assert_status_ok();
    // Simulate the server going away with no close from the player.
    // Wait for the durable checkpoint, not just a queued observation.
    tokio::time::timeout(Duration::from_secs(6), async {
        loop {
            let saved = sqlx::query_scalar::<_,Option<String>>(
                "SELECT ledger->'jobs'->$1::text->>'played_ms' FROM ferrex.broadcast_state WHERE singleton"
            ).bind(id.to_string()).fetch_one(&pool).await.unwrap();
            if saved.as_deref() == Some("1500") { break; }
            sleep(Duration::from_millis(100)).await;
        }
    }).await.context("durable position before restart")?;
    stop.cancel();
    runner.await?;
    drop(server);
    drop(state);
    // Build a fresh server from the same database and files. Closed parts
    // must be usable even after the volatile live buffer has gone away.
    let (server, state, _temp) = serve(
        common::build_test_app_again(pool.clone(), &NoopStartupHooks, temp)
            .await?,
    )?;
    let stop = CancellationToken::new();
    // Revoke filing permission during the interruption. A grant to view
    // Films alone must not let the running job or a later command add to it.
    let path = state.settings_store().home().join("live-tv.toml");
    let saved = std::fs::read_to_string(&path)?;
    let mut changed =
        saved.replace(&first_target.to_string(), &second_target.to_string());
    changed.push_str(&format!("\nguide=\"http://{addr}/tuner/epg\"\n"));
    std::fs::write(path, changed)?;
    let runner = broadcast::start(&state, stop.clone())
        .await
        .context("restart the tuner")?;
    // Without even a control request from a client, a slow guide must
    // not delay the second tune until the network read timeout.
    tokio::time::timeout(Duration::from_secs(12), on_air.notified())
        .await
        .context("resume on the station list while listings are pending")?;
    assert!(guide(&server, &auth).await.initializing);
    guide_gate.notify_one();
    // Start on the recovered first segment and keep the same player
    // through finalization. It still needs the segment journal to rewind.
    let growing = tune(&server, &auth, Tune::Recording { recording: id }).await;
    let first = first_frame(&server, &growing, 0).await?;
    let partial = tokio::time::timeout(Duration::from_secs(60), async {
        loop {
            let list = recorder(&server, &auth).await;
            let job = list.recordings.iter().find(|j| j.id == id).unwrap();
            if matches!(
                job.status,
                Status::Partial | Status::Failed | Status::Completed
            ) {
                break job.clone();
            }
            sleep(Duration::from_millis(400)).await;
        }
    })
    .await
    .context("recovered recording")?;
    assert_eq!(calls.load(Ordering::SeqCst), 2);
    assert_eq!(partial.status, Status::Partial, "{partial:?}");
    assert!(partial.problem.is_some() && partial.duration_ms > initial + 3000);
    assert!(partial.protected && !partial.permanent, "{partial:?}");
    let journal = disk
        .join(".ferrex-dvr-v1")
        .join("capture")
        .join(id.to_string());
    assert!(journal.is_dir());
    assert!(
        server
            .get(&growing.manifest)
            .await
            .text()
            .contains("#EXT-X-ENDLIST")
    );
    assert!(first_frame(&server, &growing, 0).await? == first);
    let published = partial
        .media
        .context("partial published as playable media")?;
    tokio::time::timeout(Duration::from_secs(6),async {
        loop {
            let resumed = sqlx::query_scalar::<_,f32>("SELECT position FROM user_watch_progress WHERE user_id=$1 AND media_uuid=$2")
                .bind(owner).bind(id).fetch_optional(&pool).await.unwrap();
            if resumed == Some(1.5) { break; }
            sleep(Duration::from_millis(100)).await;
        }
    }).await.context("position on the partial recording after restart")?;
    server
        .post("/api/v1/live/recordings")
        .add_header("authorization", auth.as_str())
        .json(&Command::Retain {
            recording: id,
            library: first_target,
        })
        .await
        .assert_status(StatusCode::FORBIDDEN);
    let trash = change(&server, &auth, Command::Delete { recording: id }).await;
    server
        .get(&growing.manifest)
        .await
        .assert_status(StatusCode::NOT_FOUND);
    let hidden = trash.recordings.iter().find(|item| item.id == id).unwrap();
    assert!(hidden.media.is_none() && hidden.recover_until.is_some());
    let restored =
        change(&server, &auth, Command::Restore { recording: id }).await;
    let recovered = restored
        .recordings
        .iter()
        .find(|item| item.id == id)
        .unwrap();
    assert_eq!(recovered.media, Some(published));
    assert!(recovered.protected && recovered.status == Status::Partial);
    server
        .get(&growing.manifest)
        .await
        .assert_status(StatusCode::NOT_FOUND);
    tokio::time::timeout(Duration::from_secs(18), async {
        while journal.exists() {
            sleep(Duration::from_millis(150)).await;
        }
    })
    .await
    .context("temporary segments released after the screen closed")?;
    let kept = change(
        &server,
        &auth,
        Command::Retain {
            recording: id,
            library: second_target,
        },
    )
    .await;
    let kept = kept.recordings.iter().find(|item| item.id == id).unwrap();
    assert!(kept.permanent);
    assert_eq!(
        kept.media.context("filed into archive")?.file,
        published.file
    );
    stop.cancel();
    runner.await?;
    Ok(())
}

/// A playlist exported by an upstream manager. The native decoder receives
/// only Ferrex-relative URLs, including the separate subtitle rendition.
#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
#[ignore = "requires disposable PostgreSQL and FFmpeg"]
async fn direct_hls_preserves_transport_bytes_and_scopes_subtitles_to_one_screen(
    pool: PgPool,
) -> Result<()> {
    let sample = Process::new("ffmpeg")
        .args([
            "-v",
            "error",
            "-f",
            "lavfi",
            "-i",
            "testsrc2=size=256x144:rate=20",
            "-t",
            "3",
            "-c:v",
            "mpeg2video",
            "-threads",
            "1",
            "-g",
            "20",
            "-muxdelay",
            "0",
            "-f",
            "mpegts",
            "pipe:1",
        ])
        .output()
        .await?;
    assert!(sample.status.success());
    let transport = sample.stdout;
    let original = transport.clone();
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let origin = listener.local_addr()?;
    let date = |seconds| {
        chrono::DateTime::<Utc>::from_timestamp(
            Utc::now().timestamp() + seconds,
            0,
        )
        .unwrap()
        .format("%Y%m%d%H%M%S +0000")
        .to_string()
    };
    let xml = format!(
        "<tv><programme channel=\"coast\" start=\"{}\" stop=\"{}\"><title>Tidal pools</title></programme></tv>",
        date(-180),
        date(600)
    );
    // Deliberately hold the entire guide response until after tuning. A
    // slow XMLTV server must not make the receiver itself unavailable.
    let pending = Arc::new(tokio::sync::Notify::new());
    let ready = pending.clone();
    let export=Router::new()
        .route("/output/m3u",get(||async{"#EXTM3U x-tvg-url=\"/output/epg\"\n#EXTINF:-1 tvg-id=\"coast\",Coast HD\n/master?private_token=x\n#EXTINF:-1 tvg-id=\"evening\",Evening\n/evening"}))
        .route("/evening",get(signal))
        .route("/output/epg",get(move||async move{pending.notified().await;xml}))
        .route("/master",get(||async{concat!("#EXTM3U\n",
            "#EXT-X-MEDIA:TYPE=SUBTITLES,GROUP-ID=\"cc\",LANGUAGE=\"en\",NAME=\"English\",URI=\"/text?private_token=x\"\n",
            "#EXT-X-STREAM-INF:BANDWIDTH=1200000,SUBTITLES=\"cc\"\n/video")}))
        .route("/video",get(||async{"#EXTM3U\n#EXT-X-TARGETDURATION:10\n#EXTINF:3,\n/part.ts\n"}))
        .route("/text",get(||async{"#EXTM3U\n#EXT-X-MEDIA-SEQUENCE:101\n#EXT-X-TARGETDURATION:3\n#EXTINF:3,\n/cue.vtt\n#EXT-X-ENDLIST"}))
        .route("/part.ts",get(move||async move{transport}))
        .route("/cue.vtt",get(||async{"WEBVTT\n\n00:00:00.400 --> 00:00:02.500\nThe tide is out.\n\n"}));
    tokio::spawn(async move {
        let _ = axum::serve(listener, export).await;
    });
    let (server, state, temp) = serve(
        common::build_test_app_with_hooks(pool.clone(), &NoopStartupHooks)
            .await?,
    )?;
    let (owner, token) =
        common::create_test_account(&server, &state, "coast-viewer").await?;
    common::give_role(&state, owner, "user").await?;
    let auth = format!("Bearer {token}");
    let disk = temp.path().join("coast");
    std::fs::create_dir(&disk)?;
    std::fs::create_dir_all(state.settings_store().home())?;
    std::fs::write(
        state.settings_store().home().join("live-tv.toml"),
        format!(
            r#"
[storage]
directory="{}"
reserve_mib=16
[[sources]]
id="local-export"
kind="m3u"
name="Coast"
location="http://{origin}/output/m3u"
all_users=true
"#,
            disk.display()
        ),
    )?;
    let stop = CancellationToken::new();
    let runner = broadcast::start(&state, stop.clone())
        .await
        .context("start export")?;
    let lineup = tokio::time::timeout(Duration::from_secs(12), async {
        loop {
            let page = guide(&server, &auth).await;
            if page.total == 2 {
                break page;
            }
            sleep(Duration::from_millis(100)).await;
        }
    })
    .await?;
    let station = lineup
        .channels
        .iter()
        .find(|s| s.name == "Coast HD")
        .context("station")?;
    let evening = lineup
        .channels
        .iter()
        .find(|s| s.name == "Evening")
        .context("evening station")?
        .id;
    assert!(lineup.initializing);
    assert!(station.programmes.is_empty());
    assert!(
        lineup.sources[0]
            .problem
            .as_ref()
            .is_some_and(|s| s.contains("loading"))
    );
    let screen = tune(
        &server,
        &auth,
        Tune::Channel {
            channel: station.id,
        },
    )
    .await;
    let master = server.get(&format!("{}&cursor=0", screen.manifest)).await;
    master.assert_status_ok();
    let body = master.text();
    assert!(
        !body.contains("private_token") && !body.contains(&origin.to_string())
    );
    let root = format!("{ROOT}/screens/{}", screen.id);
    let video = body
        .lines()
        .find(|s| s.starts_with("stream.m3u8?"))
        .context("child playlist")?;
    let text = body
        .split_once("URI=\"")
        .and_then(|(_, s)| s.split('"').next())
        .context("caption playlist")?;
    assert!(text.starts_with("text0.m3u8?") && text.ends_with("&cursor=0"));
    let video = server.get(&format!("{root}/{video}")).await;
    video.assert_status_ok();
    let playlist = video.text();
    assert!(playlist.contains("#EXT-X-TARGETDURATION:10"));
    let part = playlist
        .lines()
        .find(|l| l.starts_with("0.ts?"))
        .context("video segment")?;
    let part = server.get(&format!("{root}/{part}")).await;
    assert!(
        part.as_bytes()[..] == original[..],
        "direct segment changed"
    );
    ready.notify_one();
    let filled = tokio::time::timeout(Duration::from_secs(6), async {
        loop {
            let guide = guide(&server, &auth).await;
            if !guide.initializing
                && let Some(row) = guide
                    .channels
                    .into_iter()
                    .find(|s| s.id == station.id && !s.programmes.is_empty())
            {
                break row;
            }
            sleep(Duration::from_millis(100)).await;
        }
    })
    .await?;
    assert_eq!(filled.programmes[0].title, "Tidal pools");
    let text = server.get(&format!("{root}/{text}")).await;
    text.assert_status_ok();
    let captions = text.text();
    let cue = captions
        .lines()
        .find(|s| s.starts_with("0.0.vtt?"))
        .context("subtitle segment")?;
    let cue = format!("{root}/{cue}");
    let response = server.get(&cue).await;
    response.assert_status_ok();
    assert!(response.text().contains("The tide is out."));
    // Two accounts can share the tuner, never a credential. Signing out
    // revokes an already-open decoder without affecting the other viewer.
    let (guest, login) =
        common::create_test_account(&server, &state, "coast_guest").await?;
    common::give_role(&state, guest, "user").await?;
    let guest_auth = format!("Bearer {login}");
    // An unrelated viewer cannot renew or retire somebody else's screen.
    server
        .post(&root)
        .add_header("authorization", guest_auth.as_str())
        .await
        .assert_status(StatusCode::NOT_FOUND);
    server.get(&screen.manifest).await.assert_status_ok();
    // The other viewer has priority on the only tuner until their access
    // changes. Their programme and account must stay private.
    let start = Utc::now().timestamp() + 16;
    let private_booking = change(
        &server,
        &guest_auth,
        Command::Schedule {
            expected_airing: None,
            request: Uuid::new_v4(),
            channel: station.id,
            schedule: Schedule::Timer {
                title: "Private capture".into(),
                start,
                end: start + 20,
                zone: None,
                weekdays: vec![],
            },
            options: Options {
                priority: 9,
                ..Default::default()
            },
        },
    )
    .await;
    assert_eq!(private_booking.recordings[0].status, Status::Upcoming);
    let other_screen = tune(
        &server,
        &guest_auth,
        Tune::Channel {
            channel: station.id,
        },
    )
    .await;
    let other_root = format!("{ROOT}/screens/{}", other_screen.id);
    let other_key = other_screen.manifest.split_once('?').unwrap().1;
    let other_part = format!("{other_root}/0.ts?{other_key}");
    server.get(&other_part).await.assert_status_ok();
    server
        .get(&format!("{root}/0.ts?{other_key}"))
        .await
        .assert_status(StatusCode::NOT_FOUND);
    server
        .post(v1::auth::LOGOUT)
        .add_header("authorization", guest_auth.as_str())
        .await
        .assert_status(StatusCode::NO_CONTENT);
    server
        .get(&other_part)
        .await
        .assert_status(StatusCode::NOT_FOUND);
    server
        .get(&other_screen.manifest)
        .await
        .assert_status(StatusCode::NOT_FOUND);
    server.get(&cue).await.assert_status_ok();

    // A viewer cannot occupy the only tuner indefinitely. The recorder
    // takes the receiver while the existing player keeps its closed parts.
    let conflict = change(
        &server,
        &auth,
        Command::Schedule {
            expected_airing: None,
            request: Uuid::new_v4(),
            channel: evening,
            schedule: Schedule::Timer {
                title: "Evening bulletin".into(),
                start,
                end: start + 20,
                zone: None,
                weekdays: vec![],
            },
            options: Options::default(),
        },
    )
    .await;
    assert_eq!(conflict.recordings.len(), 1);
    assert_eq!(conflict.recordings[0].status, Status::Conflict);
    assert!(conflict.recordings[0].overlaps.is_empty());
    assert!(!serde_json::to_string(&conflict)?.contains("Private capture"));
    sqlx::query("UPDATE account_content_policies SET all_libraries=false WHERE account_id=$1")
        .bind(guest).execute(&pool).await?;
    let planned = change(
        &server,
        &auth,
        Command::Preference {
            channel: station.id,
            preference: Preference {
                favourite: true,
                ..Default::default()
            },
        },
    )
    .await;
    // The preference and the background forecast run concurrently. An
    // incomplete permissions read may leave the original conflict visible
    // until the next pass. Observe the server without another write.
    let planned = tokio::time::timeout(Duration::from_secs(8), async {
        let mut current = planned;
        while current.recordings[0].status == Status::Conflict {
            sleep(Duration::from_millis(200)).await;
            current = recorder(&server, &auth).await;
        }
        current
    })
    .await
    .context("releasing the revoked owner’s reservation before capture")?;
    assert_eq!(planned.recordings[0].status, Status::Upcoming);
    assert_eq!(planned.recordings[0].id, conflict.recordings[0].id);
    assert!(planned.recordings[0].problem.is_none());
    let renew = || {
        server
            .post(&root)
            .add_header("authorization", auth.as_str())
            .json(&json!({}))
    };
    // Renewal intentionally skips a warning while the schedule is locked.
    let warning = tokio::time::timeout(Duration::from_secs(3), async {
        loop {
            let report: Reception = payload(renew().await);
            if report.ended || report.problem.is_some() {
                break report;
            }
            sleep(Duration::from_millis(125)).await;
        }
    })
    .await
    .context("warning the player before the tuner changes hands")?;
    assert!(
        !warning.ended
            && warning
                .problem
                .as_ref()
                .is_some_and(|s| s.contains("recording starts soon")
                    && !s.contains("Evening")),
        "{warning:?}"
    );
    let ended = tokio::time::timeout(Duration::from_secs(24), async {
        loop {
            sleep(Duration::from_millis(350)).await;
            let report: Reception = payload(renew().await);
            if report.ended {
                break report;
            }
        }
    })
    .await?;
    assert!(
        ended
            .problem
            .as_ref()
            .is_some_and(|s| s.contains("recording needed this tuner")),
        "{ended:?}"
    );
    assert!(server.get(&cue).await.text().contains("The tide is out."));
    assert!(
        server
            .get(&format!(
                "{root}/stream.m3u8?{}",
                screen.manifest.split_once('?').unwrap().1
            ))
            .await
            .text()
            .contains("#EXT-X-ENDLIST")
    );
    tokio::time::timeout(Duration::from_secs(17), async {
        loop {
            if recorder(&server, &auth).await.recordings[0].bytes > 0 {
                break;
            }
            sleep(Duration::from_millis(300)).await;
        }
    })
    .await
    .context("recorder obtained the tuner")?;
    // A still-valid screen must not release more data from a replaced
    // volume, even if the old segment names happen to resolve.
    let marker = disk.join(".ferrex-dvr-v1/.ferrex");
    let original = disk.join("detached");
    std::fs::rename(&marker, &original)?;
    server
        .get(&cue)
        .await
        .assert_status(StatusCode::SERVICE_UNAVAILABLE);
    std::fs::rename(original, marker)?;
    server
        .delete(&root)
        .add_header("authorization", auth.as_str())
        .await
        .assert_status(StatusCode::NO_CONTENT);
    server.get(&cue).await.assert_status(StatusCode::NOT_FOUND);
    stop.cancel();
    runner.await?;
    Ok(())
}

/// Simulate an exhausted disk with a reserve larger than the fixture volume.
/// Do not fill the host or create a huge sparse file. A conflict should let
/// the operator fix its cause before the start time without cancelling it.
#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
#[ignore = "requires disposable PostgreSQL"]
async fn an_imminent_timer_can_recover_when_the_operator_restores_space(
    pool: PgPool,
) -> Result<()> {
    use ferrex_console::broadcast::{
        ACTIVATE, Activate, Change, Field, SETUP, Setup,
    };
    let (server, state, temp) = serve(
        common::build_test_app_with_hooks(pool, &NoopStartupHooks).await?,
    )?;
    let (owner, token) =
        common::create_test_account(&server, &state, "repair").await?;
    common::give_role(&state, owner, "admin").await?;
    let auth = format!("Bearer {token}");
    let socket = TcpListener::bind("127.0.0.1:0").await?;
    let list = temp.path().join("local.m3u");
    std::fs::write(
        &list,
        format!(
            "#EXTM3U\n#EXTINF:-1,Weather\nhttp://{}/stream\n",
            socket.local_addr()?
        ),
    )?;
    let folder = temp.path().join("reserve-test");
    std::fs::create_dir(&folder)?;
    let home = state.settings_store().home();
    std::fs::create_dir_all(home)?;
    let body = format!(
        "[storage]\ndirectory='{}'\nreserve_mib={}\n[[sources]]\nid='roof'\nkind='m3u'\nname='Roof'\nlocation='{}'\norigins=['http://{}']\nall_users=true\n",
        folder.display(),
        u32::MAX,
        list.display(),
        socket.local_addr()?
    );
    std::fs::write(home.join("live-tv.toml"), body)?;
    let stop = CancellationToken::new();
    let runner = broadcast::start(&state, stop.clone())
        .await
        .context("start the scheduler")?;
    let channel = tokio::time::timeout(Duration::from_secs(12), async {
        loop {
            if let Some(station) = guide(&server, &auth).await.channels.first()
            {
                break station.id;
            }
            sleep(Duration::from_millis(120)).await;
        }
    })
    .await
    .context("local playlist")?;
    let start = Utc::now().timestamp() + 180;
    let blocked = change(
        &server,
        &auth,
        Command::Schedule {
            expected_airing: None,
            request: Uuid::new_v4(),
            channel,
            schedule: Schedule::Timer {
                title: "Forecast".into(),
                start,
                end: start + 600,
                weekdays: vec![],
                zone: None,
            },
            options: Options::default(),
        },
    )
    .await;
    let timer = blocked.recordings.first().context("timer")?;
    assert_eq!(timer.status, Status::Conflict);
    assert!(
        timer
            .problem
            .as_deref()
            .is_some_and(|s| s.contains("storage"))
    );
    assert_eq!(blocked.storage.available, 0);
    assert!(
        blocked
            .storage
            .problem
            .as_deref()
            .is_some_and(|p| p.contains("reserve"))
    );

    let mut setup: Setup = payload(
        server
            .get(SETUP)
            .add_header("authorization", auth.as_str())
            .await,
    );
    for (reserve, allowed) in [("16", true), ("17", false)] {
        setup.storage.values.insert(Field::Reserve, reserve.into());
        let save = Change {
            form: setup.storage,
            revision: setup.revision,
            remove: false,
        };
        setup = payload(
            server
                .put(SETUP)
                .add_header("authorization", auth.as_str())
                .json(&save)
                .await,
        );
        let apply = server
            .post(ACTIVATE)
            .add_header("authorization", auth.as_str())
            .json(&Activate {
                revision: setup.revision.clone(),
            })
            .await;
        if !allowed {
            // Restoring the booking restores the four-minute guard too.
            apply.assert_status(StatusCode::CONFLICT);
            break;
        }
        apply.assert_status_ok();
        tokio::time::timeout(Duration::from_secs(12), async {
            loop {
                let fixed = recorder(&server, &auth).await;
                let restored = &fixed.recordings[0];
                assert_eq!(restored.id, timer.id);
                if restored.status == Status::Upcoming {
                    assert!(restored.problem.is_none());
                    assert!(fixed.storage.available > 0);
                    break;
                }
                sleep(Duration::from_millis(150)).await;
            }
        })
        .await
        .context("timer eligible again after freeing space")?;
    }
    assert!(
        tokio::time::timeout(Duration::from_millis(80), socket.accept())
            .await
            .is_err()
    );
    stop.cancel();
    runner.await?;
    Ok(())
}

/// A real account, served by a loopback Xtream panel. Connecting or saving a
/// draft does not grant live access. Only the application of that source does.
#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
#[ignore = "requires disposable PostgreSQL and FFmpeg"]
async fn one_provider_login_and_one_stream_allowance_for_live_and_on_demand(
    pool: PgPool,
) -> Result<()> {
    use axum::extract::Query;
    use ferrex_console::broadcast::{
        ACTIVATE, Activate, Change, Field, Form, Kind, SETUP, Setup,
    };
    use ferrex_core::database::repositories::origins;
    use std::collections::HashMap;

    let socket = TcpListener::bind("127.0.0.1:0").await?;
    let address = format!("http://{}/tv", socket.local_addr()?);
    let count = Arc::new(AtomicUsize::new(0));
    let calls = count.clone();
    let tunes = Arc::new(AtomicUsize::new(0));
    let hits = tunes.clone();
    type Params = HashMap<String, String>;
    fn admitted(q: &Params) -> bool {
        q.get("username").is_some_and(|u| u == "sample")
            && q.get("password").is_some_and(|p| p == "fixture-password")
    }
    // Hold the first film range until Ferrex has tried to tune the same
    // subscription. This makes the slot contention independent of buffering.
    const MOVIE: &[u8] = include_bytes!("fixtures/broadcast/silent.ts");
    let requested = CancellationToken::new();
    let release = CancellationToken::new();
    let arriving = requested.clone();
    let wait = release.clone();
    let film_service = get(move |headers: axum::http::HeaderMap| {
        let arriving = arriving.clone();
        let wait = wait.clone();
        async move {
            use axum::http::header;
            let range = format!("bytes=188-{}", MOVIE.len() - 1);
            if headers.get(header::RANGE).and_then(|h| h.to_str().ok())
                != Some(range.as_str())
            {
                return Err(StatusCode::RANGE_NOT_SATISFIABLE);
            }
            arriving.cancel();
            wait.cancelled().await;
            Ok((
                StatusCode::PARTIAL_CONTENT,
                [(
                    header::CONTENT_RANGE,
                    format!("bytes 188-{}/{}", MOVIE.len() - 1, MOVIE.len()),
                )],
                &MOVIE[188..],
            ))
        }
    });
    let panel = Router::new()
        .route("/tv/movie/sample/fixture-password/72.ts", film_service)
        .route("/tv/player_api.php", get(move |Query(q): Query<Params>| {
            let calls = calls.clone();
            async move {
                if !admitted(&q) { return Err(StatusCode::UNAUTHORIZED); }
                match q.get("action").map(String::as_str) {
                    None => Ok(r#"{"user_info":{"auth":1,"status":"Active","max_connections":"1"}}"#),
                    Some("get_vod_categories") => Ok(r#"[{"category_id":"2","category_name":"Features","parent_id":0}]"#),
                    Some("get_vod_streams") => Ok(r#"[{"stream_id":72,"name":"Shallows (2023)","stream_type":"movie","category_id":"2","category_ids":[2],"container_extension":"ts","added":"1700000000"}]"#),
                    Some("get_live_categories") => Ok(r#"[{"category_id":"4","category_name":"Nature"}]"#),
                    Some("get_live_streams") => {
                        calls.fetch_add(1, Ordering::SeqCst);
                        Ok(r#"[{"stream_type":"live","stream_id":"71","num":3,"name":"Reef","category_id":"4","epg_channel_id":"reef"}]"#)
                    }
                    _ => Ok("[]")
                }
            }
        }))
        .route("/tv/xmltv.php", get(|Query(q): Query<Params>| async move {
            if !admitted(&q) { return Err(StatusCode::UNAUTHORIZED); }
            let clock = |seconds| (Utc::now() + chrono::Duration::seconds(seconds)).format("%Y%m%d%H%M%S +0000").to_string();
            Ok(format!(r#"<tv><programme start="{}" stop="{}" channel="reef"><title>Blue bay</title><category>Movie</category><new/></programme></tv>"#, clock(-30), clock(600)))
        }))
        .route("/tv/live/sample/fixture-password/71.ts", get(move |headers: axum::http::HeaderMap| async move {
            if headers.contains_key(axum::http::header::RANGE) {
                return Err(StatusCode::RANGE_NOT_SATISFIABLE);
            }
            hits.fetch_add(1, Ordering::SeqCst);
            Ok(signal().await)
        }));
    let fixture = tokio::spawn(async move {
        let _ = axum::serve(socket, panel).await;
    });
    let (server, state, temp) = serve(
        common::build_test_app_with_hooks(pool.clone(), &NoopStartupHooks)
            .await?,
    )?;
    let (owner, token) =
        common::create_test_account(&server, &state, "satellite").await?;
    common::give_role(&state, owner, "admin").await?;
    let auth = format!("Bearer {token}");
    let films = Uuid::new_v4();
    sqlx::query("INSERT INTO libraries(id,name,library_type,paths) VALUES($1,'Features','movies','{/media/features}')")
        .bind(films).execute(&pool).await?;
    let home = state.settings_store().home();
    std::fs::create_dir_all(home)?;
    let folder = temp.path().join("recorded");
    std::fs::create_dir(&folder)?;
    let config = home.join("live-tv.toml");
    std::fs::write(
        &config,
        format!(
            "[storage]\ndirectory='{}'\nreserve_mib=16\n",
            folder.display()
        ),
    )?;
    let stop = CancellationToken::new();
    let runner = broadcast::start(&state, stop.clone())
        .await
        .context("start supervisor")?;

    server
        .post(ferrex_console::origins::ORIGINS)
        .add_header("authorization", auth.as_str())
        .json(&ferrex_console::origins::WantedOrigin {
            kind: ferrex_console::origins::Kind::Xtream,
            name: "Underwater".into(),
            address: format!("{address}/get.php"),
            user: "sample".into(),
            password: "fixture-password".into(),
            stream_limit: None,
            titles: None,
        })
        .await
        .assert_status_ok();
    let rows = origins::all(&pool).await?;
    assert_eq!(rows.len(), 1);
    let origin = rows[0].id;
    assert!(!rows[0].live);

    // List a film first. Saving or retiring the live source must leave
    // that offer and its identity in the provider catalogue.
    let at = |path: &str| path.replace("{id}", &origin.to_string());
    let refresh = at(ferrex_console::origins::REFRESH);
    let offered = at(ferrex_console::origins::OFFERS);
    let started = server
        .post(&refresh)
        .add_header("authorization", auth.as_str())
        .json(&Value::Null)
        .await;
    assert!(started.status_code().is_success());
    let offers = async || -> Vec<ferrex_console::origins::Offer> {
        payload(
            server
                .get(&offered)
                .add_header("authorization", auth.as_str())
                .await,
        )
    };
    let offer = tokio::time::timeout(Duration::from_secs(15), async {
        loop {
            if let Some(entry) = offers()
                .await
                .into_iter()
                .find(|o| o.name == "Shallows (2023)")
            {
                break entry.id;
            }
            sleep(Duration::from_millis(150)).await;
        }
    })
    .await
    .context("on-demand catalogue refresh")?;
    // Link the listed offer as a remote edition without contacting a
    // metadata service. Playback still goes through the normal HTTP route.
    let listed = origins::taken::offered(&pool, &[offer]).await?.remove(0);
    let (_, path) =
        origins::taken::path_of(origin, "Shallows", Some(2023), &listed);
    let file = Uuid::new_v4();
    let movie = Uuid::new_v4();
    sqlx::query("INSERT INTO ferrex.media_files(id,library_id,media_id,media_type,file_path,filename,file_size)
        VALUES ($1,$2,$3,'movie',$4,'Shallows.ts',$5)")
        .bind(file).bind(films).bind(movie).bind(path).bind(MOVIE.len() as i64).execute(&pool).await?;
    sqlx::query("INSERT INTO ferrex.movie_references(id,library_id,file_id,tmdb_id,title,batch_id)
        VALUES ($1,$2,$3,82001,'Shallows',1)")
        .bind(movie).bind(films).bind(file).execute(&pool).await?;
    let range = async || {
        server
            .get(&format!("/api/v1/stream/{file}"))
            .add_header("authorization", auth.as_str())
            .add_header("range", "bytes=188-")
            .await
    };
    // Players ask for a playback plan before opening a decoder URL.
    // Only the plan carries the reason. A stale range gets no video.
    let refused_film = async |code: &str| {
        server
            .get(&format!("/api/v1/stream/{file}/ticket"))
            .add_header("authorization", auth.as_str())
            .await
            .assert_status_ok();
        let refused = server
            .post(&format!("/api/v1/stream/{file}/playback"))
            .add_header("authorization", auth.as_str())
            .json(&json!({"device": {
                "players":[{"name":"mpv"}],
                "screen":{"width":1920,"height":1080},
                "audio_channels":2
            }}))
            .await;
        refused.assert_status(StatusCode::UNPROCESSABLE_ENTITY);
        assert_eq!(refused.header("x-media-error"), code);
        let late = range().await;
        late.assert_status(StatusCode::SERVICE_UNAVAILABLE);
        assert_eq!(late.header("x-media-error"), "internal");
    };
    let check_range = |response: axum_test::TestResponse| {
        response.assert_status(StatusCode::PARTIAL_CONTENT);
        assert_eq!(response.as_bytes().as_ref(), &MOVIE[188..]);
    };
    let initial: Setup = payload(
        server
            .get(SETUP)
            .add_header("authorization", auth.as_str())
            .await,
    );
    assert_eq!(initial.accounts.len(), 1);
    assert_eq!(initial.accounts[0].id, origin);
    let mut form = Form::new(Kind::Xtream, None);
    form.values.insert(Field::Name, "Aquarium".into());
    form.access.as_mut().unwrap().everyone = true;
    form.access.as_mut().unwrap().file_into.insert(films);
    form.values
        .insert(Field::Account, Uuid::new_v4().to_string());
    let mut add = Change {
        form,
        remove: false,
        revision: initial.revision,
    };
    server
        .put(SETUP)
        .add_header("authorization", auth.as_str())
        .json(&add)
        .await
        .assert_status(StatusCode::CONFLICT);
    add.form.values.insert(Field::Account, origin.to_string());
    let staged: Setup = payload(
        server
            .put(SETUP)
            .add_header("authorization", auth.as_str())
            .json(&add)
            .await,
    );
    let text = std::fs::read_to_string(&config)?;
    assert!(
        text.contains(&origin.to_string())
            && !text.contains(&address)
            && !text.contains("fixture-password")
    );
    assert!(!origins::find(&pool, origin).await?.unwrap().live);
    assert!(guide(&server, &auth).await.channels.is_empty());
    assert_eq!(count.load(Ordering::SeqCst), 0);
    let active: Setup = payload(
        server
            .post(ACTIVATE)
            .add_header("authorization", auth.as_str())
            .json(&Activate {
                revision: staged.revision,
            })
            .await,
    );
    assert!(origins::find(&pool, origin).await?.unwrap().live);
    let data = tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            let view = guide(&server, &auth).await;
            if view
                .channels
                .first()
                .is_some_and(|channel| !channel.programmes.is_empty())
            {
                break view;
            }
            sleep(Duration::from_millis(150)).await;
        }
    })
    .await
    .context("panel lineup and XMLTV")?;
    // Both origin rule endpoints must refuse even a hand-written request
    // naming a recording library. A regular movie library is still eligible.
    let preview = at(ferrex_console::origins::PREVIEW);
    let rules = at(ferrex_console::origins::RULES);
    let target_rule = |library: Uuid, series: bool| json!([{"library":library, "series":series}]);
    let libraries: ferrex_console::libraries::Libraries = payload(
        server
            .get(ferrex_console::libraries::LIBRARIES)
            .add_header("authorization", auth.as_str())
            .await,
    );
    let managed: Vec<_> =
        libraries.all.iter().filter(|one| one.recordings).collect();
    assert_eq!(managed.len(), 2);
    for home in managed {
        let rule = target_rule(
            home.id,
            home.kind == ferrex_console::libraries::Kind::Series,
        );
        server
            .post(&preview)
            .add_header("authorization", auth.as_str())
            .json(&rule)
            .await
            .assert_status(StatusCode::BAD_REQUEST);
        server
            .put(&rules)
            .add_header("authorization", auth.as_str())
            .json(&rule)
            .await
            .assert_status(StatusCode::BAD_REQUEST);
    }
    assert!(origins::rules::all(&pool, origin).await?.is_empty());
    server
        .post(&preview)
        .add_header("authorization", auth.as_str())
        .json(&target_rule(films, false))
        .await
        .assert_status_ok();
    assert_eq!(data.sources[0].streams, Some(1));
    let station = &data.channels[0];
    assert_eq!(station.source, origin);
    assert_eq!(station.programmes[0].title, "Blue bay");
    assert_eq!(station.group.as_deref(), Some("Nature"));
    let response = serde_json::to_string(&data)?;
    assert!(
        !response.contains("fixture-password") && !response.contains(&address)
    );

    let target = Tune::Channel {
        channel: station.id,
    };
    let (film, ()) = tokio::join!(range(), async {
        tokio::select! {
            _ = requested.cancelled() => {
                assert_eq!(state.origins().in_use(origin), 1);
                server
                    .post("/api/v1/live/screens")
                    .add_header("authorization", auth.as_str())
                    .json(&target)
                    .await
                    .assert_status(StatusCode::CONFLICT);
                assert_eq!(tunes.load(Ordering::SeqCst), 0);
            }
            _ = sleep(Duration::from_secs(8)) => {}
        }
        release.cancel();
    });
    check_range(film);
    assert!(requested.is_cancelled(), "movie did not reach the provider");
    tokio::time::timeout(Duration::from_secs(4), async {
        while state.origins().in_use(origin) != 0 {
            sleep(Duration::from_millis(50)).await;
        }
    })
    .await
    .context("returning the on-demand slot")?;
    let live = tune(&server, &auth, target).await;
    server.get(&live.manifest).await.assert_status_ok();
    assert_eq!(tunes.load(Ordering::SeqCst), 1);
    assert_eq!(guide(&server, &auth).await.sources[0].in_use, 1);
    refused_film("source-busy").await;
    // The shared station has the provider's only connection. An instant
    // capture should reuse it even while other playback is turned away.
    let reception: Reception = payload(
        server
            .post(&format!("{ROOT}/screens/{}", live.id))
            .add_header("authorization", auth.as_str())
            .await,
    );
    let air = reception.air.context("live listing for instant capture")?;
    let expected = air
        .listings
        .iter()
        .find(|p| p.start <= air.now && air.now < p.end)
        .context("expected an airing")?;
    assert_eq!(expected.title, "Blue bay");
    let booking = |listing: AirTime| Command::Schedule {
        expected_airing: Some(listing),
        request: Uuid::new_v4(),
        channel: station.id,
        schedule: Schedule::Now { seconds: Some(20) },
        options: Options {
            destination: Some(films),
            ..Default::default()
        },
    };
    // The provider may replace a title without changing the slot's times.
    let mut wrong = expected.clone();
    wrong.title = "Last minute replacement".into();
    server
        .post("/api/v1/live/recordings")
        .add_header("authorization", auth.as_str())
        .json(&booking(wrong))
        .await
        .assert_status(StatusCode::CONFLICT);
    assert!(recorder(&server, &auth).await.recordings.is_empty());
    let request = booking(expected.clone());
    let enrolled = change(&server, &auth, request.clone()).await;
    let retry = change(&server, &auth, request).await;
    assert_eq!(retry.saved_rule, enrolled.saved_rule);
    assert_eq!(retry.recordings.len(), 1);
    let item = enrolled.recordings[0].id;
    tokio::time::timeout(Duration::from_secs(16), async {
        loop {
            if recorder(&server, &auth).await.recordings[0].bytes > 0 {
                break;
            }
            sleep(Duration::from_millis(250)).await;
        }
    })
    .await
    .context("joint viewing and capture")?;
    server.get(&live.manifest).await.assert_status_ok();
    assert_eq!(tunes.load(Ordering::SeqCst), 1);
    let growing =
        tune(&server, &auth, Tune::Recording { recording: item }).await;
    server
        .get(&live.manifest)
        .await
        .assert_status(StatusCode::NOT_FOUND);
    server.get(&growing.manifest).await.assert_status_ok();

    let edition = tokio::time::timeout(Duration::from_secs(48), async {
        loop {
            let list = recorder(&server, &auth).await;
            let job = &list.recordings[0];
            if matches!(
                job.status,
                Status::Completed | Status::Partial | Status::Failed
            ) {
                break job.clone();
            }
            sleep(Duration::from_millis(250)).await;
        }
    })
    .await
    .context("automatic filing")?;
    assert!(edition.permanent, "{edition:?}");
    assert_eq!(edition.media.context("film edition")?.library, films);
    assert_eq!(tunes.load(Ordering::SeqCst), 1);
    server.get(&growing.manifest).await.assert_status_ok();

    // The growing screen can outlive automatic filing. A later play of
    // the local file takes precedence over subsequent stale renewals.
    let observed = async |ms: u64| {
        server
            .post(&format!("{ROOT}/screens/{}?position_ms={ms}", growing.id))
            .add_header("authorization", auth.as_str())
            .await
            .assert_status_ok();
    };
    let current = async || {
        sqlx::query_scalar::<_,f32>("SELECT position FROM user_watch_progress WHERE user_id=$1 AND media_uuid=$2")
            .bind(owner).bind(item).fetch_optional(&pool).await.unwrap()
    };
    let wait_for = async |position: f32| -> Result<()> {
        tokio::time::timeout(Duration::from_secs(5), async {
            while current().await != Some(position) {
                sleep(Duration::from_millis(100)).await;
            }
        })
        .await
        .context("saving growing progress")
    };
    // Fail one watch transaction after publication. Sequence increments
    // survive rollback, so only the first attempt fails. The recorder must
    // recover without needing the player to send another observation.
    sqlx::raw_sql(
        "CREATE SEQUENCE ferrex.handoff_attempt;
         CREATE FUNCTION ferrex.interrupt_handoff() RETURNS trigger LANGUAGE plpgsql AS $$
         BEGIN
             IF nextval('ferrex.handoff_attempt')=1 THEN
                 RAISE EXCEPTION 'Retry this observation' USING ERRCODE='40001';
             END IF;
             RETURN NEW;
         END $$;
         CREATE TRIGGER interrupt_handoff BEFORE INSERT ON ferrex.user_watch_progress
         FOR EACH ROW EXECUTE FUNCTION ferrex.interrupt_handoff();"
    ).execute(&pool).await?;
    observed(2_000).await;
    wait_for(2.).await?;
    assert_eq!(
        sqlx::query_scalar::<_, i64>(
            "SELECT last_value FROM ferrex.handoff_attempt"
        )
        .fetch_one(&pool)
        .await?,
        2
    );
    observed(4_000).await;
    wait_for(4.).await?;
    server.post(v1::watch::UPDATE_PROGRESS)
        .add_header("authorization", auth.as_str())
        .json(&json!({"media_id": edition.media.unwrap().file, "position": 7.0, "duration": edition.duration_ms as f64 / 1000.0}))
        .await.assert_status(StatusCode::NO_CONTENT);
    observed(5_000).await;
    sleep(Duration::from_millis(1200)).await;
    assert_eq!(current().await, Some(7.));

    // Retiring access to the destination has to reach even a screen
    // opened before filing, with the recording libraries still granted.
    let mut tx = pool.begin().await?;
    sqlx::query("UPDATE account_content_policies SET all_libraries=false,revision=revision+1 WHERE account_id=$1")
        .bind(owner).execute(&mut *tx).await?;
    sqlx::query("INSERT INTO account_library_grants(account_id,library_id) SELECT $1,library_id FROM ferrex.broadcast_roots WHERE origin=$2")
        .bind(owner).bind(origin).execute(&mut *tx).await?;
    tx.commit().await?;
    assert_eq!(guide(&server, &auth).await.channels.len(), 1);
    assert!(recorder(&server, &auth).await.recordings.is_empty());
    server
        .get(&growing.manifest)
        .await
        .assert_status(StatusCode::NOT_FOUND);
    server
        .post(&format!("{ROOT}/screens/{}", growing.id))
        .add_header("authorization", auth.as_str())
        .await
        .assert_status(StatusCode::NOT_FOUND);
    let mut tx = pool.begin().await?;
    sqlx::query("DELETE FROM account_library_grants WHERE account_id=$1")
        .bind(owner)
        .execute(&mut *tx)
        .await?;
    sqlx::query("UPDATE account_content_policies SET all_libraries=true,revision=revision+1 WHERE account_id=$1")
        .bind(owner).execute(&mut *tx).await?;
    tx.commit().await?;
    // Restoring access permits a new tune. It must not revive the old
    // decoder ticket which observed the denial.
    server
        .get(&growing.manifest)
        .await
        .assert_status(StatusCode::NOT_FOUND);

    let live = tune(&server, &auth, target).await;
    server.get(&live.manifest).await.assert_status_ok();
    assert_eq!(tunes.load(Ordering::SeqCst), 2);

    // Revoking the provider has to close the actual stream even while
    // the player is idle. Check the old lease, before polling any TV API.
    let old = state.origins().get(origin).await?;
    assert_eq!(old.slots().in_use(), 1);
    let switch = at(ferrex_console::origins::SWITCH);
    let enable = async |enabled: bool| {
        server
            .put(&switch)
            .add_header("authorization", auth.as_str())
            .json(&ferrex_console::origins::Switch { enabled })
            .await
            .assert_status_ok();
    };
    enable(false).await;
    tokio::time::timeout(Duration::from_secs(6), async {
        old.ends().await;
        while old.slots().in_use() != 0 {
            sleep(Duration::from_millis(100)).await;
        }
    })
    .await
    .context("closing a revoked live connection")?;
    let hidden = guide(&server, &auth).await;
    assert!(hidden.sources.is_empty() && hidden.channels.is_empty());
    server
        .get(&live.manifest)
        .await
        .assert_status(StatusCode::NOT_FOUND);
    server
        .post("/api/v1/live/screens")
        .add_header("authorization", auth.as_str())
        .json(&target)
        .await
        .assert_status(StatusCode::NOT_FOUND);
    let saved = recorder(&server, &auth).await;
    assert_eq!(saved.recordings.len(), 1);
    assert_eq!(saved.recordings[0].id, item);
    assert!(saved.recordings[0].permanent);
    enable(true).await;
    assert_eq!(guide(&server, &auth).await.channels.len(), 1);
    server
        .get(&live.manifest)
        .await
        .assert_status(StatusCode::NOT_FOUND);
    let live = tune(&server, &auth, target).await;
    server.get(&live.manifest).await.assert_status_ok();

    // The provider audience gates the guide and new and active live
    // players. A published edition has its own local library grants.
    let (other, other_token) =
        common::create_test_account(&server, &state, "programme").await?;
    common::give_role(&state, other, "user").await?;
    let family = format!("Bearer {other_token}");
    let audience = at(ferrex_console::origins::AUDIENCE);
    let restrict = async |viewers: Option<Vec<Uuid>>| {
        server
            .put(&audience)
            .add_header("authorization", auth.as_str())
            .json(&ferrex_console::origins::Audience { viewers })
            .await
            .assert_status_ok();
    };
    let prior = state.origins().get(origin).await?;
    let opened_before_change = tunes.load(Ordering::SeqCst);
    restrict(Some(vec![other])).await;
    tokio::time::timeout(Duration::from_secs(4), prior.ends())
        .await
        .context("revoking a live provider connection")?;
    // Do not contact the screen for longer than its first retry.
    // A stalled or backgrounded player must not reopen the provider.
    tokio::time::timeout(Duration::from_secs(5), async {
        while prior.slots().in_use() != 0 || state.origins().in_use(origin) != 0
        {
            sleep(Duration::from_millis(40)).await;
        }
    })
    .await
    .context("releasing the withdrawn viewer's slot")?;
    sleep(Duration::from_secs(3)).await;
    assert_eq!(tunes.load(Ordering::SeqCst), opened_before_change);
    let hidden = guide(&server, &auth).await;
    assert!(hidden.sources.is_empty() && hidden.channels.is_empty());
    // Leave the original screen completely idle until the grant returns.
    assert_eq!(shortcuts(&server, &auth).await, GuideAccess::Recordings);
    server
        .post("/api/v1/live/screens")
        .add_header("authorization", auth.as_str())
        .json(&target)
        .await
        .assert_status(StatusCode::NOT_FOUND);
    let saved = recorder(&server, &auth).await;
    assert_eq!(saved.recordings.len(), 1);
    assert_eq!(saved.recordings[0].id, item);
    assert!(saved.recordings[0].permanent);
    refused_film("source-not-allowed").await;
    assert_eq!(guide(&server, &family).await.channels.len(), 1);
    let second = tune(&server, &family, target).await;
    server.get(&second.manifest).await.assert_status_ok();
    // Neither reusing an eligible consumer's feed nor closing it is
    // possible through a different account.
    server
        .post("/api/v1/live/screens")
        .add_header("authorization", auth.as_str())
        .json(&target)
        .await
        .assert_status(StatusCode::NOT_FOUND);
    let screen = format!("{ROOT}/screens/{}", second.id);
    server
        .delete(&screen)
        .add_header("authorization", auth.as_str())
        .await
        .assert_status(StatusCode::NO_CONTENT);
    server.get(&second.manifest).await.assert_status_ok();
    assert_eq!(tunes.load(Ordering::SeqCst), opened_before_change + 1);
    server
        .delete(&screen)
        .add_header("authorization", family.as_str())
        .await
        .assert_status(StatusCode::NO_CONTENT);
    restrict(None).await;
    assert_eq!(guide(&server, &auth).await.channels.len(), 1);
    server
        .get(&live.manifest)
        .await
        .assert_status(StatusCode::NOT_FOUND);
    let live = tune(&server, &auth, target).await;
    server.get(&live.manifest).await.assert_status_ok();

    // When two accounts share the channel and only one loses access,
    // the eligible viewer keeps the same screen across reconnection.
    let companion = tune(&server, &family, target).await;
    server.get(&companion.manifest).await.assert_status_ok();
    let before = tunes.load(Ordering::SeqCst);
    restrict(Some(vec![owner])).await;
    server
        .get(&companion.manifest)
        .await
        .assert_status(StatusCode::NOT_FOUND);
    tokio::time::timeout(Duration::from_secs(15), async {
        while tunes.load(Ordering::SeqCst) == before {
            sleep(Duration::from_millis(150)).await;
        }
    })
    .await
    .context("continuing a shared tune for the remaining viewer")?;
    server.get(&live.manifest).await.assert_status_ok();
    assert_eq!(state.origins().in_use(origin), 1);

    let mut form = active.sources[0].form.clone();
    form.values.insert(Field::RecordingsOnly, "true".into());
    let saved: Setup = payload(
        server
            .put(SETUP)
            .add_header("authorization", auth.as_str())
            .json(&Change {
                revision: active.revision,
                form,
                remove: false,
            })
            .await,
    );
    server
        .post(ACTIVATE)
        .add_header("authorization", auth.as_str())
        .json(&Activate {
            revision: saved.revision,
        })
        .await
        .assert_status_ok();
    server
        .get(&live.manifest)
        .await
        .assert_status(StatusCode::NOT_FOUND);
    assert!(!origins::find(&pool, origin).await?.unwrap().live);
    tokio::time::timeout(Duration::from_secs(6), async {
        while state.origins().in_use(origin) != 0 {
            sleep(Duration::from_millis(100)).await;
        }
    })
    .await?;
    let retained = offers().await;
    assert_eq!(retained.len(), 1);
    assert_eq!(retained[0].id, offer);
    check_range(range().await);
    stop.cancel();
    runner.await?;
    fixture.abort();
    Ok(())
}
