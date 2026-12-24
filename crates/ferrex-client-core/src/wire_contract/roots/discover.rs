//! Explicit run and grant correlation. Only one start may own a displayed page.
use super::{STATUS, id, media_ids, references::grant, search::series_card};
use crate::{
    search::discovery::{
        Discover, DiscoverPoll, DiscoverTicket, decode_discovery_support,
    },
    wire_contract::{Enum, Fixture, Root, Tagging},
};
use ferrex_api_types::api::types::{
    ApiResponse, lab::ProposalStatus, semantic_discovery::*,
};

pub(super) fn root() -> Root {
    Root {
        name: "discover",
        what: "GET /api/v1/discovery/proposals/{proposal_id}, DiscoveryRunRecord",
        fixtures: || vec![Fixture::success("suggestions", answer())],
        decode: |status, retry_after, body| {
            Ok(format!(
                "{:#?}\n",
                request().poll(&ticket(), status, retry_after, body)?
            ))
        },
        enums: || {
            vec![
                ("$.data.status", statuses()),
                ("$.data.proposal.choices[].media_id", media_ids()),
                ("$.data.proposal.choices[].card.media_id", media_ids()),
            ]
        },
        // The chosen work in this fixture is a series. Its hydrated card
        // must agree exactly with the choice.
        refused: &[
            ("$.data.proposal.choices[].media_id", "Movie"),
            ("$.data.proposal.choices[].media_id", "Season"),
            ("$.data.proposal.choices[].media_id", "Episode"),
            ("$.data.proposal.choices[].card.media_id", "Movie"),
            ("$.data.proposal.choices[].card.media_id", "Season"),
            ("$.data.proposal.choices[].card.media_id", "Episode"),
        ],
        checked: &[
            STATUS,
            (
                "$.data.proposal.choices[].card.id",
                "typed identity from the card",
            ),
        ],
        opaque: &[
            (
                "$.data.proposal.request",
                "Immutable original request. Tested separately for ID, prompt and private inputs.",
            ),
            (
                "$.data.proposal.choices[].card.media",
                "Hydrated Media, also exercised by the search and reference fixtures.",
            ),
        ],
        sets: &[],
        maps: &[],
    }
}

fn statuses() -> Enum {
    use ProposalStatus::*;
    let all = [Queued, Running, Succeeded, Failed, Cancelled];
    for state in &all {
        match state {
            Queued | Running | Succeeded | Failed | Cancelled => {}
        }
    }
    Enum::new("ProposalStatus", Tagging::Unit, all)
}

fn request() -> Discover {
    Discover::new(grant(), &id(0xabc).to_string(), "Winter series").unwrap()
}

fn ticket() -> DiscoverTicket {
    let start = DiscoveryStartResponse {
        proposal_id: id(0x901),
        run_id: id(0x902),
    };
    request()
        .started(
            200,
            None,
            &serde_json::to_vec(&ApiResponse::success(start)).unwrap(),
        )
        .unwrap()
}

fn answer() -> DiscoveryRunRecord {
    let card = series_card();
    let request =
        serde_json::from_slice(&request().start().unwrap().body.unwrap())
            .unwrap();
    let proposal = DiscoveryProposal {
        selection_contract_version: Some(2),
        eligibility: None,
        query_plan: None,
        evaluation: None,
        id: id(0x901),
        run_id: id(0x902),
        owner_id: id(0xacc),
        server_id: id(0x5e),
        policy_revision: 7,
        corpus_revision: 11,
        request,
        candidates: vec![],
        reference_context: vec![],
        coverage: DiscoveryCoverage {
            scanned_works: 20,
            eligible_works: 12,
            candidate_works: 9,
            complete: false,
        },
        choices: vec![DiscoveryChoice {
            media_id: card.media_id,
            title: card.title.clone(),
            card: Some(card),
            evidence_reference: "work-1".into(),
            facts: vec!["Series from 2021".into()],
            interpretation: "A wintry setting.".into(),
            selection_rationale: None,
            uncertain: Some(false),
        }],
        notices: vec!["Some titles had no description.".into()],
        model: "example".into(),
    };
    DiscoveryRunRecord {
        proposal_id: proposal.id,
        run_id: proposal.run_id,
        status: ProposalStatus::Succeeded,
        proposal: Some(proposal),
        error: None,
        failure: None,
    }
}

