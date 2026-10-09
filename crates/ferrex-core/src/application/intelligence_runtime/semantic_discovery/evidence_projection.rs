//! Versioned lossless source tables and count-based stored-evidence pages.
//! These are transport representations, never context admission or pruning.
use super::*;

pub(super) const VERSION: u32 = 2;
pub(super) fn compact_sources(packet: &mut Value) {
    let Some(details) =
        packet.get_mut("details").and_then(Value::as_object_mut)
    else {
        return;
    };
    let Some(sources) = details.remove("research_sources") else {
        return;
    };
    let Some(sources) = sources.as_array() else {
        details.insert("research_sources".into(), sources);
        return;
    };
    let mut bindings = vec![];
    let mut urls = vec![];
    let mut rows = vec![];
    for source in sources {
        let url = source["url"].clone();
        let url_index =
            urls.iter().position(|v| v == &url).unwrap_or_else(|| {
                urls.push(url);
                urls.len() - 1
            });
        let mut binding = source.get("binding").cloned().unwrap_or(Value::Null);
        let source_hash = binding
            .as_object_mut()
            .and_then(|b| b.remove("source_hash"))
            .unwrap_or(Value::Null);
        let binding_index = bindings
            .iter()
            .position(|v| v == &binding)
            .unwrap_or_else(|| {
                bindings.push(binding);
                bindings.len() - 1
            });
        rows.push(json!([
            url_index,
            source["excerpt"],
            source["retrieved_at"],
            binding_index,
            source_hash
        ]));
    }
    details.insert("research_source_table".into(),json!({"version":VERSION,"columns":["url_index","excerpt","retrieved_at","binding_index","source_hash"],"urls":urls,"bindings":bindings,"rows":rows,"complete":true}));
}

fn slice_rows(value: &mut Value, offset: usize, limit: usize) -> Value {
    let Some(rows) = value.as_array_mut() else {
        return Value::Null;
    };
    let total = rows.len();
    let page = rows
        .iter()
        .skip(offset)
        .take(limit)
        .cloned()
        .collect::<Vec<_>>();
    let next = offset.saturating_add(page.len());
    *rows = page;
    json!({"offset":offset,"returned":rows.len(),"total":total,"next_offset":(next<total).then_some(next),"page_complete":offset==0 && next>=total})
}

pub(super) fn source_page<'a>(
    candidate: &'a EvaluatedCandidate,
    args: &Value,
) -> Vec<&'a DiscoveryResearchSource> {
    let offset = args["offset"].as_u64().unwrap_or(0) as usize;
    let limit = args["limit"].as_u64().unwrap_or(1).clamp(1, 4) as usize;
    candidate
        .evidence
        .details
        .iter()
        .flat_map(|d| &d.research_sources)
        .skip(offset)
        .take(limit)
        .collect()
}

pub(super) fn tool_packet(
    c: &EvaluatedCandidate,
    plan: &DiscoveryQueryPlan,
    tool: &str,
    args: &Value,
) -> Value {
    let mut packet = candidate_packet(c, plan);
    packet["read_contract_version"] = json!(VERSION);
    let offset = args["offset"].as_u64().unwrap_or(0) as usize;
    if tool == "candidate_details" {
        let limit = args["limit"].as_u64().unwrap_or(64).clamp(1, 64) as usize;
        let mut catalog =
            evidence_packet_for_plan(&c.evidence, &unresolved_plan(plan, c));
        // Source excerpts have their own explicit read contract and citation gate.
        if let Some(details) = catalog["details"].as_object_mut() {
            details.remove("research_source_table");
            details.remove("research_sources");
        }
        let mut pages = serde_json::Map::new();
        for (key, pointer) in [
            ("legacy_credits", "/details/credits"),
            ("cast", "/details/structured_metadata/cast/rows"),
            ("crew", "/details/structured_metadata/crew/rows"),
        ] {
            if let Some(value) = catalog.pointer_mut(pointer) {
                pages.insert(key.into(), slice_rows(value, offset, limit));
            }
        }
        catalog["evidence_projection"]["all_available_required_credit_records_included"] =
            json!(pages.values().all(|page| page["page_complete"] == true));
        packet["scoped_catalog_evidence"] = catalog;
        packet["catalog_pages"] = json!(pages);
        packet["page_scope"] = json!(
            "Catalog completeness markers describe stored coverage; page omission never establishes absence. Follow each next_offset with the same evidence_hash."
        );
    } else if tool == "candidate_evidence" {
        let sources = source_page(c, args);
        let total = c
            .evidence
            .details
            .iter()
            .map(|d| d.research_sources.len())
            .sum::<usize>();
        let next = offset.saturating_add(sources.len());
        packet["stored_sources"] = json!(sources);
        packet["source_page"] = json!({"offset":offset,"returned":sources.len(),"total":total,"next_offset":(next<total).then_some(next),"page_complete":offset==0 && next>=total});
    }
    packet
}

