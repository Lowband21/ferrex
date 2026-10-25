//! Private, explicitly admitted diagnostic evidence. Never an inference authority.
//! Feature-off builds do not inspect configuration or touch the filesystem.
use serde_json::{Value, json};
use uuid::Uuid;

#[derive(Default)]
pub(super) struct Capture {
    #[cfg(all(feature = "discovery-diagnostics", unix))]
    session: Option<enabled::Session>,
}

impl Capture {
    pub fn admit(
        owner: Uuid,
        request: Uuid,
        proposal: Uuid,
        run: Uuid,
        body: &impl serde::Serialize,
    ) -> Self {
        #[cfg(all(feature = "discovery-diagnostics", unix))]
        {
            Self {
                session: enabled::admit(owner, request, proposal, run, body),
            }
        }
        #[cfg(not(all(feature = "discovery-diagnostics", unix)))]
        {
            let _ = (owner, request, proposal, run, body);
            Self::default()
        }
    }

    /// The closure is not evaluated when inactive, expired, full or feature-off.
    pub fn record(&self, kind: &'static str, value: impl FnOnce() -> Value) {
        #[cfg(all(feature = "discovery-diagnostics", unix))]
        if let Some(session) = &self.session {
            session.record(kind, value);
            return;
        }
        let _ = (kind, value);
    }

    pub fn finish(&self, outcome: &'static str, value: impl FnOnce() -> Value) {
        self.record("terminal", value);
        #[cfg(all(feature = "discovery-diagnostics", unix))]
        if let Some(session) = &self.session {
            session.finish(outcome);
        }
        let _ = outcome;
    }
}

#[cfg(feature = "discovery-diagnostics")]
pub(super) fn export_admitted(
    owner: Uuid,
    proposal: Uuid,
    query: &crate::api::types::semantic_discovery::DiscoveryEvidenceExportRequest,
) -> bool {
    #[cfg(unix)]
    {
        query.valid()
            && enabled::export_admitted(
                owner,
                query.export_id,
                &query.admission_body(proposal),
            )
    }
    #[cfg(not(unix))]
    {
        let _ = (owner, proposal, query);
        false
    }
}

pub(super) fn initialize() {
    #[cfg(all(feature = "discovery-diagnostics", unix))]
    enabled::initialize();
}

#[cfg(all(feature = "discovery-diagnostics", unix))]
fn request_hash(
    body: &impl serde::Serialize,
) -> Result<String, serde_json::Error> {
    use sha2::{Digest, Sha256};
    fn sorted(value: Value) -> Value {
        match value {
            Value::Object(map) => {
                let mut pairs: Vec<_> = map.into_iter().collect();
                pairs.sort_by(|a, b| a.0.cmp(&b.0));
                Value::Object(
                    pairs.into_iter().map(|(k, v)| (k, sorted(v))).collect(),
                )
            }
            Value::Array(values) => {
                Value::Array(values.into_iter().map(sorted).collect())
            }
            value => value,
        }
    }
    let value = sorted(serde_json::to_value(body)?);
    Ok(format!("{:x}", Sha256::digest(serde_json::to_vec(&value)?)))
}

/// Keep the model-visible transcript, not provider-native hidden annotations.
pub(super) fn chat_request(
    request: &crate::infra::intelligence::DiscoveryChatTurnRequest,
) -> Value {
    let messages: Vec<_> = request.messages.iter().map(|message| {
        let mut projected = serde_json::Map::new();
        for key in ["role", "tool_call_id", "name"] {
            if let Some(value) = message.get(key) {
                projected.insert(key.into(), value.clone());
            }
        }
        if let Some(content) = message.get("content") {
            let content = match content {
                Value::String(_) | Value::Null => content.clone(),
                Value::Array(parts) => json!(parts.iter().filter(|p|matches!(p["type"].as_str(),Some("text" | "output_text"))).map(|p|json!({"type":p["type"],"text":p["text"].as_str()})).collect::<Vec<_>>()),
                _ => Value::Null,
            };
            projected.insert("content".into(),content);
        }
        if let Some(calls) = message["tool_calls"].as_array() {
            projected.insert("tool_calls".into(), json!(calls.iter().map(|call| json!({
                "id":call["id"], "type":call["type"],
                "function":{"name":call["function"]["name"],"arguments":call["function"]["arguments"]}
            })).collect::<Vec<_>>()));
        }
        Value::Object(projected)
    }).collect();
    json!({"stage":request.stage,"profile":request.profile,
        "output_recovery":request.output_recovery,"messages":messages,
        "tools":request.tools,"response_schema":request.response_schema,
        "validation_schema":request.validation_schema})
}

pub(super) fn chat_response(
    response: &crate::infra::intelligence::DiscoveryChatTurnResponse,
) -> Value {
    json!({"content":response.content,"tool_calls":response.tool_calls,
        "model_snapshot":response.model_snapshot,"response_model":response.response_model,
        "provider":response.provider,"usage":numeric_usage(&response.usage)})
}

pub(super) fn validation_rejection(
    submitted: &Value,
    revision: u64,
    feedback: &Value,
    dispatch: usize,
) -> Value {
    json!({"dispatch":dispatch,"revision":revision,"submitted":submitted,"outline":plan_outline(submitted),"feedback":feedback})
}