#[test]
fn explicit_discovery_never_uses_history_or_widens_the_profile() {
    let caps = DiscoveryPipelineCapabilities {
        version: 3,
        enabled: true,
        profiles: vec![DiscoveryPipelineProfile::Hosted],
        classifier_available: true,
        max_evaluated_candidates: 4096,
        max_requested_count: 8,
        plan_edit_v1: false,
    };
    let supported = |c| {
        decode_discovery_support(
            200,
            None,
            &serde_json::to_vec(&ApiResponse::success(c)).unwrap(),
        )
        .unwrap()
    };
    assert!(supported(caps.clone()));
    assert!(!supported(DiscoveryPipelineCapabilities {
        profiles: vec![DiscoveryPipelineProfile::Super],
        ..caps
    }));
    let plan = request().start().unwrap();
    assert!(!plan.read_only);
    assert_eq!(plan.path, "/api/v1/discovery/runs");
    let wire: DiscoveryRequest =
        serde_json::from_slice(&plan.body.unwrap()).unwrap();
    assert!(wire.filters.available_only && !wire.use_watch_history);
    assert_eq!(
        wire.pipeline.selector_profile,
        DiscoveryPipelineProfile::Hosted
    );
    assert_eq!(wire.request_id, id(0xabc));
    assert_eq!(
        ticket().read().unwrap().path,
        format!("/api/v1/discovery/proposals/{}", id(0x901))
    );
    assert_eq!(ticket().cancel().unwrap().body.unwrap(), b"{}");
}

#[test]
fn a_completed_proposal_must_belong_to_the_run_request_and_authority() {
    let read = |r| {
        request().poll(
            &ticket(),
            200,
            None,
            &serde_json::to_vec(&ApiResponse::success(r)).unwrap(),
        )
    };
    assert!(matches!(read(answer()), Ok(DiscoverPoll::Ready { .. })));
    let changes: &[fn(&mut DiscoveryProposal)] = &[
        |p| p.request.request_id = id(1),
        |p| p.request.prompt.clear(),
        |p| p.request.use_watch_history = true,
        |p| p.server_id = id(2),
        |p| p.owner_id = id(3),
        |p| p.policy_revision += 1,
        |p| p.corpus_revision += 1,
        |p| p.choices[0].card = None,
        |p| p.choices.push(p.choices[0].clone()),
        |p| p.run_id = id(4),
    ];
    for change in changes {
        let mut a = answer();
        change(a.proposal.as_mut().unwrap());
        assert!(read(a).is_err());
    }
    let mut pending = answer();
    pending.proposal = None;
    pending.status = ProposalStatus::Running;
    assert_eq!(read(pending.clone()).unwrap(), DiscoverPoll::Pending);
    pending.status = ProposalStatus::Failed;
    pending.error = Some("private diagnostic".into());
    assert_eq!(read(pending).unwrap(), DiscoverPoll::Failed);
}

