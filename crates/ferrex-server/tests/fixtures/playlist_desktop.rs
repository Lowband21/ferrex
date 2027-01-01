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
    let reader = name.starts_with("reader-");
    let account = match name {
        "receiver" | "reader-guest" => "ben",
        "reader-host" | "reader-receiver" | "targets-source"
        | "targets-receiver" | "targets-control" => "anna",
        v => v,
    };
    let auth = screens::device_login(c, account).await?;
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
            if name.starts_with("targets-") {
                "domains::ui::catalog::tests::group::targeted_group_desktop"
            } else if reader {
                "domains::ui::catalog::tests::group::reader_group_desktop"
            } else {
                "domains::ui::catalog::tests::group::playlist_group_desktop"
            },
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

struct Pair {
    console: Console,
    audio: music::ItemRef,
    picture: music::ItemRef,
    author: Uuid,
    guest: Uuid,
}

async fn recordings(pool: &PgPool, base: &Path, split: bool) -> Result<Pair> {
    let media = base.join("audio");
    let root = if split {
        media.join("shared")
    } else {
        media.clone()
    };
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
    let mut shelves = vec![("Music room", root.clone())];
    if split {
        let hidden = media.join("private");
        std::fs::create_dir_all(&hidden)?;
        for name in ["screen.mkv", "screen.mkv.ferrex.json"] {
            std::fs::rename(root.join(name), hidden.join(name))?;
        }
        shelves.push(("Screen room", hidden));
    }
    let mut settings = Layer::default();
    settings.set(experimental::MUSIC.setting(), Some(Value::Switch(true)));
    settings.set(
        folders::MUSIC.setting(),
        Some(Value::Text(media.display().to_string())),
    );
    let app = common::build_test_app_with_presets(
        pool.clone(),
        &ferrex_server::infra::startup::NoopStartupHooks,
        base.to_owned(),
        settings,
    )
    .await?;
    let console = Console::start(pool, app).await?;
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
    for (name, root) in shelves {
        let library = music::LibraryId::new();
        sqlx::query("INSERT INTO libraries(id,name,library_type,paths) VALUES($1,$3,'music',ARRAY[$2])")
        .bind(library.0).bind(root.to_str().unwrap()).bind(name).execute(pool).await?;
        let report = scanner
            .full(&CatalogSource {
                id: LibraryId(library.0),
                family: music::LibraryFamily::Music,
                roots: vec![root],
                watch: false,
            })
            .await?;
        assert_eq!(report.published, if split { 1 } else { 2 });
    }
    drop(scanner);
    let tracks:Vec<(Uuid,Uuid,bool)>=sqlx::query_as(
        "SELECT i.library_id,i.id,coalesce((n.notes#>>'{music,video}')::boolean,false) AS picture
           FROM catalog_items i JOIN catalog_media_notes n ON n.library_id=i.library_id AND n.item_id=i.id
          WHERE i.kind='music.recording' ORDER BY picture")
        .fetch_all(pool).await?;
    assert!(tracks.len() == 2 && !tracks[0].2 && tracks[1].2);
    let track = |index: usize| music::ItemRef {
        library: music::LibraryId(tracks[index].0),
        item: music::ItemId(tracks[index].1),
    };
    assert_eq!(track(0).library != track(1).library, split);
    let (author, guest) = accounts(&console, pool).await?;
    Ok(Pair {
        console,
        audio: track(0),
        picture: track(1),
        author,
        guest,
    })
}

async fn finish(
    mut first: Desktop,
    mut second: Desktop,
    mut third: Desktop,
    started: Instant,
) -> Result<()> {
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
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
#[ignore = "needs the ferrex-player-ui mpv test executable in FERREX_CATALOG_TRIAL"]
async fn playlist_three_native_desktops(pool: PgPool) -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let base = tmp.path().canonicalize()?;
    let Pair {
        console,
        audio,
        picture,
        author,
        guest,
    } = recordings(&pool, &base, false).await?;
    let library = audio.library;
    let (song, video) = (audio.item, picture.item);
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
    let second = launch(&console, &base, "ben", guest).await?;
    let third = launch(&console, &base, "receiver", guest).await?;
    finish(first, second, third, started).await?;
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

/// A shared collection may be readable without granting rights to every
/// recording. The shared room must re-evaluate each person's rights on
/// transition. Even the host's second device authenticates independently.
#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
#[ignore = "uses the native desktop executable in FERREX_CATALOG_TRIAL"]
async fn reader_three_native_desktops(pool: PgPool) -> Result<()> {
    use ferrex_core::{
        api::types::collections::{
            CollectionId, CollectionTarget, EditOrderedCollection,
            OrderedCollectionEdit,
        },
        database::repositories::collections::PostgresCollectionRepository,
    };

    let tmp = tempfile::tempdir()?;
    let base = tmp.path().canonicalize()?;
    let Pair {
        console,
        audio,
        picture,
        author,
        guest,
    } = recordings(&pool, &base, true).await?;
    sqlx::query("WITH restrict_guest AS (
        UPDATE account_content_policies SET all_libraries=false WHERE account_id=$1
        ) INSERT INTO account_library_grants(account_id,library_id) VALUES($1,$2)")
        .bind(guest).bind(audio.library.0).execute(&pool).await?;
    let id = CollectionId::new();
    sqlx::query("INSERT INTO collection_definitions(id,stable_key,title,owner_type,owner_user_id,
        kind,source,visibility,presentation,duplicate_policy)
        VALUES($1,$2,'Intervals','user',$3,'manual','manual','shared','playlist','keep_all')")
        .bind(id.0).bind(id.stable_key()).bind(author).execute(&pool).await?;
    sqlx::query("INSERT INTO collection_recipients(collection_id,user_id) VALUES($1,$2)")
        .bind(id.0).bind(guest).execute(&pool).await?;
    let repo = PostgresCollectionRepository::new(pool.clone());
    let features = CatalogFeatures {
        music: true,
        ..Default::default()
    };
    let page = repo.ordered_page(author, id, 0, features).await?;
    let targets = [audio, picture, audio]
        .into_iter()
        .map(|target| CollectionTarget::Catalog { target })
        .collect();
    repo.edit_ordered(
        author,
        id,
        EditOrderedCollection {
            operation_id: Uuid::new_v4(),
            expected_revision: page.revision,
            observation: page.observation,
            edits: vec![OrderedCollectionEdit::Append { targets }],
            keep_all: true,
        },
        features,
    )
    .await?;
    let saved = repo.ordered_page(author, id, 0, features).await?;
    let visible = repo.ordered_page(guest, id, 0, features).await?;
    assert!(saved.shared_source && saved.entries[1].available);
    assert_eq!(visible.total, 2);
    assert_eq!(
        visible.entries,
        [saved.entries[0].clone(), saved.entries[2].clone()]
    );

    let started = Instant::now();
    let mut first = launch(&console, &base, "reader-host", author).await?;
    loop {
        let started_audio:bool=sqlx::query_scalar("SELECT EXISTS(SELECT FROM catalog_leases WHERE account_id=$1 AND item_id=$2)")
            .bind(author).bind(audio.item.0).fetch_one(&pool).await?;
        if started_audio {
            break;
        }
        anyhow::ensure!(
            first.0.try_wait()?.is_none()
                && started.elapsed() < Duration::from_secs(30),
            "reader group did not open"
        );
        tokio::time::sleep(Duration::from_millis(75)).await;
    }
    let second = launch(&console, &base, "reader-guest", guest).await?;
    let third = launch(&console, &base, "reader-receiver", author).await?;
    finish(first, second, third, started).await?;
    let forbidden:bool=sqlx::query_scalar("SELECT EXISTS(SELECT FROM catalog_leases WHERE account_id=$1 AND library_id=$2)
          OR EXISTS(SELECT FROM catalog_history WHERE account_id=$1 AND library_id=$2)")
        .bind(guest).bind(picture.library.0).fetch_one(&pool).await?;
    assert!(!forbidden, "the restricted video was private to the host");
    let after = repo.ordered_page(author, id, 0, features).await?;
    assert_eq!(
        (saved.revision, saved.entries),
        (after.revision, after.entries)
    );
    eprintln!(
        "Three displays verified a restricted transition, the guest's redaction and an unchanged playlist."
    );
    drop(repo);
    screens::finish_server(console, pool).await
}

/// The same account has three working orders. Joining the first one must
/// preserve the prior cursor of the second and leave the third independent.
#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
#[ignore = "native desktop playback on three loopback connections"]
async fn targeted_three_native_desktops(pool: PgPool) -> Result<()> {
    use ferrex_core::{
        api::types::collections::{
            CollectionId, CollectionTarget, EditOrderedCollection,
            OrderedCollectionEdit,
        },
        database::repositories::collections::PostgresCollectionRepository,
    };
    let tmp = tempfile::tempdir()?;
    let base = tmp.path().canonicalize()?;
    let Pair {
        console,
        audio,
        picture,
        author,
        ..
    } = recordings(&pool, &base, true).await?;
    let id = CollectionId::new();
    sqlx::query("INSERT INTO collection_definitions(id,stable_key,title,owner_type,owner_user_id,
        kind,source,visibility,presentation,duplicate_policy)
        VALUES($1,$2,'Night','user',$3,'manual','manual','private','playlist','keep_all')")
        .bind(id.0).bind(id.stable_key()).bind(author).execute(&pool).await?;
    let repo = PostgresCollectionRepository::new(pool.clone());
    let features = CatalogFeatures {
        music: true,
        ..Default::default()
    };
    let page = repo.ordered_page(author, id, 0, features).await?;
    let targets = [audio, picture, audio]
        .into_iter()
        .map(|target| CollectionTarget::Catalog { target })
        .collect();
    repo.edit_ordered(
        author,
        id,
        EditOrderedCollection {
            operation_id: Uuid::new_v4(),
            expected_revision: page.revision,
            observation: page.observation,
            edits: vec![OrderedCollectionEdit::Append { targets }],
            keep_all: true,
        },
        features,
    )
    .await?;
    let before = repo.ordered_page(author, id, 0, features).await?;
    let started = Instant::now();
    let first = launch(&console, &base, "targets-source", author).await?;
    let third = launch(&console, &base, "targets-control", author).await?;
    let second = launch(&console, &base, "targets-receiver", author).await?;
    finish(first, second, third, started).await?;
    let saved:bool=sqlx::query_scalar("SELECT EXISTS(SELECT FROM working_orders
        WHERE account_id=$1 AND cursor_index=2 AND total=3 AND show_recent
        AND (cursor_state->>'position_ms')::bigint>=2600 AND cursor_state->>'finished'='false')")
        .bind(author).fetch_one(&pool).await?;
    assert!(saved, "the receiver can return to the second occurrence");
    let after = repo.ordered_page(author, id, 0, features).await?;
    assert_eq!(
        (before.revision, before.entries),
        (after.revision, after.entries)
    );
    eprintln!(
        "Three active playbacks verified passive selection, Add here, source approval, remote Play and the displaced cursor."
    );
    drop(repo);
    screens::finish_server(console, pool).await
}
