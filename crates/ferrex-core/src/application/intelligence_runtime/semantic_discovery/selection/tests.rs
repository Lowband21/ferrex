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
        details: None,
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
        pipeline: Default::default(),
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
        caveat: Value::Null,
        basis: Value::Null,
        evidence_handles: Value::Null,
        rationale: Value::Null,
        reference: evidence.reference.clone(),
        identity: SelectionIdentity::for_evidence(evidence),
        evidence_fields: json!(["genres"]),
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
    picked.evidence_fields = json!(["summary", "year", "genres"]);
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
    let rejected = json!({"rejections":(0..24).map(|n|json!({"reference":format!("C{}.{}",Uuid::nil(),n),"reasons":["identity_mismatch","hard_filter_violation","duplicate_reference"]})).collect::<Vec<_>>(),"missing_pinned_references":(0..24).map(|n|format!("C{}.{}",Uuid::nil(),n)).collect::<Vec<_>>()});
    let correction = correction_message(&rejected.to_string()).unwrap();
    assert!(
        serde_json::to_vec(&correction).unwrap().len()
            <= CORRECTION_MESSAGE_BYTES
    );
    let mut corrected = messages;
    corrected.push(correction);
    assert_eq!(corrected.len(), 3);
}

#[test]
fn all_eight_annotation_failures_keep_identity_valid_selections_and_their_keep()
{
    let mut candidates: Vec<_> = (1..=8)
        .map(|n| evidence(n, &format!("Valid {n}"), Some(1927)))
        .collect();
    for row in &mut candidates {
        row.metadata.runtime_minutes = Some(0);
    }
    let annotations = [
        None,
        Some(Value::Null),
        Some(json!([])),
        Some(json!(["UNKNOWN MODEL PROSE"])),
        Some(json!(["runtime_minutes"])),
        Some(json!(["year", "year"])),
        Some(json!({"interpretation":"UNKNOWN MODEL PROSE"})),
        Some(json!(["genres", true, "genres", "UNKNOWN MODEL PROSE"])),
    ];
    let mut req = request();
    req.pinned_media_ids = vec![candidates[0].metadata.media_id];
    let items:Vec<_>=candidates.iter().zip(annotations).map(|(row,annotation)|{
        let mut item=json!({"reference":row.reference,"identity":SelectionIdentity::for_evidence(row)});
        if let Some(annotation)=annotation {item["evidence_fields"]=annotation;}
        item
    }).collect();
    let value = json!({"items":items});
    let (schema, _) = selection_input(
        &req,
        &candidates,
        &[],
        &DiscoveryCoverage::default(),
        true,
    )
    .unwrap();
    assert_eq!(schema.name, "ferrex_discovery_choices_v3");
    schema.validate(&value).unwrap();
    let assessment = validate_selection(
        serde_json::from_value(value).unwrap(),
        &req,
        &candidates,
        true,
    )
    .unwrap();
    assert!(assessment.rejections.is_empty());
    assert!(assessment.missing_pins.is_empty());
    assert_eq!(assessment.citation_adjustments.len(), 8);
    assert!(
        !serde_json::to_string(&assessment.citation_adjustments)
            .unwrap()
            .contains("UNKNOWN MODEL PROSE")
    );
    let output = assessment.finish().unwrap();
    assert_eq!(output.choices.len(), 8);
    assert!(output.choices[0].interpretation.starts_with("Catalog details (model citations unavailable; thematic fit unverified)."));
    assert_eq!(
        output.choices[5].interpretation,
        "Catalog evidence used. Release year: 1927"
    );
    assert_eq!(
        output.choices[7].interpretation,
        "Catalog evidence used. Catalog genres: Science Fiction"
    );
    assert!(
        output
            .notices
            .iter()
            .any(|n| n.contains("6 suggestions retained"))
    );
    assert!(!output.notices.iter().any(|n| n.contains("omitted")));
    assert!(
        output
            .choices
            .iter()
            .all(|c| !c.interpretation.contains("UNKNOWN MODEL PROSE")
                && c.interpretation.chars().count() <= 400)
    );
}

