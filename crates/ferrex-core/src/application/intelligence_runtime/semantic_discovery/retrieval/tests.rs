use super::*;
use crate::api::types::lab::SnapshotRow;
use ferrex_model::{LibraryId, MovieID, SeriesID};

fn item(index: u128, year: Option<i32>, series: bool) -> CorpusWindowItem {
    let id = Uuid::from_u128(index);
    CorpusWindowItem {
        key: (if series { "series" } else { "movie" }.into(), id),
        tmdb_id: None,
        evidence: DiscoveryEvidence {
            details: None,
            reference: format!("C{}.{}", Uuid::from_u128(9), index),
            library_id: LibraryId(Uuid::from_u128(2)),
            metadata: SnapshotRow {
                media_id: if series {
                    MediaID::Series(SeriesID(id))
                } else {
                    MediaID::Movie(MovieID(id))
                },
                title: format!("Candidate {index}"),
                year,
                genres: vec!["Animation".into(), "Comedy".into()],
                summary: Some("An adventure with friends. ".repeat(30)),
                runtime_minutes: Some(90),
                available: true,
                synthetic_fields: vec![],
            },
            metadata_hash: "fixture".into(),
            sources: vec!["server:canonical-catalog".into()],
            watch_context: None,
            supplement: None,
        },
    }
}
fn request() -> DiscoveryRequest {
    serde_json::from_value(json!({"pipeline":DiscoveryPipelineOptions::default(),"request_id":Uuid::from_u128(1),"prompt":"animated comedies before 2010 for date night","language":null})).unwrap()
}
fn envelope(
    messages: Vec<IntelligenceChatMessage>,
    schema: IntelligenceJsonSchema,
) -> Result<usize> {
    let mut input = IntelligenceChatCompletionRequest::new(messages, schema);
    input.model = Some(NEMOTRON_MODEL.into());
    input.generation = Some(IntelligenceGenerationPolicy {
        max_output_tokens: 2500,
        provider: NEMOTRON_PROVIDER.into(),
        free_only: true,
        reasoning_enabled: false,
    });
    Ok(crate::infra::intelligence::bounded_chat_request_bytes(
        &input, false,
    )?)
}
#[test]
fn full_eligibility_prevents_old_crowding_then_wider_packet_fits_with_correction_headroom()
 {
    let started = Instant::now();
    let mut request = request();
    request.filters = eligibility::resolve(&request).unwrap().filters;
    let themes = vec!["animated comedy date night".into()];
    let mut rows: Vec<_> = (1..=120)
        .map(|i| item(i, Some(1890 + (i % 120) as i32), i % 7 == 0))
        .collect();
    for index in 121..=260 {
        let mut distractor = item(index, Some(2022), false);
        distractor.evidence.metadata.summary =
            Some("animated comedy date night".repeat(20));
        rows.push(distractor);
    }
    let mut baseline: Vec<_> = rows
        .iter()
        .map(|r| (score(&r.evidence, &themes, &[]), r))
        .collect();
    baseline.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.key.cmp(&b.1.key)));
    assert!(
        baseline[..48]
            .iter()
            .all(|(_, r)| r.evidence.metadata.year == Some(2022))
    );
    let qualifying: Vec<_> = rows
        .iter()
        .filter(|r| eligible(&request, &r.evidence))
        .collect();
    assert_eq!(qualifying.len(), 120);
    let collect = |rows: &[CorpusWindowItem]| {
        let mut pool = CandidatePool::default();
        for row in rows {
            if eligible(&request, &row.evidence) {
                pool.insert(score(&row.evidence, &themes, &[]), row.clone());
            }
        }
        pool.finish()
            .into_iter()
            .map(|r| r.evidence)
            .collect::<Vec<_>>()
    };
    let full = collect(&rows);
    rows.reverse();
    assert_eq!(
        full.iter().map(|r| r.metadata.media_id).collect::<Vec<_>>(),
        collect(&rows)
            .iter()
            .map(|r| r.metadata.media_id)
            .collect::<Vec<_>>()
    );
    let mut wide = full.clone();
    let mut coverage = DiscoveryCoverage {
        scanned_works: 260,
        eligible_works: 120,
        candidate_works: 0,
        complete: true,
    };
    let bytes =
        fit_evidence(&request, &mut wide, &[], &mut coverage, true, envelope)
            .unwrap();
    assert!(wide.len() > 48);
    assert_eq!(coverage.candidate_works, wide.len());
    assert!(bytes + selection::CORRECTION_MESSAGE_BYTES + 1 <= 65536);
    assert!(wide.iter().any(|r| r.metadata.year.unwrap() < 1920));
    assert!(
        wide.iter()
            .any(|r| matches!(r.metadata.media_id, MediaID::Series(_)))
    );
    let mut old_projection = full;
    let mut old_coverage = coverage.clone();
    let old_bytes = fit_evidence(
        &request,
        &mut old_projection,
        &[],
        &mut old_coverage,
        false,
        envelope,
    )
    .unwrap();
    assert!(wide.len() > old_projection.len());
    println!(
        "coverage fixture: scanned=260 eligible=120 baseline_recall=0/120 compact_exposure={}/120 compact_envelope={} old_projection_exposure={} old_envelope={} correction_reserve={} elapsed_ms={}",
        wide.len(),
        bytes,
        old_projection.len(),
        old_bytes,
        selection::CORRECTION_MESSAGE_BYTES + 1,
        started.elapsed().as_millis()
    );
}
#[test]
fn byte_packing_preserves_pins_with_escaped_unicode_and_never_lies_about_partial_scans()
 {
    let mut request = request();
    request.target_count = 24;
    let mut evidence: Vec<_> = (1..=256)
        .map(|i| {
            let mut r = item(i, Some(1982), false).evidence;
            r.metadata.title = "界\"\\".repeat(60);
            r.metadata.summary = Some("\"\\\n\u{1}".repeat(400));
            r
        })
        .collect();
    request.pinned_media_ids =
        evidence[..24].iter().map(|r| r.metadata.media_id).collect();
    let mut coverage = DiscoveryCoverage::default();
    let bytes = fit_evidence(
        &request,
        &mut evidence,
        &[],
        &mut coverage,
        true,
        envelope,
    )
    .unwrap();
    assert!(
        request
            .pinned_media_ids
            .iter()
            .all(|id| evidence.iter().any(|e| e.metadata.media_id == *id))
    );
    assert!(!coverage.complete);
    assert!(bytes + selection::CORRECTION_MESSAGE_BYTES + 1 <= 65536);
}
