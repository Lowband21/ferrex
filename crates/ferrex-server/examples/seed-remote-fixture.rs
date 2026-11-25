//! Seed only the approved synthetic clip in the disposable staging database.
//! Uses ordinary media-reference persistence; playback/watch routes remain real.
use anyhow::{Context, Result, ensure};
use clap::Parser;
use ferrex_core::database::repository_ports::tmdb_metadata::TmdbMetadataRepository;
use ferrex_model::{
    LibraryId, MediaFile, MediaFileMetadata, MediaID, MovieID, MovieReference,
    image::MediaImages, titles::MovieTitle, urls::MovieURL,
};
use serde_json::json;
use sqlx::postgres::PgPoolOptions;
use std::path::PathBuf;
use uuid::Uuid;
#[derive(Parser)]
struct Args {
    #[arg(long)]
    library_id: Uuid,
    #[arg(long, default_value_t=60, value_parser=clap::value_parser!(u32).range(1..))]
    duration_seconds: u32,
}
#[tokio::main]
async fn main() -> Result<()> {
    let args = Args::parse();
    ensure!(
        [60, 600].contains(&args.duration_seconds),
        "only reviewed synthetic variants may be seeded"
    );
    let directory = if args.duration_seconds == 60 {
        PathBuf::from("/tmp/ferrex-remote-reset/fixtures")
    } else {
        PathBuf::from("/tmp/ferrex-remote-reset/fixtures/long")
    };
    let path =
        directory.join(format!("ferrex-sync-{}s.mkv", args.duration_seconds));
    let probe: serde_json::Value =
        serde_json::from_slice(&std::fs::read(directory.join("probe.json"))?)?;
    let actual_duration: f64 = probe["format"]["duration"]
        .as_str()
        .context("fixture duration missing")?
        .parse()?;
    ensure!(
        (actual_duration - f64::from(args.duration_seconds)).abs() < 0.1,
        "fixture duration differs from approved variant"
    );
    let size = std::fs::metadata(&path)
        .context("retained synthetic clip missing")?
        .len();
    let pool = PgPoolOptions::new()
        .max_connections(2)
        .after_connect(|connection, _| {
            Box::pin(async move {
                sqlx::query!("SET search_path=ferrex,public")
                    .execute(connection)
                    .await?;
                Ok(())
            })
        })
        .connect(&std::env::var("DATABASE_URL")?)
        .await?;
    let database: String =
        sqlx::query_scalar!(r#"SELECT current_database() AS "database!""#)
            .fetch_one(&pool)
            .await?;
    ensure!(
        database == "ferrex_remote_staging",
        "fixture seeder is staging-only"
    );
    let library_path: serde_json::Value = sqlx::query_scalar!(
        r#"SELECT to_jsonb(paths) AS "paths!" FROM libraries WHERE id=$1"#,
        args.library_id
    )
    .fetch_one(&pool)
    .await?;
    ensure!(
        library_path
            .to_string()
            .contains("/tmp/ferrex-remote-reset/fixtures"),
        "fixture library must use the synthetic root"
    );
    let id = MovieID(Uuid::new_v4());
    let library_id = LibraryId(args.library_id);
    let now = chrono::Utc::now();
    let tmdb_id = 9_000_000_000 + u64::from(args.duration_seconds);
    let title = format!("Ferrex sync {} seconds", args.duration_seconds);
    // The released catalog schema requires a primary poster identity. This
    // staging-owned placeholder is not an imported image or artwork acceptance.
    let poster: Uuid = sqlx::query_scalar!(
        "INSERT INTO tmdb_image_variants (id,image_variant,tmdb_path,media_id,media_type,width,height,iso_lang,vote_avg,vote_cnt,is_primary) VALUES ($1,'poster',$2,$3,'movie',480,720,NULL,0,0,true) ON CONFLICT (tmdb_path) DO UPDATE SET media_id=EXCLUDED.media_id RETURNING id",
        Uuid::new_v4(), format!("/fx-{}-{}.png",args.library_id.simple(),args.duration_seconds),
        id.0).fetch_one(&pool).await?;
    let movie = MovieReference {
        id,
        library_id,
        batch_id: None,
        tmdb_id,
        title: MovieTitle::from(title.clone()),
        details: serde_json::from_value(
            json!({"id":tmdb_id,"title":title,"overview":"Original synthetic click/flash acceptance signal; no external media.","runtime":(actual_duration/60.0).ceil() as u32,"primary_poster_iid":poster,"external_ids":{},"images":MediaImages::default(),"cast":[],"crew":[]}),
        )?,
        endpoint: MovieURL::from(format!("/media/{id}")),
        theme_color: None,
        file: MediaFile {
            id: Uuid::new_v4(),
            media_id: MediaID::Movie(id),
            path,
            filename: format!("ferrex-sync-{}s.mkv", args.duration_seconds),
            size,
            discovered_at: now,
            created_at: now,
            library_id,
            media_file_metadata: Some(MediaFileMetadata {
                duration: Some(actual_duration),
                width: Some(1280),
                height: Some(720),
                video_codec: Some("h264".into()),
                audio_codec: Some("pcm_s16le".into()),
                bitrate: None,
                framerate: Some(60.0),
                file_size: size,
                color_primaries: None,
                color_transfer: None,
                color_space: None,
                bit_depth: Some(8),
                parsed_info: None,
            }),
        },
    };
    let canonical = TmdbMetadataRepository::new(&pool)
        .store_movie_reference(&movie)
        .await?;
    println!(
        "{}",
        json!({"synthetic_movie_id":canonical,"library_id":args.library_id,"persistence":"ordinary store_movie_reference","playback_watch_path":"ordinary","hardware_acceptance":"unrun"})
    );
    Ok(())
}
