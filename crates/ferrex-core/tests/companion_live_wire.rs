//! The Android socket lifecycle test consumes these exact server wire shapes.
use ferrex_core::api::types::companion::live::ServerMessage;

#[test]
fn android_live_playback_fixtures_match_server_serialization() {
    let frames: Vec<serde_json::Value> = serde_json::from_str(include_str!(
        "../../../mobile/android/app/src/test/resources/companion/live-server-states-v1.json"
    ))
    .unwrap();
    assert_eq!(frames.len(), 3);
    for frame in frames {
        let message: ServerMessage =
            serde_json::from_value(frame.clone()).unwrap();
        let ServerMessage::State { state, .. } = &message else {
            panic!("expected playback snapshot");
        };
        assert!(state.valid());
        assert!(state.context.is_some());
        assert_eq!(serde_json::to_value(message).unwrap(), frame);
    }
}