#[test]
fn a_follow_up_requires_the_same_review_and_reads_only_its_revised_intent() {
    let record = answer();
    let proposal = record.proposal.as_ref().unwrap();
    let rule = DiscoveryRule::from_request(&proposal.request);
    let revision =
        ferrex_api_types::canonical::canonical_hash(&(proposal, &rule))
            .unwrap();
    let mut operation = DiscoveryOperation {
        request_id: proposal.request.request_id,
        authority: DiscoveryAuthority {
            owner_id: proposal.owner_id,
            server_id: proposal.server_id,
            policy_revision: proposal.policy_revision,
            corpus_revision: proposal.corpus_revision,
        },
        proposal_revision: Some(revision.clone()),
        rule,
        record,
        refinement: None,
        comparison: None,
        plan_edit: None,
        progress: None,
    };
    let refine = |op: &DiscoveryOperation| {
        request().follow_up(
            &ticket(),
            &id(0xdef).to_string(),
            "Less bleak",
            200,
            None,
            &serde_json::to_vec(&ApiResponse::success(op)).unwrap(),
        )
    };
    let child = refine(&operation).unwrap();
    let plan = child.start().unwrap();
    assert_eq!(plan.path, "/api/v1/discovery/refinements");
    assert!(!plan.read_only);
    let payload: DiscoveryRefinementRequest =
        serde_json::from_slice(&plan.body.unwrap()).unwrap();
    assert_eq!(payload.base_revision, revision);
    assert_eq!(payload.base_proposal_id, operation.record.proposal_id);
    assert_eq!(payload.steering.instruction, "Less bleak");
    operation.authority.corpus_revision += 1;
    assert!(refine(&operation).is_err());
    operation.authority.corpus_revision -= 1;
    operation.proposal_revision = Some("v1:bad".into());
    assert!(refine(&operation).is_err());

    let mut result = answer();
    let poll = |record: &DiscoveryRunRecord| {
        child.poll(
            &ticket(),
            200,
            None,
            &serde_json::to_vec(&ApiResponse::success(record)).unwrap(),
        )
    };
    result.proposal.as_mut().unwrap().request.request_id = payload.request_id;
    assert!(
        poll(&result).is_err(),
        "an echo of the original text would drop the revision"
    );
    result.proposal.as_mut().unwrap().request.prompt=serde_json::json!({
        "original_intent":operation.rule.prompt,"semantic_steering":[payload.steering]
    }).to_string();
    let DiscoverPoll::Ready { page } = poll(&result).unwrap() else {
        panic!()
    };
    assert_eq!(page.query, operation.rule.prompt);
}

#[test]
fn builder_progress_is_advisory_scoped_and_identical_across_native_clients() {
    use crate::collections::progress::decode_builder_progress;
    use serde_json::{Value, json};

    let record = answer();
    let proposal = record.proposal.as_ref().unwrap();
    let rule = DiscoveryRule::from_request(&proposal.request);
    let mut op = json!({
        "request_id": proposal.request.request_id,
        "authority": {
            "owner_id": proposal.owner_id, "server_id": proposal.server_id,
            "policy_revision": proposal.policy_revision, "corpus_revision": proposal.corpus_revision,
        },
        "rule": rule, "record": record,
        "progress": {"sequence": 12, "server_observed_at_epoch_ms": 5000, "snapshot": {
            "schema_version": 1, "request_id": proposal.request.request_id, "run_id": proposal.run_id,
            "execution": "planned", "state": "running", "queued_at_epoch_ms": 1000,
            "observed_at_epoch_ms": 3000, "elapsed_ms": 2000, "timing_complete": true,
            "stages": [{"stage":"evidence","started_at_epoch_ms":2500,"elapsed_ms":500,
                "timing_complete":true,"visits":2,"reported_retries":1,
                "finished_activities":0,"failed_activities":1,"cancelled_activities":0,
                "interrupted_activities":0,"active":[{"activity_id":id(55),"activity":"provider_request",
                    "started_at_epoch_ms":2500,"waiting_for_provider":true}]}]
        }}
    });
    let read = |v: &Value| {
        request().update(
            &ticket(),
            200,
            None,
            &serde_json::to_vec(&ApiResponse::success(v)).unwrap(),
        )
    };
    let finished = op["record"].clone();
    op["record"]["status"] = json!("running");
    op["record"]["proposal"] = Value::Null;
    let update = read(&op).unwrap();
    assert_eq!(update.result, DiscoverPoll::Pending);
    let progress = update.progress.unwrap();
    let bytes = serde_json::to_vec(&op["progress"]).unwrap();
    assert_eq!(
        decode_builder_progress(
            &id(0xabc).to_string(),
            &ticket().run_id,
            true,
            &bytes
        )
        .unwrap(),
        progress
    );
    assert_eq!(progress.total, "Total 4s elapsed");
    assert!(!progress.stages[0].reported);
    assert_eq!(progress.stages[1].status, "Waiting for provider · 2s");
    assert!(
        progress.stages[1]
            .details
            .as_ref()
            .unwrap()
            .contains("Retries: 1")
    );
    assert!(!progress.stages[2].reported);
    op["record"] = finished;
    assert_eq!(
        read(&op).unwrap().progress.unwrap().total,
        "Total 2s measured"
    );
    op["progress"]["snapshot"]["run_id"] = json!(id(8));
    assert!(read(&op).unwrap().progress.is_none());
    op["progress"] = json!({"sequence": 1, "snapshot": {"schema_version": 12}});
    let update = read(&op).unwrap();
    assert!(update.progress.is_none());
    assert!(matches!(update.result, DiscoverPoll::Ready { .. }));
    op["authority"]["corpus_revision"] = json!(10);
    assert!(read(&op).is_err());
}

