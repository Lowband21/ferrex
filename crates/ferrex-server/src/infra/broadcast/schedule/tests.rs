use super::*;
use crate::infra::broadcast::{lineup::Transport, wire::Station};

fn station(source: Uuid, channel: Uuid, now: i64) -> Channel {
    let programmes = (0..5)
        .map(|i| {
            let mut p = timer(
                channel,
                "New orbit",
                now + i * 3600,
                now + (i + 1) * 3600,
            );
            p.season = Some(1);
            p.episode = Some([1, 2, 3, 1, 4][i as usize]);
            p.new = [Some(true), Some(false), None, Some(true), Some(true)]
                [i as usize];
            p.genre = Genre::Series;
            p
        })
        .collect();
    Channel {
        station: Station {
            id: channel,
            source,
            name: "Test station".into(),
            number: "1".into(),
            group: None,
            favourite: false,
            hidden: false,
            order: None,
            programmes,
        },
        order: 1,
        keys: HashMap::new(),
        transport: Transport::Provider(7),
    }
}

#[test]
fn daily_bulletins_without_episode_ids_are_distinct_even_with_the_same_subtitle()
 {
    let source = Uuid::new_v4();
    let channel = station(source, Uuid::new_v4(), 1800000000);
    let mut first = channel.station.programmes[0].clone();
    first.title = "News".into();
    first.subtitle = Some("Evening edition".into());
    first.genre = Genre::News;
    first.season = None;
    first.episode = None;
    let mut next = first.clone();
    next.start += DAY;
    next.end += DAY;
    next.id = airing_id(channel.station.id, next.start);
    assert_ne!(
        identity(source, &first, None),
        identity(source, &next, None)
    );
    assert_eq!(
        identity(source, &first, Some("EP42")),
        identity(source, &next, Some("EP42"))
    );
}

#[test]
fn delayed_retries_survive_guide_loss_but_never_restart_a_cancelled_rule() {
    let now = 1_800_000_000;
    let [owner, source, channel, request] =
        std::array::from_fn(|_| Uuid::new_v4());
    let station = station(source, channel, now);
    let schedule = Schedule::Series {
        programme: station.station.programmes[0].id,
        new_only: true,
    };
    let rule = Saved::new(
        owner,
        request,
        &station,
        schedule.clone(),
        Options::default(),
        now,
    )
    .unwrap();
    let id = rule.rule.id;
    let mut ledger = Ledger::default();
    ledger.add(rule.clone()).unwrap();
    assert!(
        ledger
            .previous(id, channel, &schedule, Options::default())
            .unwrap()
            .is_some()
    );
    assert!(
        ledger
            .previous(
                id,
                channel,
                &schedule,
                Options {
                    priority: 1,
                    ..Default::default()
                }
            )
            .is_err()
    );
    ledger.cancel_rule(owner, id, now).unwrap();
    let mut restored: Ledger =
        serde_json::from_slice(&serde_json::to_vec(&ledger).unwrap()).unwrap();
    assert!(restored.add(rule).is_err());
    assert!(restored.jobs.is_empty() && restored.rules.is_empty());
    assert!(
        restored
            .previous(
                Saved::key(Uuid::new_v4(), request),
                channel,
                &schedule,
                Options::default()
            )
            .unwrap()
            .is_none()
    );
    restored.expand(&Lineups::new(), now + DAY + 1, |_| true);
    assert!(restored.retired.is_empty());
}

