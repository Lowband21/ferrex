//! The background inspection must look at every file once, again when
//! something changed, and never in a loop.

use anyhow::Result;
use chrono::{Duration, Utc};
use ferrex_core::database::repositories::media_inspections::{
    Failure, MediaInspections,
};
use ferrex_model::playback::facts::MediaFacts;
use ferrex_transcode::{
    inspect::{Inspection, Stamp},
    keyframes::{KeyPoint, KeyframeIndex},
};
use sqlx::PgPool;
use uuid::Uuid;

async fn add_file(pool: &PgPool, library: Uuid, name: &str) -> Result<Uuid> {
    let id = Uuid::now_v7();
    sqlx::query(
        "INSERT INTO media_files (id, library_id, media_id, media_type, file_path, filename, file_size, fingerprint_mtime_ms)
         VALUES ($1, $2, $3, 'movie', $4, $4, 1000, 5000)",
    )
    .bind(id)
    .bind(library)
    .bind(Uuid::now_v7())
    .bind(format!("/films/{name}"))
    .execute(pool)
    .await?;
    Ok(id)
}

fn inspection(size: u64, modified_ms: i64) -> Inspection {
    let facts: MediaFacts = serde_json::from_str(
        r#"{"container":"matroska","duration":5400.5,"video":[{"index":0,"codec":"hevc","width":3840,
            "height":2160,"bit_depth":10,"chroma":"4:2:0","pixel_format":"yuv420p10le","transfer":"pq"}]}"#,
    )
    .unwrap();
    Inspection {
        stamp: Stamp { size, modified_ms },
        facts,
        keyframes: KeyframeIndex::new(
            [(0, 0), (4000, 900), (9000, 2100)]
                .map(|(time_ms, offset_kib)| KeyPoint {
                    time_ms,
                    offset_kib,
                })
                .to_vec(),
        ),
    }
}

