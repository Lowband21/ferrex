//! User journeys across parent/sibling movement, restore and Specials policy.
use ferrex_presentation::navigation::*;
use ferrex_presentation::play_intent::*;
use ferrex_presentation::{Controller, Now};
use uuid::Uuid;
fn key(n: u128) -> MediaKey {
    MediaKey(Uuid::from_u128(n))
}
fn item(kind: ItemKind, n: u128) -> ItemKey {
    ItemKey {
        kind,
        media: key(n),
        series: None,
        library: None,
    }
}
fn now() -> Now {
    Now {
        mono_us: 0,
        unix_ms: 0,
    }
}
fn view(nav: &mut Navigation, event: NavEvent) -> NavView {
    nav.step(event, now()).view.unwrap()
}
fn back(nav: &mut Navigation) -> NavView {
    view(
        nav,
        NavEvent::Back {
            source: BackSource::Explicit,
            context: BackContext::default(),
            anchor: None,
            focus: None,
        },
    )
}
#[test]
fn parent_from_continue_watching_replaces_child_and_back_returns_home() {
    for form in [
        FormFactor::Desktop,
        FormFactor::DesktopTenFoot,
        FormFactor::Phone,
        FormFactor::Tv,
    ] {
        let mut nav = Navigation::new(form);
        let root = view(&mut nav, NavEvent::Bind { authority: None });
        let episode = view(
            &mut nav,
            NavEvent::Open {
                caller: root.caller,
                surface: Surface::Detail {
                    item: item(ItemKind::Episode, 3),
                },
                destination: None,
                anchor: None,
                focus: None,
            },
        );
        let selected = SeriesSelection {
            season: key(2),
            episode: Some(key(3)),
        };
        let parent = view(
            &mut nav,
            NavEvent::SeriesNavigate {
                caller: episode.caller,
                series: item(ItemKind::Series, 1),
                selection: selected,
                action: SeriesNavigation::Parent,
            },
        );
        assert_eq!(parent.depth, 2);
        assert_eq!(series_selection(&parent.top), Some(selected));
        assert_eq!(back(&mut nav).top.id, root.top.id);
        assert!(
            nav.step(
                NavEvent::SeriesNavigate {
                    caller: episode.caller,
                    series: item(ItemKind::Series, 1),
                    selection: selected,
                    action: SeriesNavigation::Parent
                },
                now()
            )
            .view
            .is_none(),
            "late child cannot reopen a parent"
        );
    }
}
#[test]
fn siblings_replace_and_back_keeps_the_last_episode_and_selected_season() {
    let mut nav = Navigation::new(FormFactor::Phone);
    let root = view(&mut nav, NavEvent::Bind { authority: None });
    let mut series = view(
        &mut nav,
        NavEvent::SeriesNavigate {
            caller: root.caller,
            series: item(ItemKind::Series, 1),
            selection: SeriesSelection {
                season: key(2),
                episode: Some(key(3)),
            },
            action: SeriesNavigation::Open,
        },
    );
    let mut ep = view(
        &mut nav,
        NavEvent::Open {
            caller: series.caller,
            surface: Surface::Detail {
                item: item(ItemKind::Episode, 3),
            },
            destination: None,
            anchor: None,
            focus: None,
        },
    );
    for n in [4, 5] {
        ep = view(
            &mut nav,
            NavEvent::SeriesNavigate {
                caller: ep.caller,
                series: item(ItemKind::Series, 1),
                selection: SeriesSelection {
                    season: key(2),
                    episode: Some(key(n)),
                },
                action: SeriesNavigation::Sibling,
            },
        );
        assert_eq!(ep.depth, 3);
    }
    series = back(&mut nav);
    assert_eq!(
        series_selection(&series.top),
        Some(SeriesSelection {
            season: key(2),
            episode: Some(key(5))
        })
    );
    let _ = nav.step(
        NavEvent::Observe {
            caller: series.caller,
            anchor: Some(ViewportAnchor {
                item: None,
                index: 4,
                offset: 10,
            }),
            focus: None,
        },
        now(),
    );
    let result = nav.step(
        NavEvent::Observe {
            caller: series.caller,
            anchor: None,
            focus: None,
        },
        now(),
    );
    if let Some(v) = result.view {
        assert_eq!(series_selection(&v.top).unwrap().episode, Some(key(5)));
    }
    assert_eq!(back(&mut nav).top.id, root.top.id);
}
#[test]
fn ordinary_order_and_server_candidate_both_exclude_specials() {
    let special = EpisodeRow {
        media: key(9),
        season_number: 0,
        episode_number: 1,
        watch: EpisodeWatch::InProgress,
    };
    let regular = EpisodeRow {
        media: key(1),
        season_number: 1,
        episode_number: 1,
        watch: EpisodeWatch::Unwatched,
    };
    assert_eq!(
        next_episode(&[special, regular], Some(key(9))),
        Some(key(1))
    );
    assert_eq!(
        EpisodeScan::new(Some(special))
            .fold(&[special, regular])
            .pick(),
        Some(key(1))
    );
    assert_eq!(next_episode(&[special], None), None);
    assert_eq!(series_episode_order_key(0, 1, true), None);
    assert_eq!(series_episode_order_key(1, 1, false), None);
    assert!(
        series_episode_order_key(1, 2, true)
            < series_episode_order_key(2, 1, true)
    );
}

