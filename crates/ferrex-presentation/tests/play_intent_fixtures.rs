//! Golden play-intent fixtures, replayed by every host binding.
//!
//! `PRESENTATION_FIXTURES_WRITE=1 cargo test -p ferrex-presentation --test play_intent_fixtures`
//! rewrites `fixtures/presentation/play-intent/`; otherwise a changed, missing
//! or orphaned fixture fails.

use ferrex_presentation::play_intent::*;
use ferrex_presentation::{
    AccountKey, Authority, Controller, Now, OpId, ServerKey, Step,
};
use serde_json::{Value, json};
use std::{collections::BTreeMap, path::Path};
use uuid::Uuid;

const DIR: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../fixtures/presentation/play-intent"
);

fn authority(account: &str) -> Authority {
    Authority {
        account: AccountKey(account.into()),
        server: ServerKey("https://ferrex.test".into()),
        epoch: 1,
        corpus_revision: 7,
    }
}

fn media(n: u128) -> MediaKey {
    MediaKey(Uuid::from_u128(
        0x0000_0000_0000_4000_8000_0000_0000_0000 | n,
    ))
}

const READY: Readiness = Readiness {
    network_actions: true,
    network_message: None,
    substrate: true,
};

const POLICY: ResumePolicy = ResumePolicy::SERVER_DEFAULT;

fn row(position_ms: Ms, duration_ms: Option<Ms>) -> ProgressFact {
    ProgressFact::Recorded {
        row: ProgressRow {
            protected_ending: false,
            position_ms,
            duration_ms,
            completed: false,
            pending_mutation: false,
        },
    }
}

fn flagged(
    position_ms: Ms,
    duration_ms: Option<Ms>,
    completed: bool,
    pending_mutation: bool,
) -> ProgressFact {
    ProgressFact::Recorded {
        row: ProgressRow {
            protected_ending: false,
            position_ms,
            duration_ms,
            completed,
            pending_mutation,
        },
    }
}

fn activate(start: StartRequest, progress: ProgressFact) -> PlayIntentEvent {
    activate_with(media(1), start, READY, progress)
}

fn activate_with(
    item: MediaKey,
    start: StartRequest,
    readiness: Readiness,
    progress: ProgressFact,
) -> PlayIntentEvent {
    activate_target(
        PlayTarget::Media {
            media: item,
            progress,
        },
        start,
        readiness,
    )
}

fn activate_target(
    target: PlayTarget,
    start: StartRequest,
    readiness: Readiness,
) -> PlayIntentEvent {
    PlayIntentEvent::Activate {
        request: Activation {
            authority: authority("account-a"),
            target,
            start,
            readiness,
            policy: POLICY,
        },
    }
}

fn series_next(fallback: Option<EpisodeChoice>) -> PlayIntentEvent {
    activate_target(
        PlayTarget::SeriesNext {
            series: media(900),
            fallback,
        },
        StartRequest::Saved,
        READY,
    )
}

fn choice(item: MediaKey, progress: ProgressFact) -> Option<EpisodeChoice> {
    Some(EpisodeChoice {
        media: item,
        progress,
    })
}

fn progress(op: u64, fact: ProgressFact) -> PlayIntentEvent {
    effect(op, EffectResult::Progress { fact })
}

fn next_up(op: u64, playable: Option<MediaKey>) -> PlayIntentEvent {
    effect(
        op,
        EffectResult::NextUp {
            playable,
            season_number: 1,
            episode_number: 0,
        },
    )
}

fn effect(op: u64, result: EffectResult) -> PlayIntentEvent {
    PlayIntentEvent::Effect {
        op: OpId(op),
        result,
    }
}

type PlayStep = Step<PlayIntentView, PlayIntentEffect>;

struct Fixtures(BTreeMap<String, Value>);

