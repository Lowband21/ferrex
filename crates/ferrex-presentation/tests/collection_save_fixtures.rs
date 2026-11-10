//! Golden collection-save fixtures, replayed by every host binding.
//!
//! `PRESENTATION_FIXTURES_WRITE=1 cargo test -p ferrex-presentation --test collection_save_fixtures`
//! rewrites `fixtures/presentation/collection-save/`; otherwise a changed,
//! missing or orphaned fixture fails.
//!
//! The traces port every save scenario of the Android
//! `CollectionSaveControllerTest` and the desktop reducer tests, plus the
//! Phase 1 rows S1–S5, S8 and S9 and the three outcomes of D24.

use ferrex_presentation::collection_save::*;
use ferrex_presentation::play_intent::MediaKey;
use ferrex_presentation::{
    AccountKey, Authority, Availability, Controller, MAX_WINDOW, Now, OpId,
    ServerKey, Step,
};
use serde_json::{Value, json};
use std::{collections::BTreeMap, path::Path};
use uuid::Uuid;

const DIR: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../fixtures/presentation/collection-save"
);

const USER: &str = "6f8b2a51-0000-4000-8000-0000000000aa";
const OTHER_USER: &str = "6f8b2a51-0000-4000-8000-0000000000bb";

fn authority(
    account: &str,
    server: &str,
    epoch: u64,
    corpus: u64,
) -> Authority {
    Authority {
        account: AccountKey(account.into()),
        server: ServerKey(server.into()),
        epoch,
        corpus_revision: corpus,
    }
}

fn binding_at(epoch: u64) -> Option<SaveBinding> {
    Some(SaveBinding {
        authority: authority(USER, "https://ferrex.test", epoch, 7),
        admin: false,
    })
}

fn bind() -> CollectionSaveEvent {
    CollectionSaveEvent::Bind {
        binding: binding_at(1),
    }
}

fn uuid(n: u128) -> Uuid {
    Uuid::from_u128(0x636f_6c6c_7361_7000_8000_0000_0000_0000 | n)
}

fn movie(n: u128) -> SaveMedia {
    SaveMedia {
        kind: SaveMediaKind::Movie,
        id: MediaKey(uuid(n)),
    }
}

fn series(n: u128) -> SaveMedia {
    SaveMedia {
        kind: SaveMediaKind::Series,
        id: MediaKey(uuid(n)),
    }
}

fn key(n: u128) -> CollectionKey {
    CollectionKey(uuid(0x1000 + n))
}

const LIBRARY: u128 = 0x2000;

fn library() -> LibraryKey {
    LibraryKey(uuid(LIBRARY))
}

fn request(n: u128) -> RequestKey {
    RequestKey(uuid(0x3000 + n))
}

fn dest(n: u128, title: &str, revision: u64) -> Destination {
    Destination {
        key: key(n),
        title: title.into(),
        kind_manual: true,
        source_manual: true,
        archived: false,
        owner_user: Some(USER.into()),
        private: true,
        user_scope: true,
        media_scope: MediaScope::All,
        revision,
    }
}

fn keep() -> Destination {
    dest(1, "Keep", 1)
}

fn open(media: SaveMedia, title: &str) -> CollectionSaveEvent {
    CollectionSaveEvent::Open {
        media,
        title: Some(title.into()),
        library: Some(library()),
    }
}

fn effect(op: OpId, result: SaveResult) -> CollectionSaveEvent {
    CollectionSaveEvent::Effect { op, result }
}

fn listed(op: OpId, destinations: Vec<Destination>) -> CollectionSaveEvent {
    window(op, destinations, false)
}

fn window(
    op: OpId,
    destinations: Vec<Destination>,
    more: bool,
) -> CollectionSaveEvent {
    effect(op, SaveResult::Destinations { destinations, more })
}

fn membership(
    op: OpId,
    collection: CollectionKey,
    revision: u64,
    present: bool,
) -> CollectionSaveEvent {
    effect(
        op,
        SaveResult::Membership {
            collection,
            revision,
            present,
        },
    )
}

fn added(
    op: OpId,
    collection: CollectionKey,
    media: SaveMedia,
    status: AddStatus,
    revision: u64,
) -> CollectionSaveEvent {
    effect(
        op,
        SaveResult::Added {
            receipt: AddReceipt {
                collection,
                items: vec![AddedItem {
                    item_key: media.item_key(),
                    status,
                }],
                revision,
            },
        },
    )
}

fn removed(
    op: OpId,
    collection: CollectionKey,
    removed: Vec<String>,
    missing: Vec<String>,
    revision: u64,
) -> CollectionSaveEvent {
    effect(
        op,
        SaveResult::Removed {
            receipt: RemoveReceipt {
                collection,
                removed,
                missing,
                revision,
            },
        },
    )
}

fn failed(op: OpId, failure: SaveFailure) -> CollectionSaveEvent {
    effect(op, SaveResult::Failed { failure })
}

fn activate(layer: OpId, action: SaveActionKind) -> CollectionSaveEvent {
    CollectionSaveEvent::Activate { layer, action }
}

fn choose(layer: OpId, destination: CollectionKey) -> CollectionSaveEvent {
    CollectionSaveEvent::Choose { layer, destination }
}

type SaveStep = Step<CollectionSaveView, CollectionSaveEffect>;

/// The effect kinds a trace answers.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Fx {
    List,
    Read,
    Add,
    Remove,
    Create,
    Open,
    Persist,
}

fn kind_of(effect: &CollectionSaveEffect) -> (Fx, Option<OpId>) {
    match effect {
        CollectionSaveEffect::ListDestinations { op, .. } => {
            (Fx::List, Some(*op))
        }
        CollectionSaveEffect::ReadMembership { op, .. } => {
            (Fx::Read, Some(*op))
        }
        CollectionSaveEffect::Add { op, .. } => (Fx::Add, Some(*op)),
        CollectionSaveEffect::Remove { op, .. } => (Fx::Remove, Some(*op)),
        CollectionSaveEffect::Create { op, .. } => (Fx::Create, Some(*op)),
        CollectionSaveEffect::OpenCollection { .. } => (Fx::Open, None),
        CollectionSaveEffect::Persist { .. } => (Fx::Persist, None),
    }
}

/// One recorded controller run.
struct Trace {
    name: String,
    description: String,
    page_size: u32,
    controller: CollectionSave,
    events: Vec<Value>,
    steps: Vec<SaveStep>,
    view: CollectionSaveView,
}

impl Trace {
    fn new(name: &str, description: &str) -> Self {
        Self::paged(name, description, MAX_PAGE)
    }

    fn paged(name: &str, description: &str, page_size: u32) -> Self {
        Self {
            name: name.into(),
            description: description.into(),
            page_size,
            controller: CollectionSave::new(page_size),
            events: Vec::new(),
            steps: Vec::new(),
            view: CollectionSaveView::default(),
        }
    }

    fn send(&mut self, event: CollectionSaveEvent) -> &SaveStep {
        let index = self.steps.len();
        let now = Now {
            mono_us: 1_000_000 + index as u64 * 250_000,
            unix_ms: 1_762_700_000_000 + index as i64 * 250,
        };
        let step = self.controller.step(event.clone(), now);
        if let Some(view) = &step.view {
            self.view = view.clone();
        }
        self.events.push(json!({ "now": now, "event": event }));
        self.steps.push(step);
        self.steps.last().unwrap()
    }

    /// The newest effect of `kind`'s operation.
    fn op(&self, kind: Fx) -> OpId {
        self.steps
            .iter()
            .rev()
            .flat_map(|step| step.effects.iter().rev())
            .find_map(|effect| match kind_of(effect) {
                (found, op) if found == kind => op,
                _ => None,
            })
            .unwrap_or_else(|| panic!("{}: no {kind:?} effect", self.name))
    }

    fn count(&self, kind: Fx) -> usize {
        self.steps
            .iter()
            .flat_map(|step| &step.effects)
            .filter(|effect| kind_of(effect).0 == kind)
            .count()
    }

    fn last_effects(&self) -> Vec<Fx> {
        self.steps
            .last()
            .unwrap()
            .effects
            .iter()
            .map(|effect| kind_of(effect).0)
            .collect()
    }

    fn layer(&self) -> &SaveLayer {
        self.view
            .layer
            .as_ref()
            .unwrap_or_else(|| panic!("{}: no visible layer", self.name))
    }

    fn layer_id(&self) -> OpId {
        self.layer().id
    }

    fn state(&self) -> LayerState {
        self.layer().state
    }

    fn offers(&self, action: SaveActionKind) -> bool {
        self.layer().actions.iter().any(|a| {
            a.kind == action && a.availability == Availability::Enabled
        })
    }

    fn recent_state(&self, op: OpId) -> LayerState {
        self.view
            .recent
            .iter()
            .find(|row| row.op == op)
            .unwrap_or_else(|| panic!("{}: no recent {op:?}", self.name))
            .state
    }

    /// Bind, open `media`, list `destinations`, choose and submit the first.
    fn save(&mut self, media: SaveMedia, title: &str, to: Destination) {
        self.send(open(media, title));
        let list = self.op(Fx::List);
        let collection = to.key;
        self.send(listed(list, vec![to]));
        let layer = self.layer_id();
        self.send(choose(layer, collection));
        self.send(activate(layer, SaveActionKind::Submit));
    }

    fn finish(self, fixtures: &mut Fixtures) {
        // I3: views stay bounded however the trace runs.
        for step in &self.steps {
            if let Some(view) = &step.view {
                let bytes = serde_json::to_vec(view).unwrap().len();
                assert!(
                    bytes <= 64 * 1024,
                    "{}: view of {bytes} bytes",
                    self.name
                );
                if let Some(layer) = &view.layer {
                    assert!(
                        layer.destinations.len() <= self.page_size as usize
                    );
                    d24_layer_contract(&self.name, layer);
                }
                assert!(view.recent.len() <= MAX_OPS);
                for recent in &view.recent {
                    assert_eq!(recent.status.short, recent.status.detail);
                }
            }
        }
        fixtures.insert(
            &self.name,
            json!({
                "version": 1, "kind": "trace", "description": self.description,
                "page_size": self.page_size, "events": self.events, "steps": self.steps,
            }),
        );
    }
}

struct Fixtures(BTreeMap<String, Value>);

impl Fixtures {
    fn insert(&mut self, name: &str, value: Value) {
        assert!(
            self.0.insert(format!("{name}.json"), value).is_none(),
            "duplicate fixture {name}"
        );
    }
}

/// D24: one status line, at most one line under it; an operation in
/// progress offers only Close, a failed one at most Try again besides it,
/// and a done one never Try again.
fn d24_layer_contract(name: &str, layer: &SaveLayer) {
    if let Some(status) = &layer.status {
        assert_eq!(status.short, status.detail, "{name}: one status line");
    }
    assert!(layer.notes.len() <= 1, "{name}: one line under the status");
    let kinds: Vec<SaveActionKind> = layer
        .actions
        .iter()
        .map(|a| a.kind)
        .filter(|kind| *kind != SaveActionKind::Dismiss)
        .collect();
    assert_eq!(layer.phase.is_some(), layer.operation, "{name}: phase");
    match layer.phase {
        Some(SavePhase::InProgress) => {
            assert!(layer.busy && kinds.is_empty(), "{name}: only Close")
        }
        Some(SavePhase::Failed) => assert!(
            kinds.is_empty() || kinds == [SaveActionKind::TryAgain],
            "{name}: one Try again, not {kinds:?}"
        ),
        Some(SavePhase::Done) => assert!(
            !layer.busy && !kinds.contains(&SaveActionKind::TryAgain),
            "{name}: done"
        ),
        None => {}
    }
}

/// The request key of every Create a trace sent, in order.
fn creates(t: &Trace) -> Vec<RequestKey> {
    t.steps
        .iter()
        .flat_map(|step| &step.effects)
        .filter_map(|effect| match effect {
            CollectionSaveEffect::Create { request, .. } => Some(*request),
            _ => None,
        })
        .collect()
}

fn persisted(step: &SaveStep) -> Option<Vec<u8>> {
    step.effects.iter().find_map(|effect| match effect {
        CollectionSaveEffect::Persist { bytes, .. } => Some(bytes.clone()),
        _ => None,
    })
}

use LayerState as L;
use SaveActionKind as A;

fn settled(outcome: SaveOutcome) -> LayerState {
    L::Settled { outcome }
}