#[test]
fn collection_confirmation_requires_exact_choices_and_correlates_recovered_receipts()
 {
    use crate::collections::builder::BuilderPick;
    use ferrex_api_types::api::types::live_collections::CreateLiveCollectionFromProposalRequest;
    use serde_json::json;

    let record = answer();
    let proposal = record.proposal.as_ref().unwrap();
    let rule = DiscoveryRule::from_request(&proposal.request);
    let revision =
        ferrex_api_types::canonical::canonical_hash(&(proposal, &rule))
            .unwrap();
    let authority = DiscoveryAuthority {
        owner_id: proposal.owner_id,
        server_id: proposal.server_id,
        policy_revision: proposal.policy_revision,
        corpus_revision: proposal.corpus_revision,
    };
    let request_id = id(0xdef).to_string();
    let mut pick = BuilderPick {
        item: proposal.choices[0].media_id.into(),
        included: true,
    };
    let operation = DiscoveryOperation {
        request_id: proposal.request.request_id,
        authority,
        proposal_revision: Some(revision),
        rule,
        record,
        refinement: None,
        comparison: None,
        plan_edit: None,
        progress: None,
    };
    let body = serde_json::to_vec(&ApiResponse::success(operation)).unwrap();
    let save = |picks: &[BuilderPick]| {
        request().prepare_collection(
            &ticket(),
            &request_id,
            "  Snow day  ",
            picks,
            200,
            None,
            &body,
        )
    };
    let command = save(std::slice::from_ref(&pick)).unwrap();
    pick.included = false;
    assert!(save(std::slice::from_ref(&pick)).is_err());
    pick.included = true;
    pick.item.media_id = id(88).to_string();
    assert!(save(&[pick]).is_err());
    let creation: CreateLiveCollectionFromProposalRequest =
        serde_json::from_slice(&command.body).unwrap();
    assert_eq!(creation.title, "Snow day");
    assert!(!creation.automatic);
    let server = creation.authority.server_id.to_string();
    let account = creation.authority.owner_id.to_string();
    let submit = command.builder_request(&account, &server, false).unwrap();
    assert_eq!(submit.body.as_ref(), Some(&command.body));
    assert!(!submit.read_only);
    let recovery = command.builder_request(&account, &server, true).unwrap();
    assert!(recovery.read_only && recovery.body.is_none());
    assert_eq!(
        recovery.path,
        format!("/api/v1/collections/live-creation-requests/{request_id}")
    );
    assert!(command.builder_request(&server, &account, true).is_err());
    let mut receipt = json!({
        "request_id": creation.request_id, "authority": creation.authority,
        "collection_id":id(76), "collection_revision":1,
        "version":{"policy":1,"membership":1,"overlay":0},
        "proposal_id":creation.proposal_id, "proposal_revision":creation.proposal_revision,
        "rule":creation.rule, "members":creation.reviewed_media_ids, "pinned":[], "excluded":[],
        "replayed":true, "collection_available":false
    });
    let read = |r: &serde_json::Value| {
        command.builder_receipt(
            &account,
            &server,
            200,
            None,
            &serde_json::to_vec(&ApiResponse::success(r)).unwrap(),
        )
    };
    let result = read(&receipt).unwrap();
    assert_eq!(result.collection_id, Some(id(76).to_string()));
    assert!(!result.available);
    receipt["members"] = json!([]);
    assert!(read(&receipt).is_err());
}
