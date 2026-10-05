fn validate_legacy_selection(
    selection: ModelSelection,
    request: &DiscoveryRequest,
    candidates: &[DiscoveryEvidence],
) -> Result<SelectionAssessment> {
    validate_selection(selection, request, candidates, false)
}
fn legacy_selection_input(
    request: &DiscoveryRequest,
    evidence: &[DiscoveryEvidence],
    references: &[DiscoveryEvidence],
    coverage: &DiscoveryCoverage,
) -> Result<(IntelligenceJsonSchema, Vec<IntelligenceChatMessage>)> {
    selection_input(request, evidence, references, coverage, false)
}
use super::*;
use crate::api::types::lab::SnapshotRow;
use ferrex_model::{LibraryId, MovieID};

fn evidence(index: u128, title: &str, year: Option<i32>) -> DiscoveryEvidence {
    DiscoveryEvidence {
        reference: format!("Cfixture.{index}"),
        library_id: LibraryId(Uuid::from_u128(100)),
        metadata: SnapshotRow {
            media_id: MediaID::Movie(MovieID(Uuid::from_u128(index))),
            title: title.into(),
            year,
            genres: vec!["Science Fiction".into()],
            summary: Some("A catalog synopsis about a visitor.".into()),
            runtime_minutes: Some(100),
            available: true,
            synthetic_fields: vec![],
        },
        metadata_hash: "fixture".into(),
        sources: vec!["server:canonical-catalog".into()],
        watch_context: None,
        supplement: None,
    }
}

fn request() -> DiscoveryRequest {
    DiscoveryRequest {
        request_id: Uuid::from_u128(99),
        prompt: "classic early sci-fi before CGI".into(),
        library_ids: vec![],
        filters: HardFilters::default(),
        reference_media_ids: vec![],
        pinned_media_ids: vec![],
        target_count: 8,
        use_watch_history: false,
        language: None,
    }
}

fn choice(evidence: &DiscoveryEvidence) -> ModelChoice {
    ModelChoice {
        reference: evidence.reference.clone(),
        identity: SelectionIdentity::for_evidence(evidence),
        evidence_fields: vec![EvidenceField::Genres],
    }
}

#[test]
fn rejects_all_six_observed_film_and_release_mismatches() {
    // Sanitized identities only; the original account/corpus capture stays private.
    let cases = [
        (
            "The Day the Earth Stood Still",
            2008,
            "The Day the Earth Stood Still",
            1951,
        ),
        ("The Thing", 2011, "The Thing", 1982),
        ("Predator", 1987, "They Live", 1988),
        ("Iron Man 2", 2010, "The Abyss", 1989),
        ("Dune", 1984, "Terminator 2: Judgment Day", 1991),
        ("Arcadian", 2024, "Jurassic Park", 1993),
    ];
    for (title, year, reported_title, reported_year) in cases {
        let packet = evidence(1, title, Some(year));
        let mut selected = choice(&packet);
        selected.identity.title = reported_title.into();
        selected.identity.year = Some(reported_year);
        let assessment = validate_legacy_selection(
            ModelSelection {
                items: vec![selected],
            },
            &request(),
            &[packet],
        )
        .unwrap();
        assert!(
            assessment.choices.is_empty(),
            "Accepted {title} as {reported_title}"
        );
        assert_eq!(assessment.rejections[0]["expected_identity"]["year"], year);
        assert_eq!(
            assessment.rejections[0]["reported_identity"]["year"],
            reported_year
        );
        assert!(assessment.finish().unwrap().choices.is_empty());
    }
}