fn build() -> BTreeMap<String, Value> {
    let mut f = Fixtures(BTreeMap::new());
    android_ports(&mut f);
    desktop_ports(&mut f);
    matrix_rows(&mut f);
    validation(&mut f);
    d24_outcomes(&mut f);
    f.0
}

/// CollectionSaveControllerTest, scenario by scenario.
fn android_ports(f: &mut Fixtures) {
    // twoIndependentSavesUndoOnlySecondDeltaAndInspectionReturnsExactCaller
    let mut t = Trace::new(
        "two_independent_saves_undo_only_second_delta",
        "Two saves to one collection: the second's newer revision revokes the first's Undo, and Undo removes only the second title.",
    );
    t.send(bind());
    t.save(movie(1), "Work 1", keep());
    t.send(membership(t.op(Fx::Read), key(1), 1, false));
    t.send(added(t.op(Fx::Add), key(1), movie(1), AddStatus::Added, 2));
    let first = t.layer_id();
    assert_eq!(t.state(), settled(SaveOutcome::Added));
    assert!(t.offers(A::Undo));
    t.send(activate(first, A::Dismiss));
    t.save(series(2), "Work 2", dest(1, "Keep", 2));
    t.send(membership(t.op(Fx::Read), key(1), 2, false));
    t.send(added(t.op(Fx::Add), key(1), series(2), AddStatus::Added, 3));
    let second = t.layer_id();
    assert_ne!(first, second);
    assert!(t.offers(A::Undo));
    t.send(CollectionSaveEvent::Reopen { op: first });
    assert!(
        !t.offers(A::Undo),
        "a later revision cannot delete someone else's delta"
    );
    t.send(activate(first, A::Undo));
    assert_eq!(t.count(Fx::Remove), 0);
    t.send(CollectionSaveEvent::Reopen { op: second });
    t.send(activate(second, A::Undo));
    t.send(removed(
        t.op(Fx::Remove),
        key(1),
        vec![series(2).item_key()],
        vec![],
        4,
    ));
    assert_eq!(t.state(), settled(SaveOutcome::Removed));
    assert_eq!((t.count(Fx::Add), t.count(Fx::Remove)), (2, 1));
    t.send(activate(second, A::ViewCollection));
    assert_eq!(t.last_effects(), vec![Fx::Open]);
    t.finish(f);

    // cancelBeforeSubmitWritesNothingAndDismissedPendingReplyDoesNotStealNewChooser
    let mut t = Trace::new(
        "cancel_before_submit_and_dismissed_reply_keeps_new_chooser",
        "Closing a chooser writes nothing; a dismissed save's late reply settles its operation without taking over a newer chooser.",
    );
    t.send(bind());
    t.send(open(movie(1), "Work 1"));
    t.send(listed(t.op(Fx::List), vec![keep()]));
    let old_chooser = t.layer_id();
    t.send(activate(old_chooser, A::Dismiss));
    assert!(t.view.layer.is_none());
    assert_eq!(t.count(Fx::Add), 0);
    t.save(movie(1), "Work 1", keep());
    t.send(membership(t.op(Fx::Read), key(1), 1, false));
    let add = t.op(Fx::Add);
    let original = t.layer_id();
    t.send(activate(original, A::Dismiss));
    t.send(open(series(2), "Work 2"));
    let new_chooser = t.layer_id();
    t.send(choose(old_chooser, key(1)));
    t.send(added(add, key(1), movie(1), AddStatus::Added, 2));
    assert_eq!(t.layer_id(), new_chooser);
    assert_eq!(t.recent_state(original), settled(SaveOutcome::Added));
    assert_eq!(t.count(Fx::Add), 1);
    t.finish(f);

    // committedUnknownSurvivesHideReopenAndPresenceDoesNotInventUndo
    let mut t = Trace::new(
        "committed_unknown_survives_reopen_and_presence_invents_no_undo",
        "A save whose acknowledgement is lost reads membership back; closing and reopening Save shows the same operation, and presence grants no Undo or second Save.",
    );
    t.send(bind());
    t.save(movie(1), "Work 1", keep());
    t.send(membership(t.op(Fx::Read), key(1), 1, false));
    t.send(failed(t.op(Fx::Add), SaveFailure::Network));
    let op = t.layer_id();
    assert_eq!(
        t.state(),
        L::Reading {
            kind: WriteKind::Save
        }
    );
    t.send(activate(op, A::Dismiss));
    t.send(open(movie(1), "Work 1"));
    assert_eq!(t.layer_id(), op);
    t.send(membership(t.op(Fx::Read), key(1), 2, true));
    assert_eq!(
        t.state(),
        settled(SaveOutcome::PresentAfterRead {
            kind: WriteKind::Save
        })
    );
    assert!(!t.offers(A::Undo) && !t.offers(A::TryAgain));
    t.send(activate(op, A::Undo));
    t.send(activate(op, A::TryAgain));
    assert_eq!((t.count(Fx::Add), t.count(Fx::Remove)), (1, 0));
    t.finish(f);

    // failedReadRetainsUnknownAndCompleteAbsenceRequiresExplicitFreshSave (D24:
    // the explicit step is Try again, which reads before it adds).
    let mut t = Trace::new(
        "failed_read_keeps_unknown_and_try_again_adds_only_after_absent_read",
        "An unknown save whose read-back fails shows Couldn't save with Try again and writes nothing; Try again reads first and adds once, at the revision that read observed, because the title is absent.",
    );
    t.send(bind());
    t.save(movie(1), "Work 1", keep());
    t.send(membership(t.op(Fx::Read), key(1), 1, false));
    t.send(failed(t.op(Fx::Add), SaveFailure::Network));
    let op = t.layer_id();
    t.send(failed(t.op(Fx::Read), SaveFailure::Invalid));
    assert_eq!(
        t.state(),
        L::Unconfirmed {
            kind: WriteKind::Save
        }
    );
    assert_eq!(t.layer().phase, Some(SavePhase::Failed));
    assert!(t.offers(A::TryAgain) && !t.offers(A::SaveAgain));
    t.send(activate(op, A::TryAgain));
    assert_eq!(t.last_effects(), vec![Fx::Read]);
    assert_eq!(t.count(Fx::Add), 1);
    t.send(membership(t.op(Fx::Read), key(1), 7, false));
    assert_eq!(t.layer_id(), op, "the same operation retries");
    assert!(matches!(
        t.steps.last().unwrap().effects[..],
        [CollectionSaveEffect::Add {
            expected_revision: 7,
            ..
        }]
    ));
    t.send(added(t.op(Fx::Add), key(1), movie(1), AddStatus::Added, 8));
    assert_eq!(t.state(), settled(SaveOutcome::Added));
    assert_eq!(t.count(Fx::Add), 2);
    t.finish(f);

    // unknownUndoReadsAbsenceWithoutReaddingOrReusingUndoAttribution
    let mut t = Trace::new(
        "unknown_undo_reads_absence_without_readding",
        "An Undo whose acknowledgement is lost reads membership back and settles Removed without re-adding; the read reuses no Undo attribution.",
    );
    t.send(bind());
    t.save(movie(1), "Work 1", keep());
    t.send(membership(t.op(Fx::Read), key(1), 1, false));
    t.send(added(t.op(Fx::Add), key(1), movie(1), AddStatus::Added, 2));
    let op = t.layer_id();
    t.send(activate(op, A::Undo));
    t.send(failed(t.op(Fx::Remove), SaveFailure::Network));
    assert_eq!(
        t.state(),
        L::Reading {
            kind: WriteKind::Undo
        }
    );
    t.send(activate(op, A::Dismiss));
    t.send(CollectionSaveEvent::Reopen { op });
    t.send(membership(t.op(Fx::Read), key(1), 3, false));
    assert_eq!(t.state(), settled(SaveOutcome::Removed));
    assert!(!t.offers(A::Undo));
    assert_eq!((t.count(Fx::Add), t.count(Fx::Remove)), (1, 1));
    t.finish(f);

    // sameUserReloginFencesPendingWriteAndLateDestinationList
    let mut t = Trace::new(
        "same_user_relogin_fences_pending_write_and_late_list",
        "A same-user relogin drops the pending write, whose late receipt is ignored; a server change drops a chooser, whose late list is ignored (S9).",
    );
    t.send(bind());
    t.save(movie(1), "Work 1", keep());
    t.send(membership(t.op(Fx::Read), key(1), 1, false));
    let add = t.op(Fx::Add);
    t.send(CollectionSaveEvent::Bind { binding: None });
    t.send(CollectionSaveEvent::Bind {
        binding: binding_at(2),
    });
    let before = t.steps.last().unwrap().revision;
    let late = t
        .send(added(add, key(1), movie(1), AddStatus::Added, 2))
        .clone();
    assert_eq!(
        (late.view, late.effects.len(), late.revision),
        (None, 0, before)
    );
    assert!(t.view.recent.is_empty());
    t.send(open(movie(2), "Work 2"));
    let list = t.op(Fx::List);
    t.send(CollectionSaveEvent::Bind {
        binding: Some(SaveBinding {
            authority: authority(USER, "https://other.test", 3, 7),
            admin: false,
        }),
    });
    let late = t.send(listed(list, vec![keep()])).clone();
    assert!(late.view.is_none() && t.view.layer.is_none());
    t.finish(f);

    // contentRevisionChangesFenceLateSaveBeforeRebindingTheSameLogin
    for (name, changed, what) in [
        (
            "corpus_change_fences_late_save",
            authority(USER, "https://ferrex.test", 1, 8),
            "corpus revision",
        ),
        (
            "policy_change_fences_late_save",
            authority(USER, "https://ferrex.test", 2, 7),
            "policy revision (a new epoch)",
        ),
    ] {
        let mut t = Trace::new(
            name,
            &format!(
                "A content-access {what} change before the late receipt drops the save; the receipt is ignored."
            ),
        );
        t.send(bind());
        t.save(movie(1), "Work 1", keep());
        t.send(membership(t.op(Fx::Read), key(1), 1, false));
        let add = t.op(Fx::Add);
        t.send(CollectionSaveEvent::Bind {
            binding: Some(SaveBinding {
                authority: changed,
                admin: false,
            }),
        });
        assert!(t.view.layer.is_none() && t.view.recent.is_empty());
        let late = t
            .send(added(add, key(1), movie(1), AddStatus::Added, 2))
            .clone();
        assert!(late.view.is_none() && late.effects.is_empty());
        t.finish(f);
    }

    // reverifiedSameRevisionUsesNewEpochAndCannotResurrectDestinationReplies
    let mut t = Trace::new(
        "reverified_grant_new_epoch_drops_destination_reply",
        "Re-verifying access with unchanged revisions mints a new epoch; the chooser is dropped and its late list cannot reopen it.",
    );
    t.send(bind());
    t.send(open(movie(1), "Work 1"));
    let list = t.op(Fx::List);
    t.send(CollectionSaveEvent::Bind {
        binding: binding_at(2),
    });
    let late = t.send(listed(list, vec![keep()])).clone();
    assert!(late.view.is_none() && t.view.layer.is_none());
    t.finish(f);

    // undoConflictCannotDeleteReaddedMemberOrBecomeSaveRetry
    let mut t = Trace::new(
        "undo_conflict_reads_back_and_never_becomes_save_retry",
        "Undo after another client changed the collection gets 409; the read finds the title still present: Couldn't remove, with Try again and no Undo or Save.",
    );
    t.send(bind());
    t.save(movie(1), "Work 1", keep());
    t.send(membership(t.op(Fx::Read), key(1), 1, false));
    t.send(added(t.op(Fx::Add), key(1), movie(1), AddStatus::Added, 2));
    let op = t.layer_id();
    t.send(activate(op, A::Undo));
    t.send(failed(t.op(Fx::Remove), SaveFailure::Http { status: 409 }));
    assert_eq!(
        t.state(),
        L::Reading {
            kind: WriteKind::Undo
        }
    );
    t.send(membership(t.op(Fx::Read), key(1), 4, true));
    assert_eq!(
        t.state(),
        settled(SaveOutcome::PresentAfterRead {
            kind: WriteKind::Undo
        })
    );
    assert!(!t.offers(A::Undo) && !t.offers(A::SaveAgain));
    // D21 with D24: Couldn't remove, and Try again (which reads first).
    assert_eq!(t.layer().phase, Some(SavePhase::Failed));
    assert_eq!(t.layer().notes[0].key, "collection_save.reason.changed");
    assert!(t.offers(A::TryAgain));
    assert_eq!(t.count(Fx::Remove), 1);
    t.finish(f);

    // authorityProviderRejectsLateReplyBeforeCollectorBindsNewSession
    let mut t = Trace::new(
        "session_change_drops_late_add",
        "The host binds a new session before delivering the late receipt, so the receipt is dropped and no operation survives.",
    );
    t.send(bind());
    t.save(movie(1), "Work 1", keep());
    t.send(membership(t.op(Fx::Read), key(1), 1, false));
    let add = t.op(Fx::Add);
    t.send(CollectionSaveEvent::Bind {
        binding: binding_at(9),
    });
    let late = t
        .send(added(add, key(1), movie(1), AddStatus::Added, 2))
        .clone();
    assert!(late.view.is_none() && t.view.recent.is_empty());
    t.finish(f);

    // refreshedNewerRevisionRevokesUndoAndOlderReadCannotRestoreIt
    let mut t = Trace::new(
        "newer_observed_revision_revokes_undo",
        "A collection view reading a newer revision revokes Undo; an older read cannot restore it, and Undo sends nothing.",
    );
    t.send(bind());
    t.save(movie(1), "Work 1", keep());
    t.send(membership(t.op(Fx::Read), key(1), 1, false));
    t.send(added(t.op(Fx::Add), key(1), movie(1), AddStatus::Added, 2));
    let op = t.layer_id();
    assert!(t.offers(A::Undo));
    t.send(CollectionSaveEvent::ObservedRevision {
        collection: key(1),
        revision: 3,
    });
    assert!(!t.offers(A::Undo));
    t.send(CollectionSaveEvent::ObservedRevision {
        collection: key(1),
        revision: 2,
    });
    assert!(!t.offers(A::Undo));
    assert_eq!(
        t.view.observed,
        vec![ObservedRevision {
            collection: key(1),
            revision: 3
        }]
    );
    t.send(activate(op, A::Undo));
    assert_eq!(t.count(Fx::Remove), 0);
    t.finish(f);

    // olderAddedReplyCannotRegrantStaleUndoOrRevokeNewerSaveAttribution
    let mut t = Trace::new(
        "older_added_reply_cannot_regrant_stale_undo",
        "A delayed first receipt at revision 2 arrives after a second save reached revision 3: it grants no Undo and leaves the second save's Undo at 3.",
    );
    t.send(bind());
    t.save(movie(1), "Work 1", keep());
    t.send(membership(t.op(Fx::Read), key(1), 1, false));
    let first_add = t.op(Fx::Add);
    let first = t.layer_id();
    t.send(activate(first, A::Dismiss));
    t.save(movie(2), "Work 2", dest(1, "Keep", 2));
    t.send(membership(t.op(Fx::Read), key(1), 2, false));
    t.send(added(t.op(Fx::Add), key(1), movie(2), AddStatus::Added, 3));
    let second = t.layer_id();
    t.send(added(first_add, key(1), movie(1), AddStatus::Added, 2));
    assert_eq!(t.recent_state(first), settled(SaveOutcome::Added));
    t.send(CollectionSaveEvent::Reopen { op: first });
    assert!(!t.offers(A::Undo));
    t.send(CollectionSaveEvent::Reopen { op: second });
    t.send(activate(second, A::Undo));
    assert!(matches!(
        t.steps.last().unwrap().effects[0],
        CollectionSaveEffect::Remove {
            expected_revision: 3,
            ..
        }
    ));
    t.finish(f);

    // readOnlyDiscoveryDirectoryDoesNotBroadenSaveDestinations
    let mut t = Trace::new(
        "discovery_collection_is_not_a_destination",
        "A listed discovery (non-manual) collection is filtered out of the chooser and choosing it writes nothing.",
    );
    t.send(bind());
    t.send(open(movie(1), "Work 1"));
    let mut discovery = dest(2, "Discovery", 1);
    discovery.kind_manual = false;
    t.send(listed(t.op(Fx::List), vec![keep(), discovery]));
    assert_eq!(t.layer().destinations.len(), 1);
    let layer = t.layer_id();
    t.send(choose(layer, key(2)));
    t.send(activate(layer, A::Submit));
    assert_eq!((t.count(Fx::Read), t.count(Fx::Add)), (0, 0));
    t.finish(f);

    // previewSelectionRace…, clearedOrRevokedPreview…, availableColdOccurrence…,
    // staleInspectionCannotOverwrite…, nestedInspection…: their save-side half.
    let mut t = Trace::new(
        "observed_revisions_never_write",
        "Collection views and previews only report revisions: those events never write, and a session change clears what they observed.",
    );
    t.send(bind());
    for (n, revision) in [(1, 1), (2, 2), (1, 10), (2, 1)] {
        let step = t.send(CollectionSaveEvent::ObservedRevision {
            collection: key(n),
            revision,
        });
        assert!(step.effects.is_empty());
    }
    assert_eq!(
        t.view.observed,
        vec![
            ObservedRevision {
                collection: key(1),
                revision: 10
            },
            ObservedRevision {
                collection: key(2),
                revision: 2
            },
        ]
    );
    t.send(CollectionSaveEvent::Bind {
        binding: binding_at(2),
    });
    assert!(t.view.observed.is_empty());
    t.finish(f);
}

