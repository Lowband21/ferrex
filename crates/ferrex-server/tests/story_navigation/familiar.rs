//! A personal, request-local confirmation must never fill a skipped range
//! in the current episode or change the viewer's saved playback history.
use super::*;

async fn request(c: &Console, route: &str, body: &Value) -> Value {
    let response = c
        .server
        .post(&format!("/api/v1/story/{route}"))
        .add_header("authorization", &c.bearer)
        .json(body)
        .await;
    response.assert_status_ok();
    response.assert_header("cache-control", "private, no-store");
    data(response.json())
}

async fn coverage(pool: &PgPool) -> Result<Value> {
    Ok(sqlx::query_scalar(
        "SELECT jsonb_agg(to_jsonb(x) ORDER BY file_id) FROM story_coverage x",
    )
    .fetch_one(pool)
    .await?)
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn confirmation_extends_only_this_personal_request(
    pool: PgPool,
) -> Result<()> {
    let folder = tempfile::tempdir()?;
    let c = Console::with_story(&pool).await?;
    let [first, current, later] = episodes(&pool, folder.path()).await?;
    lines(
        &pool,
        first,
        &[
            (6_000, 8_000, "Seal the blue envelope."),
            (33_000, 34_000, "Past the duration."),
        ],
    )
    .await?;
    lines(
        &pool,
        current,
        &[
            (8_000, 9_000, "Skipped maple."),
            (14_000, 16_000, "They found the blue envelope!"),
            (16_500, 17_100, "Crossing willow."),
            (18_000, 19_000, "Future cedar."),
        ],
    )
    .await?;
    lines(&pool, later, &[(1_000, 2_000, "Later hemlock.")]).await?;
    settings(&c, true).await;
    subtitle_search(&c, true).await;
    let prior: StorySource =
        c.get(&format!("/api/v1/story/source/{first}")).await;
    let here: StorySource =
        c.get(&format!("/api/v1/story/source/{current}")).await;
    record(&c, &prior, &[(0, 4_000)]).await.assert_status_ok();
    record(&c, &here, &[(0, 5_000), (12_000, 22_000)])
        .await
        .assert_status_ok();
    let history = ordinary(&pool).await?;
    let recorded = coverage(&pool).await?;
    let plain = json!({
        "file_id":current, "revision":here.revision,
        "position_ms":17_000, "mode":"callback",
    });
    let before = request(&c, "context", &plain).await;
    assert_eq!(before["can_include_earlier"], true);
    assert_eq!(before["includes_earlier"], false);
    assert!(before["earlier"].is_null());
    assert!(before["callback"].is_string());
    let mut confirmed = plain.clone();
    confirmed["include_earlier"] = json!(true);
    let context = request(&c, "context", &confirmed).await;
    assert_eq!(context["includes_earlier"], true);
    assert_eq!(context["line"]["text"], "They found the blue envelope!");
    assert_eq!(context["earlier"]["episode"], 1);
    assert_eq!(context["earlier"]["text"], "Seal the blue envelope.");
    assert_eq!(context["recent_ms"], 5_000);
    assert!(context["callback"].is_null());
    assert_eq!(request(&c, "context", &plain).await, before);
    assert!(request(&c, "preview", &plain).await["reel"].is_null());

    let mut search = confirmed.clone();
    search["mode"] = json!("thread");
    let choices = request(&c, "threads", &search).await;
    assert_eq!(choices["phrases"], json!(["blue envelope"]));
    for hidden in ["maple", "willow", "cedar", "hemlock", "duration"] {
        search["query"] = json!(hidden);
        let result = request(&c, "preview", &search).await;
        assert!(result["reel"].is_null());
        assert_eq!(result["reason"], "no_match");
    }
    let result: StoryResult =
        serde_json::from_value(request(&c, "preview", &confirmed).await)?;
    let reel = result.reel.expect("a replay from the confirmed episode");
    assert!(reel.valid_moments());
    assert_eq!(reel.moments.len(), 1);
    assert_eq!(reel.moments[0].episode, Some(1));
    let path = format!("/api/v1/story/reels/{}", reel.id);
    read(&c, &path, &c.bearer)
        .await
        .assert_status(StatusCode::PARTIAL_CONTENT);
    c.server
        .get(&format!("/api/v1/story/edits/from-replay/{}", reel.id))
        .add_header("authorization", &c.bearer)
        .await
        .assert_status(StatusCode::NOT_FOUND);

    // A second available edition invalidates even an already-rendered reel.
    let second = folder.path().join("other.mkv");
    std::fs::copy(folder.path().join("original.mkv"), &second)?;
    sqlx::query(
        "INSERT INTO media_files (library_id,media_id,media_type,
            file_path,filename,file_size)
         SELECT library_id,media_id,media_type,$2,'other.mkv',file_size
         FROM media_files WHERE id=$1",
    )
    .bind(first)
    .bind(second.to_str().unwrap())
    .execute(&pool)
    .await?;
    read(&c, &path, &c.bearer)
        .await
        .assert_status(StatusCode::CONFLICT);
    let ambiguous = request(&c, "context", &confirmed).await;
    assert_eq!(ambiguous["can_include_earlier"], false);
    assert_eq!(ambiguous["includes_earlier"], false);
    assert!(ambiguous["earlier"].is_null());
    assert_eq!(ordinary(&pool).await?, history);
    assert_eq!(coverage(&pool).await?, recorded);
    finish_server(c, pool).await
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn cold_start_can_recap_without_coverage_or_dialogue(
    pool: PgPool,
) -> Result<()> {
    let folder = tempfile::tempdir()?;
    let c = Console::with_story(&pool).await?;
    let [prior, special, current] = episodes(&pool, folder.path()).await?;
    sqlx::query(
        "UPDATE episode_references SET episode_number = 0 WHERE file_id = $1",
    )
    .bind(special)
    .execute(&pool)
    .await?;
    settings(&c, true).await;
    let src: StorySource =
        c.get(&format!("/api/v1/story/source/{current}")).await;
    let plain = json!({
        "file_id":current, "revision":src.revision,
        "position_ms":0, "mode":"callback",
    });
    let before = request(&c, "context", &plain).await;
    assert_eq!(before["can_include_earlier"], true);
    assert_eq!(before["recap"], "no_coverage");
    let mut confirmed = plain.clone();
    confirmed["include_earlier"] = json!(true);
    let context = request(&c, "context", &confirmed).await;
    assert_eq!(context["includes_earlier"], true);
    assert_eq!(context["recent_ms"], 0);
    assert!(context["recap"].is_null());
    assert!(context["line"].is_null());
    confirmed["mode"] = json!("recap");
    let result: StoryResult =
        serde_json::from_value(request(&c, "preview", &confirmed).await)?;
    let reel = result.reel.expect("a recap without subtitles");
    assert_eq!(reel.moments.len(), 1);
    assert_eq!(reel.moments[0].episode, Some(1));
    assert!(reel.moments[0].source_ms >= 13_000);
    assert_eq!(request(&c, "context", &plain).await, before);

    // A membership spanning several episode numbers must not confer
    // access even when the selected episode's media_id is unambiguous.
    sqlx::query(
        "INSERT INTO episode_file_memberships(file_id,episode_id,position)
         SELECT $1, id, 1 FROM episode_references WHERE file_id = $2",
    )
    .bind(prior)
    .bind(special)
    .execute(&pool)
    .await?;
    let shared = request(&c, "context", &plain).await;
    assert_eq!(shared["can_include_earlier"], false);
    sqlx::query("DELETE FROM episode_file_memberships WHERE file_id = $1")
        .bind(prior)
        .execute(&pool)
        .await?;
    std::fs::rename(
        folder.path().join("0.mkv"),
        folder.path().join("offline.mkv"),
    )?;
    let missing = request(&c, "context", &plain).await;
    assert_eq!(missing["can_include_earlier"], false);
    let count: i64 = sqlx::query_scalar("SELECT count(*) FROM story_coverage")
        .fetch_one(&pool)
        .await?;
    assert_eq!(count, 0);
    finish_server(c, pool).await
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn a_one_shot_movie_recap_stops_at_the_resume_point(
    pool: PgPool,
) -> Result<()> {
    let folder = tempfile::tempdir()?;
    let c = Console::with_story(&pool).await?;
    let [_, episode, _] = episodes(&pool, folder.path()).await?;
    let file = add_film(&pool, &folder.path().join("original.mkv")).await?;
    settings(&c, true).await;
    let src: StorySource = c.get(&format!("/api/v1/story/source/{file}")).await;
    sqlx::query(
        "INSERT INTO user_watch_progress
          (user_id,media_uuid,media_type,position,duration,last_watched,updated_at)
         SELECT u.id,f.media_id,0,15.0,25.0,4321,4321
         FROM users u CROSS JOIN media_files f
         WHERE u.username='anna' AND f.id=$1",
    )
    .bind(file)
    .execute(&pool)
    .await?;
    let before = ordinary(&pool).await?;
    let plain = preview(&c, &src, "recap", 15_000).await;
    assert_eq!(plain.reason, Some(StoryMiss::NoCoverage));
    let reel = preview(&c, &src, "movie_so_far", 15_000)
        .await
        .reel
        .expect("viewer confirmed the first fifteen seconds");
    assert_eq!(reel.moments.len(), 1);
    assert_eq!(reel.moments[0].episode, None);
    assert_eq!(reel.moments[0].source_ms + reel.duration_ms, 15_000);
    let path = format!("/api/v1/story/reels/{}", reel.id);
    read(&c, &path, &c.bearer)
        .await
        .assert_status(StatusCode::PARTIAL_CONTENT);
    c.server
        .get(&format!("/api/v1/story/edits/from-replay/{}", reel.id))
        .add_header("authorization", &c.bearer)
        .await
        .assert_status(StatusCode::NOT_FOUND);
    let episode_src: StorySource =
        c.get(&format!("/api/v1/story/source/{episode}")).await;
    c.server
        .post("/api/v1/story/preview")
        .add_header("authorization", &c.bearer)
        .json(&json!({
            "file_id":episode, "revision":episode_src.revision,
            "position_ms":15_000, "mode":"movie_so_far",
        }))
        .await
        .assert_status(StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(preview(&c, &src, "recap", 15_000).await, plain);
    assert_eq!(ordinary(&pool).await?, before);
    let count: i64 = sqlx::query_scalar("SELECT count(*) FROM story_coverage")
        .fetch_one(&pool)
        .await?;
    assert_eq!(count, 0);
    sqlx::query("UPDATE media_files SET media_type='episode' WHERE id=$1")
        .bind(file)
        .execute(&pool)
        .await?;
    read(&c, &path, &c.bearer)
        .await
        .assert_status(StatusCode::NOT_FOUND);
    finish_server(c, pool).await
}
