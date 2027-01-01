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
        if mode == Presentation::Video {
            let clip = plan.playback(&grant()).unwrap();
            assert_eq!(
                (clip.clip_start_ms, clip.duration_ms, clip.resume_ms),
                (Some(15_000), Some(4_000), Some(375))
            );
            assert!(plan.save_time(&grant(), &uid(30), 2, 4_000).is_err());
            let write = plan.save_time(&grant(), &uid(30), 2, 1_005).unwrap();
            let body: Value = serde_json::from_slice(
                &write.request(&grant()).unwrap().body.unwrap(),
            )
            .unwrap();
            assert_eq!(
                body["command"]["bookmark"]["location"]["offset_ms"],
                1_005
            );
        }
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
    assert_eq!(playback.audio_kbps, None);
    assert!(plan.listening_at(&grant(), 64).is_err());
    let mobile = plan.listening_at(&grant(), 128).unwrap();
    let source = plan.resource(&grant(), &playback.part, 0).unwrap();
    let limited = mobile.resource(&grant(), &playback.part, 0).unwrap();
    assert_eq!(source.lease_value, limited.lease_value);
    assert_eq!(limited.path, format!("{}/audio/128", source.path));
    assert_eq!(mobile.playback(&grant()).unwrap().audio_kbps, Some(128));
    assert_eq!(
        mobile.playback(&grant()).unwrap().duration_ms,
        playback.duration_ms
    );
    assert!(
        mobile
            .resource(&grant(), &playback.part, limited.expires_ms)
            .is_err()
    );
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
    let mut art = CatalogImage {
        path: valid.replace("/cover/5", "/backdrop/12"),
        slot: "backdrop".into(),
        width: 1280,
        height: 720,
    };
    assert_eq!(session.artwork(&recording, &art, &grant).unwrap(), art.path);
    let allowed = art.path.clone();
    for wrong in [
        format!("//example.org{allowed}"),
        allowed.replace(&uid(4), &uid(7)),
        allowed.replace("/backdrop/", "/thumbnail/"),
        allowed.replace("/12", "/0"),
        format!("{allowed}?redirect=1"),
    ] {
        art.path = wrong;
        assert!(session.artwork(&recording, &art, &grant).is_err());
    }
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
    assert!(window.cards.is_empty());
    let card = CatalogCard {
        episode: Some("3.5".to_string()),
        season: Some(2),
        position_ms: Some(7_100),
        ..Default::default()
    };
    batch["cards"] = json!([card]);
    let CatalogData::Children(window) = decode(&batch).unwrap().data else {
        panic!()
    };
    assert_eq!(window.cards, [card.clone()]);
    batch["cards"][0]["still"] =
        json!({"slot":"thumbnail","revision":8,"width":640,"height":360});
    let CatalogData::Children(stills) = decode(&batch).unwrap().data else {
        panic!()
    };
    let episode = &stills.page.as_ref().unwrap().titles[0];
    let image = CatalogImage::episode_still(episode, &stills.cards[0]).unwrap();
    assert_eq!(
        image.path,
        format!(
            "/api/v1/catalog/{}/{}/artwork/thumbnail/8",
            episode.target.library, episode.target.item
        )
    );
    assert_eq!(
        session("tvshows")
            .artwork(episode, &image, &grant())
            .unwrap(),
        image.path
    );
    let mut other = episode.clone();
    other.target.item = uid(8);
    assert!(
        session("tvshows")
            .artwork(&other, &image, &grant())
            .is_err()
    );
    batch["cards"][0]["still"]["slot"] = json!("cover");
    assert!(decode(&batch).is_err());
    batch["cards"] = json!([card, card]);
    assert!(decode(&batch).is_err());
    batch["cards"] = json!([card]);
    batch["cards"][0]["rating"] = json!(6);
    assert!(decode(&batch).is_err());
    batch["cards"] = json!([card]);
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
    for c in &detail.choices[0..2] {
        assert!(!c.playable);
        assert!(catalog.play(&detail, Some(&c.rendition)).is_err());
    }
    // A whole music video is now an explicit supported choice. The
    // ordinary album action still opens the actual audio-only track.
    let video = &detail.choices[2];
    assert!(video.playable);
    let watch = catalog.play(&detail, Some(&video.rendition)).unwrap();
    let bytes = watch.request(&grant()).unwrap().body.unwrap();
    let command = serde_json::from_slice::<Value>(&bytes).unwrap();
    assert_eq!(command["rendition"], uid(8));
    assert_eq!(command["presentation"], "video");
    let play = catalog.play(&detail, None).unwrap();
    let bytes = play.request(&grant()).unwrap().body.unwrap();
    let command = serde_json::from_slice::<Value>(&bytes).unwrap();
    assert_eq!(command["rendition"], uid(10));
    assert_eq!(command["presentation"], "audio");
    assert_eq!(detail.preferred_playback().unwrap().rendition, uid(10));
    let mut no_audio = detail.clone();
    no_audio.choices.pop();
    assert!(catalog.play(&no_audio, None).is_err());
    assert!(no_audio.preferred_playback().is_none());
}