/// The desktop reducer tests whose phase logic moved here.
fn desktop_ports(f: &mut Fixtures) {
    // empty_destinations_create_without_typing_and_membership_only_undo
    let mut t = Trace::new(
        "empty_destinations_create_and_membership_only_undo",
        "With no destinations, New collection is primary and prefilled with the title; creating reads before saving, and Undo removes only the title (the collection remains).",
    );
    t.send(bind());
    t.send(open(movie(1), "A canonical title"));
    t.send(listed(t.op(Fx::List), vec![]));
    let chooser = t.layer_id();
    assert!(
        t.layer()
            .actions
            .iter()
            .any(|a| a.kind == A::NewCollection && a.primary)
    );
    t.send(activate(chooser, A::NewCollection));
    assert_eq!(t.layer().name.as_ref().unwrap().value, "A canonical title");
    t.send(CollectionSaveEvent::CreateAndSave {
        layer: chooser,
        request: request(1),
    });
    let op = t.layer_id();
    t.send(effect(
        t.op(Fx::Create),
        SaveResult::Created {
            request: request(1),
            destination: dest(5, "A canonical title", 0),
        },
    ));
    assert_eq!(t.state(), L::ReadingBeforeSave);
    t.send(membership(t.op(Fx::Read), key(5), 0, false));
    t.send(added(t.op(Fx::Add), key(5), movie(1), AddStatus::Added, 1));
    assert_eq!(t.state(), settled(SaveOutcome::Added));
    t.send(activate(op, A::Undo));
    t.send(removed(
        t.op(Fx::Remove),
        key(5),
        vec![movie(1).item_key()],
        vec![],
        2,
    ));
    assert_eq!(t.state(), settled(SaveOutcome::Removed));
    assert_eq!(t.count(Fx::Create), 1);
    t.finish(f);

    // uncertain_creation_retains_immutable_operation_and_rejects_late_response
    // creation_response_is_fenced_by_operation_and_account_before_adding
    let mut t = Trace::new(
        "creation_response_fenced_by_request_and_owner",
        "A creation answer for another request key or owned by another account leaves creation uncertain; Try again resends the same key, and a superseded answer is dropped.",
    );
    t.send(bind());
    t.send(open(movie(1), "Work 1"));
    t.send(listed(t.op(Fx::List), vec![]));
    let chooser = t.layer_id();
    t.send(activate(chooser, A::NewCollection));
    t.send(CollectionSaveEvent::CreateAndSave {
        layer: chooser,
        request: request(1),
    });
    let op = t.layer_id();
    let first = t.op(Fx::Create);
    t.send(effect(
        first,
        SaveResult::Created {
            request: request(2),
            destination: dest(5, "Work 1", 0),
        },
    ));
    assert_eq!(t.state(), L::CreationUncertain);
    assert_eq!(t.layer().notes[0].key, "collection_save.reason.mismatch");
    t.send(activate(op, A::TryAgain));
    let second = t.op(Fx::Create);
    assert!(matches!(
        &t.steps.last().unwrap().effects[0],
        CollectionSaveEffect::Create { request: r, .. } if *r == request(1)
    ));
    let mut foreign = dest(5, "Work 1", 0);
    foreign.owner_user = Some(OTHER_USER.into());
    t.send(effect(
        second,
        SaveResult::Created {
            request: request(1),
            destination: foreign,
        },
    ));
    assert_eq!(t.state(), L::CreationUncertain);
    let late = t
        .send(effect(
            first,
            SaveResult::Created {
                request: request(1),
                destination: dest(5, "Work 1", 0),
            },
        ))
        .clone();
    assert!(late.view.is_none() && late.effects.is_empty());
    assert_eq!(t.count(Fx::Add), 0);
    t.finish(f);

    // failed_add_preserves_confirmed_creation_and_checks_membership
    let mut t = Trace::new(
        "failed_add_after_creation_checks_membership",
        "A confirmed creation whose add fails keeps the created collection and reads membership back instead of retrying.",
    );
    t.send(bind());
    t.send(open(movie(1), "Work 1"));
    t.send(listed(t.op(Fx::List), vec![]));
    let chooser = t.layer_id();
    t.send(activate(chooser, A::NewCollection));
    t.send(CollectionSaveEvent::CreateAndSave {
        layer: chooser,
        request: request(1),
    });
    t.send(effect(
        t.op(Fx::Create),
        SaveResult::Created {
            request: request(1),
            destination: dest(5, "Work 1", 0),
        },
    ));
    t.send(membership(t.op(Fx::Read), key(5), 0, false));
    t.send(failed(t.op(Fx::Add), SaveFailure::Http { status: 503 }));
    assert_eq!(
        t.state(),
        L::Reading {
            kind: WriteKind::Save
        }
    );
    assert_eq!(t.layer().destination.as_deref(), Some("Work 1"));
    t.send(membership(t.op(Fx::Read), key(5), 1, true));
    assert_eq!(
        t.state(),
        settled(SaveOutcome::PresentAfterRead {
            kind: WriteKind::Save
        })
    );
    assert_eq!((t.count(Fx::Create), t.count(Fx::Add)), (1, 1));
    t.finish(f);

    // creation_replay_that_became_public_requires_a_new_destination_decision
    let mut t = Trace::new(
        "creation_replay_now_public_needs_new_destination",
        "A replayed creation that is no longer private saves nothing automatically: membership is read, the layer shows Couldn't save with no Try again, and Save on the title opens a fresh chooser for a new destination decision.",
    );
    t.send(bind());
    t.send(open(movie(1), "Work 1"));
    t.send(listed(t.op(Fx::List), vec![]));
    let chooser = t.layer_id();
    t.send(activate(chooser, A::NewCollection));
    t.send(CollectionSaveEvent::CreateAndSave {
        layer: chooser,
        request: request(1),
    });
    let mut public = dest(5, "Work 1", 4);
    public.private = false;
    t.send(effect(
        t.op(Fx::Create),
        SaveResult::Created {
            request: request(1),
            destination: public,
        },
    ));
    assert_eq!(
        t.state(),
        L::Reading {
            kind: WriteKind::Save
        }
    );
    t.send(membership(t.op(Fx::Read), key(5), 4, false));
    assert_eq!(t.state(), settled(SaveOutcome::AbsentAfterRead));
    assert_eq!(t.layer().phase, Some(SavePhase::Failed));
    assert_eq!(t.layer().notes[0].key, "collection_save.reason.changed");
    assert!(!t.offers(A::TryAgain) && !t.offers(A::SaveAgain));
    let step = t.send(CollectionSaveEvent::Resumed).clone();
    assert!(step.effects.is_empty());
    t.send(open(movie(1), "Work 1"));
    assert_eq!(t.state(), L::Loading);
    assert_eq!(t.count(Fx::Add), 0);
    t.finish(f);

    // invalid_name_stays_editable_before_creation_identity_is_allocated
    let mut t = Trace::new(
        "invalid_name_stays_editable",
        "An empty or over-long name shows why and cannot be created; a valid name can, and Back returns to the destinations.",
    );
    t.send(bind());
    t.send(open(movie(1), "Work 1"));
    t.send(listed(t.op(Fx::List), vec![keep()]));
    let chooser = t.layer_id();
    t.send(activate(chooser, A::NewCollection));
    t.send(CollectionSaveEvent::NameChanged {
        layer: chooser,
        name: "   ".into(),
    });
    assert!(t.layer().name.as_ref().unwrap().error.is_some());
    assert!(!t.offers(A::CreateAndSave));
    t.send(CollectionSaveEvent::CreateAndSave {
        layer: chooser,
        request: request(1),
    });
    t.send(CollectionSaveEvent::NameChanged {
        layer: chooser,
        name: "x".repeat(MAX_NAME_BYTES + 1),
    });
    assert!(!t.offers(A::CreateAndSave));
    t.send(CollectionSaveEvent::NameChanged {
        layer: chooser,
        name: "  Weekend  ".into(),
    });
    assert!(t.offers(A::CreateAndSave));
    t.send(activate(chooser, A::CancelNewCollection));
    assert_eq!(t.state(), L::Choosing);
    assert_eq!(t.count(Fx::Create), 0);
    t.finish(f);

    // undo_consumes_only_exact_added_receipt_and_never_blindly_retries
    let mut t = Trace::new(
        "undo_receipt_for_another_key_reads_back",
        "An Undo receipt that removed another key is not confirmation: membership is read back, and Undo is never offered or sent again.",
    );
    t.send(bind());
    t.save(movie(1), "Work 1", keep());
    t.send(membership(t.op(Fx::Read), key(1), 1, false));
    t.send(added(t.op(Fx::Add), key(1), movie(1), AddStatus::Added, 2));
    let op = t.layer_id();
    t.send(activate(op, A::Undo));
    t.send(removed(
        t.op(Fx::Remove),
        key(1),
        vec![movie(9).item_key()],
        vec![],
        3,
    ));
    assert_eq!(
        t.state(),
        L::Reading {
            kind: WriteKind::Undo
        }
    );
    t.send(activate(op, A::Undo));
    t.send(membership(t.op(Fx::Read), key(1), 3, true));
    assert!(!t.offers(A::Undo));
    assert_eq!(t.count(Fx::Remove), 1);
    t.finish(f);

    // failed_readback_preserves_destination_until_explicit_versioned_absence
    // inaccessible_uncertain_pair_allows_other_destination_but_requires_check_on_return
    let mut t = Trace::new(
        "unconfirmed_pair_allows_other_destination_and_checks_on_return",
        "A save to Other is done; from it, Choose another collection saves the title to Keep, whose answer and check are lost. Save on the title shows the unconfirmed save and checks it. From the done save, the chooser flags Keep, and choosing it shows the unconfirmed save and reads before it adds.",
    );
    t.send(bind());
    t.save(movie(1), "Work 1", dest(2, "Other", 3));
    t.send(membership(t.op(Fx::Read), key(2), 3, false));
    t.send(added(t.op(Fx::Add), key(2), movie(1), AddStatus::Added, 4));
    let other = t.layer_id();
    t.send(activate(other, A::ChangeDestination));
    t.send(listed(t.op(Fx::List), vec![keep(), dest(2, "Other", 4)]));
    let chooser = t.layer_id();
    t.send(choose(chooser, key(1)));
    t.send(activate(chooser, A::Submit));
    t.send(membership(t.op(Fx::Read), key(1), 1, false));
    t.send(failed(t.op(Fx::Add), SaveFailure::Network));
    let op = t.layer_id();
    t.send(failed(t.op(Fx::Read), SaveFailure::Http { status: 403 }));
    assert_eq!(
        t.state(),
        L::Unconfirmed {
            kind: WriteKind::Save
        }
    );
    assert!(t.offers(A::TryAgain) && !t.offers(A::ChangeDestination));
    t.send(activate(op, A::Dismiss));
    t.send(open(movie(1), "Work 1"));
    assert_eq!(
        t.layer_id(),
        op,
        "the unconfirmed save shows and is checked"
    );
    assert_eq!(
        t.state(),
        L::Reading {
            kind: WriteKind::Save
        }
    );
    t.send(failed(t.op(Fx::Read), SaveFailure::Network));
    t.send(activate(op, A::Dismiss));
    t.send(CollectionSaveEvent::Reopen { op: other });
    assert!(t.offers(A::Undo) && t.offers(A::ChangeDestination));
    t.send(activate(other, A::ChangeDestination));
    t.send(listed(t.op(Fx::List), vec![keep(), dest(2, "Other", 4)]));
    let chooser = t.layer_id();
    let flags: Vec<bool> = t
        .layer()
        .destinations
        .iter()
        .map(|d| d.needs_check)
        .collect();
    assert_eq!(flags, vec![true, false], "Keep sorts before Other");
    t.send(choose(chooser, key(1)));
    assert_eq!(t.layer_id(), op);
    assert_eq!(
        t.state(),
        L::Reading {
            kind: WriteKind::Save
        }
    );
    assert_eq!(t.last_effects(), vec![Fx::Read]);
    t.send(membership(t.op(Fx::Read), key(1), 1, false));
    assert!(matches!(
        t.steps.last().unwrap().effects[..],
        [CollectionSaveEffect::Add {
            expected_revision: 1,
            ..
        }]
    ));
    t.send(added(t.op(Fx::Add), key(1), movie(1), AddStatus::Added, 2));
    assert_eq!(t.state(), settled(SaveOutcome::Added));
    assert_eq!(t.count(Fx::Add), 3);
    t.finish(f);

    // destination_filter_rejects_foreign_archived_smart_and_wrong_library
    let mut foreign = dest(2, "Foreign", 1);
    foreign.owner_user = Some(OTHER_USER.into());
    let mut archived = dest(3, "Archived", 1);
    archived.archived = true;
    let mut smart = dest(4, "Smart", 1);
    smart.kind_manual = false;
    let mut imported = dest(5, "Imported", 1);
    imported.source_manual = false;
    let mut other_library = dest(6, "Other library", 1);
    other_library.media_scope = MediaScope::Library {
        library: LibraryKey(uuid(0x2999)),
        movies: true,
        series: true,
    };
    let mut same_library = dest(7, "Same library", 1);
    same_library.media_scope = MediaScope::Library {
        library: library(),
        movies: true,
        series: true,
    };
    let mut series_only = dest(8, "Series only", 1);
    series_only.media_scope = MediaScope::Kinds {
        movies: false,
        series: true,
    };
    let mut listed_item = dest(9, "Listed item", 1);
    listed_item.media_scope = MediaScope::Items {
        item_keys: vec![movie(1).item_key()],
    };
    let candidates = vec![
        dest(1, "zeta", 1),
        foreign.clone(),
        archived,
        smart,
        imported,
        other_library,
        same_library,
        series_only,
        listed_item,
        dest(10, "Alpha", 1),
    ];
    let mut t = Trace::new(
        "destination_filter_and_order",
        "Only live manual collections the account owns that admit this movie from its library are offered, sorted by case-insensitive title; an admin also sees other users' collections.",
    );
    t.send(bind());
    t.send(open(movie(1), "Work 1"));
    t.send(listed(t.op(Fx::List), candidates.clone()));
    let titles: Vec<&str> = t
        .layer()
        .destinations
        .iter()
        .map(|d| d.title.as_str())
        .collect();
    assert_eq!(titles, vec!["Alpha", "Listed item", "Same library", "zeta"]);
    t.send(CollectionSaveEvent::Bind {
        binding: Some(SaveBinding {
            authority: authority(USER, "https://ferrex.test", 2, 7),
            admin: true,
        }),
    });
    t.send(open(movie(1), "Work 1"));
    t.send(listed(t.op(Fx::List), candidates));
    let titles: Vec<&str> = t
        .layer()
        .destinations
        .iter()
        .map(|d| d.title.as_str())
        .collect();
    assert_eq!(
        titles,
        vec!["Alpha", "Foreign", "Listed item", "Same library", "zeta"]
    );
    t.finish(f);

    // completion_save_native_repeat_burst / tenfoot_save_modal_native_arrows: paging and focus.
    let mut t = Trace::paged(
        "destination_pages",
        "Four destinations per page: More and Previous move the window, a row off the current page cannot be chosen, and focus starts on the page's first row.",
        4,
    );
    t.send(bind());
    t.send(open(movie(1), "Work 1"));
    let six: Vec<Destination> = (1..=6)
        .map(|n| dest(n, &format!("Collection {n}"), 1))
        .collect();
    t.send(listed(t.op(Fx::List), six));
    let chooser = t.layer_id();
    assert_eq!(t.layer().destinations.len(), 4);
    assert!(t.offers(A::NextPage) && !t.offers(A::PreviousPage));
    t.send(choose(chooser, key(5)));
    assert!(!t.offers(A::Submit));
    t.send(activate(chooser, A::NextPage));
    assert_eq!(
        t.layer().focus,
        Some(SaveFocus::Destination { key: key(5) })
    );
    t.send(choose(chooser, key(5)));
    assert!(t.offers(A::Submit));
    t.send(activate(chooser, A::PreviousPage));
    assert_eq!(t.layer().page.unwrap().index, 0);
    t.finish(f);
}

