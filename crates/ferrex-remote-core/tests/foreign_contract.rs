#![cfg(feature = "uniffi")]
use ferrex_remote_core::{client::RemoteContext, foreign::*, wire::*};
use serde_json::Value;
use uuid::Uuid;

#[test]
fn native_wire_decoder_uses_existing_cross_language_contracts() {
    for corpus in [
        include_str!("../../../fixtures/remote/client-v1.json"),
        include_str!("../../../fixtures/remote/receipts-v1.json"),
    ] {
        for value in serde_json::from_str::<Vec<Value>>(corpus).unwrap() {
            let frame =
                decode_remote_client(serde_json::to_vec(&value).unwrap())
                    .unwrap();
            assert_eq!(
                serde_json::from_slice::<Value>(
                    &encode_remote_client(frame).unwrap()
                )
                .unwrap(),
                value
            );
        }
    }
    for value in serde_json::from_str::<Vec<Value>>(include_str!(
        "../../../fixtures/remote/server-v1.json"
    ))
    .unwrap()
    {
        let decoded =
            decode_remote_server(serde_json::to_vec(&value).unwrap()).unwrap();
        assert_eq!(serde_json::to_value(decoded).unwrap(), value);
    }
    for value in serde_json::from_str::<Vec<Value>>(include_str!(
        "../../../fixtures/remote/unknown-fields.json"
    ))
    .unwrap()
    {
        assert!(
            decode_remote_client(serde_json::to_vec(&value).unwrap()).is_ok()
        );
    }
    for value in serde_json::from_str::<Vec<Value>>(include_str!(
        "../../../fixtures/remote/invalid-variants.json"
    ))
    .unwrap()
    {
        assert_eq!(
            decode_remote_client(serde_json::to_vec(&value).unwrap()),
            Err(RemoteContractError::InvalidFrame)
        );
    }
    assert_eq!(
        decode_remote_client(br#"{"Ping":{"c0":3}}"#.to_vec()).unwrap(),
        ClientFrame::Ping {
            c0: 3,
            rtt_us: None
        }
    );
    assert_eq!(
        decode_remote_server(br#"{"NewFrame":{}}"#.to_vec()),
        Err(RemoteContractError::InvalidFrame)
    );
}

#[test]
fn native_wait_retains_original_identity_deadline_and_consumes_once() {
    let controller = DeviceKey {
        account_id: Uuid::from_u128(1),
        client_device_id: Uuid::from_u128(2),
    };
    let context = RemoteContext {
        server: "stable-server".into(),
        account: controller.account_id,
        epoch: 4,
        connection: 7,
    };
    let key = IntentKey {
        controller,
        id: Uuid::from_u128(3),
    };
    let intent = Intent::Volume {
        to: controller,
        ppm: 100_000,
    };
    let wait = IntentWaitHandle::new(context.clone(), key, intent, 0);
    let original = wait.frame(context.clone()).unwrap();
    let device = DeviceState {
        name: Text::new("phone").unwrap(),
        accepts_remote_start: false,
        background: false,
        volume_ppm: 0,
        session: None,
        last_intents: Limited::default(),
    };
    let stale = RemoteContext {
        epoch: 3,
        ..context.clone()
    };
    assert!(
        wait.consume(stale, key, device.clone(), 1, Some(Status::Done))
            .outcome
            .is_none()
    );
    let wrong_id = IntentKey {
        id: Uuid::nil(),
        ..key
    };
    assert!(
        wait.consume(
            context.clone(),
            wrong_id,
            device.clone(),
            1,
            Some(Status::Done)
        )
        .outcome
        .is_none()
    );
    assert!(
        wait.consume(
            context.clone(),
            key,
            device.clone(),
            4_999_999,
            Some(Status::Accepted)
        )
        .outcome
        .is_none()
    );
    let reconnected = RemoteContext {
        connection: 8,
        ..context.clone()
    };
    assert!(wait.reconnect(reconnected.clone()));
    assert_eq!(wait.frame(reconnected.clone()), Some(original));
    assert!(!wait.reconnect(context.clone()));
    assert!(
        wait.consume(
            context,
            key,
            device.clone(),
            4_999_999,
            Some(Status::Done)
        )
        .outcome
        .is_none()
    );
    let context = reconnected;
    let consumed = wait.consume(
        context.clone(),
        key,
        device,
        5_000_000,
        Some(Status::Done),
    );
    assert_eq!(
        consumed.outcome,
        Some(IntentOutcome::Failed {
            reason: FailedReason::Timeout
        })
    );
    assert_eq!(consumed.state.last_intents[0].intent, key);
    let final_state = wait.consume(
        context,
        key,
        consumed.state.clone(),
        5_000_001,
        Some(Status::Done),
    );
    assert!(final_state.outcome.is_none());
    assert_eq!(final_state.state, consumed.state);
    assert!(
        wait.frame(RemoteContext {
            server: "stable-server".into(),
            account: controller.account_id,
            epoch: 4,
            connection: 8
        })
        .is_none()
    );
}

#[test]
fn revoked_connection_cannot_receive_late_commands_or_reopen() {
    let context = RemoteContext {
        server: "server".into(),
        account: Uuid::from_u128(1),
        epoch: 1,
        connection: 1,
    };
    let you = DeviceKey {
        account_id: context.account,
        client_device_id: Uuid::from_u128(2),
    };
    let client = RemoteClientHandle::new(context.clone(), you);
    let welcome = serde_json::to_vec(&ServerFrame::Welcome {
        you,
        boot_id: Uuid::from_u128(3),
        server_us: 0,
        party_version: None,
    })
    .unwrap();
    assert!(matches!(
        client.receive(context.clone(), welcome.clone()).unwrap(),
        Some(RemoteUpdate::Welcome { .. })
    ));
    let revoked = serde_json::to_vec(&ServerFrame::Error {
        code: ErrorCode::Revoked,
    })
    .unwrap();
    assert_eq!(
        client.receive(context.clone(), revoked).unwrap(),
        Some(RemoteUpdate::Error {
            code: ErrorCode::Revoked
        })
    );
    assert!(client.receive(context, welcome).unwrap().is_none());
}

#[test]
fn late_clock_reply_cannot_remap_a_new_connection_or_boot() {
    let context = RemoteContext {
        server: "server".into(),
        account: Uuid::from_u128(1),
        epoch: 1,
        connection: 2,
    };
    let boot = Uuid::from_u128(3);
    let clock = RemoteClockHandle::new(context.clone(), boot);
    assert!(clock.estimate(context.clone(), 100).is_none());
    assert!(clock.observe(context.clone(), boot, 100, 1_110, 1_120, 130));
    let estimate = clock.estimate(context.clone(), 200).unwrap();
    assert_eq!(
        estimate,
        RemoteClockEstimate {
            server_us: 1_200,
            uncertainty_us: 10
        }
    );
    assert!(!clock.observe(
        RemoteContext {
            connection: 1,
            ..context.clone()
        },
        boot,
        200,
        9_000,
        9_010,
        230
    ));
    assert!(!clock.observe(
        context.clone(),
        Uuid::nil(),
        200,
        9_000,
        9_010,
        230
    ));
    assert_eq!(clock.estimate(context.clone(), 200).unwrap(), estimate);
    clock.invalidate();
    assert!(clock.estimate(context.clone(), 200).is_none());
    assert!(!clock.observe(context, boot, 200, 9_000, 9_010, 230));
}

#[test]
fn android_adapter_exports_keep_the_shared_rules() {
    let controller = DeviceKey {
        account_id: Uuid::from_u128(0x64),
        client_device_id: Uuid::from_u128(1),
    };
    let context = RemoteContext {
        server: "server".into(),
        account: controller.account_id,
        epoch: 1,
        connection: 1,
    };
    let key = IntentKey {
        controller,
        id: Uuid::from_u128(0x320),
    };
    // The channel phase identity matches the existing vectors.
    assert_eq!(
        remote_command_id(Uuid::from_u128(0x3e7), key, "exit-channel".into()),
        Uuid::parse_str("c83edd16-4e4b-5cb2-9cb8-815dcfe0f0de").unwrap()
    );
    // A host arms one timer: the load bound, moved once by Loading, then gone.
    let play = Intent::Play {
        to: controller,
        item: Item {
            id: Uuid::from_u128(9),
            kind: Kind::Video,
        },
        from: From::Start,
        mode: Mode::Now,
        replace: false,
    };
    let wait = IntentWaitHandle::new(context.clone(), key, play, 1_000);
    assert_eq!(wait.deadline_us(context.clone()), Some(20_001_000));
    wait.loading(context.clone(), key, 2_000_000);
    assert_eq!(wait.deadline_us(context.clone()), Some(45_001_000));
    assert!(
        wait.deadline_us(RemoteContext {
            epoch: 2,
            ..context.clone()
        })
        .is_none()
    );
    let device = DeviceState {
        name: Text::new("phone").unwrap(),
        accepts_remote_start: true,
        background: false,
        volume_ppm: 0,
        session: None,
        last_intents: Limited::default(),
    };
    assert!(
        wait.consume(
            context.clone(),
            key,
            device,
            3_000_000,
            Some(Status::Done)
        )
        .outcome
        .is_some()
    );
    assert!(wait.deadline_us(context.clone()).is_none());
    // One primitive crossing per native sample: each instant maps exactly as
    // `estimate` maps it, and the verdict is the session rules' timeline part
    // judged at the observation, both timelines on this boot.
    let boot = Uuid::from_u128(3);
    let clock = RemoteClockHandle::new(context.clone(), boot);
    let sample = |clock: &RemoteClockHandle,
                  (sampled, now, requested): (u64, u64, u64),
                  (position, rate): (u64, i32),
                  (anchor, published, published_rate): (u64, u64, i32),
                  shared| {
        clock.sample(
            sampled,
            now,
            requested,
            position,
            rate,
            anchor,
            published,
            published_rate,
            shared,
        )
    };
    let playing = (1_000_000, 1_000_000);
    assert!(sample(&clock, (1, 2, 0), playing, (0, 0, 0), false).is_none());
    assert!(clock.observe(context.clone(), boot, 100, 1_110, 1_120, 130));
    assert!(clock.observe(context.clone(), boot, 1_000, 2_020, 2_021, 1_031));
    for instants in [(200, 5_000, 0), (u64::MAX, u64::MAX, 7)] {
        let mapped =
            sample(&clock, instants, playing, (0, 0, 0), false).unwrap();
        let one = |client| clock.estimate(context.clone(), client).unwrap();
        assert_eq!(
            (
                mapped.observed_us,
                mapped.now_us,
                mapped.requested_us,
                mapped.uncertainty_us
            ),
            (
                one(instants.0).server_us,
                one(instants.1).server_us,
                one(instants.2).server_us,
                one(instants.0).uncertainty_us
            )
        );
    }
    let observed = clock.estimate(context.clone(), 200).unwrap().server_us;
    let on_boot = |anchor_us, position_us, rate_ppm| PlaybackTimeline {
        clock_id: boot,
        anchor_us,
        position_us,
        rate_ppm,
    };
    // The published timeline was anchored at 0 at the same rate.
    let anchor = 0;
    for (drift, ordinary, shared) in [
        (14_999, false, false),
        (15_000, false, true),
        (500_000, false, true),
        (500_001, true, true),
    ] {
        let position = 1_000_000 + observed + drift;
        for (shared_rule, expected) in [(false, ordinary), (true, shared)] {
            let verdict = sample(
                &clock,
                (200, 300, 100),
                (position, 1_000_000),
                (anchor, 1_000_000, 1_000_000),
                shared_rule,
            )
            .unwrap()
            .needs_state;
            assert_eq!(verdict, expected, "drift {drift} shared {shared_rule}");
            assert_eq!(
                verdict,
                ferrex_remote_core::timeline::timeline_needs_state(
                    on_boot(anchor, 1_000_000, 1_000_000),
                    on_boot(observed, position, 1_000_000),
                    observed,
                    shared_rule
                )
            );
        }
    }
    // A rate change publishes however close the positions are.
    assert!(
        sample(
            &clock,
            (200, 300, 100),
            (3_000_000, 0),
            (anchor, 1_000_000, 1_000_000),
            false
        )
        .unwrap()
        .needs_state
    );
    clock.invalidate();
    assert!(
        sample(&clock, (200, 300, 100), playing, (0, 0, 0), false).is_none()
    );
}

#[test]
fn follow_advance_is_step_under_the_handle_own_context() {
    let remote = RemoteContext {
        server: "server".into(),
        account: Uuid::from_u128(0x64),
        epoch: 1,
        connection: 1,
    };
    let context = ferrex_remote_core::client::FollowContext {
        remote,
        session: SessionId(Uuid::from_u128(2)),
        owner_revision: OwnerRev::LOCAL,
        item: Uuid::from_u128(3),
        command: Uuid::from_u128(4),
    };
    let leader = PlaybackTimeline {
        clock_id: Uuid::from_u128(5),
        anchor_us: 0,
        position_us: 10_000_000,
        rate_ppm: 1_000_000,
    };
    let lead = ferrex_remote_core::follow::Lead::default();
    let stepped = FollowHandle::new(context.clone(), leader, 100, lead);
    let advanced = FollowHandle::new(context.clone(), leader, 100, lead);
    for now in [100, 1_000_000, 10_000_000] {
        assert_eq!(
            advanced.advance(now, None),
            stepped.step(context.clone(), now, None)
        );
    }
    // Time order and cancellation still fence it.
    assert!(advanced.advance(99, None).is_none());
    advanced.cancel();
    assert!(advanced.advance(10_000_001, None).is_none());
}
