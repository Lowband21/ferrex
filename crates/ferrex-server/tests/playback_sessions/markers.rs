//! A real Matroska timeline through the ordinary HTTP playback contract.
//! No fixture injects a precomputed finish point.

use super::*;
use ferrex_core::{
    api::types::playback::markers::{
        MarkerFailure, MarkerJobState, MarkerLibrary, MarkerReview,
        MarkerStatus, MarkerWorker,
    },
    domain::watch::{
        BeginOrdinaryViewingRequest, OrdinaryViewingBinding,
        OrdinaryViewingObservationRequest, OrdinaryViewingReceipt,
        OrdinaryViewingStartIntent, OrdinaryViewingTerminal,
    },
};
use ferrex_model::{MediaID, playback::cues::PlaybackCues};
use ferrex_server::infra::playback::markers as worker;
use std::path::PathBuf;
use tokio::time::{Duration, sleep, timeout};
use tokio_util::sync::CancellationToken;

#[path = "opening.rs"]
mod opening;

fn chaptered(root: &Path, chapters: &[(u32, u32, &str)]) -> Result<PathBuf> {
    let path = root.join("chapters.mkv");
    let mut meta = String::from(";FFMETADATA1\n");
    for (start, end, name) in chapters {
        meta.push_str(&format!("[CHAPTER]\nTIMEBASE=1/1000\nSTART={start}000\nEND={end}000\ntitle={name}\n"));
    }
    std::fs::write(root.join("film.meta"), meta)?;
    let made = Command::new("ffmpeg")
        .current_dir(root)
        .args([
            "-nostdin",
            "-v",
            "error",
            "-f",
            "lavfi",
            "-i",
            "testsrc2=size=128x72:r=2:d=300",
            "-f",
            "ffmetadata",
            "-i",
            "film.meta",
            "-map",
            "0:v",
            "-map_chapters",
            "1",
            "-c:v",
            "libx264",
            "-preset",
            "ultrafast",
            "-g",
            "8",
            "chapters.mkv",
        ])
        .status()?;
    anyhow::ensure!(made.success());
    Ok(path)
}

