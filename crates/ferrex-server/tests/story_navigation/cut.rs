//! Exercise a portable, multi-episode cut over two windows and a restart.
use super::*;
use ferrex_core::api::types::story::edit::{Saved, Window};

async fn window(c: &Console, id: Uuid, at: u64, revision: u64) -> Window {
    let response=c.server.post(&format!("/api/v1/story/edits/{id}/window"))
        .add_header("authorization",&c.bearer)
        .json(&json!({"include_unseen":true,"start_ms":at,"expected_revision":revision})).await;
    response.assert_status_ok();
    data(response.json())
}

async fn save_position(
    c: &Console,
    id: Uuid,
    reel: Uuid,
    at: u64,
    revision: u64,
) -> TestResponse {
    c.server.put(&format!("/api/v1/story/edits/{id}/checkpoint"))
        .add_header("authorization",&c.bearer)
        .json(&json!({"reel_id":reel,"position_ms":at,"expected_revision":revision})).await
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn an_edit_resumes_across_servers_without_replaying_a_stale_page(
    pool: PgPool,
) -> Result<()> {
    let folder = tempfile::tempdir()?;
    let c = Console::with_story(&pool).await?;
    let [first, current, _] = episodes(&pool, folder.path()).await?;
    let before = ordinary(&pool).await?;
    settings(&c, true).await;
    let a: StorySource = c.get(&format!("/api/v1/story/source/{first}")).await;
    let b: StorySource =
        c.get(&format!("/api/v1/story/source/{current}")).await;
    let sources = json!([{"file_id":first,"revision":a.revision},
        {"file_id":current,"revision":b.revision}]);
    let instructions = json!({
        "scenes":[{"source":0,"start_ms":1000,"end_ms":1750},
            {"source":1,"start_ms":3000,"end_ms":3750}],
        "order":[1,0,1,0,1,0,1,0,1,0,1,0,1],
        "links":[{"trigger":1,"requires":[],"replay":[0]}]
    });
    let draft = c
        .server
        .post("/api/v1/story/edits/draft")
        .add_header("authorization", &c.bearer)
        .json(&json!({"sources":sources,"instructions":instructions}))
        .await;
    draft.assert_status_ok();
    let manifest: Value = data(draft.json());
    let check = c
        .server
        .post("/api/v1/story/edits/inspect")
        .add_header("authorization", &c.bearer)
        .json(&json!({"manifest":manifest}))
        .await;
    check.assert_status_ok();
    let matched: Value = data(check.json());
    for i in 0..2 {
        assert_eq!(matched["sources"][i]["status"], "exact");
        assert_eq!(matched["sources"][i]["binding"], sources[i]);
    }
    let save = |m: &Value| {
        c.server
            .post("/api/v1/story/edits")
            .add_header("authorization", &c.bearer)
            .json(&json!({"sources":sources,"name":"A crossing","manifest":m}))
    };
    let mut reversed = manifest.clone();
    reversed["instructions"]["links"][0] =
        json!({"trigger":0,"requires":[],"replay":[1]});
    save(&reversed)
        .await
        .assert_status(StatusCode::UNPROCESSABLE_ENTITY);
    let response = save(&manifest).await;
    response.assert_status_ok();
    let edit: Saved = data(response.json());
    assert_eq!(edit.duration_ms, 9_750);
    let page = window(&c, edit.id, 0, 0).await;
    assert_eq!(
        (page.start_ms, page.next_ms, page.total_ms),
        (0, Some(9_000), 9_750)
    );
    assert_eq!(page.reel.clips, 12);
    assert!(page.reel.moments.is_empty());
    // The next window was produced but the response never made it to
    // the player. Retrying must not retire the page still on screen.
    let lost = window(&c, edit.id, page.next_ms.unwrap(), 0).await;
    let next = window(&c, edit.id, page.next_ms.unwrap(), 0).await;
    assert_ne!(lost.reel.id, next.reel.id);
    let playing = format!("/api/v1/story/reels/{}", page.reel.id);
    read(&c, &playing, &c.bearer)
        .await
        .assert_status(StatusCode::PARTIAL_CONTENT);
    assert_eq!(
        (next.start_ms, next.next_ms, next.reel.duration_ms),
        (9_000, None, 750)
    );
    // A prefetch cannot claim progress on the prior page.
    save_position(&c, edit.id, next.reel.id, 8_999, 0)
        .await
        .assert_status(StatusCode::UNPROCESSABLE_ENTITY);
    save_position(&c, edit.id, page.reel.id, 9_000, 0)
        .await
        .assert_status_ok();
    let stale = format!("/api/v1/story/reels/{}", next.reel.id);
    read(&c, &stale, &c.bearer)
        .await
        .assert_status(StatusCode::PARTIAL_CONTENT);
    let restarted = Console::with_story(&pool).await?;
    read(&restarted, &stale, &restarted.bearer)
        .await
        .assert_status_not_found();
    let list: Value = restarted.get("/api/v1/story/edits").await;
    assert_eq!(list["edits"][0]["position_ms"], 9_000);
    let resumed = window(&restarted, edit.id, 9_000, 1).await;
    save_position(&restarted, edit.id, resumed.reel.id, 9_750, 1)
        .await
        .assert_status_ok();
    save_position(&c, edit.id, next.reel.id, 9_001, 1)
        .await
        .assert_status(StatusCode::CONFLICT);
    assert!(
        preview(&restarted, &b, "callback", 4_000)
            .await
            .reel
            .is_none()
    );
    record(&restarted, &b, &[(2_000, 4_000)])
        .await
        .assert_status_ok();
    assert!(
        preview(&restarted, &b, "callback", 4_000)
            .await
            .reel
            .is_none()
    );
    record(&restarted, &a, &[(1_000, 1_750)])
        .await
        .assert_status_ok();
    let linked = preview(&restarted, &b, "callback", 4_000)
        .await
        .reel
        .unwrap();
    assert_eq!(linked.duration_ms, 750);
    assert!(linked.valid_moments());
    assert_eq!(linked.moments.len(), 1);
    let origin = linked.moments[0];
    assert_eq!(
        (origin.season, origin.episode, origin.source_ms),
        (Some(1), Some(1), 1000)
    );
    assert_eq!(ordinary(&pool).await?, before);
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn an_alternate_opening_needs_review_and_never_inherits_watched_time(
    pool: PgPool,
) -> Result<()> {
    use ferrex_core::api::types::story::edit::{Confidence, Proposal};
    let folder = tempfile::tempdir()?;
    let c = Console::with_story(&pool).await?;
    let video = folder.path().join("story.mkv");
    let alternate = folder.path().join("longer.mkv");
    // A moving pattern and a rising tone. Two extra seconds of black and
    // silence in the alternate version change every subsequent timestamp.
    let picture = "nullsrc=s=128x96:r=25:d=14,geq=lum='112+45*sin(0.083*X+1.21*T)+42*cos(0.11*Y+2.3*T)+24*sin(0.05*X+0.18*Y+T*T*0.24)':cb='128+40*sin(1.7*T)':cr='128+35*cos(2.6*T)'";
    let sound = "aevalsrc='0.35*sin(2*PI*(300*t+26*t*t))':s=48000:d=14";
    let encode = [
        "-c:v",
        "libx264",
        "-pix_fmt",
        "yuv420p",
        "-threads:v",
        "2",
        "-crf",
        "16",
        "-g",
        "50",
        "-c:a",
        "pcm_s16le",
        "-preset",
        "veryfast",
    ];
    let made = Command::new("ffmpeg")
        .args([
            "-v", "error", "-n", "-f", "lavfi", "-i", picture, "-f", "lavfi",
            "-i", sound,
        ])
        .args(encode)
        .arg(&video)
        .status()?;
    anyhow::ensure!(made.success());
    let changed = Command::new("ffmpeg")
        .args(["-v", "error", "-n", "-i"])
        .arg(&video)
        .args(["-vf", "tpad=start_duration=2", "-af", "adelay=2000:all=1"])
        .args(encode)
        .arg(&alternate)
        .status()?;
    anyhow::ensure!(changed.success());
    let a = add_film(&pool, &video).await?;
    let b = Uuid::now_v7();
    sqlx::query("INSERT INTO movie_references(id,library_id,file_id,tmdb_id,title,batch_id)
        SELECT media_id,library_id,id,8743,'The signal',1 FROM media_files WHERE id=$1")
        .bind(a).execute(&pool).await?;
    sqlx::query("INSERT INTO media_files(id,library_id,media_id,media_type,file_path,filename,file_size)
        SELECT $2,library_id,media_id,media_type,$3,'longer.mkv',$4 FROM media_files WHERE id=$1")
        .bind(a).bind(b).bind(alternate.to_str().unwrap()).bind(alternate.metadata()?.len() as i64)
        .execute(&pool).await?;
    settings(&c, true).await;
    let original: StorySource =
        c.get(&format!("/api/v1/story/source/{a}")).await;
    let other: StorySource = c.get(&format!("/api/v1/story/source/{b}")).await;
    record(&c, &original, &[(0, 12_500)])
        .await
        .assert_status_ok();
    let target = json!({"file_id":b,"revision":other.revision});
    let draft=c.server.post("/api/v1/story/edits/draft").add_header("authorization",&c.bearer)
        .json(&json!({
            "sources":[{"file_id":a,"revision":original.revision}],
            "instructions":{
                "scenes":[{"source":0,"start_ms":4_000,"end_ms":10_000}],"order":[0]
            }
        })).await;
    draft.assert_status_ok();
    let document: Value = data(draft.json());
    let save = |m: &Value| {
        c.server.post("/api/v1/story/edits").add_header("authorization",&c.bearer)
        .json(&json!({"name":"Longer opening","manifest":m,"sources":[target]}))
    };
    save(&document)
        .await
        .assert_status(StatusCode::UNPROCESSABLE_ENTITY);
    let response = c
        .server
        .post("/api/v1/story/edits/align")
        .add_header("authorization", &c.bearer)
        .json(&json!({"manifest":document,"source":0,"target":target}))
        .await;
    response.assert_status_ok();
    let proposal: Proposal = data(response.json());
    let hint = &proposal.suggestions[0];
    assert_eq!(hint.status, Confidence::Matched);
    let proposed = hint.candidate.unwrap();
    assert!(
        proposed.start_ms.abs_diff(6_000) <= 40
            && proposed.end_ms.abs_diff(12_000) <= 40
    );
    let list = c.get::<Value>("/api/v1/story/edits").await;
    assert_eq!(list["edits"], json!([]));
    let accepted = proposal.revised.expect("both sound and picture");
    let changed = serde_json::to_value(accepted)?;
    assert_ne!(
        changed["editions"][0]["sha256"],
        document["editions"][0]["sha256"]
    );
    save(&changed).await.assert_status_ok();
    assert!(preview(&c, &other, "recap", 12_000).await.reel.is_none());
    let ids: Vec<Uuid> =
        sqlx::query_scalar("SELECT file_id FROM story_coverage")
            .fetch_all(&pool)
            .await?;
    assert_eq!(ids, [a]);

    // Take the exported instructions to a catalogue with new file IDs.
    // A movie number cannot distinguish the two versions. The digest
    // resolves one exact copy, but never chooses between identical files.
    let copied = folder.path().join("copy.mkv");
    let size = std::fs::copy(&video, &copied)?;
    let copy = Uuid::now_v7();
    sqlx::query("INSERT INTO media_files(id,library_id,media_id,media_type,file_path,filename,file_size)
        SELECT $2,library_id,media_id,media_type,$3,'copy.mkv',$4 FROM media_files WHERE id=$1")
        .bind(a).bind(copy).bind(copied.to_str().unwrap()).bind(size as i64)
        .execute(&pool).await?;
    let incoming = Console::with_story(&pool).await?;
    let inspect = |files: Value| {
        incoming
            .server
            .post("/api/v1/story/edits/inspect")
            .add_header("authorization", &incoming.bearer)
            .json(&json!({"manifest":document,"files":files}))
    };
    let matches: Value = data(inspect(json!([])).await.json());
    assert_eq!(matches["sources"][0]["status"], "ambiguous");
    sqlx::query("UPDATE media_files SET is_available=false WHERE id=$1")
        .bind(b)
        .execute(&pool)
        .await?;
    let matches: Value = data(inspect(json!([])).await.json());
    assert_eq!(matches["sources"][0]["status"], "ambiguous");
    let chosen: Value = data(inspect(json!([copy])).await.json());
    assert_eq!(chosen["sources"][0]["binding"]["file_id"], json!(copy));
    sqlx::query(
        "UPDATE media_files SET is_available=(id=$1) WHERE id IN ($1,$2)",
    )
    .bind(b)
    .bind(a)
    .execute(&pool)
    .await?;
    let matches: Value = data(inspect(json!([])).await.json());
    assert_eq!(matches, chosen);
    let mismatch: Value = data(inspect(json!([b])).await.json());
    assert_eq!(mismatch["sources"][0]["status"], "other_cut");
    let exact = &matches["sources"][0]["binding"];
    let saved=incoming.server.post("/api/v1/story/edits")
        .add_header("authorization",&incoming.bearer)
        .json(&json!({"name":"The original opening","manifest":document,"sources":[exact]})).await;
    saved.assert_status_ok();
    let saved: Saved = data(saved.json());
    let reexport: Value = incoming
        .get(&format!("/api/v1/story/edits/{}", saved.id))
        .await;
    assert_eq!(reexport, document);
    let page = window(&incoming, saved.id, 0, 0).await;
    assert_eq!(page.reel.duration_ms, 6000);
    let local: StorySource =
        incoming.get(&format!("/api/v1/story/source/{copy}")).await;
    assert_ne!(local.revision, original.revision);
    assert_eq!(
        preview(&incoming, &local, "recap", 12_000).await.reason,
        Some(StoryMiss::NoCoverage)
    );
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn scene_steps_follow_the_rendered_clock_while_authoring_preserves_original_times(
    pool: PgPool,
) -> Result<()> {
    let folder = tempfile::tempdir()?;
    let c = Console::with_story(&pool).await?;
    let [_, file, _] = episodes(&pool, folder.path()).await?;
    settings(&c, true).await;
    subtitle_search(&c, true).await;
    let src: StorySource = c.get(&format!("/api/v1/story/source/{file}")).await;
    lines(
        &pool,
        file,
        &[
            (1_100, 1_600, "A signal at the lighthouse."),
            (4_100, 4_600, "Watch the lighthouse."),
            (8_100, 8_600, "Get to the lighthouse."),
        ],
    )
    .await?;
    record(&c, &src, &[(1_000, 1_750), (4_000, 4_765), (8_000, 8_750)])
        .await
        .assert_status_ok();
    let response = c
        .server
        .post("/api/v1/story/preview")
        .add_header("authorization", &c.bearer)
        .json(
            &json!({"file_id":file,"revision":src.revision,"mode":"thread",
            "query":"lighthouse","position_ms":10_000,"offset":0}),
        )
        .await;
    response.assert_status_ok();
    let result: StoryResult = data(response.json());
    let reel = result.reel.expect("three earlier mentions");
    assert!(reel.valid_moments());
    // First picture of scenes two and three is at frames 23 and 45.
    // A paused seek to 750 ms would still show the first scene.
    let moments = reel
        .moments
        .iter()
        .map(|m| (m.source_ms, m.until_ms))
        .collect::<Vec<_>>();
    assert_eq!(moments, [(1000, 767), (4000, 1500), (8000, 2265)]);
    let local: Value = c
        .get(&format!("/api/v1/story/edits/from-replay/{}", reel.id))
        .await;
    assert_eq!(
        local["instructions"]["scenes"],
        json!([
            {"source":0,"start_ms":1000,"end_ms":1750},
            {"source":0,"start_ms":4000,"end_ms":4765},
            {"source":0,"start_ms":8000,"end_ms":8750}
        ])
    );
    finish_server(c, pool).await
}
