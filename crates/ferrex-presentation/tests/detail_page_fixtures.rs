//! Golden detail-page fixtures, replayed by every host binding.
//!
//! `PRESENTATION_FIXTURES_WRITE=1 cargo test -p ferrex-presentation --test detail_page_fixtures`
//! rewrites `fixtures/presentation/detail-page/`; otherwise a changed, missing
//! or orphaned fixture fails.

use ferrex_presentation::detail_page::*;
use ferrex_presentation::play_intent::{
    EpisodeWatch, ProgressFact, ProgressRow, Readiness, ResumePolicy,
    StartRequest,
};
use ferrex_presentation::{Availability, Controller, Now};
use serde_json::{Value, json};
use std::{collections::BTreeMap, path::Path};

const DIR: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../fixtures/presentation/detail-page"
);

const READY: Readiness = Readiness {
    network_actions: true,
    network_message: None,
    substrate: true,
};

fn offline() -> Readiness {
    Readiness {
        network_actions: false,
        network_message: None,
        substrate: true,
    }
}

fn row(position_ms: u64, duration_ms: Option<u64>) -> ProgressFact {
    ProgressFact::Recorded {
        row: ProgressRow {
            position_ms,
            duration_ms,
            completed: false,
            pending_mutation: false,
        },
    }
}

fn completed() -> ProgressFact {
    ProgressFact::Recorded {
        row: ProgressRow {
            position_ms: 0,
            duration_ms: Some(6_000_000),
            completed: true,
            pending_mutation: false,
        },
    }
}

const HOUR: Option<u64> = Some(3_600_000);

fn watch(knowledge: WatchKnowledge) -> WatchFacts {
    WatchFacts {
        knowledge,
        pending: false,
        manual: true,
        clear: true,
        undo: false,
        failed_write: false,
    }
}

fn known(watched: bool, server_progress: bool) -> WatchKnowledge {
    WatchKnowledge::Known {
        watched,
        server_progress,
    }
}

fn available(kind: SectionKind, count: u32) -> SectionFact {
    SectionFact {
        kind,
        state: SectionState::Available { count },
    }
}

fn movie(progress: ProgressFact) -> DetailFacts {
    DetailFacts {
        kind: DetailKind::Movie,
        playback: PlaybackFacts::Item {
            progress,
            playable: true,
        },
        watch: Some(watch(known(false, false))),
        save: Some(SaveFacts {
            network_gated: false,
        }),
        readiness: READY,
        policy: ResumePolicy::SERVER_DEFAULT,
        mpv: false,
        recovery: vec![RecoveryKind::Back],
        sections: vec![
            available(SectionKind::Cast, 12),
            available(SectionKind::Overview, 1),
            available(SectionKind::Facts, 4),
        ],
    }
}

fn episodes(
    kind: DetailKind,
    next: Option<ProgressFact>,
    next_is_first: bool,
    progress: EpisodeProgress,
) -> DetailFacts {
    DetailFacts {
        kind,
        playback: PlaybackFacts::Episodes {
            next,
            next_is_first,
            has_first: true,
            server_resume: false,
            completed: false,
            progress,
        },
        watch: None,
        save: (kind == DetailKind::Series).then_some(SaveFacts {
            network_gated: false,
        }),
        readiness: READY,
        policy: ResumePolicy::SERVER_DEFAULT,
        mpv: false,
        recovery: vec![RecoveryKind::Back],
        sections: vec![
            available(SectionKind::Episodes, 10),
            available(SectionKind::Seasons, 2),
            available(SectionKind::Overview, 1),
        ],
    }
}

struct Trace {
    name: String,
    description: String,
    page: DetailPage,
    events: Vec<Value>,
    steps: Vec<Value>,
    view: DetailPageView,
    revision: u64,
    effects: Vec<DetailEffect>,
}