#[cfg(target_os = "linux")]
async fn index(
    pool: &PgPool,
    path: &Path,
    duration: i32,
) -> Result<(Uuid, Uuid, Uuid)> {
    let file = add_film(pool, path).await;
    let (library,movie):(Uuid,Uuid)=sqlx::query_as(
        "UPDATE media_files SET file_size=$1,technical_metadata=jsonb_build_object('duration',$3::int)
           WHERE id=$2 RETURNING library_id,media_id"
    )
    .bind(path.metadata()?.len() as i64)
    .bind(file)
    .bind(duration)
    .fetch_one(pool)
    .await?;
    sqlx::query("UPDATE libraries SET paths=ARRAY[$1::text] WHERE id=$2")
        .bind(path.parent().unwrap().to_str())
        .bind(library)
        .execute(pool)
        .await?;
    sqlx::query(
        "INSERT INTO movie_references(id,library_id,file_id,tmdb_id,title,batch_id)
         VALUES($1,$2,$3,233,'Timeline',1)")
        .bind(movie).bind(library).bind(file).execute(pool).await?;
    Ok((file, library, movie))
}

#[cfg(target_os = "linux")]
async fn first_scan(
    server: &Server,
    manager: &str,
    file: Uuid,
    library: Uuid,
    mode: &str,
) -> Result<MarkerReview> {
    let admin_path =
        format!("/api/v1/admin/playback-markers/libraries/{library}");
    let review_path = format!("/api/v1/admin/playback-markers/files/{file}");
    let scan: MarkerLibrary = data(
        &server
            .http
            .post(&admin_path)
            .add_header("authorization", manager)
            .json(&json!({"action":"scan","file_id":file,"mode":mode}))
            .await,
    );
    assert_eq!(scan.queued, 1);
    let stop = CancellationToken::new();
    let worker = worker::spawn(server.state.clone(), stop.clone());
    let review = timeout(Duration::from_secs(45), async {
        loop {
            let r = server
                .http
                .get(&review_path)
                .add_header("authorization", manager)
                .await;
            if r.status_code() == StatusCode::OK {
                break data::<MarkerReview>(&r);
            }
            r.assert_status(StatusCode::NOT_FOUND);
            sleep(Duration::from_millis(150)).await;
        }
    })
    .await;
    stop.cancel();
    worker.await?;
    Ok(review?)
}

#[cfg(target_os = "linux")]
#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn credits_and_both_extra_scenes_survive_delivery_and_stop(
    pool: PgPool,
) -> Result<()> {
    let root = tempfile::tempdir()?;
    let path = chaptered(
        root.path(),
        &[
            (0, 240, "Story"),
            (240, 271, "End credits"),
            (271, 274, "Mid-Credits Scene"),
            (274, 296, "Credits"),
            (296, 298, "After Credits Scene"),
            (298, 300, "Credits"),
        ],
    )?;
    let (file, library, movie) = index(&pool, &path, 300).await?;
    let server = server(&pool).await?;
    let (admin, _) = server.administrator(&pool).await?;
    let token = server.login("credits-viewer").await?;
    let viewer = format!("Bearer {token}");
    let manager = format!("Bearer {admin}");
    let review_path = format!("/api/v1/admin/playback-markers/files/{file}");
    let cues = format!("/api/v1/stream/{file}/cues");
    server
        .http
        .get(&review_path)
        .add_header("authorization", viewer.as_str())
        .await
        .assert_status(StatusCode::FORBIDDEN);
    server
        .http
        .get(&cues)
        .add_header("authorization", viewer.as_str())
        .await
        .assert_status(StatusCode::NO_CONTENT);
    let review =
        first_scan(&server, &manager, file, library, "chapters").await?;
    assert_eq!(review.chapters.len(), 5);
    assert_eq!(review.playback.finish_at_ms, Some(298000));

    let audition = |auth: &str, revision: Uuid| {
        server
            .http
            .post(&format!("{review_path}/edge"))
            .add_header("authorization", auth.to_owned())
            .json(&json!({"revision":revision, "at_ms":296_000}))
    };
    audition(&viewer, review.revision)
        .await
        .assert_status(StatusCode::FORBIDDEN);
    audition(&manager, Uuid::new_v4())
        .await
        .assert_status(StatusCode::NOT_FOUND);
    let response = audition(&manager, review.revision).await;
    let edge: ferrex_core::api::types::playback::markers::MarkerEdge =
        data(&response);
    assert_eq!((edge.file_id, edge.revision), (file, review.revision));
    assert_eq!((edge.from_ms, edge.to_ms), (294_000, 298_000));
    assert!((1..=9).contains(&edge.frames.len()));
    assert!(
        edge.frames
            .iter()
            .all(|(ms, jpeg)| (294_000..=298_000).contains(ms)
                && jpeg.starts_with("/9j/"))
    );
    assert!(edge.audio.is_none());
    assert!(
        !sqlx::query_scalar::<_, bool>(
            "SELECT EXISTS (SELECT FROM watch_viewings)"
        )
        .fetch_one(&pool)
        .await?
    );
    let playback =
        opened(&server.open(&token, file, &television("ac3", true)).await);
    let live = format!("{cues}?session={}", playback.session);
    let read = server
        .http
        .get(&live)
        .add_header("authorization", viewer.as_str())
        .await;
    assert!(!read.text().contains("After Credits Scene"));
    let answer: PlaybackCues = data(&read);
    assert!(answer.valid_for(file, Some(playback.session)));
    assert_eq!(answer.offers.len(), 2);
    assert!(answer.scenes.is_empty());
    assert_eq!(answer.offers[0].to_ms, 270200);
    assert_eq!(answer.offers[1].to_ms, 295200);
    let revealed: PlaybackCues = data(
        &server
            .http
            .get(&format!("{live}&scenes=true"))
            .add_header("authorization", viewer.as_str())
            .await,
    );
    assert_eq!(revealed.scenes.len(), 2);
    server
        .http
        .get(&live)
        .add_header("authorization", manager.as_str())
        .await
        .assert_status(StatusCode::NO_CONTENT);

    // A timing report is explicit. It never accepts an arbitrary range or
    // records a per-viewer trace. A chapter-based jump remains available.
    let flag = |auth: &str, revision: Uuid, offer: Uuid| {
        server.http.post(&cues).add_header("authorization",auth.to_owned()).json(&json!({
            "session":playback.session,"revision":revision,"offer_id":offer,"issue":"too_late"
        }))
    };
    let offer = answer.offers[0].id;
    flag(&manager, answer.revision, offer)
        .await
        .assert_status(StatusCode::CONFLICT);
    flag(&viewer, answer.revision, Uuid::new_v4())
        .await
        .assert_status(StatusCode::CONFLICT);
    server.http.post(&cues).add_header("authorization",viewer.as_str()).json(&json!({
        "session":playback.session,"revision":answer.revision,"offer_id":offer,
        "issue":"too_late","to_ms":78000
    })).await.assert_status(StatusCode::UNPROCESSABLE_ENTITY);
    flag(&viewer, answer.revision, offer)
        .await
        .assert_status(StatusCode::NO_CONTENT);
    let notice = server
        .http
        .get(&review_path)
        .add_header("authorization", manager.as_str())
        .await;
    let flagged: MarkerReview = data(&notice);
    assert!(!notice.text().contains(&playback.session.to_string()));
    assert_ne!(flagged.revision, answer.revision);
    assert_eq!(flagged.reports.len(), 1);
    let timing = flagged.reports[0];
    assert_eq!(
        timing.issue,
        ferrex_model::playback::cues::TimingIssue::TooLate
    );
    assert!(!timing.generated);
    assert_eq!((timing.from_ms, timing.to_ms), (240_800, 270_200));
    assert_eq!(flagged.playback.offers, answer.offers);
    assert_eq!(flagged.playback.finish_at_ms, answer.finish_at_ms);
    flag(&viewer, flagged.revision, offer)
        .await
        .assert_status(StatusCode::NO_CONTENT);
    let repeat: MarkerReview = data(
        &server
            .http
            .get(&review_path)
            .add_header("authorization", manager.as_str())
            .await,
    );
    assert_eq!(flagged, repeat);
    let refreshed = server
        .http
        .get(&live)
        .add_header("authorization", viewer.as_str())
        .await;
    assert!(!refreshed.text().contains("reports"));
    assert_eq!(data::<PlaybackCues>(&refreshed).revision, flagged.revision);
    assert!(
        !sqlx::query_scalar::<_, bool>(
            "SELECT EXISTS(SELECT FROM watch_viewings)"
        )
        .fetch_one(&pool)
        .await?
    );
    let begin = BeginOrdinaryViewingRequest {
        command_id: Uuid::now_v7(),
        media_id: MediaID::Movie(movie.into()),
        intent: OrdinaryViewingStartIntent::Resume,
        resume_viewing_id: None,
    };
    let binding: OrdinaryViewingBinding = data(
        &server
            .http
            .post(&format!("/api/v1/watch/viewings?cue_file_id={file}"))
            .add_header("authorization", viewer.as_str())
            .json(&begin)
            .await,
    );
    let base = format!("/api/v1/watch/viewings/{}", binding.viewing_id);
    server
        .http
        .post(&format!("{base}/renew"))
        .add_header("authorization", viewer.as_str())
        .json(&binding)
        .await
        .assert_status(StatusCode::NO_CONTENT);
    let mut sample = OrdinaryViewingObservationRequest {
        command_id: Uuid::now_v7(),
        expected_viewing_revision: binding.revision,
        binding,
        local_engine_generation: 1,
        event_sequence: 1,
        position_ms: 295_000,
        duration_ms: Some(300_000),
        terminal: OrdinaryViewingTerminal::Heartbeat,
    };
    let deliver = async |report: &OrdinaryViewingObservationRequest| -> OrdinaryViewingReceipt {
        data(&server.http.post(&format!("{base}/observations")).add_header("authorization",viewer.as_str())
            .json(report).await)
    };
    let first = deliver(&sample).await;
    assert!(!first.completion_applied);
    assert!(sqlx::query_scalar::<_,bool>(
        "SELECT EXISTS(SELECT FROM user_resume_movies WHERE media_uuid=$1 AND ending_file_id=$2)")
        .bind(movie).bind(file).fetch_one(&pool).await?);
    sample.terminal = OrdinaryViewingTerminal::Stop;
    sample.position_ms = 298_000;
    sample.command_id = Uuid::now_v7();
    sample.event_sequence = 2;
    sample.expected_viewing_revision = first.viewing_revision;
    let last = deliver(&sample).await;
    assert!(last.completion_applied && last.playback_closed);
    assert_eq!(deliver(&sample).await, last);
    let resume: PlaybackCues = data(
        &server
            .http
            .get(&cues)
            .add_header("authorization", viewer.as_str())
            .await,
    );
    assert_eq!(resume.last_position_ms, Some(298000));
    // Details can offer this real position on the completed title, but a
    // stale Continue Watching card must never receive an automatic seek.
    for (candidate, verified) in [(295_000_u64, false), (298_001, true)] {
        let mut request = begin.clone();
        request.command_id = Uuid::now_v7();
        let path = format!(
            "/api/v1/watch/viewings?cue_file_id={file}&cue_resume_ms={candidate}"
        );
        let result: serde_json::Value = data(
            &server
                .http
                .post(&path)
                .add_header("authorization", viewer.as_str())
                .json(&request)
                .await,
        );
        assert!(result.get("cue_resume_ms").is_none());
        assert_eq!(
            result
                .get("cue_last_ms")
                .and_then(serde_json::Value::as_u64),
            verified.then_some(candidate)
        );
        let start: OrdinaryViewingBinding = serde_json::from_value(result)?;
        assert_eq!(start.media_id, begin.media_id);
    }
    let after: PlaybackCues = data(
        &server
            .http
            .get(&cues)
            .add_header("authorization", viewer.as_str())
            .await,
    );
    assert_eq!(after.last_position_ms, Some(298_000));
    server.close(&token, file, playback.session).await;
    Ok(())
}

