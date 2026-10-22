//! Negotiated per-recipient frames remain consumable by deployed strict decoders.
use ferrex_core::api::types::companion::{
    connected::PlaybackSessionFence, live::*,
};
use ferrex_server::infra::companion_live::LiveHub;
use uuid::Uuid;

fn source() -> (Target, PlaybackState) {
    let frames: Vec<serde_json::Value> = serde_json::from_str(include_str!("../../../mobile/android/app/src/test/resources/companion/live-server-states-v1.json")).unwrap();
    let ServerMessage::State { target, state } =
        serde_json::from_value(frames[0].clone()).unwrap()
    else {
        unreachable!()
    };
    (target, state)
}
fn drain(rx: &mut tokio::sync::mpsc::Receiver<ServerMessage>) {
    while rx.try_recv().is_ok() {}
}
#[test]
fn negotiated_state_strips_owner_fields_for_strict_legacy_recipient_only() {
    let hub = LiveHub::default();
    let (target, mut state) = source();
    let receiver = Uuid::now_v7();
    let legacy = Uuid::now_v7();
    let modern = Uuid::now_v7();
    let (mut receiver_rx, _) =
        hub.attach_versioned(receiver, Uuid::now_v7(), target.clone(), 2);
    let mut legacy_target = target.clone();
    legacy_target.key.client_device_id = Uuid::now_v7();
    legacy_target.receiver.incarnation = Uuid::now_v7();
    let mut modern_target = target.clone();
    modern_target.key.client_device_id = Uuid::now_v7();
    modern_target.receiver.incarnation = Uuid::now_v7();
    let (mut legacy_rx, _) = hub.attach(legacy, Uuid::now_v7(), legacy_target);
    let (mut modern_rx, _) =
        hub.attach_versioned(modern, Uuid::now_v7(), modern_target, 2);
    drain(&mut receiver_rx);
    drain(&mut legacy_rx);
    drain(&mut modern_rx);
    assert!(hub.receive(
        legacy,
        ClientMessage::Subscribe {
            target: Some(target.key.clone())
        }
    ));
    assert!(hub.receive(
        modern,
        ClientMessage::Subscribe {
            target: Some(target.key.clone())
        }
    ));
    state.session = Some(PlaybackSessionFence {
        id: Uuid::now_v7(),
        ownership_revision: 7,
    });
    state.control_epoch = 9;
    assert!(hub.receive(
        receiver,
        ClientMessage::Publish {
            state: state.clone()
        }
    ));
    let legacy_frame =
        serde_json::to_value(legacy_rx.try_recv().unwrap()).unwrap();
    let modern_frame =
        serde_json::to_value(modern_rx.try_recv().unwrap()).unwrap();
    assert!(legacy_frame["state"].get("session").is_none());
    assert!(legacy_frame["state"].get("control_epoch").is_none());
    let (expected_target, expected_state) = source();
    assert_eq!(
        legacy_frame,
        serde_json::to_value(ServerMessage::State {
            target: expected_target,
            state: expected_state
        })
        .unwrap()
    );
    assert_eq!(modern_frame["state"]["session"]["ownership_revision"], 7);
    assert_eq!(modern_frame["state"]["control_epoch"], 9);
}
#[test]
fn rejected_live_input_cannot_execute_later_when_sequence_or_session_recovers()
{
    let hub = LiveHub::default();
    let (target, mut state) = source();
    let receiver = Uuid::now_v7();
    let controller = Uuid::now_v7();
    let (mut receiver_rx, _) =
        hub.attach_versioned(receiver, Uuid::now_v7(), target.clone(), 2);
    let mut remote = target.clone();
    remote.key.client_device_id = Uuid::now_v7();
    remote.receiver.incarnation = Uuid::now_v7();
    let (mut controller_rx, _) =
        hub.attach_versioned(controller, Uuid::now_v7(), remote, 2);
    drain(&mut receiver_rx);
    drain(&mut controller_rx);
    state.session = Some(PlaybackSessionFence {
        id: Uuid::now_v7(),
        ownership_revision: 1,
    });
    assert!(hub.receive(
        receiver,
        ClientMessage::Publish {
            state: state.clone()
        }
    ));
    let id = Uuid::now_v7();
    hub.reject_control(controller, id, 4);
    assert!(hub.receive(
        controller,
        ClientMessage::Control {
            id,
            sequence: 4,
            target: target.key,
            incarnation: target.receiver.incarnation,
            action: Control::Play,
            session: state.session,
            control_epoch: 0
        }
    ));
    assert!(receiver_rx.try_recv().is_err());
}

#[test]
fn native_stamps_are_delivered_only_to_protocol_three_recipient() {
    let hub = LiveHub::default();
    let (target, mut state) = source();
    state.native_observation_revision = Some(77);
    let receiver = Uuid::now_v7();
    let (mut receiver_rx, _) =
        hub.attach_versioned(receiver, Uuid::now_v7(), target.clone(), 3);
    drain(&mut receiver_rx);
    let mut recipients = vec![];
    for version in [1, 2, 3] {
        let id = Uuid::now_v7();
        let mut remote = target.clone();
        remote.key.client_device_id = Uuid::now_v7();
        remote.receiver.incarnation = Uuid::now_v7();
        let (mut rx, _) =
            hub.attach_versioned(id, Uuid::now_v7(), remote, version);
        drain(&mut rx);
        assert!(hub.receive(
            id,
            ClientMessage::Subscribe {
                target: Some(target.key.clone())
            }
        ));
        recipients.push((version, rx));
    }
    assert!(hub.receive(
        receiver,
        ClientMessage::Publish {
            state: state.clone()
        }
    ));
    hub.committed_state(
        target.key.account_id,
        target.receiver.incarnation,
        state,
    );
    for (version, mut rx) in recipients {
        let frame = serde_json::to_value(rx.try_recv().unwrap()).unwrap();
        if version == 3 {
            assert_eq!(frame["state"]["native_observation_revision"], 77);
        } else {
            assert!(
                frame["state"].get("native_observation_revision").is_none()
            );
        }
    }
}