impl Fixtures {
    fn trace(
        &mut self,
        name: &str,
        description: &str,
        events: Vec<PlayIntentEvent>,
    ) -> Vec<PlayStep> {
        let mut controller = PlayIntent::new();
        let mut timed = Vec::new();
        let mut steps = Vec::new();
        for (index, event) in events.into_iter().enumerate() {
            let now = Now {
                mono_us: 1_000_000 + index as u64 * 250_000,
                unix_ms: 1_762_700_000_000 + index as i64 * 250,
            };
            steps.push(controller.step(event.clone(), now));
            timed.push(json!({ "now": now, "event": event }));
        }
        self.insert(
            name,
            json!({
                "version": 1, "kind": "trace", "description": description,
                "events": timed, "steps": steps,
            }),
        );
        steps
    }

    fn next(
        &mut self,
        name: &str,
        description: &str,
        rows: Vec<EpisodeRow>,
        server: Option<MediaKey>,
    ) -> Option<MediaKey> {
        let expected = next_episode(&rows, server);
        // A bridged host's fold (I3): windows of at most MAX_WINDOW rows, in
        // order, until the scan settles or the rows run out.
        let candidate = server.and_then(|media| {
            rows.iter().find(|row| row.media == media).copied()
        });
        let mut scan = EpisodeScan::new(candidate);
        let mut windows = Vec::new();
        loop {
            let start = scan.read as usize;
            let end = rows.len().min(start + ferrex_presentation::MAX_WINDOW);
            scan = scan.fold(&rows[start..end]);
            assert!(
                scan.read as usize - start <= ferrex_presentation::MAX_WINDOW
            );
            windows.push(json!({
                "read": scan.read, "next": scan.pick(), "settled": scan.settled(),
            }));
            if scan.settled() || scan.read as usize >= rows.len() {
                break;
            }
        }
        assert_eq!(scan.pick(), expected, "{name}: the windowed fold");
        self.insert(name, json!({
            "version": 1, "kind": "next_episode", "description": description,
            "rows": rows, "server_playable": server, "expected": expected,
            "windows": windows,
        }));
        expected
    }

    /// One saved-progress fact under the policy: the start choice, the
    /// episode classification and the progress label every host shows.
    fn progress(
        &mut self,
        name: &str,
        description: &str,
        fact: ProgressFact,
    ) -> (StartChoice, EpisodeWatch, Option<String>) {
        let start = start_choice(&fact, &POLICY);
        let watch = episode_watch(&fact, &POLICY);
        let label = progress_label(&fact, &POLICY);
        self.insert(
            name,
            json!({
                "version": 1, "kind": "progress", "description": description,
                "fact": fact, "policy": POLICY, "start_choice": start,
                "episode_watch": watch, "progress_label": label,
            }),
        );
        (start, watch, label.map(|copy| copy.en))
    }

    fn insert(&mut self, name: &str, value: Value) {
        assert!(
            self.0.insert(format!("{name}.json"), value).is_none(),
            "duplicate fixture {name}"
        );
    }
}

fn launched(steps: &[PlayStep]) -> Vec<LaunchDecision> {
    steps
        .iter()
        .flat_map(|step| &step.effects)
        .filter_map(|effect| match effect {
            PlayIntentEffect::Launch { decision, .. } => Some(*decision),
            _ => None,
        })
        .collect()
}

fn start(steps: &[PlayStep]) -> Option<Ms> {
    match launched(steps).as_slice() {
        [decision] => Some(decision.start_ms),
        [] => None,
        many => panic!("expected one launch, got {many:?}"),
    }
}

fn idle_after(steps: &[PlayStep], index: usize) -> bool {
    steps[index]
        == Step {
            revision: steps[index - 1].revision,
            view: None,
            effects: vec![],
            wake_at_us: None,
        }
}