#[cfg(target_os = "linux")]
#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn local_silent_scenes_become_timed_actions_only_after_review(
    pool: PgPool,
) -> Result<()> {
    use ferrex_core::api::types::playback::markers::{Evidence, SegmentKind};
    let root = tempfile::tempdir()?;
    let path = root.path().join("unlabelled.mkv");
    // There are no chapters, subtitle tracks or sound transitions. Two
    // moving interruptions divide three blocks of rolling simulated text.
    let frames = "nullsrc=s=192x108:r=10:d=180,\
        geq=lum='if(between(N,1500,1519)+between(N,1720,1739),84+92*mod(floor(N/2),2),\
        if(gte(N,1440)*lt(mod(Y+N,12),3)*between(X,48,143)*eq(mod(X,3),0),185,16))':cb=128:cr=128";
    let made = Command::new("ffmpeg")
        .args([
            "-nostdin",
            "-v",
            "error",
            "-filter_threads",
            "1",
            "-f",
            "lavfi",
            "-i",
            frames,
            "-an",
            "-c:v",
            "ffv1",
            "-g",
            "10",
            "-threads:v",
            "1",
        ])
        .arg(&path)
        .status()?;
    anyhow::ensure!(made.success());
    let (file, library, _) = index(&pool, &path, 180).await?;
    let server = server(&pool).await?;
    let (admin, _) = server.administrator(&pool).await?;
    let manager = format!("Bearer {admin}");
    let viewer = format!("Bearer {}", server.login("silent-viewer").await?);
    let review =
        first_scan(&server, &manager, file, library, "analyze").await?;
    assert!(review.chapters.is_empty());
    let scenes = review
        .suggestions
        .iter()
        .filter(|s| s.evidence == Evidence::Interruption)
        .map(|s| (s.segment.start_ms, s.segment.end_ms))
        .collect::<Vec<_>>();
    assert_eq!(scenes, [(150_000, 152_000), (172_000, 174_000)]);
    let cues = format!("/api/v1/stream/{file}/cues?scenes=true");
    let read = async || -> PlaybackCues {
        data(
            &server
                .http
                .get(&cues)
                .add_header("authorization", viewer.as_str())
                .await,
        )
    };
    let initial = read().await;
    assert!(
        initial.scene_hint
            && initial.scenes.is_empty()
            && initial.offers.is_empty()
    );
    assert!(initial.finish_at_ms.is_none());
    let marks = review
        .suggestions
        .iter()
        .filter(|s| {
            matches!(
                s.segment.kind,
                SegmentKind::ExtraScene | SegmentKind::Credits
            )
        })
        .map(|s| s.segment)
        .collect::<Vec<_>>();
    let change = json!({"action":"save","map":{"segments":marks,"finish_at_ms":174_000}});
    let saved: MarkerReview = data(
        &server
            .http
            .post(&format!("/api/v1/admin/playback-markers/files/{file}"))
            .add_header("authorization", manager.as_str())
            .json(&json!({"revision":review.revision,"change":change}))
            .await,
    );
    let verified = read().await;
    assert_eq!(verified, saved.playback);
    assert_eq!(verified.finish_at_ms, Some(174_000));
    assert_eq!(verified.scenes.len(), 2);
    assert_eq!(
        verified.offers.iter().map(|o| o.to_ms).collect::<Vec<_>>(),
        [149_200, 171_200]
    );
    assert!(!verified.scene_hint);
    Ok(())
}