#[test]
fn expansion_is_idempotent_and_tracks_new_episodes_after_restart() {
    let now = 1_800_000_000;
    let [owner, source, channel, request] =
        std::array::from_fn(|_| Uuid::new_v4());
    let station = station(source, channel, now);
    let programme = station.station.programmes[0].id;
    let rule = Saved::new(
        owner,
        request,
        &station,
        Schedule::Series {
            programme,
            new_only: true,
        },
        Options::default(),
        now,
    )
    .unwrap();
    let mut ledger = Ledger::default();
    ledger.add(rule.clone()).unwrap();
    ledger.add(rule.clone()).unwrap();
    let mut directory = Directory {
        source,
        channels: vec![station],
        streams: 1,
        skipped: 0,
        guide_problem: None,
    };
    directory.channels[0].station.programmes.truncate(4);
    let mut lineups = HashMap::from([(source, Arc::new(directory))]);
    ledger.expand(&lineups, now, |_| true);
    assert_eq!(ledger.jobs.len(), 1);
    assert!(
        ledger.rules[&rule.rule.id]
            .rule
            .problem
            .as_deref()
            .unwrap()
            .contains("marker")
    );
    ledger.jobs.values_mut().next().unwrap().detail.status = Status::Recording;
    let mut ledger: Ledger =
        serde_json::from_str(&serde_json::to_string(&ledger).unwrap()).unwrap();
    ledger.recover(now + 100);
    let job = ledger.jobs.values().next().unwrap();
    assert!(job.interrupted && job.scheduled());
    Arc::make_mut(lineups.get_mut(&source).unwrap()).channels[0] =
        self::station(source, channel, now);
    ledger.expand(&lineups, now + 100, |_| true);
    ledger.expand(&lineups, now + 200, |_| true);
    assert_eq!(ledger.jobs.len(), 2);
    let mut episodes = ledger
        .jobs
        .values()
        .map(|j| j.detail.programme.episode.unwrap())
        .collect::<Vec<_>>();
    episodes.sort();
    assert_eq!(episodes, [1, 4]);
}

#[test]
fn revising_a_series_keeps_recorded_and_skipped_airings_and_excludes_films() {
    let now = 1_800_000_000;
    let [owner, source, channel, request] =
        std::array::from_fn(|_| Uuid::new_v4());
    let mut station = station(source, channel, now);
    let chosen = station.station.programmes[0].id;
    let mut film = timer(channel, "New orbit", now + 5 * 3600, now + 6 * 3600);
    film.genre = Genre::Film;
    film.new = Some(true);
    let film_id = film.id;
    station.station.programmes.push(film);
    let series = |programme| Schedule::Series {
        programme,
        new_only: false,
    };
    assert!(
        Saved::new(
            owner,
            request,
            &station,
            series(film_id),
            Options::default(),
            now
        )
        .is_err()
    );
    let rule = Saved::new(
        owner,
        request,
        &station,
        series(chosen),
        Options {
            allow_repeats: true,
            ..Default::default()
        },
        now,
    )
    .unwrap();
    let id = rule.rule.id;
    let mut ledger = Ledger::default();
    ledger.add(rule).unwrap();
    let directory = Directory {
        source,
        channels: vec![station],
        streams: 1,
        skipped: 0,
        guide_problem: None,
    };
    let lineups = HashMap::from([(source, Arc::new(directory))]);
    ledger.expand(&lineups, now, |_| true);
    assert_eq!(ledger.jobs.len(), 5);
    let job_at = |index: i64| {
        Uuid::new_v5(&id, airing_id(channel, now + index * 3600i64).as_bytes())
    };
    ledger.jobs.get_mut(&job_at(0)).unwrap().detail.status = Status::Completed;
    ledger.jobs.get_mut(&job_at(1)).unwrap().detail.status = Status::Cancelled;
    let options = Options {
        keep_latest: Some(3),
        ..Default::default()
    };
    ledger.revise(owner, id, options, Some(true)).unwrap();
    ledger.expand(&lineups, now, |_| true);
    assert_eq!(ledger.jobs.len(), 3);
    assert_eq!(ledger.jobs[&job_at(0)].options.keep_latest, Some(3));
    assert_eq!(ledger.jobs[&job_at(1)].detail.status, Status::Cancelled);
    assert!(ledger.jobs[&job_at(4)].scheduled());
    ledger.revise(owner, id, options, Some(false)).unwrap();
    ledger.expand(&lineups, now, |_| true);
    assert_eq!(ledger.jobs.len(), 4);
    assert!(ledger.jobs[&job_at(2)].scheduled());
    assert!(!ledger.jobs.contains_key(&job_at(3)));
    assert_eq!(ledger.jobs[&job_at(0)].detail.status, Status::Completed);
    assert_eq!(ledger.jobs[&job_at(1)].detail.status, Status::Cancelled);
}

