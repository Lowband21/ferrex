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

#[test]
fn generic_playback_cannot_reinterpret_a_film_or_cross_the_end_of_a_part() {
    let film = review("movies", "film.movie", Presentation::Video);
    let mut value = manifest("film.movie", "audio_video", "video");
    assert!(
        film.decode(&grant(), 1, 200, None, &answer(value.clone()))
            .is_err()
    );
    value["delivery"] = json!("film_ticket");
    value["lease"] = Value::Null;
    let plan = opened(&film, value);
    assert!(plan.summary(&grant()).unwrap().film_ticket);
    assert_eq!(plan.playback(&grant()).unwrap_err(), Refusal::Unsupported);
    let audio = review("music", "music.recording", Presentation::Audio);
    let mut value = manifest("music.recording", "audio", "audio");
    value["manifest"]["parts"][0]["duration_ms"] = json!(25000);
    let plan = opened(&audio, value.clone());
    let playback = plan.playback(&grant()).unwrap();
    assert!(!playback.video);
    assert_eq!(playback.duration_ms, Some(25_000));
    assert!(plan.save_time(&grant(), &uid(30), 0, 25_000).is_err());
    let call = plan.save_time(&grant(), &uid(30), 0, 15_000).unwrap();
    let body: Value =
        serde_json::from_slice(&call.request(&grant()).unwrap().body.unwrap())
            .unwrap();
    value["position"] =
        json!({"revision":1,"bookmark":body["command"]["bookmark"]});
    assert_eq!(
        opened(&audio, value.clone())
            .playback(&grant())
            .unwrap()
            .resume_ms,
        Some(15_000)
    );
    value["manifest"]["parts"][0]["extent"] =
        json!({"kind":"segment","start_ms":340,"end_ms":1150});
    assert!(opened(&audio, value).playback(&grant()).is_err());
}

#[test]
fn only_a_complete_bounded_range_can_be_passed_to_a_decoder() {
    assert_eq!(
        catalog_range(0, 0, 206, VERSION, "bytes 0-0/500", "video/mp4", 1),
        Ok(500)
    );
    for (status, range, bytes) in [
        (200, "bytes 0-0/500", 1),
        (206, "bytes 0-0/0", 1),
        (206, "bytes 1-1/500", 1),
        (206, "bytes 0-0/500", 2),
    ] {
        assert!(
            catalog_range(0, 0, status, VERSION, range, "video/mp4", bytes)
                .is_err()
        );
    }
}

#[test]
fn management_is_optional_scoped_and_only_reads_may_be_replayed() {
    let grant = grant();
    let old = session("music");
    assert_eq!(old.controls(&grant).unwrap_err(), Refusal::Unsupported);
    assert!(old.folders("").is_err());
    let call = CatalogCall::directory(&grant).unwrap();
    let mut body: Value =
        serde_json::from_slice(&directory("personal_videos")).unwrap();
    let v = &mut body["data"]["value"];
    v["libraries"][0]["private"] = json!(true);
    v["controls"] = json!({"create":true,"scan":true,"owned":[uid(3)]});
    let decode = |body: &Value| {
        call.decode(&grant, 1, 200, None, &serde_json::to_vec(body).unwrap())
    };
    let CatalogData::Directory(owner) = decode(&body).unwrap().data else {
        panic!()
    };
    body["data"]["value"]["controls"]["owned"] = json!([uid(4)]);
    assert!(decode(&body).is_err());
    for bad in ["/home", "..", "a/../b", "a//b", "a/", "./a", "c:\\x"] {
        assert!(owner.folders(bad).is_err());
    }
    let folders = owner.folders("Trips").unwrap();
    assert!(folders.request(&grant).unwrap().read_only);
    let mut page = json!({"result":"folders","parent":"Trips","entries":[{"name":"Spring","selectable":true}],"more":true});
    let next = folders
        .decode(&grant, 1, 200, None, &answer(page.clone()))
        .unwrap()
        .next
        .unwrap();
    assert!(
        next.decode(&grant, 1, 200, None, &answer(page.clone()))
            .is_err()
    );
    page["entries"][0]["name"] = json!("../outside");
    assert!(folders.decode(&grant, 1, 200, None, &answer(page)).is_err());
    assert!(
        owner
            .create("Family", vec!["Trips".into(), "Trips/Year".into()])
            .is_err()
    );
    let create = owner.create("Family", vec!["Trips".into()]).unwrap();
    let request = create.request(&grant).unwrap();
    assert!(!request.read_only);
    assert_eq!(request.path, route::MANAGE);
    let reply = answer(
        json!({"result":"created","library":{"id":uid(15),"name":"Family","family":"personal_videos","enabled":true,"private":true}}),
    );
    assert!(
        matches!(create.decode(&grant,1,200,None,&reply).unwrap().data,
        CatalogData::Managed(CatalogManaged::Created{library}) if library==uid(15))
    );
    assert!(owner.page(&uid(15), 1).is_err());
    assert!(
        !owner
            .scan(&uid(3))
            .unwrap()
            .request(&grant)
            .unwrap()
            .read_only
    );
    let people = owner.people(&uid(3), "Guest").unwrap();
    assert!(people.request(&grant).unwrap().read_only);
    let rows = answer(
        json!({"result":"people","library":uid(3),"more":false,"entries":[{"account_id":uid(30),"revision":5,"username":"guest","shared":false,"eligible":true}]}),
    );
    let CatalogData::Managed(CatalogManaged::People { entries, .. }) =
        people.decode(&grant, 1, 200, None, &rows).unwrap().data
    else {
        panic!()
    };
    let share = owner.share(&uid(3), &entries[0], true).unwrap();
    assert!(!share.request(&grant).unwrap().read_only);
    let mut changed = grant.clone();
    changed.policy_revision += 1;
    assert!(share.request(&changed).is_err());
    for (id, shared) in [(30, false), (31, true)] {
        let bad = answer(
            json!({"result":"shared","library":uid(3),"account_id":uid(id),"shared":shared}),
        );
        assert!(share.decode(&grant, 1, 200, None, &bad).is_err());
    }
}

