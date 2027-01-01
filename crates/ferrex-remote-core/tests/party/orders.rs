use super::*;
use ferrex_remote_core::party_client::*;

fn share() -> PartyRequest {
    PartyRequest::ShareOrder {
        add: None,
        prior_credit: None,
        order: uuid(51),
        revision: 1,
        play: uuid(52),
        position_us: 24_000,
        playing: true,
    }
}

fn answer(
    hub: &mut HubCore,
    check: PartyCheck,
    at: u64,
    excluded: Vec<uuid::Uuid>,
) -> Vec<Effect> {
    answer_for(hub, check, at, excluded, 1)
}

fn answer_for(
    hub: &mut HubCore,
    check: PartyCheck,
    at: u64,
    excluded: Vec<uuid::Uuid>,
    screen: u128,
) -> Vec<Effect> {
    let mut response = grant(screen).unwrap();
    response.room = uuid(9 + screen);
    if screen == 2 {
        response.code = Text::new("ABCD24").unwrap();
    }
    let PartyLookup::Order(action) = check.lookup.as_ref() else {
        panic!()
    };
    use ferrex_remote_core::hub::{ProgrammeBinding, ProgrammeKey};
    let programmed = matches!(action, OrderCheck::Programme { .. });
    let plan = match action {
        OrderCheck::Start { .. }
        | OrderCheck::List { .. }
        | OrderCheck::Programme { .. } => Some(OrderPlan {
            programme: programmed.then(|| {
                ProgrammeBinding::new(
                    device(screen).account_id,
                    uuid(1001),
                    uuid(1002),
                    vec![uuid(1010), uuid(1011), uuid(1012)],
                )
                .unwrap()
            }),
            prior_session: None,
            source: OrderSource {
                programme: programmed.then_some(ProgrammeKey {
                    room: response.room,
                    channel: uuid(1001),
                    session: uuid(1002),
                }),
                listed: matches!(action, OrderCheck::List { .. })
                    .then_some((uuid(100), false)),
                owner: device(screen).account_id,
                collection: (!programmed).then_some(uuid(80)),
                revision: (!programmed).then_some(9),
                station: None,
                record_history: false,
            },
            index: 0,
            items: (500..503)
                .map(|i| OrderItem {
                    library: uuid(71),
                    item: uuid(i),
                    version: None,
                    episode: Some(true),
                    position_us: 0,
                })
                .collect(),
            wrap: false,
            repeat_one: false,
        }),
        OrderCheck::Advance { entry, .. } => {
            let media = response.media.as_mut().unwrap();
            media.item = entry.item;
            media.file = uuid(800);
            media.title = Text::new("Restricted title").unwrap();
            None
        }
        _ => panic!(),
    };
    response.live = Some(ChannelGrant::Order(Box::new(OrderGrant {
        plan,
        music: None,
        excluded,
    })));
    hub.step(
        Event::PartyAccess {
            link: link(screen),
            check,
            grant: Some(response),
        },
        now(at),
    )
}

fn group() -> (HubCore, PartySnapshot) {
    let mut hub = HubCore::new(uuid(999));
    for n in 1..=4 {
        let mut hello = hello(idle());
        hello.party_version = Some(if n == 4 {
            LISTENING_VERSION
        } else {
            ORDER_VERSION
        });
        hub.step(
            Event::Connect {
                link: link(n),
                key: device(n),
                hello,
            },
            now(0),
        );
    }
    let check = pending(&send(&mut hub, 1, 40, share(), 1));
    let joined = answer(&mut hub, check, 2, vec![]);
    let host = snapshot(&joined, 1);
    assert!(host.host());
    assert_eq!(host.timeline.position_us, 24_000);
    assert!(!hub.channel_screen(device(1)).unwrap().record_history);
    assert_eq!(host.timeline.rate_ppm, 0);
    let ready = PartyRequest::Report {
        room: host.room,
        revision: host.revision,
        health: PartyHealth::Ready,
    };
    send(&mut hub, 1, 41, ready, 3);
    let guests = admit(&mut hub, 3, 4, join());
    let host = snapshot(&guests, 1);
    assert_ne!(host.timeline.rate_ppm, 0);
    (hub, host)
}

