//! An authenticated group against the live router and its real hub.
//! All fixtures are synthetic references. No stream data or network
//! metadata provider is needed to verify ticket admission and receipts.
use super::*;
use ferrex_core::api::types::catalog as music;
use ferrex_settings::{
    Layer, Value,
    catalog::{experimental, folders},
};
use music::{CatalogReply, VERSION, VERSION_HEADER};
use v1::catalog as route;

async fn fixture(
    pool: &PgPool,
    root: &std::path::Path,
) -> Result<(music::LibraryId, music::ItemId)> {
    let library = music::LibraryId::new();
    let item = music::ItemId::generate();
    let edition = Uuid::new_v4();
    let rendition = Uuid::new_v4();
    let asset = Uuid::new_v4();
    let path = root.display().to_string();
    sqlx::query("INSERT INTO libraries(id,name,library_type,paths) VALUES($1,'Listening room','music',ARRAY[$2])")
        .bind(library.0).bind(&path).execute(pool).await?;
    sqlx::query(
        "INSERT INTO catalog_items(library_id,id,kind,family,title)
        VALUES($1,$2,'music.recording','music','Sample')",
    )
    .bind(library.0)
    .bind(item.0)
    .execute(pool)
    .await?;
    sqlx::query(r#"INSERT INTO catalog_media_notes(library_id,item_id,notes,search_text)
        VALUES($1,$2,'{"music":{"artists":["Studio"],"album_artists":["Compilation"]}}','Sample Studio')"#)
        .bind(library.0).bind(item.0).execute(pool).await?;
    sqlx::query(
        "INSERT INTO catalog_editions(library_id,item_id,id) VALUES($1,$2,$3)",
    )
    .bind(library.0)
    .bind(item.0)
    .bind(edition)
    .execute(pool)
    .await?;
    sqlx::query("INSERT INTO catalog_renditions(library_id,edition_id,id,content) VALUES($1,$2,$3,'audio')")
        .bind(library.0).bind(edition).bind(rendition).execute(pool).await?;
    sqlx::query("INSERT INTO catalog_assets(library_id,id,root_path,relative_path,byte_len,modified_ns,content,duration_ms)
        VALUES($1,$2,$3,'sample.flac',400,1000,'audio',42000)")
        .bind(library.0).bind(asset).bind(&path).execute(pool).await?;
    sqlx::query("INSERT INTO catalog_parts(library_id,rendition_id,id,position,asset_id) VALUES($1,$2,$3,0,$4)")
        .bind(library.0).bind(rendition).bind(Uuid::new_v4()).bind(asset).execute(pool).await?;
    Ok((library, item))
}

async fn post(
    console: &Console,
    auth: &str,
    path: &str,
    body: &impl serde::Serialize,
) -> axum_test::TestResponse {
    console
        .server
        .post(path)
        .add_header("authorization", auth)
        .add_header(VERSION_HEADER, VERSION)
        .json(body)
        .await
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn playlist_sockets_admit_exact_device_keep_a_single_listen_and_revoke_on_unpublish(
    pool: PgPool,
) -> Result<()> {
    let folder = tempfile::tempdir()?;
    let root = folder.path().join("music");
    std::fs::create_dir_all(&root)?;
    let mut settings = Layer::default();
    settings.set(experimental::MUSIC.setting(), Some(Value::Switch(true)));
    settings.set(
        folders::MUSIC.setting(),
        Some(Value::Text(root.display().to_string())),
    );
    let app = common::build_test_app_with_presets(
        pool.clone(),
        &ferrex_server::infra::startup::NoopStartupHooks,
        folder.path().to_owned(),
        settings,
    )
    .await?;
    let console = Console::start(&pool, app).await?;
    let (library, song) = fixture(&pool, &root).await?;
    let (author, guest) = accounts(&console, &pool).await?;
    let mut host = Screen::connect(&console, "anna", LISTENING_VERSION).await?;
    let mut viewer =
        Screen::connect(&console, "ben", LISTENING_VERSION).await?;
    let mut tablet =
        Screen::connect(&console, "anna", LISTENING_VERSION).await?;
    let directory = console
        .server
        .get(route::LIBRARIES)
        .add_header("authorization", &host.auth)
        .add_header(VERSION_HEADER, VERSION)
        .await;
    directory.assert_status_ok();
    let expected =
        data::<CatalogReply<serde_json::Value>>(directory.json()).scope;
    let make = music::PlaylistRequest {
        expected,
        library,
        action: music::PlaylistAction::Create {
            name: "Encore".into(),
            items: vec![song; 2],
            rule: None,
        },
    };
    let made = post(&console, &host.auth, route::PLAYLISTS, &make).await;
    made.assert_status_ok();
    let saved = data::<CatalogReply<music::PlaylistPage>>(made.json())
        .value
        .lists
        .remove(0);
    let station = saved.access.context("Music access")?.station;
    let share_path = v1::sharing::PLAYLIST
        .replace("{library}", &library.0.to_string())
        .replace("{id}", &saved.key.id.to_string());
    let owner = host.auth.clone();
    let set = |revision, visibility, people| {
        console
            .server
            .put(&share_path)
            .add_header("authorization", &owner)
            .json(&SetVisibilityRequest {
                expected_revision: revision,
                visibility,
                shared_user_ids: people,
                channel_progress: Some(ChannelProgress::Shared),
                music_assistant: None,
                record_listens: Some(true),
            })
    };
    set(1, SharingVisibility::Shared, vec![guest])
        .await
        .assert_status_ok();
    // An older build cannot accidentally play this as an ordinary list.
    let index = music::PlaylistRequest {
        action: music::PlaylistAction::Index { after: None },
        ..make
    };
    let old = post(&console, &host.auth, route::PLAYLISTS, &index).await;
    old.assert_status_ok();
    assert!(
        data::<CatalogReply<music::PlaylistPage>>(old.json())
            .value
            .lists
            .is_empty()
    );
    let current = post(
        &console,
        &host.auth,
        &format!("{}?listening=1", route::PLAYLISTS),
        &index,
    )
    .await;
    current.assert_status_ok();
    let shared =
        data::<CatalogReply<music::PlaylistPage>>(current.json()).value;
    assert_eq!(shared.lists.len(), 1);
    assert_eq!(
        shared.lists[0].access.context("current access")?.station,
        station
    );
    let watch = PartyRequest::WatchChannel {
        channel: station,
        alone: false,
    };
    viewer.request(watch.clone()).await?;
    let group = viewer
        .snapshot(|s| s.live().is_some_and(|l| l.channel == station))
        .await?;
    let occurrence = group.occurrence().context("occurrence")?;
    let live = group.live().context("station")?;
    let active = live.playlist.context("playlist")?;
    let file = group.media.as_ref().context("current track")?.file;
    assert!(group.shared && group.host() && group.code.is_none());
    assert_eq!(active.library, library.0);
    let open = music::PlaylistOpen {
        station,
        occurrence,
        file,
        request: music::OpenRequest {
            target: music::ItemRef {
                library,
                item: song,
            },
            edition: None,
            rendition: Some(music::RenditionId(active.rendition)),
            presentation: music::Presentation::Audio,
            outputs: music::Outputs {
                audio: true,
                ..Default::default()
            },
        },
    };
    let stranger =
        post(&console, &host.auth, route::PLAYLIST_OPEN, &open).await;
    assert_eq!(stranger.status_code().as_u16(), 404);
    for screen in [&mut host, &mut tablet] {
        screen.request(watch.clone()).await?;
        let joined = screen
            .snapshot(|s| s.occurrence() == Some(occurrence))
            .await?;
        assert!(
            !joined.host()
                && joined.can_control()
                && group.timeline == joined.timeline
        );
    }
    let wrong = music::PlaylistOpen {
        file: Uuid::new_v4(),
        ..open.clone()
    };
    let denied =
        post(&console, &viewer.auth, route::PLAYLIST_OPEN, &wrong).await;
    assert!(!denied.status_code().is_success());
    for screen in [&host, &tablet, &viewer] {
        let admitted =
            post(&console, &screen.auth, route::PLAYLIST_OPEN, &open).await;
        admitted.assert_status_ok();
        let answer = data::<CatalogReply<music::OpenPlan>>(admitted.json());
        let plan = answer.value;
        let lease = plan.lease.context("music lease")?.id;
        let m = plan.manifest;
        assert_eq!(music::playlist_file(&m), Some(file));
        let position = music::ScopedPosition {
            expected: answer.scope,
            command: music::SavePosition {
                operation_id: Uuid::new_v4(),
                expected_revision: 0,
                rendition: m.rendition,
                bookmark: music::Bookmark {
                    target: m.target,
                    edition: m.edition,
                    manifest_revision: m.revision,
                    location: music::Locator::Time {
                        part: m.parts[0].id,
                        offset_ms: 26_000,
                    },
                },
            },
            evidence: Some(music::PlaybackEvidence {
                lease,
                finished: false,
                played_ms: Some(24_000),
            }),
        };
        if screen.auth == host.auth {
            let crossed =
                post(&console, &tablet.auth, route::POSITION, &position).await;
            assert!(!crossed.status_code().is_success());
        }
        post(&console, &screen.auth, route::POSITION, &position)
            .await
            .assert_status_ok();
    }
    for user in [author, guest] {
        let plays: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM catalog_history
            WHERE account_id=$1 AND session_id=$2 AND counted_at IS NOT NULL",
        )
        .bind(user)
        .bind(occurrence)
        .fetch_one(&pool)
        .await?;
        assert_eq!(plays, 1);
    }
    host.request(PartyRequest::Find {
        room: group.room,
        catalog: PartyCatalog::Playlist {
            channel: station,
            occurrence,
        },
        offset: u32::MAX,
    })
    .await?;
    let PartyEvent::Results { page, .. } = host
        .wait_for(|event| matches!(event, PartyEvent::Results { .. }))
        .await?
    else {
        unreachable!()
    };
    assert_eq!(page.results.len(), 2);
    assert_eq!(page.results[0].title.as_str(), "1 · Sample · Studio");
    assert_eq!(page.results[1].title.as_str(), "2 · Sample · Studio");
    let PartyChoice::Queued { entry } = page.results[1].choice else {
        anyhow::bail!("missing second entry")
    };
    assert_ne!(entry, active.entry);
    let pick = PartyRequest::PlaylistPick {
        room: group.room,
        occurrence,
        revision: group.revision,
        entry,
    };
    host.request(pick.clone()).await?;
    let next = viewer
        .snapshot(|s| s.occurrence() != Some(occurrence))
        .await?;
    assert_eq!(next.target(), group.target());
    assert_eq!(next.live().unwrap().playlist.unwrap().entry, entry);
    host.request(pick).await?;
    host.wait_for(|event| {
        matches!(
            event,
            PartyEvent::Refused {
                problem: PartyProblem::Changed,
                ..
            }
        )
    })
    .await?;
    assert!(
        !post(&console, &viewer.auth, route::PLAYLIST_OPEN, &open)
            .await
            .status_code()
            .is_success()
    );
    set(2, SharingVisibility::Private, vec![])
        .await
        .assert_status_ok();
    viewer.wait_for_exit(group.room).await?;
    host.wait_for_exit(group.room).await?;
    tablet.wait_for_exit(group.room).await?;
    disconnect([host, viewer, tablet], console, pool).await
}

#[path = "playlist_desktop.rs"]
mod desktop;
