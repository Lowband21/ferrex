use super::{demand::*, presentation::*};
use crate::domains::ui::views::virtual_carousel::types::CarouselKey;
use chrono::{Duration, Utc};
use ferrex_core::{
    api::types::{catalog_indices::*, discovery::DiscoveryPlaybackHint},
    domain::content_access::ContentAccessSnapshot,
};
use ferrex_model::{EpisodeID, LibraryId, MediaID, MovieID, SeriesID};
use std::time::{Duration as StdDuration, Instant};
use uuid::Uuid;

fn library(n: u128) -> LibraryId {
    LibraryId(Uuid::from_u128(n))
}
fn grant() -> ContentAccessSnapshot {
    let now = Utc::now();
    ContentAccessSnapshot {
        account_id: Uuid::from_u128(10),
        server_id: Uuid::from_u128(20),
        policy_revision: 1,
        corpus_revision: 2,
        permitted_library_ids: vec![library(1), library(2)],
        verified_at: now - Duration::minutes(1),
        expires_at: now + Duration::hours(1),
    }
}
fn stamp() -> AllLibraryIndexStamp {
    let grant = grant();
    AllLibraryIndexStamp {
        account_id: grant.account_id,
        server_id: grant.server_id,
        policy_revision: grant.policy_revision,
        corpus_revision: grant.corpus_revision,
        catalog_sequence: 3,
        watch_sequence: 4,
    }
}
fn row(query: &str) -> RowKey {
    RowKey {
        carousel: CarouselKey::LibraryMovies(library(1).to_uuid()),
        query: query.into(),
    }
}
fn window(query: &str, range: std::ops::Range<usize>) -> Window {
    Window {
        row: row(query),
        range,
    }
}
fn movie(id: u128, owner: u128) -> Member {
    Member {
        card: CatalogIndexEntry {
            media_id: MediaID::Movie(MovieID(Uuid::from_u128(id))),
            library_id: library(owner),
        },
        watch: None,
        playback: None,
    }
}
fn ready(window: &Window, total: usize) -> RowResult {
    RowResult::Ready(LoadedWindow {
        window: window.clone(),
        total,
        members: window
            .range
            .clone()
            .map(|i| movie(i as u128 + 100, 1))
            .collect(),
    })
}
fn bound() -> State {
    let mut state = State::default();
    state.bind(Uuid::new_v4(), grant());
    state
}

fn begin(
    state: &mut State,
    windows: &[Window],
    now: Instant,
) -> Option<Flight> {
    let demands: Vec<_> =
        windows.iter().cloned().map(Demand::visible).collect();
    state.begin(&demands, now)
}

#[test]
fn far_vertical_demand_reads_only_intersecting_horizontal_windows() {
    let rows = (0..10_000).map(|i| RowViewport {
        row: row(&i.to_string()),
        top: i as f32 * 100.0,
        height: 100.0,
        count: CountState::known(50_000),
        visible: 40_000..40_010,
        overscan_before: 2,
        overscan_after: 2,
    });
    let selected = plan(rows, 500_000.0..500_200.0);
    assert_eq!(selected.len(), 2);
    assert_eq!(selected[0].retained, window("5000", 39_998..40_012));
    assert_eq!(selected[0].visible, 40_000..40_010);
    assert_eq!(selected[1].retained, window("5001", 39_998..40_012));
    let crowded = plan(
        (0..100).map(|i| RowViewport {
            row: row(&i.to_string()),
            top: i as f32,
            height: 1.0,
            count: CountState::known(50_000),
            visible: 100..104,
            overscan_before: 50,
            overscan_after: 50,
        }),
        0.0..100.0,
    );
    assert_eq!(crowded.len(), 100);
    assert_eq!(
        crowded
            .iter()
            .map(|d| d.retained.range.len())
            .sum::<usize>(),
        100 * 104
    );
    assert!(
        crowded
            .iter()
            .all(|d| d.retained.range.start <= 100
                && d.retained.range.end >= 104)
    );
}

