use super::store::{Commit, Fault, Hue, Publication, Store};
use super::*;
use ferrex_design::background::{
    CanonicalSource, Progress, StructureJob, StructureRecipe,
};
use std::{
    num::NonZeroU16,
    sync::atomic::Ordering,
    sync::{Arc, OnceLock},
};
use uuid::Uuid;

pub(crate) fn fixture() -> (Arc<Source>, Arc<Pair>) {
    static FIXTURE: OnceLock<(Arc<Source>, Arc<Pair>)> = OnceLock::new();
    FIXTURE
        .get_or_init(|| {
            let budget = Budget::default();
            let mut lease = budget.reserve(10 * 1024 * 1024).unwrap();
            let mut job = StructureJob::new(
                &StructureRecipe::new(DEFAULT_SEED),
                CanonicalSource::bundled(),
            )
            .unwrap();
            while job.advance(NonZeroU16::new(64).unwrap()).unwrap()
                != Progress::Complete
            {}
            let pixels = job.finish().unwrap();
            lease.shrink(kernel::RGBA_BYTES);
            (
                Arc::new(Source {
                    pixels,
                    _lease: lease,
                }),
                Pair::decode_default(&budget).unwrap(),
            )
        })
        .clone()
}
fn intent() -> Commit {
    let (source, pair) = fixture();
    Commit {
        operation: Uuid::new_v4(),
        expected_revision: 0,
        source,
        pair,
    }
}
#[test]
fn real_files_publish_restore_and_independent_hue() {
    let temp = tempfile::tempdir().unwrap();
    let store = Store::new(temp.path().into(), Budget::default());
    let intent = intent();
    store
        .save_hue(Hue {
            schema: 1,
            revision: 7,
            turn: 27307,
        })
        .unwrap();
    let Publication::Committed(saved) = store.commit(&intent) else {
        panic!("publication")
    };
    drop(store);
    let reopened = Store::new(temp.path().into(), Budget::default())
        .restore()
        .unwrap();
    assert_eq!(reopened.selection.unwrap(), saved);
    assert_eq!(reopened.hue.turn, 27307);
    assert_eq!(
        reopened.source.unwrap().pixels.sha256(),
        intent.source.pixels.sha256()
    );
    assert_eq!(
        reopened.pair.unwrap().normal_sha256,
        intent.pair.normal_sha256
    );
}
#[test]
fn prepublication_failure_preserves_previous_manifest_and_retry_identity() {
    let temp = tempfile::tempdir().unwrap();
    let mut store = Store::new(temp.path().into(), Budget::default());
    let intent = intent();
    store.fault = Some(Fault::BeforeRename);
    assert!(matches!(
        store.commit(&intent),
        Publication::NotPublished(_)
    ));
    assert!(!temp.path().join("selection.json").exists());
    store.fault = None;
    let Publication::Committed(saved) = store.commit(&intent) else {
        panic!("retry")
    };
    assert_eq!(saved.operation, intent.operation);
    assert_eq!(saved.revision, 1);
}
#[test]
fn rename_then_sync_failure_reconciles_exact_published_operation() {
    let temp = tempfile::tempdir().unwrap();
    let mut store = Store::new(temp.path().into(), Budget::default());
    let intent = intent();
    store.fault = Some(Fault::AfterRename);
    let Publication::Committed(saved) = store.commit(&intent) else {
        panic!("readback must reconcile")
    };
    assert_eq!(saved.operation, intent.operation);
    assert_eq!(saved.revision, 1);
}
#[test]
fn unresolved_publication_restart_and_same_operation_retry_do_not_reroll() {
    let temp = tempfile::tempdir().unwrap();
    let mut store = Store::new(temp.path().into(), Budget::default());
    let intent = intent();
    store.fault = Some(Fault::ReconcileSync);
    assert!(matches!(store.commit(&intent), Publication::Uncertain(_)));
    let bytes = std::fs::read(temp.path().join("selection.json")).unwrap();
    drop(store);
    let store = Store::new(temp.path().into(), Budget::default());
    assert_eq!(
        store.restore().unwrap().pending.unwrap().operation,
        intent.operation
    );
    let Publication::Committed(saved) = store.commit(&intent) else {
        panic!("same operation finalizes")
    };
    assert_eq!(saved.revision, 1);
    assert_eq!(saved.structure, *intent.source.pixels.recipe());
    assert_eq!(
        bytes,
        std::fs::read(temp.path().join("selection.json")).unwrap()
    );
}
#[test]
fn missing_raw_retains_verified_images_and_unsupported_recipe_is_preserved() {
    let temp = tempfile::tempdir().unwrap();
    let store = Store::new(temp.path().into(), Budget::default());
    let intent = intent();
    let Publication::Committed(mut saved) = store.commit(&intent) else {
        panic!()
    };
    std::fs::remove_file(
        temp.path()
            .join("objects")
            .join(format!("{}.rgba", saved.transported)),
    )
    .unwrap();
    let restored = store.restore().unwrap();
    assert!(restored.source.is_none());
    assert!(restored.pair.is_some());
    saved.structure.algorithm = "historical-unknown-v0".into();
    let bytes = serde_json::to_vec(&saved).unwrap();
    std::fs::write(temp.path().join("selection.json"), &bytes).unwrap();
    let restored = store.restore().unwrap();
    assert!(restored.source.is_none());
    assert!(restored.pair.is_some());
    let mut next = intent.clone();
    next.operation = Uuid::new_v4();
    next.expected_revision = 1;
    assert!(matches!(store.commit(&next), Publication::NotPublished(_)));
    assert_eq!(
        std::fs::read(temp.path().join("selection.json")).unwrap(),
        bytes
    );
}
#[test]
fn quota_preflight_does_not_evict_selected_objects() {
    let temp = tempfile::tempdir().unwrap();
    let store = Store::new(temp.path().into(), Budget::default());
    let intent = intent();
    assert!(matches!(store.commit(&intent), Publication::Committed(_)));
    let record = std::fs::read(temp.path().join("selection.json")).unwrap();
    let junk =
        std::fs::File::create(temp.path().join("objects/unowned-version-data"))
            .unwrap();
    junk.set_len(64 * 1024 * 1024).unwrap();
    assert!(
        store
            .save_hue(Hue {
                schema: 1,
                revision: 1,
                turn: 1
            })
            .is_err()
    );
    assert_eq!(
        std::fs::read(temp.path().join("selection.json")).unwrap(),
        record
    );
    assert!(store.restore().unwrap().source.is_some());
}
#[test]
fn corrupted_pixel_cache_is_rejected_without_manifest_rewrite() {
    let temp = tempfile::tempdir().unwrap();
    let store = Store::new(temp.path().into(), Budget::default());
    let intent = intent();
    assert!(matches!(store.commit(&intent), Publication::Committed(_)));
    let path = temp
        .path()
        .join("objects")
        .join(format!("{}.rgba", intent.pair.normal_sha256));
    use std::io::Write;
    std::fs::OpenOptions::new()
        .write(true)
        .open(path)
        .unwrap()
        .write_all(&[0])
        .unwrap();
    assert!(store.restore().is_err());
    assert!(temp.path().join("selection.json").exists());
}

