//! The exact normalized order of the single-library index. A syntactically
//! valid preview for a different order must not become a write.
use super::{
    STATUS,
    catalog_index::{library_answer, library_request},
    editing::{authoring, bytes, capabilities, header, snapshot},
    id, media_ids,
    references::grant,
};
use crate::{
    catalog_index::CatalogIndex,
    collections::{
        authoring::CollectionAuthoring, browse::CollectionBrowseCapture,
    },
    wire_contract::{Fixture, Root},
};
use ferrex_api_types::{
    api::types::collection_authoring::*, canonical::canonical_hash,
};

pub(super) fn root() -> Root {
    Root {
        name: "collection_preview",
        what: "POST /api/v1/collections/browse-preview, BrowseCollectionPreview for the ordered movies of library …a1",
        fixtures: || vec![Fixture::success("movies", preview())],
        decode: |status, retry_after, body| {
            let base =
                capture().confirmed(&authoring(), status, retry_after, body)?;
            let command = base
                .prepare(&grant(), &id(0x777).to_string(), "Weekend", None)
                .unwrap();
            Ok(format!(
                "{} films\n{}\n",
                base.count(),
                String::from_utf8(command.body).unwrap()
            ))
        },
        enums: || vec![("$.data.sample[]", media_ids())],
        refused: &[
            ("$.data.sample[]", "Series"),
            ("$.data.sample[]", "Season"),
            ("$.data.sample[]", "Episode"),
        ],
        checked: &[
            STATUS,
            (
                "$.data.observation.query_hash",
                "canonical hash of the normalized query",
            ),
            (
                "$.data.observation.ordered_membership_hash",
                "hash of the complete library order",
            ),
        ],
        opaque: &[(
            "$.data.normalized_query",
            "The request type rejects unknown fields at any depth. Query, authority and evidence are compared to the catalog answer.",
        )],
        maps: &[],
        sets: &[],
    }
}
fn capture() -> CollectionBrowseCapture {
    CatalogIndex::decode_answer(
        &library_request(),
        200,
        None,
        &bytes(library_answer()),
    )
    .unwrap()
    .collection_capture()
    .unwrap()
}
fn preview() -> BrowseCollectionPreview {
    let index = library_answer();
    BrowseCollectionPreview {
        schema_version: 1,
        normalized_query: index.normalized_query.unwrap(),
        observation: index.observation.unwrap(),
        complete: true,
        sample: index.items.iter().map(|item| item.media_id).collect(),
        warnings: vec![],
    }
}
#[test]
fn only_a_bound_catalog_answer_and_complete_supported_preview_can_be_saved() {
    assert!(
        CatalogIndex::decode(200, None, &bytes(library_answer()))
            .unwrap()
            .collection_capture()
            .is_none()
    );
    let capture = capture();
    let request = capture.preview(&authoring()).unwrap();
    let input: PreviewBrowseCollectionRequest =
        serde_json::from_slice(&request.body.unwrap()).unwrap();
    let BrowseCollectionInput::LibraryControls {
        library_id,
        filters,
    } = input.input
    else {
        panic!("wrong input")
    };
    assert_eq!(library_id.0, id(0xa1));
    let read: serde_json::Value =
        serde_json::from_slice(&library_request().body()).unwrap();
    assert_eq!(serde_json::to_value(filters).unwrap(), read["filters"]);
    let mut caps = capabilities();
    caps.max_query_members = 1;
    assert!(
        capture
            .preview(
                &CollectionAuthoring::decode(grant(), 200, None, &bytes(caps))
                    .unwrap()
            )
            .is_err()
    );
    let mut stale = grant();
    stale.permitted_libraries.remove(0);
    assert!(
        capture
            .preview(
                &CollectionAuthoring::decode(
                    stale,
                    200,
                    None,
                    &bytes(capabilities())
                )
                .unwrap()
            )
            .is_err()
    );
    let mut other = grant();
    other.account_id = id(0xccc).to_string();
    assert!(
        capture
            .preview(
                &CollectionAuthoring::decode(
                    other,
                    200,
                    None,
                    &bytes(capabilities())
                )
                .unwrap()
            )
            .is_err()
    );
    let invalid: &[fn(&mut BrowseCollectionPreview)] = &[
        |p| p.complete = false,
        |p| p.sample.reverse(),
        |p| p.sample.clear(),
        |p| p.observation.authority.policy_revision += 1,
        |p| p.observation.member_count += 1,
        |p| p.observation.ordered_membership_hash.clear(),
        |p| p.observation.query_hash = "v1:bad".into(),
        |p| {
            p.normalized_query.filters.library_ids = vec![id(0xa2)];
            p.observation.query_hash =
                canonical_hash(&p.normalized_query).unwrap();
        },
    ];
    for alter in invalid {
        let mut p = preview();
        alter(&mut p);
        assert!(
            capture
                .confirmed(&authoring(), 200, None, &bytes(p))
                .is_err()
        );
    }
}
#[test]
fn revision_and_original_query_base_are_required_for_replacement() {
    let confirmed = capture()
        .confirmed(&authoring(), 200, None, &bytes(preview()))
        .unwrap();
    let mut h = header();
    let mut state = snapshot();
    let manual = authoring().snapshot(&h, 200, None, &bytes(&state)).unwrap();
    let op = id(0x777).to_string();
    assert!(
        confirmed
            .prepare(&grant(), &op, "Rename", Some(&manual))
            .is_err()
    );
    let query = preview().normalized_query;
    state.state.definition = CollectionAuthoringDefinition::BrowseQuery {
        query_hash: canonical_hash(&query).unwrap(),
        query,
    };
    h.manual = false;
    let base = authoring().snapshot(&h, 200, None, &bytes(&state)).unwrap();
    let command = confirmed
        .prepare(&grant(), &op, "  Updated ", Some(&base))
        .unwrap();
    let wire: UpdateBrowseCollectionRequest =
        serde_json::from_slice(&command.body).unwrap();
    assert_eq!(wire.expected_revision, 19);
    assert_eq!(wire.expected_observation, preview().observation);
    assert_eq!(wire.title, "Updated");
    assert_eq!(command.collection, Some(h.id));
    assert_eq!(command.plan(&grant().server_id).unwrap().method, "PUT");
    let mut stale = grant();
    stale.corpus_revision += 1;
    assert!(confirmed.prepare(&stale, &op, "Save", None).is_err());
}