impl Trace {
    fn new(name: &str, description: &str) -> Self {
        Self {
            name: name.into(),
            description: description.into(),
            page: DetailPage::new(),
            events: Vec::new(),
            steps: Vec::new(),
            view: DetailPageView::default(),
            revision: 0,
            effects: Vec::new(),
        }
    }

    fn send(&mut self, event: DetailPageEvent) -> &mut Self {
        let index = self.steps.len();
        let now = Now {
            mono_us: 1_000_000 + index as u64 * 250_000,
            unix_ms: 1_762_700_000_000 + index as i64 * 250,
        };
        let step = self.page.step(event.clone(), now);
        if let Some(view) = &step.view {
            // I3: one bounded view per step.
            assert!(serde_json::to_vec(view).unwrap().len() <= 16 * 1024);
            self.view = view.clone();
        }
        self.revision = step.revision;
        self.effects = step.effects.clone();
        self.events.push(json!({ "now": now, "event": event }));
        self.steps.push(serde_json::to_value(&step).unwrap());
        self
    }

    fn show(&mut self, facts: DetailFacts) -> &mut Self {
        self.send(DetailPageEvent::Show { facts })
    }

    fn tap(&mut self, action: DetailActionKind) -> &mut Self {
        let revision = self.revision;
        self.send(DetailPageEvent::Activate { revision, action })
    }

    fn kinds(&self) -> Vec<DetailActionKind> {
        self.view.actions.iter().map(|action| action.kind).collect()
    }

    fn label(&self, kind: DetailActionKind) -> String {
        self.action(kind).label.en.clone()
    }

    fn action(&self, kind: DetailActionKind) -> &DetailAction {
        self.view
            .action(kind)
            .unwrap_or_else(|| panic!("{}: no {kind:?}", self.name))
    }

    fn reason(&self, kind: DetailActionKind) -> Option<String> {
        match &self.action(kind).availability {
            Availability::Enabled => None,
            Availability::Disabled { reason } => Some(reason.en.clone()),
        }
    }

