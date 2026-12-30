//! Three independent desktop processes with actual authorization, libmpv,
//! local loopback delivery and the same server that manages the group.
use super::*;
use ferrex_core::{
    database::repositories::catalog::{
        CatalogFeatures, CatalogSource, PostgresCatalogRepository,
    },
    domain::scan::{
        actors::folder::ScannerFileFilterPolicy, catalog::MediaTools,
        orchestration::catalog::CatalogScanner,
    },
};
use std::{
    io::Write,
    path::Path,
    process::{Child, Command, Stdio},
    time::Instant,
};

struct Desktop(Child);
impl Drop for Desktop {
    fn drop(&mut self) {
        if self.0.try_wait().ok().flatten().is_none() {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }
}

async fn launch(
    c: &Console,
    base: &Path,
    name: &str,
    user: Uuid,
) -> Result<Desktop> {
    let auth =
        screens::device_login(c, if name == "receiver" { "ben" } else { name })
            .await?;
    let login = auth.strip_prefix("Bearer ").context("device login")?;
    let dir = base.join(name);
    let mut child = Desktop(
        Command::new(
            std::env::var_os("FERREX_CATALOG_TRIAL")
                .context("player binary")?,
        )
        .args([
            "--ignored",
            "--exact",
            "domains::ui::catalog::tests::group::playlist_group_desktop",
            "--nocapture",
        ])
        .env("FERREX_TEST_NULL_OUTPUT", "1")
        .env_remove("DATABASE_URL")
        .env_remove("DATABASE_URL_ADMIN")
        .env("XDG_CONFIG_HOME", dir.join("config"))
        .env("XDG_DATA_HOME", dir.join("data"))
        .env("XDG_CACHE_HOME", dir.join("cache"))
        .env("XDG_STATE_HOME", dir.join("state"))
        .stdin(Stdio::piped())
        .spawn()?,
    );
    let endpoint = c.server.server_address().context("no server address")?;
    writeln!(
        child.0.stdin.take().context("no input")?,
        "{} {user} {login} {name}",
        endpoint.as_str().trim_end_matches('/')
    )?;
    Ok(child)
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
#[ignore = "needs the ferrex-player-ui mpv test executable in FERREX_CATALOG_TRIAL"]
async fn playlist_three_native_desktops(pool: PgPool) -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let base = tmp.path().canonicalize()?;
    let root = base.join("audio");
    std::fs::create_dir_all(&root)?;
    let made = Command::new("ffmpeg")
        .args([
            "-v",
            "error",
            "-nostdin",
            "-f",
            "lavfi",
            "-i",
            "anullsrc=r=48000:cl=stereo:d=32",
            "-metadata",
            "title=Quiet interval",
            "-c:a",
            "flac",
        ])
        .arg(root.join("interval.flac"))
        .status()?;
    anyhow::ensure!(made.success(), "silent fixture");
    let video = Command::new("ffmpeg")
        .current_dir(&root)
        .args([
            "-v",
            "error",
            "-nostdin",
            "-f",
            "lavfi",
            "-i",
            "testsrc2=size=256x144:rate=12:duration=32",
            "-i",
            "interval.flac",
            "-map",
            "0:v:0",
            "-map",
            "1:a:0",
            "-c:v",
            "mpeg4",
            "-threads",
            "1",
            "-c:a",
            "copy",
            "-metadata",
            "title=Calibration video",
            "screen.mkv",
        ])
        .status()?;
    anyhow::ensure!(video.success(), "silent video fixture");
    for name in ["interval.flac", "screen.mkv"] {
        std::fs::write(
            root.join(format!("{name}.ferrex.json")),
            r#"{"recording":"test-signal","same_timeline":true}"#,
        )?;
    }
    let mut settings = Layer::default();
    settings.set(experimental::MUSIC.setting(), Some(Value::Switch(true)));
    settings.set(
        folders::MUSIC.setting(),
        Some(Value::Text(root.display().to_string())),
    );
    let app = common::build_test_app_with_presets(
        pool.clone(),
        &ferrex_server::infra::startup::NoopStartupHooks,
        base.clone(),
        settings,
    )
    .await?;
    let console = Console::start(&pool, app).await?;
    let library = music::LibraryId::new();
    sqlx::query("INSERT INTO libraries(id,name,library_type,paths) VALUES($1,'Music room','music',ARRAY[$2])")
        .bind(library.0).bind(root.to_str().unwrap()).execute(&pool).await?;
    let scanner = CatalogScanner::new(
        PostgresCatalogRepository::new(pool.clone()).with_features(
            CatalogFeatures {
                music: true,
                ..Default::default()
            },
        ),
        ScannerFileFilterPolicy::default(),
        MediaTools::default(),
        Duration::ZERO,
    );
    let report = scanner
        .full(&CatalogSource {
            id: LibraryId(library.0),
            family: music::LibraryFamily::Music,
            roots: vec![root],
            watch: false,
        })
        .await?;
    assert_eq!(report.published, 2);
    drop(scanner);
    let tracks:Vec<(Uuid,bool)>=sqlx::query_as(
        "SELECT i.id,coalesce((n.notes#>>'{music,video}')::boolean,false) AS picture
           FROM catalog_items i JOIN catalog_media_notes n ON n.library_id=i.library_id AND n.item_id=i.id
          WHERE i.library_id=$1 AND i.kind='music.recording' ORDER BY picture")
        .bind(library.0).fetch_all(&pool).await?;
    assert!(tracks.len() == 2 && !tracks[0].1 && tracks[1].1);
    let song = music::ItemId(tracks[0].0);
    let video = music::ItemId(tracks[1].0);
    let (author, guest) = accounts(&console, &pool).await?;
    let owner = screens::device_login(&console, "anna").await?;
    let directory = console
        .server
        .get(route::LIBRARIES)
        .add_header("authorization", &owner)
        .add_header(VERSION_HEADER, VERSION)
        .await;
    directory.assert_status_ok();
    let make = music::PlaylistRequest {
        expected: data::<CatalogReply<serde_json::Value>>(directory.json())
            .scope,
        library,
        action: music::PlaylistAction::Create {
            name: "Intervals".into(),
            items: vec![song, song, video],
            rule: None,
        },
    };
    let made = post(
        &console,
        &owner,
        &format!("{}?listening=1", route::PLAYLISTS),
        &make,
    )
    .await;
    made.assert_status_ok();
    let saved = data::<CatalogReply<music::PlaylistPage>>(made.json())
        .value
        .lists
        .remove(0);
    let station = saved.access.context("published music")?.station;
    let path = v1::sharing::PLAYLIST
        .replace("{library}", &library.0.to_string())
        .replace("{id}", &saved.key.id.to_string());
    console
        .server
        .put(&path)
        .add_header("authorization", &owner)
        .json(&SetVisibilityRequest {
            expected_revision: 1,
            visibility: SharingVisibility::Shared,
            shared_user_ids: vec![guest],
            channel_progress: Some(ChannelProgress::Shared),
            music_assistant: None,
            record_listens: Some(false),
        })
        .await
        .assert_status_ok();

    let mut first = launch(&console, &base, "anna", author).await?;
    let started = Instant::now();
    loop {
        let ready:bool=sqlx::query_scalar("SELECT EXISTS(SELECT FROM catalog_leases WHERE account_id=$1 AND playlist_station=$2 AND playlist_occurrence IS NOT NULL)")
            .bind(author).bind(station).fetch_one(&pool).await?;
        if ready {
            break;
        }
        anyhow::ensure!(
            first.0.try_wait()?.is_none()
                && started.elapsed() < Duration::from_secs(35),
            "group did not open"
        );
        tokio::time::sleep(Duration::from_millis(75)).await;
    }
    let mut second = launch(&console, &base, "ben", guest).await?;
    let mut third = launch(&console, &base, "receiver", guest).await?;
    loop {
        let one = first.0.try_wait()?;
        let two = second.0.try_wait()?;
        let three = third.0.try_wait()?;
        anyhow::ensure!(
            [one, two, three]
                .iter()
                .flatten()
                .all(|status| status.success()),
            "native group playback failed"
        );
        if one.is_some() && two.is_some() && three.is_some() {
            break;
        }
        anyhow::ensure!(
            started.elapsed() < Duration::from_secs(80),
            "native group timeout"
        );
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    let counts:(i64,i64,i64)=sqlx::query_as("SELECT
        (SELECT count(*) FROM catalog_history WHERE library_id=$1),
        (SELECT count(*) FROM catalog_play_queues WHERE library_id=$1 AND account_id=$2 AND playlist_station=$3 AND NOT playlist_listens AND synchronized
            AND cursor_index=1 AND position_ms>0 AND listening_station IS NOT NULL),
        (SELECT count(*) FROM catalog_playlist_places p JOIN catalog_playlist_entries e ON e.id=p.entry AND e.library_id=$1
         WHERE p.station=$3 AND p.viewer IS NULL AND e.position=1 AND p.position_ms>0)")
        .bind(library.0).bind(guest).bind(station).fetch_one(&pool).await?;
    assert_eq!(
        counts,
        (0, 1, 1),
        "independent history, private queue, shared repeat"
    );
    eprintln!(
        "Two listeners switched to video and back to the second audio occurrence together. A paused private queue survived Add, Remove and Move, then advanced once at EOF with no play history."
    );
    screens::finish_server(console, pool).await
}
