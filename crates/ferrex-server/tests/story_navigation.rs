//! Follow a signed-in viewer through a detour using production middleware,
//! the local inspector and the clip compiler.
mod common;
#[path = "fixtures/console.rs"]
mod console;
#[path = "story_navigation/cut.rs"]
mod cut;
#[path = "story_navigation/dialogue.rs"]
mod dialogue;
#[path = "story_navigation/familiar.rs"]
mod familiar;
#[path = "story_navigation/party.rs"]
mod party;
#[path = "story_navigation/pause.rs"]
mod pause;

use anyhow::Result;
use axum::http::StatusCode;
use axum_test::TestResponse;
use console::{Console, data};
use ferrex_core::{
    api::types::story::{StoryMiss, StoryResult, StorySource},
    database::repositories::story::{StoryError, StoryRepository},
};
use serde_json::{Value, json};
use sqlx::PgPool;
use std::{path::Path, process::Command};
use uuid::Uuid;

/// The HTTP fixture runs the scanner mailbox even with no scan workers.
/// A websocket can also be completing its disconnect when the last
/// response arrives. Keep one independent connection to this isolated
/// test database until PostgreSQL has observed the other clients leave.
async fn finish_server(c: Console, pool: PgPool) -> Result<()> {
    use sqlx::Connection;
    c.state
        .scan_control()
        .orchestrator()
        .runtime()
        .shutdown()
        .await?;
    drop(c);
    let mut observer = pool.acquire().await?.detach();
    let deadline =
        tokio::time::Instant::now() + std::time::Duration::from_secs(5);
    // A dropped SQLx connection pings asynchronously before returning
    // to the idle queue. Let those returns complete before closing the
    // pool, including the last request from a disconnecting screen.
    while pool.num_idle() < pool.size() as usize {
        if tokio::time::Instant::now() >= deadline {
            anyhow::bail!("test pool still has checked-out connections");
        }
        tokio::time::sleep(std::time::Duration::from_millis(5)).await;
    }
    loop {
        tokio::time::timeout_at(deadline, pool.close()).await?;
        let clients = sqlx::query_scalar::<_, i64>(
            "SELECT count(*) FROM pg_stat_activity WHERE datname=current_database()
               AND pid <> pg_backend_pid() AND backend_type='client backend'",
        ).fetch_one(&mut observer).await?;
        if clients == 0 {
            break;
        }
        if tokio::time::Instant::now() >= deadline {
            // Exclude statement text and parameters from diagnostics.
            let remaining = sqlx::query_as::<_, (String, String, i64, i64)>(
                "SELECT coalesce(state,'unknown'), coalesce(wait_event,'-'),
                    (1000 * extract(epoch FROM now() - backend_start))::bigint,
                    coalesce((1000 * extract(epoch FROM now() - state_change))::bigint,-1)
                 FROM pg_stat_activity WHERE datname=current_database()
                   AND pid <> pg_backend_pid() AND backend_type='client backend'",
            ).fetch_all(&mut observer).await?;
            let size = pool.size();
            anyhow::bail!("test pool size {size}, remaining: {remaining:?}");
        }
        tokio::time::sleep(std::time::Duration::from_millis(25)).await;
    }
    observer.close().await?;
    Ok(())
}

/// The throwaway bearer travels over an anonymous pipe. Give each player
/// its own settings and no access to the disposable database connection.
async fn desktop(
    work: &Path,
    test: &str,
    input: impl serde::Serialize,
) -> Result<tokio::process::Child> {
    use anyhow::Context;
    use tokio::io::AsyncWriteExt;
    let binary = std::env::var_os("FERREX_STORY_TRIAL")
        .context("desktop tests required")?;
    std::fs::create_dir_all(work)?;
    let name = format!("domains::player::story::replay::live::{test}");
    let mut child = tokio::process::Command::new(binary)
        .args(["--ignored", "--exact", &name, "--nocapture"])
        .env("FERREX_TEST_NULL_OUTPUT", "1")
        .env("FERREX_STORY_OBSERVATION", work)
        .env_remove("DATABASE_URL")
        .env_remove("DATABASE_URL_ADMIN")
        .env("XDG_CONFIG_HOME", work.join("client/config"))
        .env("XDG_DATA_HOME", work.join("client/data"))
        .env("XDG_CACHE_HOME", work.join("client/cache"))
        .env("XDG_STATE_HOME", work.join("client/state"))
        .stdin(std::process::Stdio::piped())
        .kill_on_drop(true)
        .spawn()?;
    child
        .stdin
        .take()
        .context("client input")?
        .write_all(&serde_json::to_vec(&input)?)
        .await?;
    Ok(child)
}

fn film(path: &Path) -> Result<()> {
    let status = Command::new("ffmpeg")
        .args([
            "-v",
            "error",
            "-y",
            "-f",
            "lavfi",
            "-i",
            "testsrc2=s=160x90:r=24:d=25",
            "-f",
            "lavfi",
            "-i",
            "sine=frequency=300:duration=25",
            "-c:v",
            "libx264",
            "-preset",
            "ultrafast",
            "-g",
            "48",
            "-c:a",
            "aac",
        ])
        .arg(path)
        .status()?;
    anyhow::ensure!(status.success(), "could not make the test film");
    Ok(())
}

async fn add_film(pool: &PgPool, path: &Path) -> Result<Uuid> {
    let id = Uuid::now_v7();
    let library = Uuid::now_v7();
    sqlx::query(
        "INSERT INTO libraries (id,name,library_type,paths)
                 VALUES ($1,'Short films','movies',ARRAY[$2])",
    )
    .bind(library)
    .bind(path.parent().unwrap().to_str().unwrap())
    .execute(pool)
    .await?;
    sqlx::query(
        "INSERT INTO media_files
        (id,library_id,media_id,media_type,file_path,filename,file_size)
        VALUES ($1,$2,$3,'movie',$4,'story.mkv',$5)",
    )
    .bind(id)
    .bind(library)
    .bind(Uuid::now_v7())
    .bind(path.to_str().unwrap())
    .bind(path.metadata()?.len() as i64)
    .execute(pool)
    .await?;
    Ok(id)
}