#[test]
fn temporary_orders_never_restore_as_ordinary_parties() {
    let (mut hub, _) = group();
    assert!(hub.changed_parties(now(5)).is_empty());
    assert!(hub.all_parties(now(6)).is_empty());
}

fn blocked(hub: &mut HubCore, host: &PartySnapshot) -> PartySnapshot {
    let next = host.order_step(OrderAction::Next).unwrap();
    let check = pending(&send(hub, 1, 42, next, 5));
    let reply = answer(hub, check, 6, vec![device(3).account_id]);
    let paused = snapshot(&reply, 1);
    assert_eq!(paused.timeline.rate_ppm, 0);
    assert_eq!(paused.target(), host.target());
    assert!(paused.programme.as_ref().unwrap().blocked);
    let guest = snapshot(&reply, 3);
    assert!(
        !serde_json::to_string(&guest)
            .unwrap()
            .contains("Restricted title")
    );
    assert!(guest.order_step(OrderAction::Continue).is_none());
    assert!(paused.order_step(OrderAction::Continue).is_some());
    paused
}

#[test]
fn ineligible_guest_sits_out_without_metadata_and_rejoins_on_next_decision() {
    let (mut hub, host) = group();
    let paused = blocked(&mut hub, &host);
    let resume = paused.order_step(OrderAction::Continue).unwrap();
    refused(
        &send(&mut hub, 3, 43, resume.clone(), 7),
        PartyProblem::Changed,
    );
    let check = pending(&send(&mut hub, 1, 44, resume, 8));
    let reply = answer(&mut hub, check, 9, vec![device(3).account_id]);
    let guest = snapshot(&reply, 3);
    assert!(guest.order().unwrap().waiting_for_access);
    assert!(
        guest.media.is_none()
            && guest.occurrence().is_none()
            && guest.listening().is_none()
    );
    assert_eq!(guest.timeline.position_us, 0);
    assert!(!hub.party_memberships().any(|(k, ..)| k == device(3)));
    assert!(hub.channel_screen(device(3)).is_none());
    assert!(hub.order_admission(device(3)).is_none());
    let (hosting, check) = hub.order_admission(device(1)).unwrap();
    assert!(hosting);
    assert!(matches!(&*check.lookup,
        PartyLookup::Order(OrderCheck::Current{preview:None,queued,occurrence,..})
            if queued.is_empty() && *occurrence == check.id));
    let host = snapshot(&reply, 1);
    assert_eq!(host.target().unwrap().item, uuid(501));
    let next = host.order_step(OrderAction::Next).unwrap();
    let check = pending(&send(&mut hub, 1, 45, next, 10));
    let reply = answer(&mut hub, check, 11, vec![]);
    assert_eq!(snapshot(&reply, 3).target().unwrap().item, uuid(502));
    assert_eq!(hub.party_memberships().count(), 2);
}

#[test]
fn skipping_advances_once_and_a_stale_decision_cannot_take_over() {
    let (mut hub, host) = group();
    let paused = blocked(&mut hub, &host);
    let skip = paused.order_step(OrderAction::Skip).unwrap();
    let check = pending(&send(&mut hub, 1, 43, skip.clone(), 7));
    let reply = answer(&mut hub, check, 8, vec![]);
    assert_eq!(snapshot(&reply, 3).target().unwrap().item, uuid(502));
    refused(&send(&mut hub, 1, 44, skip, 9), PartyProblem::Changed);
}

#[test]
fn older_peer_cannot_request_or_receive_a_mixed_programme() {
    let (mut hub, _) = group();
    refused(&send(&mut hub, 4, 50, join(), 5), PartyProblem::Unavailable);
    let mut client = PartyClient::new(uuid(17));
    client.step(
        PartyInput::Welcome {
            boot: uuid(999),
            version: Some(LISTENING_VERSION),
        },
        1,
    );
    let step = client.step(PartyInput::Request { request: share() }, 2);
    assert!(step.outgoing.is_empty());
    assert_eq!(step.view.problem, Some(PartyProblem::Unavailable));
}