#[test]
fn crowded_first_flight_serves_later_visible_members_before_earlier_overscan() {
    let demand = plan(
        (0..MAX_WINDOWS).map(|i| RowViewport {
            row: row(&format!("row-{i}")),
            top: i as f32,
            height: 1.0,
            count: CountState::known(1_000),
            visible: 100..104,
            overscan_before: 50,
            overscan_after: 50,
        }),
        0.0..MAX_WINDOWS as f32,
    );
    assert_eq!(demand[0].retained.range.len(), 104);
    let mut state = bound();
    let flight = state.begin(&demand, Instant::now()).unwrap();
    assert_eq!(flight.windows.len(), MAX_WINDOWS);
    assert_eq!(
        flight.windows.iter().map(|w| w.range.len()).sum::<usize>(),
        MAX_MEMBERS_PER_READ
    );
    for wanted in &demand {
        let selected = flight
            .windows
            .iter()
            .find(|w| w.row == wanted.retained.row)
            .unwrap();
        assert!(selected.range.start <= wanted.visible.start);
        assert!(selected.range.end >= wanted.visible.end);
    }
    assert_eq!(flight.windows.last().unwrap().range, 100..104);
}

#[test]
fn unknown_counts_discover_empty_then_members_after_invalidation() {
    let mut state = bound();
    let key = row("count lifecycle");
    let demand_for = |count, visible| {
        plan(
            [RowViewport {
                row: key.clone(),
                top: 0.0,
                height: 100.0,
                count,
                visible,
                overscan_before: 2,
                overscan_after: 2,
            }],
            0.0..100.0,
        )
    };
    assert_eq!(state.count(&key), CountState::Unknown);
    let demand = demand_for(state.count(&key), 0..0);
    let flight = state.begin(&demand, Instant::now()).unwrap();
    assert_eq!(flight.windows, vec![window("count lifecycle", 0..0)]);
    assert!(state.admit(&flight, stamp(), vec![ready(&flight.windows[0], 0)]));
    assert_eq!(state.count(&key), CountState::Empty);
    assert!(state.loaded(&key).is_none());
    assert_eq!(
        demand_for(state.count(&key), 0..0),
        vec![Demand::counts(key.clone())]
    );
    state.suspend();
    for _ in 0..16 {
        assert!(state.begin(&demand, Instant::now()).is_none());
        assert!(
            begin(
                &mut state,
                &[window("count lifecycle", 0..10)],
                Instant::now()
            )
            .is_none()
        );
    }
    assert_eq!(state.count(&key), CountState::Empty);

    state.invalidate();
    let demand = demand_for(state.count(&key), 0..0);
    let flight = state.begin(&demand, Instant::now()).unwrap();
    assert!(state.admit(&flight, stamp(), vec![ready(&flight.windows[0], 3)]));
    assert_eq!(state.count(&key), CountState::known(3));
    assert!(state.loaded(&key).is_none());
    assert!(state.begin(&demand, Instant::now()).is_none());
    let demand = demand_for(state.count(&key), 0..10);
    let flight = state.begin(&demand, Instant::now()).unwrap();
    assert_eq!(flight.windows, vec![window("count lifecycle", 0..3)]);
    // Count-only readiness already fixes the total under this stamp, before
    // any member coverage exists. A different total cannot slip through.
    assert!(!state.admit(&flight, stamp(), vec![ready(&flight.windows[0], 4)]));
    assert!(state.admit(&flight, stamp(), vec![ready(&flight.windows[0], 3)]));
    assert_eq!(state.loaded(&key).unwrap().members.len(), 3);
    assert!(state.begin(&demand, Instant::now()).is_none());
}

#[test]
fn positive_read_resolving_empty_does_not_repeat_under_stale_demand() {
    let mut state = bound();
    let demand = [window("resolved empty", 7..10)];
    let flight = begin(&mut state, &demand, Instant::now()).unwrap();
    assert!(state.admit(
        &flight,
        stamp(),
        vec![RowResult::Ready(LoadedWindow {
            window: window("resolved empty", 7..7),
            total: 0,
            members: vec![],
        })]
    ));
    for _ in 0..16 {
        assert!(begin(&mut state, &demand, Instant::now()).is_none());
    }
    assert_eq!(state.count(&demand[0].row), CountState::Empty);
    assert!(state.loaded(&demand[0].row).is_none());
    assert_eq!(state.retained_members(), 0);
}

