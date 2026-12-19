//! Denial, malformed continuations and edition-specific resume boundaries.
use super::*;
use serde_json::{Value, json};
use uuid::Uuid;

fn uid(n: u128) -> String {
    Uuid::from_u128(n).to_string()
}

fn grant() -> FeatureGrant {
    FeatureGrant {
        account_id: uid(1),
        server_id: uid(2),
        policy_revision: 5,
        corpus_revision: 7,
        permitted_libraries: vec![uid(3)],
    }
}
fn answer(value: Value) -> Vec<u8> {
    serde_json::to_vec(&json!({"status":"success","data":{
        "version":"1","scope":{"account_id":uid(1),"server_id":uid(2),"policy_revision":5,"corpus_revision":7},"value":value
    }})).unwrap()
}
fn directory(family: &str) -> Vec<u8> {
    answer(json!({"access":{
        "account_id":uid(1),"server_id":uid(2),"policy_revision":5,"corpus_revision":7,
        "permitted_library_ids":[uid(3)],"verified_at":"2026-01-01T00:00:00Z","expires_at":"2026-01-02T00:00:00Z"},
        "libraries":[{"id":uid(3),"name":"Collection","private":false,"enabled":true,"family":family}]
    }))
}
fn session(family: &str) -> CatalogSession {
    let directory_call = CatalogCall::directory(&grant()).unwrap();
    let reply = directory_call
        .decode(&grant(), 1, 200, None, &directory(family))
        .unwrap();
    let CatalogData::Directory(session) = reply.data else {
        panic!()
    };
    session
}
fn target() -> Value {
    json!({"library":uid(3),"item":uid(4)})
}
fn title(kind: &str) -> Value {
    json!({"target":target(),"kind":kind,"title":"First","revision":20,"available":true})
}

#[test]
fn revoked_scope_wrong_subject_unknown_kind_and_stale_continuation() {
    let current = grant();
    let call = CatalogCall::directory(&current).unwrap();
    let mut changed = current.clone();
    changed.permitted_libraries.clear();
    assert_eq!(call.request(&changed).unwrap_err(), Refusal::Stale);
    assert!(matches!(
        call.decode(&changed, 1, 200, None, &directory("books")),
        Err(Failure::Conflict { .. })
    ));
    assert!(matches!(
        call.decode(&current, 1, 426, None, b""),
        Err(Failure::Rejected { status: 426, .. })
    ));
    changed = current.clone();
    changed.account_id = uid(10);
    assert!(
        call.decode(&changed, 1, 200, None, &directory("books"))
            .is_err()
    );
    assert!(
        call.decode(&current, 1, 200, None, &directory("personal_videos"))
            .is_err()
    );
    let session = session("books");
    assert_eq!(session.page(&uid(9), 1).unwrap_err(), Refusal::Stale);
    assert_eq!(
        session.page(&uid(3), PAGE_LIMIT + 1).unwrap_err(),
        Refusal::Invalid
    );
    let read = session.page(&uid(3), 2).unwrap();
    let mut value = json!({"library":uid(3),"revision":7,"entries":[title("book.future")],
        "next":{"library":uid(3),"revision":7,"after":uid(4)}});
    let page = read
        .decode(&current, 1, 200, None, &answer(value.clone()))
        .unwrap();
    let CatalogData::Page(items) = page.data else {
        panic!()
    };
    assert!(!items.titles[0].available);
    assert_eq!(
        session
            .open(&items.titles[0], CatalogOptions::default())
            .unwrap_err(),
        Refusal::Unsupported
    );
    let more = page.next.unwrap();
    assert!(more.request(&changed).is_err());
    assert!(
        more.decode(&current, 1, 200, None, &answer(value.clone()))
            .is_err()
    );
    value["entries"][0]["kind"] = json!("music.recording");
    assert!(
        read.decode(&current, 1, 200, None, &answer(value.clone()))
            .is_err()
    );
    value["entries"][0] = title("book.volume");
    value["entries"][0]["target"]["library"] = json!(uid(9));
    assert!(
        read.decode(&current, 1, 200, None, &answer(value.clone()))
            .is_err()
    );
    value["entries"][0] = title("book.volume");
    value["next"]["revision"] = json!(9);
    assert!(read.decode(&current, 1, 200, None, &answer(value)).is_err());
}

fn manifest(kind: &str, content: &str, presentation: &str) -> Value {
    json!({"manifest":{"target":target(),"kind":kind,"content":content,"edition":uid(5),
        "rendition":uid(6),"revision":4,"parts":[{"id":uid(7),"asset":uid(8),"asset_revision":1,
        "extent":{"kind":"whole"},"duration_ms":null}]},"presentation":presentation,"delivery":"catalog_resource",
        "lease":{"id":uid(9),"expires_at":"2027-03-04T12:00:00Z"}})
}

fn review(family: &str, kind: &str, mode: Presentation) -> CatalogCall {
    let title = CatalogTitle::from(
        serde_json::from_value::<Summary>(title(kind)).unwrap(),
    );
    session(family)
        .open(
            &title,
            CatalogOptions {
                outputs: Outputs {
                    pages: true,
                    text: true,
                    audio: true,
                    video: true,
                    visualization: true,
                    image: false,
                },
                presentation: mode,
                edition: Some(uid(5)),
                rendition: Some(uid(6)),
            },
        )
        .unwrap()
}
fn opened(call: &CatalogCall, value: Value) -> OpenedCatalogItem {
    let reply = call.decode(&grant(), 1, 200, None, &answer(value)).unwrap();
    let CatalogData::Opened(plan) = reply.data else {
        panic!()
    };
    plan
}

