//! Shared wire fixtures are also consumed by native client contract tests.
use ferrex_core::api::{ApiResponse, types::channels::*};
use serde_json::Value;

#[test]
fn finite_and_personal_responses_decode_with_optional_item_notices() {
    let finite: ApiResponse<NegotiatedChannelCommandResponse> =
        serde_json::from_str(include_str!(
            "../../ferrex-server/tests/fixtures/channels/finite-current.json"
        ))
        .unwrap();
    let finite = finite.data.unwrap();
    assert!(matches!(
        finite.session,
        Some(ChannelSessionDocument::Finite(_))
    ));
    assert!(matches!(
        finite.directive,
        Some(ChannelPlaybackDirective::Finite(_))
    ));
    let mut json:Value=serde_json::from_str(include_str!("../../ferrex-server/tests/fixtures/channels/personal-needs-attention.json")).unwrap();
    let response: ApiResponse<NegotiatedChannelCommandResponse> =
        serde_json::from_value(json.clone()).unwrap();
    let response = response.data.unwrap();
    assert!(response.directive.is_none());
    let Some(ChannelSessionDocument::Personal(session)) = response.session
    else {
        panic!("personal fixture");
    };
    let turn = session.current_turn.unwrap();
    assert_eq!(turn.items.len(), 3);
    assert!(turn.items[0].notice.is_none() && turn.items[2].notice.is_none());
    assert_eq!(
        turn.items[1].notice.as_ref().unwrap().code,
        "channel_item_unavailable"
    );
    json.pointer_mut("/data/session/session/current_turn/items/1")
        .unwrap()
        .as_object_mut()
        .unwrap()
        .remove("notice");
    let response: ApiResponse<NegotiatedChannelCommandResponse> =
        serde_json::from_value(json).unwrap();
    let Some(ChannelSessionDocument::Personal(session)) =
        response.data.unwrap().session
    else {
        panic!("personal fixture");
    };
    assert!(
        session
            .current_turn
            .unwrap()
            .items
            .iter()
            .all(|item| item.notice.is_none())
    );
}