#[test]
fn counts_only_window_can_follow_an_exhausted_member_budget() {
    let mut state = bound();
    let demand = [
        Demand::visible(window("members", 0..50)),
        Demand::counts(row("count")),
    ];
    let flight = state.begin(&demand, Instant::now()).unwrap();
    assert_eq!(
        flight.windows,
        vec![window("members", 0..50), window("count", 0..0)]
    );
    assert!(state.admit(
        &flight,
        stamp(),
        vec![ready(&flight.windows[0], 50), ready(&flight.windows[1], 0)]
    ));
    assert_eq!(state.count(&row("count")), CountState::Empty);
    assert!(state.begin(&demand, Instant::now()).is_none());
}

#[test]
fn planner_keeps_full_viewport_and_count_demands_beyond_offscreen_budget() {
    let demand = plan(
        (0..10).map(|i| RowViewport {
            row: row(&format!("row-{i}")),
            top: i as f32,
            height: 1.0,
            count: if matches!(i, 6 | 8 | 9) {
                CountState::Unknown
            } else {
                CountState::known(1_000)
            },
            visible: 0..50,
            overscan_before: 0,
            overscan_after: 0,
        }),
        0.0..10.0,
    );
    assert_eq!(demand.len(), 10);
    assert_eq!(
        demand.iter().map(|d| d.retained.range.len()).sum::<usize>(),
        350
    );
    assert_eq!(demand[5].retained, window("row-5", 0..50));
    assert_eq!(demand[6], Demand::counts(row("row-6")));
    assert_eq!(demand[7].retained, window("row-7", 0..50));
    assert_eq!(demand[8], Demand::counts(row("row-8")));
    assert_eq!(demand[9], Demand::counts(row("row-9")));
    let mut state = bound();
    let flight = state.begin(&demand, Instant::now()).unwrap();
    assert_eq!(
        flight.windows,
        vec![
            window("row-0", 0..50),
            window("row-6", 0..0),
            window("row-8", 0..0),
            window("row-9", 0..0),
        ]
    );
    assert!(state.admit(
        &flight,
        stamp(),
        vec![
            ready(&flight.windows[0], 1_000),
            ready(&flight.windows[1], 0),
            ready(&flight.windows[2], 7),
            ready(&flight.windows[3], 8),
        ]
    ));
    assert_eq!(state.count(&row("row-6")), CountState::Empty);
    assert_eq!(state.count(&row("row-8")), CountState::known(7));
}

#[test]
fn cached_heads_do_not_starve_later_rows_or_repeat_partial_windows() {
    let mut state = bound();
    let demand: Vec<_> =
        (0..8).map(|i| window(&format!("row-{i}"), 0..20)).collect();
    let mut flights = 0;
    while let Some(flight) = begin(&mut state, &demand, Instant::now()) {
        assert!(flight.windows.len() <= MAX_WINDOWS);
        assert!(
            flight.windows.iter().map(|w| w.range.len()).sum::<usize>()
                <= MAX_MEMBERS_PER_READ
        );
        let results = flight.windows.iter().map(|w| ready(w, 50)).collect();
        assert!(state.admit(&flight, stamp(), results));
        flights += 1;
        assert!(flights <= 4, "cache hit must make forward progress");
    }
    assert_eq!(flights, 4);
    assert!(
        demand
            .iter()
            .all(|w| state.loaded(&w.row).unwrap().window == *w)
    );
    assert_eq!(state.retained_members(), 160);
    let shifted: Vec<_> = (0..8)
        .map(|i| window(&format!("row-{i}"), 10..30))
        .collect();
    let mut flights = 0;
    while let Some(flight) = begin(&mut state, &shifted, Instant::now()) {
        let results = flight.windows.iter().map(|w| ready(w, 50)).collect();
        assert!(state.admit(&flight, stamp(), results));
        flights += 1;
        assert!(
            flights <= 2,
            "old overscan must not evict current visible rows"
        );
    }
    assert_eq!(flights, 2);
    assert_eq!(state.retained_members(), 160);
}

