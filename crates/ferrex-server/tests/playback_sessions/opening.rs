//! A season without chapter metadata. Use shifted, nonmusical test patterns
//! so a successful transfer cannot be a copy of the other episode's times.
use super::*;
use ferrex_core::api::types::playback::markers::{Evidence, SegmentKind};

fn make_pattern(path: &Path, offset: u32) -> Result<()> {
    use std::io::{BufWriter, Seek, Write};
    let mut audio = BufWriter::new(tempfile::tempfile()?);
    // One 20 ms mono record per tick, at 8 kHz. Use the same 55 seconds of
    // noise first near the beginning and then in the last third of each cut.
    let first = offset * 50;
    for tick in 0..13_500_u32 {
        let mut samples = [0; 320];
        let at = tick % 9_000;
        if (first..first + 2750).contains(&at) {
            let mut seed = (at - first) * 123_457;
            for i in (0..160).step_by((seed % 49 + 2) as usize) {
                seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                samples[2 * i..2 * i + 2]
                    .copy_from_slice(&(seed as i16).to_le_bytes());
            }
        }
        audio.write_all(&samples)?;
    }
    let mut input = audio.into_inner()?;
    input.rewind()?;
    let made=Command::new("ffmpeg")
        .stdin(input)
        .args(["-nostdin","-v","error","-xerror","-filter_threads","1",
            "-f","lavfi","-i","nullsrc=s=32x24:r=24:d=270,\
                geq=lum='36+182*mod(floor(X/4)+floor(Y/4)+floor(N/12),2)':cb=128:cr=128",
            "-f","s16le","-ar","8000","-ac","1","-i","pipe:0",
            "-vf","scale=192:144:flags=neighbor,setsar=1","-c:v","libx264",
            "-preset","ultrafast","-tune","zerolatency","-g","48","-threads:v","1",
            "-c:a","pcm_s16le"])
        .arg(path).status()?;
    anyhow::ensure!(made.success());
    Ok(())
}