fn build() -> BTreeMap<String, Value> {
    let mut f = Fixtures(BTreeMap::new());
    let saved = StartRequest::Saved;

    // D2: an unknown duration resumes at the recorded position on every host,
    // and with D9 only the minimum position applies to it.
    let s = f.trace(
        "unknown_duration_resumes",
        "Progress 522 s with no known duration resumes at 8:42 (D2).",
        vec![activate(saved, row(522_000, None))],
    );
    assert_eq!(start(&s), Some(522_000));
    let s = f.trace(
        "unknown_duration_below_floor_restarts",
        "Progress 10 s with no known duration is under the 30 s floor and restarts (D2, D9).",
        vec![activate(saved, row(10_000, None))],
    );
    assert_eq!(start(&s), Some(0));
    // D9: the server's thresholds, 30 s, 2 % and 60 s remaining, inclusive.
    let s = f.trace(
        "resume_thresholds_met_resumes",
        "Exactly 30 s of 1500 s (2 %, 1470 s left) meets every threshold and resumes (D9).",
        vec![activate(saved, row(30_000, Some(1_500_000)))],
    );
    assert_eq!(start(&s), Some(30_000));
    let s = f.trace(
        "short_position_restarts",
        "Progress 10 s of 1500 s is under the 30 s floor and restarts (D9).",
        vec![activate(saved, row(10_000, Some(1_500_000)))],
    );
    assert_eq!(start(&s), Some(0));
    let s = f.trace(
        "below_share_restarts",
        "Progress 40 s of 2400 s is under 2 % and restarts (D9).",
        vec![activate(saved, row(40_000, Some(2_400_000)))],
    );
    assert_eq!(start(&s), Some(0));
    let s = f.trace(
        "near_end_restarts",
        "Progress 945 s of 1000 s leaves under 60 s and restarts (D9).",
        vec![activate(saved, row(945_000, Some(1_000_000)))],
    );
    assert_eq!(start(&s), Some(0));
    let s = f.trace(
        "completion_share_restarts",
        "Progress 5760 s of 6000 s is past the 95 % completion share and restarts (D9).",
        vec![activate(saved, row(5_760_000, Some(6_000_000)))],
    );
    assert_eq!(start(&s), Some(0));
    // D16: at or past a known duration the item counts as watched.
    let s = f.trace(
        "overshoot_restarts",
        "A saved position past the known duration counts as watched and restarts (D16).",
        vec![activate(saved, row(3_000_000, Some(2_400_000)))],
    );
    assert_eq!(start(&s), Some(0));
    let s = f.trace(
        "at_duration_restarts",
        "A saved position equal to the known duration counts as watched and restarts (D16).",
        vec![activate(saved, row(1_440_000, Some(1_440_000)))],
    );
    assert_eq!(start(&s), Some(0));
    let s = f.trace(
        "in_progress_resumes",
        "Progress 600 of 1500 s resumes at 10:00.",
        vec![activate(saved, row(600_000, Some(1_500_000)))],
    );
    assert_eq!(start(&s), Some(600_000));
    let s = f.trace(
        "completed_restarts",
        "A completed item plays from the beginning.",
        vec![activate(
            saved,
            flagged(600_000, Some(1_500_000), true, false),
        )],
    );
    assert_eq!(start(&s), Some(0));
    let s = f.trace(
        "pending_mutation_restarts",
        "A pending watched/unwatched write suppresses resume.",
        vec![activate(
            saved,
            flagged(600_000, Some(1_500_000), false, true),
        )],
    );
    assert_eq!(start(&s), Some(0));
    let s = f.trace(
        "zero_position_restarts",
        "A recorded position of zero plays from the beginning.",
        vec![activate(saved, row(0, Some(1_440_000)))],
    );
    assert_eq!(start(&s), Some(0));
    f.trace(
        "absent_progress_plays_from_start",
        "No saved progress plays from the beginning.",
        vec![activate(saved, ProgressFact::Absent)],
    );

    let s = f.trace(
        "start_over_replays",
        "Start over ignores progress and replays as a new viewing.",
        vec![activate(
            StartRequest::FromBeginning,
            row(600_000, Some(1_500_000)),
        )],
    );
    assert_eq!(launched(&s)[0].intent, ServerIntent::ReplayFromBeginning);
    let s = f.trace(
        "explicit_position_wins",
        "An explicit 12.25 s start wins over saved progress; the resume thresholds do not apply to it.",
        vec![activate(
            StartRequest::At { seconds: 12.25 },
            row(600_000, Some(1_500_000)),
        )],
    );
    assert_eq!(start(&s), Some(12_250));
    let s = f.trace(
        "invalid_position_refused",
        "A negative explicit start is refused with copy and nothing plays.",
        vec![activate(
            StartRequest::At { seconds: -5.0 },
            ProgressFact::Absent,
        )],
    );
    assert!(launched(&s).is_empty());

    // D8: every host gates the launch, with Rust copy, before any request.
    let offline = |message: Option<&str>| Readiness {
        network_actions: false,
        network_message: message.map(Into::into),
        substrate: true,
    };
    f.trace(
        "offline_blocked_with_host_message",
        "Offline: the host's connection message explains the block.",
        vec![activate_with(
            media(1),
            saved,
            offline(Some(
                "Reconnect before starting playback or updating watch state.",
            )),
            ProgressFact::Absent,
        )],
    );
    f.trace(
        "offline_blocked_without_message",
        "Offline with no host message still explains the block.",
        vec![activate_with(
            media(1),
            saved,
            offline(None),
            ProgressFact::Absent,
        )],
    );
    f.trace(
        "substrate_missing_blocked",
        "A missing playback transport blocks with copy.",
        vec![activate_with(
            media(1),
            saved,
            Readiness {
                substrate: false,
                ..READY
            },
            ProgressFact::Absent,
        )],
    );
    let s = f.trace(
        "offline_series_blocked_without_lookup",
        "Offline: a series Play is blocked before its next-up lookup (D8).",
        vec![activate_target(
            PlayTarget::SeriesNext {
                series: media(900),
                fallback: choice(media(101), ProgressFact::Absent),
            },
            saved,
            offline(None),
        )],
    );
    assert!(s[0].effects.is_empty());

    let s = f.trace(
        "unread_progress_reads_then_launches",
        "Unread progress is read first, then 42.5 of 500 s resumes.",
        vec![
            activate(saved, ProgressFact::Unread),
            progress(1, row(42_500, Some(500_000))),
        ],
    );
    assert_eq!(start(&s), Some(42_500));
    let s = f.trace(
        "progress_read_failure_starts_at_zero",
        "A failed progress read starts from the beginning.",
        vec![
            activate(saved, ProgressFact::Unread),
            effect(
                1,
                EffectResult::ProgressFailed {
                    failure: ReadFailure::Unavailable,
                },
            ),
        ],
    );
    assert_eq!(start(&s), Some(0));
    let s = f.trace(
        "progress_read_unauthorized_invalidates",
        "An unauthorized read invalidates the session and never launches.",
        vec![
            activate(saved, ProgressFact::Unread),
            effect(
                1,
                EffectResult::ProgressFailed {
                    failure: ReadFailure::Unauthorized,
                },
            ),
        ],
    );
    assert!(launched(&s).is_empty());

    // I2 and S6: late results never revive an abandoned or superseded activation.
    let s = f.trace(
        "late_progress_after_back_dropped",
        "Progress arriving after Back is dropped (S6).",
        vec![
            activate(saved, ProgressFact::Unread),
            PlayIntentEvent::Back,
            progress(1, row(600_000, None)),
        ],
    );
    assert!(launched(&s).is_empty() && idle_after(&s, 2));
    let s = f.trace(
        "account_switch_drops_progress",
        "Progress issued for account A is dropped after a switch to B.",
        vec![
            activate(saved, ProgressFact::Unread),
            PlayIntentEvent::AuthorityChanged {
                authority: authority("account-b"),
            },
            progress(1, row(600_000, None)),
        ],
    );
    assert!(launched(&s).is_empty());
    let s = f.trace("superseded_activation_drops_old_read", "A second Play supersedes the first read; only the second item launches.",
        vec![activate_with(media(1), saved, READY, ProgressFact::Unread), activate_with(media(2), saved, READY, ProgressFact::Unread),
             progress(1, row(600_000, None)), progress(2, row(90_000, Some(1_200_000)))]);
    assert_eq!(
        launched(&s)
            .iter()
            .map(|d| (d.media, d.start_ms))
            .collect::<Vec<_>>(),
        vec![(media(2), 90_000)]
    );
    let s = f.trace(
        "mismatched_result_keeps_pending",
        "A next-up result for a pending progress read is ignored; the read still completes.",
        vec![
            activate(saved, ProgressFact::Unread),
            next_up(1, Some(media(5))),
            progress(1, row(600_000, Some(1_500_000))),
        ],
    );
    assert!(idle_after(&s, 1));
    assert_eq!(start(&s), Some(600_000));

    // Series next-up: the server's pick, else the host's own rows (D7).
    let s = f.trace(
        "series_next_up_reads_its_progress",
        "The server's next-up S1E5 is not the host's pick, so its progress is read; 600 of 1500 s resumes.",
        vec![
            series_next(choice(media(101), ProgressFact::Absent)),
            next_up(1, Some(media(105))),
            progress(2, row(600_000, Some(1_500_000))),
        ],
    );
    assert_eq!(
        launched(&s)
            .iter()
            .map(|d| (d.media, d.start_ms))
            .collect::<Vec<_>>(),
        vec![(media(105), 600_000)]
    );
    let s = f.trace(
        "series_next_up_matches_fallback",
        "The server's next-up is the host's pick, so the host's progress decides without a read.",
        vec![
            series_next(choice(media(103), row(600_000, Some(1_500_000)))),
            next_up(1, Some(media(103))),
        ],
    );
    assert_eq!(start(&s), Some(600_000));
    let s = f.trace(
        "series_next_up_absent_uses_fallback",
        "No server next-up: the host's pick plays under its own progress.",
        vec![
            series_next(choice(media(102), ProgressFact::Absent)),
            next_up(1, None),
        ],
    );
    assert_eq!(launched(&s)[0].media, media(102));
    let s = f.trace(
        "series_next_up_failure_uses_fallback",
        "A failed next-up read falls back to the host's pick.",
        vec![
            series_next(choice(media(102), row(90_000, Some(1_200_000)))),
            effect(1, EffectResult::NextUpFailed),
        ],
    );
    assert_eq!(start(&s), Some(90_000));
    let s = f.trace(
        "series_without_playable_episode",
        "Neither the server nor the host has an episode: nothing plays, with copy.",
        vec![series_next(None), next_up(1, None)],
    );
    assert!(launched(&s).is_empty());
    let s = f.trace(
        "series_late_next_up_after_back_dropped",
        "A next-up arriving after Back is dropped and nothing plays (S6).",
        vec![
            series_next(choice(media(101), ProgressFact::Absent)),
            PlayIntentEvent::Back,
            next_up(1, Some(media(105))),
        ],
    );
    assert!(launched(&s).is_empty() && idle_after(&s, 2));
    let s = f.trace(
        "series_next_up_superseded_by_play",
        "Playing a movie while the series lookup is pending drops the late next-up.",
        vec![
            series_next(choice(media(101), ProgressFact::Absent)),
            activate(saved, row(600_000, Some(1_500_000))),
            next_up(1, Some(media(105))),
        ],
    );
    assert_eq!(launched(&s).len(), 1);
    assert!(idle_after(&s, 2));

    let rows = |watch: &[EpisodeWatch]| {
        watch
            .iter()
            .enumerate()
            .map(|(i, watch)| EpisodeRow {
                season_number: 1,
                episode_number: i as u32 + 1,
                media: media(100 + i as u128),
                watch: *watch,
            })
            .collect::<Vec<_>>()
    };
    use EpisodeWatch::{Completed, InProgress, Unwatched};
    assert_eq!(
        f.next(
            "next_episode_server_first",
            "A known regular server next-up wins over local state.",
            rows(&[Completed, InProgress, Unwatched]),
            Some(media(102))
        ),
        Some(media(102))
    );
    assert_eq!(
        f.next(
            "next_episode_first_in_progress",
            "Locally, the first resumable episode wins.",
            rows(&[Completed, Unwatched, InProgress]),
            None
        ),
        Some(media(102))
    );
    assert_eq!(
        f.next(
            "next_episode_first_unwatched",
            "With nothing resumable, the first unwatched episode plays (D7).",
            rows(&[Completed, Completed, Unwatched, Unwatched]),
            None
        ),
        Some(media(102))
    );
    assert_eq!(
        f.next(
            "next_episode_all_completed_restarts",
            "With everything watched, the first episode plays.",
            rows(&[Completed, Completed]),
            None
        ),
        Some(media(100))
    );
    assert_eq!(
        f.next(
            "next_episode_empty",
            "No episodes and no server next-up: nothing plays.",
            rows(&[]),
            None
        ),
        None
    );
    // I3: a long season crosses in windows, and the pick is the same.
    let mut long = vec![Completed; 300];
    long[260] = Unwatched;
    long[290] = InProgress;
    assert_eq!(
        f.next(
            "next_episode_windows_resumable_past_the_first_window",
            "300 episodes fold in two windows; the resumable one past the first window wins.",
            rows(&long),
            None
        ),
        Some(media(390))
    );
    let mut long = vec![Completed; 300];
    long[280] = Unwatched;
    assert_eq!(
        f.next(
            "next_episode_windows_unwatched_past_the_first_window",
            "300 episodes fold in two windows; with nothing resumable the first unwatched wins (D7).",
            rows(&long),
            None
        ),
        Some(media(380))
    );

    // One fact, three readings: start, classification and label agree.
    assert_eq!(
        f.progress(
            "progress_absent",
            "No saved progress: play from the beginning, unwatched, no label.",
            ProgressFact::Absent
        ),
        (StartChoice::Beginning, Unwatched, None)
    );
    assert_eq!(
        f.progress(
            "progress_unread",
            "Unread progress counts as unwatched until it is read.",
            ProgressFact::Unread
        ),
        (StartChoice::Beginning, Unwatched, None)
    );
    assert_eq!(
        f.progress(
            "progress_resumable",
            "600 of 1500 s resumes, is in progress and shows where.",
            row(600_000, Some(1_500_000))
        ),
        (
            StartChoice::Resume {
                position_ms: 600_000
            },
            InProgress,
            Some("Resume at 10m • 40% watched".into())
        )
    );
    assert_eq!(
        f.progress(
            "progress_resumable_hours",
            "3930 of 7200 s shows hours and minutes.",
            row(3_930_000, Some(7_200_000))
        ),
        (
            StartChoice::Resume {
                position_ms: 3_930_000
            },
            InProgress,
            Some("Resume at 1h 05m • 54% watched".into())
        )
    );
    assert_eq!(
        f.progress(
            "progress_unknown_duration",
            "522 s with no known duration resumes with no share (D2).",
            row(522_000, None)
        ),
        (
            StartChoice::Resume {
                position_ms: 522_000
            },
            InProgress,
            Some("Resume at 8m".into())
        )
    );
    assert_eq!(
        f.progress(
            "progress_short_is_unwatched",
            "10 s of 1500 s is not resumable: an unwatched episode with no label (D7, D9).",
            row(10_000, Some(1_500_000))
        ),
        (StartChoice::Beginning, Unwatched, None)
    );
    assert_eq!(
        f.progress(
            "progress_completed",
            "A completed item restarts and shows Watched.",
            flagged(0, None, true, false)
        ),
        (StartChoice::Beginning, Completed, Some("Watched".into()))
    );
    assert_eq!(
        f.progress(
            "progress_completion_share",
            "5760 of 6000 s is past 95 %: watched (D9).",
            row(5_760_000, Some(6_000_000))
        ),
        (StartChoice::Beginning, Completed, Some("Watched".into()))
    );
    assert_eq!(
        f.progress(
            "progress_at_duration",
            "1440 of 1440 s counts as watched (D16).",
            row(1_440_000, Some(1_440_000))
        ),
        (StartChoice::Beginning, Completed, Some("Watched".into()))
    );
    assert_eq!(
        f.progress(
            "progress_pending_mutation",
            "A pending watch write suppresses resume and the label.",
            flagged(600_000, Some(1_500_000), false, true)
        ),
        (StartChoice::Beginning, Unwatched, None)
    );
    f.0
}

