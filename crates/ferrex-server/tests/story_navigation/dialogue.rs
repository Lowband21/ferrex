//! A fresh installation can answer a callback without indexing the library.
use super::*;
use ferrex_core::api::types::story::StoryReel;

pub(super) fn embed(folder: &Path, index: u8, words: &str) -> Result<()> {
    let captions = folder.join("source.srt");
    std::fs::write(&captions, words)?;
    let status = Command::new("ffmpeg")
        .args(["-v", "error", "-y", "-i"])
        .arg(folder.join("original.mkv"))
        .arg("-i")
        .arg(&captions)
        .args([
            "-map",
            "0:v:0",
            "-map",
            "0:a:0",
            "-map",
            "1:s:0",
            "-c",
            "copy",
            "-metadata:s:s:0",
            "language=eng",
        ])
        .arg(folder.join(format!("{index}.mkv")))
        .status()?;
    anyhow::ensure!(status.success(), "could not embed captions");
    Ok(())
}

pub(super) async fn download(c: &Console, reel: &StoryReel) -> Result<Vec<u8>> {
    let path = format!("/api/v1/story/reels/{}", reel.id);
    let mut bytes = Vec::new();
    while (bytes.len() as u64) < reel.bytes {
        let begin = bytes.len() as u64;
        let end = reel.bytes.min(begin + 32_768) - 1;
        let piece = c
            .server
            .get(&path)
            .add_header("authorization", &c.bearer)
            .add_header("range", format!("bytes={begin}-{end}"))
            .await;
        piece.assert_status(StatusCode::PARTIAL_CONTENT);
        piece.assert_header(
            "content-range",
            format!("bytes {begin}-{end}/{}", reel.bytes),
        );
        assert_eq!(piece.as_bytes().len() as u64, 1 + end - begin);
        bytes.extend_from_slice(piece.as_bytes());
    }
    Ok(bytes)
}

pub(super) async fn captions(
    c: &Console,
    reel: &StoryReel,
    folder: &Path,
) -> Result<String> {
    let bytes = download(c, reel).await?;
    let local = folder.join("delivered.mp4");
    std::fs::write(&local, bytes)?;
    let decoded = Command::new("ffmpeg")
        .args(["-v", "error", "-i"])
        .arg(&local)
        .args(["-map", "0:s:0", "-f", "srt", "-"])
        .output()?;
    anyhow::ensure!(
        decoded.status.success(),
        "cannot decode the delivered captions"
    );
    Ok(String::from_utf8(decoded.stdout)?)
}