#[test]
fn a_moved_episode_keeps_its_id_and_a_replacement_is_a_conflict() {
    let now = 1_800_000_000;
    let [owner, channel_id] = std::array::from_fn(|_| Uuid::new_v4());
    let config=Settings::parse("[storage]\ndirectory='/recordings'\n[[sources]]\nkind='m3u'\nid='public'\nall_users=true\nname='Test'\nlocation='/input'").unwrap();
    let source = config.sources[0].id;
    let channel = station(source, channel_id, now + 3600);
    let mut directory = Directory {
        source,
        channels: vec![channel],
        streams: 1,
        skipped: 0,
        guide_problem: None,
    };
    let request = Uuid::new_v4();
    let saved = Saved::new(
        owner,
        request,
        &directory.channels[0],
        Schedule::Programme {
            programme: directory.channels[0].station.programmes[0].id,
        },
        Options {
            before: 120,
            allow_repeats: true,
            ..Default::default()
        },
        now,
    )
    .unwrap();
    let mut ledger = Ledger::default();
    ledger.add(saved).unwrap();
    let listings = |directory: &Directory| {
        HashMap::from([(source, Arc::new(directory.clone()))])
    };
    ledger.expand(&listings(&directory), now, |_| true);
    let id = *ledger.jobs.keys().next().unwrap();
    ledger.jobs.get_mut(&id).unwrap().detail.protected = true;
    let moved = &mut directory.channels[0].station.programmes[0];
    moved.start += 600;
    moved.end += 600;
    moved.id = airing_id(channel_id, moved.start);
    ledger.reconcile(&directory, now);
    ledger.expand(&listings(&directory), now, |_| true);
    assert_eq!(ledger.jobs.len(), 1);
    let item = &ledger.jobs[&id].detail;
    assert!(item.protected);
    assert_eq!(item.start, now + 4080);
    let mut changed = directory.clone();
    changed.channels[0].station.programmes[0].title =
        "Other programme".to_string();
    changed.channels[0].station.programmes.remove(3);
    ledger.reconcile(&changed, now);
    ledger.forecast(
        &config,
        &listings(&changed),
        &Availability::default(),
        true,
        now,
    );
    assert_eq!(ledger.jobs[&id].detail.status, Status::Conflict);
    ledger.reconcile(&directory, now);
    ledger.forecast(
        &config,
        &listings(&directory),
        &Availability::default(),
        true,
        now,
    );
    assert_eq!(ledger.jobs[&id].detail.status, Status::Upcoming);
    ledger.jobs.get_mut(&id).unwrap().detail.status = Status::Cancelled;
    ledger.forget(id, now);
    ledger.expand(&listings(&directory), now, |_| true);
    assert!(
        ledger.jobs.is_empty(),
        "Purging a skipped airing must not rebook it"
    );
    ledger.expand(&listings(&directory), now + DAY, |_| true);
    assert!(ledger.rules.is_empty());
    assert!(ledger.skipped.is_empty());
}

#[test]
fn a_named_timer_repeats_as_episodes_even_without_a_guide() {
    let now = 1_800_000_000;
    let source = Uuid::new_v4();
    let mut channel = station(source, Uuid::new_v4(), now);
    channel.station.programmes.clear();
    let rule = Saved::new(
        Uuid::new_v4(),
        Uuid::new_v4(),
        &channel,
        Schedule::Timer {
            title: "Evening news".into(),
            start: now + 60,
            end: now + 1860,
            weekdays: vec![1, 2, 3, 4, 5],
            zone: Some("UTC".into()),
        },
        Options {
            keep_latest: Some(3),
            ..Default::default()
        },
        now,
    )
    .unwrap();
    assert!(rule.series());
    let mut ledger = Ledger::default();
    ledger.add(rule).unwrap();
    ledger.expand(&Lineups::new(), now, |id| id != source);
    assert!(ledger.jobs.is_empty());
    assert_eq!(
        ledger
            .rules
            .values()
            .next()
            .unwrap()
            .rule
            .problem
            .as_deref(),
        Some(PAUSED)
    );
    ledger.expand(&Lineups::new(), now, |_| true);
    assert!(ledger.rules.values().next().unwrap().rule.problem.is_none());
    assert_eq!(ledger.jobs.len(), 10);
    assert!(ledger.jobs.values().all(|j| j.series()
        && j.detail.programme.title == "Evening news"
        && j.options.keep_latest == Some(3)));
    let keys = ledger
        .jobs
        .values()
        .map(|j| j.identity)
        .collect::<HashSet<_>>();
    assert_eq!(keys.len(), 10);
}

