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

fn row(position_ms: Ms, duration_ms: Option<Ms>) -> ProgressFact {
    ProgressFact::Recorded {
        row: ProgressRow {
            position_ms,
            duration_ms,
            completed: false,
            pending_mutation: false,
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
    PlayIntentEvent::Activate {
        request: Activation {
            authority: authority("account-a"),
            media: item,
            start,
            readiness,
            progress,
        },
    }
}

fn progress(op: u64, fact: ProgressFact) -> PlayIntentEvent {
    PlayIntentEvent::Effect {
        op: OpId(op),
        result: EffectResult::Progress { fact },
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
        self.insert(name, json!({
            "version": 1, "kind": "next_episode", "description": description,
            "rows": rows, "server_playable": server, "expected": expected,
        }));
        expected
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

fn build() -> BTreeMap<String, Value> {
    let mut f = Fixtures(BTreeMap::new());
    let saved = StartRequest::Saved;

    // D2: an unknown duration resumes at the recorded position on every host.
    let s = f.trace(
        "unknown_duration_resumes",
        "Progress 522 s with no known duration resumes at 8:42 (D2).",
        vec![activate(saved, row(522_000, None))],
    );
    assert_eq!(start(&s), Some(522_000));
    let s = f.trace(
        "overshoot_clamps",
        "A saved position past the known duration clamps to the duration.",
        vec![activate(saved, row(3_000_000, Some(2_400_000)))],
    );
    assert_eq!(start(&s), Some(2_400_000));
    // The clamp's equality boundary; restarting here is the undecided
    // alternative rule.
    let s = f.trace(
        "at_duration_resumes_at_duration",
        "A saved position equal to the known duration resumes at the duration.",
        vec![activate(saved, row(1_440_000, Some(1_440_000)))],
    );
    assert_eq!(start(&s), Some(1_440_000));
    let s = f.trace(
        "in_progress_resumes",
        "Progress 600 of 1500 s resumes at 10:00.",
        vec![activate(saved, row(600_000, Some(1_500_000)))],
    );
    assert_eq!(start(&s), Some(600_000));
    let completed = ProgressFact::Recorded {
        row: ProgressRow {
            position_ms: 600_000,
            duration_ms: Some(1_500_000),
            completed: true,
            pending_mutation: false,
        },
    };
    let s = f.trace(
        "completed_restarts",
        "A completed item plays from the beginning.",
        vec![activate(saved, completed)],
    );
    assert_eq!(start(&s), Some(0));
    let pending = ProgressFact::Recorded {
        row: ProgressRow {
            position_ms: 600_000,
            duration_ms: Some(1_500_000),
            completed: false,
            pending_mutation: true,
        },
    };
    let s = f.trace(
        "pending_mutation_restarts",
        "A pending watched/unwatched write suppresses resume.",
        vec![activate(saved, pending)],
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
        "An explicit 12.25 s start wins over saved progress.",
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
            PlayIntentEvent::Effect {
                op: OpId(1),
                result: EffectResult::ProgressFailed {
                    failure: ReadFailure::Unavailable,
                },
            },
        ],
    );
    assert_eq!(start(&s), Some(0));
    let s = f.trace(
        "progress_read_unauthorized_invalidates",
        "An unauthorized read invalidates the session and never launches.",
        vec![
            activate(saved, ProgressFact::Unread),
            PlayIntentEvent::Effect {
                op: OpId(1),
                result: EffectResult::ProgressFailed {
                    failure: ReadFailure::Unauthorized,
                },
            },
        ],
    );
    assert!(launched(&s).is_empty());

    // I2: late results never revive an abandoned or superseded activation.
    let s = f.trace(
        "late_progress_after_back_dropped",
        "Progress arriving after Back is dropped.",
        vec![
            activate(saved, ProgressFact::Unread),
            PlayIntentEvent::Back,
            progress(1, row(600_000, None)),
        ],
    );
    assert!(
        launched(&s).is_empty()
            && s[2]
                == Step {
                    revision: s[1].revision,
                    view: None,
                    effects: vec![],
                    wake_at_us: None
                }
    );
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

    let rows = |watch: &[EpisodeWatch]| {
        watch
            .iter()
            .enumerate()
            .map(|(i, watch)| EpisodeRow {
                media: media(100 + i as u128),
                watch: *watch,
            })
            .collect::<Vec<_>>()
    };
    use EpisodeWatch::{Completed, InProgress, Unwatched};
    assert_eq!(
        f.next(
            "next_episode_server_first",
            "The server's playable next-up wins over local state.",
            rows(&[Completed, InProgress, Unwatched]),
            Some(media(200))
        ),
        Some(media(200))
    );
    assert_eq!(
        f.next(
            "next_episode_first_in_progress",
            "Locally, the first in-progress episode wins.",
            rows(&[Completed, Unwatched, InProgress]),
            None
        ),
        Some(media(102))
    );
    assert_eq!(
        f.next(
            "next_episode_first_unwatched",
            "With nothing in progress, the first unwatched episode plays.",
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