#[test]
fn playlists_bind_the_library_revision_and_occurrence_without_deduplicating_titles()
 {
    let s = session("music");
    let list = CatalogPlaylist {
        library: uid(3),
        id: uid(8),
        revision: 7,
        name: "Test".into(),
        rule: None,
        imported: false,
        access: None,
    };
    let read = s
        .playlists(&uid(3), CatalogListAction::Read { list: list.clone() })
        .unwrap();
    assert!(
        read.request(&grant())
            .unwrap()
            .query
            .iter()
            .any(|q| q.name == "listening" && q.value == "1")
    );
    let mut body = json!({
        "library":uid(3), "next": null,
        "lists":[{"key":{"id":uid(8),"revision":7},"name":"Test","rule":null,"imported":false}],
        "entries":[
            {"id":uid(11),"title":title("music.recording")},
            {"id":uid(12),"title":title("music.recording")}
        ]
    });
    let decode = |body: &Value| {
        read.decode(&grant(), 1, 200, None, &answer(body.clone()))
    };
    let CatalogData::Playlists(page) = decode(&body).unwrap().data else {
        panic!()
    };
    assert_eq!(page.entries.len(), 2);
    let mut published = body.clone();
    published["lists"][0]["access"] = json!({
        "is_owner":false,"visibility":"public","progress":"shared","record_listens":false,"smart":true,"station":uid(29)
    });
    let CatalogData::Playlists(guest) = decode(&published).unwrap().data else {
        panic!()
    };
    assert!(!guest.lists[0].editable());
    assert!(guest.lists[0].supports_group());
    let mut lineup = CatalogLineup::default();
    lineup.from_playlist(&guest.lists[0]).unwrap();
    let publication = lineup.publication().unwrap();
    assert_eq!(publication.station.to_string(), uid(29));
    assert!(!publication.record_listens);
    assert!(lineup.insert(
        guest.entries.iter().map(|x| x.title.clone()).collect(),
        false
    ));
    assert!(lineup.from_playlist(&page.lists[0]).is_err());
    assert_eq!(lineup.publication(), Some(publication));
    assert!(
        s.playlists(
            &uid(3),
            CatalogListAction::Delete {
                list: guest.lists[0].clone()
            }
        )
        .is_err()
    );
    published["lists"][0]["access"]["visibility"] = json!("private");
    assert!(decode(&published).is_err());
    published["lists"][0]["access"]["is_owner"] = json!(true);
    published["lists"][0]["access"]["smart"] = json!(false);
    let CatalogData::Playlists(private) = decode(&published).unwrap().data
    else {
        panic!()
    };
    assert!(private.lists[0].supports_group() && private.lists[0].editable());
    assert_eq!(page.entries[0].title, page.entries[1].title);
    assert_ne!(page.entries[0].id, page.entries[1].id);
    body["entries"][1]["id"] = json!(uid(11));
    assert!(decode(&body).is_err());
    body["entries"][1]["id"] = json!(uid(12));
    body["entries"][1]["title"]["target"]["library"] = json!(uid(9));
    assert!(decode(&body).is_err());
    body["entries"] = json!([]);
    body["lists"][0]["key"]["revision"] = json!(8);
    assert!(decode(&body).is_err());
    let append = CatalogListAction::Append {
        list,
        items: vec![CatalogTarget {
            library: uid(9),
            item: uid(4),
        }],
    };
    assert!(s.playlists(&uid(3), append).is_err());
}

#[test]
fn home_recording_shelves_need_both_peers_and_the_right_media_kind() {
    let mut music = session("music");
    let legacy = music.discover(None).unwrap();
    music.controls = Some(LibraryControls {
        recording_shelves: true,
        ..Default::default()
    });
    let home = music.discover(None).unwrap();
    let search = music.discover(Some("a")).unwrap();
    for (call, expected) in [(&legacy, false), (&search, false), (&home, true)]
    {
        let bytes = call.request(&grant()).unwrap().body.unwrap();
        let body: Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(
            body.get("recording_shelves"),
            expected.then_some(&Value::Bool(true))
        );
    }
    for (section, video) in [("songs", false), ("videos", true)] {
        let response = |video| {
            answer(json!([{"section":section,"entry":title("music.recording"),
            "card":CatalogCard{video,..Default::default()}}]))
        };
        let value = response(video);
        assert!(legacy.decode(&grant(), 1, 200, None, &value).is_err());
        assert!(search.decode(&grant(), 1, 200, None, &value).is_err());
        assert!(
            home.decode(&grant(), 1, 200, None, &response(!video))
                .is_err()
        );
        let CatalogData::Shelves(rows) =
            home.decode(&grant(), 1, 200, None, &value).unwrap().data
        else {
            panic!()
        };
        assert_eq!(rows[0].key, section);
    }
}

