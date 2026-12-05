use crate::api::types::semantic_discovery::*;
use crate::application::{
    discovery_refinement::proposal_revision, lab_selection::canonical_hash,
};
use serde_json::{Value, json};

fn typed_pair() -> (Value, DiscoveryProposal, DiscoveryRule) {
    let mut wire: Value = serde_json::from_str(include_str!(
        "../../../tests/semantic_discovery/fixtures/legacy_v2_wire_contract.json"
    ))
    .unwrap();
    // This is a new explicit test value. Archived bytes without pipeline are
    // rejected in the separate wire contract test and never upgraded on read.
    let pipeline =
        serde_json::to_value(DiscoveryPipelineOptions::default()).unwrap();
    wire[0]["request"]["pipeline"] = pipeline.clone();
    wire[1]["pipeline"] = pipeline;
    let proposal = serde_json::from_value(wire[0].clone()).unwrap();
    let rule = serde_json::from_value(wire[1].clone()).unwrap();
    (wire, proposal, rule)
}

#[test]
fn absent_rationale_round_trips_explicit_pipeline_and_request_digest() {
    let (wire, proposal, rule) = typed_pair();
    assert!(proposal.choices[0].selection_rationale.is_none());
    assert_eq!(serde_json::to_value((&proposal, &rule)).unwrap(), wire);
    assert_eq!(
        proposal_revision(&proposal, &rule).unwrap(),
        canonical_hash(&(wire[0].clone(), wire[1].clone())).unwrap()
    );
    assert_eq!(
        canonical_hash(&proposal.request).unwrap(),
        canonical_hash(&wire[0]["request"]).unwrap()
    );
}

#[test]
fn rationale_text_and_version_are_immutable_proposal_content() {
    let (wire, mut proposal, rule) = typed_pair();
    let original_revision = proposal_revision(&proposal, &rule).unwrap();
    let request_digest = canonical_hash(&proposal.request).unwrap();
    let rationale = DiscoverySelectionRationale {
        caveat: None,
        basis: Vec::new(),
        evidence_handles: Vec::new(),
        version: DISCOVERY_SELECTION_RATIONALE_VERSION,
        text: "Its tense pursuit fits your request for an urgent 1980s story; production technique remains uncertain.".into(),
    };
    proposal.choices[0].selection_rationale = Some(rationale.clone());
    let with_rationale = serde_json::to_value(&proposal).unwrap();
    assert_eq!(
        with_rationale["choices"][0]["selection_rationale"],
        json!({"version":1,"text":rationale.text})
    );
    assert_eq!(with_rationale["request"], wire[0]["request"]);
    assert_eq!(with_rationale["candidates"], wire[0]["candidates"]);
    assert_ne!(
        proposal_revision(&proposal, &rule).unwrap(),
        original_revision
    );
    assert_eq!(canonical_hash(&proposal.request).unwrap(), request_digest);

    // A later/unknown stored version must not be silently rewritten to v1.
    let mut future = with_rationale;
    future["choices"][0]["selection_rationale"]["version"] = json!(77);
    let restored: DiscoveryProposal =
        serde_json::from_value(future.clone()).unwrap();
    assert_eq!(serde_json::to_value(&restored).unwrap(), future);
    assert_eq!(
        proposal_revision(&restored, &rule).unwrap(),
        canonical_hash(&(future, &rule)).unwrap()
    );
}
#[test]
fn missing_and_null_pipeline_cannot_decode_request_rule_or_proposal() {
    let (wire, _, _) = typed_pair();
    for null in [false, true] {
        let mut request = wire[0]["request"].clone();
        let mut rule = wire[1].clone();
        for value in [&mut request, &mut rule] {
            let object = value.as_object_mut().unwrap();
            if null {
                object.insert("pipeline".into(), Value::Null);
            } else {
                object.remove("pipeline");
            }
        }
        assert!(
            serde_json::from_value::<DiscoveryRequest>(request.clone())
                .is_err()
        );
        assert!(serde_json::from_value::<DiscoveryRule>(rule).is_err());
        let mut proposal = wire[0].clone();
        proposal["request"] = request;
        assert!(serde_json::from_value::<DiscoveryProposal>(proposal).is_err());
    }
}