#[test]
fn play_intent_fixtures_are_current() {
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
fn host_seconds_round_half_up_to_milliseconds() {
    assert_eq!(ms_from_seconds(42.5), Some(42_500));
    assert_eq!(ms_from_seconds(0.0004), Some(0));
    assert_eq!(ms_from_seconds(0.0005), Some(1));
    assert_eq!(ms_from_seconds(-0.001), None);
    assert_eq!(ms_from_seconds(f64::NAN), None);
    let row = ProgressRow::from_seconds(f64::NAN, 0.0, false, false);
    assert_eq!((row.position_ms, row.duration_ms), (0, None));
    assert_eq!(
        ProgressRow::from_seconds(522.0, f64::INFINITY, false, false)
            .duration_ms,
        None
    );
}

#[test]
fn resume_labels_under_a_minute_show_seconds() {
    assert_eq!(position_label(45_000), "45s");
    assert_eq!(position_label(59_400), "59s");
    assert_eq!(position_label(59_600), "1m");
    assert_eq!(position_label(3_930_000), "1h 05m");
    // 45 s of a 22-minute episode resumes under the server defaults.
    let label = |duration_ms| {
        progress_label(&row(45_000, duration_ms), &POLICY).map(|copy| copy.en)
    };
    assert_eq!(
        label(Some(1_320_000)),
        Some("Resume at 45s • 3% watched".into())
    );
    assert_eq!(label(None), Some("Resume at 45s".into()));
}

#[test]
fn transport_beginning_uses_only_shared_starting_bounds() {
    let policy = ResumePolicy::SERVER_DEFAULT;
    // Both time and share must reach their lower bounds, including equality.
    assert!(at_beginning(29_999, Some(1_000_000), &policy));
    assert!(!at_beginning(30_000, Some(1_000_000), &policy));
    assert!(at_beginning(30_000, Some(2_000_000), &policy));
    assert!(!at_beginning(40_000, Some(2_000_000), &policy));
    assert!(at_beginning(29_999, None, &policy));
    assert!(!at_beginning(30_000, None, &policy));
    // Near-end/completed progress is still mid-playback for transport Back.
    assert!(!at_beginning(999_999, Some(1_000_000), &policy));
    assert!(!at_beginning(1_000_000, Some(1_000_000), &policy));
    let custom = ResumePolicy {
        min_position_ms: 10_000,
        min_progress_bp: 500,
        ..policy
    };
    assert!(at_beginning(49_999, Some(1_000_000), &custom));
    assert!(!at_beginning(50_000, Some(1_000_000), &custom));
}

#[test]
fn pending_scene_keeps_exact_seconds_without_overriding_start_or_mutation_protections()
 {
    let row = ProgressRow {
        protected_ending: true,
        ..ProgressRow::from_seconds(7_150., 7_200., false, false)
    };
    let fact = ProgressFact::Recorded { row };
    assert_eq!(
        start_choice(&fact, &POLICY),
        StartChoice::Resume {
            position_ms: 7_150_000
        }
    );
    assert_eq!(
        progress_label(&fact, &POLICY).unwrap().en,
        "Resume at 1:59:10 • 99.3% watched"
    );
    let linked = ProgressRow {
        completed: true,
        ..row
    };
    let linked_fact = ProgressFact::Recorded { row: linked };
    assert!(counts_as_watched(&linked, &POLICY));
    assert_eq!(
        start_choice(&linked_fact, &POLICY),
        start_choice(&fact, &POLICY)
    );
    assert_eq!(
        episode_watch(&linked_fact, &POLICY),
        EpisodeWatch::InProgress
    );
    for row in [
        ProgressRow {
            protected_ending: false,
            position_ms: 900_000,
            ..linked
        },
        ProgressRow {
            pending_mutation: true,
            ..linked
        },
        ProgressRow {
            duration_ms: None,
            ..linked
        },
        ProgressRow {
            protected_ending: false,
            ..row
        },
        ProgressRow {
            pending_mutation: true,
            ..row
        },
        ProgressRow {
            position_ms: 140_000,
            ..row
        },
        ProgressRow {
            position_ms: 7_200_000,
            ..row
        },
    ] {
        assert_eq!(
            start_choice(&ProgressFact::Recorded { row }, &POLICY),
            StartChoice::Beginning
        );
    }
}