pub(super) fn criterion_judgments(
    rows: &[crate::infra::intelligence::DiscoveryCriterionJudgment],
) -> Value {
    json!(rows.iter().map(|row|json!({"criterion_id":row.criterion_id,"match_probability":row.match_probability,
        "evidence_sufficiency_probability":row.evidence_sufficiency_probability,"match_missing":row.match_missing,
        "evidence_missing":row.evidence_missing})).collect::<Vec<_>>())
}

pub(super) fn research_usage(value: &Value) -> Value {
    json!({"usage":numeric_usage(value),"search_id":value["search_id"].as_str(),"mode":value["mode"].as_str().filter(|mode|matches!(*mode,"fast"|"turbo")),
        "provider_usage":value["provider_usage"].as_array().map(|items| items.iter().take(16)
            .filter(|item|item["name"]=="sku_search")
            .map(|item|json!({"name":"sku_search","count":item["count"].as_u64()})).collect::<Vec<_>>())})
}

pub(super) fn provider_error(
    error: &crate::domain::intelligence::IntelligenceProviderError,
) -> Value {
    use crate::domain::intelligence::IntelligenceProviderError as E;
    let mut result = json!({"code":error.intelligence_error_code()});
    match error {
        E::ProviderFailure { failure } => {
            result["provider_failure"] = json!(failure);
            result["http_status"] = json!(failure.http_status);
            if failure.is_context_limit() {
                result["reason"] = json!("context_limit");
            }
        }
        E::ProviderStatus { status, message } => {
            result["http_status"] = json!(status);
            if message.contains("code=context_limit") {
                result["reason"] = json!("context_limit");
            }
        }
        E::IncompleteOutput {
            reason,
            max_output_tokens,
            usage,
        } => {
            result["reason"] = json!(reason);
            result["max_output_tokens"] = json!(max_output_tokens);
            result["usage"] = json!(usage);
        }
        E::PlanningDraftRejected { reason, usage } => {
            result["reason"] = json!(reason);
            result["usage"] = json!(usage);
        }
        E::ToolContractViolation { usage } => result["usage"] = json!(usage),
        _ => {}
    }
    result
}

/// Usage is accounting data. Do not copy arbitrary provider text into captures.
pub(super) fn numeric_usage(value: &Value) -> Value {
    match value {
        Value::Number(_) | Value::Bool(_) | Value::Null => value.clone(),
        Value::Object(fields) => Value::Object(
            fields
                .iter()
                .filter_map(|(key, value)| {
                    let allowed = matches!(
                        key.as_str(),
                        "prompt_tokens"
                            | "input_tokens"
                            | "output_tokens"
                            | "completion_tokens"
                            | "total_tokens"
                            | "cost"
                            | "cost_microusd"
                            | "cached_tokens"
                            | "reasoning_tokens"
                            | "audio_tokens"
                            | "accepted_prediction_tokens"
                            | "rejected_prediction_tokens"
                            | "prompt_tokens_details"
                            | "completion_tokens_details"
                            | "cost_details"
                            | "upstream_inference_cost"
                            | "upstream_inference_prompt_cost"
                            | "upstream_inference_completions_cost"
                            | "reserved_microusd"
                            | "actual_cost_known"
                            | "remote_balance_known"
                    );
                    allowed.then(|| (key.clone(), numeric_usage(value)))
                })
                .collect(),
        ),
        _ => Value::Null,
    }
}

/// Preserve exact IDs and references, including malformed ones, for local replay.
pub(super) fn plan_outline(value: &Value) -> Value {
    fn references(value: &Value, path: &str, output: &mut Vec<Value>) {
        if let Some(object) = value.as_object() {
            if matches!(
                object.get("op").and_then(Value::as_str),
                Some("filter" | "criterion")
            ) {
                output.push(
                    json!({"path":path,"op":value["op"],"id":value["id"]}),
                );
            }
            for (key, child) in object {
                references(child, &format!("{path}/{key}"), output);
            }
        } else if let Some(array) = value.as_array() {
            for (index, child) in array.iter().enumerate() {
                references(child, &format!("{path}/{index}"), output);
            }
        }
    }
    let mut expression_references = Vec::new();
    references(
        &value["logic"]["expression"],
        "/logic/expression",
        &mut expression_references,
    );
    json!({"defined_filter_ids":value["logic"]["deterministic_filters"].as_array().map(|v|v.iter().map(|f|f["id"].clone()).collect::<Vec<_>>()),
        "defined_criterion_ids":value["semantic_criteria"].as_array().map(|v|v.iter().map(|c|c["id"].clone()).collect::<Vec<_>>()),
        "expression_references":expression_references,"clause_mappings":value["logic"]["clause_mappings"]})
}

#[cfg(all(feature = "discovery-diagnostics", unix))]
mod enabled {
    use super::*;
    use chrono::{DateTime, Utc};
    use serde::Deserialize;
    use std::{
        fs::{self, File, OpenOptions},
        io::{Read, Write},
        os::unix::fs::{
            DirBuilderExt, MetadataExt, OpenOptionsExt, PermissionsExt,
        },
        path::{Path, PathBuf},
        sync::Mutex,
        time::Instant,
    };