#[test]
fn discovery_rejects_stale_accounts_wrong_families_and_duplicate_suggestions() {
    let music = session("music");
    let call = music.discover(None).unwrap();
    let query = music.discover(Some("Sample")).unwrap();
    let mut data =
        json!([{"section":"listening","entry":title("music.recording")}]);
    let raw = answer(data.clone());
    let CatalogData::Shelves(rows) =
        call.decode(&grant(), 1, 200, None, &raw).unwrap().data
    else {
        panic!()
    };
    assert_eq!(rows[0].key, "listening");
    assert!(rows[0].cards.is_empty());
    let card = CatalogCard {
        album: Some("Outside".to_owned()),
        favorite: true,
        ..Default::default()
    };
    let mut richer = data.clone();
    richer[0]["card"] = json!(card);
    let CatalogData::Shelves(shelves) = call
        .decode(&grant(), 1, 200, None, &answer(richer.clone()))
        .unwrap()
        .data
    else {
        panic!()
    };
    assert_eq!(shelves[0].cards, [card]);
    richer[0]["card"]["artist"] = json!("invalid\ncredit");
    assert!(
        call.decode(&grant(), 1, 200, None, &answer(richer))
            .is_err()
    );
    assert_eq!(rows[0].titles[0].target.library, uid(3));
    assert!(query.decode(&grant(), 1, 200, None, &raw).is_err());
    data[0]["section"] = json!("music_matches");
    let matches = answer(data.clone());
    query.decode(&grant(), 1, 200, None, &matches).unwrap();
    let mut stale = grant();
    stale.corpus_revision += 1;
    assert!(query.decode(&stale, 1, 200, None, &matches).is_err());
    assert!(
        session("mixed_video")
            .discover(Some("Sample"))
            .unwrap()
            .decode(&grant(), 1, 200, None, &matches)
            .is_err()
    );
    assert!(session("movies").discover(None).is_err());
    assert!(music.discover(Some("  ")).is_err());
    let dup = answer(json!([data[0], data[0]]));
    assert!(query.decode(&grant(), 1, 200, None, &dup).is_err());
    data[0]["entry"]["target"]["library"] = json!(uid(33));
    assert!(query.decode(&grant(), 1, 200, None, &answer(data)).is_err());
}

#[test]
fn local_anime_never_reinterprets_a_catalog_id_as_a_film_ticket() {
    let title = CatalogTitle::from(
        serde_json::from_value::<Summary>(title("film.movie")).unwrap(),
    );
    let catalog = session("mixed_video");
    assert!(catalog.reference(&grant(), &title).is_err());
    assert!(session("movies").reference(&grant(), &title).is_ok());

    let call = review("mixed_video", "film.movie", Presentation::Video);
    let mut value = manifest("film.movie", "audio_video", "video");
    assert!(
        !opened(&call, value.clone())
            .summary(&grant())
            .unwrap()
            .film_ticket
    );
    value["delivery"] = json!("film_ticket");
    value["lease"] = Value::Null;
    assert!(call.decode(&grant(), 1, 200, None, &answer(value)).is_err());
}

#[test]
fn room_actions_have_no_automatic_replay_and_require_music() {
    let target = CatalogTarget {
        library: uid(3),
        item: uid(4),
    };
    let room = MusicRoom {
        key: "a".repeat(64),
        name: "Study".into(),
        volume: false,
    };
    assert!(
        session("music")
            .transfer_room(&target, room.clone(), room.clone())
            .is_err()
    );
    let other = MusicRoom {
        key: "b".repeat(64),
        name: "Kitchen".into(),
        volume: true,
    };
    assert!(
        !session("music")
            .transfer_room(&target, room.clone(), other)
            .unwrap()
            .request(&grant())
            .unwrap()
            .read_only
    );
    let call = session("music")
        .room(&target, room.clone(), RoomAction::Append)
        .unwrap();
    assert!(!call.request(&grant()).unwrap().read_only);
    assert!(
        session("mixed_video")
            .room(&target, room, RoomAction::Stop)
            .is_err()
    );
}