// Withdrawing a decision can change when a future viewing finishes.
// It must not strand a real bookmark, revive a jump or leak a timestamp.
#[cfg(target_os = "linux")]
#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn suppressing_a_roll_preserves_only_the_same_viewers_physical_clock(
    pool: PgPool,
) -> Result<()> {
    use ferrex_core::api::types::playback::markers::MarkerPolicy;
    let root = tempfile::tempdir()?;
    let path = chaptered(
        root.path(),
        &[
            (0, 260, "Story"),
            (260, 296, "End credits"),
            (296, 298, "Post credits scene"),
            (298, 300, "Closing credits"),
        ],
    )?;
    let (file, library, movie) = index(&pool, &path, 300).await?;
    let server = server(&pool).await?;
    let (admin, _) = server.administrator(&pool).await?;
    let manager = format!("Bearer {admin}");
    let review =
        first_scan(&server, &manager, file, library, "chapters").await?;
    assert_eq!(review.playback.finish_at_ms, Some(298_000));
    let start = |auth: &str, id: Uuid| {
        server
            .http
            .post(&format!(
                "/api/v1/watch/viewings?cue_file_id={file}&cue_resume_ms=295000"
            ))
            .add_header("authorization", auth.to_owned())
            .json(&BeginOrdinaryViewingRequest {
                command_id: id,
                media_id: MediaID::Movie(movie.into()),
                intent: OrdinaryViewingStartIntent::Resume,
                resume_viewing_id: None,
            })
    };
    let stop = |auth: &str, binding: OrdinaryViewingBinding| {
        server
            .http
            .post(&format!(
                "/api/v1/watch/viewings/{}/observations",
                binding.viewing_id
            ))
            .add_header("authorization", auth.to_owned())
            .json(&OrdinaryViewingObservationRequest {
                command_id: Uuid::now_v7(),
                expected_viewing_revision: binding.revision,
                binding,
                local_engine_generation: 1,
                event_sequence: 1,
                position_ms: 295_000,
                duration_ms: Some(300_000),
                terminal: OrdinaryViewingTerminal::Stop,
            })
    };
    let cues = |auth: &str| {
        server
            .http
            .get(&format!("/api/v1/stream/{file}/cues?scenes=true"))
            .add_header("authorization", auth.to_owned())
    };
    let auth = format!("Bearer {}", server.login("continuing-viewer").await?);
    let id = Uuid::now_v7();
    let initial: Value = data(&start(&auth, id).await);
    assert!(initial.get("cue_resume_ms").is_none());
    let cleared: MarkerReview = data(
        &server
            .http
            .post(&format!("/api/v1/admin/playback-markers/files/{file}"))
            .add_header("authorization", manager.as_str())
            .json(&json!({"revision":review.revision,"change":{
                "action":"save","map":{"segments":[],"finish_at_ms":null}
            }}))
            .await,
    );
    assert!(cleared.playback.finish_at_ms.is_none());
    // Retry before even the first sample. The old finish remains pinned.
    let retry: Value = data(&start(&auth, id).await);
    assert_eq!(retry, initial);
    let stopped: OrdinaryViewingReceipt =
        data(&stop(&auth, serde_json::from_value(initial)?).await);
    assert!(stopped.playback_closed && !stopped.completion_applied);
    let details: PlaybackCues = data(&cues(&auth).await);
    assert_eq!(details.last_position_ms, Some(295_000));
    assert!(
        details.finish_at_ms.is_none()
            && details.offers.is_empty()
            && details.scenes.is_empty()
    );
    cues(&manager).await.assert_status(StatusCode::NO_CONTENT);
    let other: Value = data(&start(&manager, Uuid::now_v7()).await);
    assert!(
        other.get("cue_resume_ms").is_none()
            && other.get("cue_last_ms").is_none()
    );

    // Turning both switches off also leaves the ordinary bookmark
    // accessible. It grants no cues, and the new viewing uses 95%.
    let policy = MarkerPolicy {
        completion: false,
        offers: false,
        ..Default::default()
    };
    let _: MarkerLibrary = data(
        &server
            .http
            .post(&format!(
                "/api/v1/admin/playback-markers/libraries/{library}"
            ))
            .add_header("authorization", manager.as_str())
            .json(&json!({"action":"settings","policy":policy}))
            .await,
    );
    cues(&auth).await.assert_status(StatusCode::NO_CONTENT);
    let resumed: Value = data(&start(&auth, Uuid::now_v7()).await);
    assert_eq!(resumed["cue_resume_ms"], 295_000);
    assert!(resumed.get("cue_last_ms").is_none());
    let final_stop: OrdinaryViewingReceipt =
        data(&stop(&auth, serde_json::from_value(resumed)?).await);
    assert!(final_stop.playback_closed && final_stop.completion_applied);
    Ok(())
}

