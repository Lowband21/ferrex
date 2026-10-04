use ferrex_design::*;
use serde_json::json;
use std::collections::BTreeMap;

fn sample() -> DesignBundle {
    serde_json::from_value(json!({
        "schema_version": 1, "revision": "study-001",
        "source": {"kind":"test","reference":"fixture","revision":"source-1"},
        "tokens": {
            "color.accent": {"$type":"color","$value":"#49DCE8"},
            "space.lg": {"$type":"dimension","$value":{"value":24,"unit":"logical"}},
            "poster.gap": {"$type":"dimension","$value":"{space.lg}"},
            "motion.poster.flip": {"$type":"duration","$value":{"value":420,"unit":"ms"}}
        },
        "platform_overrides": {
            "desktop_tenfoot": {"space.lg":{"$type":"dimension","$value":{"value":32,"unit":"logical"}}}
        }
    })).unwrap()
}
fn manifest(bundle: &DesignBundle) -> DesignManifest {
    DesignManifest {
        schema_version: 1,
        bundle_revision: bundle.revision.clone(),
        source: bundle.source.clone(),
        story_ids: vec![],
        component_ids: vec![],
        mappings: vec![],
        unsupported_properties: vec![
            "3D poster flip remains native; token is not consumed by Android"
                .into(),
        ],
    }
}
fn token(kind: &str, value: serde_json::Value) -> DesignToken {
    DesignToken {
        token_type: kind.into(),
        value,
        description: None,
    }
}

#[test]
fn platform_aliases_resolve_after_overrides_and_rgba_keeps_alpha_last() {
    let mut bundle = sample();
    bundle
        .tokens
        .insert("color.test".into(), token("color", json!("#12345680")));
    let desktop = bundle.resolve(Platform::Desktop).unwrap();
    let tenfoot = bundle.resolve(Platform::DesktopTenfoot).unwrap();
    assert_eq!(desktop.dimension("poster.gap"), Some(24.0));
    assert_eq!(tenfoot.dimension("poster.gap"), Some(32.0));
    assert_eq!(desktop.colors["color.accent"], "#49DCE8FF");
    assert_eq!(
        desktop.color("color.test"),
        Some([18.0 / 255.0, 52.0 / 255.0, 86.0 / 255.0, 128.0 / 255.0])
    );
    assert_eq!(desktop.duration_ms("motion.poster.flip"), Some(420.0));
    assert!(
        desktop
            .expect_revision("other")
            .unwrap_err()
            .0
            .contains("stale")
    );
}

#[test]
fn cyclic_missing_and_type_mismatched_aliases_are_actionable() {
    let mut bundle = sample();
    bundle
        .tokens
        .insert("cycle.a".into(), token("color", json!("{cycle.b}")));
    bundle
        .tokens
        .insert("cycle.b".into(), token("color", json!("{cycle.a}")));
    assert!(
        bundle
            .validate()
            .unwrap_err()
            .0
            .contains("cycle.a -> cycle.b -> cycle.a")
    );
    bundle.tokens.remove("cycle.b");
    assert!(
        bundle
            .validate()
            .unwrap_err()
            .0
            .contains("missing token 'cycle.b'")
    );
    bundle
        .tokens
        .insert("cycle.b".into(), token("number", json!(5)));
    assert!(
        bundle
            .validate()
            .unwrap_err()
            .0
            .contains("alias types must match")
    );
}

#[test]
fn unsupported_units_expressions_types_and_hidden_invalid_platforms_fail() {
    for (kind, value, expected) in [
        (
            "dimension",
            json!({"value": 2,"unit": "rem"}),
            "unit='logical'",
        ),
        ("number", json!("2 * 8"), "not an expression"),
        ("gradient", json!("#000000"), "unsupported type"),
        ("duration", json!({"value": -10,"unit": "ms"}), "between 0"),
    ] {
        let mut bundle = sample();
        bundle.tokens.insert("invalid".into(), token(kind, value));
        assert!(bundle.validate().unwrap_err().0.contains(expected));
    }
    let mut bundle = sample();
    bundle.platform_overrides.insert(
        Platform::AndroidTv,
        BTreeMap::from([("color.accent".into(), token("color", json!("red")))]),
    );
    assert!(bundle.resolve(Platform::Desktop).is_ok());
    assert!(bundle.validate().unwrap_err().0.contains("#RRGGBB"));
}