#[test]
fn insertion_is_one_shot_and_cannot_change_the_source_order() {
    let (mut hub, host) = group();
    let insert = PartyRequest::OrderInsert {
        room: host.room,
        occurrence: host.occurrence().unwrap(),
        revision: host.revision,
        library: uuid(63),
        item: uuid(99),
        version: None,
        episode: Some(true),
    };
    refused(
        &send(&mut hub, 3, 42, insert.clone(), 5),
        PartyProblem::Changed,
    );
    let check = pending(&send(&mut hub, 1, 43, insert, 6));
    let accepted = answer(&mut hub, check, 7, vec![]);
    assert_eq!(snapshot(&accepted, 1).programme.unwrap().queue.len(), 1);
    let next = host.order_step(OrderAction::Next).unwrap();
    let check = pending(&send(&mut hub, 1, 44, next, 8));
    let reply = answer(&mut hub, check, 9, vec![]);
    let inserted = snapshot(&reply, 1);
    assert_eq!(inserted.target().unwrap().item, uuid(99));
    assert!(inserted.programme.as_ref().unwrap().queue.is_empty());
    let next = inserted.order_step(OrderAction::Next).unwrap();
    let check = pending(&send(&mut hub, 1, 45, next, 10));
    let reply = answer(&mut hub, check, 11, vec![]);
    assert_eq!(snapshot(&reply, 1).target().unwrap().item, uuid(501));
}

#[test]
fn partial_access_warning_has_no_programme_and_acknowledgement_rechecks_the_cut()
 {
    let (mut hub, _) = group();
    send(&mut hub, 3, 70, PartyRequest::Leave { room: uuid(10) }, 6);
    let check = pending(&send(&mut hub, 3, 71, join(), 7));
    assert!(matches!(
        check.lookup.as_ref(),
        PartyLookup::Order(OrderCheck::Current {
            preview: Some(_),
            ..
        })
    ));
    let mut warning = grant(3).unwrap();
    warning.live = Some(ChannelGrant::PartialAccess);
    warning.media = None;
    let declined = hub.step(
        Event::PartyAccess {
            link: link(3),
            check,
            grant: Some(warning),
        },
        now(8),
    );
    refused(&declined, PartyProblem::CannotShare);
    assert_eq!(hub.party_memberships().count(), 1);
    let confirm = PartyRequest::JoinOrder {
        code: Text::new("ABCD23").unwrap(),
    };
    let check = pending(&send(&mut hub, 3, 72, confirm, 9));
    assert!(matches!(
        check.lookup.as_ref(),
        PartyLookup::Order(OrderCheck::Current { preview: None, .. })
    ));
    let refused_access = hub.step(
        Event::PartyAccess {
            link: link(3),
            check,
            grant: None,
        },
        now(10),
    );
    refused(&refused_access, PartyProblem::Unavailable);
    assert_eq!(hub.party_memberships().count(), 1);
}

#[test]
fn late_admission_does_not_reveal_an_unchecked_addition() {
    let (mut hub, host) = group();
    let insert = PartyRequest::OrderInsert {
        room: host.room,
        occurrence: host.occurrence().unwrap(),
        revision: host.revision,
        library: uuid(63),
        item: uuid(99),
        version: None,
        episode: Some(true),
    };
    let check = pending(&send(&mut hub, 1, 43, insert, 6));
    let accepted = answer(&mut hub, check, 7, vec![]);
    let addition = snapshot(&accepted, 1).programme.unwrap().queue[0].id;
    let joined = admit(&mut hub, 2, 8, join());
    let seat = snapshot(&joined, 2);
    assert!(seat.programme.as_ref().unwrap().queue.is_empty());
    let wire = serde_json::to_string(&seat).unwrap();
    assert!(!wire.contains("Restricted title"));
    assert!(!wire.contains(&addition.to_string()));
}

#[test]
fn host_cannot_transfer_to_a_loading_screen() {
    let (mut hub, host) = group();
    let transfer = PartyRequest::Transfer {
        room: host.room,
        revision: host.revision,
        member: uuid(303),
    };
    refused(
        &send(&mut hub, 1, 43, transfer.clone(), 5),
        PartyProblem::Changed,
    );
    send(
        &mut hub,
        3,
        44,
        PartyRequest::Report {
            room: host.room,
            revision: host.revision,
            health: PartyHealth::Ready,
        },
        6,
    );
    let moved = send(&mut hub, 1, 45, transfer, 7);
    assert!(snapshot(&moved, 3).host());
    assert!(!snapshot(&moved, 1).host());
}