#[test]
fn weekly_timer_keeps_the_chosen_occurrence_of_a_repeated_hour() {
    for offset in ["+01:00", "+00:00"] {
        let chosen = chrono::DateTime::parse_from_rfc3339(&format!(
            "2026-10-25T01:30:00{offset}"
        ))
        .unwrap()
        .timestamp();
        let starts =
            weekly(chosen, &[7], Some("Europe/London"), chosen - 60).unwrap();
        assert_eq!(starts[0], chosen);
        assert_eq!(
            starts[1],
            chrono::DateTime::parse_from_rfc3339("2026-11-01T01:30:00Z")
                .unwrap()
                .timestamp()
        );
    }
}

#[test]
fn daylight_saving_preserves_local_clock_and_weekdays() {
    let first =
        chrono::DateTime::parse_from_rfc3339("2026-03-06T18:00:00-05:00")
            .unwrap()
            .timestamp();
    let times =
        weekly(first, &[1, 2, 3, 4, 5], Some("America/New_York"), first)
            .unwrap();
    assert_eq!(times[0], first);
    assert_eq!(times[1] - times[0], 71 * 3600);
    assert_eq!(times[2] - times[1], DAY);
    assert!(weekly(first, &[8], None, first).is_err());
    assert!(weekly(first, &[1], Some("nowhere"), first).is_err());
}

#[test]
fn shared_and_back_to_back_slots_need_no_extra_tuner() {
    let [a, b, c] = std::array::from_fn(|_| Uuid::new_v4());
    let booked = [
        Slot {
            key: a,
            start: 0,
            end: 5,
        },
        Slot {
            key: b,
            start: 5,
            end: 10,
        },
    ];
    assert!(fits(
        &booked,
        Slot {
            key: c,
            start: 0,
            end: 10
        },
        2
    ));
    assert!(!fits(
        &booked,
        Slot {
            key: c,
            start: 0,
            end: 10
        },
        1
    ));
    assert!(fits(
        &booked,
        Slot {
            key: a,
            start: 0,
            end: 5
        },
        1
    ));
    assert!(!fits(
        &booked,
        Slot {
            key: a,
            start: 0,
            end: 6
        },
        1
    ));
    assert!(fits(
        &booked,
        Slot {
            key: c,
            start: 10,
            end: 20
        },
        1
    ));
    let duplicates = [booked[0], booked[0]];
    assert!(fits(
        &duplicates,
        Slot {
            key: b,
            start: 1,
            end: 4
        },
        2
    ));
}

