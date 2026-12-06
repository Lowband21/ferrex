//! Library answers encoded by this crate's encoder for the iOS client's
//! tests (mobile/ios/AppTests/Data/LibraryGoldens/LibraryGoldens.swift).
//!
//! Every input is fixed, so the Swift file changes only when the encoder or
//! these inputs do. `ios_library_goldens_match_the_encoder` fails when the
//! committed file is not what the encoder writes now;
//! `print_ios_library_goldens` (ignored) prints the file between two marker
//! lines, and `REGENERATE` is the command that rewrites it from that output.
//! README.md beside the Swift file says what reads each answer and how the
//! file lands.

use crate::conversions::{batch_data, batch_sync, library};
use chrono::{DateTime, TimeZone, Utc};
use ferrex_model::details::{
    CastMember, CrewMember, ExternalIds, PersonExternalIds, RelatedMediaRef,
};
use ferrex_model::files::{
    ParsedEpisodeInfo, ParsedMediaInfo, ParsedMovieInfo,
};
use ferrex_model::image::MediaImages;
use ferrex_model::{
    EnhancedMovieDetails, EnhancedSeriesDetails, EpisodeDetails, EpisodeID,
    EpisodeReference, GenreInfo, Library, LibraryId, LibraryType, MediaFile,
    MediaFileMetadata, MediaID, MovieBatchId, MovieID, MovieReference,
    MovieReferenceBatchSize, SeasonDetails, SeasonID, SeasonReference, Series,
    SeriesID,
};
use std::path::PathBuf;
use uuid::Uuid;

/// `LibraryFixtures.id(n)` in the Swift tests:
/// 00000000-0000-4000-8000-<n as 12 hex digits>.
fn id(n: u128) -> Uuid {
    Uuid::from_u128(0x0000_0000_0000_4000_8000_0000_0000_0000 | n)
}

fn at(seconds: i64) -> DateTime<Utc> {
    Utc.timestamp_opt(seconds, 0).single().expect("valid time")
}

const MOVIES: u128 = 0x1;
const SHOWS: u128 = 0x2;
const T0: i64 = 1_764_892_800;

fn library(n: u128, name: &str, library_type: LibraryType) -> Library {
    Library {
        id: LibraryId(id(n)),
        name: name.to_string(),
        library_type,
        paths: vec![PathBuf::from(format!("/media/{}", name.to_lowercase()))],
        scan_interval_minutes: 60,
        last_scan: Some(at(T0 + 600)),
        enabled: true,
        auto_scan: true,
        watch_for_changes: true,
        analyze_on_scan: false,
        max_retry_attempts: 3,
        movie_ref_batch_size: MovieReferenceBatchSize::default(),
        created_at: at(T0),
        updated_at: at(T0 + 60),
        // The server leaves movie and series media to the archive endpoints.
        media: None,
    }
}

fn genre(id: u64, name: &str) -> GenreInfo {
    GenreInfo {
        id,
        name: name.to_string(),
    }
}

fn cast(n: u128, name: &str, character: &str, order: u32) -> CastMember {
    CastMember {
        episode_count: None,
        total_episode_count: None,
        id: 7_000 + n as u64,
        person_id: Some(id(0x900 + n)),
        credit_id: Some(format!("credit-{n}")),
        cast_id: Some(n as u64),
        name: name.to_string(),
        original_name: None,
        character: character.to_string(),
        profile_path: Some(format!("/profiles/{n}.jpg")),
        order,
        gender: None,
        known_for_department: Some("Acting".to_string()),
        adult: Some(false),
        popularity: None,
        also_known_as: Vec::new(),
        external_ids: PersonExternalIds::default(),
        image_slot: 1,
        image_id: Some(id(0xa00 + n)),
    }
}