    fn finish(&self, fixtures: &mut Fixtures) {
        fixtures.insert(
            &self.name,
            json!({
                "version": 1, "kind": "trace", "description": self.description,
                "events": self.events, "steps": self.steps,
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

use DetailActionKind as K;

fn at(seconds: f64) -> StartRequest {
    StartRequest::At { seconds }
}

fn play(subject: PlaySubject, start: StartRequest) -> DetailEffect {
    DetailEffect::Play {
        subject,
        start,
        mpv: false,
    }
}

/// D10: one playback action set for movies and episodes.
fn d10_items(f: &mut Fixtures) {
    let mut t = Trace::new(
        "d10_movie_resumable_offers_resume_with_position_and_start_over",
        "D10: a resumable movie shows Resume with its position plus Start over; Resume starts exactly at the position its label shows, Start over from the beginning.",
    );
    t.show(movie(row(754_000, HOUR)));
    assert_eq!(
        t.kinds(),
        [K::Resume, K::StartOver, K::SaveToCollection, K::MarkWatched]
    );
    assert_eq!(t.label(K::Resume), "Resume · 12:34");
    t.tap(K::Resume);
    assert_eq!(t.effects, [play(PlaySubject::Item, at(754.0))]);
    t.tap(K::StartOver);
    assert_eq!(
        t.effects,
        [play(PlaySubject::Item, StartRequest::FromBeginning)]
    );
    t.finish(f);

    let mut t = Trace::new(
        "d10_watched_movie_plays_again_from_the_beginning",
        "D10: a movie that counts as watched shows Play again, which starts from the beginning, and Mark unwatched.",
    );
    let mut facts = movie(completed());
    facts.watch = Some(watch(known(true, true)));
    t.show(facts);
    assert_eq!(
        t.kinds(),
        [
            K::PlayAgain,
            K::SaveToCollection,
            K::ClearProgress,
            K::MarkUnwatched
        ]
    );
    t.tap(K::PlayAgain);
    assert_eq!(
        t.effects,
        [play(PlaySubject::Item, StartRequest::FromBeginning)]
    );
    assert_eq!(t.view.status.as_ref().unwrap().en, "Watched");
    t.finish(f);

    let mut t = Trace::new(
        "d10_unstarted_and_below_threshold_movies_play",
        "D10 with D9: no progress, or a position under the 30 s floor, shows Play with a saved start and no Start over.",
    );
    t.show(movie(ProgressFact::Absent));
    assert_eq!(t.kinds()[0], K::Play);
    assert_eq!(t.view.status.as_ref().unwrap().en, "No saved position");
    t.show(movie(row(10_000, HOUR)));
    assert_eq!(t.kinds()[0], K::Play);
    assert!(t.view.action(K::StartOver).is_none());
    t.tap(K::Play);
    assert_eq!(t.effects, [play(PlaySubject::Item, StartRequest::Saved)]);
    t.finish(f);

    let mut t = Trace::new(
        "d10_unread_progress_plays_with_a_saved_start",
        "D10: before progress is read, Play hands a saved start to play intent, which reads progress before launching.",
    );
    t.show(movie(ProgressFact::Unread));
    assert_eq!(t.kinds()[0], K::Play);
    t.tap(K::Play);
    assert_eq!(t.effects, [play(PlaySubject::Item, StartRequest::Saved)]);
    t.finish(f);

    let mut t = Trace::new(
        "d10_mpv_appears_only_on_hosts_with_mpv",
        "D10: Play in MPV follows the primary action and its start, and appears only when the host has mpv.",
    );
    let mut facts = movie(row(754_000, HOUR));
    facts.mpv = true;
    t.show(facts);
    assert_eq!(t.kinds()[..3], [K::Resume, K::StartOver, K::PlayInMpv]);
    t.tap(K::PlayInMpv);
    assert_eq!(
        t.effects,
        [DetailEffect::Play {
            subject: PlaySubject::Item,
            start: at(754.0),
            mpv: true
        }]
    );
    t.show(movie(row(754_000, HOUR)));
    assert!(t.view.action(K::PlayInMpv).is_none());
    t.finish(f);

    let mut t = Trace::new(
        "d10_episode_resume_clock_includes_hours",
        "D10: an episode's Resume label shows hours past the first hour.",
    );
    let mut facts = movie(row(3_723_000, Some(7_200_000)));
    facts.kind = DetailKind::Episode;
    facts.save = None;
    t.show(facts);
    assert_eq!(t.label(K::Resume), "Resume · 1:02:03");
    t.finish(f);

    let mut t = Trace::new(
        "unplayable_item_is_disabled_with_a_reason",
        "I4: an item without a playable file shows Play disabled, with the reason, and no MPV start.",
    );
    let mut facts = movie(row(754_000, HOUR));
    facts.playback = PlaybackFacts::Item {
        progress: row(754_000, HOUR),
        playable: false,
    };
    facts.mpv = true;
    t.show(facts);
    assert!(
        t.reason(K::Play)
            .unwrap()
            .contains("does not have a playable file")
    );
    assert!(
        t.reason(K::PlayInMpv)
            .unwrap()
            .contains("does not have a playable file")
    );
    t.tap(K::Play);
    assert!(t.effects.is_empty());
    t.finish(f);
}

/// D5 with D9 and D16: the item note says what the actions do, never more.
fn d5_item_notes(f: &mut Fixtures) {
    let mut t = Trace::new(
        "d5_item_note_follows_the_shared_resume_rule",
        "D5, D9, D16, D11: the item's progress note is resumable exactly when Resume is offered; under the 30 s floor it says Play starts from the beginning, at the end of a known duration it counts as watched, with an unknown duration the floor alone decides, and while a watch write is pending it reads Updating….",
    );
    let note = |t: &Trace| {
        let note = t
            .view
            .item_note
            .as_ref()
            .expect("a recorded row has a note");
        (note.watch, note.copy.en.clone())
    };
    t.show(movie(row(10_000, Some(6_000_000))));
    assert_eq!(t.kinds()[0], K::Play);
    assert_eq!(
        note(&t),
        (
            EpisodeWatch::Unwatched,
            "Unwatched. Play starts from the beginning.".into()
        )
    );
    t.show(movie(row(754_000, HOUR)));
    assert_eq!(t.kinds()[0], K::Resume);
    assert_eq!(
        note(&t),
        (
            EpisodeWatch::InProgress,
            "Resume from 12:34 (20% watched) or start over.".into()
        )
    );
    t.show(movie(row(6_000_000, Some(6_000_000))));
    assert_eq!(t.kinds()[0], K::PlayAgain);
    assert_eq!(
        note(&t),
        (
            EpisodeWatch::Completed,
            "Completed. Start over or mark unwatched if this state is wrong."
                .into()
        )
    );
    t.show(movie(row(522_000, None)));
    assert_eq!(t.kinds()[0], K::Resume);
    assert_eq!(
        note(&t),
        (
            EpisodeWatch::InProgress,
            "Resume from 8:42 or start over.".into()
        )
    );
    // D11: a pending watch write never reads as unwatched; the note says
    // Updating… and keeps the recorded row's classification.
    let pending = |position_ms, duration_ms| ProgressFact::Recorded {
        row: ProgressRow {
            position_ms,
            duration_ms,
            completed: false,
            pending_mutation: true,
        },
    };
    t.show(movie(pending(10_000, Some(6_000_000))));
    assert_eq!(note(&t), (EpisodeWatch::Unwatched, "Updating…".into()));
    t.show(movie(pending(754_000, HOUR)));
    assert_eq!(note(&t), (EpisodeWatch::InProgress, "Updating…".into()));
    let mut facts = movie(row(10_000, Some(6_000_000)));
    facts.watch = Some(WatchFacts {
        pending: true,
        ..watch(known(false, true))
    });
    t.show(facts);
    assert_eq!(note(&t), (EpisodeWatch::Unwatched, "Updating…".into()));
    t.show(movie(ProgressFact::Absent));
    assert!(t.view.item_note.is_none());
    t.finish(f);
}

/// D10 for series and seasons, with D7's next episode.
fn d10_episodes(f: &mut Fixtures) {
    let mut t = Trace::new(
        "d10_series_resumes_next_and_starts_the_series_over",
        "D10: a series whose next episode is resumable shows Resume with the position (next episode, saved start) and Start over (first episode, from the beginning).",
    );
    t.show(episodes(
        DetailKind::Series,
        Some(row(600_000, Some(2_400_000))),
        false,
        EpisodeProgress::Ready,
    ));
    assert_eq!(t.kinds(), [K::Resume, K::StartOver, K::SaveToCollection]);
    assert_eq!(t.label(K::Resume), "Resume · 10:00");
    t.tap(K::Resume);
    assert_eq!(t.effects, [play(PlaySubject::Next, at(600.0))]);
    t.tap(K::StartOver);
    assert_eq!(
        t.effects,
        [play(PlaySubject::First, StartRequest::FromBeginning)]
    );
    t.finish(f);

    let mut t = Trace::new(
        "d10_series_plays_next_or_plays_from_its_first_episode",
        "D10 with D7: an unwatched next episode after the first shows Play next; when the next episode is the first, Play.",
    );
    t.show(episodes(
        DetailKind::Series,
        Some(ProgressFact::Absent),
        false,
        EpisodeProgress::Ready,
    ));
    assert_eq!(t.kinds()[0], K::PlayNext);
    t.tap(K::PlayNext);
    assert_eq!(t.effects, [play(PlaySubject::Next, StartRequest::Saved)]);
    t.show(episodes(
        DetailKind::Series,
        Some(ProgressFact::Absent),
        true,
        EpisodeProgress::Ready,
    ));
    assert_eq!(t.kinds()[0], K::Play);
    t.finish(f);

    let mut t = Trace::new(
        "d10_server_resume_without_a_local_position_resumes_at_launch",
        "D10: when the server's next-up says the next episode resumes but the host has no position yet, Resume (without a position) reads it at launch, beside Start over.",
    );
    let mut facts = episodes(
        DetailKind::Series,
        Some(ProgressFact::Unread),
        true,
        EpisodeProgress::Ready,
    );
    if let PlaybackFacts::Episodes { server_resume, .. } = &mut facts.playback {
        *server_resume = true;
    }
    t.show(facts);
    assert_eq!(t.kinds()[..2], [K::Resume, K::StartOver]);
    assert_eq!(t.label(K::Resume), "Resume");
    t.tap(K::Resume);
    assert_eq!(t.effects, [play(PlaySubject::Next, StartRequest::Saved)]);
    t.finish(f);

    let mut t = Trace::new(
        "d10_completed_series_plays_again_from_the_first_episode",
        "D10: a completed series shows Play again, which starts its first episode from the beginning.",
    );
    let mut facts =
        episodes(DetailKind::Series, None, false, EpisodeProgress::Ready);
    facts.playback = PlaybackFacts::Episodes {
        next: None,
        next_is_first: false,
        has_first: true,
        server_resume: false,
        completed: true,
        progress: EpisodeProgress::Ready,
    };
    t.show(facts);
    assert_eq!(t.kinds()[0], K::PlayAgain);
    t.tap(K::PlayAgain);
    assert_eq!(
        t.effects,
        [play(PlaySubject::First, StartRequest::FromBeginning)]
    );
    t.finish(f);

    let mut t = Trace::new(
        "series_without_episodes_is_disabled_with_a_reason",
        "I4: a series with no playable episode shows Play disabled with the reason.",
    );
    let mut facts =
        episodes(DetailKind::Series, None, false, EpisodeProgress::Ready);
    facts.playback = PlaybackFacts::Episodes {
        next: None,
        next_is_first: false,
        has_first: false,
        server_resume: false,
        completed: false,
        progress: EpisodeProgress::Ready,
    };
    t.show(facts);
    assert!(
        t.reason(K::Play)
            .unwrap()
            .contains("series cache has no playable episode")
    );
    t.finish(f);
}

/// D12: season Play while the episodes' progress is unknown.
fn d12_seasons(f: &mut Fixtures) {
    let mut t = Trace::new(
        "d12_season_play_waits_while_progress_loads",
        "D12: while season progress loads, Play is disabled with a reason and a tap does nothing.",
    );
    t.show(episodes(
        DetailKind::Season,
        Some(ProgressFact::Unread),
        true,
        EpisodeProgress::Loading,
    ));
    assert_eq!(t.label(K::Play), "Checking watch progress…");
    assert_eq!(
        t.reason(K::Play).unwrap(),
        "Season progress has not been confirmed yet."
    );
    t.tap(K::Play);
    assert!(t.effects.is_empty());
    t.finish(f);

    let mut t = Trace::new(
        "d12_unavailable_season_progress_offers_play_from_beginning_and_retry",
        "D12: once season progress is unavailable, an explicit Play from beginning (first episode) with the status note, plus Retry watch state.",
    );
    t.show(episodes(
        DetailKind::Season,
        Some(ProgressFact::Unread),
        true,
        EpisodeProgress::Unavailable {
            message: Some("Watch progress could not be loaded.".into()),
        },
    ));
    assert_eq!(t.kinds(), [K::PlayFromBeginning, K::RetryWatch]);
    assert_eq!(
        t.view.status.as_ref().unwrap().en,
        "Watch progress could not be loaded."
    );
    t.tap(K::PlayFromBeginning);
    assert_eq!(
        t.effects,
        [play(PlaySubject::First, StartRequest::FromBeginning)]
    );
    t.tap(K::RetryWatch);
    assert_eq!(
        t.effects,
        [DetailEffect::Watch {
            command: WatchCommand::Reload
        }]
    );
    t.finish(f);

    let mut t = Trace::new(
        "d12_season_ready_follows_d10",
        "D12 then D10: when progress arrives the season shows the D10 set; a resumable next episode resumes.",
    );
    t.show(episodes(
        DetailKind::Season,
        Some(ProgressFact::Unread),
        true,
        EpisodeProgress::Loading,
    ));
    t.show(episodes(
        DetailKind::Season,
        Some(row(900_000, Some(2_700_000))),
        false,
        EpisodeProgress::Ready,
    ));
    assert_eq!(t.kinds(), [K::Resume, K::StartOver]);
    t.finish(f);
}

/// D11: the union of watch actions, each with Availability.
fn d11_watch(f: &mut Fixtures) {
    let mut t = Trace::new(
        "d11_watch_union_with_clear_and_undo",
        "D11: a movie with server progress offers Clear progress, Mark watched and Undo last when the server supports it.",
    );
    let mut facts = movie(row(754_000, HOUR));
    facts.watch = Some(WatchFacts {
        undo: true,
        ..watch(known(false, true))
    });
    t.show(facts);
    assert_eq!(
        t.kinds()[3..],
        [K::ClearProgress, K::MarkWatched, K::UndoWatch]
    );
    t.tap(K::ClearProgress);
    assert_eq!(
        t.effects,
        [DetailEffect::Watch {
            command: WatchCommand::ClearProgress
        }]
    );
    t.tap(K::UndoWatch);
    assert_eq!(
        t.effects,
        [DetailEffect::Watch {
            command: WatchCommand::Undo
        }]
    );
    t.finish(f);

    let mut t = Trace::new(
        "d11_pending_write_shows_updating_and_disables_writes",
        "D11: while a watch write is pending the toggle reads Updating… and every write is disabled with a reason.",
    );
    let mut facts = movie(row(754_000, HOUR));
    facts.watch = Some(WatchFacts {
        pending: true,
        undo: true,
        ..watch(known(true, true))
    });
    t.show(facts);
    assert_eq!(t.label(K::MarkUnwatched), "Updating…");
    for kind in [K::MarkUnwatched, K::ClearProgress, K::UndoWatch] {
        assert_eq!(
            t.reason(kind).unwrap(),
            "Watch-state update is already in progress."
        );
    }
    t.tap(K::MarkUnwatched);
    assert!(t.effects.is_empty());
    t.finish(f);

    let mut t = Trace::new(
        "d11_unavailable_watch_state_offers_retry_and_failed_write_retries",
        "D11: an unreadable watch record offers Retry watch state; a failed write offers Retry watch action.",
    );
    let mut facts = movie(row(754_000, HOUR));
    facts.watch = Some(watch(WatchKnowledge::Unavailable));
    t.show(facts.clone());
    assert_eq!(t.kinds()[3..], [K::RetryWatch, K::MarkWatched]);
    facts.watch = Some(WatchFacts {
        failed_write: true,
        ..watch(known(false, false))
    });
    t.show(facts);
    assert_eq!(t.kinds()[3..], [K::RetryWatchWrite, K::MarkWatched]);
    t.tap(K::RetryWatchWrite);
    assert_eq!(
        t.effects,
        [DetailEffect::Watch {
            command: WatchCommand::RetryWrite
        }]
    );
    t.finish(f);

    let mut t = Trace::new(
        "d11_without_manual_support_no_toggle",
        "D11: a server without manual watch writes offers no toggle; a host that cannot clear progress offers no Clear progress.",
    );
    let mut facts = movie(row(754_000, HOUR));
    facts.watch = Some(WatchFacts {
        manual: false,
        clear: false,
        ..watch(known(false, true))
    });
    t.show(facts);
    assert_eq!(t.kinds(), [K::Resume, K::StartOver, K::SaveToCollection]);
    t.finish(f);
}

/// D8 and I4: network-gated actions explain themselves.
fn gates(f: &mut Fixtures) {
    let mut t = Trace::new(
        "d8_offline_disables_playback_and_watch_with_rust_copy",
        "D8 and D11: offline, every start and watch write is disabled with Rust copy (or the host's connection message); Save stays enabled unless the host gates it.",
    );
    let mut facts = movie(row(754_000, HOUR));
    facts.readiness = offline();
    t.show(facts.clone());
    assert_eq!(
        t.reason(K::Resume).unwrap(),
        "Reconnect before starting playback."
    );
    assert_eq!(
        t.reason(K::MarkWatched).unwrap(),
        "Reconnect before updating watch state."
    );
    assert_eq!(t.reason(K::SaveToCollection), None);
    facts.save = Some(SaveFacts {
        network_gated: true,
    });
    facts.readiness.network_message = Some("Server unreachable.".into());
    t.show(facts);
    assert_eq!(t.reason(K::Resume).unwrap(), "Server unreachable.");
    assert_eq!(
        t.reason(K::SaveToCollection).unwrap(),
        "Server unreachable."
    );
    t.tap(K::SaveToCollection);
    assert!(t.effects.is_empty());
    t.finish(f);

    let mut t = Trace::new(
        "save_opens_collection_save",
        "Save to collection hands the title to collection save.",
    );
    t.show(movie(ProgressFact::Absent));
    t.tap(K::SaveToCollection);
    assert_eq!(t.effects, [DetailEffect::OpenSave]);
    t.finish(f);

    let mut t = Trace::new(
        "stale_or_absent_activation_does_nothing",
        "An activation from an older view revision, or of an action the view does not show, yields no effect.",
    );
    t.show(movie(row(754_000, HOUR)));
    let old = t.revision;
    t.show(movie(completed()));
    t.send(DetailPageEvent::Activate {
        revision: old,
        action: K::PlayAgain,
    });
    assert!(t.effects.is_empty());
    t.tap(K::Resume);
    assert!(t.effects.is_empty());
    t.tap(K::PlayAgain);
    assert_eq!(t.effects.len(), 1);
    let revision = t.revision;
    t.show(movie(completed()));
    assert_eq!(t.revision, revision, "identical facts keep the revision");
    t.finish(f);
}

/// Recovery and sections (D13).
fn layout(f: &mut Fixtures) {
    let mut t = Trace::new(
        "recovery_is_ordered_and_missing_pages_keep_only_back_and_retry",
        "Recovery actions come in one order with Rust labels; a missing page offers Back and Retry details only, and no playback or sections.",
    );
    let mut facts = movie(row(754_000, HOUR));
    facts.recovery = vec![
        RecoveryKind::Diagnostics,
        RecoveryKind::ClearAllCache,
        RecoveryKind::Back,
        RecoveryKind::RetryCache,
        RecoveryKind::ChangeServer,
        RecoveryKind::Home,
    ];
    t.show(facts.clone());
    let labels: Vec<_> = t
        .view
        .recovery
        .iter()
        .map(|a| a.label.en.as_str())
        .collect();
    assert_eq!(
        labels,
        [
            "Back",
            "Retry cache sync",
            "Clear all cache",
            "Change server",
            "Diagnostics / Export diagnostics",
            "Home"
        ]
    );
    facts.kind = DetailKind::Missing;
    facts.playback = PlaybackFacts::NoPlayback;
    facts.save = None;
    facts.watch = None;
    t.show(facts);
    let labels: Vec<_> = t
        .view
        .recovery
        .iter()
        .map(|a| a.label.en.as_str())
        .collect();
    assert_eq!(labels, ["Back", "Retry details", "Home"]);
    assert!(t.view.actions.is_empty() && t.view.sections.is_empty());
    t.tap(K::Recovery {
        kind: RecoveryKind::RetryCache,
    });
    assert_eq!(
        t.effects,
        [DetailEffect::Recover {
            kind: RecoveryKind::RetryCache
        }]
    );
    t.finish(f);

    let mut t = Trace::new(
        "d13_sections_ordered_and_episode_rails_open_details",
        "D13: sections come in one order, and season, episode and sibling rails open the item's detail on every host; credit and related rails are inert.",
    );
    let mut facts = episodes(
        DetailKind::Series,
        Some(ProgressFact::Absent),
        true,
        EpisodeProgress::Ready,
    );
    facts.sections = vec![
        available(SectionKind::Similar, 5),
        available(SectionKind::Crew, 3),
        SectionFact {
            kind: SectionKind::Episodes,
            state: SectionState::Unavailable,
        },
        available(SectionKind::Seasons, 2),
        available(SectionKind::Overview, 1),
        available(SectionKind::Cast, 9),
    ];
    t.show(facts);
    let order: Vec<_> = t.view.sections.iter().map(|s| s.kind).collect();
    assert_eq!(
        order,
        [
            SectionKind::Overview,
            SectionKind::Seasons,
            SectionKind::Episodes,
            SectionKind::Cast,
            SectionKind::Crew,
            SectionKind::Similar
        ]
    );
    let opens: Vec<_> = t
        .view
        .sections
        .iter()
        .filter(|s| s.activation == RailActivation::OpenDetail)
        .map(|s| s.kind)
        .collect();
    assert_eq!(opens, [SectionKind::Seasons, SectionKind::Episodes]);
    let mut sibling = movie(ProgressFact::Absent);
    sibling.kind = DetailKind::Episode;
    sibling.sections = vec![available(SectionKind::SiblingEpisodes, 8)];
    t.show(sibling);
    assert_eq!(t.view.sections[0].activation, RailActivation::OpenDetail);
    t.finish(f);
}

fn build() -> BTreeMap<String, Value> {
    let mut f = Fixtures(BTreeMap::new());
    d10_items(&mut f);
    d5_item_notes(&mut f);
    d10_episodes(&mut f);
    d12_seasons(&mut f);
    d11_watch(&mut f);
    gates(&mut f);
    layout(&mut f);
    f.0
}

#[test]
fn detail_page_fixtures_are_current() {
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
fn partial_aggregates_offer_both_scoped_actions_without_undo() {
    for (kind, scope) in [
        (DetailKind::Series, "series"),
        (DetailKind::Season, "season"),
    ] {
        let mut facts = movie(ProgressFact::Absent);
        facts.kind = kind;
        facts.playback = PlaybackFacts::NoPlayback;
        facts.watch = Some(WatchFacts {
            knowledge: WatchKnowledge::Partial {
                watched: 2,
                total: 5,
                in_progress: 1,
            },
            pending: false,
            manual: true,
            clear: false,
            undo: false,
            failed_write: false,
        });
        let view = project(&facts);
        assert_eq!(
            view.action(DetailActionKind::MarkWatched).unwrap().label.en,
            format!("Mark {scope} watched")
        );
        assert_eq!(
            view.action(DetailActionKind::MarkUnwatched)
                .unwrap()
                .label
                .en,
            format!("Mark {scope} unwatched")
        );
        assert!(view.action(DetailActionKind::UndoWatch).is_none());
        facts.watch.as_mut().unwrap().pending = true;
        assert!(matches!(
            project(&facts)
                .action(DetailActionKind::MarkUnwatched)
                .unwrap()
                .availability,
            Availability::Disabled { .. }
        ));
    }
}

#[test]
fn aggregate_clear_does_not_depend_on_resume_eligibility() {
    for kind in [DetailKind::Series, DetailKind::Season] {
        let mut facts = episodes(
            kind,
            Some(row(10_000, Some(1_800_000))),
            true,
            EpisodeProgress::Ready,
        );
        facts.watch = Some(watch(WatchKnowledge::Partial {
            watched: 0,
            total: 3,
            in_progress: 0,
        }));
        let view = project(&facts);
        assert!(view.action(DetailActionKind::Resume).is_none());
        assert!(view.action(DetailActionKind::Play).is_some());
        assert!(view.action(DetailActionKind::MarkUnwatched).is_some());
        assert!(view.action(DetailActionKind::UndoWatch).is_none());
    }
}