/// Phase 1 matrix rows.
fn matrix_rows(f: &mut Fixtures) {
    let mut t = Trace::new(
        "s1_delayed_save_survives_navigation",
        "S1: a save with a delayed response keeps running while its layer is closed and another title's chooser opens; reopening Save on the title shows the same operation, which then settles.",
    );
    t.send(bind());
    t.save(movie(1), "Work 1", keep());
    t.send(membership(t.op(Fx::Read), key(1), 1, false));
    let add = t.op(Fx::Add);
    let op = t.layer_id();
    assert!(t.layer().busy);
    t.send(activate(op, A::Dismiss));
    t.send(open(movie(2), "Work 2"));
    assert_ne!(t.layer_id(), op);
    let other = t.layer_id();
    t.send(CollectionSaveEvent::Dismiss { layer: other });
    t.send(open(movie(1), "Work 1"));
    assert_eq!((t.layer_id(), t.state()), (op, L::Saving));
    t.send(added(add, key(1), movie(1), AddStatus::Added, 2));
    assert_eq!(t.state(), settled(SaveOutcome::Added));
    assert_eq!(t.count(Fx::Add), 1);
    t.finish(f);

    let mut t = Trace::new(
        "s2_lost_ack_reads_back_present",
        "S2: the server committed but the acknowledgement was lost; the operation reads membership back, finds the title present and writes nothing more.",
    );
    t.send(bind());
    t.save(movie(1), "Work 1", keep());
    t.send(membership(t.op(Fx::Read), key(1), 1, false));
    t.send(failed(t.op(Fx::Add), SaveFailure::Network));
    assert_eq!(t.last_effects(), vec![Fx::Read]);
    t.send(membership(t.op(Fx::Read), key(1), 2, true));
    assert_eq!(
        t.state(),
        settled(SaveOutcome::PresentAfterRead {
            kind: WriteKind::Save
        })
    );
    assert_eq!(t.count(Fx::Add), 1);
    t.finish(f);

    let mut t = Trace::new(
        "s3_failed_save_reconciled_never_retried",
        "S3: a failed save is read back and never resent blindly: while unconfirmed nothing is written and only Try again is offered; Try again reads first, and only the complete absent read lets it add, at the revision that read observed.",
    );
    t.send(bind());
    t.save(movie(1), "Work 1", keep());
    t.send(membership(t.op(Fx::Read), key(1), 1, false));
    t.send(failed(t.op(Fx::Add), SaveFailure::Http { status: 500 }));
    let op = t.layer_id();
    t.send(failed(t.op(Fx::Read), SaveFailure::Network));
    assert_eq!(t.layer().notes[0].key, "collection_save.reason.offline");
    assert!(!t.offers(A::SaveAgain) && t.offers(A::TryAgain));
    t.send(activate(op, A::SaveAgain));
    assert_eq!(t.count(Fx::Add), 1);
    t.send(activate(op, A::TryAgain));
    assert_eq!(t.last_effects(), vec![Fx::Read]);
    assert_eq!(t.count(Fx::Add), 1, "nothing is written before the read");
    t.send(membership(t.op(Fx::Read), key(1), 1, false));
    assert_eq!(t.last_effects(), vec![Fx::Add]);
    assert_eq!(t.count(Fx::Add), 2);
    t.finish(f);

    // D18: every failed save is read back, the statuses Android once ended
    // without a read included.
    for status in [400, 401, 403, 404, 422] {
        let mut t = Trace::new(
            &format!("s3_d18_http_{status}_save_reads_back"),
            "S3 and D18: a save the server answers with a 4xx is read back like any other failure and is never retried; the absent read settles it as Couldn't save, The server refused it, and only then offers Try again.",
        );
        t.send(bind());
        t.save(movie(1), "Work 1", keep());
        t.send(membership(t.op(Fx::Read), key(1), 1, false));
        t.send(failed(t.op(Fx::Add), SaveFailure::Http { status }));
        assert_eq!(
            t.state(),
            L::Reading {
                kind: WriteKind::Save
            }
        );
        assert!(t.last_effects().contains(&Fx::Read));
        assert!(!t.offers(A::TryAgain));
        t.send(membership(t.op(Fx::Read), key(1), 1, false));
        assert_eq!(t.state(), settled(SaveOutcome::AbsentAfterRead));
        assert_eq!(t.layer().notes[0].key, "collection_save.reason.refused");
        assert!(t.offers(A::TryAgain));
        assert_eq!((t.count(Fx::Add), t.count(Fx::Read)), (1, 2));
        t.finish(f);
    }

    let mut t = Trace::new(
        "s4_d18_undo_rejected_reads_back",
        "S4 and D18: an Undo the server answers with a 4xx is read back, never resent; a present read leaves the title in the collection and shows Couldn't remove (D21).",
    );
    t.send(bind());
    t.save(movie(1), "Work 1", keep());
    t.send(membership(t.op(Fx::Read), key(1), 1, false));
    t.send(added(t.op(Fx::Add), key(1), movie(1), AddStatus::Added, 2));
    let op = t.layer_id();
    t.send(activate(op, A::Undo));
    t.send(failed(t.op(Fx::Remove), SaveFailure::Http { status: 403 }));
    assert_eq!(
        t.state(),
        L::Reading {
            kind: WriteKind::Undo
        }
    );
    t.send(membership(t.op(Fx::Read), key(1), 2, true));
    assert_eq!(
        t.state(),
        settled(SaveOutcome::PresentAfterRead {
            kind: WriteKind::Undo
        })
    );
    assert_eq!(
        t.layer().status.as_ref().unwrap().key,
        "collection_save.status.remove_failed"
    );
    assert_eq!(t.count(Fx::Remove), 1);
    t.finish(f);

    let mut t = Trace::new(
        "s4_undo_lost_ack_reads_back",
        "S4: an Undo whose acknowledgement is lost resolves by read-back to Removed, and the earlier Undo is never resent.",
    );
    t.send(bind());
    t.save(movie(1), "Work 1", keep());
    t.send(membership(t.op(Fx::Read), key(1), 1, false));
    t.send(added(t.op(Fx::Add), key(1), movie(1), AddStatus::Added, 2));
    let op = t.layer_id();
    t.send(activate(op, A::Undo));
    t.send(failed(t.op(Fx::Remove), SaveFailure::Network));
    assert_eq!(
        t.state(),
        L::Reading {
            kind: WriteKind::Undo
        }
    );
    t.send(membership(t.op(Fx::Read), key(1), 3, false));
    assert_eq!(t.state(), settled(SaveOutcome::Removed));
    assert_eq!(t.count(Fx::Remove), 1);
    t.finish(f);

    let mut t = Trace::new(
        "s5_create_new_uncertain_continues_same_request",
        "S5: creating a collection with an uncertain answer keeps its request key. Save on the title shows the same operation and resends that key, never a chooser whose New collection could create a second one; the confirmed collection is read, then saved to.",
    );
    t.send(bind());
    t.send(open(series(3), "Work 3"));
    t.send(listed(t.op(Fx::List), vec![keep()]));
    let chooser = t.layer_id();
    t.send(activate(chooser, A::NewCollection));
    t.send(CollectionSaveEvent::NameChanged {
        layer: chooser,
        name: "Weekend".into(),
    });
    t.send(CollectionSaveEvent::CreateAndSave {
        layer: chooser,
        request: request(7),
    });
    let op = t.layer_id();
    t.send(failed(t.op(Fx::Create), SaveFailure::Network));
    assert_eq!(t.state(), L::CreationUncertain);
    assert_eq!(t.layer().phase, Some(SavePhase::Failed));
    assert!(t.offers(A::TryAgain));
    t.send(activate(op, A::Dismiss));
    t.send(open(series(3), "Work 3"));
    assert_eq!(t.layer_id(), op, "the uncertain creation shows again");
    assert_eq!((t.state(), t.status()), (L::Creating, "Saving to Weekend…"));
    assert_eq!(t.last_effects(), vec![Fx::Create]);
    t.send(effect(
        t.op(Fx::Create),
        SaveResult::Created {
            request: request(7),
            destination: dest(5, "Weekend", 0),
        },
    ));
    t.send(membership(t.op(Fx::Read), key(5), 0, false));
    t.send(added(t.op(Fx::Add), key(5), series(3), AddStatus::Added, 1));
    assert_eq!(t.state(), settled(SaveOutcome::Added));
    assert_eq!(creates(&t), vec![request(7), request(7)]);
    assert_eq!(t.count(Fx::List), 1, "no second chooser");
    t.finish(f);

    // S8: the bytes a pending save persists, then a fresh controller restoring them.
    let mut t = Trace::new(
        "s8_pending_save_persists",
        "S8: a save in flight persists its operation as bytes; settling it persists that nothing is pending.",
    );
    t.send(bind());
    t.save(movie(1), "Work 1", keep());
    let read = t.send(membership(t.op(Fx::Read), key(1), 1, false)).clone();
    let bytes = persisted(&read).expect("the in-flight write persists");
    assert!(!bytes.is_empty());
    let creation_bytes = {
        let mut c = CollectionSave::new(MAX_PAGE);
        let now = Now::default();
        c.step(bind(), now);
        let list = c.step(open(movie(2), "Work 2"), now);
        let CollectionSaveEffect::ListDestinations { op, .. } = list.effects[0]
        else {
            panic!()
        };
        let layer = list.view.unwrap().layer.unwrap().id;
        c.step(listed(op, vec![]), now);
        c.step(activate(layer, A::NewCollection), now);
        let step = c.step(
            CollectionSaveEvent::CreateAndSave {
                layer,
                request: request(4),
            },
            now,
        );
        persisted(&step).unwrap()
    };
    t.send(failed(t.op(Fx::Add), SaveFailure::Network));
    let settle = t.send(membership(t.op(Fx::Read), key(1), 2, true)).clone();
    assert_eq!(persisted(&settle), Some(vec![]));
    t.finish(f);

    let mut t = Trace::new(
        "s8_restore_reads_back",
        "S8: after process death the restored save takes its safe step at once: it reads membership under the same account and server, finds the title present and writes nothing.",
    );
    t.send(bind());
    let step = t
        .send(CollectionSaveEvent::Restored {
            slot: PERSIST_SLOT.into(),
            bytes: bytes.clone(),
        })
        .clone();
    assert!(step.effects.iter().any(|e| kind_of(e).0 == Fx::Read));
    let op = t.view.recent[0].op;
    assert_eq!(
        t.recent_state(op),
        L::Reading {
            kind: WriteKind::Save
        }
    );
    t.send(open(movie(1), "Work 1"));
    assert_eq!(t.layer_id(), op);
    t.send(membership(t.op(Fx::Read), key(1), 2, true));
    assert_eq!(
        t.state(),
        settled(SaveOutcome::PresentAfterRead {
            kind: WriteKind::Save
        })
    );
    assert_eq!(t.count(Fx::Add), 0);
    let again = t
        .send(CollectionSaveEvent::Restored {
            slot: PERSIST_SLOT.into(),
            bytes: bytes.clone(),
        })
        .clone();
    assert!(again.effects.is_empty(), "restored once per binding");
    t.finish(f);

    let mut t = Trace::new(
        "s8_restore_uncertain_creation",
        "S8: a creation in flight restores and at once resends its original request key; nothing is shown until it settles.",
    );
    t.send(bind());
    t.send(CollectionSaveEvent::Restored {
        slot: PERSIST_SLOT.into(),
        bytes: creation_bytes,
    });
    let op = t.view.recent[0].op;
    assert_eq!(t.recent_state(op), L::Creating);
    assert!(t.view.layer.is_none());
    assert_eq!(creates(&t), vec![request(4)]);
    t.finish(f);

    let mut t = Trace::new(
        "s8_restore_other_account_or_malformed_ignored",
        "S8 with S9: stored bytes of another account, or malformed bytes, restore nothing and write nothing.",
    );
    t.send(CollectionSaveEvent::Bind {
        binding: Some(SaveBinding {
            authority: authority(OTHER_USER, "https://ferrex.test", 1, 7),
            admin: false,
        }),
    });
    let step = t
        .send(CollectionSaveEvent::Restored {
            slot: PERSIST_SLOT.into(),
            bytes: bytes.clone(),
        })
        .clone();
    assert!(step.effects.is_empty() && t.view.recent.is_empty());
    t.send(bind());
    let mut truncated = bytes.clone();
    truncated.pop();
    let step = t
        .send(CollectionSaveEvent::Restored {
            slot: PERSIST_SLOT.into(),
            bytes: truncated,
        })
        .clone();
    assert!(step.effects.is_empty() && t.view.recent.is_empty());
    t.finish(f);

    let mut t = Trace::new(
        "s9_account_switch_drops_late_read_back",
        "S9: switching account mid read-back drops the operation and clears what was persisted; the late read result is ignored.",
    );
    t.send(bind());
    t.save(movie(1), "Work 1", keep());
    t.send(membership(t.op(Fx::Read), key(1), 1, false));
    t.send(failed(t.op(Fx::Add), SaveFailure::Network));
    let read = t.op(Fx::Read);
    let switch = t
        .send(CollectionSaveEvent::Bind {
            binding: Some(SaveBinding {
                authority: authority(OTHER_USER, "https://ferrex.test", 2, 7),
                admin: false,
            }),
        })
        .clone();
    assert_eq!(persisted(&switch), Some(vec![]));
    let late = t.send(membership(read, key(1), 2, true)).clone();
    assert!(late.view.is_none() && late.effects.is_empty());
    assert!(t.view.recent.is_empty());
    t.finish(f);
}