fn crew(n: u128, name: &str, job: &str, department: &str) -> CrewMember {
    CrewMember {
        episode_count: None,
        total_episode_count: None,
        id: 8_000 + n as u64,
        // No person id: the client falls back to the credit id.
        person_id: None,
        credit_id: Some(format!("crew-credit-{n}")),
        name: name.to_string(),
        job: job.to_string(),
        department: department.to_string(),
        profile_path: None,
        gender: None,
        known_for_department: Some(department.to_string()),
        adult: Some(false),
        popularity: None,
        original_name: None,
        also_known_as: Vec::new(),
        external_ids: PersonExternalIds::default(),
        profile_iid: None,
    }
}

fn related(tmdb_id: u64, title: &str) -> RelatedMediaRef {
    RelatedMediaRef {
        tmdb_id,
        title: Some(title.to_string()),
    }
}

fn file(
    n: u128,
    media_id: MediaID,
    library: u128,
    filename: &str,
    parsed: Option<ParsedMediaInfo>,
) -> MediaFile {
    MediaFile {
        id: id(0x700 + n),
        media_id,
        path: PathBuf::from(format!("/media/{filename}")),
        filename: filename.to_string(),
        size: 1_000_000 + n as u64,
        discovered_at: at(T0 + 120),
        created_at: at(T0 + 120),
        media_file_metadata: Some(MediaFileMetadata {
            duration: Some(3_000.0),
            width: Some(1920),
            height: Some(1080),
            video_codec: Some("h264".to_string()),
            audio_codec: Some("aac".to_string()),
            bitrate: Some(8_000_000),
            framerate: Some(24.0),
            file_size: 1_000_000 + n as u64,
            color_primaries: None,
            color_transfer: None,
            color_space: None,
            bit_depth: Some(8),
            parsed_info: parsed,
        }),
        library_id: LibraryId(id(library)),
    }
}

fn movie_details(
    tmdb_id: u64,
    title: &str,
    overview: Option<&str>,
) -> EnhancedMovieDetails {
    EnhancedMovieDetails {
        original_language: None,
        metadata_coverage: Vec::new(),
        id: tmdb_id,
        title: title.to_string(),
        original_title: None,
        overview: overview.map(str::to_string),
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
        primary_poster_iid: None,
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
    }
}

/// Movie batch 1 (version 3): a fully described movie, whose file carries
/// the parsed movie name as the server's scanner records it, and a sparse
/// one whose overview is blank and whose title is not ASCII.
fn movies() -> Vec<MovieReference> {
    let heat = MovieID(id(0x101));
    let mut heat_details = movie_details(949, "Heat", Some("A heist crew."));
    heat_details.original_title = Some("Heat".to_string());
    heat_details.homepage = Some("https://example.com/heat".to_string());
    heat_details.poster_path = Some("/posters/heat.jpg".to_string());
    heat_details.backdrop_path = Some("/backdrops/heat.jpg".to_string());
    heat_details.logo_path = Some("/logos/heat.png".to_string());
    heat_details.tagline = Some("A Los Angeles crime saga".to_string());
    heat_details.release_date = Some("1995-12-15".to_string());
    heat_details.runtime = Some(170);
    heat_details.vote_average = Some(8.25);
    heat_details.content_rating = Some("R".to_string());
    heat_details.status = Some("Released".to_string());
    heat_details.genres = vec![genre(80, "Crime"), genre(18, "Drama")];
    heat_details.primary_poster_iid = Some(id(0xb01));
    heat_details.primary_backdrop_iid = Some(id(0xb02));
    heat_details.cast = vec![
        cast(1, "Al Pacino", "Vincent Hanna", 0),
        cast(2, "Robert De Niro", "Neil McCauley", 1),
    ];
    heat_details.cast[0].original_name = Some("Alfredo Pacino".to_string());
    heat_details.crew = vec![crew(1, "Michael Mann", "Director", "Directing")];
    heat_details.recommendations = vec![related(1_100, "Collateral")];
    heat_details.similar = vec![related(1_200, "Thief")];

    let amelie = MovieID(id(0x102));
    let amelie_details = movie_details(194, "Amélie", Some("   "));

    vec![
        MovieReference {
            id: heat,
            library_id: LibraryId(id(MOVIES)),
            batch_id: Some(MovieBatchId::new(1).expect("batch id")),
            tmdb_id: 949,
            title: "Heat".into(),
            details: heat_details,
            endpoint: "/api/v1/stream/heat".to_string().into(),
            file: file(
                1,
                MediaID::Movie(heat),
                MOVIES,
                "Heat (1995).mkv",
                Some(ParsedMediaInfo::Movie(ParsedMovieInfo {
                    title: "Heat".to_string(),
                    year: Some(1995),
                    resolution: Some("1080p".to_string()),
                    source: Some("BluRay".to_string()),
                    release_group: None,
                })),
            ),
            theme_color: Some("#223344".to_string()),
        },
        MovieReference {
            id: amelie,
            library_id: LibraryId(id(MOVIES)),
            batch_id: Some(MovieBatchId::new(1).expect("batch id")),
            tmdb_id: 194,
            title: "Amélie".into(),
            details: amelie_details,
            endpoint: "/api/v1/stream/amelie".to_string().into(),
            file: file(2, MediaID::Movie(amelie), MOVIES, "Amelie.mkv", None),
            theme_color: None,
        },
    ]
}