async fn waiting(inspections: &MediaInspections) -> Result<Vec<String>> {
    Ok(inspections
        .waiting(10)
        .await?
        .into_iter()
        .map(|file| {
            file.path
                .file_name()
                .unwrap()
                .to_string_lossy()
                .into_owned()
        })
        .collect())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn cached_alternates_are_checked_once_without_losing_the_index(
    pool: PgPool,
) -> Result<()> {
    let library = Uuid::now_v7();
    sqlx::query("INSERT INTO libraries (id, name, library_type, paths) VALUES ($1, 'Films', 'movies', ARRAY['/films'])")
        .bind(library)
        .execute(&pool)
        .await?;
    let store = MediaInspections::new(pool.clone());
    let mut found = inspection(1000, 5000);
    found.facts.audio = serde_json::from_value(serde_json::json!([
        {"index": 1, "language": "eng", "default": true, "codec": "ac3", "channels": 6, "sample_rate": 48000},
        {"index": 2, "language": "en", "codec": "aac", "channels": 2, "sample_rate": 48000}
    ]))?;
    let file = add_file(&pool, library, "alternate.mkv").await?;
    store.store(file, &found, true).await?;
    let mut other = found.clone();
    other.facts.audio[1].label.commentary = true;
    let special = add_file(&pool, library, "commentary.mkv").await?;
    store.store(special, &other, true).await?;
    other.facts.audio.pop();
    let single = add_file(&pool, library, "single.mkv").await?;
    store.store(single, &other, true).await?;

    sqlx::raw_sql(include_str!("../migrations/133_compare_audio_mixes.sql"))
        .execute(&pool)
        .await?;
    assert_eq!(waiting(&store).await?, ["alternate.mkv"]);
    let before = store.get(file).await?.unwrap().outcome.unwrap();
    assert_eq!(before.facts, found.facts);
    assert_eq!(before.keyframes, found.keyframes);
    found.facts.audio[1].matches_default = true;
    store.store(file, &found, true).await?;
    assert!(waiting(&store).await?.is_empty());
    assert!(
        store.get(file).await?.unwrap().outcome.unwrap().facts.audio[1]
            .matches_default
    );
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn films_that_claim_dolby_vision_are_looked_at_again(
    pool: PgPool,
) -> Result<()> {
    let library = Uuid::now_v7();
    sqlx::query("INSERT INTO libraries (id, name, library_type, paths) VALUES ($1, 'Films', 'movies', ARRAY['/films'])")
        .bind(library)
        .execute(&pool)
        .await?;
    let store = MediaInspections::new(pool.clone());
    let plain = inspection(1000, 5000);
    let mut dolby = plain.clone();
    dolby.facts.video[0].dolby_vision = Some(serde_json::from_value(
        serde_json::json!(
            {"profile": 7, "level": 6, "compatibility": 6, "enhancement_layer": true}
        ),
    )?);
    for (name, found) in [("plain.mkv", &plain), ("dolby.mkv", &dolby)] {
        let file = add_file(&pool, library, name).await?;
        store.store(file, found, true).await?;
    }
    sqlx::raw_sql(include_str!("../migrations/158_check_dolby_vision.sql"))
        .execute(&pool)
        .await?;
    assert_eq!(waiting(&store).await?, ["dolby.mkv"]);
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn files_wait_until_inspected_and_again_when_they_change(
    pool: PgPool,
) -> Result<()> {
    let library = Uuid::now_v7();
    sqlx::query("INSERT INTO libraries (id, name, library_type, paths) VALUES ($1, 'Films', 'movies', ARRAY['/films'])")
        .bind(library)
        .execute(&pool)
        .await?;
    let first = add_file(&pool, library, "first.mkv").await?;
    let second = add_file(&pool, library, "second.mkv").await?;
    let inspections = MediaInspections::new(pool.clone());
    assert_eq!(waiting(&inspections).await?.len(), 2);

    // The scanner's record is out of date: inspected once, not for ever.
    let found = inspection(1200, 6000);
    inspections.store(first, &found, true).await?;
    assert_eq!(waiting(&inspections).await?, ["second.mkv"]);
    let stored = inspections.get(first).await?.unwrap();
    assert_eq!(stored.stamp, found.stamp);
    let facts = stored.outcome.unwrap();
    assert_eq!(
        (facts.facts, facts.keyframes),
        (found.facts, found.keyframes)
    );

    // Once the scanner notices a change, the file is looked at again.
    let touch = "UPDATE media_files SET file_size = $2, updated_at = now() + interval '1 second' WHERE id = $1";
    sqlx::query(touch)
        .bind(first)
        .bind(1200i64)
        .execute(&pool)
        .await?;
    sqlx::query(
        "UPDATE media_files SET fingerprint_mtime_ms = 6000 WHERE id = $1",
    )
    .bind(first)
    .execute(&pool)
    .await?;
    assert_eq!(waiting(&inspections).await?, ["second.mkv"]);
    sqlx::query(touch)
        .bind(first)
        .bind(1300i64)
        .execute(&pool)
        .await?;
    assert_eq!(waiting(&inspections).await?, ["second.mkv", "first.mkv"]);
    inspections
        .store(first, &inspection(1300, 6000), true)
        .await?;

    // Facts found while someone waited are completed later.
    inspections
        .store(second, &inspection(1000, 5000), false)
        .await?;
    assert_eq!(waiting(&inspections).await?, ["second.mkv"]);
    inspections
        .store(second, &inspection(1000, 5000), true)
        .await?;
    assert!(waiting(&inspections).await?.is_empty());

    // An older inspector's rows are not used, and are written again.
    sqlx::query("UPDATE media_inspections SET facts_version = 0 WHERE media_file_id = $1")
        .bind(second)
        .execute(&pool)
        .await?;
    assert_eq!(inspections.get(second).await?, None);
    assert_eq!(waiting(&inspections).await?, ["second.mkv"]);
    assert_eq!(inspections.progress().await?.inspected, 1);
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn failures_are_kept_and_retried_only_when_due(
    pool: PgPool,
) -> Result<()> {
    let library = Uuid::now_v7();
    sqlx::query("INSERT INTO libraries (id, name, library_type, paths) VALUES ($1, 'Films', 'movies', ARRAY['/films'])")
        .bind(library)
        .execute(&pool)
        .await?;
    let file = add_file(&pool, library, "broken.mkv").await?;
    let inspections = MediaInspections::new(pool.clone());
    let stamp = Stamp {
        size: 1000,
        modified_ms: 5000,
    };
    inspections
        .store_failure(file, stamp, "not video", None)
        .await?;
    assert!(waiting(&inspections).await?.is_empty());
    let stored = inspections.get(file).await?.unwrap();
    let failure = |reason: &str, temporary| {
        Err(Failure {
            reason: reason.into(),
            temporary,
        })
    };
    assert_eq!(stored.outcome, failure("not video", false));
    let progress = inspections.progress().await?;
    assert_eq!(
        (progress.files, progress.inspected, progress.failed),
        (1, 0, 1)
    );

    let later = Utc::now() + Duration::hours(1);
    inspections
        .store_failure(file, stamp, "slow", Some(later))
        .await?;
    assert!(waiting(&inspections).await?.is_empty());
    let stored = inspections.get(file).await?.unwrap();
    assert_eq!(stored.outcome, failure("slow", true));
    let earlier = Utc::now() - Duration::hours(1);
    inspections
        .store_failure(file, stamp, "slow", Some(earlier))
        .await?;
    assert_eq!(waiting(&inspections).await?, ["broken.mkv"]);

    // Files that are gone are left alone.
    sqlx::query("UPDATE media_files SET missing_since = now() WHERE id = $1")
        .bind(file)
        .execute(&pool)
        .await?;
    assert!(waiting(&inspections).await?.is_empty());
    sqlx::query("DELETE FROM media_files WHERE id = $1")
        .bind(file)
        .execute(&pool)
        .await?;
    assert_eq!(inspections.get(file).await?, None);
    Ok(())
}

/// Updating a server must repair already published titles even when the
/// inspector has nothing left to do and the files are never opened again.
#[sqlx::test(migrations = false)]
async fn upgrade_republishes_an_already_inspected_movie(
    pool: PgPool,
) -> Result<()> {
    use ferrex_core::{
        MIGRATOR,
        database::catalog_projection::{publish, stage_next},
    };
    use sqlx::migrate::Migrator;
    use std::borrow::Cow;

    let mut conn = pool.acquire().await?;
    sqlx::raw_sql("CREATE SCHEMA ferrex; SET search_path = ferrex, public")
        .execute(&mut *conn)
        .await?;
    let previous = Migrator {
        migrations: Cow::Owned(
            MIGRATOR
                .iter()
                .filter(|m| m.version < 134)
                .cloned()
                .collect(),
        ),
        ..Migrator::DEFAULT
    };
    previous.run(&mut *conn).await?;
    let library = Uuid::now_v7();
    sqlx::query("INSERT INTO libraries(id,name,library_type,paths) VALUES($1,'Films','movies',ARRAY['/films'])")
        .bind(library).execute(&pool).await?;
    let file = add_file(&pool, library, "already-seen.mkv").await?;
    sqlx::query("INSERT INTO movie_references(id,library_id,file_id,tmdb_id,title,batch_id)
                 SELECT media_id,library_id,id,42,'Film',1 FROM media_files WHERE id=$1")
        .bind(file).execute(&pool).await?;
    let store = MediaInspections::new(pool.clone());
    let mut found = inspection(1000, 5000);
    found.facts.bit_rate = Some(8_272_000);
    store.store(file, &found, true).await?;
    let cold = stage_next(&mut conn).await?.expect("initial projection");
    assert!(publish(&pool, cold).await?);
    sqlx::query("UPDATE archive_publications SET payload='old'")
        .execute(&pool)
        .await?;
    let card = || {
        sqlx::query_as::<_, (Option<i32>, Option<i64>)>(
            "SELECT resolution, bitrate FROM catalog_index_entries e
             JOIN catalog_index_ready r ON r.library_id=e.library_id AND r.storage_generation=e.generation"
        ).fetch_one(&pool)
    };
    assert_eq!(card().await?, (None, None));
    // The store cannot ask this older schema what is waiting.
    let seen = "SELECT complete FROM media_inspections WHERE media_file_id=$1";
    let seen = sqlx::query_scalar::<_, bool>(seen).bind(file);
    assert!(seen.fetch_one(&pool).await?);

    MIGRATOR.run(&mut *conn).await?;
    assert!(sqlx::query_scalar::<_, bool>(
        "SELECT payload IS NULL FROM archive_publications WHERE archive_key='1'"
    ).fetch_one(&pool).await?);
    let repair = stage_next(&mut conn).await?.expect("queued by upgrade");
    assert!(repair.warm);
    assert_eq!(repair.storage_generation, cold.storage_generation);
    assert!(publish(&pool, repair).await?);
    assert_eq!(card().await?, (Some(2160), Some(8_272_000)));
    assert!(stage_next(&mut conn).await?.is_none());
    assert!(waiting(&store).await?.is_empty());
    Ok(())
}

async fn video_metadata(
    pool: &PgPool,
    file: Uuid,
) -> Result<Option<ferrex_model::MediaFileMetadata>> {
    let payload: Option<serde_json::Value> = sqlx::query_scalar(
        "SELECT technical_metadata FROM browse_video_files WHERE id=$1",
    )
    .bind(file)
    .fetch_one(pool)
    .await?;
    Ok(payload.map(serde_json::from_value).transpose()?)
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn browse_uses_the_current_inspection_without_rewriting_the_scan(
    pool: PgPool,
) -> Result<()> {
    let library = Uuid::now_v7();
    sqlx::query("INSERT INTO libraries (id,name,library_type,paths) VALUES ($1,'Films','movies',ARRAY['/films'])")
        .bind(library).execute(&pool).await?;
    let file = add_file(&pool, library, "film.mkv").await?;
    sqlx::query("INSERT INTO movie_references(id,library_id,file_id,tmdb_id,title,batch_id)
                 SELECT media_id,library_id,id,42,'Film',1 FROM media_files WHERE id=$1")
        .bind(file).execute(&pool).await?;
    let store = MediaInspections::new(pool.clone());
    let mut found = inspection(1000, 5000);
    let mut preferred = found.facts.video[0].clone();
    preferred.index = 3;
    preferred.default = true;
    preferred.width = 1920;
    preferred.height = 1080;
    preferred.bit_rate = Some(4_800_000);
    found.facts.video.push(preferred);
    found.facts.bit_rate = Some(5_200_000);
    assert!(video_metadata(&pool, file).await?.is_none());
    // The quick pass already knows the selected track and the total rate.
    sqlx::query("DELETE FROM catalog_index_journal")
        .execute(&pool)
        .await?;
    sqlx::query("UPDATE archive_publications SET payload='old'")
        .execute(&pool)
        .await?;
    store.store(file, &found, false).await?;
    let video = video_metadata(&pool, file).await?.unwrap();
    let main = found.facts.main_video().unwrap();
    assert_eq!(
        (video.width, video.height),
        (Some(main.width), Some(main.height))
    );
    assert_eq!((video.bitrate, video.file_size), (Some(5_200_000), 1000));
    let revision = || {
        sqlx::query_scalar::<_, i64>(
        "SELECT revision FROM catalog_index_journal WHERE library_id=$1 AND kind='movie'"
    ).bind(library).fetch_one(&pool)
    };
    let quick = revision().await?;
    assert!(sqlx::query_scalar::<_,bool>(
        "SELECT payload IS NULL FROM archive_publications WHERE library_id=$1 AND archive_key='1'"
    ).bind(library).fetch_one(&pool).await?);

    // Completing the index or changing audio must not evict the new archive.
    sqlx::query("UPDATE archive_publications SET payload='new'")
        .execute(&pool)
        .await?;
    found.facts.audio = serde_json::from_value(serde_json::json!([
        {"index": 1, "codec": "aac", "channels": 2, "sample_rate": 48000}
    ]))?;
    store.store(file, &found, true).await?;
    assert_eq!(revision().await?, quick);
    assert!(sqlx::query_scalar::<_,bool>(
        "SELECT payload IS NOT NULL FROM archive_publications WHERE library_id=$1 AND archive_key='1'"
    ).bind(library).fetch_one(&pool).await?);
    assert!(
        sqlx::query_scalar::<_, bool>(
            "SELECT technical_metadata IS NULL FROM media_files WHERE id=$1"
        )
        .bind(file)
        .fetch_one(&pool)
        .await?
    );
    assert!(waiting(&store).await?.is_empty());

    // A same-length replacement must lose the previous file's picture.
    sqlx::query("UPDATE media_files SET fingerprint_mtime_ms=6000 WHERE id=$1")
        .bind(file)
        .execute(&pool)
        .await?;
    assert!(revision().await? > quick);
    assert!(video_metadata(&pool, file).await?.is_none());
    found.stamp.modified_ms = 6000;
    found.facts.bit_rate = None;
    found.facts.duration = Some(2.0);
    store.store(file, &found, true).await?;
    assert_eq!(
        video_metadata(&pool, file).await?.unwrap().bitrate,
        Some(4000)
    );
    found.facts.duration = None;
    store.store(file, &found, true).await?;
    assert_eq!(
        video_metadata(&pool, file).await?.unwrap().bitrate,
        Some(4_800_000)
    );
    found.facts.video[1].default = false;
    store.store(file, &found, true).await?;
    let largest = video_metadata(&pool, file).await?.unwrap();
    assert_eq!((largest.height, largest.bitrate), (Some(2160), None));

    // Older clients can still use the legacy file payload. Failed, outdated
    // and mismatched inspections cannot replace it.
    sqlx::query(r#"UPDATE media_files SET technical_metadata='{"file_size":1000,"width":1280,"height":720,"bitrate":900000,"video_codec":"h264"}' WHERE id=$1"#)
        .bind(file).execute(&pool).await?;
    let merged = video_metadata(&pool, file).await?.unwrap();
    assert_eq!(
        (merged.height, merged.video_codec.as_deref()),
        (Some(2160), Some("h264"))
    );
    sqlx::query(
        "UPDATE media_inspections SET facts_version=0 WHERE media_file_id=$1",
    )
    .bind(file)
    .execute(&pool)
    .await?;
    assert_eq!(
        video_metadata(&pool, file).await?.unwrap().height,
        Some(720)
    );
    found.stamp.size += 1;
    store.store(file, &found, true).await?;
    assert_eq!(
        video_metadata(&pool, file).await?.unwrap().height,
        Some(720)
    );
    found.stamp.size -= 1;
    store.store(file, &found, true).await?;
    store
        .store_failure(file, found.stamp, "unreadable", None)
        .await?;
    assert_eq!(
        video_metadata(&pool, file).await?.unwrap().height,
        Some(720)
    );
    Ok(())
}