async fn season(pool: &PgPool, root: &Path) -> Result<(Uuid, Vec<Uuid>)> {
    let library = Uuid::now_v7();
    let series = Uuid::now_v7();
    let season = Uuid::now_v7();
    sqlx::query("INSERT INTO libraries(id,name,library_type,paths) VALUES ($1,'Test Series','tvshows',ARRAY[$2::text])")
        .bind(library).bind(root.to_str()).execute(pool).await?;
    sqlx::query("INSERT INTO series(id,library_id,tmdb_id,title) VALUES ($1,$2,2100,'Test Series')")
        .bind(series).bind(library).execute(pool).await?;
    sqlx::query("INSERT INTO season_references(id,series_id,season_number,tmdb_series_id,library_id)
        VALUES($1,$2,1,2100,$3)").bind(season).bind(series).bind(library).execute(pool).await?;
    let mut files = Vec::new();
    for (i, offset) in [7, 17, 10].into_iter().enumerate() {
        let name = format!("episode-{}.mkv", i + 1);
        let path = root.join(&name);
        make_pattern(&path, offset)?;
        let file = Uuid::now_v7();
        let episode = Uuid::now_v7();
        sqlx::query("INSERT INTO media_files(id,library_id,media_id,media_type,file_path,filename,file_size,technical_metadata)
            VALUES($1,$2,$3,'episode',$4,$5,$6,'{\"duration\":270}')")
            .bind(file).bind(library).bind(episode).bind(path.to_str()).bind(name)
            .bind(path.metadata()?.len() as i64).execute(pool).await?;
        sqlx::query("INSERT INTO episode_references(id,series_id,season_id,file_id,season_number,episode_number,tmdb_series_id)
            VALUES($1,$2,$3,$4,1,$5,2100)")
            .bind(episode).bind(series).bind(season).bind(file).bind(i as i16+1).execute(pool).await?;
        files.push(file);
    }
    Ok((library, files))
}

async fn process_queue(
    server: &Server,
    library: &str,
    auth: &str,
) -> Result<MarkerLibrary> {
    let token = CancellationToken::new();
    let job = worker::spawn(server.state.clone(), token.clone());
    let done = timeout(Duration::from_secs(60), async {
        loop {
            let page: MarkerLibrary = data(
                &server
                    .http
                    .get(library)
                    .add_header("authorization", auth)
                    .await,
            );
            if page.queued == 0 {
                break page;
            }
            sleep(Duration::from_millis(200)).await;
        }
    })
    .await;
    token.cancel();
    job.await?;
    let page = done?;
    assert_eq!(page.failed, 0);
    Ok(page)
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn look_up_both_themes_and_reverify_the_reviewed_opening_at_its_own_time(
    pool: PgPool,
) -> Result<()> {
    let root = tempfile::tempdir()?;
    let (library, files) = season(&pool, root.path()).await?;
    let server = server(&pool).await?;
    let (admin, _) = server.administrator(&pool).await?;
    let auth = format!("Bearer {admin}");
    let base = "/api/v1/admin/playback-markers";
    let settings = format!("{base}/libraries/{library}");
    let source = format!("{base}/files/{}", files[1]);
    let target = format!("{base}/files/{}", files[0]);
    let playback = format!("/api/v1/stream/{}/cues", files[0]);
    let get = |path: &str| {
        server
            .http
            .get(path)
            .add_header("authorization", auth.as_str())
    };
    let post = |path: &str, body: Value| {
        server
            .http
            .post(path)
            .add_header("authorization", auth.as_str())
            .json(&body)
    };
    let listed: MarkerLibrary = data(&get(&settings).await);
    let batch = listed
        .files
        .iter()
        .find(|row| row.file_id == files[0])
        .unwrap()
        .season
        .unwrap();
    assert_eq!((batch.number, batch.files), (1, 3));
    assert_eq!(batch.estimated_read_bytes, listed.estimated_read_bytes);
    let start: MarkerLibrary =
        data(&post(&settings, json!({"action":"season","mode":"analyze",
            "file_id":files[0],"series_id":batch.series_id,"number":batch.number
        })).await);
    assert_eq!(start.queued, 3);
    let page = process_queue(&server, &settings, &auth).await?;
    assert_eq!(
        (page.with_chapters, page.with_suggestions, page.queued),
        (0, 3, 0)
    );
    assert!(page.cache_bytes > 0);
    let template: MarkerReview = data(&get(&source).await);
    for kind in [SegmentKind::Opening, SegmentKind::Ending] {
        assert!(template.suggestions.iter().any(|s| s.segment.kind == kind
            && s.evidence == Evidence::Recurrence
            && s.safe.is_some()));
    }
    assert!(template.playback.offers.is_empty());
    let saved:MarkerReview=data(&post(&source,json!({
        "revision":template.revision,"change":{"action":"save","map":{
            "segments":[{"kind":"opening","start_ms":17000,"end_ms":72000}]
        }}
    })).await);
    let approved:MarkerReview=data(&post(&source,json!({
        "revision":saved.revision,
        "change":{"action":"approve_theme","start_ms":17000,"end_ms":72000}
    })).await);
    let again = process_queue(&server, &settings, &auth).await?;
    assert_eq!(again.cache_bytes, page.cache_bytes);
    let local: MarkerReview = data(&get(&target).await);
    let placed = local
        .suggestions
        .iter()
        .find(|s| s.evidence == Evidence::Template)
        .unwrap();
    let [from, to] = placed.safe.unwrap();
    assert!(from >= 7_800 && to <= 61_200 && to - from > 50_000);
    assert!(local.playback.offers.is_empty());
    let configured: MarkerLibrary = data(
        &post(
            &settings,
            json!({
                "action":"settings","policy":{"use_templates":true}
            }),
        )
        .await,
    );
    assert!(configured.policy.use_templates);
    let live: PlaybackCues = data(&get(&playback).await);
    assert_eq!(live.offers.len(), 1);
    let offer = &live.offers[0];
    assert_eq!((offer.from_ms, offer.to_ms), (from, to));
    assert!(offer.automatic && offer.theme_id == placed.theme_id);
    post(
        &source,
        json!({"revision":approved.revision,"change":{"action":"reset"}}),
    )
    .await
    .assert_status_ok();
    let after: MarkerReview = data(&get(&target).await);
    assert!(after.playback.offers.is_empty());
    Ok(())
}
