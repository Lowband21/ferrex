//! One movie batch's answer at the batch size cap stays under
//! [`MOVIE_BATCH_ANSWER_LIMIT`].
//!
//! Clients sync a movie library one batch per request, and iOS refuses any
//! answer over 32 MiB. This encodes a full batch of
//! [`MOVIE_BATCH_MAX_MOVIES`] movies at the credit envelope the cap is sized
//! for. Every optional string is present and longer than a typical TMDB
//! value, so each credit costs more than an average real one (about 260 bytes
//! for cast and 276 for crew). It is a unit test so the landing gate runs it.

use super::{
    MOVIE_BATCH_ANSWER_LIMIT, MOVIE_BATCH_MAX_MOVIES, MovieBatch,
    serialize_batch_fetch_response, serialize_movie_batch_data,
};
use chrono::Utc;
use ferrex_model::details::{
    CastMember, CrewMember, EnhancedMovieDetails, ExternalIds, GenreInfo,
    PersonExternalIds, RelatedMediaRef,
};
use ferrex_model::{
    LibraryId, MediaFile, MediaFileMetadata, MediaID, MovieBatchId, MovieID,
    MovieReference,
};
use std::path::PathBuf;
use uuid::Uuid;

fn text(len: usize, seed: usize) -> String {
    let alphabet = b"abcdefghijklmnopqrstuvwxyz ABCDEFGHIJKLMNOPQRSTUVWXYZ";
    (0..len)
        .map(|i| alphabet[(i * 7 + seed * 13) % alphabet.len()] as char)
        .collect()
}

/// A TMDB-shaped image path: a slash, 27 characters and an extension.
fn image_path(seed: usize) -> String {
    format!("/{}.jpg", text(27, seed).replace(' ', "x"))
}

fn cast(n: usize) -> CastMember {
    CastMember {
        episode_count: None,
        total_episode_count: None,
        id: 1_000_000 + n as u64,
        person_id: Some(Uuid::now_v7()),
        credit_id: Some(format!("{n:024x}")),
        cast_id: Some(n as u64 + 1),
        name: text(16, n),
        original_name: Some(text(16, n + 1)),
        character: text(24, n + 2),
        profile_path: Some(image_path(n + 3)),
        order: n as u32,
        gender: Some(2),
        known_for_department: Some("Acting".to_string()),
        adult: Some(false),
        popularity: Some(12.5),
        also_known_as: vec![text(16, n + 4), text(16, n + 5)],
        external_ids: PersonExternalIds::default(),
        image_slot: n as u32,
        image_id: Some(Uuid::now_v7()),
    }
}

fn crew(n: usize) -> CrewMember {
    CrewMember {
        episode_count: None,
        total_episode_count: None,
        id: 2_000_000 + n as u64,
        person_id: Some(Uuid::now_v7()),
        credit_id: Some(format!("{n:024x}")),
        name: text(16, n),
        job: text(20, n + 1),
        department: text(14, n + 2),
        profile_path: Some(image_path(n + 3)),
        gender: Some(1),
        known_for_department: Some(text(14, n + 4)),
        adult: Some(false),
        popularity: Some(3.5),
        original_name: Some(text(16, n + 5)),
        also_known_as: vec![text(16, n + 6)],
        external_ids: PersonExternalIds::default(),
        profile_iid: Some(Uuid::now_v7()),
    }
}