#[test]
fn no_usable_metadata_keeps_the_choice_with_an_honest_limited_status() {
    let mut row = evidence(1, "Sparse", None);
    row.metadata.genres.clear();
    row.metadata.summary = None;
    row.metadata.runtime_minutes = Some(0);
    for annotation in [
        Value::Null,
        json!([]),
        json!(42),
        json!("year"),
        json!(["year", "summary", "genres", "runtime_minutes"]),
    ] {
        let mut item = choice(&row);
        item.evidence_fields = annotation;
        let assessment = validate_selection(
            ModelSelection { items: vec![item] },
            &request(),
            &[row.clone()],
            true,
        )
        .unwrap();
        assert!(assessment.rejections.is_empty());
        assert_eq!(
            assessment.citation_adjustments[0]["mode"],
            "limited_metadata"
        );
        let output = assessment.finish().unwrap();
        assert_eq!(output.choices.len(), 1);
        assert_eq!(
            output.choices[0].interpretation,
            "Catalog identity verified. No usable catalog details or citations were supplied; thematic fit is unverified."
        );
    }
}

#[test]
fn annotation_tolerance_never_rescues_wrong_unknown_or_excluded_identities() {
    let valid = evidence(1, "Valid", Some(1927));
    let wrong = evidence(2, "The Day the Earth Stood Still", Some(2008));
    let excluded = evidence(3, "Excluded", Some(1927));
    let outside =
        evidence(4, "Outside the supplied authorized pool", Some(1927));
    let mut req = request();
    req.pinned_media_ids = vec![valid.metadata.media_id];
    req.filters.exclude_media_ids = vec![excluded.metadata.media_id];
    let mut picks: Vec<_> = [&valid, &wrong, &excluded, &outside]
        .into_iter()
        .map(|e| {
            let mut c = choice(e);
            c.evidence_fields = Value::Null;
            c
        })
        .collect();
    picks[1].identity.year = Some(1951);
    let assessment = validate_selection(
        ModelSelection { items: picks },
        &req,
        &[valid.clone(), wrong, excluded],
        true,
    )
    .unwrap();
    assert_eq!(assessment.rejections.len(), 3);
    assert!(assessment.rejections.iter().any(|r| {
        r["reasons"]
            .as_array()
            .unwrap()
            .contains(&json!("unknown_reference"))
    }));
    let output = assessment.finish().unwrap();
    assert_eq!(output.choices.len(), 1);
    assert_eq!(output.choices[0].media_id, valid.metadata.media_id);
    let (schema, _) = selection_input(
        &req,
        &[valid],
        &[],
        &DiscoveryCoverage::default(),
        true,
    )
    .unwrap();
    assert!(schema.validate(&json!({"items":[{"reference":outside.reference,"identity":SelectionIdentity::for_evidence(&outside)}]})).is_err());
}

#[test]
fn fallback_uses_only_supplied_projected_catalog_fields_with_supplement_attribution()
 {
    let mut row = evidence(1, "Catalog identity", Some(1982));
    row.metadata.summary = None;
    row.metadata.genres.clear();
    row.supplement = Some(DiscoverySupplement {
        source: "tmdb:movie:123".into(),
        genres: vec!["Science Fiction".into()],
        summary: Some(format!("{}UNSUPPLIED TAIL", "a".repeat(160))),
    });
    let mut picked = choice(&row);
    picked.evidence_fields = json!({"prose":"MODEL INVENTION"});
    let output = validate_selection(
        ModelSelection {
            items: vec![picked],
        },
        &request(),
        &[row],
        true,
    )
    .unwrap()
    .finish()
    .unwrap();
    let rendered = &output.choices[0].interpretation;
    assert!(rendered.starts_with("Catalog details (model citations unavailable; thematic fit unverified)."));
    assert!(rendered.contains("Supplement (tmdb:movie:123)"));
    assert!(
        !rendered.contains("UNSUPPLIED TAIL")
            && !rendered.contains("MODEL INVENTION")
    );
    assert!(rendered.chars().count() <= 400);
}