// The same stop at the first frame of a final roll finishes an identified
// cut and leaves a legacy viewing on the existing percentage policy.
#[cfg(target_os = "linux")]
#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn a_long_final_roll_can_finish_without_changing_the_legacy_percentage(
    pool: PgPool,
) -> Result<()> {
    let root = tempfile::tempdir()?;
    let path = chaptered(
        root.path(),
        &[(0, 270, "Story"), (270, 300, "End credits")],
    )?;
    let (file, library, movie) = index(&pool, &path, 300).await?;
    let server = server(&pool).await?;
    let (admin, _) = server.administrator(&pool).await?;
    let manager = format!("Bearer {admin}");
    let review =
        first_scan(&server, &manager, file, library, "chapters").await?;
    assert_eq!(review.playback.finish_at_ms, Some(270_000));
    assert!(review.playback.offers.is_empty());
    for (viewer, selected) in [("same-cut", true), ("legacy", false)] {
        let auth = format!("Bearer {}", server.login(viewer).await?);
        let begin = BeginOrdinaryViewingRequest {
            command_id: Uuid::now_v7(),
            media_id: MediaID::Movie(movie.into()),
            intent: OrdinaryViewingStartIntent::Resume,
            resume_viewing_id: None,
        };
        let mut route = String::from("/api/v1/watch/viewings");
        if selected {
            route.push_str(&format!("?cue_file_id={file}"));
        }
        let issued: Value = data(
            &server
                .http
                .post(&route)
                .add_header("authorization", auth.as_str())
                .json(&begin)
                .await,
        );
        if selected {
            assert_eq!(issued["completion_recorded"], false);
            assert_eq!(issued["item_revision"], 0);
        } else {
            assert!(issued.get("completion_recorded").is_none());
            assert!(issued.get("item_revision").is_none());
        }
        let binding: OrdinaryViewingBinding = serde_json::from_value(issued)?;
        let route = format!(
            "/api/v1/watch/viewings/{}/observations",
            binding.viewing_id
        );
        let observation = OrdinaryViewingObservationRequest {
            command_id: Uuid::now_v7(),
            expected_viewing_revision: binding.revision,
            binding,
            local_engine_generation: 1,
            event_sequence: 1,
            position_ms: 270_000,
            duration_ms: Some(300_000),
            terminal: OrdinaryViewingTerminal::Stop,
        };
        let receipt: OrdinaryViewingReceipt = data(
            &server
                .http
                .post(&route)
                .add_header("authorization", auth.as_str())
                .json(&observation)
                .await,
        );
        assert!(receipt.playback_closed);
        assert_eq!(receipt.completion_applied, selected);
    }
    // Maintenance responses keep a console's filtered page.
    let route = format!(
        "/api/v1/admin/playback-markers/libraries/{library}?q=missing-filename"
    );
    let page: MarkerLibrary = data(
        &server
            .http
            .post(&route)
            .add_header("authorization", manager.as_str())
            .json(&json!({"action":"scan","file_id":file,"mode":"chapters"}))
            .await,
    );
    assert_eq!((page.queued, page.total), (1, 1));
    assert!(page.files.is_empty());
    let bad = format!(
        "/api/v1/admin/playback-markers/libraries/{library}?q={}",
        "x".repeat(257)
    );
    server
        .http
        .post(&bad)
        .add_header("authorization", manager.as_str())
        .json(&json!({"action":"scan","mode":"cancel"}))
        .await
        .assert_status(axum::http::StatusCode::BAD_REQUEST);
    let unchanged: MarkerLibrary = data(
        &server
            .http
            .get(&route)
            .add_header("authorization", manager.as_str())
            .await,
    );
    assert_eq!(unchanged.queued, 1);
    Ok(())
}