#[test]
fn offline_copy_requires_a_separate_bounded_grant_and_never_contains_the_stream_token()
 {
    let mut s = session("music");
    let source = review("music", "music.recording", Presentation::Audio);
    let plan = opened(&source, manifest("music.recording", "audio", "audio"));
    let call = s
        .detail(&CatalogTarget {
            library: uid(3),
            item: uid(4),
        })
        .unwrap();
    let body = answer(json!({
        "summary":title("music.recording"),"orderings":[],"credits":[],"more_credits":false,
        "artwork":[],"renditions":[{"edition":uid(5),"rendition":uid(6),"content":"audio","available":true}]
    }));
    let CatalogData::Detail(detail) =
        call.decode(&grant(), 1, 200, None, &body).unwrap().data
    else {
        panic!()
    };
    assert!(s.download(&grant(), &plan, &detail, &uid(13), 10).is_err());
    s.controls = Some(LibraryControls {
        offline_days: 1,
        ..Default::default()
    });
    let request = s.download(&grant(), &plan, &detail, &uid(13), 10).unwrap();
    assert!(!request.request(&grant()).unwrap().read_only);
    let mut p = json!({"id":uid(17),"installation":uid(13),"target":target(),
        "issued_ms":10,"expires_ms":86_400_010,"byte_len":16000,"media_type":"audio/flac"});
    let CatalogData::Download(copy) = request
        .decode(&grant(), 10, 200, None, &answer(p.clone()))
        .unwrap()
        .data
    else {
        panic!()
    };
    assert_eq!(copy.permit, uid(17));
    assert!(!serde_json::to_string(&copy).unwrap().contains(&uid(9)));
    assert!(
        request
            .decode(&grant(), 86_400_010, 200, None, &answer(p.clone()))
            .is_err()
    );
    for (key, value) in [
        ("installation", json!(uid(2))),
        ("expires_ms", json!(86_400_011)),
        ("id", json!(uid(9))),
        ("media_type", json!("video/mp4")),
    ] {
        let old = p[key].take();
        p[key] = value;
        assert!(
            request
                .decode(&grant(), 10, 200, None, &answer(p.clone()))
                .is_err()
        );
        p[key] = old;
    }
}

#[test]
fn catalog_queue_preserves_duplicate_positions_and_rejects_an_invalid_permutation()
 {
    let mut catalog = session("music");
    assert!(catalog.resume_queue(&uid(3)).is_err());
    catalog.controls = Some(LibraryControls {
        resume_queue: true,
        ..Default::default()
    });
    let read = catalog.resume_queue(&uid(3)).unwrap();
    assert!(
        read.request(&grant())
            .unwrap()
            .query
            .iter()
            .any(|q| q.name == "listening" && q.value == "1")
    );
    let row = title("music.recording");
    let mut reply = json!({"window":{
        "library":uid(3),"id":uid(16),"revision":9,"sequence":14,"start":0,"total":3,"at":1,
        "position_ms":3100,"finished":false,"repeat":"all","original":[2,0,1],
        "titles":[row.clone(),row.clone(),row]
    }});
    let decode =
        |r: &Value| read.decode(&grant(), 1, 200, None, &answer(r.clone()));
    let mut group = reply.clone();
    group["window"]["synchronized"] = json!(true);
    let move_here = catalog.move_queue(&uid(3)).unwrap();
    let result = move_here
        .decode(&grant(), 1, 200, None, &answer(group.clone()))
        .unwrap();
    assert!(
        result.next.is_none()
            && matches!(result.data, CatalogData::DeviceQueue)
    );
    assert!(matches!(
        decode(&group).unwrap().data,
        CatalogData::Queue {
            lineup: Some(_),
            ..
        }
    ));
    let mut from_playlist = reply.clone();
    from_playlist["window"]["playlist"] =
        json!({"station":uid(29),"record_listens":false});
    let CatalogData::Queue {
        lineup: Some(group_copy),
        ..
    } = decode(&from_playlist).unwrap().data
    else {
        panic!()
    };
    let policy = group_copy.publication().unwrap();
    assert!(!policy.record_listens);
    assert_eq!(policy.station.to_string(), uid(29));
    from_playlist["window"]["playlist"]["station"] = json!(uid(0));
    assert!(decode(&from_playlist).is_err());
    let CatalogData::Queue {
        lineup: Some(mut queue),
        position_ms,
    } = decode(&reply).unwrap().data
    else {
        panic!()
    };
    assert_eq!(position_ms, Some(3100));
    let plan = opened(
        &review("music", "music.recording", Presentation::Audio),
        manifest("music.recording", "audio", "audio"),
    );
    assert!(queue.claim_move(&grant(), &plan).unwrap().is_none());
    let moving = catalog
        .move_queue(&uid(3))
        .unwrap()
        .decode(&grant(), 1, 200, None, &answer(reply.clone()))
        .unwrap();
    let CatalogData::Queue {
        lineup: Some(active),
        ..
    } = moving.data
    else {
        panic!()
    };
    let claim = active.claim_move(&grant(), &plan).unwrap().unwrap();
    assert!(!claim.request(&grant()).unwrap().read_only);
    assert!(active.claim_move(&grant(), &plan).unwrap().is_none());
    let Subject::Queue(intent) = &claim.subject else {
        panic!()
    };
    let QueueAction::Move {
        lease, successor, ..
    } = &intent.request.action
    else {
        panic!()
    };
    let approved = json!({"moved":{"id":uid(16),"sequence":14,"lease":lease,"successor":successor,"position_ms":4300}});
    let result = claim
        .decode(&grant(), 1, 200, None, &answer(approved.clone()))
        .unwrap();
    assert!(matches!(
        result.data,
        CatalogData::Queue {
            lineup: None,
            position_ms: Some(4300)
        }
    ));
    let mut wrong = approved;
    wrong["moved"]["sequence"] = json!(13);
    assert!(
        claim
            .decode(&grant(), 1, 200, None, &answer(wrong))
            .is_err()
    );
    assert_eq!(queue.current().unwrap().number, 2);
    assert_eq!(queue.window(0, 2).repeat, CatalogRepeat::All);
    queue.shuffle(0);
    assert_eq!(queue.window(0, 3).index, 2);
    assert_eq!(queue.current().unwrap().number, 2);
    reply["window"]["original"] = json!([2, 2, 1]);
    assert!(decode(&reply).is_err());
    reply["window"]["original"] = json!([]);
    reply["window"]["titles"][0]["target"]["library"] = json!(uid(8));
    assert!(decode(&reply).is_err());
}