#[test]
fn preserves_same_title_release_identity_after_candidate_reordering() {
    let original = evidence(1, "The Day the Earth Stood Still", Some(1951));
    let remake = evidence(2, "The Day the Earth Stood Still", Some(2008));
    let selection = ModelSelection {
        items: vec![choice(&original), choice(&remake)],
    };
    let output = validate_legacy_selection(
        selection,
        &request(),
        &[remake.clone(), original.clone()],
    )
    .unwrap()
    .finish()
    .unwrap();
    assert_eq!(
        output
            .choices
            .iter()
            .map(|c| c.media_id)
            .collect::<Vec<_>>(),
        vec![original.metadata.media_id, remake.metadata.media_id]
    );
    let mut swapped = choice(&original);
    swapped.reference = remake.reference.clone();
    assert!(
        validate_legacy_selection(
            ModelSelection {
                items: vec![swapped]
            },
            &request(),
            &[original, remake]
        )
        .unwrap()
        .choices
        .is_empty()
    );
}

#[test]
fn requires_exact_supplied_unicode_identity_null_year_and_kind() {
    let title = "银河访客é".repeat(40);
    let entry = evidence(1, &title, None);
    let valid = choice(&entry);
    assert!(valid.identity.title.len() <= 120);
    assert!(title.starts_with(&valid.identity.title));
    let accepted = validate_legacy_selection(
        ModelSelection { items: vec![valid] },
        &request(),
        &[entry.clone()],
    )
    .unwrap()
    .finish()
    .unwrap();
    assert_eq!(
        accepted.choices[0].title, title,
        "Display identity is the full catalog title"
    );
    let mut guessed_year = choice(&entry);
    guessed_year.identity.year = Some(1951);
    let mut changed_kind = choice(&entry);
    changed_kind.identity.media_kind = MediaKind::Series;
    let mut normalized = choice(&entry);
    normalized.identity.title.push(' ');
    for invalid in [guessed_year, changed_kind, normalized] {
        assert!(
            validate_legacy_selection(
                ModelSelection {
                    items: vec![invalid]
                },
                &request(),
                &[entry.clone()]
            )
            .unwrap()
            .choices
            .is_empty()
        );
    }
}

#[test]
fn explanation_only_uses_cited_projected_fields_with_source_and_bounds() {
    let mut entry = evidence(1, "Actual catalog title", Some(2008));
    entry.metadata.summary = None;
    entry.metadata.genres.clear();
    entry.supplement = Some(DiscoverySupplement {
        source: "tmdb:movie:123".into(),
        genres: vec!["Science Fiction".into()],
        summary: Some(format!(
            "{}private tail",
            "A supplied synopsis. ".repeat(60)
        )),
    });
    let mut picked = choice(&entry);
    picked.evidence_fields = vec![
        EvidenceField::Summary,
        EvidenceField::Year,
        EvidenceField::Genres,
    ];
    let output = validate_legacy_selection(
        ModelSelection {
            items: vec![picked],
        },
        &request(),
        &[entry],
    )
    .unwrap()
    .finish()
    .unwrap();
    let text = &output.choices[0].interpretation;
    assert!(text.starts_with("Catalog evidence used. Release year: 2008"));
    assert!(text.contains("tmdb:movie:123"));
    assert!(
        !text.contains("Runtime:"),
        "Uncited fields must not be invented as a reason"
    );
    assert!(
        !text.contains("private tail"),
        "Only projected evidence reaches rendering"
    );
    assert!(text.chars().count() <= 400);
}

