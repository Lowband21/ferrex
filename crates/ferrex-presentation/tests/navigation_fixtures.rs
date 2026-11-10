//! Golden navigation fixtures, replayed by every host binding.
//!
//! `PRESENTATION_FIXTURES_WRITE=1 cargo test -p ferrex-presentation --test navigation_fixtures`
//! rewrites `fixtures/presentation/navigation/`; otherwise a changed, missing
//! or orphaned fixture fails.

use ferrex_presentation::collection_save::{CollectionKey, LibraryKey};
use ferrex_presentation::navigation::*;
use ferrex_presentation::play_intent::MediaKey;
use ferrex_presentation::shell_envelope::{self, *};
use ferrex_presentation::{
    AccountKey, Authority, Controller, Now, OpId, ServerKey,
};
use serde_json::{Value, json};
use std::{collections::BTreeMap, path::Path};
use uuid::Uuid;

const DIR: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../fixtures/presentation/navigation"
);

fn authority(account: &str, epoch: u64) -> Authority {
    authority_at(account, epoch, 7)
}

fn authority_at(account: &str, epoch: u64, corpus: u64) -> Authority {
    Authority {
        account: AccountKey(account.into()),
        server: ServerKey("https://ferrex.test".into()),
        epoch,
        corpus_revision: corpus,
    }
}

fn uuid(n: u128) -> Uuid {
    Uuid::from_u128(0x6e61_7669_0000_4000_8000_0000_0000_0000 | n)
}

fn media(n: u128) -> MediaKey {
    MediaKey(uuid(n))
}

fn library(n: u128) -> LibraryKey {
    LibraryKey(uuid(0x1000 + n))
}

fn collection(n: u128) -> CollectionKey {
    CollectionKey(uuid(0x2000 + n))
}

fn item(kind: ItemKind, n: u128) -> ItemKey {
    ItemKey {
        kind,
        media: media(n),
        series: None,
        library: None,
    }
}

fn detail(kind: ItemKind, n: u128) -> Surface {
    Surface::Detail {
        item: item(kind, n),
    }
}

fn detail_in(kind: ItemKind, n: u128, lib: u128) -> Surface {
    Surface::Detail {
        item: ItemKey {
            library: Some(library(lib)),
            ..item(kind, n)
        },
    }
}

fn members(n: u128) -> Surface {
    Surface::CollectionMembers {
        collection: collection(n),
    }
}

fn anchor(item: &str, index: u32, offset: u32) -> Option<ViewportAnchor> {
    Some(ViewportAnchor {
        item: Some(item.into()),
        index,
        offset,
    })
}

struct Trace {
    name: String,
    description: String,
    form: FormFactor,
    nav: Navigation,
    events: Vec<Value>,
    steps: Vec<Value>,
    view: Option<NavView>,
    effects: Vec<NavEffect>,
    persisted: Option<Vec<u8>>,
}

impl Trace {
    fn new(name: &str, description: &str, form: FormFactor) -> Self {
        let mut trace = Self::unbound(name, description, form);
        trace.send(NavEvent::Bind {
            authority: Some(authority("account-a", 1)),
        });
        trace
    }

    fn unbound(name: &str, description: &str, form: FormFactor) -> Self {
        Self {
            name: name.into(),
            description: description.into(),
            form,
            nav: Navigation::new(form),
            events: Vec::new(),
            steps: Vec::new(),
            view: None,
            effects: Vec::new(),
            persisted: None,
        }
    }

    fn send(&mut self, event: NavEvent) -> &mut Self {
        let index = self.steps.len();
        let now = Now {
            mono_us: 1_000_000 + index as u64 * 250_000,
            unix_ms: 1_762_700_000_000 + index as i64 * 250,
        };
        let step = self.nav.step(event.clone(), now);
        if let Some(view) = &step.view {
            assert!(view.depth as usize <= MAX_FRAMES);
            self.view = Some(view.clone());
        }
        for effect in &step.effects {
            if let NavEffect::Persist { slot, bytes } = effect {
                assert_eq!(slot, PERSIST_SLOT);
                self.persisted = Some(bytes.clone());
            }
            if let NavEffect::ResolveRestore {
                items, collections, ..
            } = effect
            {
                assert!(items.len() <= MAX_FRAMES);
                assert!(collections.len() <= MAX_FRAMES);
            }
        }
        self.effects = step.effects.clone();
        self.events.push(json!({ "now": now, "event": event }));
        self.steps.push(serde_json::to_value(&step).unwrap());
        self
    }

    fn view(&self) -> &NavView {
        self.view.as_ref().expect("a view")
    }

    fn caller(&self) -> CallerToken {
        self.view().caller
    }

    fn top(&self) -> &NavFrame {
        &self.view().top
    }

    /// Nothing is stored yet: the host delivers its empty slot.
    fn nothing_stored(&mut self) -> &mut Self {
        self.send(NavEvent::Restored {
            slot: PERSIST_SLOT.into(),
            bytes: Vec::new(),
        })
    }

    fn select(&mut self, destination: NavDestination) -> &mut Self {
        self.select_from(destination, None)
    }

    fn select_from(
        &mut self,
        destination: NavDestination,
        anchor: Option<ViewportAnchor>,
    ) -> &mut Self {
        self.send(NavEvent::SelectDestination {
            destination,
            anchor,
            focus: None,
        })
    }

    fn open(
        &mut self,
        surface: Surface,
        anchor: Option<ViewportAnchor>,
    ) -> &mut Self {
        self.open_focused(surface, None, anchor, None)
    }

    fn open_focused(
        &mut self,
        surface: Surface,
        destination: Option<NavDestination>,
        anchor: Option<ViewportAnchor>,
        focus: Option<&str>,
    ) -> &mut Self {
        let caller = self.caller();
        self.send(NavEvent::Open {
            caller,
            surface,
            destination,
            anchor,
            focus: focus.map(Into::into),
        })
    }

    fn play(&mut self, anchor: Option<ViewportAnchor>) -> OpId {
        let caller = self.caller();
        self.send(NavEvent::PlayStarted {
            caller,
            anchor,
            focus: None,
        });
        self.view()
            .playback
            .unwrap_or_else(|| panic!("{}: no playback layer", self.name))
    }

    fn back(&mut self) -> &mut Self {
        self.back_from(None)
    }