fn series_details(tmdb_id: u64, name: &str) -> EnhancedSeriesDetails {
    EnhancedSeriesDetails {
        episode_run_time: Vec::new(),
        original_language: None,
        metadata_coverage: Vec::new(),
        id: tmdb_id,
        name: name.to_string(),
        original_name: None,
        overview: None,
        first_air_date: None,
        last_air_date: None,
        number_of_seasons: None,
        number_of_episodes: None,
        available_seasons: None,
        available_episodes: None,
        vote_average: None,
        vote_count: None,
        popularity: None,
        content_rating: None,
        content_ratings: Vec::new(),
        release_dates: Vec::new(),
        genres: Vec::new(),
        networks: Vec::new(),
        origin_countries: Vec::new(),
        spoken_languages: Vec::new(),
        production_companies: Vec::new(),
        production_countries: Vec::new(),
        homepage: None,
        status: None,
        tagline: None,
        in_production: None,
        poster_path: None,
        backdrop_path: None,
        logo_path: None,
        primary_poster_iid: None,
        primary_backdrop_iid: None,
        images: MediaImages::default(),
        cast: Vec::new(),
        crew: Vec::new(),
        videos: Vec::new(),
        keywords: Vec::new(),
        external_ids: ExternalIds::default(),
        alternative_titles: Vec::new(),
        translations: Vec::new(),
        episode_groups: Vec::new(),
        recommendations: Vec::new(),
        similar: Vec::new(),
    }
}

fn season(
    n: u128,
    series: u128,
    number: u16,
    name: &str,
    episodes: u16,
) -> SeasonReference {
    SeasonReference {
        id: SeasonID(id(n)),
        library_id: LibraryId(id(SHOWS)),
        season_number: number.into(),
        series_id: SeriesID(id(series)),
        tmdb_series_id: 1_438,
        details: SeasonDetails {
            id: 3_000 + n as u64,
            season_number: number,
            name: name.to_string(),
            overview: Some(format!("{name} overview")),
            air_date: Some(format!("{}-06-02", 2001 + number)),
            episode_count: episodes,
            poster_path: Some(format!("/seasons/{number}.jpg")),
            primary_poster_iid: Some(id(0xc00 + n)),
            runtime: Some(58),
            external_ids: ExternalIds::default(),
            images: MediaImages::default(),
            videos: Vec::new(),
            keywords: Vec::new(),
            translations: Vec::new(),
        },
        endpoint: format!("/api/v1/seasons/{n}").into(),
        discovered_at: at(T0 + 180),
        created_at: at(T0 + 180),
        theme_color: None,
    }
}

