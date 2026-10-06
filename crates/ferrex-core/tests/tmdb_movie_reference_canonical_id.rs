//! Ensures TMDB conflicts converge to a canonical movie reference ID.

use chrono::Utc;
use ferrex_core::database::repositories::media_references::PostgresMediaReferencesRepository;
use ferrex_core::{
    database::repository_ports::media_references::MediaReferencesRepository,
    types::{
        details::{EnhancedMovieDetails, ExternalIds},
        files::MediaFile,
        ids::{LibraryId, MovieID},
        image::MediaImages,
        media::MovieReference,
        titles::MovieTitle,
        urls::{MovieURL, UrlLike},
    },
};
use ferrex_model::MediaID;
use sqlx::PgPool;
use uuid::Uuid;

async fn seed_movie_library(pool: &PgPool, library_id: LibraryId) {
    let unique_name = format!("Test Library - Movies {}", library_id);
    sqlx::query(
        r#"
        INSERT INTO libraries (id, name, paths, library_type, created_at, updated_at)
        VALUES ($1, $2, $3, $4, NOW(), NOW())
        "#,
    )
        .bind(library_id.to_uuid())
        .bind(unique_name)
        .bind(vec!["/test/movies"])
        .bind("movies")
        .execute(pool)
        .await
        .expect("seed library");
}

fn build_movie_reference(
    library_id: LibraryId,
    movie_id: MovieID,
    tmdb_id: u64,
    file_path: &str,
    poster_iid: Uuid,
) -> MovieReference {
    let details = EnhancedMovieDetails {
        original_language: None,
        metadata_coverage: Vec::new(),
        id: tmdb_id,
        title: format!("Test Movie {}", tmdb_id),
        original_title: None,
        overview: None,
        release_date: None,
        runtime: None,
        vote_average: None,
        vote_count: None,
        popularity: None,
        content_rating: None,
        content_ratings: Vec::new(),
        release_dates: Vec::new(),
        genres: Vec::new(),
        spoken_languages: Vec::new(),
        production_companies: Vec::new(),
        production_countries: Vec::new(),
        homepage: None,
        status: None,
        tagline: None,
        budget: None,
        revenue: None,
        poster_path: None,
        backdrop_path: None,
        logo_path: None,
        primary_poster_iid: Some(poster_iid),
        primary_backdrop_iid: None,
        images: MediaImages::default(),
        cast: Vec::new(),
        crew: Vec::new(),
        videos: Vec::new(),
        keywords: Vec::new(),
        external_ids: ExternalIds::default(),
        alternative_titles: Vec::new(),
        translations: Vec::new(),
        collection: None,
        recommendations: Vec::new(),
        similar: Vec::new(),
    };

    MovieReference {
        id: movie_id,
        library_id,
        batch_id: None,
        tmdb_id,
        title: MovieTitle::new(format!("Test Movie {}", tmdb_id))
            .expect("valid title"),
        details,
        endpoint: MovieURL::from_string(format!("/stream/{}", Uuid::now_v7())),
        file: MediaFile {
            id: Uuid::now_v7(),
            media_id: MediaID::Movie(movie_id),
            path: std::path::PathBuf::from(file_path),
            filename: std::path::Path::new(file_path)
                .file_name()
                .expect("file name")
                .to_string_lossy()
                .to_string(),
            size: 123,
            discovered_at: Utc::now(),
            created_at: Utc::now(),
            media_file_metadata: None,
            library_id,
        },
        theme_color: None,
    }
}

async fn seed_poster_image(pool: &PgPool, poster_iid: Uuid, movie_uuid: Uuid) {
    sqlx::query(
        r#"
        INSERT INTO tmdb_image_variants (
            id, tmdb_path, media_id, image_variant, media_type, width, height,
            vote_avg, vote_cnt, is_primary
        )
        VALUES ($1, $2, $3, 'poster', 'movie', 300, 450, 9.0, 100, true)
        "#,
    )
    .bind(poster_iid)
    .bind(format!("/poster-{}.jpg", poster_iid))
    .bind(movie_uuid)
    .execute(pool)
    .await
    .expect("seed poster image");
}