#[test]
fn documents_preserve_locator_units_and_scope_receipts() {
    for (family, kind, content, location) in [
        (
            "books",
            "book.volume",
            "text",
            CatalogLocation::Text {
                part: uid(7),
                fragment: Some("chapter-2".into()),
                progression_ppm: 45_010,
            },
        ),
        (
            "comics",
            "comic.volume",
            "pages",
            CatalogLocation::Page {
                part: uid(7),
                page: 12,
                within_page_ppm: 10_000,
            },
        ),
    ] {
        let call = review(family, kind, Presentation::Read);
        let mut value = manifest(kind, content, "read");
        let plan = opened(&call, value.clone());
        assert!(plan.timeline(&grant(), &uid(7)).is_err());
        assert!(
            plan.position(
                &uid(11),
                0,
                CatalogLocation::Time {
                    part: uid(7),
                    offset_ms: 1
                }
            )
            .is_err()
        );
        let save = plan.position(&uid(11), 0, location.clone()).unwrap();
        let req = save.request(&grant()).unwrap();
        assert!(!req.read_only);
        let body: Value =
            serde_json::from_slice(req.body.as_ref().unwrap()).unwrap();
        assert_eq!(body["expected"]["account_id"], uid(1));
        let wrong = answer(json!({"operation_id":uid(12),"revision":1}));
        assert!(save.decode(&grant(), 1, 200, None, &wrong).is_err());
        value["position"] =
            json!({"revision":1,"bookmark":body["command"]["bookmark"]});
        assert_eq!(
            opened(&call, value.clone())
                .summary(&grant())
                .unwrap()
                .resume,
            Some(location)
        );
        value["manifest"]["revision"] = json!(5);
        let summary = opened(&call, value).summary(&grant()).unwrap();
        assert!(summary.resume.is_none());
        assert_eq!(summary.position_revision, 1);
    }
}

#[test]
fn video_recording_visualization_and_audio_use_the_same_segment_clock() {
    for (mode, wire) in [
        (Presentation::Audio, "audio"),
        (Presentation::Video, "video"),
        (Presentation::Visualize, "visualize"),
    ] {
        let call = review("music", "music.recording", mode);
        let mut value = manifest("music.recording", "audio_video", wire);
        value["manifest"]["parts"][0]["extent"] =
            json!({"kind":"segment","start_ms":15_000,"end_ms":19_000});
        value["position"] = json!({"revision":2,"bookmark":{"target":target(),"edition":uid(5),"manifest_revision":4,
            "location":{"kind":"time","part":uid(7),"offset_ms":375}}});
        let plan = opened(&call, value.clone());
        let clock = plan.timeline(&grant(), &uid(7)).unwrap();
        assert_eq!(clock.resume_source_ms, Some(15_375));
        assert!(clock.audio);
        assert_eq!(clock.video_surface, mode == Presentation::Video);
        assert_eq!(clock.visualize, mode == Presentation::Visualize);
        assert!(plan.time_location(&grant(), &uid(7), 14_999).is_err());
        assert!(plan.time_location(&grant(), &uid(7), 19_000).is_err());
        assert_eq!(
            plan.time_location(&grant(), &uid(7), 15_375).unwrap(),
            plan.summary(&grant()).unwrap().resume.unwrap()
        );
        let resource = plan.resource(&grant(), &uid(7), 0).unwrap();
        assert!(!resource.path.contains(&resource.lease_value));
        assert_eq!(
            plan.resource(&grant(), &uid(7), resource.expires_ms)
                .unwrap_err(),
            Refusal::Stale
        );
        let mut revoked = grant();
        revoked.policy_revision += 1;
        assert!(plan.resource(&revoked, &uid(7), 0).is_err());
        value["manifest"]["parts"][0]["extent"] =
            json!({"kind":"shared","ordinal":2});
        let ambiguous = opened(&call, value.clone());
        assert!(ambiguous.time_location(&grant(), &uid(7), 17_000).is_err());
        assert!(ambiguous.summary(&grant()).unwrap().resume.is_none());
        value["manifest"]["edition"] = json!(uid(91));
        assert!(call.decode(&grant(), 0, 200, None, &answer(value)).is_err());
    }
}

#[test]
fn invalidations_cannot_skip_a_removal_or_cross_an_audience() {
    let changes = session("music").changes(&uid(3), 11).unwrap();
    let mut value = json!({"library":uid(3),"head":22,"through":18,"reset":false,
        "entries":[{"target":target(),"revision":18,"removed":true}]});
    let reply = changes
        .decode(&grant(), 1, 200, None, &answer(value.clone()))
        .unwrap();
    let next = reply.next.unwrap().request(&grant()).unwrap();
    assert_eq!(
        serde_json::from_slice::<Value>(&next.body.unwrap()).unwrap()["after"],
        18
    );
    value["through"] = json!(19);
    assert!(
        changes
            .decode(&grant(), 1, 200, None, &answer(value.clone()))
            .is_err()
    );
    value["through"] = json!(18);
    value["entries"][0]["target"]["library"] = json!(uid(1));
    assert!(
        changes
            .decode(&grant(), 1, 200, None, &answer(value))
            .is_err()
    );
}