#[test]
fn committed_state_hydrates_subscription_orders_interleaved_transports_and_maps_result_watermark()
 {
    let hub = LiveHub::default();
    let (target, mut canonical) = source();
    canonical.sequence = 132;
    canonical.native_observation_revision = Some(205);
    canonical.generation = 7;
    canonical.control_epoch = 4;
    canonical.session = Some(PlaybackSessionFence {
        id: Uuid::now_v7(),
        ownership_revision: 5,
    });
    let receiver = Uuid::now_v7();
    let controller = Uuid::now_v7();
    let (mut native, _) =
        hub.attach_versioned(receiver, Uuid::now_v7(), target.clone(), 3);
    let mut remote = target.clone();
    remote.key.client_device_id = Uuid::now_v7();
    remote.receiver.incarnation = Uuid::now_v7();
    let (mut controls, _) =
        hub.attach_versioned(controller, Uuid::now_v7(), remote, 3);
    drain(&mut native);
    drain(&mut controls);
    // No receiver WS Publish exists. HTTP/operation commit supplies current
    // observed ownership and a new subscriber must receive it immediately.
    hub.committed_state(
        target.key.account_id,
        target.receiver.incarnation,
        canonical.clone(),
    );
    assert!(hub.receive(
        controller,
        ClientMessage::Subscribe {
            target: Some(target.key.clone())
        }
    ));
    let ServerMessage::State { state, .. } = controls.try_recv().unwrap()
    else {
        panic!("canonical hydration")
    };
    assert_eq!(state, canonical);
    let command = Uuid::now_v7();
    assert!(hub.receive(
        controller,
        ClientMessage::Control {
            id: command,
            sequence: 1,
            target: target.key.clone(),
            incarnation: target.receiver.incarnation,
            action: Control::Pause,
            session: canonical.session.clone(),
            control_epoch: 4
        }
    ));
    assert!(
        matches!(native.try_recv().unwrap(), ServerMessage::Execute { id, .. } if id == command)
    );
    // Publisher's 10,000 is neither the DB revision nor subscriber counter.
    let mut published = canonical.clone();
    published.sequence = 10_000;
    published.native_observation_revision = Some(206);
    assert!(hub.accepted_publication(receiver, published.clone()));
    assert!(
        controls.try_recv().is_err(),
        "unmapped publisher state is not subscriber authority"
    );
    assert!(
        !hub.receive(
            receiver,
            ClientMessage::Result {
                id: command,
                outcome: ControlOutcome::Observed,
                state_sequence: Some(10_000)
            }
        ),
        "unmapped result fails closed"
    );
    let stale = canonical.clone();
    canonical.sequence = 133;
    canonical.native_observation_revision = Some(206);
    hub.committed_state(
        target.key.account_id,
        target.receiver.incarnation,
        canonical.clone(),
    );
    assert!(
        matches!(controls.try_recv().unwrap(), ServerMessage::State { state, .. } if state.sequence == 133)
    );
    hub.committed_state(
        target.key.account_id,
        target.receiver.incarnation,
        stale,
    );
    assert!(
        controls.try_recv().is_err(),
        "stale original acknowledgement cannot replace current status"
    );
    assert!(hub.receive(
        receiver,
        ClientMessage::Result {
            id: command,
            outcome: ControlOutcome::Observed,
            state_sequence: Some(10_000)
        }
    ));
    assert!(
        matches!(controls.try_recv().unwrap(), ServerMessage::Result { id, state_sequence: Some(133), outcome: ControlOutcome::Observed } if id == command)
    );
    // A later current HTTP observation and an accepted WS publisher do not
    // share numeric cursor scales, but delivery remains monotonic.
    canonical.sequence = 134;
    canonical.native_observation_revision = Some(207);
    hub.committed_state(
        target.key.account_id,
        target.receiver.incarnation,
        canonical.clone(),
    );
    assert!(
        matches!(controls.try_recv().unwrap(), ServerMessage::State { state, .. } if state.native_observation_revision == Some(207))
    );
    published.sequence += 1;
    assert!(hub.accepted_publication(receiver, published));
    assert!(controls.try_recv().is_err());
    let selected = Uuid::now_v7();
    let mut remote = target.clone();
    remote.key.client_device_id = Uuid::now_v7();
    remote.receiver.incarnation = Uuid::now_v7();
    let (mut reconnect, _) =
        hub.attach_versioned(selected, Uuid::now_v7(), remote, 3);
    drain(&mut reconnect);
    assert!(hub.receive(
        selected,
        ClientMessage::Subscribe {
            target: Some(target.key.clone())
        }
    ));
    assert!(
        matches!(reconnect.try_recv().unwrap(), ServerMessage::State { state, .. } if state == canonical)
    );
}