// The same dub moves from stream 2 to 1. The default on both files is
// Japanese. French only has a commentary on the second file.
pub(super) fn audio_fixture(
    folder: &Path,
    second: bool,
    words: &str,
) -> Result<()> {
    let captions = folder.join("link.srt");
    std::fs::write(&captions, words)?;
    let mut mux = Command::new("ffmpeg");
    mux.args(["-v", "error", "-y", "-i"])
        .arg(folder.join("original.mkv"))
        .args(["-f", "lavfi", "-i", "sine=frequency=760:duration=25", "-i"])
        .arg(captions)
        .args(["-map", "0:v:0", "-map"]);
    if second {
        mux.args([
            "1:a:0",
            "-map",
            "0:a:0",
            "-metadata:s:a:0",
            "language=eng",
            "-disposition:a:0",
            "0",
            "-metadata:s:a:1",
            "language=jpn",
            "-disposition:a:1",
            "default",
            "-metadata:s:a:2",
            "title=Director commentary",
        ]);
    } else {
        mux.args([
            "0:a:0",
            "-map",
            "1:a:0",
            "-metadata:s:a:0",
            "language=jpn",
            "-disposition:a:0",
            "default",
            "-metadata:s:a:1",
            "language=eng",
            "-disposition:a:1",
            "0",
        ]);
    }
    let status = mux
        .args([
            "-map",
            "0:a:0",
            "-metadata:s:a:2",
            "language=fra",
            "-disposition:a:2",
            "0",
            "-c:v",
            "copy",
            "-c:a",
            "aac",
        ])
        .args([
            "-map",
            "2:s:0",
            "-c:s",
            "srt",
            "-metadata:s:s:0",
            "language=eng",
        ])
        .arg(folder.join(if second { "1.mkv" } else { "0.mkv" }))
        .status()?;
    anyhow::ensure!(status.success(), "could not prepare the soundtracks");
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn recap_resolves_each_dub_or_declines_the_whole_reel(
    pool: PgPool,
) -> Result<()> {
    let folder = tempfile::tempdir()?;
    let c = Console::with_story(&pool).await?;
    let [first, current, _] = episodes(&pool, folder.path()).await?;
    audio_fixture(
        folder.path(),
        false,
        "1\n00:00:01,000 --> 00:00:03,000\nTake the copper badge to the harbor office.\n",
    )?;
    audio_fixture(
        folder.path(),
        true,
        "1\n00:00:01,000 --> 00:00:03,000\nThe copper badge turned up at the harbor.\n",
    )?;
    settings(&c, true).await;
    let previous: StorySource =
        c.get(&format!("/api/v1/story/source/{first}")).await;
    let src: StorySource =
        c.get(&format!("/api/v1/story/source/{current}")).await;
    for source in [&previous, &src] {
        record(&c, source, &[(0, 8_000)]).await.assert_status_ok();
    }
    let request = async |language: &str| {
        let reply = c.server.post("/api/v1/story/preview")
            .add_header("authorization", &c.bearer)
            .json(&json!({"file_id":current, "revision":src.revision,
                "position_ms":8_000, "mode":"recap", "audio_language":language})).await;
        reply.assert_status_ok();
        data::<StoryResult>(reply.json())
    };
    let local = folder.path().join("audio.mp4");
    for (language, hz) in [("en-GB", 760), ("ja", 300)] {
        let reel = request(language).await.reel.unwrap();
        assert_eq!(reel.moments.len(), 2);
        std::fs::write(&local, download(&c, &reel).await?)?;
        let decoded = Command::new("ffmpeg")
            .args(["-v", "error", "-i"])
            .arg(&local)
            .args([
                "-map", "0:a:0", "-ac", "1", "-ar", "8000", "-f", "s16le", "-",
            ])
            .output()?;
        anyhow::ensure!(
            decoded.status.success(),
            "could not decode both clips"
        );
        let pcm: Vec<_> = decoded
            .stdout
            .chunks_exact(2)
            .map(|n| i16::from_le_bytes([n[0], n[1]]))
            .collect();
        // Count rising zero crossings in one interior second of each clip.
        for ms in [0, reel.moments[0].until_ms] {
            let start = (ms as usize + 500) * 8;
            let count = pcm[start..start + 8000]
                .windows(2)
                .filter(|p| p[0] <= 0 && p[1] > 0)
                .count();
            assert!(count.abs_diff(hz) < 15, "{language} had {count} Hz");
        }
    }
    for missing in ["fr", "it"] {
        let result = request(missing).await;
        assert_eq!(result.reason, Some(StoryMiss::AudioUnavailable));
        assert!(result.reel.is_none());
    }
    finish_server(c, pool).await
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn embedded_dialogue_is_temporary_redacted_and_revocable(
    pool: PgPool,
) -> Result<()> {
    use ferrex_settings::catalog::subtitles;
    let folder = tempfile::tempdir()?;
    let c = Console::with_story(&pool).await?;
    assert!(!c.state.settings().get(&subtitles::INDEX));
    let [first, current, _] = episodes(&pool, folder.path()).await?;
    embed(
        folder.path(),
        0,
        "1
00:00:01,500 --> 00:00:03,500
Seal the blue envelope. anna@example.org

2
00:00:07,700 --> 00:00:08,300
A hidden violet ladder.

3
00:00:09,000 --> 00:00:10,000
A missing yellow door.
",
    )?;
    embed(
        folder.path(),
        1,
        "1
00:00:14,000 --> 00:00:16,000
They found the blue envelope!

2
00:00:16,400 --> 00:00:17,200
The violet ladder and yellow door.
",
    )?;
    settings(&c, true).await;
    let src: StorySource =
        c.get(&format!("/api/v1/story/source/{current}")).await;
    let previous: StorySource =
        c.get(&format!("/api/v1/story/source/{first}")).await;
    record(&c, &previous, &[(0, 8_000), (12_000, 24_000)])
        .await
        .assert_status_ok();
    record(&c, &src, &[(12_000, 24_000)])
        .await
        .assert_status_ok();
    let threads = || {
        c.server.post("/api/v1/story/threads")
        .add_header("authorization",&c.bearer)
        .json(&json!({"file_id":current,"revision":src.revision,"language":"en",
            "mode":"thread","position_ms":17_000}))
    };
    let began = std::time::Instant::now();
    let choices = threads().await;
    let browse = began.elapsed();
    choices.assert_status_ok();
    assert_eq!(
        choices.json::<Value>()["data"]["phrases"],
        json!(["blue envelope"])
    );
    let before = ordinary(&pool).await?;
    let began = std::time::Instant::now();
    let reel = preview(&c, &src, "callback", 17_000)
        .await
        .reel
        .expect("embedded setup");
    let preparation = began.elapsed();
    let began = std::time::Instant::now();
    let text = captions(&c, &reel, folder.path()).await?;
    eprintln!(
        "Story fixture with embedded text, browse={browse:?} prepare={preparation:?} read_and_decode={:?} bytes={} footage_ms={}",
        began.elapsed(),
        reel.bytes,
        reel.duration_ms
    );
    assert!(text.contains("blue envelope"), "{text}");
    assert!(!text.contains("anna") && !text.contains("example.org"));
    assert!(!text.contains("ladder") && !text.contains("door"));
    assert_eq!(ordinary(&pool).await?, before);
    let count: i64 =
        sqlx::query_scalar("SELECT count(*) FROM transcript_sources")
            .fetch_one(&pool)
            .await?;
    assert_eq!(count, 0);
    setting(&c, "subtitles.story.embedded", false).await;
    read(&c, &format!("/api/v1/story/reels/{}", reel.id), &c.bearer)
        .await
        .assert_status(StatusCode::CONFLICT);
    assert!(preview(&c, &src, "callback", 17_000).await.reel.is_none());
    setting(&c, "subtitles.story.embedded", true).await;
    assert_eq!(
        threads().await.json::<Value>()["data"]["phrases"],
        json!(["blue envelope"])
    );
    let track =
        lines(&pool, first, &[(1500, 3500, "Seal the blue envelope.")]).await?;
    sqlx::query("UPDATE transcript_sources SET status='invalidated', invalidated_at=now() WHERE id=$1")
        .bind(track).execute(&pool).await?;
    assert_eq!(
        threads().await.json::<Value>()["data"]["phrases"],
        json!([])
    );
    Ok(())
}

/// Use the real HTTP transport and a separate desktop test process, keeping
/// desktop dependencies out of the headless server.
#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
#[ignore = "run scripts/dev/story-playback.sh with a disposable database"]
async fn story_desktop_trial(pool: PgPool) -> Result<()> {
    use anyhow::Context;
    use ferrex_core::{
        domain::watch::{
            BeginOrdinaryViewingRequest, OrdinaryViewingBinding,
            OrdinaryViewingStartIntent,
        },
        types::{EpisodeID, MediaID},
    };
    use std::time::Duration;

    let folder = tempfile::tempdir()?;
    let work = folder.path().canonicalize()?;
    let c = Console::with_story(&pool).await?;
    let [first, current, _] = episodes(&pool, &work).await?;
    audio_fixture(
        &work,
        false,
        "1\n00:00:01,000 --> 00:00:03,000\nHide the blue envelope inside the station clock.\n",
    )?;
    audio_fixture(
        &work,
        true,
        "1\n00:00:12,000 --> 00:00:12,750\nI lost the envelope.\n\n2\n00:00:15,000 --> 00:00:16,000\nWho found the blue envelope by the clock?\n",
    )?;
    let account: Uuid =
        sqlx::query_scalar("SELECT id FROM users WHERE username='anna'")
            .fetch_one(&pool)
            .await?;
    let auth = super::party::device_login(&c, "anna").await?;
    let episode: Uuid =
        sqlx::query_scalar("SELECT media_id FROM media_files WHERE id=$1")
            .bind(current)
            .fetch_one(&pool)
            .await?;
    let begin = c
        .server
        .post("/api/v1/watch/viewings")
        .add_header("authorization", &auth)
        .json(&BeginOrdinaryViewingRequest {
            command_id: Uuid::new_v4(),
            media_id: MediaID::Episode(EpisodeID(episode)),
            intent: OrdinaryViewingStartIntent::Resume,
            resume_viewing_id: None,
        })
        .await;
    begin.assert_status_ok();
    let binding: OrdinaryViewingBinding = data(begin.json());
    let endpoint = c.server.server_address().context("test server address")?;
    let mut child = desktop(
        &work,
        "story_live_player",
        (
            endpoint.as_str().trim_end_matches('/'),
            account,
            auth.strip_prefix("Bearer ").context("throwaway login")?,
            first,
            current,
            &binding,
        ),
    )
    .await?;
    // The child pauses between ordinary heartbeats so both database
    // snapshots delimit exactly the playback detours.
    let mut before = None;
    for barrier in ["entered", "returned"] {
        let until = tokio::time::Instant::now() + Duration::from_secs(180);
        while !work.join(barrier).exists() {
            anyhow::ensure!(
                child.try_wait()?.is_none(),
                "desktop stopped before {barrier}"
            );
            anyhow::ensure!(
                tokio::time::Instant::now() < until,
                "desktop stalled before {barrier}"
            );
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        let now = ordinary(&pool).await?;
        if let Some(first) = before.take() {
            assert_eq!(now, first);
        } else {
            before = Some(now);
        }
        std::fs::write(work.join(format!("{barrier}.ok")), b"checked")?;
    }
    let status =
        tokio::time::timeout(Duration::from_secs(30), child.wait()).await??;
    anyhow::ensure!(status.success(), "desktop trial failed");
    let (at,closed):(i64,bool)=sqlx::query_as(
        "SELECT position_ms,playback_closed FROM watch_viewings WHERE viewing_id=$1")
        .bind(binding.viewing_id).fetch_one(&pool).await?;
    assert!((17_000..20_000).contains(&at));
    assert!(closed);
    let results:(i64,i64,bool)=sqlx::query_as(
        "SELECT position_ms,duration_ms,EXISTS (SELECT FROM story_coverage WHERE file_id=$1
            AND played @> int8range(12000,12750,'[)')
            AND played @> int8range(15000,16000,'[)') AND NOT played @> 1200::bigint)
         FROM story_edits WHERE account_id=$2")
        .bind(current).bind(account).fetch_one(&pool).await?;
    assert_eq!(results, (9_750, 9_750, true));
    finish_server(c, pool).await
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn a_known_alias_can_replay_the_original_name_then_the_rename(
    pool: PgPool,
) -> Result<()> {
    let folder = tempfile::tempdir()?;
    let c = Console::with_story(&pool).await?;
    let [first, reveal, current] = episodes(&pool, folder.path()).await?;
    lines(
        &pool,
        first,
        &[
            (1000, 2500, "Evelyn Stone reserved this cabin."),
            (5500, 7100, "We have her passport."),
        ],
    )
    .await?;
    lines(
        &pool,
        reveal,
        &[(1500, 3000, "Evelyn Stone now goes by Nora Bell.")],
    )
    .await?;
    lines(
        &pool,
        current,
        &[
            (1500, 3000, "We are looking for Nora Bell."),
            (3200, 5000, "Nora Bell is an alias for Andrea Long."),
        ],
    )
    .await?;
    settings(&c, true).await;
    subtitle_search(&c, true).await;
    let get = |id| format!("/api/v1/story/source/{id}");
    let start: StorySource = c.get(&get(first)).await;
    let link: StorySource = c.get(&get(reveal)).await;
    let now: StorySource = c.get(&get(current)).await;
    record(&c, &start, &[(0, 6000)]).await.assert_status_ok();
    record(&c, &now, &[(0, 8000)]).await.assert_status_ok();
    record(&c, &link, &[(0, 2000), (2100, 6000)])
        .await
        .assert_status_ok();
    assert!(preview(&c, &now, "callback", 3100).await.reel.is_none());
    record(&c, &link, &[(2000, 2100)]).await.assert_status_ok();
    let before = ordinary(&pool).await?;
    let reel = preview(&c, &now, "callback", 3100)
        .await
        .reel
        .expect("a two-scene callback");
    assert_eq!(reel.clips, 2);
    assert_eq!(
        reel.moments.iter().map(|m| m.episode).collect::<Vec<_>>(),
        [Some(1), Some(2)]
    );
    let text = captions(&c, &reel, folder.path()).await?;
    let setup = text.find("reserved this cabin").expect("the earlier name");
    let alias = text.find("now goes by").expect("the reveal");
    assert!(setup < alias);
    assert!(
        !text.contains("passport")
            && !text.contains("Andrea")
            && !text.contains("looking for")
    );
    assert_eq!(ordinary(&pool).await?, before);
    Ok(())
}