#[test]
fn music_replacement_checks_access_again_after_the_partial_warning() {
    let (mut hub, _) = group();
    let mut state = idle();
    let mut music = session(775, Rendering::Paused);
    music.control_only = true;
    music.item.kind = Kind::Audio;
    state.session = Some(music);
    let mut hello = hello(state);
    hello.party_version = Some(ORDER_VERSION);
    hub.step(
        Event::Connect {
            link: link(5),
            key: device(5),
            hello,
        },
        now(5),
    );
    let check = pending(&send(&mut hub, 5, 90, join(), 6));
    let mut warning = grant(5).unwrap();
    warning.media = None;
    warning.live = Some(ChannelGrant::PartialAccess);
    let reply = hub.step(
        Event::PartyAccess {
            link: link(5),
            check,
            grant: Some(warning),
        },
        now(7),
    );
    refused(&reply, PartyProblem::CannotShare);
    let request = PartyRequest::JoinOrder {
        code: Text::new("ABCD23").unwrap(),
    };
    let check = pending(&send(&mut hub, 5, 91, request, 8));
    let denied = hub.step(
        Event::PartyAccess {
            link: link(5),
            check,
            grant: None,
        },
        now(9),
    );
    refused(&denied, PartyProblem::Unavailable);
    assert!(hub.order_admission(device(5)).is_none());
    assert!(hub.order_admission(device(1)).unwrap().0);
}

#[test]
fn reconnect_during_a_revoked_middle_item_keeps_the_screen_redacted() {
    let (mut hub, host) = group();
    let paused = blocked(&mut hub, &host);
    hub.step(Event::Lost { link: link(3) }, now(7));
    let check = pending(&send(
        &mut hub,
        1,
        94,
        paused.order_step(OrderAction::Continue).unwrap(),
        8,
    ));
    let advanced = answer(&mut hub, check, 9, vec![device(3).account_id]);
    let mut hello = hello(idle());
    hello.party_version = Some(ORDER_VERSION);
    hub.step(
        Event::Connect {
            link: link(13),
            key: device(3),
            hello,
        },
        now(10),
    );
    let resume = PartyRequest::Resume { room: host.room };
    let check = pending(&send(&mut hub, 13, 95, resume, 11));
    assert!(matches!(
        &*check.lookup,
        PartyLookup::Order(OrderCheck::Current { waiting: true, .. })
    ));
    let mut access = grant(3).unwrap();
    access.media = None;
    let joined = hub.step(
        Event::PartyAccess {
            link: link(13),
            check,
            grant: Some(access),
        },
        now(12),
    );
    let seat = snapshot(&joined, 13);
    assert!(seat.order().unwrap().waiting_for_access);
    assert!(
        seat.media.is_none()
            && seat.occurrence().is_none()
            && seat.listening().is_none()
    );
    assert!(hub.order_admission(device(3)).is_none());
    let next = snapshot(&advanced, 1)
        .order_step(OrderAction::Next)
        .unwrap();
    let check = pending(&send(&mut hub, 1, 96, next, 13));
    let eligible = answer(&mut hub, check, 14, vec![]);
    assert_eq!(snapshot(&eligible, 13).target().unwrap().item, uuid(502));
}