    const MAX_EVENTS: usize = 256;
    const MAX_BYTES: usize = 64 * 1024 * 1024;
    const MAX_EVENT_BYTES: usize = 2 * 1024 * 1024;
    type Checked<T> = std::result::Result<T, &'static str>;

    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Admission {
        version: u32,
        owner_id: Uuid,
        request_id: Uuid,
        effective_request_sha256: String,
        expires_at: DateTime<Utc>,
    }
    pub(super) struct Session {
        directory: PathBuf,
        status_path: PathBuf,
        binding: Value,
        expires: DateTime<Utc>,
        started: Instant,
        uid: u32,
        gid: u32,
        state: Mutex<State>,
    }
    struct State {
        events: usize,
        bytes: usize,
        status: &'static str,
        reason: Option<&'static str>,
        terminal_outcome: Option<&'static str>,
    }

    fn directory(path: &Path, uid: Option<u32>, gid: u32) -> Checked<()> {
        let metadata =
            fs::symlink_metadata(path).map_err(|_| "directory_unavailable")?;
        if !metadata.is_dir()
            || metadata.file_type().is_symlink()
            || metadata.mode() & 0o007 != 0
            || uid.is_some_and(|uid| uid != metadata.uid())
            || metadata.gid() != gid
        {
            return Err("directory_permissions");
        }
        Ok(())
    }
    fn private_directory(path: &Path, uid: u32, gid: u32) -> Checked<()> {
        match fs::DirBuilder::new().mode(0o750).create(path) {
            Ok(()) => {
                std::os::unix::fs::chown(path, None, Some(gid))
                    .map_err(|_| "directory_group")?;
                fs::set_permissions(path, fs::Permissions::from_mode(0o750))
                    .map_err(|_| "directory_permissions")?;
            }
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
            }
            Err(_) => return Err("directory_create"),
        }
        directory(path, Some(uid), gid)?;
        if fs::metadata(path)
            .map_err(|_| "directory_unavailable")?
            .mode()
            & 0o022
            != 0
        {
            return Err("capture_directory_writable");
        }
        Ok(())
    }

    /// A unique temporary file plus no-replace hard link publishes a complete event.
    fn atomic(
        path: &Path,
        value: &[u8],
        gid: u32,
        replace: bool,
    ) -> Checked<()> {
        let parent = path.parent().ok_or("invalid_path")?;
        let temporary = parent.join(format!(".{}.tmp", Uuid::now_v7()));
        let result = (|| {
            let mut file = OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(0o640)
                .open(&temporary)
                .map_err(|_| "capture_write")?;
            std::os::unix::fs::chown(&temporary, None, Some(gid))
                .map_err(|_| "capture_group")?;
            file.set_permissions(fs::Permissions::from_mode(0o640))
                .map_err(|_| "capture_permissions")?;
            file.write_all(value)
                .and_then(|_| file.sync_all())
                .map_err(|_| "capture_write")?;
            if replace {
                if let Ok(existing) = fs::symlink_metadata(path) {
                    if !existing.is_file()
                        || existing.file_type().is_symlink()
                        || existing.uid()
                            != file
                                .metadata()
                                .map_err(|_| "capture_metadata")?
                                .uid()
                    {
                        return Err("status_permissions");
                    }
                }
                fs::rename(&temporary, path).map_err(|_| "capture_publish")?;
            } else {
                fs::hard_link(&temporary, path)
                    .map_err(|_| "capture_publish")?;
            }
            File::open(parent)
                .and_then(|f| f.sync_all())
                .map_err(|_| "capture_sync")?;
            Ok(())
        })();
        let _ = fs::remove_file(temporary);
        result
    }

    fn server_url(raw: &str) -> Checked<String> {
        let url =
            url::Url::parse(raw).map_err(|_| "server_url_configuration")?;
        let local = url.host_str().is_some_and(|host| {
            host == "localhost"
                || host
                    .trim_matches(['[', ']'])
                    .parse::<std::net::IpAddr>()
                    .is_ok_and(|ip| ip.is_loopback())
        });
        if !local
            || !matches!(url.scheme(), "http" | "https")
            || !url.username().is_empty()
            || url.password().is_some()
            || url.query().is_some()
            || url.fragment().is_some()
            || url.path() != "/"
        {
            return Err("server_url_configuration");
        }
        Ok(url.as_str().trim_end_matches('/').to_owned())
    }

    pub(super) fn initialize() {
        let Some(root) = std::env::var_os("FERREX_DISCOVERY_DIAGNOSTICS_DIR")
            .map(PathBuf::from)
        else {
            return;
        };
        let result = (|| -> Checked<()> {
            if !root.is_absolute() {
                return Err("root_not_absolute");
            }
            let metadata =
                fs::symlink_metadata(&root).map_err(|_| "root_unavailable")?;
            let gid = metadata.gid();
            directory(&root, None, gid)?;
            let probe = root.join(format!(".{}.probe", Uuid::now_v7()));
            let file = OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(0o600)
                .open(&probe)
                .map_err(|_| "root_not_writable")?;
            let uid = file.metadata().map_err(|_| "root_metadata")?.uid();
            let _ = fs::remove_file(&probe);
            directory(&root, Some(uid), gid)?;
            directory(&root.join("admissions"), Some(uid), gid)?;
            let statuses = root.join("status");
            private_directory(&statuses, uid, gid)?;
            // Linux proc stat field22 guards PID reuse; only numeric process metadata is read.
            let process_start_ticks =
                fs::read_to_string("/proc/self/stat").ok().and_then(|s| {
                    s.rsplit_once(')')
                        .and_then(|(_, fields)| {
                            fields.split_whitespace().nth(19)
                        })
                        .and_then(|v| v.parse::<u64>().ok())
                });
            let allowed =
                std::env::var("FERREX_DISCOVERY_DIAGNOSTICS_ADMISSION_UIDS")
                    .unwrap_or_default();
            let valid_uids = allowed
                .split(',')
                .filter(|v| !v.is_empty())
                .all(|v| v.parse::<u32>().is_ok());
            let server_url = server_url(
                &std::env::var("FERREX_DISCOVERY_DIAGNOSTICS_SERVER_URL")
                    .unwrap_or_default(),
            );
            let reason = if !valid_uids {
                Some("admission_uid_configuration")
            } else {
                server_url.as_ref().err().copied()
            };
            let status = json!({"version":1,"feature":"discovery-diagnostics","status":if reason.is_none() {"ready"} else {"inactive"},
                "reason":reason,"server_url":server_url.ok(),
                "pid":std::process::id(),"process_start_ticks":process_start_ticks,"recorded_at":Utc::now()});
            atomic(
                &statuses.join("server.json"),
                &serde_json::to_vec(&status).map_err(|_| "status_encoding")?,
                gid,
                true,
            )
        })();
        if let Err(reason) = result {
            tracing::warn!(reason, "Discovery diagnostics unavailable");
        }
    }

    pub(super) fn admit(
        owner: Uuid,
        request: Uuid,
        proposal: Uuid,
        run: Uuid,
        body: &impl serde::Serialize,
    ) -> Option<Session> {
        let root = std::env::var_os("FERREX_DISCOVERY_DIAGNOSTICS_DIR")
            .map(PathBuf::from)?;
        server_url(
            &std::env::var("FERREX_DISCOVERY_DIAGNOSTICS_SERVER_URL")
                .unwrap_or_default(),
        )
        .ok()?;
        let allowed =
            std::env::var("FERREX_DISCOVERY_DIAGNOSTICS_ADMISSION_UIDS")
                .unwrap_or_default();
        admit_at(
            &root,
            &allowed,
            owner,
            request,
            proposal,
            run,
            &request_hash(body).ok()?,
        )
        .ok()
        .flatten()
    }
    fn validate_admission(
        root: &Path,
        allowed: &str,
        uid: u32,
        gid: u32,
        owner: Uuid,
        request: Uuid,
        request_hash: &str,
    ) -> Checked<Admission> {
        let admission_path =
            root.join("admissions").join(format!("{request}.json"));
        directory(&root.join("admissions"), Some(uid), gid)?;
        let allowed = allowed
            .split(',')
            .filter(|v| !v.is_empty())
            .map(str::parse::<u32>)
            .collect::<std::result::Result<Vec<_>, _>>()
            .map_err(|_| "admission_uid_configuration")?;
        let metadata = fs::symlink_metadata(&admission_path)
            .map_err(|_| "admission_unavailable")?;
        if !metadata.is_file()
            || metadata.file_type().is_symlink()
            || metadata.mode() & 0o027 != 0
            || metadata.gid() != gid
            || (metadata.uid() != uid && !allowed.contains(&metadata.uid()))
            || metadata.nlink() != 1
            || metadata.len() > 8192
        {
            return Err("admission_permissions");
        }
        let file =
            File::open(&admission_path).map_err(|_| "admission_unavailable")?;
        let opened = file.metadata().map_err(|_| "admission_unavailable")?;
        if metadata.ino() != opened.ino() || metadata.dev() != opened.dev() {
            return Err("admission_changed");
        }
        let mut bytes = Vec::new();
        file.take(8193)
            .read_to_end(&mut bytes)
            .map_err(|_| "admission_read")?;
        if bytes.len() > 8192 {
            return Err("admission_size");
        }
        let admission: Admission =
            serde_json::from_slice(&bytes).map_err(|_| "admission_format")?;
        if admission.version != 1
            || admission.owner_id != owner
            || admission.request_id != request
        {
            return Err("admission_binding");
        }
        if admission.effective_request_sha256 != request_hash {
            return Err("admission_request_hash");
        }
        let now = Utc::now();
        if admission.expires_at <= now
            || admission.expires_at > now + chrono::Duration::hours(1)
        {
            return Err("admission_expiry");
        }
        Ok(admission)
    }

    pub(super) fn export_admitted(
        owner: Uuid,
        request: Uuid,
        body: &impl serde::Serialize,
    ) -> bool {
        let check = || -> Checked<()> {
            let root = std::env::var_os("FERREX_DISCOVERY_DIAGNOSTICS_DIR")
                .map(PathBuf::from)
                .ok_or("disabled")?;
            server_url(
                &std::env::var("FERREX_DISCOVERY_DIAGNOSTICS_SERVER_URL")
                    .unwrap_or_default(),
            )?;
            let allowed =
                std::env::var("FERREX_DISCOVERY_DIAGNOSTICS_ADMISSION_UIDS")
                    .unwrap_or_default();
            if !root.is_absolute() {
                return Err("root_not_absolute");
            }
            // Read process ownership without creating the capture writer's probe.
            // Missing proc support fails closed on non-Linux Unix targets.
            let uid = fs::metadata("/proc/self")
                .map_err(|_| "process_owner")?
                .uid();
            let gid = fs::symlink_metadata(&root)
                .map_err(|_| "root_unavailable")?
                .gid();
            directory(&root, Some(uid), gid)?;
            validate_admission(
                &root,
                &allowed,
                uid,
                gid,
                owner,
                request,
                &request_hash(body).map_err(|_| "request_encoding")?,
            )
            .map(|_| ())
        };
        check().is_ok()
    }

    fn admit_at(
        root: &Path,
        allowed: &str,
        owner: Uuid,
        request: Uuid,
        proposal: Uuid,
        run: Uuid,
        request_hash: &str,
    ) -> Checked<Option<Session>> {
        if !root.is_absolute() {
            return Err("root_not_absolute");
        }
        let root_metadata =
            fs::symlink_metadata(root).map_err(|_| "root_unavailable")?;
        let gid = root_metadata.gid();
        directory(root, None, gid)?;
        // Derive the actual writer UID from a new file, without credentials or FFI.
        let probe = root.join(format!(".{}.probe", Uuid::now_v7()));
        let probe_file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&probe)
            .map_err(|_| "root_not_writable")?;
        let uid = probe_file.metadata().map_err(|_| "root_metadata")?.uid();
        let _ = fs::remove_file(&probe);
        directory(root, Some(uid), gid)?;
        let admission_path =
            root.join("admissions").join(format!("{request}.json"));
        if !admission_path.try_exists().unwrap_or(true) {
            return Ok(None);
        }
        let statuses = root.join("status");
        private_directory(&statuses, uid, gid)?;
        let status_path = statuses.join(format!("{request}.json"));
        let binding = json!({"version":1,"owner_id":owner,"request_id":request,"proposal_id":proposal,"run_id":run,"effective_request_sha256":request_hash});
        let admitted: Checked<Session> = (|| {
            let admission = validate_admission(
                root,
                allowed,
                uid,
                gid,
                owner,
                request,
                request_hash,
            )?;
            let runs = root.join("runs");
            private_directory(&runs, uid, gid)?;
            let run_directory = runs.join(run.to_string());
            // A resumed/replayed process may not overwrite or append to old data.
            fs::DirBuilder::new()
                .mode(0o750)
                .create(&run_directory)
                .map_err(|_| "run_capture_exists_or_unavailable")?;
            std::os::unix::fs::chown(&run_directory, None, Some(gid))
                .map_err(|_| "directory_group")?;
            fs::set_permissions(
                &run_directory,
                fs::Permissions::from_mode(0o750),
            )
            .map_err(|_| "directory_permissions")?;
            let session = Session {
                directory: run_directory,
                status_path: status_path.clone(),
                binding: binding.clone(),
                expires: admission.expires_at,
                started: Instant::now(),
                uid,
                gid,
                state: Mutex::new(State {
                    events: 0,
                    bytes: 0,
                    status: "active",
                    reason: None,
                    terminal_outcome: None,
                }),
            };
            session
                .publish(&*session.state.lock().map_err(|_| "capture_lock")?)?;
            Ok(session)
        })();
        match admitted {
            Ok(session) => Ok(Some(session)),
            Err(reason) => {
                let status = json!({"binding":binding,"status":"refused","reason":reason,"at":Utc::now()});
                let _ = atomic(
                    &status_path,
                    &serde_json::to_vec(&status).unwrap_or_default(),
                    gid,
                    true,
                );
                Ok(None)
            }
        }
    }
    #[cfg(test)]
    pub(super) fn fixture() -> (tempfile::TempDir, Capture) {
        let root = tempfile::tempdir().unwrap();
        fs::set_permissions(root.path(), fs::Permissions::from_mode(0o770))
            .unwrap();
        let admissions = root.path().join("admissions");
        fs::create_dir(&admissions).unwrap();
        fs::set_permissions(&admissions, fs::Permissions::from_mode(0o770))
            .unwrap();
        let owner = Uuid::from_u128(1);
        let request = Uuid::from_u128(2);
        let file = admissions.join(format!("{request}.json"));
        fs::write(&file, serde_json::to_vec(&json!({"version":1,"owner_id":owner,"request_id":request,
            "effective_request_sha256":"a".repeat(64),"expires_at":Utc::now()+chrono::Duration::minutes(5)})).unwrap()).unwrap();
        fs::set_permissions(&file, fs::Permissions::from_mode(0o640)).unwrap();
        let session = admit_at(
            root.path(),
            "",
            owner,
            request,
            Uuid::from_u128(3),
            Uuid::from_u128(4),
            &"a".repeat(64),
        )
        .unwrap()
        .unwrap();
        (
            root,
            Capture {
                session: Some(session),
            },
        )
    }

    impl Session {
        fn publish(&self, state: &State) -> Checked<()> {
            directory(&self.directory, Some(self.uid), self.gid)?;
            let manifest = json!({"binding":self.binding,"status":state.status,"reason":state.reason,
                "terminal_outcome":state.terminal_outcome,"events":state.events,"bytes":state.bytes,"expires_at":self.expires,"at":Utc::now(),
                "limits":{"events":MAX_EVENTS,"bytes":MAX_BYTES,"event_bytes":MAX_EVENT_BYTES},
                "transport_secrets_recorded":false,"hidden_reasoning_recorded":false});
            let bytes = serde_json::to_vec(&manifest)
                .map_err(|_| "manifest_encoding")?;
            atomic(
                &self.directory.join("manifest.json"),
                &bytes,
                self.gid,
                true,
            )?;
            atomic(&self.status_path, &bytes, self.gid, true)
        }
        pub(super) fn record(
            &self,
            kind: &'static str,
            value: impl FnOnce() -> Value,
        ) {
            let Ok(mut state) = self.state.lock() else {
                return;
            };
            if state.status != "active" {
                return;
            }
            if self.started.elapsed() >= std::time::Duration::from_secs(3600) {
                state.status = "inactive";
                state.reason = Some("capture_lifetime");
                let _ = self.publish(&state);
                return;
            }
            if state.events >= MAX_EVENTS || state.bytes >= MAX_BYTES {
                state.status = "inactive";
                state.reason = Some("capture_limit");
                let _ = self.publish(&state);
                return;
            }
            let event = json!({"version":1,"run_id":self.binding["run_id"],"sequence":state.events,"kind":kind,
                "at":Utc::now(),"elapsed_ms":self.started.elapsed().as_millis(),"payload":value()});
            let result = (|| {
                directory(&self.directory, Some(self.uid), self.gid)?;
                let mut bytes =
                    serde_json::to_vec(&event).map_err(|_| "event_encoding")?;
                if bytes.len() > MAX_EVENT_BYTES {
                    bytes = serde_json::to_vec(&json!({"version":1,"run_id":self.binding["run_id"],"sequence":state.events,"kind":kind,
                        "omitted":{"reason":"event_byte_limit","bytes":bytes.len(),"hash":crate::application::lab_selection::canonical_hash(&event).ok()}})).map_err(|_| "event_encoding")?;
                }
                if state.bytes + bytes.len() > MAX_BYTES {
                    return Err("capture_limit");
                }
                atomic(
                    &self.directory.join(format!("{:04}.json", state.events)),
                    &bytes,
                    self.gid,
                    false,
                )?;
                state.events += 1;
                state.bytes += bytes.len();
                self.publish(&state)
            })();
            if let Err(reason) = result {
                state.status = "inactive";
                state.reason = Some(reason);
                let _ = self.publish(&state);
            }
        }
        pub(super) fn finish(&self, outcome: &'static str) {
            if let Ok(mut state) = self.state.lock() {
                state.terminal_outcome = Some(outcome);
                if state.status == "active" {
                    state.status = outcome;
                }
                let _ = self.publish(&state);
            }
        }
    }
    #[cfg(test)]
    mod tests {
        use super::*;
        #[test]
        fn evidence_export_admission_checks_identity_hash_expiry_without_writes()
         {
            let (root, _) = fixture();
            let uid = fs::metadata(root.path()).unwrap().uid();
            let gid = fs::metadata(root.path()).unwrap().gid();
            let owner = Uuid::from_u128(1);
            let request = Uuid::from_u128(2);
            let path = root.path().join(format!("admissions/{request}.json"));
            let original = fs::read(&path).unwrap();
            let check = |owner, hash: &str| {
                validate_admission(
                    root.path(),
                    "",
                    uid,
                    gid,
                    owner,
                    request,
                    hash,
                )
                .map(|_| ())
            };
            assert!(check(owner, &"a".repeat(64)).is_ok());
            assert_eq!(
                check(Uuid::new_v4(), &"a".repeat(64)),
                Err("admission_binding")
            );
            assert_eq!(
                check(owner, &"b".repeat(64)),
                Err("admission_request_hash")
            );
            assert_eq!(fs::read(&path).unwrap(), original);
            let mut expired: Value = serde_json::from_slice(&original).unwrap();
            expired["expires_at"] =
                json!(Utc::now() - chrono::Duration::seconds(1));
            fs::write(&path, serde_json::to_vec(&expired).unwrap()).unwrap();
            assert_eq!(check(owner, &"a".repeat(64)), Err("admission_expiry"));
            fs::write(&path, &original).unwrap();
            fs::hard_link(&path, root.path().join("second-link")).unwrap();
            assert_eq!(
                check(owner, &"a".repeat(64)),
                Err("admission_permissions")
            );
        }
        #[test]
        fn diagnostics_permissions_survive_restrictive_service_umask() {
            const CHILD: &str = "FERREX_DIAGNOSTICS_UMASK_TEST_CHILD";
            if std::env::var_os(CHILD).is_none() {
                let status=std::process::Command::new("sh").args(["-c","umask 077; exec \"$@\"","diagnostic-umask-check"])
                    .arg(std::env::current_exe().unwrap()).arg("--exact")
                    .arg("application::intelligence_runtime::semantic_discovery::diagnostics::enabled::tests::diagnostics_permissions_survive_restrictive_service_umask")
                    .arg("--nocapture").env(CHILD,"1").status().unwrap();
                assert!(status.success());
                return;
            }
            let (root, capture) = fixture();
            capture.record("private", || json!({}));
            let session = capture.session.as_ref().unwrap();
            for path in [
                root.path().join("status"),
                root.path().join("runs"),
                session.directory.clone(),
            ] {
                assert_eq!(fs::metadata(path).unwrap().mode() & 0o777, 0o750);
            }
            assert_eq!(
                fs::metadata(session.directory.join("0000.json"))
                    .unwrap()
                    .mode()
                    & 0o777,
                0o640
            );
        }
        #[test]
        fn diagnostics_readiness_accepts_only_private_loopback_endpoint_config()
        {
            assert_eq!(
                server_url("http://127.0.0.1:8080/").unwrap(),
                "http://127.0.0.1:8080"
            );
            assert!(server_url("http://[::1]:8080").is_ok());
            for url in [
                "",
                "https://remote.example",
                "http://secret@127.0.0.1",
                "http://localhost/?token=secret",
                "file:///tmp/private",
            ] {
                assert_eq!(
                    server_url(url).unwrap_err(),
                    "server_url_configuration"
                );
            }
        }
        #[test]
        fn diagnostics_refuses_body_mismatch_and_preserves_old_run() {
            let (root, capture) = fixture();
            capture.record("original", || json!({"ok":true}));
            let admit = |hash: &str| {
                admit_at(
                    root.path(),
                    "",
                    Uuid::from_u128(1),
                    Uuid::from_u128(2),
                    Uuid::from_u128(3),
                    Uuid::from_u128(4),
                    hash,
                )
                .unwrap()
            };
            assert!(admit(&"b".repeat(64)).is_none());
            let status: Value = serde_json::from_slice(
                &fs::read(
                    root.path()
                        .join(format!("status/{}.json", Uuid::from_u128(2))),
                )
                .unwrap(),
            )
            .unwrap();
            assert_eq!(status["reason"], "admission_request_hash");
            assert!(admit(&"a".repeat(64)).is_none());
            let event: Value = serde_json::from_slice(
                &fs::read(
                    root.path()
                        .join(format!("runs/{}/0000.json", Uuid::from_u128(4))),
                )
                .unwrap(),
            )
            .unwrap();
            assert_eq!(event["kind"], "original");
        }
        #[test]
        fn diagnostics_rejects_symlink_and_wrong_owner_and_expired_admission() {
            let (root, _) = fixture();
            let path = root
                .path()
                .join(format!("admissions/{}.json", Uuid::from_u128(2)));
            let original = fs::read(&path).unwrap();
            for reason in [
                "admission_binding",
                "admission_expiry",
                "admission_permissions",
            ] {
                let mut value: Value =
                    serde_json::from_slice(&original).unwrap();
                if reason == "admission_binding" {
                    value["owner_id"] = json!(Uuid::nil());
                }
                if reason == "admission_expiry" {
                    value["expires_at"] =
                        json!(Utc::now() - chrono::Duration::seconds(1));
                }
                fs::write(&path, serde_json::to_vec(&value).unwrap()).unwrap();
                if reason == "admission_permissions" {
                    let target = root.path().join("target");
                    fs::rename(&path, &target).unwrap();
                    std::os::unix::fs::symlink(target, &path).unwrap();
                }
                assert!(
                    admit_at(
                        root.path(),
                        "",
                        Uuid::from_u128(1),
                        Uuid::from_u128(2),
                        Uuid::from_u128(3),
                        Uuid::now_v7(),
                        &"a".repeat(64)
                    )
                    .unwrap()
                    .is_none()
                );
                let status: Value =
                    serde_json::from_slice(
                        &fs::read(root.path().join(format!(
                            "status/{}.json",
                            Uuid::from_u128(2)
                        )))
                        .unwrap(),
                    )
                    .unwrap();
                assert_eq!(status["reason"], reason);
            }
        }
        #[test]
        fn diagnostics_admission_expiry_does_not_truncate_admitted_run() {
            let (_root, mut capture) = fixture();
            let session = capture.session.as_mut().unwrap();
            session.expires = Utc::now() - chrono::Duration::seconds(1);
            capture.record("after_admission_expiry", || json!({"ok":true}));
            let session = capture.session.as_mut().unwrap();
            assert_eq!(session.state.lock().unwrap().events, 1);
            session.started =
                Instant::now() - std::time::Duration::from_secs(3601);
            capture.record("after_lifetime", || {
                panic!("expired lifetime evaluated payload")
            });
            capture.finish("succeeded", || json!({}));
            let session = capture.session.as_ref().unwrap();
            let state = session.state.lock().unwrap();
            assert_eq!(state.reason, Some("capture_lifetime"));
            assert_eq!(state.terminal_outcome, Some("succeeded"));
        }
        #[test]
        fn diagnostics_limits_events_without_losing_terminal_outcome() {
            let (root, capture) = fixture();
            capture.record(
                "large",
                || json!({"text":"x".repeat(MAX_EVENT_BYTES)}),
            );
            let session = capture.session.as_ref().unwrap();
            let event: Value = serde_json::from_slice(
                &fs::read(session.directory.join("0000.json")).unwrap(),
            )
            .unwrap();
            assert_eq!(event["omitted"]["reason"], "event_byte_limit");
            for _ in 1..MAX_EVENTS {
                capture.record("bounded", || json!({}));
            }
            capture
                .record("overflow", || panic!("event limit must gate payload"));
            capture.finish("failed", || {
                panic!("full capture must not evaluate terminal payload")
            });
            let status: Value = serde_json::from_slice(
                &fs::read(session.directory.join("manifest.json")).unwrap(),
            )
            .unwrap();
            assert_eq!(status["events"], MAX_EVENTS);
            assert_eq!(status["reason"], "capture_limit");
            assert_eq!(status["terminal_outcome"], "failed");
            assert_eq!(
                fs::metadata(session.directory.join("0000.json"))
                    .unwrap()
                    .mode()
                    & 0o777,
                0o640
            );
            drop(root);
        }
    }
}