#[test]
fn one_flight_and_departure_account_query_fences_reject_late_results() {
    let mut state = bound();
    let demand = [window("first", 0..10)];
    let flight = begin(&mut state, &demand, Instant::now()).unwrap();
    assert!(begin(&mut state, &demand, Instant::now()).is_none());
    state.suspend();
    assert!(!state.admit(&flight, stamp(), vec![ready(&demand[0], 50)]));
    let flight = begin(&mut state, &demand, Instant::now()).unwrap();
    state.invalidate(); // The captured retained query/watch/catalog generation changed.
    assert!(!state.admit(&flight, stamp(), vec![ready(&demand[0], 50)]));
    let flight = begin(&mut state, &demand, Instant::now()).unwrap();
    let mut changed = grant();
    changed.account_id = Uuid::from_u128(11);
    state.bind(flight.visit, changed);
    assert!(!state.admit(&flight, stamp(), vec![ready(&demand[0], 50)]));
    assert_eq!(state.retained_members(), 0);
}

#[test]
fn mixed_row_failure_keeps_success_and_stops_only_failed_row_until_retry() {
    let mut state = bound();
    let demand = [window("good", 0..5), window("bad", 0..5)];
    let flight = begin(&mut state, &demand, Instant::now()).unwrap();
    assert!(state.admit(
        &flight,
        stamp(),
        vec![
            ready(&demand[0], 50),
            RowResult::Failed {
                window: demand[1].clone(),
                failure: Failure::Failed("offline".into()),
            }
        ]
    ));
    assert!(state.loaded(&demand[0].row).is_some());
    assert!(begin(&mut state, &demand, Instant::now()).is_none());
    state.retry(&demand[1].row);
    let retry = begin(&mut state, &demand, Instant::now()).unwrap();
    assert_eq!(retry.windows, vec![demand[1].clone()]);
    assert!(state.admit(&retry, stamp(), vec![ready(&demand[1], 50)]));
    assert!(state.failure(&demand[1].row).is_none());
}

#[test]
fn preparing_is_deadline_gated_bounded_and_requires_retry_after_exhaustion() {
    let mut state = bound();
    let demand = [window("preparing count", 0..0)];
    let mut now = Instant::now();
    for attempt in 1..=MAX_PREPARING_ATTEMPTS {
        let flight = begin(&mut state, &demand, now).unwrap();
        assert!(state.fail(
            &flight,
            &[demand[0].row.clone()],
            Failure::Preparing {
                retry_at: now + StdDuration::from_secs(1),
            }
        ));
        assert!(begin(&mut state, &demand, now).is_none());
        assert_eq!(state.count(&demand[0].row), CountState::Unknown);
        assert_eq!(
            state.retry_required(&demand[0].row),
            attempt == MAX_PREPARING_ATTEMPTS
        );
        now += StdDuration::from_secs(1);
    }
    assert!(begin(&mut state, &demand, now).is_none());
    state.retry(&demand[0].row);
    assert!(!state.retry_required(&demand[0].row));
    assert!(begin(&mut state, &demand, now).is_some());
}

#[test]
fn windows_and_failure_state_stay_bounded_across_many_queries_and_visits() {
    let mut state = bound();
    for i in 0..1000 {
        let demand = [window(&format!("query-{i}"), 0..50)];
        let flight = begin(&mut state, &demand, Instant::now()).unwrap();
        assert!(state.admit(&flight, stamp(), vec![ready(&demand[0], 50)]));
        assert!(
            state.retained_rows() <= state.active_capacity().0 + MAX_WINDOWS
        );
        assert!(
            state.retained_members()
                <= state.active_capacity().1 + MAX_RETAINED_MEMBERS
        );
    }
    for i in 0..1000 {
        let demand = [window(&format!("error-{i}"), 0..5)];
        let flight = begin(&mut state, &demand, Instant::now()).unwrap();
        assert!(state.fail(
            &flight,
            &[demand[0].row.clone()],
            Failure::Unsupported
        ));
        assert!(
            state.retained_rows() <= state.active_capacity().0 + MAX_WINDOWS
        );
    }
    state.bind(Uuid::new_v4(), grant());
    assert_eq!(state.retained_rows(), 0);
    state.revoke();
    assert!(
        begin(&mut state, &[window("after logout", 0..5)], Instant::now())
            .is_none()
    );
}

