use super::*;

/// The existing persisted envelope written by DiscoveryRule::to_request. Typed
/// identities stay in the rule/request; only server-bound aliases reach the model.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ExecutableIntent {
    original_intent: String,
    semantic_steering: Vec<DiscoverySteering>,
}

/// The wire packet is unchanged. Only validated, authorized structured steps
/// contribute to fresh planning obligations, including saved-policy discovery.
#[derive(serde::Serialize)]
#[serde(transparent)]
pub(super) struct BoundIntent {
    packet: Value,
    #[serde(skip)]
    pub(super) steering_count: usize,
}

pub(super) fn model_intent(
    request: &DiscoveryRequest,
    references: &[DiscoveryEvidence],
) -> Result<BoundIntent> {
    let value = serde_json::from_str::<Value>(&request.prompt).ok();
    let Some(value) = value.filter(|value| {
        value.get("original_intent").is_some()
            && value.get("semantic_steering").is_some()
    }) else {
        return Ok(BoundIntent {
            packet: Value::String(request.prompt.clone()),
            steering_count: 0,
        });
    };
    let intent: ExecutableIntent = serde_json::from_value(value)
        .map_err(|_| invalid("Invalid structured discovery intent"))?;
    if intent.semantic_steering.len() > 8 {
        return Err(invalid("Too many discovery steering steps"));
    }
    let steering = intent
        .semantic_steering
        .iter()
        .map(|step| {
            if step.instruction.trim().is_empty()
                || step.instruction.len() > 512
            {
                return Err(invalid("Invalid discovery steering instruction"));
            }
            let (kind, id, quality) = match &step.target {
                DiscoveryRefinementTarget::Results => {
                    return Ok(json!({"target":{"kind":"results"},"instruction":step.instruction}));
                }
                DiscoveryRefinementTarget::Title { media_id } => {
                    ("title", media_id, None)
                }
                DiscoveryRefinementTarget::Quality { media_id, quality } => {
                    if quality.trim().is_empty() || quality.len() > 160 {
                        return Err(invalid("Invalid discovery steering quality"));
                    }
                    ("quality", media_id, Some(quality))
                }
            };
            // A client-written JSON prompt cannot add arbitrary evidence access.
            let reference = references
                .iter()
                .find(|e| {
                    request.reference_media_ids.contains(id)
                        && e.metadata.media_id == *id
                })
                .ok_or_else(|| invalid("Steering target has no authorized reference evidence"))?;
            let mut target = json!({
                "kind":kind,
                "evidence_reference":reference.reference,
                "title":bounded(&reference.metadata.title,120),
            });
            if let Some(quality) = quality {
                target["quality"] = json!(quality);
            }
            Ok(json!({"target":target,"instruction":step.instruction}))
        })
        .collect::<Result<Vec<_>>>()?;
    Ok(BoundIntent {
        steering_count: steering.len(),
        packet: json!({"original_intent":intent.original_intent,"semantic_steering":steering}),
    })
}

/// Resolve explicit references before interpreting intent, including rules loaded
/// from a live policy without an interactive refinement context. Excluded titles
/// remain reference context and never gain candidate eligibility through binding.
pub(super) async fn explicit_references(
    run: &PreparedDiscoveryRun,
) -> Result<Vec<DiscoveryEvidence>> {
    if run.request.reference_media_ids.is_empty() {
        return Ok(Vec::new());
    }
    let current = run
        .repository
        .evidence_for_ids(
            &run.corpus,
            &run.request.library_ids,
            &run.request.reference_media_ids,
            run.request.use_watch_history,
        )
        .await?;
    let mut references: Vec<DiscoveryEvidence> = Vec::new();
    for id in &run.request.reference_media_ids {
        if references.iter().any(|e| e.metadata.media_id == *id) {
            continue;
        }
        let mut evidence = current.iter()
            .find(|item| item.evidence.metadata.media_id == *id)
            .ok_or_else(|| invalid("A requested reference is unavailable or outside the authorized corpus"))?
            .evidence.clone();
        evidence.reference =
            format!("R{}.{}", run.run_id, references.len() + 1);
        references.push(evidence);
    }
    Ok(references)
}

/// Intent now discloses bounded reference evidence too. Fence that evidence on
/// every dispatch/correction, also for background refreshes with no parent run.
pub(super) async fn revalidate_references(
    run: &PreparedDiscoveryRun,
    references: &[DiscoveryEvidence],
) -> Result<()> {
    if references.is_empty() {
        return Ok(());
    }
    let ids: Vec<_> = references.iter().map(|e| e.metadata.media_id).collect();
    let current = run
        .repository
        .evidence_for_ids(
            &run.corpus,
            &run.request.library_ids,
            &ids,
            run.request.use_watch_history,
        )
        .await?;
    if references.iter().any(|original| {
        !current.iter().any(|item| {
            let evidence = &item.evidence;
            evidence.metadata.media_id == original.metadata.media_id
                && evidence.library_id == original.library_id
                && evidence.metadata_hash == original.metadata_hash
                && evidence.watch_context == original.watch_context
        })
    }) {
        return Err(MediaError::Conflict(
            "Discovery reference evidence changed; prepare again".into(),
        ));
    }
    Ok(())
}