#[cfg(target_os = "linux")]
#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn queued_chapter_checks_explain_a_pause_and_resume_without_resubmission(
    pool: PgPool,
) -> Result<()> {
    let root = tempfile::tempdir()?;
    let path = chaptered(
        root.path(),
        &[(0, 275, "Movie"), (275, 300, "End Credits")],
    )?;
    let (file, library, _) = index(&pool, &path, 300).await?;
    let server = server(&pool).await?;
    let (admin, owner) = server.administrator(&pool).await?;
    let viewer = server.login("scan-viewer").await?;
    let manager = format!("Bearer {admin}");
    let url = format!("/api/v1/admin/playback-markers/libraries/{library}");
    let live = format!("{url}/status?files={file}");
    let post = |body: serde_json::Value| {
        server
            .http
            .post(&url)
            .add_header("authorization", manager.as_str())
            .json(&body)
    };
    let get = || {
        server
            .http
            .get(&live)
            .add_header("authorization", manager.as_str())
    };
    server
        .http
        .get(&live)
        .add_header("authorization", format!("Bearer {viewer}"))
        .await
        .assert_status(StatusCode::FORBIDDEN);
    server
        .http
        .get(&format!("{url}/status?files=oops"))
        .add_header("authorization", manager.as_str())
        .await
        .assert_status(StatusCode::BAD_REQUEST);
    let pause: MarkerLibrary =
        data(&post(json!({"action":"pause","paused":true})).await);
    assert!(pause.policy.paused);
    // Simulate a real original-file response in this isolated server.
    // A resume should preserve the job until the player releases the disk.
    let loading = server
        .state
        .playbacks()
        .loads(ferrex_core::database::repositories::playbacks::Viewer {
            user_id: owner,
            device_session_id: None,
            media_file_id: file,
        })
        .expect("original stream");
    let token = CancellationToken::new();
    let handle = worker::spawn(server.state.clone(), token.clone());
    let queued: MarkerLibrary = data(
        &post(json!({"action":"scan","file_id":null,"mode":"chapters"})).await,
    );
    assert_eq!(queued.queued, 1);
    let before: MarkerStatus = data(&get().await);
    assert!(before.policy.paused && before.opens_in_secs.is_none());
    assert_eq!(before.jobs[0].attempts, 0);
    assert_eq!(before.jobs[0].state, MarkerJobState::Waiting);
    assert_eq!(before.runs[0].total, 1);
    assert!(before.active.is_none());
    assert_eq!(before.worker, MarkerWorker::Playback);
    let resumed: MarkerLibrary =
        data(&post(json!({"action":"pause","paused":false})).await);
    assert!(!resumed.policy.paused);
    let waiting = resumed.status.unwrap();
    assert_eq!(waiting.worker, MarkerWorker::Playback);
    assert_eq!(waiting.jobs[0].attempts, 0);
    assert_eq!(
        waiting.runs[0].requested_at_us,
        before.runs[0].requested_at_us
    );
    server.state.playbacks().stop_all().await?;
    drop(loading);
    let done = timeout(Duration::from_secs(30), async {
        loop {
            let r = get().await;
            let body = r.text();
            assert!(
                !body.contains("token")
                    && !body.contains("root")
                    && !body.contains("file_path")
            );
            let s: MarkerStatus = data(&r);
            if s.pending() == 0 || s.retrying > 0 {
                break s;
            }
            sleep(Duration::from_millis(100)).await;
        }
    })
    .await;
    token.cancel();
    handle.await?;
    let done = done?;
    assert_eq!(
        (done.pending(), done.failed, done.runs[0].completed),
        (0, 0, 1)
    );
    let page: MarkerLibrary = data(
        &server
            .http
            .get(&url)
            .add_header("authorization", manager.as_str())
            .await,
    );
    assert_eq!(
        (page.total, page.checked, page.analyzed, page.with_chapters),
        (1, 1, 0, 1)
    );
    assert_eq!(page.files[0].recognized, 1);
    Ok(())
}