#[test]
fn rejection_preserves_current_snapshot_and_revision_cannot_be_reused() {
    let dir = tempfile::tempdir().unwrap();
    let bundle = sample();
    let manifest = manifest(&bundle);
    let current = publish(dir.path(), &bundle, &manifest, &[]).unwrap();
    let before = std::fs::read(dir.path().join("current.json")).unwrap();
    assert_eq!(
        publish(dir.path(), &bundle, &manifest, &[]).unwrap(),
        current
    );
    let mut invalid = bundle.clone();
    invalid
        .tokens
        .insert("color.accent".into(), token("color", json!("not-a-color")));
    assert!(publish(dir.path(), &invalid, &manifest, &[]).is_err());
    assert_eq!(
        std::fs::read(dir.path().join("current.json")).unwrap(),
        before
    );
    invalid
        .tokens
        .insert("color.accent".into(), token("color", json!("#FFFFFF")));
    assert!(
        publish(dir.path(), &invalid, &manifest, &[])
            .unwrap_err()
            .0
            .contains("new revision")
    );
    assert_eq!(
        std::fs::read(dir.path().join("current.json")).unwrap(),
        before
    );
    for platform in Platform::ALL {
        assert_eq!(
            PublishedDesign::load(dir.path(), platform).unwrap().bundle,
            bundle.resolve(platform).unwrap()
        );
    }
}

#[test]
fn published_reader_rejects_stale_or_modified_exports() {
    let dir = tempfile::tempdir().unwrap();
    let bundle = sample();
    publish(dir.path(), &bundle, &manifest(&bundle), &[]).unwrap();
    let file = dir.path().join("snapshots/study-001/desktop.json");
    let mut resolved = bundle.resolve(Platform::Desktop).unwrap();
    resolved.revision = "stale".into();
    std::fs::write(&file, serde_json::to_vec(&resolved).unwrap()).unwrap();
    assert!(
        PublishedDesign::load(dir.path(), Platform::Desktop)
            .unwrap_err()
            .0
            .contains("stale")
    );
    resolved.revision = bundle.revision;
    resolved.dimensions.insert("poster.width".into(), 1.0);
    std::fs::write(&file, serde_json::to_vec(&resolved).unwrap()).unwrap();
    assert!(
        PublishedDesign::load(dir.path(), Platform::Desktop)
            .unwrap_err()
            .0
            .contains("does not match its source")
    );
}

#[test]
fn manifest_mapping_rejects_dangling_components_and_story_references() {
    let bundle = sample();
    let mut manifest = manifest(&bundle);
    manifest.component_ids.push("ferrex.poster".into());
    manifest.mappings.push(ComponentMapping {
        component_id: "missing".into(),
        penpot_object_id: None,
        native_paths: vec!["crates/example/poster.rs".into()],
        story_ids: vec![],
        fixture_ids: vec!["poster-default".into()],
        capture_paths: vec![],
        code_revision: "abc123".into(),
        boundary: None,
    });
    assert!(
        manifest
            .validate(&bundle, &[])
            .unwrap_err()
            .0
            .contains("undeclared component")
    );
    manifest.mappings[0].component_id = "ferrex.poster".into();
    manifest.mappings[0].story_ids.push("missing-story".into());
    assert!(
        manifest
            .validate(&bundle, &[])
            .unwrap_err()
            .0
            .contains("unknown story")
    );
    manifest.mappings[0].story_ids.clear();
    manifest.validate(&bundle, &[]).unwrap();
    manifest.bundle_revision = "old".into();
    assert!(
        manifest
            .validate(&bundle, &[])
            .unwrap_err()
            .0
            .contains("stale manifest")
    );
}

#[test]
fn story_graph_rejects_unknown_unreachable_or_ambiguous_states() {
    let mut story = StoryContract {
        schema_version: 1,
        id: "browse".into(),
        title: "Browse".into(),
        intent: "Find a title and inspect it before playing".into(),
        platforms: vec![Platform::Desktop],
        platform_inputs: BTreeMap::new(),
        initial_state: "browse".into(),
        states: vec![
            StoryState {
                id: "browse".into(),
                label: "Browse".into(),
                component_ids: vec!["ferrex.poster".into()],
                fixture: None,
            },
            StoryState {
                id: "detail".into(),
                label: "Detail".into(),
                component_ids: vec!["ferrex.detail".into()],
                fixture: None,
            },
        ],
        transitions: vec![StoryTransition {
            from: "browse".into(),
            event: "select".into(),
            to: "detail".into(),
            kind: None,
            reviewer_only: None,
            recovery: None,
            guard: None,
        }],
        acceptance: vec!["Returns to the prior poster focus".into()],
        recovery: vec![],
        authority_contract: BTreeMap::new(),
    };
    story.validate().unwrap();
    story.transitions[0].to = "missing".into();
    assert!(story.validate().unwrap_err().0.contains("unknown state"));
    story.transitions.clear();
    assert!(story.validate().unwrap_err().0.contains("unreachable"));
    story.transitions = vec![
        StoryTransition {
            from: "browse".into(),
            event: "select".into(),
            to: "detail".into(),
            kind: None,
            reviewer_only: None,
            recovery: None,
            guard: None,
        };
        2
    ];
    assert!(story.validate().unwrap_err().0.contains("ambiguous"));
}

