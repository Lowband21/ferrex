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