#[test]
fn rejects_missing_repeated_or_empty_evidence_without_discarding_valid_choice()
{
    let valid = evidence(1, "Valid", Some(1927));
    let mut sparse = evidence(2, "Sparse", None);
    sparse.metadata.summary = Some("  ".into());
    sparse.metadata.genres.clear();
    sparse.metadata.runtime_minutes = Some(0);
    for fields in [
        vec![],
        vec![EvidenceField::Year],
        vec![EvidenceField::Summary],
        vec![EvidenceField::RuntimeMinutes],
        vec![EvidenceField::Genres],
        vec![EvidenceField::Year, EvidenceField::Year],
    ] {
        let mut bad = choice(&sparse);
        bad.evidence_fields = fields;
        let output = validate_legacy_selection(
            ModelSelection {
                items: vec![bad, choice(&valid)],
            },
            &request(),
            &[sparse.clone(), valid.clone()],
        )
        .unwrap()
        .finish()
        .unwrap();
        assert_eq!(output.choices.len(), 1);
        assert_eq!(output.choices[0].media_id, valid.metadata.media_id);
        assert_eq!(output.notices.len(), 1);
    }
    let mut duplicate = choice(&valid);
    duplicate.evidence_fields =
        vec![EvidenceField::Genres, EvidenceField::Genres];
    assert!(
        validate_legacy_selection(
            ModelSelection {
                items: vec![duplicate]
            },
            &request(),
            &[valid]
        )
        .unwrap()
        .choices
        .is_empty()
    );
}

#[test]
fn free_prose_is_not_an_escape_hatch_and_identity_is_not_schema_forced() {
    let entry = evidence(1, "The Day the Earth Stood Still", Some(2008));
    let (schema, _) = legacy_selection_input(
        &request(),
        &[entry.clone()],
        &[],
        &DiscoveryCoverage::default(),
    )
    .unwrap();
    let mut value = json!({"items":[{"reference":entry.reference,"identity":{"title":"The Day the Earth Stood Still","year":1951,"media_kind":"movie"},"evidence_fields":["year"]}]});
    schema.validate(&value).unwrap(); // Cross-field identity must reach code validation.
    let assessment = validate_legacy_selection(
        serde_json::from_value(value.clone()).unwrap(),
        &request(),
        &[entry.clone()],
    )
    .unwrap();
    assert!(assessment.choices.is_empty());
    value["items"][0]["identity"]["year"] = json!(2008);
    for pointer in ["", "/items/0", "/items/0/identity"] {
        let mut extra = value.clone();
        extra.pointer_mut(pointer).unwrap()["interpretation"] =
            json!("The Abyss (1989) is a classic");
        assert!(schema.validate(&extra).is_err());
        assert!(serde_json::from_value::<ModelSelection>(extra).is_err());
    }
    value["items"][0]["identity"]
        .as_object_mut()
        .unwrap()
        .remove("year");
    assert!(
        schema.validate(&value).is_err(),
        "Unknown years must be explicitly asserted as null"
    );
}

#[test]
fn an_invalid_entry_cannot_displace_a_valid_identity_for_the_same_reference() {
    let entry = evidence(1, "Iron Man 2", Some(2010));
    let mut invalid = choice(&entry);
    invalid.identity.title = "The Abyss".into();
    let assessment = validate_legacy_selection(
        ModelSelection {
            items: vec![invalid, choice(&entry), choice(&entry)],
        },
        &request(),
        &[entry],
    )
    .unwrap();
    assert_eq!(assessment.choices.len(), 1);
    assert_eq!(assessment.rejections.len(), 2);
    assert_eq!(assessment.choices[0].title, "Iron Man 2");
}

#[test]
fn hydrated_cards_cannot_change_identity_after_packet_validation() {
    let entry = evidence(1, &"Long title".repeat(40), Some(2008));
    let row = &entry.metadata;
    validate_hydrated_identity(row, row.media_id, &row.title, row.year)
        .unwrap();
    assert!(
        validate_hydrated_identity(row, row.media_id, &row.title, Some(1951))
            .is_err()
    );
    assert!(
        validate_hydrated_identity(
            row,
            MediaID::Movie(MovieID(Uuid::from_u128(2))),
            &row.title,
            row.year
        )
        .is_err()
    );
    assert!(
        validate_hydrated_identity(
            row,
            row.media_id,
            &(row.title.clone() + " revised"),
            row.year
        )
        .is_err()
    );
    assert!(
        validate_hydrated_identity(row, row.media_id, &row.title, None)
            .is_err()
    );
}

