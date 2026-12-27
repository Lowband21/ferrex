//! Pause is read-only. Dialogue and recent footage are independent resources.
use super::*;
use ferrex_core::api::types::story::{StoryContext, StoryDialogue};

async fn request(c: &Console, src: &StorySource, at: u64) -> TestResponse {
    c.server
        .post("/api/v1/story/context")
        .add_header("authorization", &c.bearer)
        .json(&json!({"file_id":src.file_id,"revision":src.revision,
            "position_ms":at,"mode":"callback"}))
        .await
}

pub(super) async fn context(
    c: &Console,
    src: &StorySource,
    at: u64,
) -> StoryContext {
    let response = request(c, src, at).await;
    response.assert_status_ok();
    response.assert_header("cache-control", "private, no-store");
    data(response.json())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn manual_indexed_lines_obey_current_redaction_and_stay_private(
    pool: PgPool,
) -> Result<()> {
    let folder = tempfile::tempdir()?;
    let path = folder.path().join("story.mkv");
    film(&path)?;
    let c = Console::with_story(&pool).await?;
    let file = add_film(&pool, &path).await?;
    lines(
        &pool,
        file,
        &[
            (
                1_000,
                2_000,
                "Send the envelope to friend@example.org via Northgate.",
            ),
            (4_000, 5_000, "This line is not complete yet."),
        ],
    )
    .await?;
    settings(&c, true).await;
    subtitle_search(&c, true).await;
    let src: StorySource = c.get(&format!("/api/v1/story/source/{file}")).await;
    record(&c, &src, &[(0, 8_000)]).await.assert_status_ok();
    let first = context(&c, &src, 4_500).await;
    let index = first.line.unwrap();
    assert!(
        index.text.contains("Northgate") && !index.text.contains("example.org")
    );
    let recap = preview(&c, &src, "recap", 4_500).await.reel.unwrap();
    setting(&c, "subtitles.search.redact_more", ["Northgate"]).await;
    let revised = context(&c, &src, 4_500).await;
    let text = serde_json::to_string(&revised)?;
    assert!(text.contains("envelope"));
    for private in ["Northgate", "example.org", "friend@", "complete yet"] {
        assert!(!text.contains(private));
    }
    read(&c, &format!("/api/v1/story/reels/{}", recap.id), &c.bearer)
        .await
        .assert_status(StatusCode::CONFLICT);
    finish_server(c, pool).await
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn first_pause_no_subtitles_still_has_a_safe_replay(
    pool: PgPool,
) -> Result<()> {
    let folder = tempfile::tempdir()?;
    let path = folder.path().join("story.mkv");
    film(&path)?;
    let c = Console::with_story(&pool).await?;
    let file = add_film(&pool, &path).await?;
    let endpoint = format!("/api/v1/story/source/{file}");
    let off: StorySource = c.get(&endpoint).await;
    assert!(off.pause_context && !off.enabled);
    request(&c, &off, 5_000)
        .await
        .assert_status(StatusCode::CONFLICT);
    let before = ordinary(&pool).await?;
    settings(&c, true).await;
    let src: StorySource = c.get(&endpoint).await;
    let empty = context(&c, &src, 5_000).await;
    assert_eq!(empty.dialogue, StoryDialogue::NoCoverage);
    assert_eq!(empty.recent_ms, 0);
    assert_eq!(empty.recap, Some(StoryMiss::NoCoverage));
    assert!(
        !empty.can_search
            && !empty.can_include_earlier
            && empty.can_recap_movie
    );
    record(&c, &src, &[(0, 5_000), (12_000, 24_000)])
        .await
        .assert_status_ok();
    assert!(!context(&c, &src, 4_000).await.can_recap_movie);
    let pause = context(&c, &src, 17_000).await;
    assert!(pause.can_recap_movie);
    assert_eq!(pause.dialogue, StoryDialogue::NoTrack);
    assert!(
        pause.line.is_none() && pause.earlier.is_none() && !pause.can_search
    );
    assert_eq!(
        pause.callback,
        preview(&c, &src, "callback", 17_000).await.reason
    );
    assert!(pause.callback.is_some() && pause.thread.is_some());
    assert!(pause.recap.is_none());
    assert_eq!(pause.recent_ms, 5_000);
    let gap = context(&c, &src, 11_800).await;
    assert_eq!(gap.recent_ms, 0);
    assert!(preview(&c, &src, "recent", 11_800).await.reel.is_none());
    setting(&c, "subtitles.story.embedded", false).await;
    let disabled = context(&c, &src, 17_000).await;
    assert_eq!(disabled.dialogue, StoryDialogue::Disabled);
    assert_eq!(disabled.recent_ms, 5_000);
    let replay = preview(&c, &src, "recent", 17_000).await.reel.unwrap();
    assert_eq!(replay.duration_ms, 5_000);
    assert_eq!(replay.moments[0].source_ms, 12_000);
    let bytes = dialogue::download(&c, &replay).await?;
    assert_eq!(bytes.len() as u64, replay.bytes);
    assert_eq!(ordinary(&pool).await?, before);
    settings(&c, false).await;
    request(&c, &src, 17_000)
        .await
        .assert_status(StatusCode::CONFLICT);
    assert!(
        !read(&c, &format!("/api/v1/story/reels/{}", replay.id), &c.bearer)
            .await
            .status_code()
            .is_success()
    );
    finish_server(c, pool).await
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn recap_needs_a_scene_and_confirmation_needs_a_real_gap(
    pool: PgPool,
) -> Result<()> {
    let folder = tempfile::tempdir()?;
    let c = Console::with_story(&pool).await?;
    let [first, second, third] = episodes(&pool, folder.path()).await?;
    settings(&c, true).await;
    let current: StorySource =
        c.get(&format!("/api/v1/story/source/{third}")).await;
    let earlier: StorySource =
        c.get(&format!("/api/v1/story/source/{second}")).await;
    let oldest: StorySource =
        c.get(&format!("/api/v1/story/source/{first}")).await;
    record(&c, &current, &[(0, 650)]).await.assert_status_ok();
    let cold = context(&c, &current, 650).await;
    assert_eq!(cold.recent_ms, 0);
    assert_eq!(cold.recap, Some(StoryMiss::NoCoverage));
    assert!(cold.can_include_earlier);
    assert_eq!(
        preview(&c, &current, "recap", 650).await.reason,
        Some(StoryMiss::NoCoverage)
    );

    // The immediately previous episode is complete. Keep looking for
    // eligible earlier gaps before deciding whether to offer the choice.
    record(&c, &earlier, &[(0, 24_900)])
        .await
        .assert_status_ok();
    let partial = context(&c, &current, 650).await;
    assert!(partial.can_include_earlier);
    assert!(partial.recap.is_none());
    record(&c, &oldest, &[(0, 24_900)]).await.assert_status_ok();
    let complete = context(&c, &current, 650).await;
    assert!(!complete.can_include_earlier && !complete.earlier_unavailable);
    let reel = preview(&c, &current, "recap", 650).await.reel.unwrap();
    // Neither episode has dialogue. A complete viewing record alone
    // does not justify splicing two unrelated endings together.
    assert_eq!(reel.moments.len(), 1);
    assert_eq!(reel.moments[0].episode, Some(2));
    assert_eq!(reel.moments[0].source_ms, 12_900);
    assert_eq!(reel.duration_ms, 12_000);
    assert_eq!(
        preview(&c, &current, "recent", 650).await.reason,
        Some(StoryMiss::NoCoverage)
    );
    finish_server(c, pool).await
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn pause_shows_a_real_connection_only_after_both_lines_were_played(
    pool: PgPool,
) -> Result<()> {
    let folder = tempfile::tempdir()?;
    let c = Console::with_story(&pool).await?;
    let [first, current, _] = episodes(&pool, folder.path()).await?;
    dialogue::embed(
        folder.path(),
        0,
        "1
00:00:01,500 --> 00:00:03,500
Seal the blue envelope. hello@example.org

2
00:00:08,100 --> 00:00:09,000
A secret blue envelope.
",
    )?;
    dialogue::embed(
        folder.path(),
        1,
        "1
00:00:14,000 --> 00:00:16,000
They found the blue envelope!

2
00:00:16,400 --> 00:00:18,200
A surprise for you.
",
    )?;
    settings(&c, true).await;
    let src: StorySource =
        c.get(&format!("/api/v1/story/source/{current}")).await;
    let previous: StorySource =
        c.get(&format!("/api/v1/story/source/{first}")).await;
    record(&c, &src, &[(12_000, 24_000)])
        .await
        .assert_status_ok();
    let before = ordinary(&pool).await?;
    let first_time = context(&c, &src, 15_000).await;
    assert_eq!(first_time.dialogue, StoryDialogue::NoLines);
    assert!(first_time.can_include_earlier && !first_time.includes_earlier);
    assert!(first_time.line.is_none());
    let last = context(&c, &src, 17_000).await;
    assert!(last.earlier.is_none());
    assert_eq!(last.line.unwrap().source_ms, 14_000);
    record(&c, &previous, &[(0, 8_000)])
        .await
        .assert_status_ok();
    // Simulate a drive with a known failed inspection, then an ordinary
    // successful refresh. Keep the complete current line in both replies.
    let inspections = ferrex_core::database::repositories::media_inspections::MediaInspections::new(pool.clone());
    let stored = inspections.get(first).await?.unwrap();
    let facts = stored.outcome.unwrap();
    inspections
        .store_failure(
            first,
            stored.stamp,
            "Cannot inspect earlier episode",
            None,
        )
        .await?;
    let partial = context(&c, &src, 17_000).await;
    assert!(partial.earlier_unavailable);
    assert_eq!(partial.dialogue, StoryDialogue::Available);
    assert!(partial.earlier.is_none());
    assert_eq!(partial.line.unwrap().source_ms, 14_000);
    inspections
        .store(
            first,
            &ferrex_transcode::inspect::Inspection {
                stamp: stored.stamp,
                facts: facts.facts,
                keyframes: facts.keyframes,
            },
            stored.complete,
        )
        .await?;
    let began = std::time::Instant::now();
    let hit = context(&c, &src, 17_000).await;
    eprintln!(
        "Story pause with two embedded tracks took {:?}",
        began.elapsed()
    );
    assert!(!hit.earlier_unavailable);
    assert_eq!(hit.dialogue, StoryDialogue::Available);
    assert_eq!(hit.episode, Some(2));
    assert_eq!(hit.callback, None);
    assert!(hit.can_search && !hit.authored && !hit.includes_earlier);
    let text = serde_json::to_string(&hit)?;
    for excluded in ["secret", "surprise", "hello@", "example.org"] {
        assert!(!text.contains(excluded));
    }
    let earlier = hit.earlier.unwrap();
    assert_eq!(earlier.episode, Some(1));
    assert_eq!(earlier.source_ms, 1_500);
    assert!(earlier.text.contains("blue envelope"));
    assert_eq!(hit.threads.phrases, vec!["blue envelope"]);
    assert!(preview(&c, &src, "callback", 17_000).await.reel.is_some());
    assert_eq!(ordinary(&pool).await?, before);
    finish_server(c, pool).await
}
