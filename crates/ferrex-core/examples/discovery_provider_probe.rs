//! Bounded frozen-evidence probe. No paid work occurs without an explicit input
//! manifest and the same enabled server configuration/ledger used by Discover.
//!
//! Run: discovery_provider_probe MANIFEST.json NEW_RESULTS.jsonl
//! The manifest contains `version:1` and at most 32 `actions`. Each action is
//! `{ "label":"...", "type":"classify|chat|research", "request":{...} }`,
//! using the exported provider DTO. Labels should distinguish held-out queries,
//! Jev-on/off frozen packets and Super/Astra profiles. The harness does not claim
//! authorization, catalog coverage, native acceptance, or human taste quality.

use std::{
    fs::{File, OpenOptions},
    io::Write,
    path::Path,
    time::{Duration, Instant},
};

use ferrex_core::{
    domain::intelligence::IntelligenceProviderRequestOptions,
    infra::intelligence::{
        DiscoveryChatTurnRequest, DiscoveryClassificationRequest,
        DiscoveryReliabilityProvider, DiscoveryResearchRequest,
    },
};
use serde::Deserialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

#[derive(Deserialize)]
struct Manifest {
    version: u32,
    actions: Vec<Action>,
    /// Offline previews containing scripted judgments must never be dispatched.
    #[serde(default)]
    dispatch_blocked: bool,
}

#[derive(Deserialize)]
struct Action {
    label: String,
    #[serde(flatten)]
    operation: Operation,
}

#[derive(Deserialize, serde::Serialize)]
#[serde(tag = "type", content = "request", rename_all = "snake_case")]
enum Operation {
    Classify(DiscoveryClassificationRequest),
    Chat(DiscoveryChatTurnRequest),
    Research(DiscoveryResearchRequest),
}

fn canonical_value(value: Value) -> Value {
    match value {
        Value::Object(object) => {
            let sorted: std::collections::BTreeMap<_, _> = object
                .into_iter()
                .map(|(key, value)| (key, canonical_value(value)))
                .collect();
            Value::Object(sorted.into_iter().collect())
        }
        Value::Array(values) => {
            Value::Array(values.into_iter().map(canonical_value).collect())
        }
        value => value,
    }
}

fn record(
    file: &mut File,
    value: Value,
) -> Result<(), Box<dyn std::error::Error>> {
    serde_json::to_writer(&mut *file, &value)?;
    file.write_all(b"\n")?;
    file.sync_all()?;
    Ok(())
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let arguments: Vec<_> = std::env::args().skip(1).collect();
    let validate_only =
        arguments.len() == 3 && arguments[2] == "--validate-only";
    if (arguments.len() != 2 && !validate_only)
        || !Path::new(&arguments[0]).is_absolute()
        || !Path::new(&arguments[1]).is_absolute()
    {
        return Err("provide absolute manifest and new result paths".into());
    }
    let bytes = std::fs::read(&arguments[0])?;
    if bytes.len() > 2 * 1024 * 1024 {
        return Err("probe manifest exceeds 2 MiB".into());
    }
    let manifest: Manifest = serde_json::from_slice(&bytes)?;
    if manifest.version != 1
        || (manifest.dispatch_blocked && !validate_only)
        || manifest.actions.is_empty()
        || manifest.actions.len() > 32
        || manifest
            .actions
            .iter()
            .any(|a| a.label.is_empty() || a.label.len() > 128)
    {
        return Err(
            "probe requires version 1 and one to 32 bounded labeled actions"
                .into(),
        );
    }
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut output = options.open(&arguments[1])?;
    let manifest_sha256 = hex::encode(Sha256::digest(&bytes));
    if validate_only {
        for action in manifest.actions {
            let action_sha256 =
                hex::encode(Sha256::digest(serde_json::to_vec(
                    &canonical_value(serde_json::to_value(&action.operation)?),
                )?));
            record(
                &mut output,
                json!({"type":"probe_manifest_validation","label":action.label,
                "manifest_sha256":manifest_sha256,"action_sha256":action_sha256,"dispatch_blocked":manifest.dispatch_blocked}),
            )?;
        }
        return Ok(());
    }
    let provider = DiscoveryReliabilityProvider::from_env()?
        .ok_or("discovery reliability experiment is not enabled")?;
    record(
        &mut output,
        json!({"type":"probe_start","version":1,"recorded_at":chrono::Utc::now().to_rfc3339(),"manifest_sha256":manifest_sha256,
        "action_count":manifest.actions.len(),"budget":provider.budget_snapshot()?}),
    )?;
    for action in manifest.actions {
        let action_sha256 = hex::encode(Sha256::digest(serde_json::to_vec(
            &canonical_value(serde_json::to_value(&action.operation)?),
        )?));
        let started = Instant::now();
        let options = IntelligenceProviderRequestOptions {
            timeout: Some(Duration::from_secs(90)),
            max_retries: Some(0),
            cancellation_token: None,
        };
        let result = match action.operation {
            Operation::Classify(request) => {
                provider.classify(request, options).await.map(|r| {
                    serde_json::to_value(r).expect("provider DTO serializes")
                })
            }
            Operation::Chat(request) => provider
                .complete_chat_turn(request, options)
                .await
                .map(|r| {
                    serde_json::to_value(r).expect("provider DTO serializes")
                }),
            Operation::Research(request) => {
                provider.research(request, options).await.map(|r| {
                    serde_json::to_value(r).expect("provider DTO serializes")
                })
            }
        };
        let budget = provider.budget_snapshot()?;
        let (response, error) = match result {
            Ok(value) => (Some(value), None),
            Err(error) => (None, Some(error.to_string())),
        };
        record(
            &mut output,
            json!({"type":"probe_result","label":action.label,"recorded_at":chrono::Utc::now().to_rfc3339(),"manifest_sha256":manifest_sha256,"action_sha256":action_sha256,"latency_ms":started.elapsed().as_millis(),
            "response":response,"error":error,"budget":budget}),
        )?;
        if budget.stopped_reason.is_some() || budget.remaining_microusd == 0 {
            break;
        }
    }
    record(
        &mut output,
        json!({"type":"probe_end","recorded_at":chrono::Utc::now().to_rfc3339(),"manifest_sha256":manifest_sha256,"budget":provider.budget_snapshot()?}),
    )?;
    Ok(())
}