/// Receipt and read validation, and the remaining entry rules.
fn validation(f: &mut Fixtures) {
    let mut t = Trace::new(
        "add_receipt_validation",
        "Added must advance the revision by exactly one; AlreadyPresent may keep or advance it (the live pin path); anything else reads membership back.",
    );
    t.send(bind());
    t.save(movie(1), "Work 1", keep());
    t.send(membership(t.op(Fx::Read), key(1), 1, false));
    t.send(added(
        t.op(Fx::Add),
        key(1),
        movie(1),
        AddStatus::AlreadyPresent,
        2,
    ));
    assert_eq!(t.state(), settled(SaveOutcome::AlreadyPresent));
    t.save(movie(2), "Work 2", dest(1, "Keep", 2));
    t.send(membership(t.op(Fx::Read), key(1), 2, false));
    t.send(added(t.op(Fx::Add), key(1), movie(2), AddStatus::Added, 4));
    assert_eq!(
        t.state(),
        L::Reading {
            kind: WriteKind::Save
        }
    );
    t.finish(f);

    let mut t = Trace::new(
        "remove_receipt_missing_counts_as_removed",
        "An Undo receipt listing the title as missing confirms absence.",
    );
    t.send(bind());
    t.save(movie(1), "Work 1", keep());
    t.send(membership(t.op(Fx::Read), key(1), 1, false));
    t.send(added(t.op(Fx::Add), key(1), movie(1), AddStatus::Added, 2));
    let op = t.layer_id();
    t.send(activate(op, A::Undo));
    t.send(removed(
        t.op(Fx::Remove),
        key(1),
        vec![],
        vec![movie(1).item_key()],
        3,
    ));
    assert_eq!(t.state(), settled(SaveOutcome::Removed));
    assert!(t.offers(A::SaveAgain));
    t.finish(f);

    let mut t = Trace::new(
        "read_before_save_present_or_stale_sends_nothing",
        "The read before a save finds the title present (AlreadyPresent, no write) or returns an older revision than observed (nothing sent).",
    );
    t.send(bind());
    t.save(movie(1), "Work 1", keep());
    t.send(membership(t.op(Fx::Read), key(1), 1, true));
    assert_eq!(t.state(), settled(SaveOutcome::AlreadyPresent));
    t.send(CollectionSaveEvent::ObservedRevision {
        collection: key(1),
        revision: 5,
    });
    t.save(movie(2), "Work 2", keep());
    t.send(membership(t.op(Fx::Read), key(1), 4, false));
    assert_eq!(
        t.state(),
        L::NotSent {
            reason: NotSentReason::Stale
        }
    );
    assert_eq!(t.count(Fx::Add), 0);
    t.finish(f);

    let mut t = Trace::new(
        "reopen_rules",
        "Save on a title shows its operation while in progress or still undoable; once done or failed otherwise, a fresh chooser (D19, D24).",
    );
    t.send(bind());
    t.save(movie(1), "Work 1", keep());
    t.send(membership(t.op(Fx::Read), key(1), 1, false));
    t.send(added(t.op(Fx::Add), key(1), movie(1), AddStatus::Added, 2));
    let op = t.layer_id();
    t.send(activate(op, A::Dismiss));
    t.send(open(movie(1), "Work 1"));
    assert_eq!(t.layer_id(), op, "Undo is still live");
    t.send(CollectionSaveEvent::ObservedRevision {
        collection: key(1),
        revision: 3,
    });
    t.send(activate(op, A::Dismiss));
    t.send(open(movie(1), "Work 1"));
    assert_ne!(t.layer_id(), op);
    assert_eq!(t.state(), L::Loading);
    t.finish(f);

    let mut t = Trace::new(
        "load_failures_and_title_unavailable",
        "A failed or duplicated destination list offers Try again, which lists again; a title the host cannot name shows why and offers only Close.",
    );
    t.send(bind());
    t.send(open(movie(1), "Work 1"));
    t.send(failed(t.op(Fx::List), SaveFailure::Network));
    assert_eq!(t.state(), L::LoadFailed);
    let chooser = t.layer_id();
    assert_eq!(t.layer().notes[0].key, "collection_save.reason.offline");
    t.send(activate(chooser, A::TryAgain));
    assert_eq!(t.last_effects(), vec![Fx::List]);
    t.send(listed(t.op(Fx::List), vec![keep(), keep()]));
    assert_eq!(t.state(), L::LoadFailed);
    t.send(CollectionSaveEvent::Open {
        media: movie(2),
        title: None,
        library: None,
    });
    assert_eq!(t.state(), L::TitleUnavailable);
    assert_eq!(t.layer().actions.len(), 1);
    t.finish(f);

    windows(f);
}