#[test]
fn admission_rejects_wrong_row_owner_and_same_count_substitution() {
    let mut state = bound();
    let demand = [window("owner", 0..1)];
    let flight = begin(&mut state, &demand, Instant::now()).unwrap();
    let wrong = RowResult::Ready(LoadedWindow {
        window: demand[0].clone(),
        total: 1,
        members: vec![movie(100, 2)],
    }); // Library 2 is permitted but is not this row's owner.
    assert!(!state.admit(&flight, stamp(), vec![wrong]));
    let wrong = RowResult::Ready(LoadedWindow {
        window: window("other query", 0..1),
        total: 1,
        members: vec![movie(100, 1)],
    });
    assert!(!state.admit(&flight, stamp(), vec![wrong]));
    assert_eq!(state.retained_members(), 0);
    assert!(state.admit(&flight, stamp(), vec![ready(&demand[0], 1)]));
    let mut expired = grant();
    expired.expires_at = Utc::now() - Duration::seconds(1);
    state.bind(flight.visit, expired);
    assert!(state.loaded(&demand[0].row).is_none());
}

#[test]
fn continue_typed_collision_and_episode_target_preserve_action_identity() {
    let visit = Uuid::new_v4();
    let uuid = Uuid::from_u128(100);
    let movie = movie(100, 1);
    let mut series = Member {
        card: CatalogIndexEntry {
            media_id: MediaID::Series(SeriesID(uuid)),
            library_id: library(1),
        },
        watch: None,
        playback: Some(PlaybackTarget {
            identity: CatalogIndexEntry {
                media_id: MediaID::Episode(EpisodeID(Uuid::from_u128(101))),
                library_id: library(1),
            },
            parent_series_id: Some(SeriesID(uuid)),
            hint: DiscoveryPlaybackHint::Resume,
            position_seconds: Some(120.0),
        }),
    };
    assert!(series.is_permitted(&grant().permitted_library_ids));
    let key = CarouselKey::Custom("ContinueWatching");
    assert_ne!(
        movie.poster_key(visit, key.clone(), "continue"),
        series.poster_key(visit, key.clone(), "continue")
    );
    let mut state = bound();
    let demand = [Window {
        row: RowKey {
            carousel: key,
            query: "continue".into(),
        },
        range: 0..2,
    }];
    let flight = begin(&mut state, &demand, Instant::now()).unwrap();
    assert!(state.admit(
        &flight,
        stamp(),
        vec![RowResult::Ready(LoadedWindow {
            window: demand[0].clone(),
            total: 2,
            members: vec![movie, series.clone()],
        })]
    ));
    // No artwork/summary is stored here; exact permitted actions still exist.
    assert_eq!(
        state.loaded(&demand[0].row).unwrap().members[1].playback,
        series.playback
    );
    series.playback.as_mut().unwrap().identity.library_id = library(2);
    assert!(!series.is_permitted(&grant().permitted_library_ids));
    series.playback.as_mut().unwrap().identity.library_id = library(1);
    series.playback.as_mut().unwrap().parent_series_id =
        Some(SeriesID(Uuid::from_u128(102)));
    assert!(!series.is_permitted(&grant().permitted_library_ids));
}

#[test]
fn summary_refresh_preserves_retained_identity_and_rejects_reordered_overlap() {
    let mut state = bound();
    let demand = vec![Demand::visible(window("retained", 10..20))];
    let initial = state.begin(&demand, Instant::now()).unwrap();
    assert!(state.admit(
        &initial,
        stamp(),
        vec![ready(&initial.windows[0], 100)]
    ));
    let retained = state.loaded(&row("retained")).unwrap().clone();
    assert!(state.begin(&demand, Instant::now()).is_none());
    let gaps = [PresentationGaps {
        row: row("retained"),
        positions: (10..20).collect(),
    }];
    let refresh = state
        .begin_with_summary_refresh(&demand, &gaps, Instant::now())
        .unwrap();
    assert_eq!(refresh.expected, Some(stamp()));
    assert_eq!(refresh.windows, initial.windows);
    assert_eq!(
        state
            .loaded(&row("retained"))
            .map(|w| (&w.window, w.total, &w.members)),
        Some((&retained.window, retained.total, &retained.members))
    );
    assert!(
        state
            .begin_with_summary_refresh(&demand, &gaps, Instant::now())
            .is_none()
    );
    let mut reordered = retained.clone();
    reordered.members.swap(0, 1);
    assert!(!state.admit(&refresh, stamp(), vec![RowResult::Ready(reordered)]));
    assert_eq!(
        state
            .loaded(&row("retained"))
            .map(|w| (&w.window, w.total, &w.members)),
        Some((&retained.window, retained.total, &retained.members))
    );
    assert!(state.fail(
        &refresh,
        &[row("retained")],
        Failure::Failed("changed".into())
    ));
    assert!(
        state
            .begin_with_summary_refresh(&demand, &gaps, Instant::now())
            .is_none()
    );
    state.retry(&row("retained"));
    let retry = state
        .begin_with_summary_refresh(&demand, &gaps, Instant::now())
        .unwrap();
    assert!(state.admit(&retry, stamp(), vec![RowResult::Ready(retained)]));
}