#[cfg(target_os = "linux")]
#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn a_broken_chapter_probe_reports_a_retry_instead_of_empty_coverage(
    pool: PgPool,
) -> Result<()> {
    let root = tempfile::tempdir()?;
    let path = root.path().join("broken.mkv");
    std::fs::write(&path, b"invalid container")?;
    let (file, library, _) = index(&pool, &path, 300).await?;
    let server = server(&pool).await?;
    let (admin, _) = server.administrator(&pool).await?;
    let manager = format!("Bearer {admin}");
    let url = format!("/api/v1/admin/playback-markers/libraries/{library}");
    let live = format!("{url}/status?files={file}");
    let _: MarkerLibrary = data(
        &server
            .http
            .post(&url)
            .add_header("authorization", manager.as_str())
            .json(&json!({"action":"scan","file_id":file,"mode":"chapters"}))
            .await,
    );
    let token = CancellationToken::new();
    let handle = worker::spawn(server.state.clone(), token.clone());
    let retry = timeout(Duration::from_secs(25), async {
        loop {
            let status: MarkerStatus = data(
                &server
                    .http
                    .get(&live)
                    .add_header("authorization", manager.as_str())
                    .await,
            );
            if status.retrying > 0 || status.pending() == 0 {
                break status;
            }
            sleep(Duration::from_millis(100)).await;
        }
    })
    .await;
    token.cancel();
    handle.await?;
    let retry = retry?;
    assert_eq!(retry.retrying, 1);
    assert_eq!(retry.jobs[0].issue, Some(MarkerFailure::Header));
    assert_eq!(retry.jobs[0].attempts, 1);
    assert!(retry.next_retry_secs.is_some_and(|s| s > 0 && s <= 60));
    assert_eq!(retry.runs[0].completed, 0);
    Ok(())
}