#[test]
fn listing_is_separate_from_private_orders_and_offers_are_link_and_play_bound()
{
    let mut hub = HubCore::new(uuid(999));
    for n in 1..=5 {
        let mut hello = hello(idle());
        hello.party_version = Some(if n == 5 {
            ORDER_VERSION
        } else {
            LISTED_VERSION
        });
        hub.step(
            Event::Connect {
                link: link(n),
                key: device(n),
                hello,
            },
            now(0),
        );
    }
    let collection = uuid(80);
    let list = PartyRequest::ListCollection {
        collection,
        revision: 9,
    };
    let find = PartyRequest::FindCollection {
        collection,
        revision: 9,
    };
    let check = pending(&send(&mut hub, 1, 210, share(), 1));
    answer(&mut hub, check, 2, vec![]);
    let ready = PartyRequest::Report {
        room: uuid(10),
        revision: 1,
        health: PartyHealth::Ready,
    };
    send(&mut hub, 1, 211, ready, 3);
    refused(
        &send(&mut hub, 3, 212, find.clone(), 4),
        PartyProblem::Unavailable,
    );
    send(&mut hub, 1, 213, PartyRequest::End { room: uuid(10) }, 5);
    let check = pending(&send(&mut hub, 1, 214, list, 6));
    let start = answer(&mut hub, check, 7, vec![]);
    let host = snapshot(&start, 1);
    assert!(hub.all_parties(now(7)).is_empty());
    assert!(hub.changed_parties(now(7)).iter().all(|(_, p)| p.is_none()));
    assert!(host.listed() && host.host() && host.code.is_none());
    refused(
        &send(&mut hub, 3, 215, find.clone(), 8),
        PartyProblem::Unavailable,
    );
    let health = |revision, health| PartyRequest::Report {
        room: host.room,
        revision,
        health,
    };
    // The initial alignment starts the clock and may change the
    // transport revision. A real screen reports against the new snapshot.
    let aligning = snapshot(
        &send(
            &mut hub,
            1,
            1214,
            health(host.revision, PartyHealth::Aligning),
            8,
        ),
        1,
    );
    refused(
        &send(&mut hub, 3, 1215, find.clone(), 8),
        PartyProblem::Unavailable,
    );
    let host = snapshot(
        &send(
            &mut hub,
            1,
            216,
            health(aligning.revision, PartyHealth::Ready),
            9,
        ),
        1,
    );
    refused(
        &send(&mut hub, 5, 217, find.clone(), 10),
        PartyProblem::Unavailable,
    );
    refused(
        &send(&mut hub, 3, 218, join(), 11),
        PartyProblem::Unavailable,
    );
    let add = PartyRequest::OrderInsert {
        room: host.room,
        occurrence: host.occurrence().unwrap(),
        revision: host.revision,
        library: uuid(71),
        item: uuid(600),
        version: None,
        episode: None,
    };
    refused(&send(&mut hub, 1, 219, add, 12), PartyProblem::Changed);
    let probe = |hub: &mut HubCore, id, at| {
        let check = pending(&send(hub, 3, id, find.clone(), at));
        let mut access = grant(3).unwrap();
        access.member = uuid(id + 900);
        access.live = Some(ChannelGrant::PartialAccess);
        access.media = None;
        let answer = hub.step(
            Event::PartyAccess {
                link: link(3),
                check,
                grant: Some(access),
            },
            now(at + 1),
        );
        assert!(!format!("{answer:?}").contains("The Relay"));
        answer
            .into_iter()
            .find_map(|e| match e {
                Effect::Send {
                    frame:
                        ServerFrame::Party(PartyEvent::CollectionOffer {
                            groups,
                            ..
                        }),
                    ..
                } => {
                    assert_eq!(groups.len(), 1);
                    assert!(groups[0].partial);
                    assert_eq!(groups[0].listening, 1);
                    Some(PartyRequest::JoinCollection {
                        ticket: groups[0].ticket,
                    })
                }
                _ => None,
            })
            .unwrap()
    };
    // A reader can click the visible Join button even if the host's
    // output enters a correction between the passive and explicit reads.
    send(
        &mut hub,
        1,
        1219,
        health(host.revision, PartyHealth::Aligning),
        13,
    );
    let offer = probe(&mut hub, 220, 14);
    assert!(hub.order_admission(device(3)).is_none());
    refused(
        &send(&mut hub, 4, 221, offer.clone(), 16),
        PartyProblem::Unavailable,
    );
    let check = pending(&send(&mut hub, 3, 222, offer.clone(), 17));
    let rejected = hub.step(
        Event::PartyAccess {
            link: link(3),
            check,
            grant: None,
        },
        now(18),
    );
    refused(&rejected, PartyProblem::Unavailable);
    refused(
        &send(&mut hub, 3, 223, offer, 19),
        PartyProblem::Unavailable,
    );
    send(
        &mut hub,
        1,
        1223,
        health(host.revision, PartyHealth::Buffering),
        19,
    );
    let fresh = probe(&mut hub, 224, 20);
    let guest = snapshot(&admit(&mut hub, 3, 22, fresh), 3);
    assert!(guest.listed() && !guest.host() && guest.code.is_none());
    send(
        &mut hub,
        3,
        225,
        PartyRequest::Leave { room: host.room },
        23,
    );
    send(
        &mut hub,
        1,
        1225,
        health(host.revision, PartyHealth::Ready),
        23,
    );
    let stale = probe(&mut hub, 226, 24);
    let next = host.order_step(OrderAction::Next).unwrap();
    let check = pending(&send(&mut hub, 1, 227, next, 26));
    answer(&mut hub, check, 27, vec![]);
    refused(
        &send(&mut hub, 3, 228, stale, 28),
        PartyProblem::Unavailable,
    );
}