#[test]
fn padding_and_priority_can_resolve_a_forecast_before_the_capture() {
    let settings=Settings::parse("[storage]\ndirectory='/dvr'\n[[sources]]\nkind='m3u'\nid='test'\nname='Test'\nlocation='/test'\nall_users=true").unwrap();
    let source = settings.sources[0].id;
    let owner = Uuid::new_v4();
    let now = 1000;
    let a = station(source, Uuid::new_v4(), now);
    let b = station(source, Uuid::new_v4(), now);
    let mut ledger = Ledger::default();
    let mut rules = Vec::new();
    for (i, c) in [&a, &b].into_iter().enumerate() {
        let rule = Saved::new(
            owner,
            Uuid::new_v4(),
            c,
            Schedule::Programme {
                programme: c.station.programmes[i].id,
            },
            Options {
                priority: i as i16,
                before: 60,
                ..Default::default()
            },
            now,
        )
        .unwrap();
        rules.push(rule.rule.id);
        ledger.add(rule).unwrap();
    }
    let lineups = HashMap::from([(
        source,
        Arc::new(Directory {
            source,
            channels: vec![a, b],
            streams: 1,
            skipped: 0,
            guide_problem: None,
        }),
    )]);
    ledger.expand(&lineups, now, |_| true);
    ledger.forecast(&settings, &lineups, &Availability::default(), true, now);
    assert!(
        ledger
            .jobs
            .values()
            .any(|j| j.detail.status == Status::Conflict
                && j.detail.rule == rules[0])
    );
    assert!(
        ledger
            .revise(Uuid::new_v4(), rules[1], Options::default(), None)
            .is_err()
    );
    let winner = ledger
        .jobs
        .values()
        .find(|j| j.detail.rule == rules[1])
        .unwrap()
        .detail
        .id;
    let loser = ledger
        .jobs
        .values()
        .find(|j| j.detail.rule == rules[0])
        .unwrap()
        .detail
        .id;
    assert_eq!(ledger.jobs[&loser].detail.overlaps, vec![winner]);
    // Limits can change before the next guide refresh. Re-evaluate both
    // directions, including suspension and recovery, on the same lineup.
    let mut updated = ledger.clone();
    for (limit, conflicts) in [(2, 0), (1, 1), (0, 2), (2, 0)] {
        updated.forecast(
            &settings,
            &lineups,
            &Availability {
                streams: HashMap::from([(source, limit)]),
                ..Default::default()
            },
            true,
            now,
        );
        assert_eq!(
            updated
                .jobs
                .values()
                .filter(|j| j.detail.status == Status::Conflict)
                .count(),
            conflicts
        );
        if limit == 0 {
            assert!(updated.jobs.values().all(|j| {
                j.detail
                    .problem
                    .as_ref()
                    .is_some_and(|s| s.contains("provider"))
            }));
        }
        if limit == 2 {
            assert!(
                updated.jobs.values().all(|j| j.detail.overlaps.is_empty()
                    && j.detail.problem.is_none())
            );
        }
    }
    assert_eq!(
        ledger.jobs[&loser].detail.problem.as_deref(),
        Some(TRIM_BOTH)
    );
    let mut private = ledger.clone();
    private.jobs.get_mut(&winner).unwrap().owner = Uuid::new_v4();
    private.forecast(&settings, &lineups, &Availability::default(), true, now);
    assert!(private.jobs[&loser].detail.overlaps.is_empty());
    let airing = &private.jobs[&loser].detail;
    assert!(!private.has_imminent_conflict(airing.start - 91));
    assert!(private.has_imminent_conflict(airing.start - 90));
    assert!(private.has_imminent_conflict(airing.end - 1));
    assert!(!private.has_imminent_conflict(airing.end));
    assert_eq!(
        private.jobs[&loser].detail.problem.as_deref(),
        Some(CAPACITY)
    );
    // A user who has lost the right to record must not continue to
    // consume a forecast slot. Reinstating access restores the priorities.
    let previous_owner = private.jobs[&winner].owner;
    private.forecast(
        &settings,
        &lineups,
        &Availability {
            denied: HashSet::from([(source, previous_owner)]),
            ..Default::default()
        },
        true,
        now,
    );
    assert_eq!(private.jobs[&winner].detail.status, Status::Conflict);
    assert!(
        private.jobs[&winner]
            .detail
            .problem
            .as_deref()
            .is_some_and(|p| p.contains("permissions"))
    );
    assert_eq!(private.jobs[&loser].detail.status, Status::Upcoming);
    private.forecast(&settings, &lineups, &Availability::default(), true, now);
    assert_eq!(private.jobs[&winner].detail.status, Status::Upcoming);
    assert_eq!(private.jobs[&loser].detail.status, Status::Conflict);
    // The same overlap can be removed by changing only the lower
    // priority booking when it is the one with the extra padding.
    let mut flip = ledger.clone();
    flip.revise(
        owner,
        rules[0],
        Options {
            priority: 2,
            ..Default::default()
        },
        None,
    )
    .unwrap();
    flip.forecast(&settings, &lineups, &Availability::default(), true, now);
    assert_eq!(flip.jobs[&winner].detail.problem.as_deref(), Some(TRIM));
    assert!(flip.jobs[&loser].detail.overlaps.is_empty());
    ledger
        .revise(owner, rules[1], Options::default(), None)
        .unwrap();
    ledger.forecast(&settings, &lineups, &Availability::default(), true, now);
    assert!(
        ledger
            .jobs
            .values()
            .all(|j| j.detail.status == Status::Upcoming)
    );
    ledger.forecast(&settings, &lineups, &Availability::default(), false, now);
    assert!(
        ledger
            .jobs
            .values()
            .all(|j| j.detail.status == Status::Conflict)
    );
    ledger.cancel_rule(owner, rules[0], now).unwrap();
    assert!(
        ledger
            .jobs
            .values()
            .any(|j| j.detail.status == Status::Cancelled)
    );
}