#[test]
fn catalog_profile_choices_are_scoped_to_visible_regular_series() {
    let call = CatalogCall::directory(&grant()).unwrap();
    let decode = |family, ids: Vec<String>, private: bool| {
        let mut value: Value =
            serde_json::from_slice(&directory(family)).unwrap();
        let body = &mut value["data"]["value"];
        body["controls"] = json!({"anime_profiles":ids,"create":false,"owned":[],"scan":false});
        body["libraries"][0]["private"] = json!(private);
        call.decode(
            &grant(),
            1,
            200,
            None,
            &serde_json::to_vec(&value).unwrap(),
        )
    };
    assert!(decode("tvshows", vec![uid(3), uid(3)], false).is_err());
    assert!(decode("tvshows", vec![uid(9)], false).is_err());
    assert!(decode("tvshows", vec![uid(3)], true).is_err());
    assert!(decode("music", vec![uid(3)], false).is_err());
    let CatalogData::Directory(profile) =
        decode("tvshows", vec![uid(3)], false).unwrap().data
    else {
        panic!()
    };
    let target = CatalogTarget {
        library: uid(3),
        item: uid(4),
    };
    let viewer = ViewerFacts::default();
    assert!(
        session("tvshows")
            .choose_order(&target, &viewer, "absolute".into())
            .is_err()
    );
    assert!(profile.edit_viewer(&target, 0, true, 2, 0, None).is_err());
    let language = Some("ja/en".to_string());
    assert!(
        session("tvshows")
            .edit_viewer(&target, 0, false, 0, 0, language.clone())
            .is_err()
    );
    let request = profile
        .edit_viewer(&target, 0, false, 0, 0, language.clone())
        .unwrap();
    let Subject::Viewer(change) = request.subject else {
        panic!()
    };
    assert_eq!(change.dialogue, language);
    assert_eq!(change.watch_order, None);
    let viewer = ViewerFacts {
        dialogue: language,
        revision: 1,
        ..viewer
    };
    assert!(
        profile
            .choose_order(&target, &viewer, "extras".into())
            .is_err()
    );
    let choice = profile
        .choose_order(&target, &viewer, "chronological".into())
        .unwrap();
    let Subject::Viewer(edit) = choice.subject else {
        panic!()
    };
    assert_eq!(edit.watch_order.as_deref(), Some("chronological"));
    assert_eq!(edit.revision, 1);
    assert_eq!(edit.dialogue, None);
    assert!(!edit.favorite);
    assert!(edit.hide_episode_titles.is_none());
    let children = profile.children(&target, "chronological".into()).unwrap();
    let child = json!({"library":uid(3),"item":uid(7)});
    let mut row = title("tv.episode");
    row["target"] = child.clone();
    let mut value = json!({"parent": {"library":uid(3),"item":uid(4)},"revision":20,"entries":[
       {"id":uid(7),"parent":{"library":uid(3),"item":uid(4)},"child":child,"scheme":"chronological","position":0}
    ],"titles":[row]});
    assert!(
        children
            .decode(&grant(), 0, 200, None, &answer(value.clone()))
            .is_ok()
    );
    value["titles"][0]["kind"] = json!("tv.season");
    assert!(
        children
            .decode(&grant(), 0, 200, None, &answer(value))
            .is_err()
    );
}

