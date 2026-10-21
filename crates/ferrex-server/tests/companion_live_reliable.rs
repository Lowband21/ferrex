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
    let mut modern_target = target.clone();
    modern_target.key.client_device_id = Uuid::now_v7();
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
    assert!(hub.receive(receiver, ClientMessage::Publish { state }));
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