fn episode(
    n: u128,
    series: u128,
    season: u128,
    season_number: u16,
    number: u16,
    name: &str,
) -> EpisodeReference {
    let episode = EpisodeID(id(n));
    let mut details = EpisodeDetails {
        cast: Vec::new(),
        metadata_coverage: Vec::new(),
        id: 4_000 + n as u64,
        episode_number: number,
        season_number,
        name: name.to_string(),
        overview: Some(format!("{name} overview")),
        air_date: Some(format!("{}-06-{:02}", 2001 + season_number, number)),
        runtime: Some(55 + number as u32),
        still_path: Some(format!("/stills/{n:x}.jpg")),
        primary_still_iid: Some(id(0xd00 + n)),
        vote_average: Some(8.5),
        vote_count: Some(100),
        production_code: None,
        external_ids: ExternalIds::default(),
        images: MediaImages::default(),
        videos: Vec::new(),
        keywords: Vec::new(),
        translations: Vec::new(),
        guest_stars: Vec::new(),
        crew: Vec::new(),
        content_ratings: Vec::new(),
    };
    if n == 0x221 {
        details.production_code = Some("101".to_string());
        details.guest_stars = vec![cast(3, "Guest Star", "Witness", 0)];
        details.crew = vec![crew(2, "Writer One", "Writer", "Writing")];
    }
    let parsed = ParsedMediaInfo::Episode(ParsedEpisodeInfo {
        show_name: "The Wire".to_string(),
        season: season_number,
        episode: number,
        episode_title: Some(name.to_string()),
        year: None,
        resolution: Some("1080p".to_string()),
        source: None,
        release_group: None,
    });
    EpisodeReference {
        id: episode,
        library_id: LibraryId(id(SHOWS)),
        episode_number: number.into(),
        season_number: season_number.into(),
        season_id: SeasonID(id(season)),
        series_id: SeriesID(id(series)),
        tmdb_series_id: 1_438,
        details,
        endpoint: format!("/api/v1/episodes/{n}").into(),
        file: file(
            n,
            MediaID::Episode(episode),
            SHOWS,
            &format!("The Wire S{season_number:02}E{number:02}.mkv"),
            Some(parsed),
        ),
        discovered_at: at(T0 + 240),
        created_at: at(T0 + 240),
    }
}

type Bundle = (Series, Vec<SeasonReference>, Vec<EpisodeReference>);

/// The Wire: two seasons and three episodes, fully described. Shōgun: the
/// series alone, with nothing but its title.
fn series() -> Vec<Bundle> {
    let mut wire_details = series_details(1_438, "The Wire");
    wire_details.original_name = Some("The Wire".to_string());
    wire_details.homepage = Some("https://example.com/the-wire".to_string());
    wire_details.poster_path = Some("/posters/the-wire.jpg".to_string());
    wire_details.tagline = Some("Listen carefully".to_string());
    wire_details.overview =
        Some("Baltimore, told from both sides.".to_string());
    wire_details.first_air_date = Some("2002-06-02".to_string());
    wire_details.last_air_date = Some("2008-03-09".to_string());
    wire_details.number_of_seasons = Some(5);
    wire_details.number_of_episodes = Some(60);
    wire_details.available_seasons = Some(2);
    wire_details.available_episodes = Some(3);
    wire_details.vote_average = Some(8.75);
    wire_details.content_rating = Some("TV-MA".to_string());
    wire_details.status = Some("Ended".to_string());
    wire_details.in_production = Some(false);
    wire_details.genres = vec![genre(80, "Crime"), genre(18, "Drama")];
    wire_details.primary_poster_iid = Some(id(0xb11));
    wire_details.cast = vec![cast(4, "Dominic West", "Jimmy McNulty", 0)];
    wire_details.crew = vec![crew(3, "David Simon", "Creator", "Writing")];
    wire_details.recommendations = vec![related(1_300, "The Corner")];

    let wire = Series {
        id: SeriesID(id(0x201)),
        library_id: LibraryId(id(SHOWS)),
        tmdb_id: 1_438,
        title: "The Wire".into(),
        details: wire_details,
        endpoint: "/api/v1/series/the-wire".to_string().into(),
        discovered_at: at(T0 + 180),
        created_at: at(T0 + 180),
        theme_color: Some("#334455".to_string()),
    };
    let seasons = vec![
        season(0x211, 0x201, 1, "Season 1", 2),
        season(0x212, 0x201, 2, "Season 2", 1),
    ];
    let episodes = vec![
        episode(0x221, 0x201, 0x211, 1, 1, "The Target"),
        episode(0x222, 0x201, 0x211, 1, 2, "The Detail"),
        episode(0x223, 0x201, 0x212, 2, 1, "Ebb Tide"),
    ];

    let shogun = Series {
        id: SeriesID(id(0x202)),
        library_id: LibraryId(id(SHOWS)),
        tmdb_id: 126_308,
        title: "Shōgun".into(),
        details: series_details(126_308, "Shōgun"),
        endpoint: "/api/v1/series/shogun".to_string().into(),
        discovered_at: at(T0 + 180),
        created_at: at(T0 + 180),
        theme_color: None,
    };

    vec![(wire, seasons, episodes), (shogun, Vec::new(), Vec::new())]
}