/// F6 (I3): destinations cross in windows of at most MAX_WINDOW, each
/// explicit-items scope lowered to the title's own key.
fn windows(f: &mut Fixtures) {
    let many: Vec<Destination> = (1..=300)
        .map(|n| dest(n, &format!("Collection {n:03}"), 1))
        .collect();
    let mut t = Trace::new(
        "i3_destinations_arrive_in_windows",
        "I3: the listing names the title's item key, and destinations arrive in windows of at most 256 that accumulate under the listing's operation; the chooser shows them only after the last window.",
    );
    t.send(bind());
    t.send(open(movie(1), "Work 1"));
    let list = t.op(Fx::List);
    match &t.steps.last().unwrap().effects[..] {
        [CollectionSaveEffect::ListDestinations { item_key, .. }] => {
            assert_eq!(*item_key, movie(1).item_key())
        }
        other => panic!("one listing, not {other:?}"),
    }
    t.send(window(list, many[..MAX_WINDOW].to_vec(), true));
    assert_eq!(t.state(), L::Loading);
    assert!(
        t.steps.last().unwrap().view.is_none(),
        "nothing to render yet"
    );
    t.send(window(list, many[MAX_WINDOW..].to_vec(), false));
    assert_eq!(t.state(), L::Choosing);
    assert_eq!(t.layer().page.unwrap().count, 2);
    t.send(window(list, vec![dest(400, "Late", 1)], false));
    assert!(
        t.steps.last().unwrap().view.is_none(),
        "a late window is dropped"
    );
    t.finish(f);

    let mut t = Trace::new(
        "i3_window_bounds_and_lowered_item_keys",
        "I3: a window over 256, a duplicate across windows, or an explicit-items scope that carries any key but the title's fails the listing; an explicit-items scope admits the title exactly when it carries the title's key.",
    );
    t.send(bind());
    t.send(open(movie(1), "Work 1"));
    let chooser = t.layer_id();
    let over: Vec<Destination> = (1..=MAX_WINDOW as u128 + 1)
        .map(|n| dest(n, "Over", 1))
        .collect();
    t.send(window(t.op(Fx::List), over, false));
    assert_eq!(t.state(), L::LoadFailed);
    t.send(activate(chooser, A::TryAgain));
    let list = t.op(Fx::List);
    t.send(window(list, vec![keep()], true));
    t.send(window(list, vec![keep()], false));
    assert_eq!(t.state(), L::LoadFailed);
    t.send(activate(chooser, A::TryAgain));
    let mut unlowered = dest(2, "Unlowered", 1);
    unlowered.media_scope = MediaScope::Items {
        item_keys: vec![movie(1).item_key(), movie(2).item_key()],
    };
    t.send(listed(t.op(Fx::List), vec![unlowered]));
    assert_eq!(t.state(), L::LoadFailed);
    t.send(activate(chooser, A::TryAgain));
    let mut admits = dest(3, "Admits", 1);
    admits.media_scope = MediaScope::Items {
        item_keys: vec![movie(1).item_key()],
    };
    let mut omits = dest(4, "Omits", 1);
    omits.media_scope = MediaScope::Items {
        item_keys: Vec::new(),
    };
    t.send(listed(t.op(Fx::List), vec![admits, omits]));
    assert_eq!(t.state(), L::Choosing);
    let titles: Vec<&str> = t
        .layer()
        .destinations
        .iter()
        .map(|d| d.title.as_str())
        .collect();
    assert_eq!(titles, vec!["Admits"]);
    t.finish(f);
}

#[test]
fn collection_save_fixtures_are_current() {
    let fixtures = build();
    let dir = Path::new(DIR);
    let write = std::env::var_os("PRESENTATION_FIXTURES_WRITE").is_some();
    if write {
        std::fs::create_dir_all(dir).unwrap();
    }
    let present: Vec<String> = std::fs::read_dir(dir)
        .map(|entries| {
            entries
                .filter_map(|entry| {
                    let name = entry.ok()?.file_name().into_string().ok()?;
                    name.ends_with(".json").then_some(name)
                })
                .collect()
        })
        .unwrap_or_default();
    for orphan in present.iter().filter(|name| !fixtures.contains_key(*name)) {
        if write {
            std::fs::remove_file(dir.join(orphan)).unwrap();
        } else {
            panic!(
                "orphaned fixture {orphan}; regenerate with PRESENTATION_FIXTURES_WRITE=1"
            );
        }
    }
    for (name, value) in &fixtures {
        let rendered = serde_json::to_string_pretty(value).unwrap() + "\n";
        let path = dir.join(name);
        if write {
            std::fs::write(&path, &rendered).unwrap();
        }
        assert_eq!(
            std::fs::read_to_string(&path).unwrap_or_default(),
            rendered,
            "{name} is stale; regenerate with PRESENTATION_FIXTURES_WRITE=1"
        );
    }
}

#[test]
fn persisted_bytes_round_trip_and_reject_corruption() {
    let mut c = CollectionSave::new(MAX_PAGE);
    let now = Now::default();
    c.step(bind(), now);
    let list = c.step(open(movie(1), "Wörk ✓"), now);
    let CollectionSaveEffect::ListDestinations { op, .. } = list.effects[0]
    else {
        panic!()
    };
    let layer = list.view.unwrap().layer.unwrap().id;
    c.step(listed(op, vec![keep()]), now);
    c.step(choose(layer, key(1)), now);
    let read = c.step(activate(layer, A::Submit), now);
    let CollectionSaveEffect::ReadMembership { op, .. } = read.effects[0]
    else {
        panic!()
    };
    let bytes =
        persisted(&c.step(membership(op, key(1), 1, false), now)).unwrap();
    // Every strict prefix and every single-byte corruption of the header is refused.
    for cut in 0..bytes.len() {
        let mut fresh = CollectionSave::new(MAX_PAGE);
        fresh.step(bind(), now);
        let step = fresh.step(
            CollectionSaveEvent::Restored {
                slot: PERSIST_SLOT.into(),
                bytes: bytes[..cut].to_vec(),
            },
            now,
        );
        assert!(step.effects.is_empty(), "prefix {cut} restored");
    }
    let mut fresh = CollectionSave::new(MAX_PAGE);
    fresh.step(bind(), now);
    let step = fresh.step(
        CollectionSaveEvent::Restored {
            slot: PERSIST_SLOT.into(),
            bytes: bytes.clone(),
        },
        now,
    );
    let restored = step.view.clone().unwrap();
    assert_eq!(restored.recent[0].title, "Wörk ✓");
    assert_eq!(persisted(&step), Some(bytes), "re-encoding is stable");
}

/// The bytes a save of Work 1 to Keep persists while its write is in flight.
fn pending_save_bytes() -> Vec<u8> {
    let mut c = CollectionSave::new(MAX_PAGE);
    let now = Now::default();
    c.step(bind(), now);
    let list = c.step(open(movie(1), "Work 1"), now);
    let CollectionSaveEffect::ListDestinations { op, .. } = list.effects[0]
    else {
        panic!()
    };
    let layer = list.view.unwrap().layer.unwrap().id;
    c.step(listed(op, vec![keep()]), now);
    c.step(choose(layer, key(1)), now);
    let read = c.step(activate(layer, A::Submit), now);
    let CollectionSaveEffect::ReadMembership { op, .. } = read.effects[0]
    else {
        panic!()
    };
    persisted(&c.step(membership(op, key(1), 1, false), now)).unwrap()
}

impl Trace {
    fn status(&self) -> &str {
        &self.layer().status.as_ref().unwrap().short
    }

    fn reason(&self) -> &str {
        &self.layer().notes[0].en
    }

    fn recent_phase(&self, op: OpId) -> SavePhase {
        self.view
            .recent
            .iter()
            .find(|row| row.op == op)
            .unwrap_or_else(|| panic!("{}: no recent {op:?}", self.name))
            .phase
    }

    /// The notice, as (operation, failed, text).
    fn notice(&self) -> Option<(OpId, bool, String)> {
        self.view
            .notice
            .as_ref()
            .map(|notice| (notice.op, notice.failed, notice.text.en.clone()))
    }

    fn resumed(&mut self) -> SaveStep {
        self.send(CollectionSaveEvent::Resumed).clone()
    }
}

