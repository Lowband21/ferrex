//! Golden navigation fixtures, replayed by every host binding.
//!
//! `PRESENTATION_FIXTURES_WRITE=1 cargo test -p ferrex-presentation --test navigation_fixtures`
//! rewrites `fixtures/presentation/navigation/`; otherwise a changed, missing
//! or orphaned fixture fails.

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
    Authority {
        account: AccountKey(account.into()),
        server: ServerKey("https://ferrex.test".into()),
        epoch,
        corpus_revision: 7,
    }
}

fn media(n: u128) -> MediaKey {
    MediaKey(Uuid::from_u128(
        0x6e61_7669_0000_4000_8000_0000_0000_0000 | n,
    ))
}

fn detail(kind: ItemKind, n: u128) -> Surface {
    Surface::Detail {
        item: ItemKey {
            kind,
            media: media(n),
        },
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
}

impl Trace {
    fn new(name: &str, description: &str, form: FormFactor) -> Self {
        let mut trace = Self {
            name: name.into(),
            description: description.into(),
            form,
            nav: Navigation::new(form),
            events: Vec::new(),
            steps: Vec::new(),
            view: None,
            effects: Vec::new(),
        };
        trace.send(NavEvent::Bind {
            authority: Some(authority("account-a", 1)),
        });
        trace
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
        self.effects = step.effects.clone();
        self.events.push(json!({ "now": now, "event": event }));
        self.steps.push(serde_json::to_value(&step).unwrap());
        self
    }

    fn view(&self) -> &NavView {
        self.view.as_ref().expect("a view")
    }

    fn open(
        &mut self,
        surface: Surface,
        anchor: Option<ViewportAnchor>,
    ) -> &mut Self {
        self.send(NavEvent::Open {
            surface,
            anchor,
            focus: None,
        })
    }

    fn play(&mut self, anchor: Option<ViewportAnchor>) -> OpId {
        let caller = self.view().caller;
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
        self.send(NavEvent::Back {
            source: BackSource::System,
            context: BackContext::default(),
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

/// S10: browse, detail, play, stop and Back return to the same logical item
/// and viewport, on every form factor.
fn s10(f: &mut Fixtures) {
    for (form, suffix) in [
        (FormFactor::Desktop, "desktop"),
        (FormFactor::DesktopTenFoot, "desktop_tenfoot"),
        (FormFactor::Phone, "phone"),
        (FormFactor::Tv, "tv"),
    ] {
        let mut t = Trace::new(
            &format!(
                "s10_browse_detail_play_stop_back_returns_to_item_and_viewport_{suffix}"
            ),
            "S10: from a scrolled library grid open a title, play it, stop, then Back. Stop returns to the same detail visit with its viewport; Back returns to the grid frame with the anchor item and offset it was left at.",
            form,
        );
        t.send(NavEvent::SelectDestination {
            destination: NavDestination::Libraries,
        });
        let grid = t.view().top.id;
        t.open(detail(ItemKind::Movie, 7), anchor("movie:7", 42, 18));
        let detail_frame = t.view().top.clone();
        assert_eq!(t.restored(), (detail_frame.id, None), "fresh visit");
        let op = t.play(anchor("action:resume", 0, 120));
        t.send(NavEvent::PlaybackEnded { op });
        assert_eq!(
            t.restored(),
            (detail_frame.id, anchor("action:resume", 0, 120))
        );
        assert_eq!(t.view().top.visit, detail_frame.visit, "same visit");
        t.back();
        assert_eq!(t.restored(), (grid, anchor("movie:7", 42, 18)));
        assert_eq!(t.view().destination, NavDestination::Libraries);
        assert_eq!(t.view().depth, 1);
        t.finish(f);
    }

    let mut t = Trace::new(
        "s10_back_during_playback_stops_then_returns",
        "S10: Back while playing stops that playback layer and shows the detail it was started from, with its viewport; a second Back reaches the grid.",
        FormFactor::Tv,
    );
    t.send(NavEvent::SelectDestination {
        destination: NavDestination::Libraries,
    });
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
    for (form, suffix) in [(FormFactor::Phone, "phone"), (FormFactor::Tv, "tv")]
    {
        let mut t = Trace::new(
            &format!("d15_card_play_returns_to_the_grid_{suffix}"),
            "D15: Play on a grid card opens no detail; stopping returns to the grid frame with its anchor.",
            form,
        );
        t.send(NavEvent::SelectDestination {
            destination: NavDestination::Libraries,
        });
        let grid = t.view().top.id;
        let op = t.play(anchor("movie:9", 30, 4));
        assert_eq!(t.view().depth, 1);
        t.send(NavEvent::PlaybackEnded { op });
        assert_eq!(t.restored(), (grid, anchor("movie:9", 30, 4)));
        t.finish(f);
    }
}

/// D14: Back at a root.
fn d14(f: &mut Fixtures) {
    for (form, suffix, home_back) in [
        (FormFactor::Desktop, "desktop", BackAction::StayOnSurface),
        (
            FormFactor::DesktopTenFoot,
            "desktop_tenfoot",
            BackAction::StayOnSurface,
        ),
        (FormFactor::Phone, "phone", BackAction::ExitApp),
        (FormFactor::Tv, "tv", BackAction::ExitApp),
    ] {
        let mut t = Trace::new(
            &format!("d14_back_at_a_non_home_root_goes_home_{suffix}"),
            "D14: system Back at the Collections, Libraries or Channels root goes Home; at Home it exits on Android and does nothing on desktop. An on-screen Back at a root stays.",
            form,
        );
        for destination in [
            NavDestination::Collections,
            NavDestination::Libraries,
            NavDestination::Channels,
        ] {
            t.send(NavEvent::SelectDestination { destination });
            assert_eq!(t.view().system_back, BackAction::ReturnHome);
            assert_eq!(t.view().explicit_back, BackAction::StayOnSurface);
            t.send(NavEvent::Back {
                source: BackSource::Explicit,
                context: BackContext::default(),
            });
            assert_eq!(t.view().destination, destination);
            t.back();
            assert_eq!(t.view().destination, NavDestination::Home);
        }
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
    t.send(NavEvent::SelectDestination {
        destination: NavDestination::Libraries,
    });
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
    });
    assert_eq!(t.effects, [NavEffect::CloseDiagnostics]);
    assert_eq!(t.view().depth, 2);
    t.send(NavEvent::Back {
        source: BackSource::System,
        context: BackContext {
            diagnostics: false,
            recovery: true,
        },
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
}

/// I2: late and repeated results.
fn late(f: &mut Fixtures) {
    let mut t = Trace::new(
        "late_play_after_back_opens_nothing",
        "S6 for navigation: a Play admitted for a detail visit the user already left opens no playback layer, and reopening the same title is a new visit the old token cannot use.",
        FormFactor::Phone,
    );
    t.open(detail(ItemKind::Movie, 4), anchor("movie:4", 2, 0));
    let stale = t.view().caller;
    t.back();
    t.open(detail(ItemKind::Movie, 4), anchor("movie:4", 2, 0));
    assert_ne!(t.view().caller.visit, stale.visit);
    t.send(NavEvent::PlayStarted {
        caller: stale,
        anchor: None,
        focus: None,
    });
    assert_eq!(t.view().playback, None);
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
        "authority_change_drops_playback_and_another_account_starts_at_home",
        "S9 for navigation: a new epoch of the same account keeps the frames and drops the playback layer, so its late end restores nothing; another account starts over at Home.",
        FormFactor::Tv,
    );
    t.open(detail(ItemKind::Series, 6), anchor("series:6", 1, 0));
    let op = t.play(None);
    t.send(NavEvent::Bind {
        authority: Some(authority("account-a", 2)),
    });
    assert_eq!(t.view().depth, 2);
    t.send(NavEvent::PlaybackEnded { op });
    assert!(t.effects.is_empty());
    t.send(NavEvent::Bind {
        authority: Some(authority("account-b", 3)),
    });
    assert_eq!(t.view().depth, 1);
    assert_eq!(t.view().destination, NavDestination::Home);
    t.finish(f);

    let mut t = Trace::new(
        "frames_are_bounded_and_keep_their_root",
        "I3: the live stack holds at most 64 frames; the oldest frame above the root goes first, and an equal surface on top is not pushed twice.",
        FormFactor::DesktopTenFoot,
    );
    let root = t.view().top.id;
    for n in 0..70 {
        t.open(detail(ItemKind::Movie, n), None);
    }
    t.open(detail(ItemKind::Movie, 69), None);
    assert_eq!(t.view().depth as usize, MAX_FRAMES);
    for _ in 1..MAX_FRAMES {
        t.back();
    }
    assert_eq!(t.view().top.id, root);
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
        destination: NavDestination::Libraries,
        tab: ShellTab::Series,
        movie_library_id: Some("lib-movies".into()),
        series_library_id: Some("lib-series".into()),
        detail: Some("route:episode:3".into()),
        detail_callers: vec!["route:series:1".into(), "route:season:2".into()],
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
        collections: vec![ShellCollectionFrame {
            collection_id: "col-1".into(),
            navigation_id: "nav-1".into(),
            caller_detail: Some("route:series:1".into()),
            caller_destination: NavDestination::Collections,
        }],
        browse_visit: "browse-visit".into(),
        collection_directory_visit: "collection-visit".into(),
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
    over.detail_callers = (0..12).map(|n| format!("route:movie:{n}")).collect();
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
    assert_eq!(decoded.detail_callers.len(), MAX_CALLERS);
    assert_eq!(decoded.detail_callers[0], "route:movie:4");
    assert_eq!(decoded.viewports.len(), MAX_ANCHORS - 1);
    assert_eq!(decoded.search_query.chars().count(), MAX_SEARCH_CHARS);
    f.insert(
        "envelope_bounds_keep_the_newest_entries",
        json!({
            "version": 1, "kind": "envelope",
            "description": "I3 and I5: at most 8 detail callers, 32 viewports plus collection frames and a 4096-character search draft; the newest entries are kept.",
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
    wrong_version[4] = 2;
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
    s10(&mut f);
    d15(&mut f);
    d14(&mut f);
    late(&mut f);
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