fn borrowed<'a>(
    bundles: &'a [Bundle],
    versions: &[u64],
) -> Vec<batch_data::SeriesBundle<'a>> {
    bundles
        .iter()
        .zip(versions)
        .map(|((series, seasons, episodes), version)| {
            batch_data::SeriesBundle {
                version: *version,
                series,
                seasons,
                episodes,
            }
        })
        .collect()
}

fn base64(bytes: &[u8]) -> String {
    const ALPHABET: &[u8; 64] =
        b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut text = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let b = [
            chunk[0],
            *chunk.get(1).unwrap_or(&0),
            *chunk.get(2).unwrap_or(&0),
        ];
        let n =
            (u32::from(b[0]) << 16) | (u32::from(b[1]) << 8) | u32::from(b[2]);
        for i in 0..4 {
            if i <= chunk.len() {
                text.push(ALPHABET[(n >> (18 - 6 * i) & 63) as usize] as char);
            } else {
                text.push('=');
            }
        }
    }
    text
}

fn swift_constant(name: &str, doc: &str, bytes: &[u8]) -> String {
    let encoded = base64(bytes);
    let lines = encoded
        .as_bytes()
        .chunks(96)
        .map(|line| {
            format!("        {}", std::str::from_utf8(line).expect("ascii"))
        })
        .collect::<Vec<_>>()
        .join("\n");
    format!(
        "    /// {doc} ({} bytes)\n    static let {name} = golden(\"\"\"\n{lines}\n        \"\"\")\n",
        bytes.len()
    )
}

