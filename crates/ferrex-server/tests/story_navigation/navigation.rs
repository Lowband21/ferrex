use super::*;
use ferrex_core::api::types::story::{
    MAX_STILL_BYTES, StoryAnchor, StoryPlaces, StoryPlacesRequest, StoryPoint,
};

async fn send(c: &Console, endpoint: &str, body: Value) -> TestResponse {
    c.server
        .post(&format!("/api/v1/story/{endpoint}"))
        .add_header("authorization", &c.bearer)
        .json(&body)
        .await
}

async fn position(c: &Console, file: Uuid) -> Option<StoryPoint> {
    c.get::<StoryAnchor>(&format!("/api/v1/story/anchor/{file}"))
        .await
        .anchor
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn first_visit_gets_the_exchange_with_captions_without_enrollment(
    pool: PgPool,
) -> Result<()> {
    let folder = tempfile::tempdir()?;
    let c = Console::with_story(&pool).await?;
    let [file, quiet, _] = episodes(&pool, folder.path()).await?;
    dialogue::audio_fixture(
        folder.path(),
        false,
        "1\n00:00:01,500 --> 00:00:02,900\nThe day before.\n\n2\n00:00:05,000 --> 00:00:07,000\nWhich platform?\n\n3\n00:00:08,200 --> 00:00:10,300\nNumber eleven.\n\n4\n00:00:22,000 --> 00:00:24,000\nA later reveal.\n",
    )?;
    let src: StorySource = c.get(&format!("/api/v1/story/source/{file}")).await;
    assert!(src.tools && !src.enabled);
    let before = ordinary(&pool).await?;
    let command = |audio: &str| {
        json!({
            "file_id": file, "revision": src.revision,
            "from_ms": 3_000, "position_ms": 22_300,
            "language": "en", "audio_language": audio
        })
    };
    let response = send(&c, "exchange", command("en")).await;
    response.assert_status_ok();
    response.assert_header("cache-control", "private, no-store");
    let reel = data::<StoryResult>(response.json()).reel.unwrap();
    assert_eq!(reel.clips, 1);
    let start = reel.moments[0].source_ms;
    assert!((4100..=5100).contains(&start));
    assert!((10_300..=11_300).contains(&(start + reel.duration_ms)));
    let text = dialogue::captions(&c, &reel, folder.path()).await?;
    assert!(
        text.contains("Which platform?") && text.contains("Number eleven.")
    );
    assert!(!text.contains("day before") && !text.contains("later reveal"));
    let mut wrong_subtitle = command("en");
    wrong_subtitle["language"] = json!("es");
    let denied = send(&c, "exchange", wrong_subtitle).await;
    assert_eq!(
        data::<StoryResult>(denied.json()).reason,
        Some(StoryMiss::SubtitleUnavailable)
    );
    let missing = send(&c, "exchange", command("it")).await;
    assert_eq!(
        data::<StoryResult>(missing.json()).reason,
        Some(StoryMiss::AudioUnavailable)
    );
    let mut shifted = command("en");
    shifted["from_ms"] = json!(11_000);
    let failed = send(&c, "exchange", shifted).await;
    failed.assert_status_ok();
    assert!(data::<StoryResult>(failed.json()).reel.is_none());
    let mut outside = command("en");
    outside["position_ms"] = json!(42_000);
    send(&c, "exchange", outside)
        .await
        .assert_status(StatusCode::UNPROCESSABLE_ENTITY);
    let mut stale = command("en");
    stale["revision"] = json!("other");
    send(&c, "exchange", stale)
        .await
        .assert_status(StatusCode::CONFLICT);
    let silent: StorySource =
        c.get(&format!("/api/v1/story/source/{quiet}")).await;
    let response = send(
        &c,
        "exchange",
        json!({
            "file_id": quiet, "revision": silent.revision,
            "from_ms": 0, "position_ms": 14_000
        }),
    )
    .await;
    assert_eq!(
        data::<StoryResult>(response.json()).reason,
        Some(StoryMiss::NoTextTrack)
    );
    setting(&c, "subtitles.story.embedded", false).await;
    let disabled = send(&c, "exchange", command("en")).await;
    assert_eq!(
        data::<StoryResult>(disabled.json()).reason,
        Some(StoryMiss::DialogueDisabled)
    );
    // The persisted transcript must obey the same constraint as a transient
    // embedded read, including the case where only another language has cues.
    subtitle_search(&c, true).await;
    lines(
        &pool,
        quiet,
        &[(2_000, 4_000, "Wait at the west entrance.")],
    )
    .await?;
    let indexed: StorySource =
        c.get(&format!("/api/v1/story/source/{quiet}")).await;
    for (tag, found) in [("es", false), ("eng", true), ("en-US", true)] {
        let body = json!({
            "file_id": quiet, "revision": indexed.revision,
            "from_ms": 0, "position_ms": 6_000, "language": tag
        });
        let result = send(&c, "exchange", body).await;
        result.assert_status_ok();
        let result = data::<StoryResult>(result.json());
        assert_eq!(result.reel.is_some(), found, "{tag}: {:?}", result.reason);
        if !found {
            assert_eq!(result.reason, Some(StoryMiss::SubtitleUnavailable))
        }
    }
    // Different tracks can cover different parts of the same film.
    // Never substitute the other language or mark the whole film unavailable
    // just because the selected captions have a gap here.
    lines_in(
        &pool,
        quiet,
        "es",
        &[
            (2_000, 4_000, "Espera en la entrada."),
            (7_000, 8_500, "Nos vamos."),
        ],
    )
    .await?;
    let gap = json!({
        "file_id": quiet, "revision": indexed.revision,
        "from_ms": 6_000, "position_ms": 9_500, "language": "en"
    });
    let result = send(&c, "exchange", gap).await;
    result.assert_status_ok();
    assert_eq!(
        data::<StoryResult>(result.json()).reason,
        Some(StoryMiss::NoDialogue)
    );
    let both = json!({
        "file_id": quiet, "revision": indexed.revision,
        "from_ms": 0, "position_ms": 6_000, "language": "es"
    });
    let response = send(&c, "exchange", both).await;
    response.assert_status_ok();
    let replay = data::<StoryResult>(response.json())
        .reel
        .expect("matching indexed dialogue");
    let text = dialogue::captions(&c, &replay, folder.path()).await?;
    assert!(text.contains("Espera") && !text.contains("Wait at"));
    assert_eq!(before, ordinary(&pool).await?);
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT count(*) FROM story_viewers")
            .fetch_one(&pool)
            .await?,
        0
    );
    finish_server(c, pool).await
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn finding_a_place_is_private_silent_and_bound_to_the_cut(
    pool: PgPool,
) -> Result<()> {
    let folder = tempfile::tempdir()?;
    let path = folder.path().join("film.mkv");
    let c = Console::with_story(&pool).await?;
    film(&path)?;
    let file = add_film(&pool, &path).await?;
    let before = ordinary(&pool).await?;
    let req = StoryPlacesRequest {
        file_id: file,
        limit_ms: Some(17_000),
        language: None,
    };
    let reply = send(&c, "places", serde_json::to_value(&req)?).await;
    reply.assert_status_ok();
    reply.assert_header("cache-control", "private, no-store");
    let places: StoryPlaces = data(reply.json());
    assert!(places.valid_for(&req));
    let still = places.point(0, true).unwrap();
    let body = serde_json::to_value(&still)?;
    let shot = send(&c, "still", body.clone()).await;
    shot.assert_status_ok();
    shot.assert_header("content-type", "image/jpeg");
    shot.assert_header("cache-control", "private, no-store");
    assert!(shot.as_bytes().starts_with(&[255, 216]));
    assert!(shot.as_bytes().ends_with(&[255, 217]));
    assert!(shot.as_bytes().len() <= MAX_STILL_BYTES);
    assert!(position(&c, file).await.is_none());
    // The nearby independently decodable picture is a cue. Accepting
    // the opening must still start playback at exactly zero.
    let opening = places.point(0, false).unwrap();
    assert_eq!(opening.position_ms, 0);
    assert!(
        still.position_ms > opening.position_ms && still.position_ms < 17_000
    );
    let chosen = send(&c, "recover", serde_json::to_value(&opening)?).await;
    chosen.assert_status_ok();
    assert_eq!(data::<StoryPoint>(chosen.json()), opening);
    assert!(position(&c, file).await.is_none());
    send(&c, "places", json!({"file_id":file,"limit_ms":0}))
        .await
        .assert_status(StatusCode::UNPROCESSABLE_ENTITY);
    let mut beyond = body.clone();
    beyond["position_ms"] = json!(places.duration_ms);
    send(&c, "still", beyond)
        .await
        .assert_status(StatusCode::UNPROCESSABLE_ENTITY);
    let old = folder.path().join("old.mkv");
    std::fs::rename(&path, &old)?;
    std::fs::copy(&old, &path)?;
    for route in ["still", "recover"] {
        send(&c, route, body.clone())
            .await
            .assert_status(StatusCode::CONFLICT)
    }
    assert_eq!(ordinary(&pool).await?, before);
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT count(*) FROM story_viewers")
            .fetch_one(&pool)
            .await?,
        0
    );
    finish_server(c, pool).await
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn recovery_separates_autoplay_from_later_reminders_without_changing_progress(
    pool: PgPool,
) -> Result<()> {
    let folder = tempfile::tempdir()?;
    let c = Console::with_story(&pool).await?;
    let [first, lost, last] = episodes(&pool, folder.path()).await?;
    settings(&c, true).await;
    let before = ordinary(&pool).await?;
    let source = async |file: Uuid| {
        c.get::<StorySource>(&format!("/api/v1/story/source/{file}"))
            .await
    };
    let (a, b, d) =
        (source(first).await, source(lost).await, source(last).await);
    for src in [&a, &b, &d] {
        record(&c, src, &[(0, 22_000)]).await.assert_status_ok();
    }
    let input =
        json!({"file_id":lost,"revision":b.revision,"position_ms":3600});
    send(&c, "anchor", input.clone()).await.assert_status_ok();
    assert!(position(&c, first).await.is_none());
    let mut anchor = position(&c, last).await.unwrap();
    assert_eq!(anchor.file_id, lost);
    assert_eq!(anchor.position_ms, 3600);
    assert_eq!(anchor.file_revision, b.file_revision);
    let effective = async |file: Uuid| -> Result<(String, String)> {
        Ok(sqlx::query_as(
            "SELECT played::text, (played-withheld)::text \
             FROM story_coverage WHERE file_id=$1",
        )
        .bind(file)
        .fetch_one(&pool)
        .await?)
    };
    assert_eq!(effective(last).await?.1, "{[0,22000)}");
    let previous = preview(&c, &d, "recent", 20_000).await.reel.unwrap();
    anchor.position_ms = 9_000;
    let saved = send(&c, "recover", serde_json::to_value(&anchor)?).await;
    saved.assert_status_ok();
    assert_eq!(data::<StoryPoint>(saved.json()), anchor);
    assert_eq!(effective(first).await?.1, "{[0,22000)}");
    assert_eq!(
        effective(lost).await?,
        ("{[0,22000)}".into(), "{[0,9000)}".into())
    );
    assert_eq!(effective(last).await?, ("{[0,22000)}".into(), "{}".into()));
    assert_ne!(
        read(
            &c,
            &format!("/api/v1/story/reels/{}", previous.id),
            &c.bearer
        )
        .await
        .status_code(),
        StatusCode::PARTIAL_CONTENT
    );
    assert!(preview(&c, &d, "recent", 20_000).await.reel.is_none());
    record(&c, &b, &[(10_000, 12_000)]).await.assert_status_ok();
    assert_eq!(effective(lost).await?.1, "{[0,9000),[10000,12000)}");
    assert_eq!(position(&c, last).await.unwrap(), anchor);
    assert_eq!(ordinary(&pool).await?, before);
    settings(&c, false).await;
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT count(*) FROM story_anchors")
            .fetch_one(&pool)
            .await?,
        0
    );
    settings(&c, true).await;
    send(&c, "anchor", input)
        .await
        .assert_status(StatusCode::CONFLICT);
    assert!(position(&c, last).await.is_none());
    finish_server(c, pool).await
}