#[test]
fn choosing_one_airing_is_atomic_and_cannot_displace_another_booking() {
    let settings = Settings::parse("[storage]\ndirectory='/dvr'\n[[sources]]\nkind='m3u'\nid='test'\nname='Test'\nlocation='/test'\nall_users=true").unwrap();
    let source = settings.sources[0].id;
    let owner = Uuid::new_v4();
    let now = 1000;
    let a = station(source, Uuid::new_v4(), now);
    let b = station(source, Uuid::new_v4(), now);
    let timer = |c: &Channel, start, end, priority| {
        Saved::new(
            owner,
            Uuid::new_v4(),
            c,
            Schedule::Timer {
                title: c.station.name.clone(),
                start,
                end,
                weekdays: vec![],
                zone: None,
            },
            Options {
                priority,
                ..Default::default()
            },
            now,
        )
        .unwrap()
    };
    let mut ledger = Ledger::default();
    ledger.add(timer(&a, 1200, 1600, 3)).unwrap();
    ledger.add(timer(&b, 1400, 2000, 2)).unwrap();
    let later = timer(&a, 1800, 2200, 1);
    let lineups = HashMap::from([(
        source,
        Arc::new(Directory {
            source,
            channels: vec![a, b],
            streams: 1,
            skipped: 0,
            guide_problem: None,
        }),
    )]);
    let plan = |l: &mut Ledger| {
        l.expand(&lineups, now, |_| true);
        l.forecast(&settings, &lineups, &Availability::default(), true, now);
    };
    plan(&mut ledger);
    let conflict = ledger
        .jobs
        .values()
        .find(|j| j.detail.status == Status::Conflict)
        .unwrap();
    let (record, skip) = (conflict.detail.id, conflict.detail.overlaps[0]);
    let choice = ledger.choice(owner, record, skip, now).unwrap();
    assert!(ledger.choice(Uuid::new_v4(), record, skip, now).is_none());
    assert!(ledger.choice(owner, record, skip, 1200).is_none());
    for edit in [
        (|j: &mut Job| j.detail.protected = true) as fn(&mut Job),
        |j| j.interrupted = true,
        |j| j.detail.status = Status::Recording,
        |j| j.detail.start += 45,
        |j| j.detail.programme.episode = Some(12),
        |j| j.detail.programme.title = "Replacement programme".into(),
        |j| j.owner = Uuid::new_v4(),
        |j| j.detail.bytes = 100,
    ] {
        let mut stale = ledger.clone();
        edit(stale.jobs.get_mut(&skip).unwrap());
        assert!(
            stale
                .record_instead(owner, choice, now, |_| panic!("stale choice"))
                .is_err()
        );
    }
    for priority in [1, 4] {
        let mut blocked = ledger.clone();
        let mut third = later.clone();
        third.rule.options.priority = priority;
        blocked.add(third).unwrap();
        plan(&mut blocked);
        let before = blocked.clone();
        assert!(blocked.record_instead(owner, choice, now, plan).is_err());
        assert_eq!(blocked, before);
    }
    let before = ledger.rules.clone();
    ledger.record_instead(owner, choice, now, plan).unwrap();
    plan(&mut ledger);
    assert_eq!(ledger.rules, before);
    assert_eq!(ledger.jobs[&record].detail.status, Status::Upcoming);
    assert_eq!(ledger.jobs[&skip].detail.status, Status::Cancelled);
    assert!(ledger.record_instead(owner, choice, now, plan).is_err());
}