#[test]
fn fetched_special_next_up_cannot_bypass_the_regular_fallback() {
    use ferrex_presentation::{AccountKey, Authority, ServerKey};
    let mut play = PlayIntent::new();
    let first = play.step(
        PlayIntentEvent::Activate {
            request: Activation {
                authority: Authority {
                    account: AccountKey("account".into()),
                    server: ServerKey("server".into()),
                    epoch: 1,
                    corpus_revision: 1,
                },
                target: PlayTarget::SeriesNext {
                    series: key(100),
                    fallback: Some(EpisodeChoice {
                        media: key(1),
                        progress: ProgressFact::Absent,
                    }),
                },
                start: StartRequest::Saved,
                readiness: Readiness {
                    network_actions: true,
                    network_message: None,
                    substrate: true,
                },
                policy: ResumePolicy::SERVER_DEFAULT,
            },
        },
        now(),
    );
    let PlayIntentEffect::ReadNextUp { op, .. } = first.effects[0] else {
        panic!("next-up read");
    };
    let result = play.step(
        PlayIntentEvent::Effect {
            op,
            result: EffectResult::NextUp {
                playable: Some(key(9)),
                season_number: 0,
                episode_number: 1,
            },
        },
        now(),
    );
    assert!(result.effects.iter().any(|effect| matches!(effect, PlayIntentEffect::Launch { decision, .. } if decision.media == key(1))));
}

#[test]
fn unresolved_server_uuid_falls_back_and_known_regular_outside_rows_wins() {
    let regular = EpisodeRow {
        media: key(1),
        season_number: 1,
        episode_number: 1,
        watch: EpisodeWatch::Unwatched,
    };
    let known_server = EpisodeRow {
        media: key(20),
        season_number: 2,
        episode_number: 3,
        watch: EpisodeWatch::InProgress,
    };
    assert_eq!(next_episode(&[regular], Some(key(9))), Some(key(1)));
    assert_eq!(next_episode(&[], Some(key(9))), None);
    assert_eq!(
        next_episode_with_candidate(&[regular], Some(known_server)),
        Some(key(20))
    );
    assert_eq!(
        EpisodeScan::new(Some(known_server)).fold(&[regular]).pick(),
        Some(key(20))
    );
}

#[test]
fn playback_return_retains_collection_and_search_callers() {
    use ferrex_presentation::collection_save::CollectionKey;
    for surface in [
        Surface::CollectionMembers {
            collection: CollectionKey(Uuid::from_u128(200)),
        },
        Surface::Search,
    ] {
        let mut nav = Navigation::new(FormFactor::Desktop);
        let home = view(&mut nav, NavEvent::Bind { authority: None });
        let caller = view(
            &mut nav,
            NavEvent::Open {
                caller: home.caller,
                surface,
                destination: None,
                anchor: None,
                focus: None,
            },
        );
        let playing = view(
            &mut nav,
            NavEvent::PlayStarted {
                caller: caller.caller,
                anchor: None,
                focus: None,
            },
        );
        let op = playing.playback.unwrap();
        let returned = nav.step(
            NavEvent::SeriesNavigate {
                caller: caller.caller,
                series: item(ItemKind::Series, 1),
                selection: SeriesSelection {
                    season: key(2),
                    episode: Some(key(5)),
                },
                action: SeriesNavigation::Parent,
            },
            now(),
        );
        let top = returned.view.unwrap();
        assert_eq!(top.depth, 3);
        assert_eq!(top.below.unwrap().id, caller.top.id);
        assert_eq!(returned.effects.iter().filter(|effect| matches!(effect, NavEffect::StopPlayback { op: stopped } if *stopped == op)).count(), 1);
        assert!(
            nav.step(NavEvent::PlaybackEnded { op }, now())
                .view
                .is_none()
        );
        assert_eq!(back(&mut nav).top.id, caller.top.id);
    }
}

