//! A cold detail uses the same single-item POST as every other resolver.
use super::{STATUS, id, media_ids, references::grant};
use crate::{
    references::{ContentId, ReferenceRequest},
    wire_contract::{Fixture, Root},
};
use ferrex_api_types::{
    api::types::media_references::*,
    types::{
        EnhancedMovieDetails, LibraryId, Media, MediaFile, MediaID, MovieID,
        MovieReference, chrono::DateTime,
    },
};

pub(super) fn root() -> Root {
    Root {
        name: "movie_reference",
        what: "POST /api/v1/media/references:resolve, single authorized movie and file",
        fixtures: || vec![Fixture::success("detail", answer())],
        decode: |s, r, b| {
            Ok(format!("{:#?}\n", request().decode_movie(s, r, b)?))
        },
        enums: || vec![("$.data.items[].media_id", media_ids())],
        refused: &[
            ("$.data.items[].media_id", "Series"),
            ("$.data.items[].media_id", "Season"),
            ("$.data.items[].media_id", "Episode"),
        ],
        checked: &[STATUS],
        opaque: &[(
            "$.data.items[].reference",
            "The complete provider payload stays private. The bounded movie projection and ownership tests guard the selected fields.",
        )],
        sets: &[],
        maps: &[],
    }
}

fn request() -> ReferenceRequest {
    ReferenceRequest::new(
        grant(),
        &id(0xbeef).to_string(),
        &[ContentId::from(MediaID::Movie(MovieID(id(0x110))))],
    )
    .unwrap()
}

fn answer() -> ResolveMediaReferencesResponse {
    let now = DateTime::from_timestamp(1_700_000_000, 0).unwrap();
    let library_id = LibraryId(id(0xa1));
    let media_id = MediaID::Movie(MovieID(id(0x110)));
    let reference = Media::Movie(Box::new(MovieReference {
        id: MovieID(id(0x110)),
        library_id,
        batch_id: None,
        tmdb_id: 700,
        title: "Harbour".into(),
        details: EnhancedMovieDetails {
            title: "Harbour".into(),
            runtime: Some(101),
            overview: Some("  A summer on the coast. ".into()),
            primary_poster_iid: Some(id(0x910)),
            vote_average: Some(7.5),
            id: 700,
            original_language: Some("en".into()),
            metadata_coverage: vec![],
            original_title: None,
            release_date: Some("2023-01-02".into()),
            vote_count: None,
            popularity: None,
            content_rating: None,
            content_ratings: vec![],
            release_dates: vec![],
            genres: vec![ferrex_api_types::types::GenreInfo {
                id: 18,
                name: "Drama".into(),
            }],
            spoken_languages: vec![],
            production_companies: vec![],
            production_countries: vec![],
            homepage: None,
            status: None,
            tagline: None,
            budget: None,
            revenue: None,
            poster_path: None,
            backdrop_path: None,
            logo_path: None,
            primary_backdrop_iid: None,
            images: Default::default(),
            cast: vec![],
            crew: vec![],
            videos: vec![],
            keywords: vec![],
            external_ids: Default::default(),
            alternative_titles: vec![],
            translations: vec![],
            collection: None,
            recommendations: vec![],
            similar: vec![],
        },
        endpoint: "/movies/1".to_owned().into(),
        theme_color: None,
        file: MediaFile {
            id: id(0xf2),
            media_id,
            path: "/private/harbour.mkv".into(),
            filename: "harbour.mkv".into(),
            size: 5000,
            discovered_at: now,
            created_at: now,
            media_file_metadata: None,
            library_id,
        },
    }));
    ResolveMediaReferencesResponse {
        schema_version: 1,
        request_id: id(0xbeef),
        authority: MediaReferenceAuthority {
            account_id: id(0xacc),
            server_id: id(0x5e),
            policy_revision: 7,
            corpus_revision: 11,
        },
        items: vec![ResolvedMediaReference {
            media_id,
            library_id: Some(library_id),
            reference: Some(reference),
        }],
    }
}

#[test]
fn a_playable_file_must_belong_to_this_movie_and_library() {
    use ferrex_api_types::api::types::ApiResponse;
    let read = |reply| {
        request().decode_movie(
            200,
            None,
            &serde_json::to_vec(&ApiResponse::success(reply)).unwrap(),
        )
    };
    let movie = read(answer()).unwrap().unwrap();
    assert_eq!(movie.overview.as_deref(), Some("A summer on the coast."));
    assert!(!format!("{movie:?}").contains("/private/"));
    let edits: &[fn(&mut MediaFile)] = &[
        |file| file.media_id = MediaID::Movie(MovieID(id(1))),
        |file| file.library_id = LibraryId(id(0xa2)),
        |file| file.id = uuid::Uuid::nil(),
    ];
    for edit in edits {
        let mut reply = answer();
        let Some(Media::Movie(movie)) = &mut reply.items[0].reference else {
            unreachable!()
        };
        edit(&mut movie.file);
        assert_eq!(read(reply), Err(crate::ResponseError::Malformed));
    }
    let mut missing = answer();
    missing.items[0].reference = None;
    missing.items[0].library_id = None;
    assert_eq!(read(missing), Ok(None));
}

#[test]
fn movie_browse_omits_explicit_absence_but_refuses_a_file_for_two_movies() {
    use ferrex_api_types::api::types::ApiResponse;
    let mut reply = answer();
    let first = reply.items[0].media_id;
    let second = MediaID::Movie(MovieID(id(0x111)));
    let request = ReferenceRequest::new(
        grant(),
        &id(0xbeef).to_string(),
        &[first.into(), second.into()],
    )
    .unwrap();
    let decode = |v| {
        request.decode_movies(
            200,
            None,
            &serde_json::to_vec(&ApiResponse::success(v)).unwrap(),
        )
    };
    assert!(decode(reply.clone()).is_err());
    reply.items.push(ResolvedMediaReference {
        media_id: second,
        library_id: None,
        reference: None,
    });
    assert_eq!(decode(reply.clone()).unwrap().len(), 1);
    let mut row = reply.items[0].clone();
    row.media_id = second;
    let Some(Media::Movie(movie)) = &mut row.reference else {
        unreachable!()
    };
    movie.id = MovieID(id(0x111));
    movie.file.media_id = second;
    reply.items[1] = row;
    assert!(decode(reply.clone()).is_err());
    let Some(Media::Movie(movie)) = &mut reply.items[1].reference else {
        unreachable!()
    };
    movie.file.id = id(0xf3);
    let movies = decode(reply).unwrap();
    assert_eq!(movies.len(), 2);
    assert_eq!(movies[1].route.item, ContentId::from(second));
}