fn two_listings() -> HubCore {
    let mut hub = HubCore::new(uuid(999));
    for n in 1..=4 {
        let mut hello = hello(idle());
        hello.state.name = Text::new("Private bedroom").unwrap();
        hello.party_version = Some(LISTED_VERSION);
        let mut key = device(n);
        if n == 4 {
            key.account_id = device(1).account_id;
        }
        hub.step(
            Event::Connect {
                link: link(n),
                key,
                hello,
            },
            now(0),
        );
    }
    for n in 1..=2 {
        let check = pending(&send(
            &mut hub,
            n,
            210 + n,
            PartyRequest::ListCollection {
                collection: uuid(80),
                revision: 9,
            },
            1,
        ));
        let room = snapshot(&answer_for(&mut hub, check, 2, vec![], n), n);
        send(
            &mut hub,
            n,
            220 + n,
            PartyRequest::Report {
                room: room.room,
                revision: room.revision,
                health: PartyHealth::Ready,
            },
            3,
        );
    }
    hub
}

#[test]
fn collection_chooser_distinguishes_same_host_without_disclosing_screens() {
    let mut hub = two_listings();
    hub.step(
        Event::Rename {
            key: device(1),
            name: Text::new("Study").unwrap(),
        },
        now(4),
    );
    let mut offers = |n, at: u64| {
        let mut effects = send(
            &mut hub,
            n,
            at as u128 + 300,
            PartyRequest::FindCollection {
                collection: uuid(80),
                revision: 10,
            },
            at,
        );
        for i in 1..=2 {
            let check = pending(&effects);
            let mut access = grant(n).unwrap();
            access.member = uuid(2000 + u128::from(at + i));
            access.live = Some(ChannelGrant::PartialAccess);
            access.media = None;
            effects = hub.step(
                Event::PartyAccess {
                    link: link(n),
                    check,
                    grant: Some(access),
                },
                now(at + i),
            );
        }
        effects
            .into_iter()
            .find_map(|e| match e {
                Effect::Send {
                    frame:
                        ServerFrame::Party(PartyEvent::CollectionOffer {
                            groups,
                            ..
                        }),
                    ..
                } => Some(groups),
                _ => None,
            })
            .unwrap()
    };
    let other = offers(3, 5);
    let own = offers(4, 10);
    assert_eq!(other.len(), 2);
    assert_eq!(other[0].host, other[1].host);
    assert_eq!(other[0].listening, other[1].listening);
    assert_ne!(other[0].ordinal, other[1].ordinal);
    assert!(other.iter().all(|g| g.screen.is_none()));
    let wire = serde_json::to_string(&other).unwrap();
    assert!(!wire.contains("Study") && !wire.contains("bedroom"));
    assert_eq!(own[0].screen.as_ref().unwrap().as_str(), "Study");
    assert_eq!(own[1].screen.as_ref().unwrap().as_str(), "Private bedroom");
    for (a, b) in other.iter().zip(&own) {
        assert_eq!(a.ordinal, b.ordinal);
        assert_ne!(a.ticket, b.ticket);
    }
}

#[test]
fn first_ineligible_group_does_not_hide_a_second_eligible_group() {
    let mut hub = two_listings();
    let check = pending(&send(
        &mut hub,
        3,
        230,
        PartyRequest::FindCollection {
            collection: uuid(80),
            revision: 9,
        },
        4,
    ));
    let next = hub.step(
        Event::PartyAccess {
            link: link(3),
            check,
            grant: None,
        },
        now(5),
    );
    assert!(
        matches!(*pending(&next).lookup,PartyLookup::Order(OrderCheck::Current{occurrence,..}) if occurrence==uuid(11))
    );
    assert!(!next.iter().any(|e| matches!(
        e,
        Effect::Send {
            frame: ServerFrame::Party(_),
            ..
        }
    )));
}