#[cfg(all(test, feature = "discovery-diagnostics", unix))]
pub(super) fn test_capture() -> (tempfile::TempDir, Capture) {
    enabled::fixture()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::infra::intelligence::{
        DiscoveryChatTurnRequest, DiscoveryChatTurnResponse,
        DiscoveryGenerationStage, DiscoveryModelProfile,
    };

    #[cfg(not(feature = "discovery-diagnostics"))]
    #[test]
    fn diagnostics_feature_off_does_not_serialize_admission() {
        struct Forbidden;
        impl serde::Serialize for Forbidden {
            fn serialize<S: serde::Serializer>(
                &self,
                _: S,
            ) -> Result<S::Ok, S::Error> {
                panic!("feature-off admission serialized private request")
            }
        }
        Capture::admit(
            Uuid::nil(),
            Uuid::nil(),
            Uuid::nil(),
            Uuid::nil(),
            &Forbidden,
        )
        .record("disabled", || {
            panic!("feature-off capture evaluated payload")
        });
    }
    #[test]
    fn inactive_diagnostics_does_not_evaluate_payload() {
        Capture::default()
            .record("test", || panic!("inactive capture evaluated payload"));
    }
    #[test]
    fn diagnostics_projects_only_public_model_transcript_and_numeric_usage() {
        let request = DiscoveryChatTurnRequest {
            stage: DiscoveryGenerationStage::Planning,
            profile: DiscoveryModelProfile::Hosted,
            output_recovery: false,
            messages: vec![
                json!({"role":"assistant","content":"public response",
            "reasoning":"HIDDEN_SECRET","reasoning_details":["HIDDEN_SECRET"],"authorization":"AUTH_SECRET",
            "tool_calls":[{"id":"call","type":"function","function":{"name":"read_plan","arguments":"{}","annotation":"HIDDEN_SECRET"},"signature":"HIDDEN_SECRET"}]}),
                json!({"role":"assistant","content":[{"type":"reasoning","text":"HIDDEN_SECRET"},{"type":"output_text","text":"visible text","annotations":"HIDDEN_SECRET"}]}),
            ],
            tools: vec![],
            response_schema: None,
            validation_schema: None,
        };
        let response = DiscoveryChatTurnResponse {
            message: json!({"reasoning":"HIDDEN_SECRET","authorization":"AUTH_SECRET"}),
            content: Some("public response".into()),
            tool_calls: vec![],
            model_snapshot: "model".into(),
            response_model: "model".into(),
            provider: "provider".into(),
            usage: json!({"prompt_tokens":12,"input_tokens":12,"output_tokens":3,"cost":0.5,"authorization":"AUTH_SECRET","reasoning":"HIDDEN_SECRET","cost_details":{"upstream_inference_cost":0.1,"text":"AUTH_SECRET"}}),
        };
        let text = json!([chat_request(&request), chat_response(&response)])
            .to_string();
        assert!(!text.contains("HIDDEN_SECRET"));
        assert!(!text.contains("AUTH_SECRET"));
        assert!(text.contains("public response"));
        assert!(text.contains("read_plan"));
        assert_eq!(chat_response(&response)["usage"]["prompt_tokens"], 12);
        assert_eq!(chat_response(&response)["usage"]["input_tokens"], 12);
        assert_eq!(chat_response(&response)["usage"]["output_tokens"], 3);
        assert_eq!(research_usage(&json!({"mode":"turbo"}))["mode"], "turbo");
        assert_eq!(research_usage(&json!({"mode":"fast"}))["mode"], "fast");
        assert!(
            research_usage(&json!({"mode":"PRIVATE_SECRET"}))["mode"].is_null()
        );
        let receipt = research_usage(
            &json!({"search_id":"search-123","reserved_microusd":1000,
            "provider_usage":[{"name":"sku_search","count":1,"authorization":"AUTH_SECRET"},{"name":"AUTH_SECRET","count":4}]}),
        );
        assert_eq!(receipt["search_id"], "search-123");
        assert_eq!(
            receipt["provider_usage"],
            json!([{"name":"sku_search","count":1}])
        );
        assert!(!receipt.to_string().contains("AUTH_SECRET"));
        let judgment:crate::infra::intelligence::DiscoveryCriterionJudgment=serde_json::from_value(json!({
            "criterion_id":"quality","match_probability":0.7,"evidence_sufficiency_probability":0.9,
            "match_missing":"present","evidence_missing":"present","raw":{"reasoning":"HIDDEN_SECRET","authorization":"AUTH_SECRET"}})).unwrap();
        let projected = criterion_judgments(&[judgment]);
        assert_eq!(projected[0]["match_probability"], 0.7);
        assert!(!projected.to_string().contains("HIDDEN_SECRET"));
        assert!(!projected.to_string().contains("AUTH_SECRET"));
        let error = crate::domain::intelligence::IntelligenceProviderError::Unauthorized{message:"AUTH_SECRET".into()};
        assert!(!provider_error(&error).to_string().contains("AUTH_SECRET"));
    }
    #[cfg(all(feature = "discovery-diagnostics", unix))]
    #[test]
    fn diagnostics_hash_matches_sorted_wire_json_without_domain_prefix() {
        assert_eq!(
            request_hash(&json!({"b":2,"a":1})).unwrap(),
            "43258cff783fe7036d8a43033f830adfc60ec037382473548ac742b888292777"
        );
    }
}