/// Exercise the same route sequence as a first-time viewer. Times here
/// include admission and media work, without a client network or display.
#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
#[ignore = "measure replay and silent navigation against a generated 1080p video"]
async fn hd_recovery_controls(pool: PgPool) -> Result<()> {
    use std::time::Instant;
    let folder = tempfile::tempdir()?;
    let path = folder.path().join("story.mkv");
    hd_film(&path, 60)?;
    let c = Console::with_story(&pool).await?;
    let file = add_film(&pool, &path).await?;
    subtitle_search(&c, true).await;
    lines(
        &pool,
        file,
        &[
            (2_000, 4_500, "How far to the station?"),
            (6_000, 10_100, "A few miles."),
            (30_000, 33_000, "Here is my ticket."),
            (50_000, 53_000, "All aboard."),
        ],
    )
    .await?;
    let before = ordinary(&pool).await?;
    let src: StorySource = c.get(&format!("/api/v1/story/source/{file}")).await;
    assert!(src.tools && !src.enabled);
    let body = json!({
        "file_id":file, "revision":src.revision, "from_ms":0,
        "position_ms":22_000, "language":"en"
    });
    for pass in ["first", "repeat"] {
        let start = Instant::now();
        let response = send(&c, "exchange", body.clone()).await;
        response.assert_status_ok();
        let reel = data::<StoryResult>(response.json()).reel.expect("exchange");
        let ready = start.elapsed();
        assert_eq!(reel.clips, 1);
        assert!(reel.moments[0].source_ms <= 2_000);
        assert!(
            (10_100..11_100)
                .contains(&(reel.moments[0].source_ms + reel.duration_ms))
        );
        let text = dialogue::captions(&c, &reel, folder.path()).await?;
        assert!(
            text.contains("station?")
                && text.contains("few miles.")
                && !text.contains("ticket")
        );
        eprintln!(
            "Story HD exchange {pass} ready={ready:?} duration_ms={} bytes={}",
            reel.duration_ms, reel.bytes
        );
    }

    let req = StoryPlacesRequest {
        file_id: file,
        limit_ms: Some(56_000),
        language: Some("en".into()),
    };
    for pass in ["first", "repeat"] {
        let begin = Instant::now();
        let reply = send(&c, "places", serde_json::to_value(&req)?).await;
        reply.assert_status_ok();
        let places: StoryPlaces = data(reply.json());
        let map = begin.elapsed();
        assert!(places.valid_for(&req) && places.marks.len() >= 3);
        assert_eq!(places.marks[0].start_ms, 0);
        // Gaps before the third and fourth lines set the two re-entry
        // points. Changing a picture must not shift an entrance.
        assert!(places.marks.iter().any(|m| m.start_ms == 27_900));
        assert!(places.marks.iter().any(|m| m.start_ms == 47_900));
        for i in 0..places.marks.len().min(4) {
            let point = places.point(i, true).unwrap();
            let start = Instant::now();
            let shot = send(&c, "still", serde_json::to_value(&point)?).await;
            let elapsed = start.elapsed();
            let total = begin.elapsed();
            shot.assert_status_ok();
            shot.assert_header("content-type", "image/jpeg");
            let bytes = shot.as_bytes().len();
            assert!((1..=MAX_STILL_BYTES).contains(&bytes));
            eprintln!(
                "Story HD place {pass} index={i} map={map:?} still={elapsed:?} total={total:?} bytes={bytes} start_ms={} still_ms={}",
                places.marks[i].start_ms, point.position_ms
            );
        }
    }
    assert_eq!(ordinary(&pool).await?, before);
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT count(*) FROM story_viewers")
            .fetch_one(&pool)
            .await?,
        0
    );
    finish_server(c, pool).await
}