#[test]
fn hidden_empty_curated_facts_survive_bounded_library_eviction() {
    let mut state = bound();
    let hidden = [
        "ContinueWatching",
        "RecentlyAddedMovies",
        "RecentlyAddedSeries",
        "RecentlyReleasedMovies",
        "RecentlyReleasedSeries",
    ]
    .map(|name| Window {
        row: RowKey {
            carousel: CarouselKey::Custom(name),
            query: "home-v1".into(),
        },
        range: 0..0,
    });
    let flight = begin(&mut state, &hidden, Instant::now()).unwrap();
    let replies = flight.windows.iter().map(|w| ready(w, 0)).collect();
    assert!(state.admit(&flight, stamp(), replies));
    assert_eq!(
        state.retained_rows(),
        0,
        "fixed negatives own no dynamic records"
    );
    for i in 0..32 {
        let windows = (0..3)
            .map(|j| window(&format!("library-{i}-{j}"), 0..4))
            .collect::<Vec<_>>();
        let flight = begin(&mut state, &windows, Instant::now()).unwrap();
        let replies = flight.windows.iter().map(|w| ready(w, 100)).collect();
        assert!(state.admit(&flight, stamp(), replies));
        assert_eq!(state.hidden_empty_rows(), 5);
        assert!(
            state.retained_rows() <= state.active_capacity().0 + MAX_WINDOWS
        );
        for w in &hidden {
            assert_eq!(state.count(&w.row), CountState::Empty);
        }
    }
    // With only one hidden row, member pressure can occur before the remaining
    // seven row slots fill. It must evict actual members, not the Empty fact.
    let mut state = bound();
    let flight = begin(&mut state, &hidden[..1], Instant::now()).unwrap();
    assert!(state.admit(&flight, stamp(), vec![ready(&flight.windows[0], 0)]));
    for i in 0..16 {
        let flight = begin(
            &mut state,
            &[window(&format!("members-{i}"), 0..50)],
            Instant::now(),
        )
        .unwrap();
        assert!(state.admit(
            &flight,
            stamp(),
            vec![ready(&flight.windows[0], 100)]
        ));
        assert_eq!(state.count(&hidden[0].row), CountState::Empty);
        assert!(
            state.retained_members()
                <= state.active_capacity().1 + MAX_RETAINED_MEMBERS
        );
    }
}