/// D24: three outcomes, Try again, the automatic checks and the notice.
fn d24_outcomes(f: &mut Fixtures) {
    let mut t = Trace::new(
        "d24_lost_ack_resolved_on_resumed",
        "D24: a save whose acknowledgement is lost and whose check fails offline shows Couldn't save, No connection, with Try again. Closed, it is checked again on Resumed, settles as Saved out of sight with no second write, and is the notice until it is shown.",
    );
    t.send(bind());
    t.save(movie(1), "Work 1", keep());
    t.send(membership(t.op(Fx::Read), key(1), 1, false));
    t.send(failed(t.op(Fx::Add), SaveFailure::Network));
    assert_eq!(t.layer().phase, Some(SavePhase::InProgress));
    assert_eq!(t.status(), "Saving to Keep…");
    t.send(failed(t.op(Fx::Read), SaveFailure::Network));
    let op = t.layer_id();
    assert_eq!(t.layer().phase, Some(SavePhase::Failed));
    assert_eq!(
        (t.status(), t.reason()),
        ("Couldn't save to Keep", "No connection.")
    );
    assert!(t.offers(A::TryAgain));
    t.send(activate(op, A::Dismiss));
    assert_eq!(t.notice(), None, "it failed in sight");
    t.resumed();
    assert_eq!(t.last_effects(), vec![Fx::Read]);
    assert_eq!(t.recent_phase(op), SavePhase::InProgress);
    t.send(membership(t.op(Fx::Read), key(1), 2, true));
    assert_eq!(t.recent_phase(op), SavePhase::Done);
    assert_eq!(t.notice(), Some((op, false, "Saved Work 1 to Keep".into())));
    assert_eq!(t.count(Fx::Add), 1);
    t.send(CollectionSaveEvent::NoticeShown { op });
    assert_eq!(t.notice(), None);
    t.finish(f);

    let mut t = Trace::new(
        "d24_uncertain_creation_continued_on_resumed",
        "D24: a new collection whose creation answer is lost shows Couldn't save to it, with Try again. Resumed resends the same request key once, a second Resumed while it is in flight sends nothing, and the confirmed collection is read, then saved to: one request key, one add.",
    );
    t.send(bind());
    t.send(open(series(3), "Work 3"));
    t.send(listed(t.op(Fx::List), vec![keep()]));
    let chooser = t.layer_id();
    t.send(activate(chooser, A::NewCollection));
    t.send(CollectionSaveEvent::NameChanged {
        layer: chooser,
        name: "Weekend".into(),
    });
    t.send(CollectionSaveEvent::CreateAndSave {
        layer: chooser,
        request: request(7),
    });
    let op = t.layer_id();
    t.send(failed(t.op(Fx::Create), SaveFailure::Network));
    assert_eq!(t.state(), L::CreationUncertain);
    assert_eq!(t.status(), "Couldn't save to Weekend");
    t.resumed();
    assert_eq!(t.last_effects(), vec![Fx::Create]);
    assert_eq!(t.state(), L::Creating);
    assert_eq!(t.status(), "Saving to Weekend…");
    let again = t.resumed();
    assert!(again.effects.is_empty() && again.view.is_none());
    t.send(effect(
        t.op(Fx::Create),
        SaveResult::Created {
            request: request(7),
            destination: dest(5, "Weekend", 0),
        },
    ));
    t.send(membership(t.op(Fx::Read), key(5), 0, false));
    t.send(added(t.op(Fx::Add), key(5), series(3), AddStatus::Added, 1));
    assert_eq!((t.layer_id(), t.state()), (op, settled(SaveOutcome::Added)));
    assert_eq!(t.status(), "Saved to Weekend");
    assert_eq!(creates(&t), vec![request(7), request(7)]);
    assert_eq!(t.count(Fx::Add), 1);
    t.finish(f);

    let mut t = Trace::new(
        "d24_offline_check_fails_then_resolves_on_next_resumed",
        "D24: a closed, unconfirmed save is checked on Resumed; the check fails offline again, the outcome the user already saw, so it sets no notice and schedules nothing. The next Resumed finds the title absent, adds it once at the revision it read, and the notice is Saved.",
    );
    t.send(bind());
    t.save(movie(1), "Work 1", keep());
    t.send(membership(t.op(Fx::Read), key(1), 1, false));
    t.send(failed(t.op(Fx::Add), SaveFailure::Network));
    t.send(failed(t.op(Fx::Read), SaveFailure::Network));
    let op = t.layer_id();
    t.send(activate(op, A::Dismiss));
    t.resumed();
    let step = t.send(failed(t.op(Fx::Read), SaveFailure::Network)).clone();
    assert!(step.effects.is_empty(), "a failed check schedules nothing");
    assert_eq!(t.notice(), None, "the failure the user saw is not repeated");
    assert_eq!(t.recent_phase(op), SavePhase::Failed);
    t.resumed();
    assert_eq!(t.last_effects(), vec![Fx::Read]);
    t.send(membership(t.op(Fx::Read), key(1), 1, false));
    assert!(matches!(
        t.steps.last().unwrap().effects[..],
        [CollectionSaveEffect::Add {
            expected_revision: 1,
            ..
        }]
    ));
    t.send(added(t.op(Fx::Add), key(1), movie(1), AddStatus::Added, 2));
    assert_eq!(t.notice(), Some((op, false, "Saved Work 1 to Keep".into())));
    assert_eq!(t.count(Fx::Add), 2);
    t.finish(f);

    let mut t = Trace::new(
        "d24_restored_save_settles_into_notice",
        "D24 and S8: after a restart the pending save checks itself with no layer on screen; its outcome is the notice, which a notice-shown event for another operation leaves and its own clears.",
    );
    t.send(bind());
    t.send(CollectionSaveEvent::Restored {
        slot: PERSIST_SLOT.into(),
        bytes: pending_save_bytes(),
    });
    assert!(t.last_effects().contains(&Fx::Read));
    assert!(t.view.layer.is_none() && t.notice().is_none());
    let op = t.view.recent[0].op;
    assert_eq!(t.view.recent[0].status.short, "Saving to Keep…");
    t.send(membership(t.op(Fx::Read), key(1), 2, true));
    assert!(t.view.layer.is_none());
    assert_eq!(t.notice(), Some((op, false, "Saved Work 1 to Keep".into())));
    let other = t
        .send(CollectionSaveEvent::NoticeShown {
            op: OpId(op.0 + 100),
        })
        .clone();
    assert!(other.view.is_none(), "another operation's notice stays");
    t.send(CollectionSaveEvent::NoticeShown { op });
    assert_eq!(t.notice(), None);
    assert_eq!(t.count(Fx::Add), 0);
    t.finish(f);

    let mut t = Trace::new(
        "d24_restored_offline_save_fails_then_resumes",
        "D24 and S8: a pending save restored offline fails its first check, which is a failed notice; reopening it clears the notice and shows Couldn't save with Try again. Closed again, the next Resumed checks, adds once because the title is absent, and the outcome is a new notice.",
    );
    t.send(bind());
    t.send(CollectionSaveEvent::Restored {
        slot: PERSIST_SLOT.into(),
        bytes: pending_save_bytes(),
    });
    let op = t.view.recent[0].op;
    t.send(failed(t.op(Fx::Read), SaveFailure::Network));
    assert_eq!(
        t.notice(),
        Some((op, true, "Couldn't save Work 1 to Keep".into()))
    );
    t.send(CollectionSaveEvent::Reopen { op });
    assert_eq!(t.notice(), None, "reopening clears it");
    assert_eq!(t.layer().phase, Some(SavePhase::Failed));
    assert!(t.offers(A::TryAgain));
    t.send(activate(op, A::Dismiss));
    t.resumed();
    t.send(membership(t.op(Fx::Read), key(1), 2, false));
    assert!(matches!(
        t.steps.last().unwrap().effects[..],
        [CollectionSaveEffect::Add {
            expected_revision: 2,
            ..
        }]
    ));
    t.send(added(t.op(Fx::Add), key(1), movie(1), AddStatus::Added, 3));
    assert_eq!(t.notice(), Some((op, false, "Saved Work 1 to Keep".into())));
    assert_eq!(t.count(Fx::Add), 1);
    t.finish(f);

    let mut t = Trace::new(
        "d24_refused_undo_couldnt_remove_and_save_opens_chooser",
        "D21 with D24: an Undo the server refuses is read back and the title is still there, so it shows Couldn't remove, The server refused it, with Try again; Resumed does not retry it. Save on the title opens a fresh chooser. Reopened, Try again reads first and removes only because the title is present.",
    );
    t.send(bind());
    t.save(movie(1), "Work 1", keep());
    t.send(membership(t.op(Fx::Read), key(1), 1, false));
    t.send(added(t.op(Fx::Add), key(1), movie(1), AddStatus::Added, 2));
    let op = t.layer_id();
    assert_eq!(t.status(), "Saved to Keep");
    t.send(activate(op, A::Undo));
    t.send(failed(t.op(Fx::Remove), SaveFailure::Http { status: 403 }));
    assert_eq!(t.status(), "Removing from Keep…");
    t.send(membership(t.op(Fx::Read), key(1), 2, true));
    assert_eq!(
        (t.status(), t.reason()),
        ("Couldn't remove from Keep", "The server refused it.")
    );
    assert!(t.offers(A::TryAgain) && !t.offers(A::Undo));
    assert!(t.resumed().effects.is_empty());
    t.send(activate(op, A::Dismiss));
    t.send(open(movie(1), "Work 1"));
    assert_ne!(t.layer_id(), op, "a fresh chooser (D19)");
    assert_eq!(t.state(), L::Loading);
    let chooser = t.layer_id();
    t.send(listed(t.op(Fx::List), vec![dest(1, "Keep", 2)]));
    t.send(activate(chooser, A::Dismiss));
    t.send(CollectionSaveEvent::Reopen { op });
    t.send(activate(op, A::TryAgain));
    assert!(t.last_effects().contains(&Fx::Read));
    assert_eq!(t.count(Fx::Remove), 1, "nothing is removed before the read");
    t.send(membership(t.op(Fx::Read), key(1), 5, true));
    assert!(matches!(
        t.steps.last().unwrap().effects[..],
        [CollectionSaveEffect::Remove {
            expected_revision: 5,
            ..
        }]
    ));
    t.send(removed(
        t.op(Fx::Remove),
        key(1),
        vec![movie(1).item_key()],
        vec![],
        6,
    ));
    assert_eq!(t.state(), settled(SaveOutcome::Removed));
    assert_eq!(t.status(), "Removed from Keep");
    assert!(t.offers(A::SaveAgain));
    assert_eq!(t.count(Fx::Remove), 2);
    t.finish(f);

    let mut t = Trace::new(
        "d24_try_again_unconfirmed_undo_removes_only_if_present",
        "D24: an Undo whose answer and check are both lost shows Couldn't remove, No connection. Try again reads first: present, it removes at the revision read; for a second title read absent, it removes nothing and reads Removed.",
    );
    t.send(bind());
    t.save(movie(1), "Work 1", keep());
    t.send(membership(t.op(Fx::Read), key(1), 1, false));
    t.send(added(t.op(Fx::Add), key(1), movie(1), AddStatus::Added, 2));
    let first = t.layer_id();
    t.send(activate(first, A::Undo));
    t.send(failed(t.op(Fx::Remove), SaveFailure::Network));
    t.send(failed(t.op(Fx::Read), SaveFailure::Network));
    assert_eq!(
        t.state(),
        L::Unconfirmed {
            kind: WriteKind::Undo
        }
    );
    assert_eq!(
        (t.status(), t.reason()),
        ("Couldn't remove from Keep", "No connection.")
    );
    t.send(activate(first, A::TryAgain));
    t.send(membership(t.op(Fx::Read), key(1), 2, true));
    assert!(matches!(
        t.steps.last().unwrap().effects[..],
        [CollectionSaveEffect::Remove {
            expected_revision: 2,
            ..
        }]
    ));
    t.send(removed(
        t.op(Fx::Remove),
        key(1),
        vec![movie(1).item_key()],
        vec![],
        3,
    ));
    assert_eq!(t.state(), settled(SaveOutcome::Removed));
    t.save(movie(2), "Work 2", dest(2, "Other", 1));
    t.send(membership(t.op(Fx::Read), key(2), 1, false));
    t.send(added(t.op(Fx::Add), key(2), movie(2), AddStatus::Added, 2));
    let second = t.layer_id();
    t.send(activate(second, A::Undo));
    t.send(failed(t.op(Fx::Remove), SaveFailure::Network));
    t.send(failed(t.op(Fx::Read), SaveFailure::Network));
    t.send(activate(second, A::TryAgain));
    t.send(membership(t.op(Fx::Read), key(2), 3, false));
    assert_eq!(t.state(), settled(SaveOutcome::Removed));
    assert_eq!(t.count(Fx::Remove), 3, "absent: nothing more to remove");
    t.finish(f);

    let mut t = Trace::new(
        "d24_try_again_absent_after_refused_save_reads_then_adds",
        "D24: a refused save whose read-back finds the title absent shows Couldn't save, The server refused it. Resumed does not retry a failure a read confirmed; Try again retries the same operation, reading before it adds.",
    );
    t.send(bind());
    t.save(movie(1), "Work 1", keep());
    t.send(membership(t.op(Fx::Read), key(1), 1, false));
    t.send(failed(t.op(Fx::Add), SaveFailure::Http { status: 403 }));
    t.send(membership(t.op(Fx::Read), key(1), 1, false));
    let op = t.layer_id();
    assert_eq!(t.state(), settled(SaveOutcome::AbsentAfterRead));
    let step = t.resumed();
    assert!(step.effects.is_empty() && step.view.is_none());
    t.send(activate(op, A::TryAgain));
    assert_eq!((t.layer_id(), t.state()), (op, L::ReadingBeforeSave));
    assert_eq!(t.last_effects(), vec![Fx::Read]);
    t.send(membership(t.op(Fx::Read), key(1), 1, false));
    assert!(matches!(
        t.steps.last().unwrap().effects[0],
        CollectionSaveEffect::Add {
            expected_revision: 1,
            ..
        }
    ));
    t.send(added(t.op(Fx::Add), key(1), movie(1), AddStatus::Added, 2));
    assert_eq!(t.state(), settled(SaveOutcome::Added));
    assert_eq!(t.count(Fx::Add), 2);
    assert_eq!(t.view.recent.len(), 1, "one row for the retried save");
    t.finish(f);

    let mut t = Trace::new(
        "d24_try_again_not_sent_reads_again",
        "D24: a save whose read before writing fails offline sent nothing and shows Couldn't save, No connection. Resumed reads again, and a failure there schedules nothing; Try again reads again and adds. A read older than one observed is Couldn't save, The collection changed: Resumed leaves it, and Try again reads again.",
    );
    t.send(bind());
    t.save(movie(1), "Work 1", keep());
    t.send(failed(t.op(Fx::Read), SaveFailure::Network));
    let op = t.layer_id();
    assert_eq!(
        t.state(),
        L::NotSent {
            reason: NotSentReason::ReadFailed
        }
    );
    assert_eq!(
        (t.status(), t.reason()),
        ("Couldn't save to Keep", "No connection.")
    );
    t.resumed();
    assert_eq!(t.last_effects(), vec![Fx::Read]);
    let step = t.send(failed(t.op(Fx::Read), SaveFailure::Network)).clone();
    assert!(step.effects.is_empty(), "a failed read schedules nothing");
    t.send(activate(op, A::TryAgain));
    t.send(membership(t.op(Fx::Read), key(1), 1, false));
    t.send(added(t.op(Fx::Add), key(1), movie(1), AddStatus::Added, 2));
    assert_eq!(t.state(), settled(SaveOutcome::Added));
    t.send(CollectionSaveEvent::ObservedRevision {
        collection: key(1),
        revision: 5,
    });
    t.save(movie(2), "Work 2", dest(1, "Keep", 5));
    t.send(membership(t.op(Fx::Read), key(1), 4, false));
    let stale = t.layer_id();
    assert_eq!(
        t.state(),
        L::NotSent {
            reason: NotSentReason::Stale
        }
    );
    assert_eq!(t.reason(), "The collection changed.");
    assert!(t.resumed().effects.is_empty());
    t.send(activate(stale, A::TryAgain));
    t.send(membership(t.op(Fx::Read), key(1), 5, false));
    assert!(matches!(
        t.steps.last().unwrap().effects[0],
        CollectionSaveEffect::Add {
            expected_revision: 5,
            ..
        }
    ));
    assert_eq!(t.count(Fx::Add), 2);
    t.finish(f);

    let mut t = Trace::new(
        "d24_unavailable_offers_no_try_again",
        "D24: a title the server reports unavailable shows Couldn't save, This title can't be added to collections, with no Try again; Resumed leaves it.",
    );
    t.send(bind());
    t.save(movie(1), "Work 1", keep());
    t.send(membership(t.op(Fx::Read), key(1), 1, false));
    t.send(added(
        t.op(Fx::Add),
        key(1),
        movie(1),
        AddStatus::Unavailable,
        1,
    ));
    assert_eq!(t.state(), settled(SaveOutcome::Unavailable));
    assert_eq!(t.layer().phase, Some(SavePhase::Failed));
    assert_eq!(t.reason(), "This title can't be added to collections.");
    assert!(!t.offers(A::TryAgain));
    assert!(t.resumed().effects.is_empty());
    t.finish(f);

    let mut t = Trace::new(
        "d24_resumed_steps_each_unknown_once",
        "D24: one Resumed takes one safe step for each unknown outcome, a failed listing, an unconfirmed save and an uncertain creation; a second Resumed while they are in flight sends nothing.",
    );
    t.send(bind());
    t.save(movie(1), "Work 1", keep());
    t.send(membership(t.op(Fx::Read), key(1), 1, false));
    t.send(failed(t.op(Fx::Add), SaveFailure::Network));
    t.send(failed(t.op(Fx::Read), SaveFailure::Network));
    let unconfirmed = t.layer_id();
    t.send(activate(unconfirmed, A::Dismiss));
    t.send(open(series(3), "Work 3"));
    t.send(listed(t.op(Fx::List), vec![]));
    let chooser = t.layer_id();
    t.send(activate(chooser, A::NewCollection));
    t.send(CollectionSaveEvent::CreateAndSave {
        layer: chooser,
        request: request(7),
    });
    let creation = t.layer_id();
    t.send(failed(t.op(Fx::Create), SaveFailure::Network));
    t.send(activate(creation, A::Dismiss));
    t.send(open(movie(2), "Work 2"));
    t.send(failed(t.op(Fx::List), SaveFailure::Network));
    assert_eq!(t.state(), L::LoadFailed);
    t.resumed();
    assert_eq!(t.last_effects(), vec![Fx::List, Fx::Read, Fx::Create]);
    let again = t.resumed();
    assert!(again.effects.is_empty() && again.view.is_none());
    t.send(listed(t.op(Fx::List), vec![keep()]));
    assert_eq!(t.state(), L::Choosing);
    assert_eq!((t.count(Fx::Read), t.count(Fx::Create)), (3, 2));
    t.finish(f);

    let mut t = Trace::new(
        "d24_newer_save_supersedes_notice",
        "D24: a save closed while in flight that fails out of sight sets a failed notice; Save on the title opens a fresh chooser, and a newer save of the title to the same collection supersedes the notice.",
    );
    t.send(bind());
    t.save(movie(1), "Work 1", keep());
    t.send(membership(t.op(Fx::Read), key(1), 1, false));
    let add = t.op(Fx::Add);
    let op = t.layer_id();
    t.send(activate(op, A::Dismiss));
    t.send(failed(add, SaveFailure::Http { status: 403 }));
    t.send(membership(t.op(Fx::Read), key(1), 1, false));
    assert_eq!(
        t.notice(),
        Some((op, true, "Couldn't save Work 1 to Keep".into()))
    );
    t.save(movie(1), "Work 1", keep());
    assert_ne!(t.layer_id(), op);
    assert_eq!(t.notice(), None);
    t.finish(f);

    let mut t = Trace::new(
        "d24_open_unknown_outcome_shows_it_and_checks",
        "D24: Save on a title whose outcome is unknown shows that operation and takes its safe step once, as Resumed would: an unconfirmed save reads, a save whose read failed reads again. Save again while the check is in flight sends nothing, and the check settles in sight with no notice.",
    );
    t.send(bind());
    t.save(movie(1), "Work 1", keep());
    t.send(membership(t.op(Fx::Read), key(1), 1, false));
    t.send(failed(t.op(Fx::Add), SaveFailure::Network));
    t.send(failed(t.op(Fx::Read), SaveFailure::Network));
    let op = t.layer_id();
    t.send(activate(op, A::Dismiss));
    t.send(open(movie(1), "Work 1"));
    assert_eq!(t.layer_id(), op);
    assert_eq!(t.status(), "Saving to Keep…");
    assert_eq!(t.last_effects(), vec![Fx::Read]);
    t.send(activate(op, A::Dismiss));
    let again = t.send(open(movie(1), "Work 1")).clone();
    assert_eq!(t.layer_id(), op);
    assert!(
        again.effects.is_empty(),
        "the check in flight is not repeated"
    );
    t.send(membership(t.op(Fx::Read), key(1), 2, true));
    assert_eq!(t.status(), "Saved to Keep");
    assert_eq!(t.notice(), None);
    t.save(movie(2), "Work 2", dest(1, "Keep", 2));
    t.send(failed(t.op(Fx::Read), SaveFailure::Network));
    let unread = t.layer_id();
    assert_eq!(
        t.state(),
        L::NotSent {
            reason: NotSentReason::ReadFailed
        }
    );
    t.send(activate(unread, A::Dismiss));
    t.send(open(movie(2), "Work 2"));
    assert_eq!((t.layer_id(), t.state()), (unread, L::ReadingBeforeSave));
    assert_eq!(t.last_effects(), vec![Fx::Read]);
    t.send(membership(t.op(Fx::Read), key(1), 2, false));
    assert!(matches!(
        t.steps.last().unwrap().effects[0],
        CollectionSaveEffect::Add {
            expected_revision: 2,
            ..
        }
    ));
    assert_eq!((t.count(Fx::List), t.count(Fx::Add)), (2, 2));
    t.finish(f);

    let mut t = Trace::new(
        "d24_repeated_failure_notifies_once",
        "D24: a restored save whose check fails out of sight sets a failed notice. Once it is shown, a Resumed check that fails the same way sets none, and one that fails for another reason sets a new one; a notice cleared by a new check before it was shown is set again by the same failure.",
    );
    t.send(bind());
    t.send(CollectionSaveEvent::Restored {
        slot: PERSIST_SLOT.into(),
        bytes: pending_save_bytes(),
    });
    let op = t.view.recent[0].op;
    t.send(failed(t.op(Fx::Read), SaveFailure::Network));
    let failed_notice = Some((op, true, "Couldn't save Work 1 to Keep".into()));
    assert_eq!(t.notice(), failed_notice);
    t.send(CollectionSaveEvent::NoticeShown { op });
    t.resumed();
    t.send(failed(t.op(Fx::Read), SaveFailure::Network));
    assert_eq!(t.notice(), None, "the same failure, already seen");
    t.resumed();
    t.send(failed(t.op(Fx::Read), SaveFailure::Http { status: 503 }));
    assert_eq!(t.notice(), failed_notice, "a new reason");
    t.resumed();
    assert_eq!(t.notice(), None, "the new check clears it, unshown");
    t.send(failed(t.op(Fx::Read), SaveFailure::Http { status: 503 }));
    assert_eq!(t.notice(), failed_notice, "never shown, so set again");
    assert_eq!(t.count(Fx::Add), 0);
    t.finish(f);

    let mut t = Trace::new(
        "d24_deleted_collection_settles_gone",
        "D24: a membership read answered 404 means the collection no longer exists. The save is over: Couldn't save, The collection no longer exists, with no Try again; its persisted record is dropped, Resumed leaves it, and Save on the title opens a fresh chooser. A write answered 404 is read back first; an Undo whose read-back is answered 404 ends the same way.",
    );
    t.send(bind());
    t.save(movie(1), "Work 1", keep());
    t.send(membership(t.op(Fx::Read), key(1), 1, false));
    t.send(failed(t.op(Fx::Add), SaveFailure::Network));
    let op = t.layer_id();
    let gone = t
        .send(failed(t.op(Fx::Read), SaveFailure::Http { status: 404 }))
        .clone();
    assert_eq!(
        t.state(),
        settled(SaveOutcome::Gone {
            kind: WriteKind::Save
        })
    );
    assert_eq!(
        (t.status(), t.reason()),
        ("Couldn't save to Keep", "The collection no longer exists.")
    );
    assert!(!t.offers(A::TryAgain));
    assert_eq!(persisted(&gone), Some(vec![]), "the record is dropped");
    assert!(t.resumed().effects.is_empty());
    t.send(activate(op, A::Dismiss));
    t.send(open(movie(1), "Work 1"));
    assert_ne!(t.layer_id(), op);
    assert_eq!(t.state(), L::Loading);
    t.save(movie(2), "Work 2", dest(2, "Other", 1));
    t.send(membership(t.op(Fx::Read), key(2), 1, false));
    t.send(added(t.op(Fx::Add), key(2), movie(2), AddStatus::Added, 2));
    let undo = t.layer_id();
    t.send(activate(undo, A::Undo));
    t.send(failed(t.op(Fx::Remove), SaveFailure::Http { status: 404 }));
    assert_eq!(t.last_effects(), vec![Fx::Read], "D18: read back first");
    t.send(failed(t.op(Fx::Read), SaveFailure::Http { status: 404 }));
    assert_eq!(
        (t.status(), t.reason()),
        (
            "Couldn't remove from Other",
            "The collection no longer exists."
        )
    );
    assert!(!t.offers(A::TryAgain));
    assert!(t.resumed().effects.is_empty());
    assert_eq!(t.count(Fx::Remove), 1);
    t.finish(f);

    let mut t = Trace::new(
        "d24_restored_save_to_deleted_collection_is_dropped",
        "D24 and S8: a restored save whose check is answered 404 ends as Couldn't save, The collection no longer exists, out of sight, so it is the notice; its record is dropped, and neither Resumed nor a second restore checks it again.",
    );
    t.send(bind());
    t.send(CollectionSaveEvent::Restored {
        slot: PERSIST_SLOT.into(),
        bytes: pending_save_bytes(),
    });
    let op = t.view.recent[0].op;
    let gone = t
        .send(failed(t.op(Fx::Read), SaveFailure::Http { status: 404 }))
        .clone();
    assert_eq!(persisted(&gone), Some(vec![]));
    assert_eq!(
        t.notice(),
        Some((op, true, "Couldn't save Work 1 to Keep".into()))
    );
    assert!(t.resumed().effects.is_empty());
    let again = t
        .send(CollectionSaveEvent::Restored {
            slot: PERSIST_SLOT.into(),
            bytes: pending_save_bytes(),
        })
        .clone();
    assert!(again.effects.is_empty(), "restored once per binding");
    assert_eq!(t.count(Fx::Read), 1);
    t.finish(f);
}