#[test]
fn mandatory_pins_cannot_disappear_into_a_partial_result() {
    let pinned = evidence(1, "Pinned", Some(2008));
    let valid = evidence(2, "Valid", Some(1927));
    let mut req = request();
    req.pinned_media_ids.push(pinned.metadata.media_id);
    let mut bad = choice(&pinned);
    bad.identity.year = Some(1951);
    let assessment = validate_legacy_selection(
        ModelSelection {
            items: vec![bad, choice(&valid)],
        },
        &req,
        &[pinned, valid],
    )
    .unwrap();
    assert_eq!(assessment.choices.len(), 1);
    assert!(assessment.finish().is_err());
}

#[test]
fn legacy_proposal_roundtrip_keeps_original_revision_and_omits_new_marker() {
    use crate::application::{
        discovery_refinement::proposal_revision, lab_selection::canonical_hash,
    };
    let req = request();
    let rule = DiscoveryRule::from_request(&req);
    let legacy = json!({
        "id":Uuid::from_u128(1),"run_id":Uuid::from_u128(2),"owner_id":Uuid::from_u128(3),"server_id":Uuid::from_u128(4),
        "policy_revision":1,"corpus_revision":1,"request":req,"candidates":[],"reference_context":[],
        "coverage":{"scanned_works":0,"eligible_works":0,"candidate_works":0,"complete":true},
        "choices":[{"media_id":MediaID::Movie(MovieID(Uuid::from_u128(5))),"title":"Legacy catalog title","evidence_reference":"Clegacy.1","facts":["Release year: 2008"],"interpretation":"Legacy unverified prose remains immutable in history."}],"notices":[],"model":NEMOTRON_MODEL
    });
    let proposal: DiscoveryProposal =
        serde_json::from_value(legacy.clone()).unwrap();
    assert_eq!(proposal.selection_contract_version, None);
    assert_eq!(serde_json::to_value(&proposal).unwrap(), legacy);
    assert_eq!(
        proposal_revision(&proposal, &rule).unwrap(),
        canonical_hash(&(legacy, &rule)).unwrap()
    );
}

#[test]
fn compact_packet_identity_evidence_schema_and_rendering_agree_without_extra_prose()
 {
    let mut row = evidence(1, "映画: A long title", Some(1982));
    row.metadata.summary = Some(format!(
        "{}DO NOT DISCLOSE THIS UNSUPPLIED TAIL",
        "a".repeat(160)
    ));
    let req = request();
    let (schema, messages) = selection_input(
        &req,
        &[row.clone()],
        &[],
        &DiscoveryCoverage::default(),
        true,
    )
    .unwrap();
    let packet: Value = serde_json::from_str(&messages[1].content).unwrap();
    let selected = json!({"items":[{"reference":packet["candidates"][0]["reference"],"identity":packet["candidates"][0]["identity"],"evidence_fields":["year","summary"]}]});
    schema.validate(&selected).unwrap();
    let result = validate_selection(
        serde_json::from_value(selected).unwrap(),
        &req,
        &[row],
        true,
    )
    .unwrap()
    .finish()
    .unwrap();
    assert_eq!(result.choices.len(), 1);
    assert!(!result.choices[0].interpretation.contains("UNSUPPLIED"));
    let rejected = json!({"rejections":(0..24).map(|n|json!({"reference":format!("C{}.{}",Uuid::nil(),n),"reasons":["identity_mismatch","unusable_or_repeated_evidence_field","hard_filter_violation","duplicate_reference"]})).collect::<Vec<_>>(),"missing_pinned_references":(0..24).map(|n|format!("C{}.{}",Uuid::nil(),n)).collect::<Vec<_>>()});
    let correction = correction_message(&rejected.to_string()).unwrap();
    assert!(
        serde_json::to_vec(&correction).unwrap().len()
            <= CORRECTION_MESSAGE_BYTES
    );
    let mut corrected = messages;
    corrected.push(correction);
    assert_eq!(corrected.len(), 3);
}