/// Exercise the real publisher input, including exploratory stories. Dropping
/// their outcome annotations would make a successful preview look like real I/O.
#[test]
fn repository_package_publishes_without_losing_review_boundaries() {
    let root =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../design");
    let bundle = DesignBundle::load(root.join("tokens.json")).unwrap();
    let manifest = DesignManifest::load(root.join("manifest.json")).unwrap();
    let mut paths: Vec<_> = std::fs::read_dir(root.join("stories"))
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|path| path.extension().is_some_and(|ext| ext == "json"))
        .collect();
    paths.sort();
    let stories: Vec<_> = paths
        .iter()
        .map(|path| StoryContract::load(path).unwrap())
        .collect();
    let dir = tempfile::tempdir().unwrap();
    publish(dir.path(), &bundle, &manifest, &stories).unwrap();
    for platform in Platform::ALL {
        let loaded = PublishedDesign::load(dir.path(), platform).unwrap();
        assert_eq!(loaded.stories, stories);
        assert_eq!(loaded.manifest, manifest);
    }
    let index = stories
        .iter()
        .position(|story| story.id == "channel-acceptance-001")
        .unwrap();
    let original: serde_json::Value = serde_json::from_slice(
        &std::fs::read(root.join("stories/channel-acceptance-001.json"))
            .unwrap(),
    )
    .unwrap();
    assert_eq!(serde_json::to_value(&stories[index]).unwrap(), original);
    let before = std::fs::read(dir.path().join("current.json")).unwrap();
    let mut invalid = stories.clone();
    let outcome = invalid[index]
        .transitions
        .iter_mut()
        .find(|edge| edge.kind == Some(StoryTransitionKind::ReviewerOutcome))
        .unwrap();
    outcome.reviewer_only = Some(false);
    assert!(
        publish(dir.path(), &bundle, &manifest, &invalid)
            .unwrap_err()
            .0
            .contains("reviewer_only")
    );
    assert_eq!(
        std::fs::read(dir.path().join("current.json")).unwrap(),
        before
    );

    let mut unknown = original;
    unknown["transitions"][0]["silent_backend_write"] = json!(true);
    assert!(serde_json::from_value::<StoryContract>(unknown).is_err());
    let mut empty_authority = stories[index].clone();
    empty_authority
        .authority_contract
        .insert("save".into(), vec![" ".into()]);
    assert!(
        empty_authority
            .validate()
            .unwrap_err()
            .0
            .contains("nonempty rules")
    );
}

#[test]
fn shared_overlay_returns_require_disjoint_actual_callers() {
    let mut story: StoryContract = serde_json::from_value(json!({
        "schema_version":1,"id":"returns","title":"Caller returns",
        "platforms":["desktop"],"initial_state":"browse",
        "states":[
            {"id":"browse","label":"Browse","component_ids":[]},
            {"id":"collection","label":"Collection","component_ids":[]},
            {"id":"detail","label":"Detail","component_ids":[]}
        ],
        "transitions":[
            {"from":"browse","event":"Collection","to":"collection"},
            {"from":"browse","event":"Inspect","to":"detail"},
            {"from":"collection","event":"Inspect","to":"detail"},
            {"from":"detail","event":"Close","to":"browse","guard":{"history_previous_state":"browse"}},
            {"from":"detail","event":"Close","to":"collection","guard":{"history_previous_state":"collection"}}
        ],
        "acceptance":["Close restores only the immediate caller"]
    })).unwrap();
    story.validate().unwrap();
    let good = story.clone();
    story.transitions[4].guard = None;
    assert!(story.validate().unwrap_err().0.contains("ambiguous"));
    story = good.clone();
    story.transitions[4]
        .guard
        .as_mut()
        .unwrap()
        .history_previous_state = "browse".into();
    assert!(story.validate().unwrap_err().0.contains("target state"));
    story = good;
    story.transitions.remove(2);
    assert!(
        story
            .validate()
            .unwrap_err()
            .0
            .contains("entry from caller")
    );
}