#[test]
fn catalog_version_change_only_transfers_a_matching_music_occurrence() {
    let mut plan = opened(
        &review("music", "music.recording", Presentation::Audio),
        manifest("music.recording", "audio", "audio"),
    );
    let song = CatalogTitle::from(
        serde_json::from_value::<Summary>(title("music.recording")).unwrap(),
    );
    let link = CatalogRelated {
        item: uid(12),
        title: "Video".into(),
        video: true,
        same_timeline: true,
    };
    let mut lineup = CatalogLineup::default();
    lineup.insert(vec![song.clone(), song.clone()], false);
    let mut legacy = lineup.clone();
    plan.plan.lease.as_mut().unwrap().linked_listening = true;
    let mut video = plan.clone();
    video.plan.manifest.target.item = ItemId(id(&link.item).unwrap());
    video.plan.manifest.content = Content::AudioVideo;
    video.plan.presentation = Presentation::Video;
    video.plan.lease.as_mut().unwrap().id = id(&uid(14)).unwrap();
    let sheet = CatalogLyricSelection {
        language: Some("fr".into()),
        adjustment_ms: 120,
        visible: true,
    };
    assert_eq!(
        lineup.switch_cut(
            &plan,
            &song.target,
            &link,
            6300,
            Some(sheet.clone())
        ),
        6300
    );
    assert_eq!(lineup.window(0, 1).reading, Some(sheet));
    let mut later = lineup.clone();
    later.advance(false, false).unwrap();
    assert!(later.window(0, 1).reading.is_none());
    assert_eq!(lineup.current().unwrap().title.target.item, link.item);
    assert_eq!(lineup.current().unwrap().number, 1);
    assert_eq!(lineup.upcoming().unwrap().title, song);
    let call = lineup.claim_move(&grant(), &video).unwrap().unwrap();
    assert!(!call.request(&grant()).unwrap().read_only);
    assert!(lineup.claim_move(&grant(), &video).unwrap().is_none());
    let ok =
        json!({"switched":{"from":uid(9),"lease":uid(14),"position_ms":6300}});
    let decoded = call
        .decode(&grant(), 1, 200, None, &answer(ok.clone()))
        .unwrap();
    assert!(matches!(
        decoded.data,
        CatalogData::Queue {
            lineup: None,
            position_ms: Some(6300)
        }
    ));
    let mut wrong = ok;
    wrong["switched"]["lease"] = json!(uid(24));
    assert!(call.decode(&grant(), 1, 200, None, &answer(wrong)).is_err());
    plan.plan.lease.as_mut().unwrap().linked_listening = false;
    assert_eq!(
        legacy.switch_cut(&plan, &song.target, &link, 7100, None),
        7100
    );
    assert!(legacy.claim_move(&grant(), &video).unwrap().is_none());
}

#[test]
fn catalog_profile_transfer_is_explicit_and_bound_to_the_default_cut() {
    for (family, kind) in [("movies", "film.movie"), ("tvshows", "tv.episode")]
    {
        let mut s = session(family);
        let current = grant();
        let call = s
            .detail(&CatalogTarget {
                library: uid(3),
                item: uid(4),
            })
            .unwrap();
        let payload = answer(json!({
            "summary":title(kind),"orderings":[],"credits":[],"more_credits":false,
            "artwork":[],"renditions":[{"edition":uid(4),"rendition":uid(6),"content":"audio_video","available":true,"whole_file":true}]
        }));
        let CatalogData::Detail(mut detail) =
            call.decode(&current, 1, 200, None, &payload).unwrap().data
        else {
            panic!()
        };
        s.controls = Some(LibraryControls {
            offline_days: 7,
            ..Default::default()
        });
        assert!(s.for_download(&detail).is_err());
        s.controls.as_mut().unwrap().anime_profiles =
            vec![LibraryId(Uuid::from_u128(3))];
        // A server with profile ordering and Music downloads may still
        // only know about regular online playback for a film.
        assert!(s.for_download(&detail).is_err());
        s.controls.as_mut().unwrap().profile_downloads = true;
        let online = s.play(&detail, None).unwrap();
        assert_eq!(online.request(&current).unwrap().path, route::OPEN);
        let transfer = s.for_download(&detail).unwrap();
        assert_eq!(
            transfer.request(&current).unwrap().path,
            route::PROFILE_OPEN
        );
        let mut value = manifest(kind, "audio_video", "video");
        value["manifest"]["edition"] = json!(uid(4));
        value["manifest"]["parts"][0] = json!({"id":uid(6),"asset":uid(6),"asset_revision":7,
            "duration_ms":3600000,"extent":{"kind":"whole"}});
        assert!(
            online
                .decode(&current, 1, 200, None, &answer(value.clone()))
                .is_err()
        );
        let plan = opened(&transfer, value.clone());
        let source = plan.resource(&current, &uid(6), 1).unwrap();
        assert!(source.path.ends_with("/offline"));
        assert!(plan.video_selection(&current).is_err());
        let permit =
            s.download(&current, &plan, &detail, &uid(13), 10).unwrap();
        assert_eq!(
            permit.request(&current).unwrap().path,
            route::PROFILE_PERMIT
        );
        value["delivery"] = json!("film_ticket");
        value["lease"] = Value::Null;
        assert!(
            transfer
                .decode(&current, 1, 200, None, &answer(value))
                .is_err()
        );
        detail.choices[0].whole_file = false;
        assert!(s.for_download(&detail).is_err());
        assert!(s.play(&detail, None).is_ok());
    }
}