#[test]
fn selected_season_and_episode_survive_persist_and_restore_reads() {
    use ferrex_presentation::{AccountKey, Authority, ServerKey};
    let authority = Authority {
        account: AccountKey("account".into()),
        server: ServerKey("server".into()),
        epoch: 1,
        corpus_revision: 1,
    };
    let mut nav = Navigation::new(FormFactor::Phone);
    let root = view(
        &mut nav,
        NavEvent::Bind {
            authority: Some(authority.clone()),
        },
    );
    nav.step(
        NavEvent::Restored {
            slot: PERSIST_SLOT.into(),
            bytes: Vec::new(),
        },
        now(),
    );
    let selection = SeriesSelection {
        season: key(2),
        episode: Some(key(5)),
    };
    let selected = nav.step(
        NavEvent::SeriesNavigate {
            caller: root.caller,
            series: item(ItemKind::Series, 1),
            selection,
            action: SeriesNavigation::Open,
        },
        now(),
    );
    let bytes = selected
        .effects
        .into_iter()
        .find_map(|effect| match effect {
            NavEffect::Persist { bytes, .. } => Some(bytes),
            _ => None,
        })
        .unwrap();
    let mut restored = Navigation::new(FormFactor::Phone);
    restored.step(
        NavEvent::Bind {
            authority: Some(authority),
        },
        now(),
    );
    let read = restored.step(
        NavEvent::Restored {
            slot: PERSIST_SLOT.into(),
            bytes,
        },
        now(),
    );
    let op = read
        .effects
        .iter()
        .find_map(|effect| match effect {
            NavEffect::ResolveRestore { op, .. } => Some(*op),
            _ => None,
        })
        .unwrap();
    let result = restored.step(
        NavEvent::Effect {
            op,
            result: NavResult::Resolved {
                missing_items: Vec::new(),
                missing_collections: Vec::new(),
            },
        },
        now(),
    );
    assert_eq!(series_selection(&result.view.unwrap().top), Some(selection));
}

#[test]
fn repeated_missing_series_siblings_stay_bounded_and_preserve_root_and_newest()
{
    let mut nav = Navigation::new(FormFactor::Desktop);
    let root = view(&mut nav, NavEvent::Bind { authority: None });
    let mut current = root.clone();
    for n in 1..MAX_FRAMES {
        current = view(
            &mut nav,
            NavEvent::Open {
                caller: current.caller,
                surface: Surface::Detail {
                    item: item(ItemKind::Movie, n as u128),
                },
                destination: None,
                anchor: None,
                focus: None,
            },
        );
    }
    assert_eq!(current.depth as usize, MAX_FRAMES);
    for n in 0..4 {
        if n > 0 {
            current = view(
                &mut nav,
                NavEvent::Open {
                    caller: current.caller,
                    surface: Surface::Detail {
                        item: item(ItemKind::Movie, 4000 + n),
                    },
                    destination: None,
                    anchor: None,
                    focus: None,
                },
            );
        }
        current = view(
            &mut nav,
            NavEvent::SeriesNavigate {
                caller: current.caller,
                series: item(ItemKind::Series, 1000 + n),
                selection: SeriesSelection {
                    season: key(2000 + n),
                    episode: Some(key(3000 + n)),
                },
                action: SeriesNavigation::Sibling,
            },
        );
        assert_eq!(current.depth as usize, MAX_FRAMES);
        assert!(
            matches!(current.top.surface, Surface::Detail { item } if item.media == key(3000 + n))
        );
        assert!(
            matches!(current.below.as_ref().unwrap().surface, Surface::Detail { item } if item.kind == ItemKind::Series && item.media == key(1000 + n))
        );
    }
    while current.depth > 1 {
        current = back(&mut nav);
    }
    assert_eq!(current.top.id, root.top.id);
}