#[test]
fn private_programme_resumes_on_the_scheduled_repeat_after_an_insert() {
    let mut hub = HubCore::new(uuid(9900));
    let open = || PartyRequest::ShareProgramme {
        add: None,
        channel: uuid(1001),
        directive: uuid(1003),
        prior_credit: None,
        position_us: 24_000,
        playing: true,
    };
    for n in 1..=2 {
        let mut hello = hello(idle());
        hello.party_version = Some(if n == 1 {
            SCHEDULED_ROOM_VERSION
        } else {
            LISTED_VERSION
        });
        hub.step(
            Event::Connect {
                link: link(n),
                key: device(n),
                hello,
            },
            now(0),
        );
    }
    assert!(
        !send(&mut hub, 2, 30, open(), 1)
            .iter()
            .any(|e| matches!(e, Effect::CheckParty { .. }))
    );
    let lock = pending(&send(&mut hub, 1, 31, open(), 2));
    let joined = answer(&mut hub, lock, 3, vec![]);
    let host = snapshot(&joined, 1);
    let room = host.room;
    assert!(host.host() && host.code.is_none());
    let (initial, _) = hub.opening_programme(room, now(3)).unwrap();
    assert_eq!(initial.entry, Some(uuid(1010)));
    assert!(initial.position_ms.is_none());
    assert!(!host.order().unwrap().previous);
    let ready = PartyRequest::Report {
        room,
        revision: host.revision,
        health: PartyHealth::Ready,
    };
    let fresh = send(&mut hub, 1, 32, ready, 4);
    let host = snapshot(&fresh, 1);
    let insert = PartyRequest::OrderInsert {
        room,
        occurrence: host.occurrence().unwrap(),
        revision: host.revision,
        library: uuid(71),
        item: uuid(501),
        version: None,
        episode: Some(true),
    };
    let check = pending(&send(&mut hub, 1, 33, insert, 5));
    let accepted = answer(&mut hub, check, 6, vec![]);
    let advance = |hub: &mut HubCore, response: &[Effect], id, at| {
        let step = snapshot(response, 1).order_step(OrderAction::Next).unwrap();
        let check = pending(&send(hub, 1, id, step, at));
        answer(hub, check, at + 1, vec![])
    };
    let middle = advance(&mut hub, &accepted, 34, 7);
    let once = snapshot(&middle, 1);
    assert_eq!(once.target().unwrap().item, uuid(501));
    let readied = send(
        &mut hub,
        1,
        35,
        PartyRequest::Report {
            room,
            revision: once.revision,
            health: PartyHealth::Ready,
        },
        9,
    );
    let mark = hub.programme_mark(room, now(10)).unwrap();
    assert_eq!(mark.entry, Some(uuid(1011)));
    assert_eq!(mark.position_ms, None);
    let saved = hub
        .changed_parties(now(11))
        .into_iter()
        .find(|v| v.0 == room)
        .unwrap()
        .1
        .unwrap();
    let mut restarted = HubCore::new(uuid(9901));
    let bytes = serde_json::to_vec(&saved).unwrap();
    assert!(!String::from_utf8_lossy(&bytes).contains("ready_host"));
    let restored = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(saved, restored, "restart must discard the transient link");
    let saved = restored;
    restarted.restore_parties(vec![saved], now(12));
    let back = restarted.programme_mark(room, now(13)).unwrap();
    assert_eq!((back.entry, back.position_ms), (mark.entry, None));
    let scheduled = advance(&mut hub, &readied, 36, 14);
    let second = snapshot(&scheduled, 1);
    assert_eq!(second.target(), once.target());
    assert_ne!(second.occurrence(), once.occurrence());
    assert_eq!(
        hub.programme_mark(room, now(15)).unwrap().entry,
        Some(uuid(1011))
    );
    let last = advance(&mut hub, &scheduled, 37, 16);
    let latest = snapshot(&last, 1);
    assert_eq!(latest.target().unwrap().item, uuid(502));
    send(
        &mut hub,
        1,
        38,
        PartyRequest::Stop {
            room,
            revision: latest.revision,
        },
        18,
    );
    let ended = hub.programme_mark(room, now(19)).unwrap();
    assert_eq!(ended.entry, Some(uuid(1012)));
    assert!(hub.programme_mark(room, now(20)).is_none());
}