#[sqlx::test]
async fn movie_reference_conflict_returns_canonical_id(pool: PgPool) {
    let repo = PostgresMediaReferencesRepository::new(pool.clone());

    let library_id = LibraryId(Uuid::now_v7());
    seed_movie_library(&pool, library_id).await;

    let tmdb_id = 42;

    let first_id = MovieID::new();
    let poster_iid = Uuid::now_v7();
    seed_poster_image(&pool, poster_iid, first_id.to_uuid()).await;

    let movie1 = build_movie_reference(
        library_id,
        first_id,
        tmdb_id,
        "/test/movies/movie-a.mkv",
        poster_iid,
    );
    let stored1 = repo
        .store_movie_reference(&movie1)
        .await
        .expect("store first movie ref");
    assert_eq!(stored1, MediaID::Movie(first_id));

    // Same TMDB movie + library, but with a different generated UUID and file.
    let second_id = MovieID::new();
    let movie2 = build_movie_reference(
        library_id,
        second_id,
        tmdb_id,
        "/test/movies/movie-b.mkv",
        poster_iid,
    );
    let stored2 = repo
        .store_movie_reference(&movie2)
        .await
        .expect("store conflicting movie ref");

    // `(tmdb_id, library_id)` conflict keeps the existing row id, so the
    // returned MediaID must be the canonical (first) id.
    assert_eq!(stored2, MediaID::Movie(first_id));

    let count: i64 = sqlx::query_scalar(
        "SELECT COUNT(*)::bigint FROM movie_references WHERE tmdb_id = $1 AND library_id = $2",
    )
        .bind(tmdb_id as i64)
        .bind(library_id.to_uuid())
        .fetch_one(&pool)
        .await
        .expect("count movie_references rows");
    assert_eq!(count, 1);

    let persisted_movie_id: Uuid = sqlx::query_scalar(
        "SELECT id FROM movie_references WHERE tmdb_id = $1 AND library_id = $2",
    )
        .bind(tmdb_id as i64)
        .bind(library_id.to_uuid())
        .fetch_one(&pool)
        .await
        .expect("fetch canonical movie reference id");
    assert_eq!(persisted_movie_id, first_id.to_uuid());

    // The media_files row for the second file must also be aligned to the
    // canonical movie id (not the newly generated second_id).
    let file_media_id: Uuid = sqlx::query_scalar(
        "SELECT media_id FROM media_files WHERE file_path = $1",
    )
    .bind("/test/movies/movie-b.mkv")
    .fetch_one(&pool)
    .await
    .expect("fetch media_files.media_id for second file");
    assert_eq!(file_media_id, first_id.to_uuid());
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn rich_movie_credits_survive_single_bulk_and_batch_reads(pool: PgPool) {
    use ferrex_model::details::{CastMember, CrewMember, MetadataCoverage};
    let repo = PostgresMediaReferencesRepository::new(pool.clone());
    let library_id = LibraryId::new();
    let movie_id = MovieID::new();
    let poster = Uuid::now_v7();
    seed_movie_library(&pool, library_id).await;
    seed_poster_image(&pool, poster, movie_id.to_uuid()).await;
    let mut movie = build_movie_reference(
        library_id,
        movie_id,
        42,
        "/test/rich-metadata.mkv",
        poster,
    );
    movie.details.cast = (0..31)
        .map(|i| {
            serde_json::from_value::<CastMember>(serde_json::json!({
        "id":100+i,"name":format!("Person {i}"),"credit_id":format!("cast-{i}"),
        "character":format!("Character {i}"),"order":i,"image_slot":u32::MAX,
    })).unwrap()
        })
        .collect();
    let jobs = [
        "Director",
        "Producer",
        "Writer",
        "Editor",
        "Original Music Composer",
        "Costume Design",
        "Stunts",
        "Casting",
        "Production Design",
        "Sound Mixer",
        "Visual Effects Supervisor",
        "Makeup Artist",
    ];
    movie.details.crew=jobs.iter().enumerate().map(|(i,job)|serde_json::from_value::<CrewMember>(serde_json::json!({
        "id":500,"name":"Many jobs","credit_id":format!("job-{i}"),"job":job,"department":"Production",
    })).unwrap()).collect();
    movie.details.metadata_coverage = vec![
        MetadataCoverage {
            field: "cast".into(),
            scope: "movie".into(),
            fetched_at: 1700000000,
        },
        MetadataCoverage {
            field: "crew".into(),
            scope: "movie".into(),
            fetched_at: 1700000000,
        },
    ];
    repo.store_movie_reference(&movie).await.unwrap();
    let single = repo.get_movie_reference(&movie_id).await.unwrap();
    assert_eq!(single.details.cast.len(), 31);
    assert_eq!(single.details.cast[30].order, 30);
    assert_eq!(
        single.details.cast[30].credit_id.as_deref(),
        Some("cast-30")
    );
    assert!(single.details.cast.iter().all(|c| c.person_id.is_some()));
    assert_eq!(
        single
            .details
            .crew
            .iter()
            .map(|c| c.job.as_str())
            .collect::<Vec<_>>(),
        jobs
    );
    let normalized:(Option<i32>,Option<String>)=sqlx::query_as("SELECT order_index,credit_id FROM movie_cast WHERE movie_id=$1 AND person_tmdb_id=130")
        .bind(movie_id.to_uuid()).fetch_one(&pool).await.unwrap();
    assert_eq!(normalized, (Some(30), Some("cast-30".into())));
    let batch = repo
        .get_movie_references_by_batch(&library_id, single.batch_id.unwrap())
        .await
        .unwrap();
    assert_eq!(batch.len(), 1);
    assert_eq!(batch[0].details.cast, single.details.cast);
    assert_eq!(batch[0].details.crew, single.details.crew);
    let bulk = repo.get_all_movie_references().await.unwrap();
    assert_eq!(bulk.len(), 1);
    assert_eq!(bulk[0].details.cast, single.details.cast);
    assert_eq!(bulk[0].details.crew, single.details.crew);
}