/// LibraryGoldens.swift as the encoder writes it from the inputs above.
fn swift_source() -> String {
    let libraries = vec![
        library(MOVIES, "Movies", LibraryType::Movies),
        library(SHOWS, "Shows", LibraryType::Series),
    ];
    let movies = movies();
    let series = series();
    let constants = [
        (
            "libraryList",
            "`library::serialize_library_list`: Movies and Shows, as `GET /api/v1/libraries` answers.",
            library::serialize_library_list(&libraries),
        ),
        (
            "movieBatchSync",
            "`batch_sync::serialize_batch_sync_response`: batch 1 stale at version 3, batch 9 deleted.",
            batch_sync::serialize_batch_sync_response(
                &[1],
                &[9],
                &[batch_sync::BatchVersion {
                    batch_id: 1,
                    version: 3,
                }],
            ),
        ),
        (
            "movieBatchFetch",
            "`batch_data::serialize_batch_fetch_response`: batch 1 (version 3) with Heat and Amélie.",
            batch_data::serialize_batch_fetch_response(&[
                batch_data::MovieBatch {
                    batch_id: 1,
                    version: 3,
                    movies: &movies,
                },
            ]),
        ),
        (
            "seriesBundleSync",
            "`batch_sync::serialize_series_bundle_sync_response`: The Wire (version 5) and Shōgun (1) stale, one series deleted.",
            batch_sync::serialize_series_bundle_sync_response(
                &[id(0x201), id(0x202)],
                &[id(0x2ff)],
                &[
                    batch_sync::SeriesBundleVersion {
                        series_id: id(0x201),
                        version: 5,
                    },
                    batch_sync::SeriesBundleVersion {
                        series_id: id(0x202),
                        version: 1,
                    },
                ],
            ),
        ),
        (
            "seriesBundleFetch",
            "`batch_data::serialize_series_bundle_fetch_response`: both bundles, as one chunk.",
            batch_data::serialize_series_bundle_fetch_response(&borrowed(
                &series,
                &[5, 1],
            )),
        ),
        (
            "seriesBundleFetchOne",
            "`batch_data::serialize_series_bundle_fetch_response`: The Wire alone, as a detail page reads it.",
            batch_data::serialize_series_bundle_fetch_response(&borrowed(
                &series[..1],
                &[5],
            )),
        ),
    ];
    let mut swift = String::from(
        "// Generated by crates/ferrex-flatbuffers/src/ios_library_goldens.rs (see README.md beside this file); do not edit.\n\
         \n\
         import Foundation\n\
         \n\
         /// Library answers as the server's FlatBuffers encoder (crates/ferrex-flatbuffers)\n\
         /// writes them for the handlers, from the fixed inputs in ios_library_goldens.rs.\n\
         enum LibraryGoldens {\n",
    );
    for (name, doc, bytes) in &constants {
        swift.push_str(&swift_constant(name, doc, bytes));
        swift.push('\n');
    }
    swift.push_str(
        "    private static func golden(_ base64: String) -> Data {\n        \
         guard let data = Data(base64Encoded: base64, options: .ignoreUnknownCharacters) else {\n            \
         preconditionFailure(\"A golden is not base64\")\n        \
         }\n        \
         return data\n    \
         }\n}\n",
    );
    swift
}

/// The committed file, relative to the repository root.
const GOLDENS: &str =
    "mobile/ios/AppTests/Data/LibraryGoldens/LibraryGoldens.swift";

/// The committed file the iOS client's tests read.
const COMMITTED: &str = include_str!(
    "../../../mobile/ios/AppTests/Data/LibraryGoldens/LibraryGoldens.swift"
);

/// Rewrites the committed file from the encoder, run from the repository
/// root.
const REGENERATE: &str = "cargo test --locked -p ferrex-flatbuffers --lib -- \
     --ignored --exact --nocapture ios_library_goldens::print_ios_library_goldens \
     | sed -n '/^BEGIN LibraryGoldens.swift/,/^END LibraryGoldens.swift/{//!p}' \
     > mobile/ios/AppTests/Data/LibraryGoldens/LibraryGoldens.swift";

#[test]
fn ios_library_goldens_match_the_encoder() {
    let fresh = swift_source();
    if fresh == COMMITTED {
        return;
    }
    let line = fresh
        .lines()
        .zip(COMMITTED.lines())
        .position(|(written, read)| written != read)
        .unwrap_or_else(|| {
            fresh.lines().count().min(COMMITTED.lines().count())
        })
        + 1;
    panic!(
        "{GOLDENS} is not what the encoder writes from the inputs in \
         crates/ferrex-flatbuffers/src/ios_library_goldens.rs (first \
         difference at line {line}). When the encoder change is intended, \
         regenerate the file from the repository root with\n\n    \
         {REGENERATE}\n\nand check the iOS client suite with it \
         (mobile/ios/scripts/build.py client-test --device-build). Where \
         cargo runs only through ferrex-dev check, \
         mobile/ios/AppTests/Data/LibraryGoldens/README.md gives the steps."
    );
}

#[test]
#[ignore = "prints LibraryGoldens.swift for REGENERATE"]
fn print_ios_library_goldens() {
    // On one test thread the harness has already printed "test ... " on
    // this line; the marker has to start a line of its own.
    println!();
    println!("BEGIN LibraryGoldens.swift");
    print!("{}", swift_source());
    println!("END LibraryGoldens.swift");
}