    fn back_from(&mut self, anchor: Option<ViewportAnchor>) -> &mut Self {
        self.send(NavEvent::Back {
            source: BackSource::System,
            context: BackContext::default(),
            anchor,
            focus: None,
        })
    }

    fn home(&mut self) -> &mut Self {
        self.send(NavEvent::Home {
            anchor: None,
            focus: None,
        })
    }

    fn restored(&self) -> (FrameId, Option<ViewportAnchor>) {
        self.effects
            .iter()
            .find_map(|effect| match effect {
                NavEffect::Restore { frame, anchor, .. } => {
                    Some((*frame, anchor.clone()))
                }
                _ => None,
            })
            .unwrap_or_else(|| panic!("{}: no Restore", self.name))
    }

    fn restored_focus(&self) -> Option<String> {
        self.effects.iter().find_map(|effect| match effect {
            NavEffect::Restore { focus, .. } => focus.clone(),
            _ => None,
        })
    }

    fn resolve_op(&self) -> OpId {
        self.effects
            .iter()
            .find_map(|effect| match effect {
                NavEffect::ResolveRestore { op, .. } => Some(*op),
                _ => None,
            })
            .unwrap_or_else(|| panic!("{}: no ResolveRestore", self.name))
    }

    fn persists(&self) -> bool {
        self.effects
            .iter()
            .any(|effect| matches!(effect, NavEffect::Persist { .. }))
    }

    fn resolved(&mut self, op: OpId, missing_items: Vec<ItemKey>) -> &mut Self {
        self.send(NavEvent::Effect {
            op,
            result: NavResult::Resolved {
                missing_items,
                missing_collections: Vec::new(),
            },
        })
    }