impl Console {
    async fn with_story(pool: &PgPool) -> Result<Self> {
        let c = Self::open(pool).await?;
        setting(&c, "experimental.story", true).await;
        Ok(c)
    }
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn operator_opt_in_precedes_consent_and_preserves_it(
    pool: PgPool,
) -> Result<()> {
    let c = Console::open(&pool).await?;
    let access = || {
        c.server
            .get("/api/v1/users/me/content-access")
            .add_header("authorization", &c.bearer)
    };
    let blocked = async || {
        let response = access().await;
        response.assert_status_ok();
        response.assert_header("x-ferrex-story", "off");
        let lease = access()
            .add_header("x-ferrex-content-lease", "2")
            .add_header(
                "x-ferrex-verification-nonce",
                Uuid::new_v4().simple().to_string(),
            )
            .await;
        lease.assert_status_ok();
        lease.assert_header("x-ferrex-story", "off");
        for path in ["/api/v1/story/settings", "/api/v1/story/edits"] {
            let reply = c
                .server
                .get(path)
                .add_header("authorization", &c.bearer)
                .await;
            reply.assert_status(StatusCode::NOT_FOUND);
            reply.assert_header("cache-control", "private, no-store");
        }
        for path in ["coverage", "context", "preview", "together", "edits"] {
            c.server
                .post(&format!("/api/v1/story/{path}"))
                .add_header("authorization", &c.bearer)
                .json(&json!({}))
                .await
                .assert_status(StatusCode::NOT_FOUND);
        }
        c.server
            .put("/api/v1/story/settings")
            .add_header("authorization", &c.bearer)
            .json(&json!({"enabled":true}))
            .await
            .assert_status(StatusCode::NOT_FOUND);
    };
    blocked().await;
    setting(&c, "experimental.story", true).await;
    assert!(!access().await.headers().contains_key("x-ferrex-story"));
    let enrolled = async || {
        let choice: Value = c.get("/api/v1/story/settings").await;
        choice["enabled"].as_bool().unwrap()
    };
    assert!(!enrolled().await);
    settings(&c, true).await;
    let folder = tempfile::tempdir()?;
    let path = folder.path().join("story.mkv");
    film(&path)?;
    let file = add_film(&pool, &path).await?;
    let endpoint = format!("/api/v1/story/source/{file}");
    let src: StorySource = c.get(&endpoint).await;
    record(&c, &src, &[(0, 8_000)]).await.assert_status_ok();
    let reel = preview(&c, &src, "recap", 8_000).await.reel.unwrap();
    let route = format!("/api/v1/story/reels/{}", reel.id);
    read(&c, &route, &c.bearer)
        .await
        .assert_status(StatusCode::PARTIAL_CONTENT);

    setting(&c, "experimental.story", false).await;
    blocked().await;
    read(&c, &route, &c.bearer).await.assert_status_not_found();
    record(&c, &src, &[(8_000, 12_000)])
        .await
        .assert_status_not_found();
    setting(&c, "experimental.story", true).await;
    assert!(enrolled().await);
    read(&c, &route, &c.bearer).await.assert_status_not_found();
    let retained: String =
        sqlx::query_scalar("SELECT played::text FROM story_coverage")
            .fetch_one(&pool)
            .await?;
    assert_eq!(retained, "{[0,8000)}");
    finish_server(c, pool).await
}

async fn settings(c: &Console, enabled: bool) {
    let r = c
        .server
        .put("/api/v1/story/settings")
        .add_header("authorization", &c.bearer)
        .json(&json!({"enabled":enabled}))
        .await;
    r.assert_status_ok();
    assert_eq!(r.json::<Value>()["data"]["enabled"], enabled);
    let read = c
        .server
        .get("/api/v1/story/settings")
        .add_header("authorization", &c.bearer)
        .await;
    read.assert_status_ok();
    read.assert_header("cache-control", "private, no-store");
    assert_eq!(read.json::<Value>()["data"]["enabled"], enabled);
}

async fn subtitle_search(c: &Console, enabled: bool) {
    setting(c, "subtitles.search.enabled", enabled).await
}

async fn setting(c: &Console, key: &str, value: impl serde::Serialize) {
    use ferrex_settings::wire::{SETTINGS, SettingsView};
    let view: SettingsView = c.get(SETTINGS).await;
    let body = json!({"revision":view.revision,"changes":[
        {"key":key,"value":value}
    ]});
    c.server
        .put(SETTINGS)
        .add_header("authorization", &c.bearer)
        .json(&body)
        .await
        .assert_status_ok();
}

async fn record(
    c: &Console,
    src: &StorySource,
    spans: &[(u64, u64)],
) -> TestResponse {
    let spans: Vec<_> = spans
        .iter()
        .map(|(start, end)| json!({"start_ms":start,"end_ms":end}))
        .collect();
    c.server.post("/api/v1/story/coverage")
        .add_header("authorization", &c.bearer)
        .json(&json!({"file_id":src.file_id,"revision":src.revision,"spans":spans})).await
}

async fn preview(
    c: &Console,
    src: &StorySource,
    mode: &str,
    at: u64,
) -> StoryResult {
    let r = c
        .server
        .post("/api/v1/story/preview")
        .add_header("authorization", &c.bearer)
        .json(&json!({"file_id":src.file_id,"revision":src.revision,
            "position_ms":at,"mode":mode}))
        .await;
    r.assert_status_ok();
    data(r.json())
}

async fn read(c: &Console, path: &str, auth: &str) -> TestResponse {
    c.server
        .get(path)
        .add_header("authorization", auth)
        .add_header("range", "bytes=0-31")
        .await
}

// Check the contents, including existing resume values. A count alone
// would miss an accidental update to the paused movie.
async fn ordinary(pool: &PgPool) -> Result<Value> {
    Ok(sqlx::query_scalar("SELECT jsonb_build_object(
        'watch_viewings',(SELECT jsonb_agg(to_jsonb(x) ORDER BY to_jsonb(x)) FROM watch_viewings x),
        'watch_events',(SELECT jsonb_agg(to_jsonb(x) ORDER BY to_jsonb(x)) FROM watch_events x),
        'playback_history',(SELECT jsonb_agg(to_jsonb(x) ORDER BY to_jsonb(x)) FROM playback_history x),
        'playbacks',(SELECT jsonb_agg(to_jsonb(x) ORDER BY to_jsonb(x)) FROM playbacks x),
        'playback_continuations',(SELECT jsonb_agg(to_jsonb(x) ORDER BY to_jsonb(x)) FROM playback_continuations x),
        'user_watch_progress',(SELECT jsonb_agg(to_jsonb(x) ORDER BY to_jsonb(x)) FROM user_watch_progress x),
        'user_episode_state',(SELECT jsonb_agg(to_jsonb(x) ORDER BY to_jsonb(x)) FROM user_episode_state x),
        'user_resume_movies',(SELECT jsonb_agg(to_jsonb(x) ORDER BY to_jsonb(x)) FROM user_resume_movies x),
        'user_resume_episodes',(SELECT jsonb_agg(to_jsonb(x) ORDER BY to_jsonb(x)) FROM user_resume_episodes x),
        'user_global_watch_state',(SELECT jsonb_agg(to_jsonb(x) ORDER BY to_jsonb(x)) FROM user_global_watch_state x),
        'watch_ordinary_mutations',(SELECT jsonb_agg(to_jsonb(x) ORDER BY to_jsonb(x)) FROM watch_ordinary_mutations x),
        'channel_shared_cursors',(SELECT jsonb_agg(to_jsonb(x) ORDER BY to_jsonb(x)) FROM channel_shared_cursors x),
        'channel_source_states',(SELECT jsonb_agg(to_jsonb(x) ORDER BY to_jsonb(x)) FROM channel_source_states x),
        'channel_turns',(SELECT jsonb_agg(to_jsonb(x) ORDER BY to_jsonb(x)) FROM channel_turns x),
        'channel_item_progress',(SELECT jsonb_agg(to_jsonb(x) ORDER BY to_jsonb(x)) FROM channel_item_progress x),
        'channel_turn_item_states',(SELECT jsonb_agg(to_jsonb(x) ORDER BY to_jsonb(x)) FROM channel_turn_item_states x),
        'watch_command_receipts',(SELECT jsonb_agg(to_jsonb(x) ORDER BY to_jsonb(x)) FROM watch_command_receipts x)
        )")
        .fetch_one(pool).await?)
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn recap_is_a_private_detour_with_an_erasable_history(
    pool: PgPool,
) -> Result<()> {
    let folder = tempfile::tempdir()?;
    let path = folder.path().join("story.mkv");
    film(&path)?;
    let c = Console::with_story(&pool).await?;
    let file = add_film(&pool, &path).await?;
    let endpoint = format!("/api/v1/story/source/{file}");
    let off: StorySource = c.get(&endpoint).await;
    assert!(!off.enabled);
    assert!(off.can_manage);
    record(&c, &off, &[(0, 8_000)])
        .await
        .assert_status(StatusCode::CONFLICT);
    settings(&c, true).await;
    let src: StorySource = c.get(&endpoint).await;
    assert!(src.enabled);
    assert_ne!(src.revision, off.revision);
    assert_eq!(src.file_revision.len(), 64);
    assert_eq!(src.file_revision, off.file_revision);
    sqlx::query("INSERT INTO user_watch_progress
        (user_id,media_uuid,media_type,position,duration,last_watched,updated_at)
        SELECT u.id,f.media_id,0,24.0,25.0,4321,4321 FROM users u CROSS JOIN media_files f
        WHERE u.username='anna' AND f.id=$1").bind(file).execute(&pool).await?;
    let before = ordinary(&pool).await?;
    let empty = preview(&c, &src, "recap", 20_000).await;
    assert!(empty.reel.is_none());
    assert_eq!(empty.reason, Some(StoryMiss::NoCoverage));
    for invalid in [
        vec![],
        vec![(5_000, 4_000)],
        vec![(0, 80_000)],
        vec![(1, 5)],
    ] {
        record(&c, &src, &invalid)
            .await
            .assert_status(StatusCode::UNPROCESSABLE_ENTITY);
    }
    record(&c, &src, &[(0, 4_500), (12_000, 24_000)])
        .await
        .assert_status_ok();
    record(&c, &src, &[(4_000, 8_000)]).await.assert_status_ok();
    let covered: String =
        sqlx::query_scalar("SELECT played::text FROM story_coverage")
            .fetch_one(&pool)
            .await?;
    assert_eq!(covered, "{[0,8000),[12000,24000)}");
    let silent = preview(&c, &src, "callback", 18_000).await;
    assert!(silent.reel.is_none());
    assert_eq!(silent.reason, Some(StoryMiss::NoDialogue));
    let reel = preview(&c, &src, "recap", 18_000)
        .await
        .reel
        .expect("played tail");
    assert_eq!(reel.clips, 1);
    assert_eq!(reel.duration_ms, 6_000);
    let route = format!("/api/v1/story/reels/{}", reel.id);

    c.server
        .get(&route)
        .add_header("authorization", &c.bearer)
        .await
        .assert_status(StatusCode::RANGE_NOT_SATISFIABLE);
    let piece = read(&c, &route, &c.bearer).await;
    piece.assert_status(StatusCode::PARTIAL_CONTENT);
    piece.assert_header("cache-control", "private, no-store");
    piece.assert_header("content-range", format!("bytes 0-31/{}", reel.bytes));
    assert_eq!(&piece.as_bytes()[4..8], b"ftyp");
    let login = json!({"username":"anna","password":"Password#123"});
    let token = c
        .server
        .post("/api/v1/auth/login")
        .json(&login)
        .await
        .json::<Value>()["data"]["access_token"]
        .as_str()
        .unwrap()
        .to_owned();
    read(&c, &route, &format!("Bearer {token}"))
        .await
        .assert_status_not_found();
    let from = format!("/api/v1/story/edits/from-replay/{}", reel.id);
    c.server
        .get(&from)
        .add_header("authorization", format!("Bearer {token}"))
        .await
        .assert_status_not_found();
    read(&c, &route, &c.bearer)
        .await
        .assert_status(StatusCode::PARTIAL_CONTENT);
    settings(&c, false).await;
    read(&c, &route, &c.bearer).await.assert_status_not_found();
    c.server
        .get(&from)
        .add_header("authorization", &c.bearer)
        .await
        .assert_status_not_found();
    let count: i64 = sqlx::query_scalar("SELECT count(*) FROM story_coverage")
        .fetch_one(&pool)
        .await?;
    assert_eq!(count, 0);
    settings(&c, true).await;
    record(&c, &src, &[(2_000, 5_000)])
        .await
        .assert_status(StatusCode::CONFLICT);
    let fresh: StorySource = c.get(&endpoint).await;
    assert_eq!(fresh.file_revision, src.file_revision);
    assert_ne!(fresh.revision, src.revision);
    assert!(preview(&c, &fresh, "recap", 20_000).await.reel.is_none());
    // The same database identity can now point to a replacement.
    std::fs::OpenOptions::new()
        .write(true)
        .open(&path)?
        .set_len(path.metadata()?.len() + 1)?;
    let replaced: StorySource = c.get(&endpoint).await;
    assert_ne!(replaced.file_revision, fresh.file_revision);
    assert_ne!(replaced.revision, fresh.revision);
    record(&c, &fresh, &[(0, 1_000)])
        .await
        .assert_status(StatusCode::CONFLICT);
    assert_eq!(ordinary(&pool).await?, before);
    Ok(())
}

async fn episodes(pool: &PgPool, folder: &Path) -> Result<[Uuid; 3]> {
    let library = Uuid::now_v7();
    let series = Uuid::now_v7();
    let season = Uuid::now_v7();
    let video = folder.join("original.mkv");
    film(&video)?;
    sqlx::query(
        "INSERT INTO libraries(id,name,library_type,paths)
        VALUES($1,'Stories','tvshows',ARRAY[$2])",
    )
    .bind(library)
    .bind(folder.to_str().unwrap())
    .execute(pool)
    .await?;
    sqlx::query(
        "INSERT INTO series(id,library_id,tmdb_id,title)
        VALUES($1,$2,3917,'The crossing')",
    )
    .bind(series)
    .bind(library)
    .execute(pool)
    .await?;
    sqlx::query("INSERT INTO season_references
        (id,series_id,season_number,tmdb_series_id,library_id) VALUES($1,$2,1,3917,$3)")
        .bind(season).bind(series).bind(library).execute(pool).await?;
    let files = [Uuid::now_v7(), Uuid::now_v7(), Uuid::now_v7()];
    for (index, file) in files.iter().enumerate() {
        let path = folder.join(format!("{index}.mkv"));
        let size = std::fs::copy(&video, &path)?;
        let episode = Uuid::now_v7();
        sqlx::query(
            "INSERT INTO media_files(id,library_id,media_id,media_type,
            file_path,filename,file_size) VALUES($1,$2,$3,'episode',$4,$5,$6)",
        )
        .bind(file)
        .bind(library)
        .bind(episode)
        .bind(path.to_str().unwrap())
        .bind(format!("{index}.mkv"))
        .bind(size as i64)
        .execute(pool)
        .await?;
        sqlx::query("INSERT INTO episode_references(id,series_id,season_id,file_id,
            season_number,episode_number,tmdb_series_id) VALUES($1,$2,$3,$4,1,$5,3917)")
            .bind(episode).bind(series).bind(season).bind(file)
            .bind(index as i16+1).execute(pool).await?;
    }
    Ok(files)
}

async fn lines(
    pool: &PgPool,
    file: Uuid,
    words: &[(i64, i64, &str)],
) -> Result<Uuid> {
    let track:Uuid = sqlx::query_scalar("INSERT INTO transcript_sources
        (library_id,media_id,media_type,media_file_id,source_kind,language_code,
         source_key,source_content_hash,segment_count,extracted_at)
        SELECT library_id,media_id,media_type,id,'manual','en','first',repeat('a',64),
               $2,now() FROM media_files WHERE id=$1 RETURNING id")
        .bind(file).bind(words.len() as i32).fetch_one(pool).await?;
    for (i, (start, end, text)) in words.iter().enumerate() {
        sqlx::query("INSERT INTO transcript_segments
            (transcript_source_id,library_id,media_id,media_type,media_file_id,
             language_code,cue_index,start_ms,end_ms,cue_text,segment_hash)
            SELECT $1,library_id,media_id,media_type,id,'en',$2,$3,$4,$5,repeat('b',64)
            FROM media_files WHERE id=$6")
            .bind(track).bind(i as i32).bind(start).bind(end).bind(text).bind(file)
            .execute(pool).await?;
    }
    Ok(track)
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn the_selector_cannot_read_unseen_lines_or_newer_episodes(
    pool: PgPool,
) -> Result<()> {
    use ferrex_core::application::story::{self, Mode};

    let folder = tempfile::tempdir()?;
    let c = Console::with_story(&pool).await?;
    let [first, current, later] = episodes(&pool, folder.path()).await?;
    let opening = lines(
        &pool,
        first,
        &[
            (1500, 3500, "Seal the blue envelope."),
            (7700, 8200, "She hid the blue envelope."),
            (9000, 11000, "A blue envelope under the stairs."),
            (13_000, 14_000, "Where are the keys?"),
        ],
    )
    .await?;

    lines(
        &pool,
        current,
        &[
            (14_000, 16_000, "They found the blue envelope!"),
            (16_500, 17_200, "The envelope is empty."),
            (18_000, 19_000, "The letter was forged."),
        ],
    )
    .await?;
    lines(
        &pool,
        later,
        &[(1000, 2000, "The blue envelope was a trap.")],
    )
    .await?;
    settings(&c, true).await;
    for file in [first, current, later] {
        let src: StorySource =
            c.get(&format!("/api/v1/story/source/{file}")).await;
        record(&c, &src, &[(0, 8000), (12000, 24000)])
            .await
            .assert_status_ok();
    }

    let owner: Uuid =
        sqlx::query_scalar("SELECT id FROM users WHERE username='anna'")
            .fetch_one(&pool)
            .await?;
    let corpus = c
        .state
        .unit_of_work()
        .content_access
        .resolve_corpus(owner)
        .await?;
    let repo = StoryRepository::new(pool.clone());
    let cut = repo.source(&corpus, current).await?;
    let seen = repo.played(&corpus, &cut, 17_000, Some("en"), true).await?;
    let permitted = seen
        .spans
        .iter()
        .flat_map(|s| &s.cues)
        .map(|c| c.text.as_str())
        .collect::<Vec<_>>();
    assert_eq!(
        permitted,
        [
            "Seal the blue envelope.",
            "Where are the keys?",
            "They found the blue envelope!"
        ]
    );
    assert!(seen.spans.iter().all(|s| s.file != later));
    let reel = story::plan(&seen.spans, current, 17_000, Mode::Callback);
    let setup = reel.clips.first().expect("the earlier blue envelope");
    assert_eq!(setup.file, first);
    assert!(setup.end_ms <= 8_000);

    let source = cut.describe(true);
    assert!(
        preview(&c, &source, "callback", 17_000)
            .await
            .reel
            .is_none()
    );
    subtitle_search(&c, true).await;
    let choices = c.server.post("/api/v1/story/threads").add_header("authorization",&c.bearer)
        .json(&json!({"file_id":current,"revision":source.revision,"mode":"thread",
            "position_ms":17_000,"offset":0})).await;
    choices.assert_status_ok();
    choices.assert_header("cache-control", "private, no-store");
    assert_eq!(
        choices.json::<Value>()["data"]["phrases"],
        json!(["blue envelope"])
    );
    let began = std::time::Instant::now();
    let playable = preview(&c, &source, "callback", 17_000)
        .await
        .reel
        .expect("the earlier cue");
    let cold = began.elapsed();
    // Change all three excluded kinds of text. This includes a cue which
    // crosses the pause, one crossing a gap and dialogue in a later episode.
    let before = dialogue::download(&c, &playable).await?;
    let hidden = sqlx::query(
        "UPDATE transcript_segments SET cue_text='An entirely different ending'
        WHERE media_file_id=$1 OR (media_file_id=$2 AND end_ms > 17000)
           OR (media_file_id=$3 AND start_ms < 12000 AND end_ms > 8000)",
    )
    .bind(later)
    .bind(current)
    .bind(first)
    .execute(&pool)
    .await?;
    assert_eq!(hidden.rows_affected(), 5);
    let again = std::time::Instant::now();
    let warm = preview(&c, &source, "callback", 17_000)
        .await
        .reel
        .expect("same earlier cue");
    assert_eq!(playable.moments, warm.moments);
    assert_ne!(playable.id, warm.id);
    eprintln!(
        "Story indexed fixture, first={cold:?} second={:?} bytes={} footage_ms={}",
        again.elapsed(),
        playable.bytes,
        playable.duration_ms
    );
    let after = dialogue::download(&c, &warm).await?;
    assert!(
        before == after,
        "changing unseen text changed the playable bytes"
    );
    assert_eq!(playable.next_offset, warm.next_offset);
    let changed = repo.played(&corpus, &cut, 17_000, Some("en"), true).await?;
    assert_eq!(
        story::plan(&changed.spans, current, 17_000, Mode::Callback),
        reel
    );
    let updated=c.server.post("/api/v1/story/threads").add_header("authorization",&c.bearer)
        .json(&json!({"file_id":current,"revision":source.revision,"mode":"thread",
            "position_ms":17_000,"offset":0})).await;
    updated.assert_status_ok();
    assert_eq!(
        updated.json::<Value>()["data"],
        choices.json::<Value>()["data"]
    );
    // A warm cache cannot make an old answer available if its *played*
    // clue is gone. The same playhead must now produce an ordinary miss.
    let visible = sqlx::query(
        "UPDATE transcript_segments SET cue_text='We found a red scarf.'
        WHERE media_file_id=$1 AND start_ms=14000",
    )
    .bind(current)
    .execute(&pool)
    .await?;
    assert_eq!(visible.rows_affected(), 1);
    let missing = preview(&c, &source, "callback", 17_000).await;
    assert!(missing.reel.is_none());
    assert_eq!(missing.reason, Some(StoryMiss::NoMatch));
    assert!(missing.suggestions.is_none());
    // A literal recurrence is useful even when we cannot infer which
    // earlier exchange matters. Exclude the other occurrence behind a
    // gap, after the playhead and in the later episode.
    sqlx::query(
        "UPDATE transcript_segments SET cue_text='The envelope had a different ending.'
        WHERE media_file_id=$1 AND start_ms=14000",
    )
    .bind(current)
    .execute(&pool)
    .await?;
    let options = preview(&c, &source, "callback", 17_000).await;
    assert!(options.reel.is_none());
    assert_eq!(options.reason, Some(StoryMiss::NoMatch));
    assert_eq!(options.suggestions.unwrap().phrases, ["envelope"]);
    let route = format!("/api/v1/story/reels/{}", playable.id);
    read(&c, &route, &c.bearer)
        .await
        .assert_status(StatusCode::PARTIAL_CONTENT);
    let from = format!("/api/v1/story/edits/from-replay/{}", playable.id);
    let copy: Value = c.get(&from).await;
    assert_eq!(copy["sources"][0]["file_id"], first.to_string());
    assert_eq!(copy["sources"].as_array().unwrap().len(), 1);
    assert_eq!(
        copy["instructions"],
        json!({
            "scenes":[{"source":0,"start_ms":setup.start_ms,"end_ms":setup.end_ms}],
            "order":[0],"links":[]
        })
    );
    subtitle_search(&c, false).await;
    let hidden = preview(&c, &source, "callback", 17_000).await;
    assert!(hidden.reel.is_none() && hidden.suggestions.is_none());
    read(&c, &route, &c.bearer)
        .await
        .assert_status(StatusCode::CONFLICT);
    c.server
        .get(&from)
        .add_header("authorization", &c.bearer)
        .await
        .assert_status(StatusCode::CONFLICT);

    repo.verify(&corpus, &seen.evidence, true).await?;
    assert!(matches!(
        repo.verify(&corpus, &seen.evidence, false).await,
        Err(StoryError::Changed)
    ));
    sqlx::query(
        "UPDATE transcript_sources SET extracted_at='2000-01-01' WHERE id=$1",
    )
    .bind(opening)
    .execute(&pool)
    .await?;
    let stale = repo.played(&corpus, &cut, 17_000, None, true).await?;
    assert!(
        stale
            .spans
            .iter()
            .filter(|s| s.file == first)
            .all(|s| s.cues.is_empty())
    );
    assert!(matches!(
        repo.verify(&corpus, &seen.evidence, true).await,
        Err(StoryError::Changed)
    ));
    sqlx::query("UPDATE transcript_sources SET status='invalidated', invalidated_at=now()
        WHERE id=$1").bind(opening).execute(&pool).await?;
    assert!(matches!(
        repo.verify(&corpus, &seen.evidence, true).await,
        Err(StoryError::Changed)
    ));
    let old = repo.source(&corpus, first).await?.describe(true);
    std::fs::write(folder.path().join("0.mkv"), b"a different cut")?;
    record(&c, &old, &[(0, 3000)])
        .await
        .assert_status(StatusCode::CONFLICT);
    let replaced = repo.played(&corpus, &cut, 17_000, None, false).await?;
    assert!(replaced.spans.iter().all(|s| s.file == current));
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn a_portable_edit_and_its_links_live_apart_from_watch_progress(
    pool: PgPool,
) -> Result<()> {
    use ferrex_core::api::types::story::edit::{Saved, Window};
    let folder = tempfile::tempdir()?;
    let path = folder.path().join("story.mkv");
    film(&path)?;
    let c = Console::with_story(&pool).await?;
    let file = add_film(&pool, &path).await?;
    settings(&c, true).await;
    let src: StorySource = c.get(&format!("/api/v1/story/source/{file}")).await;
    let before = ordinary(&pool).await?;
    let bindings = json!([{"file_id":file,"revision":src.revision}]);
    let instructions = json!({
        "scenes":[
            {"source":0,"start_ms":500,"end_ms":3000},
            {"source":0,"start_ms":8000,"end_ms":9500},
            {"source":0,"start_ms":17000,"end_ms":19000}
        ],
        "order":[2,0,1],
        "links":[{"trigger":2,"requires":[1],"replay":[0]}]
    });
    let draft = c
        .server
        .post("/api/v1/story/edits/draft")
        .add_header("authorization", &c.bearer)
        .json(&json!({"sources":bindings,"instructions":instructions}))
        .await;
    draft.assert_status_ok();
    let manifest: Value = data(draft.json());
    let portable = manifest.to_string();
    for private in [
        c.bearer.as_str(),
        src.revision.as_str(),
        &file.to_string(),
        path.to_str().unwrap(),
        "anna",
        "file_id",
        "cue_text",
    ] {
        assert!(!portable.contains(private));
    }
    let mut wrong = manifest.clone();
    wrong["editions"][0]["sha256"] = Value::String("0".repeat(64));
    for (document, status) in [(&manifest, "exact"), (&wrong, "other_cut")] {
        let result = c
            .server
            .post("/api/v1/story/edits/inspect")
            .add_header("authorization", &c.bearer)
            .json(&json!({"manifest":document,"files":[file]}))
            .await;
        result.assert_status_ok();
        assert_eq!(
            result.json::<Value>()["data"]["sources"][0]["status"],
            status
        );
    }
    let save =
        |m: &Value| {
            c.server.post("/api/v1/story/edits")
        .add_header("authorization",&c.bearer)
        .json(&json!({"name":"The crossing","manifest":m,"sources":bindings}))
        };
    save(&wrong)
        .await
        .assert_status(StatusCode::UNPROCESSABLE_ENTITY);
    let saved = save(&manifest).await;
    saved.assert_status_ok();
    let edit: Saved = data(saved.json());
    let item = format!("/api/v1/story/edits/{}", edit.id);
    assert_eq!(c.get::<Value>(&item).await, manifest);
    let copy: Value = c.get(&format!("{item}/scenes")).await;
    assert_eq!(copy["sources"], bindings);
    assert_eq!(copy["instructions"]["order"], json!([2, 0, 1]));
    assert_eq!(copy["instructions"]["links"], json!([]));
    assert_eq!(
        c.get::<Value>("/api/v1/story/edits").await["edits"][0]["id"],
        edit.id.to_string()
    );
    assert_eq!(edit.duration_ms, 6000);
    let list = format!("/api/v1/story/edits?file_id={file}");
    assert_eq!(
        c.get::<Value>(&list).await["edits"][0]["id"],
        edit.id.to_string()
    );

    record(&c, &src, &[(0, 3000), (16000, 21000)])
        .await
        .assert_status_ok();
    assert!(preview(&c, &src, "callback", 20_000).await.reel.is_none());
    let missing = pause::context(&c, &src, 20_000).await;
    assert!(!missing.authored && missing.callback.is_some());
    record(&c, &src, &[(8000, 9500)]).await.assert_status_ok();
    let ready = pause::context(&c, &src, 20_000).await;
    assert!(ready.authored && ready.callback.is_none());
    assert!(ready.earlier.is_none() && ready.suggestions.is_none());
    let callback = preview(&c, &src, "callback", 20_000)
        .await
        .reel
        .expect("linked replay");
    assert_eq!(callback.duration_ms, 2500);
    let window = |include: bool| {
        c.server.post(&format!("{item}/window"))
        .add_header("authorization",&c.bearer)
        .json(&json!({"include_unseen":include,"start_ms":0,"expected_revision":0}))
    };
    window(false).await.assert_status_bad_request();
    let result = window(true).await;
    result.assert_status_ok();
    let full: Window = data(result.json());
    assert_eq!(full.reel.clips, 3);
    assert_eq!(full.reel.duration_ms, 6000);
    c.server
        .get(&format!("/api/v1/story/edits/from-replay/{}", full.reel.id))
        .add_header("authorization", &c.bearer)
        .await
        .assert_status_not_found();
    let progress =
        |reel: Uuid, ms: u64| {
            c.server.put(&format!("{item}/checkpoint"))
        .add_header("authorization",&c.bearer)
        .json(&json!({"reel_id":reel,"position_ms":ms,"expected_revision":0}))
        };
    progress(callback.id, 1000)
        .await
        .assert_status(StatusCode::UNPROCESSABLE_ENTITY);
    progress(full.reel.id, 6001)
        .await
        .assert_status(StatusCode::UNPROCESSABLE_ENTITY);
    progress(full.reel.id, 3050).await.assert_status_ok();
    progress(full.reel.id, 500)
        .await
        .assert_status(StatusCode::CONFLICT);
    window(true).await.assert_status(StatusCode::CONFLICT);
    assert_eq!(c.get::<Value>(&list).await["edits"][0]["position_ms"], 3050);
    assert_eq!(ordinary(&pool).await?, before);
    let route = format!("/api/v1/story/reels/{}", full.reel.id);
    read(&c, &route, &c.bearer)
        .await
        .assert_status(StatusCode::PARTIAL_CONTENT);
    c.server
        .delete(&item)
        .add_header("authorization", &c.bearer)
        .await
        .assert_status_ok();
    read(&c, &route, &c.bearer).await.assert_status_not_found();
    assert!(preview(&c, &src, "callback", 20_000).await.reel.is_none());
    save(&manifest).await.assert_status_ok();
    settings(&c, false).await;
    let count: i64 = sqlx::query_scalar("SELECT count(*) FROM story_edits")
        .fetch_one(&pool)
        .await?;
    assert_eq!(count, 0);
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn every_piece_rechecks_stream_permission_and_the_current_library_grant(
    pool: PgPool,
) -> Result<()> {
    let folder = tempfile::tempdir()?;
    let path = folder.path().join("story.mkv");
    film(&path)?;
    let mut c = Console::with_story(&pool).await?;
    let file = add_film(&pool, &path).await?;
    let (user, token) =
        common::create_test_account(&c.server, &c.state, "reader").await?;
    let admin = std::mem::replace(&mut c.bearer, format!("Bearer {token}"));
    let rbac = &c.state.unit_of_work().rbac;
    rbac.override_user_permission(user, "media:stream", true, user, None)
        .await?;
    settings(&c, true).await;
    let get = format!("/api/v1/story/source/{file}");
    let src: StorySource = c.get(&get).await;
    record(&c, &src, &[(0, 6000)]).await.assert_status_ok();
    let reel = preview(&c, &src, "recap", 6_000).await.reel.unwrap();
    let route = format!("/api/v1/story/reels/{}", reel.id);
    read(&c, &route, &admin).await.assert_status_not_found();
    read(&c, &route, &c.bearer)
        .await
        .assert_status(StatusCode::PARTIAL_CONTENT);
    rbac.override_user_permission(user, "media:stream", false, user, None)
        .await?;
    read(&c, &route, &c.bearer).await.assert_status_forbidden();
    rbac.override_user_permission(user, "media:stream", true, user, None)
        .await?;
    let policy = format!("/api/v1/admin/users/{user}/content-access");
    c.server.put(&policy).add_header("authorization",admin)
        .json(&json!({"expected_revision":1,"all_libraries":false,"library_ids":[]})).await
        .assert_status_ok();
    c.server
        .get(&get)
        .add_header("authorization", &c.bearer)
        .await
        .assert_status_not_found();
    read(&c, &route, &c.bearer).await.assert_status_not_found();
    rbac.override_user_permission(user, "media:stream", false, user, None)
        .await?;
    settings(&c, false).await;
    c.server
        .put("/api/v1/story/settings")
        .add_header("authorization", &c.bearer)
        .json(&json!({"enabled":true}))
        .await
        .assert_status_forbidden();
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn a_party_intersects_reports_before_reading_dialogue(
    pool: PgPool,
) -> Result<()> {
    let folder = tempfile::tempdir()?;
    let mut c = Console::with_story(&pool).await?;
    let [first, current, _] = episodes(&pool, folder.path()).await?;
    lines(
        &pool,
        first,
        &[
            (200, 700, "Only Anna saw this."),
            (2500, 3000, "We both saw this."),
            (4000, 6000, "This line crosses a gap."),
            (8000, 9000, "Only Ben saw this."),
        ],
    )
    .await?;
    let anna: Uuid =
        sqlx::query_scalar("SELECT id FROM users WHERE username='anna'")
            .fetch_one(&pool)
            .await?;
    let (ben, token) =
        common::create_test_account(&c.server, &c.state, "ben").await?;
    c.state
        .unit_of_work()
        .rbac
        .override_user_permission(ben, "media:stream", true, ben, None)
        .await?;
    settings(&c, true).await;
    let first_path = format!("/api/v1/story/source/{first}");
    let current_path = format!("/api/v1/story/source/{current}");
    let before: StorySource = c.get(&first_path).await;
    let now: StorySource = c.get(&current_path).await;
    record(&c, &before, &[(0, 5000), (10_000, 20_000)])
        .await
        .assert_status_ok();
    record(&c, &now, &[(0, 20_000)]).await.assert_status_ok();

    c.bearer = format!("Bearer {token}");
    settings(&c, true).await;
    let unit = c.state.unit_of_work();
    let a = unit.content_access.resolve_corpus(anna).await?;
    let b = unit.content_access.resolve_corpus(ben).await?;
    let repo = StoryRepository::new(pool.clone());
    let here = repo.source(&a, current).await?;
    let there = repo.source(&b, current).await?;
    let group = [(&a, &here), (&b, &there)];
    assert!(
        repo.common(&group, 17_000, None, true)
            .await?
            .0
            .spans
            .is_empty()
    );
    let then: StorySource = c.get(&first_path).await;
    let now: StorySource = c.get(&current_path).await;
    record(&c, &then, &[(2000, 11_000)])
        .await
        .assert_status_ok();
    record(&c, &now, &[(1000, 18_000)]).await.assert_status_ok();
    let (common, proofs) = repo.common(&group, 17_000, None, true).await?;
    let spans = common
        .spans
        .iter()
        .map(|s| (s.file, s.start_ms, s.end_ms))
        .collect::<Vec<_>>();
    assert_eq!(
        spans,
        [
            (first, 2000, 5000),
            (first, 10_000, 11_000),
            (current, 1000, 17_000)
        ]
    );
    let cues = common
        .spans
        .iter()
        .flat_map(|s| &s.cues)
        .map(|c| c.text.as_str())
        .collect::<Vec<_>>();
    assert_eq!(cues, ["We both saw this."]);
    repo.verify(&b, &proofs[&ben], true).await?;
    settings(&c, false).await;
    assert!(repo.verify(&b, &proofs[&ben], true).await.is_err());
    assert!(repo.common(&group, 17_000, None, true).await.is_err());
    repo.verify(&a, &common.evidence, true).await?;
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
#[ignore = "measure first and repeat requests against a generated 1080p film"]
async fn hd_replay_preparation(pool: PgPool) -> Result<()> {
    let folder = tempfile::tempdir()?;
    let path = folder.path().join("story.mkv");
    let status = Command::new("ffmpeg")
        .args([
            "-v",
            "error",
            "-nostdin",
            "-y",
            "-f",
            "lavfi",
            "-i",
            "testsrc2=s=1920x1080:r=24000/1001:d=21",
            "-f",
            "lavfi",
            "-i",
            "sine=frequency=440:sample_rate=48000:duration=21",
            "-c:v",
            "libx264",
            "-threads:v",
            "2",
            "-preset",
            "ultrafast",
            "-g",
            "96",
            "-c:a",
            "aac",
        ])
        .arg(&path)
        .status()?;
    anyhow::ensure!(status.success(), "could not prepare an HD film");
    let c = Console::with_story(&pool).await?;
    settings(&c, true).await;
    let file = add_film(&pool, &path).await?;
    let src: StorySource = c.get(&format!("/api/v1/story/source/{file}")).await;
    record(&c, &src, &[(7_150, 20_410)])
        .await
        .assert_status_ok();
    let before = ordinary(&pool).await?;
    let start = std::time::Instant::now();
    let first = preview(&c, &src, "recap", 20_275).await.reel.unwrap();
    let cold = start.elapsed();
    assert_eq!(first.duration_ms, 12_000);
    assert_eq!(first.moments[0].source_ms, 8_275);
    let start = std::time::Instant::now();
    let second = preview(&c, &src, "recap", 20_275).await.reel.unwrap();
    let warm = start.elapsed();
    assert_eq!(first.bytes, second.bytes);
    assert_ne!(first.id, second.id);
    let start = std::time::Instant::now();
    let path = format!("/api/v1/story/reels/{}", second.id);
    let mut requests = 0;
    let mut at = 0;
    while at < second.bytes {
        let end = second.bytes.min(at + 524_288);
        let response = c
            .server
            .get(&path)
            .add_header("authorization", &c.bearer)
            .add_header("range", format!("bytes={at}-{}", end - 1))
            .await;
        response.assert_status(StatusCode::PARTIAL_CONTENT);
        assert_eq!(response.as_bytes().len() as u64, end - at);
        at = end;
        requests += 1;
    }
    eprintln!(
        "Story HD 1080p footage_ms={} first={cold:?} repeat={warm:?} read={:?} requests={requests} bytes={at}",
        first.duration_ms,
        start.elapsed()
    );
    // A decoder may be reading out of order while the same viewer starts
    // another preparation. Verify that the active lease survives both
    // the burst and the publication of a different cut.
    let start = std::time::Instant::now();
    let burst = async {
        let reads = (0..second.bytes.div_ceil(524_288)).rev().map(|i| {
            let at = i * 524_288;
            let end = second.bytes.min(at + 524_288);
            let request = c
                .server
                .get(&path)
                .add_header("authorization", &c.bearer)
                .add_header("range", format!("bytes={at}-{}", end - 1));
            async move {
                let response = request.await;
                response.assert_status(StatusCode::PARTIAL_CONTENT);
                assert_eq!(response.as_bytes().len() as u64, end - at);
                response.assert_header(
                    "content-range",
                    format!("bytes {at}-{}/{}", end - 1, second.bytes),
                );
            }
        });
        futures_util::future::join_all(reads).await;
        start.elapsed()
    };
    let (read_time, third) =
        tokio::join!(burst, preview(&c, &src, "recap", 20_000));
    let third = third.reel.unwrap();
    assert_ne!(second.id, third.id);
    assert_ne!(second.moments[0].source_ms, third.moments[0].source_ms);
    read(&c, &path, &c.bearer)
        .await
        .assert_status(StatusCode::PARTIAL_CONTENT);
    eprintln!(
        "Story HD parallel reads={requests} burst={read_time:?} with_new_cut={:?}",
        start.elapsed()
    );
    assert_eq!(ordinary(&pool).await?, before);
    finish_server(c, pool).await
}

/// A new login for the same account can use earlier observations, but it
/// cannot reuse a different screen's byte reader. Even a one-millisecond
/// hole in the played time must survive concurrent reports.
#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn two_logins_share_coverage_but_never_share_a_private_replay(
    pool: PgPool,
) -> Result<()> {
    let folder = tempfile::tempdir()?;
    let path = folder.path().join("story.mkv");
    film(&path)?;
    let c = Console::with_story(&pool).await?;
    let file = add_film(&pool, &path).await?;
    let second = party::device_login(&c, "anna").await?;
    settings(&c, true).await;
    let endpoint = format!("/api/v1/story/source/{file}");
    let source: StorySource = c.get(&endpoint).await;
    let other = c
        .server
        .get(&endpoint)
        .add_header("authorization", &second)
        .await;
    other.assert_status_ok();
    let other: StorySource = data(other.json());
    assert_eq!(other.revision, source.revision);
    let before = ordinary(&pool).await?;
    let write = |start: u64, end: u64| {
        c.server
            .post("/api/v1/story/coverage")
            .add_header("authorization", &second)
            .json(&json!({"file_id":file,"revision":other.revision,
            "spans":[{"start_ms":start,"end_ms":end}]}))
    };
    let (first, second_report) =
        tokio::join!(record(&c, &source, &[(0, 3000), (5001, 9000)]), async {
            write(2000, 5000).await
        });
    first.assert_status_ok();
    second_report.assert_status_ok();
    let observed = sqlx::query_scalar::<_, String>(
        "SELECT played::text FROM story_coverage",
    )
    .fetch_one(&pool)
    .await?;
    assert_eq!(observed, "{[0,5000),[5001,9000)}");
    let short = preview(&c, &source, "recap", 9000).await.reel.unwrap();
    assert_eq!(short.moments[0].source_ms, 5001);
    let route = format!("/api/v1/story/reels/{}", short.id);
    read(&c, &route, &c.bearer)
        .await
        .assert_status(StatusCode::PARTIAL_CONTENT);
    read(&c, &route, &second).await.assert_status_not_found();

    write(4900, 5100).await.assert_status_ok();
    let whole = preview(&c, &source, "recap", 9000).await.reel.unwrap();
    assert_eq!(whole.duration_ms, 9000);
    // A full login on the other screen may opt out for the whole account.
    c.server
        .put("/api/v1/story/settings")
        .add_header("authorization", &second)
        .json(&json!({"enabled":false}))
        .await
        .assert_status_ok();
    read(&c, &route, &c.bearer).await.assert_status_not_found();
    settings(&c, true).await;
    write(0, 2000).await.assert_status(StatusCode::CONFLICT);
    let fresh: StorySource = c.get(&endpoint).await;
    assert_ne!(fresh.revision, other.revision);
    assert_eq!(
        preview(&c, &fresh, "recap", 9000).await.reason,
        Some(StoryMiss::NoCoverage)
    );
    assert_eq!(ordinary(&pool).await?, before);
    Ok(())
}