#[test]
fn retention_spares_active_protected_permanent_and_restored_media() {
    let now = 1_800_000_000;
    let [owner, source, channel] = std::array::from_fn(|_| Uuid::new_v4());
    let station = station(source, channel, now);
    let programme = station.station.programmes[0].id;
    let rule = Saved::new(
        owner,
        Uuid::new_v4(),
        &station,
        Schedule::Series {
            programme,
            new_only: false,
        },
        Options {
            keep_latest: Some(1),
            allow_repeats: true,
            ..Default::default()
        },
        now,
    )
    .unwrap();
    let mut ledger = Ledger::default();
    ledger.add(rule).unwrap();
    let lineups = HashMap::from([(
        source,
        Arc::new(Directory {
            source,
            channels: vec![station],
            streams: 1,
            skipped: 0,
            guide_problem: None,
        }),
    )]);
    ledger.expand(&lineups, now, |_| true);
    let mut ids = Vec::new();
    for (i, job) in ledger.jobs.values_mut().enumerate() {
        ids.push(job.detail.id);
        job.detail.status = if i == 0 {
            Status::Recording
        } else {
            Status::Completed
        };
        job.detail.protected = i == 1;
        job.detail.permanent = i == 2;
        job.detail.bytes = 100 << 20;
    }
    let policy = Default::default();
    let victims = ledger.expired(&policy, 500 << 20, false, now, |_| true);
    assert_eq!(victims.len(), 1);
    assert!(ids[3..].contains(&victims[0]));
    let job = ledger.jobs.get_mut(&victims[0]).unwrap();
    job.trash(now + 60).unwrap();
    assert!(job.restore(now + 60).is_err());
    job.restore(now + 1).unwrap();
    assert!(job.detail.protected);
    assert!(
        ledger
            .jobs
            .get_mut(&ids[2])
            .unwrap()
            .trash(now + 60)
            .is_err()
    );
    assert!(
        ledger
            .expired(&policy, 500 << 20, false, now, |_| true)
            .is_empty()
    );
    assert_eq!(
        ledger
            .expired(&policy, 500 << 20, true, now, |_| true)
            .len(),
        1
    );
}

#[test]
fn moving_stations_reorders_only_this_viewers_pins() {
    let owner = Uuid::new_v4();
    let guest = Uuid::new_v4();
    let [a, b, c] = std::array::from_fn(|_| Uuid::new_v4());
    let mut ledger = Ledger::default();
    let pin = |n| Preference {
        favourite: true,
        hidden: false,
        order: Some(n),
    };
    ledger.prefer(guest, c, pin(1));
    for id in [a, b, c, c] {
        ledger.prefer(owner, id, pin(1));
    }
    let ranks = |ledger: &Ledger| {
        [a, b, c]
            .map(|id| ledger.preferences[&owner].get(&id).and_then(|p| p.order))
    };
    assert_eq!(ranks(&ledger), [Some(3), Some(2), Some(1)]);
    ledger.prefer(
        owner,
        a,
        Preference {
            hidden: true,
            ..pin(2)
        },
    );
    assert_eq!(ranks(&ledger), [Some(2), Some(3), Some(1)]);
    ledger.prefer(owner, c, Preference::default());
    assert_eq!(ranks(&ledger), [Some(1), Some(2), None]);
    assert!(ledger.preferences[&owner][&a].hidden);
    assert_eq!(ledger.preferences[&guest][&c].order, Some(1));
    ledger.prefer(owner, c, pin(50));
    let saved: Ledger =
        serde_json::from_slice(&serde_json::to_vec(&ledger).unwrap()).unwrap();
    assert_eq!(ranks(&saved), [Some(1), Some(2), Some(3)]);
}