#[test]
fn successive_summary_flights_cover_later_visible_holes_and_both_overscan_edges()
 {
    use std::collections::{HashMap, HashSet};
    let mut state = bound();
    let demands = ["A", "B"].map(|query| Demand {
        retained: window(query, 0..50),
        visible: 10..40,
    });
    // Retain all identities before independently evicting their presentation.
    for _ in 0..8 {
        let Some(flight) = state.begin(&demands, Instant::now()) else {
            break;
        };
        let results = flight.windows.iter().map(|w| ready(w, 100)).collect();
        assert!(state.admit(&flight, stamp(), results));
    }
    assert_eq!(state.retained_members(), 100);
    let visit = state.visit();
    let retained: Vec<_> = demands
        .iter()
        .map(|d| state.loaded(&d.retained.row).unwrap().clone())
        .collect();
    // These entries are present, including verified negative hits at12/17.
    // The transport may bridge them inside a contiguous row window, but they
    // must not themselves remain missing and restart a visible prefix.
    let mut present: HashMap<RowKey, HashSet<usize>> = HashMap::from([
        (row("A"), HashSet::from([2, 12])),
        (row("B"), HashSet::from([17, 45])),
    ]);
    let gaps = |present: &HashMap<RowKey, HashSet<usize>>| {
        demands
            .iter()
            .map(|d| PresentationGaps {
                row: d.retained.row.clone(),
                positions: d
                    .retained
                    .range
                    .clone()
                    .filter(|position| {
                        !present[&d.retained.row].contains(position)
                    })
                    .collect(),
            })
            .filter(|g| !g.positions.is_empty())
            .collect::<Vec<_>>()
    };
    let mut flights = vec![];
    for _ in 0..8 {
        let missing = gaps(&present);
        let before: usize = missing.iter().map(|g| g.positions.len()).sum();
        let Some(flight) = state.begin_with_summary_refresh(
            &demands,
            &missing,
            Instant::now(),
        ) else {
            assert_eq!(
                before, 0,
                "later visible positions and overscan must not starve"
            );
            break;
        };
        assert_eq!(flight.expected, Some(stamp()));
        assert!(flight.windows.len() <= MAX_WINDOWS);
        assert!(
            flight.windows.iter().map(|w| w.range.len()).sum::<usize>()
                <= MAX_MEMBERS_PER_READ
        );
        assert!(
            state
                .begin_with_summary_refresh(&demands, &missing, Instant::now())
                .is_none()
        );
        for w in &flight.windows {
            present.get_mut(&w.row).unwrap().extend(w.range.clone());
        }
        let after: usize =
            gaps(&present).iter().map(|g| g.positions.len()).sum();
        assert!(
            after < before,
            "every flight must recover at least one actual hole"
        );
        let results = flight.windows.iter().map(|w| ready(w, 100)).collect();
        assert!(state.admit(&flight, stamp(), results));
        flights.push(flight);
    }
    assert_eq!(
        flights[0].windows,
        vec![window("A", 10..40), window("B", 10..30)]
    );
    assert_eq!(
        flights[1].windows[0],
        window("B", 30..40),
        "the next visible read starts at B's unserved tail"
    );
    assert!(flights.len() <= 4);
    assert!(gaps(&present).is_empty());
    assert!(
        state
            .begin_with_summary_refresh(&demands, &[], Instant::now())
            .is_none()
    );
    assert_eq!(state.visit(), visit);
    for old in retained {
        let now = state.loaded(&old.window.row).unwrap();
        assert_eq!(
            (&now.window, now.total, &now.members),
            (&old.window, old.total, &old.members)
        );
    }
    assert_eq!(state.retained_rows(), 2);
    assert_eq!(state.retained_members(), 100);
}

#[test]
fn stationary_tall_viewport_services_every_row_and_evicts_offscreen_first() {
    println!(
        "HOME_CAPACITY_STRUCTURE_BYTES state,row,window,member={:?}",
        capacity_structure_bytes()
    );
    let mut state = bound();
    let demands_for = |state: &State| {
        plan(
            (0..12).map(|i| {
                let key = row(&format!("tall-{i}"));
                RowViewport {
                    row: key.clone(),
                    top: i as f32 * 100.,
                    height: 100.,
                    count: state.count(&key),
                    visible: 0..30,
                    overscan_before: 2,
                    overscan_after: 2,
                }
            }),
            0.0..1200.0,
        )
    };
    let mut flights = 0;
    loop {
        let demand = demands_for(&state);
        assert_eq!(
            demand.len(),
            12,
            "a known-empty library still owns its visible count record"
        );
        let Some(flight) = state.begin(&demand, Instant::now()) else {
            break;
        };
        assert!(flight.windows.len() <= MAX_WINDOWS);
        assert!(
            flight.windows.iter().map(|w| w.range.len()).sum::<usize>()
                <= MAX_MEMBERS_PER_READ
        );
        let results = flight
            .windows
            .iter()
            .map(|w| {
                if w.row == row("tall-3") {
                    RowResult::Failed {
                        window: w.clone(),
                        failure: Failure::Unsupported,
                    }
                } else {
                    ready(w, if w.row == row("tall-4") { 0 } else { 100 })
                }
            })
            .collect();
        assert!(state.admit(&flight, stamp(), results));
        flights += 1;
        assert!(
            flights < 16,
            "finished active ranges cannot be evicted to service later rows"
        );
    }
    assert_eq!(state.retained_rows(), 12);
    assert_eq!(state.retained_members(), 10 * 32);
    assert!(state.failure(&row("tall-3")).is_some());
    assert_eq!(state.count(&row("tall-4")), CountState::Empty);
    for i in (0..12).filter(|i| !matches!(i, 3 | 4)) {
        assert_eq!(
            state
                .loaded(&row(&format!("tall-{i}")))
                .unwrap()
                .window
                .range,
            0..32
        );
    }
    let stable = demands_for(&state);
    for _ in 0..16 {
        assert!(state.begin(&stable, Instant::now()).is_none());
    }
    let far = [Demand::visible(window("far", 100..130))];
    let flight = state.begin(&far, Instant::now()).unwrap();
    assert!(state.admit(
        &flight,
        stamp(),
        vec![ready(&flight.windows[0], 1000)]
    ));
    assert_eq!(state.active_capacity(), (1, 30));
    assert_eq!(state.loaded(&row("far")).unwrap().window.range, 100..130);
    assert!(state.retained_rows() <= 1 + MAX_WINDOWS);
    assert!(state.retained_members() <= 30 + MAX_RETAINED_MEMBERS);
    state.suspend();
    assert_eq!(state.active_capacity(), (0, 0));
    assert!(state.retained_rows() <= MAX_WINDOWS);
    assert!(state.retained_members() <= MAX_RETAINED_MEMBERS);
}

