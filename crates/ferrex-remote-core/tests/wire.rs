use ferrex_remote_core::wire::*;
use serde_json::{Value, from_str, from_value, to_value};

#[test]
fn shared_golden_frames_round_trip_exactly() {
    for fixture in [
        include_str!("../../../fixtures/remote/client-v1.json"),
        include_str!("../../../fixtures/remote/receipts-v1.json"),
    ] {
        let clients: Vec<Value> = from_str(fixture).unwrap();
        for value in clients {
            let frame: ClientFrame = from_value(value.clone()).unwrap();
            assert_eq!(to_value(frame).unwrap(), value);
        }
    }
    let servers: Vec<Value> =
        from_str(include_str!("../../../fixtures/remote/server-v1.json"))
            .unwrap();
    for value in servers {
        let frame: ServerFrame = from_value(value.clone()).unwrap();
        assert_eq!(to_value(frame).unwrap(), value);
    }
}
#[test]
fn additive_fields_decode_and_unrecognized_variants_fail_explicitly() {
    let future: Vec<Value> =
        from_str(include_str!("../../../fixtures/remote/unknown-fields.json"))
            .unwrap();
    for value in future {
        assert!(from_value::<ClientFrame>(value).is_ok());
    }
    let invalid: Vec<Value> = from_str(include_str!(
        "../../../fixtures/remote/invalid-variants.json"
    ))
    .unwrap();
    for value in invalid {
        assert!(from_value::<ClientFrame>(value).is_err());
    }
    assert!(from_str::<IntentOutcome>(r#""Unknown""#).is_err());
}
#[test]
fn collections_and_text_reject_oversized_decodes() {
    assert!(from_str::<Limited<u8, 2>>("[1,2,3]").is_err());
    assert!(from_value::<Text>(Value::String("x".repeat(1025))).is_err());
    let mut frames: Vec<Value> =
        from_str(include_str!("../../../fixtures/remote/client-v1.json"))
            .unwrap();
    frames[0]["Hello"]["state"]["session"]["outputs"] = Value::Array(vec![
            frames[0]["Hello"]["state"]["session"]["outputs"][0]
                .clone();
            3
        ]);
    assert!(
        from_value::<ClientFrame>(frames.remove(0)).is_err(),
        "At most two outputs in the handoff slice"
    );
}

#[test]
fn track_intent_is_additive_but_language_values_are_bounded() {
    let intent = TrackIntent {
        subtitle_mode: SubtitleMode::Auto,
        audio_language: None,
        subtitle_language: Some("pt-BR".into()),
    };
    assert_eq!(
        from_value::<TrackIntent>(to_value(&intent).unwrap()).unwrap(),
        intent
    );
    for bad in ["x".repeat(65), "en\n--aid=4".into(), String::new()] {
        let mut value = to_value(&intent).unwrap();
        value["audio_language"] = bad.into();
        assert!(from_value::<TrackIntent>(value).is_err());
    }
}
