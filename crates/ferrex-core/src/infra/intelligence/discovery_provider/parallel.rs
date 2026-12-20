//! Direct, independently funded Parallel Search. Never retries a paid POST.
use super::{
    DiscoveryResearchRequest, DiscoveryResearchResponse,
    DiscoverySourceExcerpt, invalid, not_configured,
};
use crate::domain::intelligence::{
    IntelligenceProviderRequestOptions, IntelligenceProviderResult,
};
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::{
    collections::BTreeMap,
    fs::{self, File, OpenOptions},
    io::Write,
    path::PathBuf,
};

const REQUEST_MICROUSD: u64 = 1_000;
const SEARCH_MODE: SearchMode = SearchMode::Turbo;
#[derive(Clone, Copy, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum SearchMode {
    Fast,
    Turbo,
}
impl SearchMode {
    fn snapshot(self) -> &'static str {
        match self {
            Self::Fast => "parallel-search-fast-v1",
            Self::Turbo => "parallel-search-turbo-v1",
        }
    }
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Ledger {
    version: u32,
    provider: String,
    cap_microusd: u64,
    attempts: BTreeMap<String, Attempt>,
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Attempt {
    // Version-1 entries written before mode provenance always dispatched fast.
    // Absence retains that history; it never authorizes a new dispatch.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    mode: Option<SearchMode>,
    operation: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    operation_limit: Option<usize>,
    reserved_microusd: u64,
    // None is deliberately retained after crashes, timeouts or uncertain errors.
    completed_search_id: Option<String>,
    response: Option<serde_json::Value>,
}
struct Config {
    key: String,
    ledger: PathBuf,
    cap: u64,
    endpoint: String,
}
pub(super) fn enabled() -> bool {
    std::env::var("FERREX_DISCOVERY_PARALLEL_ENABLED")
        .is_ok_and(|v| v == "true" || v == "1")
}
impl Config {
    fn from_env() -> IntelligenceProviderResult<Self> {
        if !enabled() {
            return Err(not_configured(
                "Parallel search is disabled; independent configuration and funding are required",
            ));
        }
        let required = |name| {
            std::env::var(name).map_err(|_| {
                not_configured("Parallel search configuration is incomplete")
            })
        };
        let key = fs::read_to_string(required(
            "FERREX_DISCOVERY_PARALLEL_API_KEY_FILE",
        )?)
        .map_err(|_| {
            not_configured("Parallel credential file is unavailable")
        })?;
        let ledger =
            PathBuf::from(required("FERREX_DISCOVERY_PARALLEL_LEDGER")?);
        let cap = required("FERREX_DISCOVERY_PARALLEL_LIMIT_MICROUSD")?
            .parse::<u64>()
            .map_err(|_| invalid("Invalid independent Parallel funding cap"))?;
        if key.trim().is_empty()
            || !ledger.is_absolute()
            || cap < REQUEST_MICROUSD
        {
            return Err(invalid("Invalid independent Parallel configuration"));
        }
        Ok(Self {
            key,
            ledger,
            cap,
            endpoint: "https://api.parallel.ai/v1/search".into(),
        })
    }
    fn update(
        &self,
        action: impl FnOnce(&mut Ledger) -> IntelligenceProviderResult<()>,
    ) -> IntelligenceProviderResult<()> {
        let parent = self
            .ledger
            .parent()
            .ok_or_else(|| invalid("Invalid Parallel ledger path"))?;
        fs::create_dir_all(parent)
            .map_err(|_| invalid("Parallel ledger directory unavailable"))?;
        let lock = OpenOptions::new()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .open(self.ledger.with_extension("lock"))
            .map_err(|_| invalid("Parallel ledger lock unavailable"))?;
        lock.lock()
            .map_err(|_| invalid("Parallel ledger lock failed"))?;
        let mut ledger = match fs::read(&self.ledger) {
            Ok(bytes) => serde_json::from_slice::<Ledger>(&bytes)
                .map_err(|_| invalid("Incompatible Parallel ledger"))?,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ledger {
                version: 1,
                // Stable funding bucket, not the current request mode. Renaming
                // it would discard existing charges or reject the live ledger.
                provider: "parallel-fast-v1".into(),
                cap_microusd: self.cap,
                attempts: BTreeMap::new(),
            },
            Err(_) => return Err(invalid("Parallel ledger unavailable")),
        };
        if ledger.version != 1 || ledger.provider != "parallel-fast-v1" {
            return Err(invalid(
                "Parallel funding ledger configuration changed; explicit reconciliation required",
            ));
        }
        ledger.cap_microusd = self.cap; // explicit operator configuration; prior charges survive
        action(&mut ledger)?;
        let temporary = self
            .ledger
            .with_extension(format!("{}.tmp", uuid::Uuid::now_v7()));
        let mut file = OpenOptions::new()
            .create_new(true)
            .write(true)
            .open(&temporary)
            .map_err(|_| invalid("Parallel ledger write unavailable"))?;
        file.write_all(
            &serde_json::to_vec(&ledger)
                .map_err(|_| invalid("Parallel ledger encoding failed"))?,
        )
        .and_then(|_| file.sync_all())
        .map_err(|_| invalid("Parallel ledger write failed"))?;
        fs::rename(&temporary, &self.ledger)
            .and_then(|_| File::open(parent)?.sync_all())
            .map_err(|_| invalid("Parallel ledger commit failed"))?;
        Ok(())
    }
    fn cached(
        &self,
        binding: &str,
    ) -> IntelligenceProviderResult<Option<(SearchMode, serde_json::Value)>>
    {
        let mut cached = None;
        self.update(|ledger| {
            cached = ledger
                .attempts
                .get(binding)
                .and_then(|e| {
                    e.response.clone().map(|stored| {
                        (e.mode.unwrap_or(SearchMode::Fast), stored)
                    })
                })
                .filter(|(_, stored)| {
                    stored["retrieved_at"]
                        .as_str()
                        .and_then(|s| {
                            chrono::DateTime::parse_from_rfc3339(s).ok()
                        })
                        .is_some_and(|at| {
                            at >= chrono::Utc::now()
                                - chrono::Duration::days(30)
                                && at
                                    <= chrono::Utc::now()
                                        + chrono::Duration::minutes(5)
                        })
                });
            Ok(())
        })?;
        Ok(cached)
    }
    #[cfg(test)]
    fn reserve(
        &self,
        binding: &str,
        operation: &str,
    ) -> IntelligenceProviderResult<()> {
        self.reserve_with_limit(binding, operation, 64)
    }
    fn reserve_with_limit(
        &self,
        binding: &str,
        operation: &str,
        limit: usize,
    ) -> IntelligenceProviderResult<()> {
        if limit > 64 {
            return Err(invalid("Invalid Parallel operation policy"));
        }
        self.update(|ledger| {
            if ledger.attempts.contains_key(binding) {
                return Err(invalid("Parallel exact-bound search already attempted; uncertain outcomes cannot be retried"));
            }
            let effective_limit = ledger.attempts.values().filter(|a| a.operation == operation).filter_map(|a| a.operation_limit).min().unwrap_or(limit).min(limit);
            if ledger.attempts.values().filter(|a| a.operation == operation).count() >= effective_limit {
                return Err(invalid("Parallel operation dispatch limit reached"));
            }
            let used = ledger.attempts.values().try_fold(0u64, |sum, a| sum.checked_add(a.reserved_microusd))
                .ok_or_else(|| invalid("Parallel accounting overflow"))?;
            if used.checked_add(REQUEST_MICROUSD).is_none_or(|sum| sum > ledger.cap_microusd) {
                return Err(not_configured("Independent Parallel funding cap exhausted"));
            }
            ledger.attempts.insert(binding.into(), Attempt { mode: Some(SEARCH_MODE), operation: operation.into(), operation_limit: Some(effective_limit), reserved_microusd: REQUEST_MICROUSD, completed_search_id: None, response: None });
            Ok(())
        })
    }
}
#[derive(Deserialize)]
struct SearchResponse {
    search_id: String,
    results: Vec<SearchResult>,
}
#[derive(Deserialize)]
struct SearchResult {
    url: String,
    excerpts: Vec<String>,
}

/// Shared producer/adapter preflight. Provider character limits supplement our
/// existing byte bounds; validation must precede all attempt/reservation claims.
pub(crate) fn validate_search_input(
    objective: &str,
    queries: &[String],
) -> IntelligenceProviderResult<()> {
    if objective.trim().is_empty()
        || objective.len() > 16_000
        || objective.chars().count() > 5_000
    {
        return Err(invalid(
            "Parallel requires bounded criterion-specific recipes (5000 characters, 16000 bytes)",
        ));
    }
    if queries.is_empty()
        || queries.len() > 3
        || queries.iter().any(|q| {
            q.trim().is_empty() || q.len() > 1024 || q.chars().count() > 200
        })
    {
        return Err(invalid(
            "Parallel requires 1–3 exact-candidate queries of at most 200 characters",
        ));
    }
    Ok(())
}

#[cfg(test)]
pub(crate) async fn loopback_search(
    request: DiscoveryResearchRequest,
    endpoint: String,
    ledger: PathBuf,
) -> IntelligenceProviderResult<DiscoveryResearchResponse> {
    search_with_config(
        Config {
            key: "fixture-key".into(),
            ledger,
            cap: 1000,
            endpoint,
        },
        request,
        Default::default(),
    )
    .await
}

pub async fn search(
    request: DiscoveryResearchRequest,
    options: IntelligenceProviderRequestOptions,
) -> IntelligenceProviderResult<DiscoveryResearchResponse> {
    search_with_config(Config::from_env()?, request, options).await
}
async fn search_with_config(
    config: Config,
    request: DiscoveryResearchRequest,
    options: IntelligenceProviderRequestOptions,
) -> IntelligenceProviderResult<DiscoveryResearchResponse> {
    let binding = request.state["binding_hash"]
        .as_str()
        .filter(|binding| {
            // canonical_hash emits v1:<lowercase SHA256>. Validate the digest
            // without stripping the version from the durable ledger/cache key.
            binding.strip_prefix("v1:").is_some_and(|digest| {
                digest.len() == 64
                    && digest.bytes().all(|byte| {
                        byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte)
                    })
            })
        })
        .ok_or_else(|| {
            invalid("Parallel requires an exact versioned evidence binding")
        })?;
    let operation = request.state["operation_id"]
        .as_str()
        .ok_or_else(|| invalid("Parallel requires an operation bound"))?;
    let objective = request.state["objective"]
        .as_str()
        .ok_or_else(|| invalid("Parallel requires an objective"))?;
    let queries: Vec<String> =
        serde_json::from_value(request.state["search_queries"].clone())
            .map_err(|_| invalid("Parallel requires search queries"))?;
    validate_search_input(objective, &queries)?;
    let client = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(
            options
                .timeout
                .unwrap_or(std::time::Duration::from_secs(30)),
        )
        .build()
        .map_err(|_| invalid("Parallel client unavailable"))?;
    let cancel = options.cancellation_token.unwrap_or_default();
    if cancel.is_cancelled() {
        return Err(invalid("Parallel search cancelled before reservation"));
    }
    let cached = config.cached(binding)?;
    let was_cached = cached.is_some();
    let (mode, stored) = if let Some(cached) = cached {
        cached
    } else {
        if request.state["cache_only"].as_bool() == Some(true) {
            return Err(not_configured(
                "Prior Parallel outcome has no recoverable response; no retry is authorized",
            ));
        }
        let limit = match request.state.get("operation_search_limit") {
            None => 64,
            Some(value) => {
                value.as_u64().filter(|v| *v <= 64).ok_or_else(|| {
                    invalid("Invalid Parallel operation policy")
                })? as usize
            }
        };
        config.reserve_with_limit(binding, operation, limit)?;
        if cancel.is_cancelled() {
            return Err(invalid(
                "Parallel search cancelled; reservation retained",
            ));
        }
        let dispatch = async {
            let mut response = client.post(&config.endpoint)
                .header("x-api-key",config.key.trim())
                .json(&json!({"mode":SEARCH_MODE,"objective":objective,"search_queries":queries,"max_chars_total":8000}))
                .send().await.map_err(|_| invalid("Parallel outcome unknown; charge remains reserved and request will not be retried"))?;
            if !response.status().is_success() {
                return Err(not_configured(&format!(
                    "Parallel search HTTP {}; charge remains reserved",
                    response.status().as_u16()
                )));
            }
            let mut bytes = Vec::new();
            while let Some(chunk) = response.chunk().await.map_err(|_| {
                invalid("Parallel response incomplete; charge remains reserved")
            })? {
                if bytes.len() + chunk.len() > 128 * 1024 {
                    return Err(invalid(
                        "Parallel response exceeds byte bound",
                    ));
                }
                bytes.extend_from_slice(&chunk);
            }
            let value: serde_json::Value = serde_json::from_slice(&bytes)
                .map_err(|_| {
                    invalid(
                        "Malformed Parallel response; charge remains reserved",
                    )
                })?;
            let parsed: SearchResponse = serde_json::from_value(value.clone())
                .map_err(|_| invalid("Invalid Parallel source contract"))?;
            if parsed.search_id.is_empty() || parsed.results.len() > 10 {
                return Err(invalid(
                    "Parallel response exceeds funded default contract; reconciliation required",
                ));
            }
            let stored = json!({"retrieved_at":chrono::Utc::now().to_rfc3339(),"response":value});
            config.update(|ledger| {
                let entry = ledger
                    .attempts
                    .get_mut(binding)
                    .ok_or_else(|| invalid("Parallel reservation missing"))?;
                entry.completed_search_id = Some(parsed.search_id);
                entry.response = Some(stored.clone());
                Ok(())
            })?;
            Ok(stored)
        };
        tokio::select! { biased;
            _ = cancel.cancelled() => return Err(invalid("Parallel search cancelled; charge remains reserved")),
            result = dispatch => (SEARCH_MODE,result?),
        }
    };
    let result: SearchResponse =
        serde_json::from_value(stored["response"].clone())
            .map_err(|_| invalid("Incompatible cached Parallel response"))?;
    let retrieved_at = stored["retrieved_at"]
        .as_str()
        .ok_or_else(|| invalid("Parallel cache missing retrieval age"))?
        .to_owned();
    let mut remaining = 8000usize;
    let sources = result
        .results
        .into_iter()
        .filter_map(|result| {
            let url = reqwest::Url::parse(&result.url).ok()?;
            if !matches!(url.scheme(), "http" | "https") || remaining == 0 {
                return None;
            }
            let excerpt = result
                .excerpts
                .join("\n")
                .chars()
                .take(remaining)
                .collect::<String>();
            remaining = remaining.saturating_sub(excerpt.chars().count());
            (!excerpt.is_empty()).then_some(DiscoverySourceExcerpt {
                url: result.url,
                excerpt,
                retrieved_at: retrieved_at.clone(),
            })
        })
        .collect();
    Ok(DiscoveryResearchResponse {
        identity: request.identity,
        evidence_hash: request.evidence_hash,
        sources,
        model_snapshot: mode.snapshot().into(),
        cached: was_cached,
        usage: json!({"provider":"parallel","mode":mode,"search_id":result.search_id,"reserved_microusd":REQUEST_MICROUSD,"actual_cost_known":false,"remote_balance_known":false,"provider_usage":stored["response"]["usage"]}),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    fn config(dir: &std::path::Path, endpoint: &str, cap: u64) -> Config {
        Config {
            key: "fixture-key".into(),
            ledger: dir.join("parallel.json"),
            cap,
            endpoint: endpoint.into(),
        }
    }
    fn request(binding: &str) -> DiscoveryResearchRequest {
        DiscoveryResearchRequest {
            identity: "exact-work".into(),
            evidence_hash: crate::application::lab_selection::canonical_hash(
                &json!({"identity":"exact-work","catalog":"fixture"}),
            )
            .unwrap(),
            criteria: vec![],
            state: json!({"binding_hash":binding,"operation_id":"operation","objective":"Specific production evidence for exact work","search_queries":["exact work production"]}),
        }
    }
    #[test]
    fn operation_policy_survives_restart_and_unknown_reservations() {
        let dir = tempfile::tempdir().unwrap();
        let first = config(dir.path(), "http://127.0.0.1:1", 100000);
        first.reserve_with_limit("general", "operation", 2).unwrap();
        first
            .reserve_with_limit("candidate", "operation", 2)
            .unwrap();
        let restored = config(dir.path(), "http://127.0.0.1:1", 100000);
        assert!(
            restored
                .reserve_with_limit("extra", "operation", 64)
                .is_err()
        );
        assert!(
            restored
                .reserve_with_limit("candidate", "another-operation", 64)
                .is_err()
        );
        assert!(
            restored
                .reserve_with_limit("disabled", "disabled-operation", 0)
                .is_err()
        );
        let ledger: Ledger = serde_json::from_slice(
            &std::fs::read(dir.path().join("parallel.json")).unwrap(),
        )
        .unwrap();
        assert_eq!(ledger.attempts.len(), 2);
        assert!(
            ledger
                .attempts
                .values()
                .all(|a| a.response.is_none() && a.reserved_microusd == 1000)
        );
    }
    #[tokio::test]
    async fn canonical_runtime_binding_reaches_direct_turbo_search_and_is_preserved_on_replay()
     {
        let dir = tempfile::tempdir().unwrap();
        let listener =
            tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let endpoint =
            format!("http://{}/v1/search", listener.local_addr().unwrap());
        let server = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut bytes = vec![0; 16384];
            let n = socket.read(&mut bytes).await.unwrap();
            let text = String::from_utf8(bytes[..n].to_vec()).unwrap();
            assert!(text.starts_with("POST /v1/search"));
            assert!(text.contains("x-api-key: fixture-key"));
            let body: serde_json::Value =
                serde_json::from_str(text.split("\r\n\r\n").nth(1).unwrap())
                    .unwrap();
            assert_eq!(body["mode"], "turbo");
            assert_eq!(body["max_chars_total"], 8000);
            assert!(body.get("max_results").is_none());
            let body=json!({"search_id":"search_fixture","results":[{"url":"https://example.test/source","excerpts":["Exact production evidence"]}],"usage":[{"name":"sku_search","count":1}]}).to_string();
            socket.write_all(format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",body.len(),body).as_bytes()).await.unwrap();
        });
        let binding = crate::application::lab_selection::canonical_hash(&json!({
            "plan_revision":"fixture-plan", "identity":"exact-work", "recipe_revision":1
        })).unwrap();
        let result = search_with_config(
            config(dir.path(), &endpoint, 1000),
            request(&binding),
            Default::default(),
        )
        .await
        .unwrap();
        server.await.unwrap();
        assert_eq!(result.sources.len(), 1);
        assert!(!result.cached);
        assert_eq!(result.model_snapshot, "parallel-search-turbo-v1");
        assert_eq!(result.usage["mode"], "turbo");
        let cached = search_with_config(
            config(dir.path(), &endpoint, 2000),
            request(&binding),
            Default::default(),
        )
        .await
        .unwrap();
        assert!(cached.cached);
        assert_eq!(cached.model_snapshot, "parallel-search-turbo-v1");
        assert_eq!(cached.usage["mode"], "turbo");
        assert_eq!(cached.sources, result.sources);
        let ledger: Ledger = serde_json::from_slice(
            &fs::read(dir.path().join("parallel.json")).unwrap(),
        )
        .unwrap();
        assert_eq!(ledger.cap_microusd, 2000);
        assert_eq!(ledger.attempts.len(), 1);
        assert!(ledger.attempts.contains_key(&binding));
        assert!(
            !ledger
                .attempts
                .contains_key(binding.strip_prefix("v1:").unwrap())
        );
        assert_eq!(ledger.attempts[&binding].reserved_microusd, 1000);
        assert_eq!(cached.usage["actual_cost_known"], false);
    }
    #[test]
    fn independent_funding_unknown_outcomes_expiry_and_dispatch_cap_survive_restart()
     {
        let dir = tempfile::tempdir().unwrap();
        let c = config(dir.path(), "http://127.0.0.1:1", 65000);
        for i in 0..64 {
            c.reserve(&format!("b{i}"), "operation").unwrap();
        }
        assert!(c.reserve("overflow", "operation").is_err());
        assert!(c.reserve("b0", "different-operation").is_err());
        assert!(
            config(dir.path(), "", 64000)
                .reserve("new", "next")
                .is_err()
        );
        config(dir.path(), "", 65000)
            .reserve("new", "next")
            .unwrap();
        c.update(|l| {
            l.attempts.get_mut("b0").unwrap().response = Some(
                json!({"retrieved_at":"2000-01-01T00:00:00Z","response":{}}),
            );
            Ok(())
        })
        .unwrap();
        assert!(c.cached("b0").unwrap().is_none());
        assert!(c.reserve("b0", "next").is_err()); // expired source never resets a paid attempt
    }
    #[tokio::test]
    async fn precancel_and_cache_only_recovery_cannot_dispatch_or_spend() {
        let dir = tempfile::tempdir().unwrap();
        let binding = crate::application::lab_selection::canonical_hash(
            &json!({"cancelled":"exact-work"}),
        )
        .unwrap();
        let token = tokio_util::sync::CancellationToken::new();
        token.cancel();
        assert!(
            search_with_config(
                config(dir.path(), "http://127.0.0.1:1", 1000),
                request(&binding),
                IntelligenceProviderRequestOptions {
                    cancellation_token: Some(token),
                    ..Default::default()
                }
            )
            .await
            .is_err()
        );
        assert!(!dir.path().join("parallel.json").exists());
        let mut input = request(&binding);
        input.state["cache_only"] = json!(true);
        assert!(
            search_with_config(
                config(dir.path(), "http://127.0.0.1:1", 1000),
                input,
                Default::default()
            )
            .await
            .is_err()
        );
        let ledger: Ledger = serde_json::from_slice(
            &fs::read(dir.path().join("parallel.json")).unwrap(),
        )
        .unwrap();
        assert!(ledger.attempts.is_empty());
    }
    #[tokio::test]
    async fn malformed_or_unversioned_bindings_fail_before_reservation_or_network()
     {
        let dir = tempfile::tempdir().unwrap();
        let listener =
            tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let endpoint =
            format!("http://{}/v1/search", listener.local_addr().unwrap());
        let valid = crate::application::lab_selection::canonical_hash(
            &json!({"binding":"fixture"}),
        )
        .unwrap();
        for binding in [
            String::new(),
            valid.strip_prefix("v1:").unwrap().to_owned(),
            format!("v2:{}", "a".repeat(64)),
            format!("v1:{}", "a".repeat(63)),
            format!("v1:{}", "a".repeat(65)),
            format!("v1:{}", "g".repeat(64)),
            format!("v1:{}", "A".repeat(64)),
            format!("v1:{}", "界".repeat(64)),
            format!(" {valid}"),
            format!("{valid}\n"),
            format!("v1:{valid}"),
        ] {
            let error = search_with_config(
                config(dir.path(), &endpoint, 1000),
                request(&binding),
                IntelligenceProviderRequestOptions {
                    timeout: Some(std::time::Duration::from_millis(100)),
                    ..Default::default()
                },
            )
            .await
            .expect_err("malformed keys must be rejected");
            assert!(error.to_string().contains("versioned evidence binding"));
            assert!(
                !dir.path().join("parallel.json").exists(),
                "validation must precede all ledger mutation"
            );
        }
        assert!(
            tokio::time::timeout(
                std::time::Duration::from_millis(30),
                listener.accept()
            )
            .await
            .is_err(),
            "malformed keys must never reach the provider"
        );
    }
    #[tokio::test]
    async fn documented_unicode_bounds_reject_before_any_reservation() {
        assert!(
            validate_search_input(&"界".repeat(5000), &["界".repeat(200)])
                .is_ok()
        );
        assert!(
            validate_search_input(&"😀".repeat(4000), &["query".into()])
                .is_ok()
        );
        let dir = tempfile::tempdir().unwrap();
        let binding =
            crate::application::lab_selection::canonical_hash(&json!("bounds"))
                .unwrap();
        for (objective, queries) in [
            ("界".repeat(5001), vec!["query".to_owned()]),
            ("😀".repeat(4001), vec!["query".to_owned()]),
            ("objective".into(), vec!["界".repeat(201)]),
        ] {
            let mut input = request(&binding);
            input.state["objective"] = json!(objective);
            input.state["search_queries"] = json!(queries);
            assert!(
                search_with_config(
                    config(dir.path(), "http://127.0.0.1:1", 1000),
                    input,
                    Default::default()
                )
                .await
                .unwrap_err()
                .to_string()
                .contains("Parallel requires")
            );
            assert!(!dir.path().join("parallel.json").exists());
        }
    }
    #[tokio::test]
    async fn rejected_http_status_is_safe_and_unknown_charge_stays_reserved() {
        let dir = tempfile::tempdir().unwrap();
        let listener =
            tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let endpoint =
            format!("http://{}/v1/search", listener.local_addr().unwrap());
        let server = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut bytes = [0; 16384];
            let n = socket.read(&mut bytes).await.unwrap();
            assert!(n > 0, "the client sent its request");
            socket.write_all(b"HTTP/1.1 403 Forbidden\r\nContent-Length: 6\r\nX-Private: SECRET\r\nConnection: close\r\n\r\nSECRET").await.unwrap();
        });
        let binding =
            crate::application::lab_selection::canonical_hash(&json!("status"))
                .unwrap();
        let error = search_with_config(
            config(dir.path(), &endpoint, 1000),
            request(&binding),
            Default::default(),
        )
        .await
        .unwrap_err()
        .to_string();
        server.await.unwrap();
        assert!(error.contains("HTTP 403"));
        assert!(!error.contains("SECRET"));
        let ledger: Ledger = serde_json::from_slice(
            &fs::read(dir.path().join("parallel.json")).unwrap(),
        )
        .unwrap();
        assert_eq!(ledger.attempts[&binding].reserved_microusd, 1000);
        assert!(ledger.attempts[&binding].response.is_none());
    }
    #[tokio::test]
    async fn historical_fast_cache_and_unknown_reservations_survive_turbo_upgrade()
     {
        let dir = tempfile::tempdir().unwrap();
        let listener =
            tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let endpoint =
            format!("http://{}/v1/search", listener.local_addr().unwrap());
        let binding = crate::application::lab_selection::canonical_hash(
            &json!("legacy-success"),
        )
        .unwrap();
        let unknown = crate::application::lab_selection::canonical_hash(
            &json!("legacy-unknown"),
        )
        .unwrap();
        let mut attempts = serde_json::Map::new();
        attempts.insert(binding.clone(),json!({"operation":"old-op","reserved_microusd":1000,"completed_search_id":"legacy-fast", "response":{"retrieved_at":chrono::Utc::now().to_rfc3339(),"response":{"search_id":"legacy-fast","results":[{"url":"https://example.test/old","excerpts":["Existing source"]}],"usage":[{"name":"sku_search","count":1}]}}}));
        attempts.insert(unknown.clone(),json!({"operation":"old-op","reserved_microusd":1000,"completed_search_id":null,"response":null}));
        fs::write(dir.path().join("parallel.json"),serde_json::to_vec(&json!({"version":1,"provider":"parallel-fast-v1","cap_microusd":3000,"attempts":attempts})).unwrap()).unwrap();
        let cached = search_with_config(
            config(dir.path(), &endpoint, 3000),
            request(&binding),
            Default::default(),
        )
        .await
        .unwrap();
        assert!(cached.cached);
        assert_eq!(cached.model_snapshot, "parallel-search-fast-v1");
        assert_eq!(cached.usage["mode"], "fast");
        assert_eq!(cached.sources[0].excerpt, "Existing source");
        let error = search_with_config(
            config(dir.path(), &endpoint, 3000),
            request(&unknown),
            Default::default(),
        )
        .await
        .unwrap_err()
        .to_string();
        assert!(error.contains("already attempted"));
        assert!(
            tokio::time::timeout(
                std::time::Duration::from_millis(30),
                listener.accept()
            )
            .await
            .is_err(),
            "neither historical outcome authorizes another POST"
        );
        let config = config(dir.path(), &endpoint, 3000);
        config.reserve("new-turbo-attempt", "new-op").unwrap();
        assert!(config.reserve("over-cap", "other-op").is_err());
        let ledger: serde_json::Value = serde_json::from_slice(
            &fs::read(dir.path().join("parallel.json")).unwrap(),
        )
        .unwrap();
        assert_eq!(ledger["provider"], "parallel-fast-v1");
        assert_eq!(ledger["attempts"].as_object().unwrap().len(), 3);
        assert_eq!(ledger["attempts"][&binding], attempts[&binding]);
        assert_eq!(ledger["attempts"][&unknown], attempts[&unknown]);
        assert_eq!(ledger["attempts"]["new-turbo-attempt"]["mode"], "turbo");
        assert_eq!(
            ledger["attempts"]
                .as_object()
                .unwrap()
                .values()
                .map(|a| a["reserved_microusd"].as_u64().unwrap())
                .sum::<u64>(),
            3000
        );
    }
}