#[test]
fn a_horizontal_viewport_larger_than_one_read_keeps_successive_coverage() {
    let mut state = bound();
    let demand = [Demand {
        retained: window("wide", 98..222),
        visible: 100..220,
    }];
    let mut flights = 0;
    while let Some(flight) = state.begin(&demand, Instant::now()) {
        assert_eq!(flight.windows.len(), 1);
        assert!(flight.windows[0].range.len() <= MAX_MEMBERS_PER_READ);
        assert!(state.admit(
            &flight,
            stamp(),
            vec![ready(&flight.windows[0], 1000)]
        ));
        flights += 1;
        assert!(
            flights <= 4,
            "the first50 cannot replace the already retained tail/prefix"
        );
    }
    assert_eq!(flights, 4);
    assert_eq!(state.loaded(&row("wide")).unwrap().window.range, 98..222);
    assert_eq!(state.retained_members(), 124);
}

#[test]
fn active_presentation_refusal_keeps_prior_rows_and_waits_for_demand_change_or_retry()
 {
    let mut state = bound();
    let now = Instant::now();
    let demands = [
        Demand::visible(window("a", 0..30)),
        Demand::visible(window("b", 0..30)),
    ];
    let first = state.begin(&demands, now).unwrap();
    assert!(state.admit(
        &first,
        stamp(),
        first.windows.iter().map(|w| ready(w, 100)).collect()
    ));
    let prior = state.loaded(&row("a")).unwrap().clone();
    let next = state.begin(&demands, now).unwrap();
    assert!(state.refuse_presentation(&next));
    assert_eq!(state.stamp(), Some(&stamp()));
    assert_eq!(state.loaded(&row("a")).unwrap().members, prior.members);
    assert!(state.loaded(&row("b")).is_some());
    assert_eq!(state.loaded(&row("b")).unwrap().window.range, 0..20);
    for _ in 0..16 {
        assert!(state.begin(&demands, now).is_none());
    }
    assert!(demands.iter().all(|d| state.failure(&d.retained.row)
        == Some(&Failure::PresentationCapacity)));
    state.suspend();
    assert!(
        state.begin(&demands, now).is_none(),
        "exact Back with the same working set keeps the refusal"
    );
    state.retry(&row("b"));
    let retry = state.begin(&demands, now).unwrap();
    assert_eq!(retry.windows, vec![window("b", 20..30)]);
    assert!(state.refuse_presentation(&retry));
    let reduced = [
        Demand::visible(window("a", 0..10)),
        Demand::visible(window("b", 0..10)),
    ];
    assert!(state.begin(&reduced, now).is_none());
    assert!(
        reduced
            .iter()
            .all(|d| state.failure(&d.retained.row).is_none())
    );
    assert_eq!(state.retained_members(), 20);
}
