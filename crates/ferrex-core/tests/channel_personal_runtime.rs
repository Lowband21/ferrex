//! Scheduler outcomes across collection boundaries and read-only simulations.
use ferrex_core::{
    api::types::channels::*,
    application::channels::*,
    domain::watch::{WatchObservationIntent, WatchResumePolicy},
};
use ferrex_model::{EpisodeID, MediaID, MovieID};
use std::collections::BTreeMap;
use uuid::Uuid;
fn episode(
    series: u64,
    number: u16,
    duration: Option<u64>,
    position: u64,
) -> PersonalProgrammingItem {
    PersonalProgrammingItem {
        item: ForecastItem {
            media_id: MediaID::Episode(EpisodeID(Uuid::now_v7())),
            canonical_media_key: CanonicalMediaKey::Episode {
                provider: CanonicalProvider::Tmdb,
                series_id: series,
                season_number: 1,
                episode_number: number,
            },
            title: format!("E{number}"),
            duration_ms: duration,
            resume_position_ms: position,
        },
        ordinary_completed: false,
    }
}
fn member(
    series: u64,
    items: Vec<PersonalProgrammingItem>,
) -> PersonalProgrammingMember {
    PersonalProgrammingMember {
        canonical_key: format!("v1:tmdb:series:{series}"),
        items,
    }
}
fn programming(
    members: Vec<PersonalProgrammingMember>,
    processing: CollectionProcessing,
) -> PersonalProgrammingSource {
    let id = Uuid::now_v7();
    PersonalProgrammingSource {
        entry: SourceEntry {
            source_id: id,
            source: PersonalChannelSource::Series {
                media_id: MediaID::Series(ferrex_model::SeriesID(
                    Uuid::now_v7(),
                )),
            },
            collection_processing: processing,
            progress_policy: ChannelProgressPolicy::Ordinary,
            independent_start: None,
            caught_up: CaughtUpBehavior::Wait,
        },
        evidence: SourceEvidence {
            source_id: id,
            source_revision: 1,
            programming_hash: "fixture".into(),
            policy_revision: 1,
            corpus_revision: 1,
            collection_evidence: None,
            canonical_series_key: None,
            complete: true,
            evaluated_at: 0,
        },
        members,
    }
}
fn keys(plan: &ScheduledPersonalTurn) -> Vec<String> {
    plan.items
        .iter()
        .map(|i| i.item.canonical_media_key.storage_key())
        .collect()
}
#[test]
fn processing_changes_collection_traversal_without_changing_outer_turns() {
    let members = vec![
        member(
            1,
            vec![
                episode(1, 1, Some(100), 0),
                episode(1, 2, Some(100), 0),
                episode(1, 3, Some(100), 0),
            ],
        ),
        member(
            2,
            vec![episode(2, 1, Some(100), 0), episode(2, 2, Some(100), 0)],
        ),
    ];
    for (processing, expected) in [
        (
            CollectionProcessing::AfterEpisode,
            vec!["v1:tmdb:episode:1:1:1", "v1:tmdb:episode:2:1:1"],
        ),
        (
            CollectionProcessing::AfterTurn,
            vec!["v1:tmdb:episode:1:1:1", "v1:tmdb:episode:1:1:2"],
        ),
        (
            CollectionProcessing::AfterSeries,
            vec!["v1:tmdb:episode:1:1:1", "v1:tmdb:episode:1:1:2"],
        ),
    ] {
        let source = programming(members.clone(), processing);
        let plan = schedule_personal_turn(
            &source,
            &Default::default(),
            &BTreeMap::new(),
            TurnLength::EpisodeCount { episodes: 2 },
        )
        .unwrap()
        .unwrap();
        assert_eq!(keys(&plan), expected);
        let last = &plan.items.last().unwrap().traversal_after;
        assert_eq!(
            last.next_member,
            if processing == CollectionProcessing::AfterTurn {
                1
            } else {
                0
            }
        );
    }
}
#[test]
fn movie_after_episode_prefix_keeps_its_own_later_turn() {
    let movie = PersonalProgrammingItem {
        item: ForecastItem {
            media_id: MediaID::Movie(MovieID(Uuid::now_v7())),
            canonical_media_key: CanonicalMediaKey::Movie {
                provider: CanonicalProvider::Tmdb,
                movie_id: 3,
            },
            title: "Movie".into(),
            duration_ms: Some(100),
            resume_position_ms: 0,
        },
        ordinary_completed: false,
    };
    let source = programming(
        vec![
            member(
                1,
                vec![episode(1, 1, Some(100), 0), episode(1, 2, Some(100), 0)],
            ),
            PersonalProgrammingMember {
                canonical_key: "v1:tmdb:movie:3".into(),
                items: vec![movie],
            },
        ],
        CollectionProcessing::AfterEpisode,
    );
    let first = schedule_personal_turn(
        &source,
        &Default::default(),
        &BTreeMap::new(),
        TurnLength::EpisodeCount { episodes: 3 },
    )
    .unwrap()
    .unwrap();
    assert_eq!(first.items.len(), 1);
    let next = first.items[0].traversal_after.clone();
    let second = schedule_personal_turn(
        &source,
        &next,
        &BTreeMap::new(),
        TurnLength::EpisodeCount { episodes: 3 },
    )
    .unwrap()
    .unwrap();
    assert_eq!(second.items.len(), 1);
    assert!(matches!(
        second.items[0].item.canonical_media_key,
        CanonicalMediaKey::Movie { .. }
    ));
}
#[test]
fn time_turn_uses_remaining_duration_shorter_tie_and_unknown_boundaries() {
    let source = programming(
        vec![member(
            1,
            vec![
                episode(1, 1, Some(100), 60),
                episode(1, 2, Some(100), 0),
                episode(1, 3, None, 0),
            ],
        )],
        CollectionProcessing::AfterTurn,
    );
    let plan = schedule_personal_turn(
        &source,
        &Default::default(),
        &BTreeMap::new(),
        TurnLength::ApproximateTime { target_ms: 90 },
    )
    .unwrap()
    .unwrap();
    assert_eq!(plan.items.len(), 1); // remaining40 and140 are equally distant
    let plan = schedule_personal_turn(
        &source,
        &Default::default(),
        &BTreeMap::new(),
        TurnLength::ApproximateTime { target_ms: 300 },
    )
    .unwrap()
    .unwrap();
    assert_eq!(plan.items.len(), 2); // unknown remains a later sole-item turn
    let unknown = programming(
        vec![member(
            1,
            vec![episode(1, 1, None, 0), episode(1, 2, Some(100), 0)],
        )],
        CollectionProcessing::AfterTurn,
    );
    assert_eq!(
        schedule_personal_turn(
            &unknown,
            &Default::default(),
            &BTreeMap::new(),
            TurnLength::ApproximateTime { target_ms: 300 }
        )
        .unwrap()
        .unwrap()
        .items
        .len(),
        1
    );
}
#[test]
fn approximate_time_refuses_overflow_instead_of_truncating_fifty_items() {
    let source = programming(
        vec![member(
            1,
            (1..=52).map(|n| episode(1, n, Some(1), 0)).collect(),
        )],
        CollectionProcessing::AfterTurn,
    );
    assert!(
        schedule_personal_turn(
            &source,
            &Default::default(),
            &BTreeMap::new(),
            TurnLength::ApproximateTime { target_ms: 100 }
        )
        .is_err()
    );
}
#[test]
fn shared_cursor_keeps_holes_partial_and_counted_but_open_viewing() {
    let mut source = programming(
        vec![member(
            1,
            (1..=4).map(|n| episode(1, n, Some(100), 0)).collect(),
        )],
        CollectionProcessing::AfterSeries,
    );
    source.entry.progress_policy = ChannelProgressPolicy::Independent;
    let viewing = Uuid::now_v7();
    let mut cursor = PersonalCursorSnapshot {
        cursor_id: Uuid::now_v7(),
        canonical_key: "v1:tmdb:series:1".into(),
        cycle: 0,
        revision: 1,
        initialized_from: IndependentStart::FromOrdinary,
        items: BTreeMap::new(),
    };
    for n in [1, 3] {
        cursor.items.insert(
            format!("v1:tmdb:episode:1:1:{n}"),
            PersonalItemProgress {
                completed: true,
                ..Default::default()
            },
        );
    }
    cursor.items.insert(
        "v1:tmdb:episode:1:1:2".into(),
        PersonalItemProgress {
            position_ms: 96,
            duration_ms: Some(100),
            completed: true,
            viewing_id: Some(viewing),
            viewing_open: true,
        },
    );
    let cursors =
        BTreeMap::from([(cursor.canonical_key.clone(), cursor.clone())]);
    let plan = schedule_personal_turn(
        &source,
        &Default::default(),
        &cursors,
        TurnLength::OneItem,
    )
    .unwrap()
    .unwrap();
    assert_eq!(plan.items[0].item.resume_position_ms, 96);
    assert_eq!(plan.items[0].existing_viewing_id, Some(viewing));
    assert_eq!(cursors[&cursor.canonical_key], cursor); // scheduling never mutates durable input
}
#[test]
fn independent_repeat_waits_for_open_viewing_and_ordinary_repeat_is_refused() {
    let mut source = programming(
        vec![member(1, vec![episode(1, 1, Some(100), 0)])],
        CollectionProcessing::AfterSeries,
    );
    source.entry.progress_policy = ChannelProgressPolicy::Independent;
    source.entry.caught_up = CaughtUpBehavior::Repeat;
    let cursor = PersonalCursorSnapshot {
        cursor_id: Uuid::now_v7(),
        canonical_key: "v1:tmdb:series:1".into(),
        cycle: 4,
        revision: 3,
        initialized_from: IndependentStart::Beginning,
        items: BTreeMap::from([(
            "v1:tmdb:episode:1:1:1".into(),
            PersonalItemProgress {
                completed: true,
                ..Default::default()
            },
        )]),
    };
    let plan = schedule_personal_turn(
        &source,
        &Default::default(),
        &BTreeMap::from([(cursor.canonical_key.clone(), cursor)]),
        TurnLength::OneItem,
    )
    .unwrap()
    .unwrap();
    assert_eq!(plan.repeat_keys, vec!["v1:tmdb:series:1"]);
    assert_eq!(plan.items[0].cursor_cycle, Some(5));
    source.entry.progress_policy = ChannelProgressPolicy::Ordinary;
    assert!(
        validate_personal_draft(&PersonalChannelDraft {
            title: "Invalid repeat".into(),
            source_order: SourceOrder::Ordered,
            turn_length: TurnLength::OneItem,
            sources: vec![source.entry]
        })
        .is_err()
    );
}
#[test]
fn explicit_order_edit_preserves_visited_sources_and_active_turn_boundary() {
    let a = programming(vec![], CollectionProcessing::AfterEpisode).entry;
    let b = programming(vec![], CollectionProcessing::AfterEpisode).entry;
    let c = programming(vec![], CollectionProcessing::AfterEpisode).entry;
    let old = PersonalChannelDefinitionV2 {
        id: Uuid::now_v7(),
        schema_version: 2,
        revision: 1,
        title: "Channel".into(),
        archived: false,
        source_order: SourceOrder::Ordered,
        turn_length: TurnLength::OneItem,
        sources: vec![a.clone(), b.clone()],
        follow_role: None,
    };
    let mut round = new_personal_round(&old.sources, old.source_order, 0);
    round.next_index = 1;
    round.visited_source_ids.push(a.source_id);
    let new = PersonalChannelDefinitionV2 {
        revision: 2,
        sources: vec![c.clone(), a.clone(), b.clone()],
        ..old.clone()
    };
    reconcile_personal_round(&mut round, &old, &new);
    assert_eq!(round.visited_source_ids, vec![a.source_id]);
    assert_eq!(
        &round.source_ids[round.next_index as usize..],
        &[c.source_id, b.source_id]
    );
}
#[test]
fn final_observation_completion_intent_is_explicit() {
    let policy = WatchResumePolicy::default_values();
    for intent in [
        WatchObservationIntent::Heartbeat,
        WatchObservationIntent::Stop,
    ] {
        assert!(intent.qualifies_completion(95, Some(100), policy));
        assert!(!intent.qualifies_completion(94, Some(100), policy));
        assert!(!intent.qualifies_completion(100, None, policy));
    }
    assert!(!WatchObservationIntent::Skip.qualifies_completion(
        100,
        Some(100),
        policy
    ));
    assert!(WatchObservationIntent::Eof.qualifies_completion(0, None, policy));
}