#[test]
fn grid_checks_the_subject_revisions_and_complete_window() {
    let query = CatalogGridQuery {
        view: "albums".into(),
        sort: "artist".into(),
        filters: vec![("genres".into(), "Jazz".into())],
        offset: 50,
        limit: 50,
        revision: Some(19),
        viewer_revision: Some(7),
        ..Default::default()
    };
    let call = session("music").grid(&uid(3), &query).unwrap();
    let request = call.request(&grant()).unwrap();
    assert!(request.read_only);
    assert_eq!(request.path, "/api/v1/catalog/grid");
    assert_eq!(
        serde_json::from_slice::<GridRequest>(&request.body.unwrap())
            .unwrap()
            .query,
        query
    );
    let card = CatalogCard {
        artist: Some("First".into()),
        ..Default::default()
    };
    let page = json!({
        "library":uid(3), "revision":19, "entries":[title("music.release")],
        "grid":{"offset":50, "total":51, "viewer_revision":7, "cards":[card]}
    });
    let decode = |value| call.decode(&grant(), 1, 200, None, &answer(value));
    let result = decode(page.clone()).unwrap();
    assert!(result.next.is_none());
    let CatalogData::Page(window) = result.data else {
        panic!()
    };
    assert_eq!(window.grid.unwrap().cards, [card]);
    let mut queue = query.clone();
    queue.viewer_revision = None;
    let jump = session("music").grid(&uid(3), &queue).unwrap();
    assert!(
        jump.decode(&grant(), 1, 200, None, &answer(page.clone()))
            .is_ok()
    );
    queue.sort = "rating".into();
    assert!(session("music").grid(&uid(3), &queue).is_err());
    for (path, bad) in [
        ("/revision", json!(20)),
        ("/library", json!(uid(4))),
        ("/entries/0/target/library", json!(uid(9))),
        ("/grid/offset", json!(49)),
        ("/grid/total", json!(52)),
        ("/grid/viewer_revision", json!(8)),
        ("/grid/cards", json!([])),
        ("/grid/cards/0/rating", json!(6)),
        ("/grid/cards/0/episode", json!("Full episode title")),
    ] {
        let mut malformed = page.clone();
        *malformed.pointer_mut(path).unwrap() = bad;
        assert!(decode(malformed).is_err(), "{path}");
    }
    let mut changed = grant();
    changed.policy_revision += 1;
    assert_eq!(call.request(&changed).unwrap_err(), Refusal::Stale);
    assert!(call.decode(&changed, 1, 200, None, &answer(page)).is_err());
}

#[test]
fn grid_rejects_unknown_combinations_and_unbounded_input() {
    let music = session("music");
    let anime = session("mixed_video");
    let valid = CatalogGridQuery {
        view: "episodes".into(),
        sort: "last_play".into(),
        activity: Some("resume".into()),
        limit: PAGE_LIMIT,
        filters: vec![("studios".into(), "Studio".into())],
        ..Default::default()
    };
    assert!(anime.grid(&uid(3), &valid).is_ok());
    assert!(music.grid(&uid(3), &valid).is_err());
    assert!(anime.grid(&uid(9), &valid).is_err());
    for change in [
        json!({"activity":"radio"}),
        json!({"view":"albums"}),
        json!({"sort":"artist"}),
        json!({"sort":"random"}),
        json!({"query":"x".repeat(257)}),
        json!({"limit":0}),
        json!({"limit":51}),
        json!({"revision":12}),
        json!({"revision":12,"viewer_revision":-1}),
        json!({"filters":[["labels","Music"]]}),
        json!({"filters":[["genres",""]]}),
        json!({"filters":[["genres","A"],["genres","B"]]}),
        json!({"filters":[["artwork","missing"]]}),
        json!({"view":"films","filters":[["artwork","unexpected"]]}),
        json!({"view":"series","filters":[["artwork","present"],["artwork","missing"]]}),
    ] {
        let mut value = serde_json::to_value(&valid).unwrap();
        value
            .as_object_mut()
            .unwrap()
            .extend(change.as_object().unwrap().clone());
        let q = serde_json::from_value(value).unwrap();
        assert_eq!(anime.grid(&uid(3), &q).unwrap_err(), Refusal::Invalid);
    }
}

#[test]
fn edge_hints_only_describe_the_whole_first_window() {
    let mut page = CatalogGrid {
        total: 8,
        groups: vec![("A".into(), 3), ("B".into(), 5)],
        ..Default::default()
    };
    assert!(page.valid_groups());
    page.offset = 1;
    assert!(!page.valid_groups());
    page.offset = 0;
    for bad in [
        ("A", 0),
        ("A", 2),
        ("A", u32::MAX),
        ("hidden\n", 3),
        ("", 3),
    ] {
        page.groups[0] = (bad.0.to_owned(), bad.1);
        assert!(!page.valid_groups());
    }
    page.groups.clear();
    assert!(page.valid_groups());
}