    fn finish(&self, fixtures: &mut Fixtures) {
        fixtures.insert(
            &self.name,
            json!({
                "version": 1, "kind": "trace", "description": self.description,
                "form": self.form, "events": self.events, "steps": self.steps,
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

const FORMS: [(FormFactor, &str); 4] = [
    (FormFactor::Desktop, "desktop"),
    (FormFactor::DesktopTenFoot, "desktop_tenfoot"),
    (FormFactor::Phone, "phone"),
    (FormFactor::Tv, "tv"),
];

/// S10: browse, detail, play, stop and Back return to the same logical item
/// and viewport, on every form factor.
fn s10(f: &mut Fixtures) {
    for (form, suffix) in FORMS {
        let mut t = Trace::new(
            &format!(
                "s10_browse_detail_play_stop_back_returns_to_item_and_viewport_{suffix}"
            ),
            "S10: from a scrolled library grid open a title, play it, stop, then Back. Stop returns to the same detail visit with its viewport; Back returns to the grid frame with the anchor item and offset it was left at.",
            form,
        );
        t.select(NavDestination::Libraries);
        let grid = t.top().id;
        t.open(detail(ItemKind::Movie, 7), anchor("movie:7", 42, 18));
        let detail_frame = t.top().clone();
        assert_eq!(t.restored(), (detail_frame.id, None), "fresh visit");
        let op = t.play(anchor("action:resume", 0, 120));
        t.send(NavEvent::PlaybackEnded { op });
        assert_eq!(
            t.restored(),
            (detail_frame.id, anchor("action:resume", 0, 120))
        );
        assert_eq!(t.top().visit, detail_frame.visit, "same visit");
        t.back();
        assert_eq!(t.restored(), (grid, anchor("movie:7", 42, 18)));
        assert_eq!(t.view().destination, NavDestination::Libraries);
        assert_eq!(t.view().depth, 1);
        t.finish(f);
    }

    let mut t = Trace::new(
        "s10_back_during_playback_stops_then_returns",
        "S10: Back while playing (or while the launch is pending) stops that playback layer and shows the detail it was started from, with its viewport; a second Back reaches the grid.",
        FormFactor::Tv,
    );
    t.select(NavDestination::Libraries);
    t.open(detail(ItemKind::Episode, 3), anchor("episode:3", 5, 0));
    let op = t.play(anchor("action:play", 0, 0));
    t.back();
    assert!(t.effects.contains(&NavEffect::StopPlayback { op }));
    t.send(NavEvent::PlaybackEnded { op });
    assert!(t.effects.is_empty(), "the stopped layer's end is consumed");
    t.back();
    assert_eq!(t.restored().1, anchor("episode:3", 5, 0));
    t.finish(f);
}

/// D15: playback started from a card returns to where Play was pressed.
fn d15(f: &mut Fixtures) {
    for (form, suffix) in FORMS {
        let mut t = Trace::new(
            &format!("d15_card_play_returns_to_the_grid_{suffix}"),
            "D15: Play on a grid card opens no detail; stopping returns to the grid frame with its anchor.",
            form,
        );
        t.select(NavDestination::Libraries);
        let grid = t.top().id;
        let op = t.play(anchor("movie:9", 30, 4));
        assert_eq!(t.view().depth, 1);
        t.send(NavEvent::PlaybackEnded { op });
        assert_eq!(t.restored(), (grid, anchor("movie:9", 30, 4)));
        t.finish(f);
    }

    let mut t = Trace::new(
        "d15_home_row_play_returns_home_and_a_left_visit_cannot_play",
        "D15 for a Home row (the desktop channel caller): Play keeps the Home frame as caller and stopping returns there with its anchor. A Play admitted for a Home visit the user has since left opens nothing.",
        FormFactor::DesktopTenFoot,
    );
    let home = t.top().id;
    let op = t.play(anchor("channel:2", 2, 640));
    t.send(NavEvent::PlaybackEnded { op });
    assert_eq!(t.restored(), (home, anchor("channel:2", 2, 640)));
    let stale = t.caller();
    t.select(NavDestination::Libraries);
    t.home();
    assert_ne!(t.caller(), stale, "Home again is a new visit");
    t.send(NavEvent::PlayStarted {
        caller: stale,
        anchor: None,
        focus: None,
    });
    assert_eq!(t.view().playback, None);
    t.finish(f);
}

/// D14: Back at a root.
fn d14(f: &mut Fixtures) {
    for (form, suffix) in FORMS {
        let home_back = match form {
            FormFactor::Phone | FormFactor::Tv => BackAction::ExitApp,
            _ => BackAction::StayOnSurface,
        };
        // TV's on-screen Back at a destination root has always gone Home, as
        // its remote's Back does there; elsewhere an on-screen Back at a
        // root (the desktop header's) stays.
        let explicit_back = match form {
            FormFactor::Tv => BackAction::ReturnHome,
            _ => BackAction::StayOnSurface,
        };
        let mut t = Trace::new(
            &format!("d14_back_at_a_non_home_root_goes_home_{suffix}"),
            "D14: system Back at the Collections, Libraries or Channels root goes Home; at Home it exits on Android and does nothing on desktop. An on-screen Back at a root goes Home on TV and stays elsewhere.",
            form,
        );
        for destination in [
            NavDestination::Collections,
            NavDestination::Libraries,
            NavDestination::Channels,
        ] {
            t.select(destination);
            assert_eq!(t.view().system_back, BackAction::ReturnHome);
            assert_eq!(t.view().explicit_back, explicit_back);
            t.send(NavEvent::Back {
                source: BackSource::Explicit,
                context: BackContext::default(),
                anchor: None,
                focus: None,
            });
            if explicit_back == BackAction::ReturnHome {
                assert_eq!(t.view().destination, NavDestination::Home);
                t.select(destination);
            }
            assert_eq!(t.view().destination, destination);
            t.back();
            assert_eq!(t.view().destination, NavDestination::Home);
        }
        assert_eq!(t.view().explicit_back, BackAction::StayOnSurface);
        assert_eq!(t.view().system_back, home_back);
        t.back();
        let exits = t.effects.contains(&NavEffect::ExitApp);
        assert_eq!(exits, home_back == BackAction::ExitApp);
        t.finish(f);
    }

    let mut t = Trace::new(
        "d14_destination_change_drops_frames_above_the_root",
        "D14 needs it: choosing another destination drops the previous destination's frames, so Back from the new root goes Home instead of landing on a stale frame.",
        FormFactor::DesktopTenFoot,
    );
    t.open(detail(ItemKind::Movie, 1), anchor("movie:1", 0, 0));
    assert_eq!(t.view().depth, 2);
    t.select(NavDestination::Libraries);
    t.open(detail(ItemKind::Movie, 2), anchor("movie:2", 3, 0));
    t.back();
    assert_eq!(t.view().destination, NavDestination::Libraries);
    assert_eq!(t.view().depth, 1);
    t.back();
    assert_eq!(t.view().destination, NavDestination::Home);
    assert_eq!(t.view().depth, 1);
    t.finish(f);

    let mut t = Trace::new(
        "back_policy_overlays_and_recovery",
        "Back closes diagnostics first; on a recovery surface the phone exits and TV keeps the surface.",
        FormFactor::Phone,
    );
    t.open(detail(ItemKind::Movie, 1), None);
    t.send(NavEvent::Back {
        source: BackSource::System,
        context: BackContext {
            diagnostics: true,
            recovery: false,
        },
        anchor: None,
        focus: None,
    });
    assert_eq!(t.effects, [NavEffect::CloseDiagnostics]);
    assert_eq!(t.view().depth, 2);
    t.send(NavEvent::Back {
        source: BackSource::System,
        context: BackContext {
            diagnostics: false,
            recovery: true,
        },
        anchor: None,
        focus: None,
    });
    assert_eq!(t.effects, [NavEffect::ExitApp]);
    t.finish(f);
    let tv = back_action(
        FormFactor::Tv,
        BackSource::System,
        BackContext {
            diagnostics: false,
            recovery: true,
        },
        false,
        1,
        NavDestination::Home,
    );
    assert_eq!(tv, BackAction::StayOnSurface);

    let mut t = Trace::new(
        "root_anchor_survives_a_destination_switch",
        "Each destination's root keeps its last anchor: leaving the grid for Home and coming back, through the header or after Back went Home, restores the grid where it was left, as a new visit.",
        FormFactor::Phone,
    );
    t.select(NavDestination::Libraries);
    let first = t.top().clone();
    t.select_from(NavDestination::Home, anchor("movie:4", 42, 18));
    t.select(NavDestination::Libraries);
    assert_eq!(t.restored().1, anchor("movie:4", 42, 18));
    assert_ne!(t.top().visit, first.visit, "a new root visit");
    t.back_from(anchor("movie:8", 80, 2));
    assert_eq!(t.view().destination, NavDestination::Home);
    t.select(NavDestination::Libraries);
    assert_eq!(t.restored().1, anchor("movie:8", 80, 2));
    t.finish(f);
}

/// The return targets each host kept itself before (D17).
fn returns(f: &mut Fixtures) {
    for (form, suffix) in [
        (FormFactor::Desktop, "desktop"),
        (FormFactor::Phone, "phone"),
    ] {
        let mut t = Trace::new(
            &format!(
                "collection_child_returns_to_its_caller_destination_{suffix}"
            ),
            "A collection opened from Home shows under Collections; a detail opened from it returns to the collection, and Back from the collection returns to Home's frame and anchor (desktop collection_return, phone collection frames).",
            form,
        );
        let home = t.top().id;
        t.open_focused(
            members(1),
            Some(NavDestination::Collections),
            anchor("collection:1", 3, 40),
            None,
        );
        assert_eq!(t.view().destination, NavDestination::Collections);
        assert_eq!(t.view().below.as_ref().unwrap().id, home);
        let child = t.top().id;
        t.open(detail(ItemKind::Movie, 5), anchor("movie:5", 7, 0));
        assert_eq!(t.view().destination, NavDestination::Collections);
        t.back();
        assert_eq!(t.restored(), (child, anchor("movie:5", 7, 0)));
        t.back();
        assert_eq!(t.restored(), (home, anchor("collection:1", 3, 40)));
        assert_eq!(t.view().destination, NavDestination::Home);
        t.finish(f);
    }

    let mut t = Trace::new(
        "search_result_detail_returns_to_search_then_its_caller",
        "Desktop search over a grid: a result's detail returns to the search frame with its anchor, and Back from search returns to the grid it was opened over (search_detail_return).",
        FormFactor::Desktop,
    );
    t.select(NavDestination::Libraries);
    let grid = t.top().id;
    t.open(Surface::Search, anchor("movie:2", 12, 0));
    assert_eq!(t.view().destination, NavDestination::Libraries);
    let search = t.top().id;
    t.open(detail(ItemKind::Series, 6), anchor("result:4", 4, 0));
    t.back();
    assert_eq!(t.restored(), (search, anchor("result:4", 4, 0)));
    t.back();
    assert_eq!(t.restored(), (grid, anchor("movie:2", 12, 0)));
    t.finish(f);

    let mut t = Trace::new(
        "expired_search_frame_is_skipped_by_back",
        "A search session replaced while its result's detail is shown expires its frame: Back from the detail returns to the grid below, never to the old search (the search generation fence).",
        FormFactor::Desktop,
    );
    t.select(NavDestination::Libraries);
    let grid = t.top().id;
    t.open(Surface::Search, anchor("movie:2", 12, 0));
    let search = t.top().id;
    t.open(detail(ItemKind::Movie, 3), anchor("result:1", 1, 0));
    let shown = t.top().id;
    t.send(NavEvent::Expire { frame: search });
    assert!(t.effects.is_empty(), "the top is unchanged");
    assert_eq!((t.top().id, t.view().depth), (shown, 2));
    t.back();
    assert_eq!(t.restored(), (grid, anchor("movie:2", 12, 0)));
    t.send(NavEvent::Expire { frame: grid });
    assert_eq!(t.view().depth, 1, "the root never expires");
    t.finish(f);

    let mut t = Trace::new(
        "per_visit_anchor_and_focus_a_b_a",
        "Anchors and focus are kept per visit, not per route (ten-foot detail returns): A, then B, then A again starts fresh; Back returns to B, then to the first A with its own anchor and focused action.",
        FormFactor::DesktopTenFoot,
    );
    t.select(NavDestination::Libraries);
    t.open(detail(ItemKind::Movie, 1), anchor("movie:1", 0, 0));
    let first = t.top().clone();
    t.open_focused(
        detail(ItemKind::Movie, 2),
        None,
        anchor("rail:similar", 0, 860),
        Some("similar:2"),
    );
    t.open_focused(
        detail(ItemKind::Movie, 1),
        None,
        anchor("rail:similar", 0, 1400),
        Some("similar:1"),
    );
    assert_eq!(t.restored().1, None, "the second A starts fresh");
    assert_ne!(t.top().id, first.id);
    t.back();
    assert_eq!(t.restored().1, anchor("rail:similar", 0, 1400));
    assert_eq!(t.restored_focus().as_deref(), Some("similar:1"));
    t.back();
    assert_eq!(t.restored(), (first.id, anchor("rail:similar", 0, 860)));
    assert_eq!(t.restored_focus().as_deref(), Some("similar:2"));
    t.finish(f);

    let mut t = Trace::new(
        "editor_and_settings_frames_return_to_their_caller",
        "The ten-foot desktop editor and the settings pages are frames over their caller: Back returns to that caller with its anchor and focus (EditorReturn, a pushed settings view).",
        FormFactor::DesktopTenFoot,
    );
    t.select(NavDestination::Libraries);
    t.open(detail(ItemKind::Movie, 4), anchor("movie:4", 9, 0));
    let shown = t.top().id;
    t.open_focused(
        Surface::Editor,
        None,
        anchor("action:edit", 0, 300),
        Some("action:edit"),
    );
    t.back();
    assert_eq!(t.restored(), (shown, anchor("action:edit", 0, 300)));
    assert_eq!(t.restored_focus().as_deref(), Some("action:edit"));
    t.back();
    let grid = t.top().id;
    t.open(Surface::Settings, anchor("movie:4", 9, 0));
    assert_eq!(t.view().below.as_ref().unwrap().id, grid);
    t.back();
    assert_eq!(t.restored(), (grid, anchor("movie:4", 9, 0)));
    t.finish(f);

    let mut t = Trace::new(
        "tv_home_children_and_detail_chain",
        "TV: Home's children are destination roots and a detail returns to the child or detail it was opened from (TvHomeChild, TvReturnTarget); a collection opened in Collections offers Back to Collections.",
        FormFactor::Tv,
    );
    t.select(NavDestination::Libraries);
    t.open_focused(
        detail(ItemKind::Series, 1),
        None,
        anchor("series:1", 6, 0),
        Some("series:1"),
    );
    let series = t.top().id;
    t.open_focused(
        detail(ItemKind::Episode, 2),
        None,
        anchor("rail:episodes", 3, 0),
        Some("episode:2"),
    );
    t.back();
    assert_eq!(t.restored(), (series, anchor("rail:episodes", 3, 0)));
    assert_eq!(t.restored_focus().as_deref(), Some("episode:2"));
    t.back();
    assert_eq!(t.restored().1, anchor("series:1", 6, 0));
    assert_eq!(t.restored_focus().as_deref(), Some("series:1"));
    t.back();
    assert_eq!(t.view().destination, NavDestination::Home);
    t.select(NavDestination::Search);
    let search = t.top().id;
    t.open(detail(ItemKind::Movie, 3), anchor("result:3", 3, 0));
    t.back();
    assert_eq!(t.restored(), (search, anchor("result:3", 3, 0)));
    t.select(NavDestination::Collections);
    let directory = t.top().id;
    t.open(members(2), anchor("collection:2", 1, 0));
    assert_eq!(t.view().below.as_ref().unwrap().id, directory);
    t.back();
    assert_eq!(t.restored(), (directory, anchor("collection:2", 1, 0)));
    t.finish(f);
}

/// I2: late and repeated results.
fn late(f: &mut Fixtures) {
    let mut t = Trace::new(
        "late_play_after_back_opens_nothing",
        "S6 for navigation: a Play admitted for a detail visit the user already left opens no playback layer, and reopening the same title at the same depth is a new visit the old token cannot use.",
        FormFactor::Phone,
    );
    t.open(detail(ItemKind::Movie, 4), anchor("movie:4", 2, 0));
    let stale = t.caller();
    t.back();
    t.open(detail(ItemKind::Movie, 4), anchor("movie:4", 2, 0));
    assert_ne!(t.caller().visit, stale.visit);
    assert_ne!(t.caller().frame, stale.frame);
    t.send(NavEvent::PlayStarted {
        caller: stale,
        anchor: None,
        focus: None,
    });
    assert_eq!(t.view().playback, None);
    t.finish(f);

    let mut t = Trace::new(
        "late_open_after_back_opens_nothing",
        "A detail open that completes after the user left its caller (a hydration or a selected result's read) opens nothing: the caller token no longer names the top frame.",
        FormFactor::Phone,
    );
    t.select(NavDestination::Search);
    t.open(detail(ItemKind::Movie, 1), anchor("result:1", 1, 0));
    let stale = t.caller();
    t.back();
    t.send(NavEvent::Open {
        caller: stale,
        surface: detail(ItemKind::Movie, 2),
        destination: None,
        anchor: None,
        focus: None,
    });
    assert!(t.effects.is_empty());
    assert_eq!(t.view().depth, 1);
    t.finish(f);

    let mut t = Trace::new(
        "repeated_or_old_playback_end_is_dropped",
        "A playback end is consumed once: a repeated end, or the end of an older layer after a newer Play, restores nothing.",
        FormFactor::Desktop,
    );
    t.open(detail(ItemKind::Movie, 5), None);
    let first = t.play(None);
    t.send(NavEvent::PlaybackEnded { op: first });
    t.send(NavEvent::PlaybackEnded { op: first });
    assert!(t.effects.is_empty());
    let second = t.play(None);
    assert_ne!(first, second);
    t.send(NavEvent::PlaybackEnded { op: first });
    assert!(t.effects.is_empty());
    assert_eq!(t.view().playback, Some(second));
    t.finish(f);

    let mut t = Trace::new(
        "playback_keeps_its_first_caller",
        "While a playback layer is open a further Play (a continuation to the next episode) keeps the first caller and its anchor, so stopping returns where the first Play was pressed (the desktop's first-capture rule).",
        FormFactor::Desktop,
    );
    t.select(NavDestination::Libraries);
    t.open(detail(ItemKind::Episode, 1), anchor("episode:1", 1, 0));
    let shown = t.top().id;
    let op = t.play(anchor("action:resume", 0, 80));
    t.send(NavEvent::PlayStarted {
        caller: t.caller(),
        anchor: anchor("action:play_next", 0, 0),
        focus: None,
    });
    assert_eq!(t.view().playback, Some(op));
    t.send(NavEvent::PlaybackEnded { op });
    assert_eq!(t.restored(), (shown, anchor("action:resume", 0, 80)));
    t.finish(f);

    let mut t = Trace::new(
        "open_while_playing_stops_playback_then_opens",
        "Explicit navigation while playing (a detail or a destination) abandons the playback layer first; the old layer's late end restores nothing.",
        FormFactor::Desktop,
    );
    t.open(detail(ItemKind::Movie, 1), anchor("movie:1", 1, 0));
    let op = t.play(anchor("action:play", 0, 0));
    t.open(detail(ItemKind::Movie, 2), anchor("ignored", 0, 0));
    assert_eq!(t.effects[0], NavEffect::StopPlayback { op });
    assert_eq!(t.view().playback, None);
    assert_eq!(t.view().depth, 3);
    t.send(NavEvent::PlaybackEnded { op });
    assert!(t.effects.is_empty());
    t.back();
    assert_eq!(t.restored().1, anchor("action:play", 0, 0));
    let op = t.play(None);
    t.select(NavDestination::Collections);
    assert!(t.effects.contains(&NavEffect::StopPlayback { op }));
    t.finish(f);

    let mut t = Trace::new(
        "authority_change_drops_playback_and_another_account_starts_at_home",
        "S9 for navigation: a new epoch of the same account keeps the frames and drops the playback layer, so its late end restores nothing; another account starts over at Home.",
        FormFactor::Tv,
    );
    t.open(detail(ItemKind::Series, 6), anchor("series:6", 1, 0));
    let op = t.play(None);
    let stale = t.caller();
    t.send(NavEvent::Bind {
        authority: Some(authority("account-a", 2)),
    });
    assert_eq!(t.view().depth, 2);
    assert_ne!(t.caller(), stale, "tokens carry the epoch");
    t.send(NavEvent::PlaybackEnded { op });
    assert!(t.effects.is_empty());
    t.send(NavEvent::Bind {
        authority: Some(authority("account-b", 3)),
    });
    assert_eq!(t.view().depth, 1);
    assert_eq!(t.view().destination, NavDestination::Home);
    t.finish(f);

    let mut t = Trace::new(
        "corpus_change_keeps_playback_and_drops_missing_frames",
        "A corpus change alone (a library scan) keeps the playback layer and reads back which frames' items still exist; a removed title's frame is dropped, and the layer then returns to the frame below it.",
        FormFactor::Desktop,
    );
    t.select(NavDestination::Libraries);
    let grid = t.top().id;
    t.open(detail(ItemKind::Movie, 3), anchor("movie:3", 3, 0));
    let op = t.play(None);
    t.send(NavEvent::Bind {
        authority: Some(authority_at("account-a", 1, 8)),
    });
    assert_eq!(t.view().playback, Some(op));
    let read = t.resolve_op();
    t.send(NavEvent::Bind {
        authority: Some(authority_at("account-a", 1, 9)),
    });
    let read_again = t.resolve_op();
    t.resolved(read, vec![item(ItemKind::Movie, 3)]);
    assert!(t.effects.is_empty(), "the older read answers nothing");
    t.resolved(read_again, vec![item(ItemKind::Movie, 3)]);
    assert_eq!(t.view().depth, 1);
    assert!(t.effects.is_empty(), "the player stays on screen");
    t.send(NavEvent::PlaybackEnded { op });
    assert_eq!(t.restored(), (grid, anchor("movie:3", 3, 0)));
    t.finish(f);

    let mut t = Trace::new(
        "revoked_library_frames_are_dropped",
        "Frames whose item belongs to a library the account may no longer see are dropped (the phone rule): a revoked caller below the top is skipped by Back, and a revoked top returns to the frame below.",
        FormFactor::Phone,
    );
    t.select(NavDestination::Libraries);
    t.open(detail_in(ItemKind::Movie, 1, 1), anchor("movie:1", 1, 0));
    t.open(detail_in(ItemKind::Movie, 2, 2), anchor("similar:2", 0, 0));
    t.send(NavEvent::Permitted {
        libraries: vec![library(2)],
    });
    assert!(t.effects.is_empty());
    assert_eq!(t.view().depth, 2);
    t.send(NavEvent::Permitted {
        libraries: Vec::new(),
    });
    assert_eq!(t.view().depth, 1);
    assert_eq!(t.restored().1, anchor("movie:1", 1, 0));
    t.finish(f);

    let mut t = Trace::new(
        "frames_are_bounded_and_keep_their_root",
        "I3: the live stack holds at most 64 frames; the oldest frame above the root goes first, and an equal surface on top is not pushed twice.",
        FormFactor::DesktopTenFoot,
    );
    let root = t.top().id;
    for n in 0..70 {
        t.open(detail(ItemKind::Movie, n), None);
    }
    t.open(detail(ItemKind::Movie, 69), None);
    assert_eq!(t.view().depth as usize, MAX_FRAMES);
    for _ in 1..MAX_FRAMES {
        t.back();
    }
    assert_eq!(t.top().id, root);
    t.finish(f);
}

/// A stack stored by one process, as bytes.
fn stored_stack(f: &mut Fixtures) -> Vec<u8> {
    let mut t = Trace::new(
        "restore_stores_the_stack_at_discrete_moments",
        "I5: once the host delivered its (empty) slot, every discrete change and every state save stores the stack as bytes; a state save for a frame the user already left is dropped. The playback layer is never stored.",
        FormFactor::Phone,
    );
    assert!(!t.persists(), "nothing is stored before the slot was read");
    t.nothing_stored();
    assert!(t.persists());
    t.select(NavDestination::Libraries);
    t.open(
        detail_in(ItemKind::Series, 1, 1),
        anchor("series:1", 42, 18),
    );
    t.open(
        Surface::Detail {
            item: ItemKey {
                series: Some(media(1)),
                ..item(ItemKind::Season, 2)
            },
        },
        anchor("season:2", 1, 0),
    );
    let stale = t.caller();
    t.open(
        detail_in(ItemKind::Episode, 3, 1),
        anchor("episode:3", 4, 0),
    );
    t.send(NavEvent::Observe {
        caller: t.caller(),
        anchor: anchor("cast:9", 2, 30),
        focus: None,
    });
    assert!(t.persists(), "a state save stores the new anchor");
    t.send(NavEvent::Observe {
        caller: stale,
        anchor: anchor("late", 0, 0),
        focus: None,
    });
    assert!(t.effects.is_empty(), "a late state save is dropped");
    let bytes = t.persisted.clone().unwrap();
    t.play(anchor("cast:9", 2, 30));
    assert!(!t.persists(), "the playback layer is not stored");
    t.finish(f);
    bytes
}

/// I5 and the restore admission each host ran with its own reads.
fn restore(f: &mut Fixtures) {
    let bytes = stored_stack(f);
    let restored = |t: &mut Trace| {
        t.send(NavEvent::Restored {
            slot: PERSIST_SLOT.into(),
            bytes: bytes.clone(),
        });
    };

    let mut t = Trace::unbound(
        "restore_admits_the_stored_stack_after_reads",
        "I5 after process death: the stored stack waits while the host reads which items still exist (the phone's restore admission, now an effect); a missing title's frame is dropped, the rest return with their identities and anchors, and only then is the stack stored again.",
        FormFactor::Phone,
    );
    t.send(NavEvent::Bind {
        authority: Some(authority("account-a", 2)),
    });
    restored(&mut t);
    let op = t.resolve_op();
    assert_eq!(t.view().restore, RestoreState::Resolving);
    assert!(!t.persists(), "the stored stack is not overwritten");
    assert_eq!(t.view().depth, 1);
    t.resolved(
        op,
        vec![ItemKey {
            series: Some(media(1)),
            ..item(ItemKind::Season, 2)
        }],
    );
    assert_eq!(t.view().restore, RestoreState::Idle);
    assert_eq!(t.view().depth, 3, "the missing season is dropped");
    assert_eq!(t.restored().1, anchor("cast:9", 2, 30));
    assert!(t.persists());
    t.back();
    assert_eq!(t.restored().1, anchor("season:2", 1, 0));
    t.back();
    assert_eq!(t.restored().1, anchor("series:1", 42, 18));
    assert_eq!(t.view().destination, NavDestination::Libraries);
    t.finish(f);

    let mut t = Trace::unbound(
        "restore_failure_waits_for_retry_and_drops_late_reads",
        "A failed restore read keeps the stored stack for Retry; a late answer to an older read, or one issued under an older session, admits nothing.",
        FormFactor::Tv,
    );
    t.send(NavEvent::Bind {
        authority: Some(authority("account-a", 2)),
    });
    restored(&mut t);
    let first = t.resolve_op();
    t.send(NavEvent::Effect {
        op: first,
        result: NavResult::Failed,
    });
    assert_eq!(t.view().restore, RestoreState::Failed);
    t.resolved(first, Vec::new());
    assert_eq!(t.view().restore, RestoreState::Failed);
    t.send(NavEvent::RetryRestore);
    let retry = t.resolve_op();
    t.send(NavEvent::Bind {
        authority: Some(authority("account-a", 3)),
    });
    let reissued = t.resolve_op();
    t.resolved(retry, Vec::new());
    assert_eq!(t.view().restore, RestoreState::Resolving);
    t.resolved(reissued, Vec::new());
    assert_eq!(t.view().restore, RestoreState::Idle);
    assert_eq!(t.view().depth, 4);
    t.finish(f);

    let mut t = Trace::unbound(
        "navigation_during_restore_abandons_the_stored_stack",
        "Choosing a destination while a stored stack waits abandons it: the new stack is stored, and the late read answers nothing.",
        FormFactor::Phone,
    );
    t.send(NavEvent::Bind {
        authority: Some(authority("account-a", 2)),
    });
    restored(&mut t);
    let op = t.resolve_op();
    t.select(NavDestination::Collections);
    assert_eq!(t.view().restore, RestoreState::Idle);
    assert!(t.persists());
    t.resolved(op, Vec::new());
    assert!(t.effects.is_empty());
    assert_eq!(t.view().destination, NavDestination::Collections);
    t.finish(f);

    let mut t = Trace::unbound(
        "restore_refuses_another_account",
        "I5: a stack stored for another account (or malformed bytes) is never admitted; the fresh stack is stored over it.",
        FormFactor::Phone,
    );
    t.send(NavEvent::Bind {
        authority: Some(authority("account-b", 1)),
    });
    restored(&mut t);
    assert!(
        !t.effects
            .iter()
            .any(|e| matches!(e, NavEffect::ResolveRestore { .. }))
    );
    assert!(t.persists());
    let mut damaged = bytes.clone();
    damaged.push(0);
    t.send(NavEvent::Bind {
        authority: Some(authority("account-a", 1)),
    });
    t.send(NavEvent::Restored {
        slot: PERSIST_SLOT.into(),
        bytes: damaged,
    });
    assert_eq!(t.view().restore, RestoreState::Idle);
    t.send(NavEvent::Bind { authority: None });
    assert!(
        t.effects.contains(&NavEffect::Persist {
            slot: PERSIST_SLOT.into(),
            bytes: Vec::new(),
        }),
        "signing out clears the slot"
    );
    t.finish(f);
}

/// Identities minted after a restore start above every frame and visit the
/// stored process minted, also for frames it closed, so host state kept per
/// frame (a collection's layout, a TV rail) never passes to another frame.
/// The stored frames' identities are what hosts keep frame routes for.
fn identities(f: &mut Fixtures) {
    let mut t = Trace::new(
        "restored_identities_start_above_closed_frames_before",
        "Before process death: a Play mints an operation, then a collection frame opens and closes; the stored stack holds only the root.",
        FormFactor::Phone,
    );
    t.nothing_stored();
    let op = t.play(None);
    t.send(NavEvent::PlaybackEnded { op });
    t.open(members(1), anchor("collection:1", 0, 0));
    let closed = t.top().clone();
    t.back();
    let bytes = t.persisted.clone().expect("the stack is stored");
    assert_eq!(stored_frames(&bytes), vec![t.top().id]);
    t.finish(f);

    let mut t = Trace::unbound(
        "restored_identities_start_above_closed_frames",
        "After process death the stored root is admitted, and the next frame opened gets an identity above every frame and visit minted before, the closed collection frame's included.",
        FormFactor::Phone,
    );
    t.send(NavEvent::Bind {
        authority: Some(authority("account-a", 2)),
    });
    t.send(NavEvent::Restored {
        slot: PERSIST_SLOT.into(),
        bytes,
    });
    let op = t.resolve_op();
    t.resolved(op, Vec::new());
    t.open(members(2), None);
    assert!(
        t.top().id > closed.id && t.top().visit > closed.visit,
        "a closed frame's identity is never minted again: {:?} after {:?}",
        t.top(),
        closed,
    );
    t.finish(f);
}

fn identity() -> ShellIdentity {
    ShellIdentity {
        server_url: "https://ferrex.test".into(),
        account_id: "account-a".into(),
        login_generation: "login-1".into(),
        server_id: "server-1".into(),
    }
}

fn envelope() -> ShellEnvelope {
    ShellEnvelope {
        identity: identity(),
        tab: ShellTab::Series,
        movie_library_id: Some("lib-movies".into()),
        series_library_id: Some("lib-series".into()),
        frame_routes: vec![
            ShellFrameRoute {
                frame: 3,
                route: "route:series:1".into(),
            },
            ShellFrameRoute {
                frame: 5,
                route: "route:episode:3".into(),
            },
        ],
        browse_layout: ShellLayout::Posters,
        collection_layout: ShellLayout::Wide,
        libraries: vec![ShellLibraryView {
            library_id: "lib-series".into(),
            tab: ShellTab::Series,
            sort: "TitleAsc".into(),
            filter: "All".into(),
            layout: Some(ShellLayout::Wide),
            browse: None,
        }],
        viewports: vec![ShellViewport {
            key: "library:Series:lib-series:Posters:query:all".into(),
            item_id: Some("series:1".into()),
            index: 42,
            offset: 18,
        }],
        layout_visits: vec![ShellLayoutVisit {
            key: "visit-1".into(),
            view: "Library".into(),
            mode: "Posters".into(),
        }],
        search_query: "Wörk ✓".into(),
        search_result_tab: "Movies".into(),
    }
}

/// I5: the phone shell envelope as validated bytes.
fn envelopes(f: &mut Fixtures) {
    let value = envelope();
    let bytes = shell_envelope::encode(&value).unwrap();
    assert_eq!(shell_envelope::decode(&bytes), Some(value.clone()));
    f.insert(
        "envelope_round_trip",
        json!({
            "version": 1, "kind": "envelope",
            "description": "I5: a phone shell envelope encodes to these bytes and decodes back unchanged.",
            "envelope": value, "bytes": bytes, "decoded": value,
        }),
    );

    let mut over = envelope();
    over.frame_routes = (0..20)
        .map(|n| ShellFrameRoute {
            frame: n,
            route: format!("route:movie:{n}"),
        })
        .collect();
    over.viewports = (0..40)
        .map(|n| ShellViewport {
            key: format!("viewport-{n}"),
            item_id: None,
            index: n,
            offset: 0,
        })
        .collect();
    over.search_query = "q".repeat(MAX_SEARCH_CHARS + 10);
    let bytes = shell_envelope::encode(&over).unwrap();
    let decoded = shell_envelope::decode(&bytes).unwrap();
    assert_eq!(decoded.frame_routes.len(), MAX_FRAME_ROUTES);
    assert_eq!(decoded.frame_routes[0].route, "route:movie:4");
    assert_eq!(decoded.viewports.len(), MAX_ANCHORS);
    assert_eq!(decoded.search_query.chars().count(), MAX_SEARCH_CHARS);
    f.insert(
        "envelope_bounds_keep_the_newest_entries",
        json!({
            "version": 1, "kind": "envelope",
            "description": "I3 and I5: at most 16 frame routes (one per stored navigation frame), 32 viewports and a 4096-character search draft; the newest entries are kept.",
            "envelope": over, "bytes": bytes, "decoded": decoded,
        }),
    );

    let mut huge = envelope();
    huge.libraries = (0..16)
        .map(|n| ShellLibraryView {
            library_id: format!("lib-{n}"),
            tab: ShellTab::Movies,
            sort: "TitleAsc".into(),
            filter: "All".into(),
            layout: None,
            browse: Some("b".repeat(8000)),
        })
        .collect();
    let bytes = shell_envelope::encode(&huge).unwrap();
    assert!(bytes.len() <= shell_envelope::MAX_BYTES);
    let decoded = shell_envelope::decode(&bytes).unwrap();
    assert!(decoded.libraries.len() < 16);
    assert_eq!(decoded.libraries.last().unwrap().library_id, "lib-15");
    f.insert(
        "envelope_over_64_kib_drops_the_oldest",
        json!({
            "version": 1, "kind": "envelope",
            "description": "I5: an envelope over 64 KiB drops its oldest entries until it fits.",
            "envelope": huge, "bytes": bytes, "decoded": decoded,
        }),
    );

    let good = shell_envelope::encode(&envelope()).unwrap();
    let mut rejected = Vec::new();
    let mut wrong_version = good.clone();
    wrong_version[4] = 1;
    rejected.push(("wrong_version", wrong_version));
    let mut blank = envelope();
    blank.identity.server_id = " ".into();
    rejected.push(("blank_identity", write_unchecked(&blank)));
    let mut trailing = good.clone();
    trailing.push(0);
    rejected.push(("trailing_byte", trailing));
    rejected.push(("truncated", good[..good.len() - 1].to_vec()));
    rejected.push(("empty", Vec::new()));
    for (name, bytes) in &rejected {
        assert_eq!(shell_envelope::decode(bytes), None, "{name}");
    }
    f.insert(
        "envelope_rejects_malformed_bytes",
        json!({
            "version": 1, "kind": "rejected",
            "description": "I5: a wrong version, a blank identity part, trailing or missing bytes and empty input decode to nothing.",
            "cases": rejected.iter().map(|(name, bytes)| json!({ "name": name, "bytes": bytes })).collect::<Vec<_>>(),
        }),
    );
}

/// Bytes for an envelope the encoder would refuse, written field by field.
fn write_unchecked(value: &ShellEnvelope) -> Vec<u8> {
    let good = shell_envelope::encode(&ShellEnvelope {
        identity: identity(),
        ..value.clone()
    })
    .unwrap();
    // Replace the server id ("server-1", the fourth text) in place.
    let id = identity().server_id;
    let at = good
        .windows(id.len())
        .position(|window| window == id.as_bytes())
        .unwrap();
    let mut out = good[..at - 4].to_vec();
    let blank = value.identity.server_id.as_bytes();
    out.extend_from_slice(&(blank.len() as u32).to_le_bytes());
    out.extend_from_slice(blank);
    out.extend_from_slice(&good[at + id.len()..]);
    out
}

fn build() -> BTreeMap<String, Value> {
    let mut f = Fixtures(BTreeMap::new());
    identities(&mut f);
    s10(&mut f);
    d15(&mut f);
    d14(&mut f);
    returns(&mut f);
    late(&mut f);
    restore(&mut f);
    envelopes(&mut f);
    f.0
}

#[test]
fn navigation_fixtures_are_current() {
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
fn envelope_rejects_every_strict_prefix_and_reencodes_stably() {
    let bytes = shell_envelope::encode(&envelope()).unwrap();
    for cut in 0..bytes.len() {
        assert_eq!(shell_envelope::decode(&bytes[..cut]), None, "prefix {cut}");
    }
    let decoded = shell_envelope::decode(&bytes).unwrap();
    assert_eq!(shell_envelope::encode(&decoded), Some(bytes));
}

/// The stored stack keeps the root and the newest frames, and every strict
/// prefix of stored bytes is refused.
#[test]
fn stored_stack_is_bounded_and_strict() {
    let mut nav = Navigation::new(FormFactor::Phone);
    let now = Now::default();
    let mut last = Vec::new();
    let mut record = |step: ferrex_presentation::Step<NavView, NavEffect>| {
        for effect in step.effects {
            if let NavEffect::Persist { bytes, .. } = effect {
                last = bytes;
            }
        }
        step.view
    };
    let account = authority("account-a", 1);
    let mut caller = record(nav.step(
        NavEvent::Bind {
            authority: Some(account.clone()),
        },
        now,
    ))
    .unwrap()
    .caller;
    record(nav.step(
        NavEvent::Restored {
            slot: PERSIST_SLOT.into(),
            bytes: Vec::new(),
        },
        now,
    ));
    for n in 0..40 {
        let key = if n == 0 { MAX_KEY_BYTES } else { 24 };
        caller = record(nav.step(
            NavEvent::Open {
                caller,
                surface: detail(ItemKind::Movie, n),
                destination: None,
                anchor: anchor(&"k".repeat(key), n as u32, 0),
                focus: Some("f".repeat(MAX_KEY_BYTES + 1)),
            },
            now,
        ))
        .unwrap()
        .caller;
    }
    assert!(!last.is_empty());
    let bytes = last.clone();
    // A new process admits the newest frames above the root.
    let mut fresh = Navigation::new(FormFactor::Phone);
    fresh.step(
        NavEvent::Bind {
            authority: Some(account.clone()),
        },
        now,
    );
    let step = fresh.step(
        NavEvent::Restored {
            slot: PERSIST_SLOT.into(),
            bytes: bytes.clone(),
        },
        now,
    );
    let Some(NavEffect::ResolveRestore { op, items, .. }) =
        step.effects.first().cloned()
    else {
        panic!("a stored stack is read back");
    };
    assert_eq!(items.len(), MAX_PERSISTED_FRAMES - 1);
    assert_eq!(items.last(), Some(&item(ItemKind::Movie, 39)));
    let view = fresh
        .step(
            NavEvent::Effect {
                op,
                result: NavResult::Resolved {
                    missing_items: Vec::new(),
                    missing_collections: Vec::new(),
                },
            },
            now,
        )
        .view
        .unwrap();
    assert_eq!(view.depth as usize, MAX_PERSISTED_FRAMES);
    assert_eq!(view.top.focus, None, "an over-long focus key is dropped");
    // The frames the bytes hold, root first: what hosts keep routes for.
    let frames = stored_frames(&bytes);
    assert_eq!(frames.len(), MAX_PERSISTED_FRAMES);
    assert_eq!(frames.last(), Some(&view.top.id));
    assert!(stored_frames(&bytes[..bytes.len() - 1]).is_empty());
    for cut in 0..bytes.len() {
        let mut nav = Navigation::new(FormFactor::Phone);
        nav.step(
            NavEvent::Bind {
                authority: Some(account.clone()),
            },
            now,
        );
        let step = nav.step(
            NavEvent::Restored {
                slot: PERSIST_SLOT.into(),
                bytes: bytes[..cut].to_vec(),
            },
            now,
        );
        assert!(
            !step
                .effects
                .iter()
                .any(|e| matches!(e, NavEffect::ResolveRestore { .. })),
            "prefix {cut}"
        );
    }
}
