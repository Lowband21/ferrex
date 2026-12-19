//! Server-rendered, order-sensitive media resolution for both clients.
use super::{STATUS, id, media_ids};
use crate::{
    feature::FeatureGrant,
    references::{ContentId, ReferenceRequest},
    wire_contract::{Fixture, Root},
};
use ferrex_api_types::{
    api::types::media_references::*,
    types::{
        EpisodeID, EpisodeReference, LibraryId, Media, MediaFile, MediaID,
        MovieID, SeasonID, SeasonReference, SeriesID, chrono::DateTime,
    },
};

pub(super) fn root() -> Root {
    Root {
        name: "media_references",
        what: "POST /api/v1/media/references:resolve, ResolveMediaReferencesResponse",
        fixtures: || vec![Fixture::success("visible_and_missing", answer())],
        decode: |status, retry_after, body| {
            Ok(format!(
                "{:#?}\n",
                request().decode(status, retry_after, body)?
            ))
        },
        enums: || vec![("$.data.items[].media_id", media_ids())],
        refused: &[],
        checked: &[STATUS],
        opaque: &[(
            "$.data.items[].reference",
            "Full Media metadata stays in Rust. Identity and parent checks have separate mismatch tests.",
        )],
        sets: &[],
        maps: &[],
    }
}

pub(super) fn grant() -> FeatureGrant {
    FeatureGrant {
        account_id: id(0xacc).to_string(),
        server_id: id(0x5e).to_string(),
        policy_revision: 7,
        corpus_revision: 11,
        permitted_libraries: vec![id(0xa1).to_string(), id(0xa2).to_string()],
    }
}

fn keys() -> [MediaID; 4] {
    [
        MediaID::Movie(MovieID(id(0x101))),
        MediaID::Series(SeriesID(id(0x202))),
        MediaID::Season(SeasonID(id(0x301))),
        MediaID::Episode(EpisodeID(id(0x401))),
    ]
}

fn request() -> ReferenceRequest {
    ReferenceRequest::new(
        grant(),
        &id(0xbeef).to_string(),
        &keys().map(ContentId::from),
    )
    .unwrap()
}

pub(super) fn episode() -> Media {
    let library_id = LibraryId(id(0xa2));
    let now = DateTime::from_timestamp(1_700_000_000, 0).unwrap();
    Media::Episode(Box::new(EpisodeReference {
        id: EpisodeID(id(0x401)),
        library_id,
        episode_number: 1.into(),
        season_id: SeasonID(id(0x301)),
        season_number: 1.into(),
        series_id: SeriesID(id(0x201)),
        tmdb_series_id: 400,
        details: Default::default(),
        endpoint: "/episodes/1".to_owned().into(),
        file: MediaFile {
            id: id(0xf1),
            media_id: MediaID::Episode(EpisodeID(id(0x401))),
            path: "sample.mkv".into(),
            filename: "sample.mkv".into(),
            size: 8192,
            discovered_at: now,
            created_at: now,
            media_file_metadata: None,
            library_id,
        },
        discovered_at: now,
        created_at: now,
    }))
}