/// A movie with every optional field present: an 800-character overview, 4
/// genres, 20 recommendations, 20 similar titles and a file with full
/// technical metadata.
fn movie(seed: usize, cast_n: usize, crew_n: usize) -> MovieReference {
    let library_id = LibraryId(Uuid::now_v7());
    let id = MovieID(Uuid::now_v7());
    let now = Utc::now();
    let related = |k: usize| {
        (0..20)
            .map(|i| RelatedMediaRef {
                tmdb_id: (k * 100 + i) as u64,
                title: Some(text(24, k + i)),
            })
            .collect::<Vec<_>>()
    };
    MovieReference {
        id,
        library_id,
        batch_id: Some(MovieBatchId::new(1).unwrap()),
        tmdb_id: seed as u64 + 1,
        title: text(24, seed).into(),
        details: EnhancedMovieDetails {
            original_language: Some("en".into()),
            metadata_coverage: Vec::new(),
            id: seed as u64 + 1,
            title: text(24, seed),
            original_title: Some(text(24, seed + 1)),
            overview: Some(text(800, seed + 2)),
            release_date: Some("2026-01-02".into()),
            runtime: Some(123),
            vote_average: Some(7.5),
            vote_count: Some(4_200),
            popularity: Some(99.0),
            content_rating: Some("PG-13".into()),
            content_ratings: Vec::new(),
            release_dates: Vec::new(),
            genres: (0..4)
                .map(|g| GenreInfo {
                    id: g,
                    name: text(12, g as usize),
                })
                .collect(),
            spoken_languages: Vec::new(),
            production_companies: Vec::new(),
            production_countries: Vec::new(),
            homepage: Some(format!("https://{}.example/", text(40, seed))),
            status: Some("Released".into()),
            tagline: Some(text(80, seed + 3)),
            budget: Some(100_000_000),
            revenue: Some(500_000_000),
            poster_path: Some("/abcdefghijklmnopqrstuvwxyz0.jpg".into()),
            backdrop_path: Some("/abcdefghijklmnopqrstuvwxyz1.jpg".into()),
            logo_path: Some("/abcdefghijklmnopqrstuvwxyz2.png".into()),
            primary_poster_iid: Some(Uuid::now_v7()),
            primary_backdrop_iid: Some(Uuid::now_v7()),
            images: Default::default(),
            cast: (0..cast_n).map(cast).collect(),
            crew: (0..crew_n).map(crew).collect(),
            videos: Vec::new(),
            keywords: Vec::new(),
            external_ids: ExternalIds::default(),
            alternative_titles: Vec::new(),
            translations: Vec::new(),
            collection: None,
            recommendations: related(1),
            similar: related(2),
        },
        endpoint: format!("/stream/{}", Uuid::now_v7()).into(),
        file: MediaFile {
            id: Uuid::now_v7(),
            media_id: MediaID::Movie(id),
            path: PathBuf::from(format!(
                "/media/movies/{}/{}.mkv",
                text(60, seed),
                text(60, seed + 1)
            )),
            filename: format!("{}.mkv", text(60, seed + 1)),
            size: 40_000_000_000,
            discovered_at: now,
            created_at: now,
            media_file_metadata: Some(MediaFileMetadata {
                duration: Some(7_200.0),
                width: Some(3840),
                height: Some(2160),
                video_codec: Some("hevc".into()),
                audio_codec: Some("truehd".into()),
                bitrate: Some(60_000_000),
                framerate: Some(23.976),
                file_size: 40_000_000_000,
                color_primaries: Some("bt2020".into()),
                color_transfer: Some("smpte2084".into()),
                color_space: Some("bt2020nc".into()),
                bit_depth: Some(10),
                parsed_info: Some(ferrex_model::files::ParsedMediaInfo::Movie(
                    ferrex_model::files::ParsedMovieInfo {
                        title: text(40, seed),
                        year: Some(2026),
                        resolution: Some("2160p".into()),
                        source: Some("BluRay".into()),
                        release_group: Some("GROUP".into()),
                    },
                )),
            }),
            library_id,
        },
        theme_color: Some("#112233".into()),
    }
}

/// Average cast and crew credits per movie the cap is sized for: about 1.9
/// times the heaviest per-batch average measured on real library data.
const ENVELOPE_CREDITS_PER_MOVIE: usize = 428;

#[test]
fn a_full_batch_at_the_cap_encodes_under_the_answer_limit() {
    let cast = ENVELOPE_CREDITS_PER_MOVIE / 3;
    let crew = ENVELOPE_CREDITS_PER_MOVIE - cast;
    let movies = (0..MOVIE_BATCH_MAX_MOVIES as usize)
        .map(|seed| movie(seed, cast, crew))
        .collect::<Vec<_>>();
    let batch = MovieBatch {
        batch_id: 1,
        version: 1,
        movies: &movies,
    };
    // `movie-batches:fetch` with one batch id, as iOS and Android send it.
    let fetch = serialize_batch_fetch_response(&[batch]).len();
    // `movie-batches/{batch_id}`.
    let item = serialize_movie_batch_data(&batch).len();
    eprintln!(
        "{} movies x {ENVELOPE_CREDITS_PER_MOVIE} credits: fetch {fetch} bytes, item {item} bytes, limit {}",
        movies.len(),
        MOVIE_BATCH_ANSWER_LIMIT
    );
    assert!(
        fetch <= MOVIE_BATCH_ANSWER_LIMIT,
        "a full batch encodes to {fetch} bytes, over the {}-byte limit",
        MOVIE_BATCH_ANSWER_LIMIT
    );
    assert!(item <= fetch);
}