#[test]
fn reliability_reports_separate_identity_constraints_duplicates_unknowns_and_missing_keeps()
 {
    let kept = evidence(1, "Required Keep", Some(1984));
    let eligible = evidence(2, "Eligible", Some(1985));
    let excluded = evidence(3, "Excluded", Some(1986));
    let mut request = request();
    request.pinned_media_ids = vec![kept.metadata.media_id];
    request.filters.exclude_media_ids = vec![excluded.metadata.media_id];
    let mut wrong = choice(&kept);
    wrong.identity.year = Some(1999);
    let mut unknown = choice(&eligible);
    unknown.reference = "outside-this-snapshot".into();
    let assessment = validate_selection(
        ModelSelection {
            items: vec![
                wrong,
                choice(&eligible),
                choice(&eligible),
                choice(&excluded),
                unknown,
            ],
        },
        &request,
        &[kept, eligible, excluded],
        false,
    )
    .unwrap();
    assert!(assessment.is_rejected());
    let counts = assessment.validation_counts();
    assert_eq!(counts["accepted_count"], 1);
    assert_eq!(counts["rejected_count"], 4);
    assert_eq!(counts["missing_keep_count"], 1);
    assert_eq!(counts["rejection_counts"]["identity_mismatch"], 2);
    assert_eq!(counts["rejection_counts"]["unknown_reference"], 1);
    assert_eq!(counts["rejection_counts"]["duplicate_reference"], 1);
    assert_eq!(counts["rejection_counts"]["hard_filter_violation"], 1);
    assert_eq!(counts["identity_field_counts"]["year"], 1);
    assert_eq!(counts["identity_field_counts"]["title"], 0);
    assert!(!counts.to_string().contains("Required Keep"));
    assert!(
        assessment.into_reliability_choices().is_err(),
        "A rejected mixed batch cannot publish its valid subset"
    );
}

#[test]
fn reliability_correction_report_preserves_a_complete_series_reference() {
    let mut packet = evidence(1, "Series", Some(1984));
    packet.metadata.media_id =
        MediaID::Series(ferrex_model::SeriesID(Uuid::from_u128(1)));
    packet.reference = format!(
        "E{}.series.{}",
        Uuid::from_u128(99),
        packet.metadata.media_id.as_uuid()
    );
    let mut selected = choice(&packet);
    selected.identity.year = Some(1999);
    let assessment = validate_selection(
        ModelSelection {
            items: vec![selected],
        },
        &request(),
        &[packet.clone()],
        false,
    )
    .unwrap();
    assert_eq!(
        assessment.validation_report()["rejections"][0]["reference"],
        packet.reference
    );
    assert_eq!(
        assessment.validation_report()["rejections"][0]["mismatched_identity_fields"],
        json!(["year"])
    );
}

#[test]
fn model_caveat_and_knowledge_are_preserved_without_source_reads() {
    let packet = evidence(1, "Spanglish", Some(2004));
    let mut selected = choice(&packet);
    selected.rationale = json!(
        "Its family conflict and restrained performance make it a plausible fit."
    );
    selected.caveat = json!(
        "This is partly a comedy; the fit is based on general film knowledge."
    );
    selected.basis = json!(["model_knowledge"]);
    let mut result = validate_legacy_selection(
        ModelSelection {
            items: vec![selected],
        },
        &request(),
        &[packet.clone()],
    )
    .unwrap()
    .choices
    .remove(0);
    validate_source_provenance(&mut result, &packet, &HashSet::new());
    let rationale = result.selection_rationale.unwrap();
    assert_eq!(rationale.version, 2);
    assert_eq!(rationale.basis, [DiscoveryRationaleBasis::ModelKnowledge]);
    assert!(rationale.caveat.unwrap().contains("partly a comedy"));
    assert_eq!(result.media_id, packet.metadata.media_id);
    assert_eq!(result.uncertain, None);
}

#[test]
fn invalid_source_reference_discards_annotation_not_selected_identity() {
    let packet = evidence(1, "Exact Work", Some(2024));
    for handles in [
        json!(["unread-or-foreign"]),
        json!([12]),
        json!({"bad":"shape"}),
    ] {
        let mut selected = choice(&packet);
        selected.rationale = json!("A plausible dramatic role.");
        selected.basis = json!(["stored_sources"]);
        selected.evidence_handles = handles;
        let mut result = validate_legacy_selection(
            ModelSelection {
                items: vec![selected],
            },
            &request(),
            &[packet.clone()],
        )
        .unwrap()
        .choices
        .remove(0);
        validate_source_provenance(&mut result, &packet, &HashSet::new());
        assert_eq!(result.media_id, packet.metadata.media_id);
        assert!(result.selection_rationale.is_none());
    }
}