#[tokio::test]
async fn worker_coalesces_both_targets_and_cancel_preserves_selected_recolor() {
    use super::worker::*;
    let temp = tempfile::tempdir().unwrap();
    let scope = Uuid::new_v4();
    let worker = Worker::start(temp.path().into(), scope);
    let Event::Restored {
        source: Some(source),
        ..
    } = tokio::time::timeout(
        std::time::Duration::from_secs(30),
        worker.receive(),
    )
    .await
    .unwrap()
    .unwrap()
    else {
        panic!("restore")
    };
    let fence = |pattern, hue, turn| Fence {
        scope,
        selection: 0,
        pattern,
        hue,
        structure: source.pixels.recipe().identity_sha256().unwrap(),
        material: kernel::MaterialRecipe::new(turn).identity_sha256().unwrap(),
    };
    for revision in 1..=30 {
        for target in [Target::Selected, Target::Candidate] {
            worker.material(MaterialRequest {
                target,
                fence: fence(
                    if target == Target::Selected { 0 } else { 1 },
                    revision,
                    revision as u16,
                ),
                source: source.clone(),
                material: kernel::MaterialRecipe::new(revision as u16),
            });
        }
    }
    let mut selected = false;
    let mut candidate = false;
    while !selected || !candidate {
        if let Event::Material {
            target,
            fence,
            pair,
            ..
        } = tokio::time::timeout(
            std::time::Duration::from_secs(20),
            worker.receive(),
        )
        .await
        .unwrap()
        .unwrap()
        {
            if fence.hue == 30 {
                assert_eq!(pair.material.hue_turn_u16, 30);
                match target {
                    Target::Selected => selected = true,
                    Target::Candidate => candidate = true,
                }
            }
        }
    }
    worker.material(MaterialRequest {
        target: Target::Selected,
        fence: fence(0, 31, 14564),
        source: source.clone(),
        material: kernel::MaterialRecipe::new(14564),
    });
    worker.material(MaterialRequest {
        target: Target::Candidate,
        fence: fence(1, 31, 14564),
        source: source.clone(),
        material: kernel::MaterialRecipe::new(14564),
    });
    worker.cancel_candidate();
    loop {
        let event = tokio::time::timeout(
            std::time::Duration::from_secs(20),
            worker.receive(),
        )
        .await
        .unwrap()
        .unwrap();
        if let Event::Material {
            target: Target::Selected,
            fence,
            pair,
            ..
        } = event
        {
            if fence.hue == 31 {
                assert_eq!(pair.material.hue_turn_u16, 14564);
                break;
            }
        }
    }
    assert!(worker.budget().peak() <= CPU_LIMIT);
    assert!(worker.metrics().material_starts.load(Ordering::Relaxed) < 30);
}
#[tokio::test]
async fn worker_pattern_cancel_stops_active_flow_and_next_recipe_is_exact() {
    use super::worker::*;
    let temp = tempfile::tempdir().unwrap();
    let scope = Uuid::new_v4();
    let worker = Worker::start(temp.path().into(), scope);
    worker.receive().await.unwrap();
    let recipe = StructureRecipe::new(23);
    let fence = Fence {
        scope,
        selection: 0,
        pattern: 1,
        hue: 0,
        structure: recipe.identity_sha256().unwrap(),
        material: kernel::MaterialRecipe::new(0).identity_sha256().unwrap(),
    };
    worker.pattern(PatternRequest {
        target: Target::Candidate,
        fence: fence.clone(),
        recipe,
        expected: None,
    });
    tokio::time::sleep(std::time::Duration::from_millis(25)).await;
    worker.cancel_candidate();
    let recipe = StructureRecipe::new(71);
    let mut fence = fence;
    fence.pattern = 2;
    fence.structure = recipe.identity_sha256().unwrap();
    worker.pattern(PatternRequest {
        target: Target::Candidate,
        fence,
        recipe: recipe.clone(),
        expected: None,
    });
    loop {
        if let Event::Source { source, fence, .. } = tokio::time::timeout(
            std::time::Duration::from_secs(20),
            worker.receive(),
        )
        .await
        .unwrap()
        .unwrap()
        {
            assert_eq!(fence.pattern, 2);
            assert_eq!(source.pixels.recipe(), &recipe);
            break;
        }
    }
    assert!(worker.metrics().cancelled.load(Ordering::Relaxed) >= 1);
    assert!(worker.budget().peak() <= CPU_LIMIT);
}