#[test]
fn an_idle_poll_observes_personal_activity_without_changing_old_requests() {
    for family in ["music", "mixed_video"] {
        let session = session(family);
        let ordinary = session.changes(&uid(3), 8).unwrap();
        let grid = session.page_changes(&uid(3), 8, Some(2)).unwrap();
        assert_eq!(
            ordinary.request(&grant()).unwrap().body,
            grid.request(&grant()).unwrap().body
        );
        assert!(session.page_changes(&uid(3), 8, Some(-1)).is_err());
        let mut reply = json!({"library":uid(3),"head":8,"through":8,"entries":[],"reset":false});
        let reset = |call: &CatalogCall, v: &Value| {
            let answer = call
                .decode(&grant(), 1, 200, None, &answer(v.clone()))
                .unwrap();
            assert!(answer.next.is_none());
            let CatalogData::Changes(changes) = answer.data else {
                panic!("wrong reply")
            };
            changes.reset
        };
        assert!(!reset(&grid, &reply));
        reply["viewer_revision"] = json!(2);
        assert!(!reset(&grid, &reply));
        reply["viewer_revision"] = json!(3);
        assert!(reset(&grid, &reply));
        assert!(!reset(&ordinary, &reply));
        reply["viewer_revision"] = json!(-1);
        assert!(grid.decode(&grant(), 1, 200, None, &answer(reply)).is_err());
    }
}

#[test]
fn playlists_revise_only_a_matching_owned_smart_source() {
    let s = session("music");
    let rule = CatalogRule {
        view: "songs".into(),
        query: "Cold".into(),
        minimum_rating: 1,
        favorites_only: true,
        unplayed_only: false,
    };
    let mut list = CatalogPlaylist {
        library: uid(3),
        id: uid(8),
        revision: 7,
        name: "Before".into(),
        rule: None,
        imported: false,
        access: Some(CatalogPlaylistAccess {
            owner: true,
            visibility: "shared".into(),
            shared_progress: true,
            record_listens: true,
            smart: true,
            station: uid(12),
        }),
    };
    let revise = |list: &CatalogPlaylist| {
        s.playlists(
            &uid(3),
            CatalogListAction::ReviseRule {
                list: list.clone(),
                name: "After".into(),
                rule: rule.clone(),
            },
        )
    };
    assert!(revise(&list).is_err());
    list.rule = Some(CatalogRule {
        minimum_rating: 3,
        ..rule.clone()
    });
    list.access.as_mut().unwrap().owner = false;
    assert!(revise(&list).is_err());
    list.access.as_mut().unwrap().owner = true;
    let call = revise(&list).unwrap();
    let mut body = json!({
        "library":uid(3),"next":null,"entries":[],
        "lists":[{"key":{"id":uid(8),"revision":8},"name":"After","imported":false,
            "rule":{"filter":{"view":"songs","query":"Cold"},"minimum_rating":1,
                "favorites_only":true,"unplayed_only":false},
            "access":{"is_owner":true,"visibility":"shared","progress":"shared",
                "record_listens":true,"smart":true,"station":uid(12)}}]
    });
    let decode = |value: &Value| {
        call.decode(&grant(), 1, 200, None, &answer(value.clone()))
    };
    let CatalogData::Playlists(page) = decode(&body).unwrap().data else {
        panic!()
    };
    assert_eq!(page.lists[0].rule.as_ref(), Some(&rule));
    body["lists"][0]["rule"]["filter"]["query"] = json!("Other");
    assert!(decode(&body).is_err());
}

#[test]
fn mixed_order_video_requires_the_admitted_cut_and_private_lease() {
    let kind = "film.movie";
    let detail=CatalogDetail::from(serde_json::from_value::<Detail>(json!({
        "summary":title(kind),"orderings":[],"credits":[],"more_credits":false,"artwork":[],
        "renditions":[{"edition":uid(5),"rendition":uid(6),"content":"audio_video","available":true}]
    })).unwrap());
    let catalog = session("mixed_video");
    let mut value = manifest(kind, "audio_video", "video");
    let plan = opened(
        &review("mixed_video", kind, Presentation::Video),
        value.clone(),
    );
    let selected = plan.video_selection(&grant()).unwrap();
    let join = |file: &str| {
        catalog
            .play_in_group(&detail, &uid(11), &uid(12), &uid(6), file)
            .unwrap()
    };
    let call = join(&selected.file);
    let joined = opened(&call, value.clone());
    assert!(joined.playlist_group());
    assert_eq!(joined.party_selection(&grant()).unwrap(), selected);
    assert!(
        join(&uid(44))
            .decode(&grant(), 1, 200, None, &answer(value.clone()))
            .is_err()
    );
    value["lease"]["linked_listening"] = json!(true);
    assert!(call.decode(&grant(), 1, 200, None, &answer(value)).is_err());
    assert!(
        session("movies")
            .play_in_group(&detail, &uid(11), &uid(12), &uid(6), &selected.file)
            .is_err()
    );
}