#[cfg(test)]
mod tests {
    use super::*;
    fn expand(packet: &Value) -> Value {
        let mut packet = packet.clone();
        let Some(table) = packet["details"]
            .as_object_mut()
            .and_then(|d| d.remove("research_source_table"))
        else {
            return packet;
        };
        let rows=table["rows"].as_array().unwrap().iter().map(|row| {
            let mut source=json!({"url":table["urls"][row[0].as_u64().unwrap() as usize],"excerpt":row[1],"retrieved_at":row[2]});
            let mut binding=table["bindings"][row[3].as_u64().unwrap() as usize].clone();
            if !binding.is_null() {binding["source_hash"]=row[4].clone();source["binding"]=binding;}
            source
        }).collect::<Vec<_>>();
        packet["details"]["research_sources"] = json!(rows);
        packet
    }
    #[test]
    fn source_tables_roundtrip_every_binding_excerpt_and_scope_without_touching_store()
     {
        let mut packet = json!({"identity":{"Movie":"identity"},"details":{"complete_credit_scopes":["movie"],"missing_information":["named gap"],"research_sources":[]}});
        for n in 0..4 {
            packet["details"]["research_sources"].as_array_mut().unwrap().push(json!({"url":"https://example.test/exact","excerpt":"完整 excerpt. ".repeat(10000),"retrieved_at":"2026-10-08T00:00:00Z","binding":{"version":1,"identity":{"Movie":"exact"},"applicable_targets":[{"Movie":"exact"}],"criteria":["performance"],"scope":["this role"],"recipe_revision":"v1:revision","source_hash":format!("hash{n}")}}));
        }
        let original = packet.clone();
        compact_sources(&mut packet);
        assert_eq!(
            packet["details"]["research_source_table"]["bindings"]
                .as_array()
                .unwrap()
                .len(),
            1
        );
        assert_eq!(expand(&packet), original);
        assert!(
            serde_json::to_vec(&packet).unwrap().len()
                < serde_json::to_vec(&original).unwrap().len()
        );
    }
    #[test]
    fn large_catalog_rows_remain_visible_and_pages_preserve_records_and_read_handles()
     {
        let (plan, item) =
            super::super::research_objective::tests::large_series();
        let (_, mut c) = super::super::tests::routing_fixture(true, 0.8, 0.9);
        c.evidence = item.evidence;
        c.evidence_hash = canonical_hash(&c.evidence).unwrap();
        for n in 0..9 {
            c.evidence.details.as_mut().unwrap().research_sources.push(DiscoveryResearchSource {url:format!("https://example.test/{n}"),excerpt:"Complete source text. ".repeat(10000),retrieved_at:chrono::Utc::now().to_rfc3339(),binding:Some(serde_json::from_value(json!({"version":1,"identity":c.evidence.metadata.media_id,"applicable_targets":[],"criteria":["quality"],"scope":["exact role"],"recipe_revision":"v1:revision","source_hash":format!("hash{n}")})).unwrap())});
        }
        c.evidence_hash = canonical_hash(&c.evidence).unwrap();
        let before = c.evidence_hash.clone();
        let compact = candidate_packet(&c, &plan);
        assert!(serde_json::to_vec(&compact).unwrap().len() < 8000);
        assert_eq!(compact["evidence"]["reference"], c.evidence.reference);
        assert_eq!(compact["stored_evidence_reference"], c.evidence.reference);
        assert_eq!(compact["evidence_hash"], c.evidence_hash);
        assert_eq!(compact["source_count"], 9);
        for hidden in ["evidence_handles", "stored_sources", "research_sources"]
        {
            assert!(
                compact.get(hidden).is_none(),
                "Overview must not carry per-source records or handles"
            );
        }
        assert!(!compact.to_string().contains("Complete source text."));
        let roles = compact["relevant_credits"].as_array().unwrap();
        assert_eq!(
            roles.len(),
            3,
            "Different credit kind and scope remain separate facts"
        );
        assert_eq!(
            roles
                .iter()
                .map(|role| role["record_count"].as_u64().unwrap())
                .sum::<u64>(),
            402
        );
        let repeated = roles
            .iter()
            .find(|role| role["record_count"] == 400)
            .unwrap();
        assert_eq!(repeated["distinct_stored_episode_count"], 400);
        assert_eq!(repeated["scope"], "guest_star");
        assert_eq!(repeated["kind"], "cast");
        assert_eq!(repeated["character"], "Dramatic witness");
        let batch = stored_candidate_batch_packet(&c, &plan);
        assert_eq!(batch["stored_evidence_complete"], true);
        let expanded = expand(
            &json!({"details":{"research_source_table":batch["stored_source_table"]}}),
        );
        assert_eq!(
            expanded["details"]["research_sources"],
            json!(c.evidence.details.as_ref().unwrap().research_sources),
            "One batch preserves all nine complete excerpts and exact bindings"
        );
        let batch_credit_count:usize = ["cast","crew"].iter().map(|kind|batch["scoped_catalog_evidence"]["details"]["structured_metadata"][kind]["rows"].as_array().unwrap().len()).sum();
        assert_eq!(
            batch_credit_count, 3002,
            "Single read exposes all scoped credit records, including all402 relevant records, without64-record paging"
        );
        assert_eq!(
            batch["scoped_catalog_evidence"]["evidence_projection"]["all_available_required_credit_records_included"],
            true
        );
        assert_eq!(
            evidence_packet_for_plan(&c.evidence, &plan)["evidence_projection"]
                ["all_available_required_credit_records_included"],
            true
        );
        let mut count = 0;
        for offset in (0..3002).step_by(64) {
            let page = tool_packet(
                &c,
                &plan,
                "candidate_details",
                &json!({"offset":offset,"limit":64}),
            );
            for kind in ["cast", "crew"] {
                count+=page["scoped_catalog_evidence"]["details"]["structured_metadata"][kind]["rows"].as_array().unwrap().len();
            }
            assert!(page.get("stored_sources").is_none());
            assert_eq!(
                page["scoped_catalog_evidence"]["evidence_projection"]["all_available_required_credit_records_included"],
                false
            );
        }
        assert_eq!(count, 3002);
        let page = tool_packet(
            &c,
            &plan,
            "candidate_evidence",
            &json!({"offset":1,"limit":1}),
        );
        assert_eq!(page["stored_sources"].as_array().unwrap().len(), 1);
        assert_eq!(
            page["stored_sources"][0]["binding"]["source_hash"],
            "hash1"
        );
        assert_eq!(page["source_page"]["next_offset"], 2);
        assert!(
            page["stored_sources"][0]["excerpt"].as_str().unwrap().len()
                > 96 * 1024,
            "complete individual excerpt reaches provider instead of empty packet"
        );
        assert_eq!(
            source_page(&c, &json!({"offset":1,"limit":1}))[0]
                .binding
                .as_ref()
                .unwrap()
                .source_hash,
            "hash1"
        );
        assert_eq!(canonical_hash(&c.evidence).unwrap(), before);
    }
    #[test]
    #[ignore = "requires explicitly supplied private frozen capture manifest"]
    fn captured_context_projection_replay() {
        let path = std::env::var("FERREX_CONTEXT_REPLAY_MANIFEST")
            .expect("private manifest required");
        let manifest: Value =
            serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
        let mut report = vec![];
        for entry in manifest["entries"].as_array().unwrap() {
            let bytes = std::fs::read(entry["path"].as_str().unwrap()).unwrap();
            use sha2::Digest;
            assert_eq!(
                hex::encode(sha2::Sha256::digest(&bytes)),
                entry["sha256"]
            );
            let value: Value = serde_json::from_slice(&bytes).unwrap();
            let classification =
                entry["kind"] == "recorded_pre_adapter_request";
            let mut state = if classification {
                value["state"].clone()
            } else {
                value["scoped_catalog_evidence"].clone()
            };
            let original = state.clone();
            compact_sources(&mut state);
            assert_eq!(expand(&state), original);
            let body_bytes = if classification {
                let mut request: DiscoveryClassificationRequest =
                    serde_json::from_value(value.clone()).unwrap();
                request.state = state.clone();
                request.rubric_revision = "ferrex_semantic_noul_v2".into();
                let prepared =
                    crate::infra::prepare_classification(request).unwrap();
                Some(serde_json::to_vec(prepared.body()).unwrap().len())
            } else {
                None
            };
            report.push(json!({"kind":entry["kind"],"source_sha256":entry["sha256"],"original_state_bytes":serde_json::to_vec(&original).unwrap().len(),"projected_state_bytes":serde_json::to_vec(&state).unwrap().len(),"prepared_body_bytes":body_bytes,"lossless_roundtrip":true,"network_dispatched":false}));
        }
        assert_eq!(report.len(), 5);
        let output = std::env::var("FERREX_CONTEXT_REPLAY_REPORT")
            .expect("private report destination required");
        use std::io::Write;
        use std::os::unix::fs::OpenOptionsExt;
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(output)
            .unwrap();
        file.write_all(
            serde_json::to_string_pretty(&report).unwrap().as_bytes(),
        )
        .unwrap();
    }
}