#[test]
fn cover_paths_cannot_select_an_origin_or_a_second_title() {
    let session = session("music");
    let grant = grant();
    let mut source = title("music.recording");
    source["cover_revision"] = json!(5);
    let mut recording =
        CatalogTitle::from(serde_json::from_value::<Summary>(source).unwrap());
    let valid = session.cover(&recording, &grant).unwrap();
    assert!(valid.ends_with("/artwork/cover/5"));
    for other in [
        format!("//example.org{valid}"),
        valid.replace(&uid(4), &uid(7)),
        format!("{valid}?redirect=1"),
    ] {
        recording.cover_path = Some(other);
        assert!(session.cover(&recording, &grant).is_err());
    }
}

#[test]
fn a_changed_default_cannot_substitute_an_unreviewed_edition() {
    let session = session("movies");
    let current = grant();
    let detail = session
        .detail(&CatalogTarget {
            library: uid(3),
            item: uid(4),
        })
        .unwrap();
    let choices = answer(json!({
        "summary": title("film.movie"), "orderings":[], "credits":[], "more_credits":false,
        "artwork":[], "renditions":[
            {"edition":uid(12),"rendition":uid(13),"content":"video","available":false},
            {"edition":uid(5),"rendition":uid(6),"content":"video","available":true},
            {"edition":uid(7),"rendition":uid(8),"content":"video","available":true}
        ]
    }));
    let CatalogData::Detail(mut detail) = detail
        .decode(&current, 1, 200, None, &choices)
        .unwrap()
        .data
    else {
        panic!()
    };
    for (requested, edition, rendition) in [(None, 5, 6), (Some(uid(8)), 7, 8)]
    {
        let play = session.play(&detail, requested.as_deref()).unwrap();
        let bytes = play.request(&current).unwrap().body.unwrap();
        let command: Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(command["edition"], uid(edition));
        assert_eq!(command["rendition"], uid(rendition));
    }
    assert!(session.play(&detail, Some(&uid(13))).is_err());
    detail.choices.clear();
    assert!(session.play(&detail, None).is_err());
}

#[test]
fn ordered_rows_are_bound_to_the_placement_and_the_library() {
    let selected = CatalogTarget {
        library: uid(3),
        item: uid(5),
    };
    let children = session("tvshows")
        .children(&selected, "episode".into())
        .unwrap();
    let parent = json!({"library":uid(3),"item":uid(5)});
    let placement = json!({"id":uid(6),"parent":parent,"child":target(),"scheme":"episode","position":1});
    let mut batch = json!({"parent":parent,"revision":101,"entries":[placement],"titles":[title("tv.episode")]});
    let decode = |batch: &Value| {
        children.decode(&grant(), 0, 200, None, &answer(batch.clone()))
    };
    let CatalogData::Children(window) = decode(&batch).unwrap().data else {
        panic!()
    };
    assert_eq!(
        window.page.unwrap().titles[0].target,
        window.entries[0].child
    );
    batch["titles"][0]["kind"] = json!("tv.season");
    assert!(decode(&batch).is_err());
    batch["titles"][0] = title("tv.episode");
    batch["titles"][0]["target"]["item"] = json!(uid(7));
    assert!(decode(&batch).is_err());
    batch["titles"][0]["target"]["library"] = json!(uid(8));
    assert!(decode(&batch).is_err());
}

#[test]
fn direct_play_needs_a_whole_asset_and_an_implemented_output() {
    let catalog = session("music");
    let request = catalog
        .detail(&CatalogTarget {
            library: uid(3),
            item: uid(4),
        })
        .unwrap();
    let response = answer(json!({
        "summary": title("music.recording"), "orderings":[], "credits":[], "more_credits":false,
        "artwork":[], "renditions":[
            {"edition":uid(12),"rendition":uid(13),"content":"audio","available":true},
            {"edition":uid(5),"rendition":uid(6),"content":"audio","available":true,"whole_file":false},
            {"edition":uid(7),"rendition":uid(8),"content":"audio_video","available":true,"whole_file":true},
            {"edition":uid(9),"rendition":uid(10),"content":"audio","available":true,"whole_file":true}
        ]
    }));
    let CatalogData::Detail(detail) = request
        .decode(&grant(), 1, 200, None, &response)
        .unwrap()
        .data
    else {
        panic!()
    };
    assert!(detail.choices.iter().all(|c| c.available));
    for c in &detail.choices[0..3] {
        assert!(!c.playable);
        assert!(catalog.play(&detail, Some(&c.rendition)).is_err());
    }
    let play = catalog.play(&detail, None).unwrap();
    let bytes = play.request(&grant()).unwrap().body.unwrap();
    assert_eq!(
        serde_json::from_slice::<Value>(&bytes).unwrap()["rendition"],
        uid(10)
    );
}