#[test]
fn renderer_handle_clones_keep_pixel_residency_counted_after_controller_drop() {
    let budget = Budget::default();
    let baseline = budget.live();
    let pair = Pair::decode_default(&budget).unwrap();
    let handle = pair.normal.clone();
    let live = budget.live();
    assert_eq!(live - baseline, 2 * kernel::RGBA_BYTES);
    drop(pair);
    assert_eq!(budget.live(), baseline + kernel::RGBA_BYTES);
    drop(handle);
    assert_eq!(budget.live(), baseline);
}

#[test]
fn crash_writer_child() {
    let Some(root) = std::env::var_os("FERREX_BACKGROUND_CRASH_ROOT") else {
        return;
    };
    let mut store = Store::new(root.into(), Budget::default());
    store.fault = Some(
        if std::env::var("FERREX_BACKGROUND_CRASH_POINT").unwrap() == "before" {
            Fault::CrashBeforeRename
        } else {
            Fault::CrashAfterRename
        },
    );
    let mut commit = intent();
    commit.operation = Uuid::parse_str(
        &std::env::var("FERREX_BACKGROUND_CRASH_OPERATION").unwrap(),
    )
    .unwrap();
    let _ = store.commit(&commit);
    panic!("crash hook must exit the process")
}
#[test]
fn actual_process_exit_before_and_after_rename_restores_atomic_selection() {
    for (point, code) in [("before", 85), ("after", 86)] {
        let temp = tempfile::tempdir().unwrap();
        let store = Store::new(temp.path().into(), Budget::default());
        store
            .save_hue(Hue {
                schema: 1,
                revision: 2,
                turn: 14564,
            })
            .unwrap();
        let commit = intent();
        let output =
            std::process::Command::new(std::env::current_exe().unwrap())
                .args([
                    "--exact",
                    "infra::background::tests::crash_writer_child",
                    "--nocapture",
                ])
                .env("FERREX_BACKGROUND_CRASH_ROOT", temp.path())
                .env("FERREX_BACKGROUND_CRASH_POINT", point)
                .env(
                    "FERREX_BACKGROUND_CRASH_OPERATION",
                    commit.operation.to_string(),
                )
                .output()
                .unwrap();
        assert_eq!(
            output.status.code(),
            Some(code),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        let restored = store.restore().unwrap();
        assert_eq!(restored.hue.turn, 14564);
        assert_eq!(restored.selection.as_ref().unwrap().revision, 0);
        let pending = restored.pending.unwrap();
        assert_eq!(pending.operation, commit.operation);
        assert_eq!(
            pending.source.pixels.sha256(),
            commit.source.pixels.sha256()
        );
        assert!(restored.pair.is_some());
        assert!(restored.source.is_some());
        let Publication::Committed(record) = store.commit(&commit) else {
            panic!("exact operation retry")
        };
        assert_eq!(record.operation, commit.operation);
        assert_eq!(record.revision, 1);
    }
}
#[tokio::test]
async fn ui_handoff_blocks_next_numerical_job_until_previous_result_is_released()
 {
    use super::worker::*;
    let temp = tempfile::tempdir().unwrap();
    let scope = Uuid::new_v4();
    let worker = Worker::start(temp.path().into(), scope);
    let Event::Restored {
        source: Some(source),
        ..
    } = worker.receive().await.unwrap()
    else {
        panic!()
    };
    for target in [Target::Selected, Target::Candidate] {
        let fence = Fence {
            scope,
            selection: 0,
            pattern: if target == Target::Candidate { 1 } else { 0 },
            hue: 1,
            structure: source.pixels.recipe().identity_sha256().unwrap(),
            material: kernel::MaterialRecipe::new(0).identity_sha256().unwrap(),
        };
        worker.material(MaterialRequest {
            target,
            fence,
            source: source.clone(),
            material: kernel::MaterialRecipe::new(0),
        });
    }
    let event = worker.receive_without_ack().await.unwrap();
    assert!(matches!(
        event,
        Event::Material {
            target: Target::Selected,
            ..
        }
    ));
    tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    assert_eq!(worker.metrics().material_starts.load(Ordering::Relaxed), 1);
    drop(event);
    worker.acknowledge();
    assert!(matches!(
        worker.receive().await.unwrap(),
        Event::Material {
            target: Target::Candidate,
            ..
        }
    ));
    assert!(worker.budget().peak() <= CPU_LIMIT);
}

#[test]
fn unresolved_attempt_pins_both_previews_and_restart_does_not_finalize_or_restore_old_hue()
 {
    let temp = tempfile::tempdir().unwrap();
    let budget = Budget::default();
    let (source, blue) = fixture();
    let mut job = ferrex_design::background::MaterialJob::new(
        &source.pixels,
        &kernel::MaterialRecipe::new(14564),
    )
    .unwrap();
    let lease = budget.reserve(2 * kernel::RGBA_BYTES).unwrap();
    while job.advance(NonZeroU16::new(64).unwrap()).unwrap()
        != Progress::Complete
    {}
    let (normal, reduced) = job.finish().unwrap().into_rgba();
    let violet = Pair::from_pixels(
        normal,
        reduced,
        kernel::MaterialRecipe::new(14564),
        lease,
    )
    .unwrap();
    let mut store = Store::new(temp.path().into(), budget.clone());
    let previous = super::store::Preview {
        source: source.clone(),
        pair: blue.clone(),
    };
    let commit = Commit {
        operation: Uuid::new_v4(),
        expected_revision: 0,
        source,
        pair: violet,
    };
    store.fault = Some(Fault::ReconcileSync);
    assert!(matches!(
        store.commit_preview(&commit, &previous),
        Publication::Uncertain(_)
    ));
    store
        .save_hue(Hue {
            schema: 1,
            revision: 4,
            turn: 27307,
        })
        .unwrap();
    let manifest = std::fs::read(temp.path().join("selection.json")).unwrap();
    let attempt = std::fs::read(temp.path().join("publication.json")).unwrap();
    // A cache write invokes collection; unresolved previous/candidate objects
    // remain pinned even though the visible manifest has the candidate.
    store.cache(1, &commit.source, &commit.pair).unwrap_err();
    store.fault = None;
    store.cache(1, &commit.source, &commit.pair).unwrap();
    let restored = store.restore().unwrap();
    assert_eq!(restored.hue.turn, 27307);
    assert_eq!(
        restored.pair.as_ref().unwrap().normal_sha256,
        blue.normal_sha256
    );
    assert_eq!(
        restored.pending.as_ref().unwrap().operation,
        commit.operation
    );
    assert_eq!(
        restored.pending.as_ref().unwrap().pair.normal_sha256,
        commit.pair.normal_sha256
    );
    assert_eq!(
        std::fs::read(temp.path().join("selection.json")).unwrap(),
        manifest
    );
    assert_eq!(
        std::fs::read(temp.path().join("publication.json")).unwrap(),
        attempt
    );
    let Publication::Committed(saved) =
        store.commit_preview(restored.pending.as_ref().unwrap(), &previous)
    else {
        panic!("exact retry");
    };
    assert_eq!(saved.operation, commit.operation);
    assert_eq!(saved.revision, 1);
    assert_eq!(store.restore().unwrap().hue.turn, 27307);
    assert!(store.restore().unwrap().pending.is_none());
    assert!(budget.peak() <= CPU_LIMIT);
}