fn answer() -> ResolveMediaReferencesResponse {
    let now = DateTime::from_timestamp(1_700_000_000, 0).unwrap();
    let library_id = LibraryId(id(0xa2));
    let season = Media::Season(Box::new(SeasonReference {
        id: SeasonID(id(0x301)),
        library_id,
        season_number: 1.into(),
        series_id: SeriesID(id(0x201)),
        tmdb_series_id: 400,
        details: Default::default(),
        endpoint: "/seasons/1".to_owned().into(),
        discovered_at: now,
        created_at: now,
        theme_color: None,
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
        items: keys()
            .into_iter()
            .zip([None, None, Some(season), Some(episode())])
            .map(|(media_id, reference)| ResolvedMediaReference {
                media_id,
                library_id: reference.as_ref().map(|_| library_id),
                reference,
            })
            .collect(),
    }
}

#[test]
fn missing_only_when_the_exact_authority_and_complete_batch_match() {
    use crate::ResponseError;
    use ferrex_api_types::api::types::ApiResponse;
    let request = request();
    let decode = |reply| {
        let bytes = serde_json::to_vec(&ApiResponse::success(reply)).unwrap();
        request.decode(200, None, &bytes)
    };
    let result = decode(answer()).unwrap();
    assert!(result[0].route.is_none());
    assert_eq!(
        result[3].route.as_ref().unwrap().season_id,
        Some(id(0x301).to_string())
    );
    let edits: &[fn(&mut ResolveMediaReferencesResponse)] = &[
        |a| a.authority.account_id = id(7),
        |a| a.authority.server_id = id(7),
        |a| a.authority.policy_revision += 1,
        |a| a.authority.corpus_revision += 1,
        |a| a.request_id = id(7),
        |a| a.items.swap(0, 1),
        |a| a.items.truncate(3),
        |a| a.items[1].library_id = Some(LibraryId(id(0xa2))),
        |a| a.items[2].reference = Some(episode()),
        |a| a.items[3].library_id = Some(LibraryId(id(0xa1))),
        |a| {
            if let Some(Media::Episode(e)) = &mut a.items[3].reference {
                e.file.library_id = LibraryId(id(0xa1));
            }
        },
        |a| {
            if let Some(Media::Episode(e)) = &mut a.items[3].reference {
                e.file.media_id = MediaID::Episode(EpisodeID(id(0x402)));
            }
        },
        |a| {
            if let Some(Media::Episode(e)) = &mut a.items[3].reference {
                e.series_id = SeriesID(uuid::Uuid::nil());
            }
        },
    ];
    for edit in edits {
        let mut reply = answer();
        edit(&mut reply);
        assert_eq!(decode(reply), Err(ResponseError::Malformed));
    }
    let mut reply = answer();
    let hidden = LibraryId(id(0xaa));
    reply.items[2].library_id = Some(hidden);
    if let Some(Media::Season(s)) = &mut reply.items[2].reference {
        s.library_id = hidden;
    }
    assert_eq!(decode(reply), Err(ResponseError::Forbidden));
    assert!(matches!(
        request.decode(404, None, b""),
        Err(ResponseError::NotFound { .. })
    ));
}

#[test]
fn programme_display_keeps_only_authorized_items_and_their_own_image_categories()
 {
    use ferrex_api_types::api::types::ApiResponse;
    let mut batch = answer();
    let Some(Media::Episode(episode)) = &mut batch.items[3].reference else {
        unreachable!()
    };
    episode.details.primary_still_iid = Some(id(0x500));
    let decode = |answer| {
        request().decode_programmes(
            200,
            None,
            &serde_json::to_vec(&ApiResponse::success(answer)).unwrap(),
        )
    };
    let cards = decode(batch.clone()).unwrap();
    assert_eq!(cards.len(), 1);
    let card = &cards[0];
    assert_eq!(card.route.series_id, Some(id(0x201).to_string()));
    assert_eq!(card.tmdb_series_id, Some(400));
    assert_eq!(
        (card.season_number, card.episode_number),
        (Some(1), Some(1))
    );
    assert_eq!(card.still, Some(id(0x500).to_string()));
    assert!(card.poster.is_none() && card.backdrop.is_none());
    batch.authority.policy_revision += 1;
    assert_eq!(decode(batch), Err(crate::ResponseError::Malformed));
}

#[test]
fn request_is_authorized_bounded_and_unique() {
    let encoded = request().request().unwrap();
    assert!(encoded.read_only);
    assert_eq!(encoded.path, "/api/v1/media/references:resolve");
    let body: ResolveMediaReferencesRequest =
        serde_json::from_slice(&encoded.body.unwrap()).unwrap();
    assert_eq!(body.expected.unwrap(), answer().authority);
    assert_eq!(body.media_ids, keys());
    let mut batch: Vec<_> = (1..=50)
        .map(|n| ContentId::from(MediaID::Movie(MovieID(id(n)))))
        .collect();
    let build = |items: &[ContentId]| {
        ReferenceRequest::new(grant(), &id(1).to_string(), items)
    };
    assert!(build(&batch).is_ok());
    for (policy, corpus) in [(0, 1), (1, 0), (-1, 1), (1, -1)] {
        let invalid = FeatureGrant {
            policy_revision: policy,
            corpus_revision: corpus,
            ..grant()
        };
        assert!(
            ReferenceRequest::new(invalid, &id(1).to_string(), &batch).is_err()
        );
    }
    assert!(build(&[]).is_err());
    batch.push(ContentId::from(MediaID::Movie(MovieID(id(51)))));
    assert!(build(&batch).is_err());
    batch[1] = batch[0].clone();
    assert!(build(&batch[..2]).is_err());
}
