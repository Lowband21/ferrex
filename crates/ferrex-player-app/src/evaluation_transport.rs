//! Explicit private commands through the player's existing signed-in ApiService.
//! No credentials, alternate client, automatic inference, or product result writes.
mod inbox;

use chrono::{DateTime, Utc};
use ferrex_core::{
    api::types::{
        lab::ProposalStatus, search::GlobalSearchRequest, semantic_discovery::*,
    },
    domain::content_access::ContentAccessSnapshot,
};
use ferrex_player_api::content_access::{self, ContentAccessReceipt};
use ferrex_player_api::services::api::ApiService;
use ferrex_player_auth::AuthService;
use ferrex_player_ui::domains::ui::exploration::{self, diagnostics};
use ferrex_player_ui::{
    common::messages::{ContentTaskAuthority, DomainMessage},
    state::State,
};
use iced::Subscription;
use iced::futures::SinkExt;
use inbox::{Inbox, digest};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    hash::{Hash, Hasher},
    path::PathBuf,
    sync::Arc,
    time::Duration,
};
use uuid::Uuid;

pub use inbox::Admission;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Binding {
    pub server_url: String,
    pub authority: DiscoveryAuthority,
    pub permitted_library_ids: Vec<ferrex_model::LibraryId>,
}
impl Binding {
    fn from_snapshot(server_url: String, s: &ContentAccessSnapshot) -> Self {
        Self {
            server_url,
            authority: DiscoveryAuthority {
                owner_id: s.account_id,
                server_id: s.server_id,
                policy_revision: s.policy_revision,
                corpus_revision: s.corpus_revision,
            },
            permitted_library_ids: s.permitted_library_ids.clone(),
        }
    }
    fn matches(&self, s: &ContentAccessReceipt) -> bool {
        s.is_current(content_access::now())
            && Self::from_snapshot(self.server_url.clone(), s) == *self
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Command {
    pub version: u32,
    pub command_id: Uuid,
    pub scenario: String,
    pub stage: String,
    pub expires_at: DateTime<Utc>,
    pub expected_authority: Option<Binding>,
    pub action: Action,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Target {
    Request { request_id: Uuid },
    Proposal { proposal_id: Uuid },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "operation", rename_all = "snake_case", deny_unknown_fields)]
pub enum Action {
    Preflight {
        search: Option<GlobalSearchRequest>,
    },
    NativeState,
    PrepareDiscover {
        prompt: String,
        target_count: usize,
    },
    PrepareContinue,
    PrepareRefine {
        instruction: String,
    },
    DispatchPrepared {
        request_id: Uuid,
        effective_request_sha256: String,
    },
    ReadOperation {
        request_id: Uuid,
    },
    ReadEvaluatedEvidence {
        proposal_id: Uuid,
        query: ferrex_core::api::types::semantic_discovery::DiscoveryEvidenceExportRequest,
    },
    ReadProposal {
        proposal_id: Uuid,
    },
    ReadEvents {
        target: Target,
        after_sequence: Option<i32>,
        limit: u16,
    },
    CancelDiscovery {
        target: Target,
    },
}
impl Action {
    fn request_id(&self) -> Option<Uuid> {
        match self {
            Self::DispatchPrepared { request_id, .. }
            | Self::ReadOperation { request_id }
            | Self::ReadEvents {
                target: Target::Request { request_id },
                ..
            }
            | Self::CancelDiscovery {
                target: Target::Request { request_id },
            } => Some(*request_id),
            Self::ReadEvaluatedEvidence { query, .. } => Some(query.export_id),
            _ => None,
        }
    }
    fn effective_request(&self) -> Result<Value, String> {
        serde_json::to_value(self)
            .map_err(|_| "Cannot encode typed command".into())
    }
}
impl Command {
    fn validate(&self) -> Result<(), String> {
        let label = |s: &str| {
            !s.is_empty()
                && s.len() <= 128
                && s.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
        };
        if self.version != 2
            || self.command_id.is_nil()
            || !label(&self.scenario)
            || !label(&self.stage)
            || self.expires_at <= Utc::now()
            || self.action.request_id().is_some_and(|id| id.is_nil())
        {
            return Err("Invalid or expired capture command".into());
        }
        if !matches!(self.action, Action::Preflight { .. })
            && self.expected_authority.is_none()
        {
            return Err("A verified authority is required".into());
        }
        if let Action::ReadEvaluatedEvidence { proposal_id, query } =
            &self.action
        {
            if proposal_id.is_nil()
                || !query.valid()
                || query.export_id != self.command_id
            {
                return Err("Invalid frozen evidence export binding".into());
            }
        }
        if let Action::ReadEvents {
            limit,
            after_sequence,
            ..
        } = self.action
        {
            if !(1..=256).contains(&limit)
                || after_sequence.is_some_and(|s| s < 0)
            {
                return Err("Invalid event replay bounds".into());
            }
        }
        Ok(())
    }
}

#[derive(Clone)]
struct Context {
    root: PathBuf,
    scope: ContentTaskAuthority,
    api: Arc<dyn ApiService>,
    auth: Arc<dyn AuthService>,
    displayed_proposal: Option<Uuid>,
}
impl Hash for Context {
    fn hash<H: Hasher>(&self, h: &mut H) {
        self.root.hash(h);
        self.scope.account_id.hash(h);
        self.scope.server_url.hash(h);
        self.scope.authority.epoch.hash(h);
        if let Some(s) = &self.scope.snapshot {
            s.server_id.hash(h);
            s.policy_revision.hash(h);
            s.corpus_revision.hash(h);
            s.permitted_library_ids.hash(h);
        }
        // Native results change while a command is being receipted. Only
        // authentication/authority changes may replace this stream.
    }
}

pub fn requested() -> bool {
    std::env::var_os("FERREX_EVALUATION_INBOX").is_some()
}

pub fn subscription(state: &State) -> Subscription<DomainMessage> {
    let Some(root) = std::env::var_os("FERREX_EVALUATION_INBOX") else {
        return Subscription::none();
    };
    if state.design_preview.is_some()
        || cfg!(feature = "demo")
        || !state.api_service.supports_private_discovery_capture()
    {
        return Subscription::none();
    }
    let scope = ContentTaskAuthority::capture(state)
        .filter(|s| s.is_current(state) && s.snapshot.is_some());
    let Some(scope) = scope else {
        return Subscription::run_with(PathBuf::from(root), |root| {
            let root = root.clone();
            iced::stream::channel(1, async move |mut output| {
                let mut inbox = None;
                loop {
                    if inbox.is_none() {
                        inbox = Inbox::open(root.clone()).ok();
                    }
                    if let Some(inbox) = &inbox {
                        let _=inbox.status(&json!({"version":2,"feature":"discovery-diagnostics","status":"login_required","recorded_at":Utc::now()}));
                    }
                    // Retry a transient lock handoff while holding the successful
                    // lock until the authenticated subscription replaces us.
                    tokio::time::sleep(Duration::from_secs(1)).await;
                    if output.send(DomainMessage::NoOp).await.is_err() {
                        return;
                    }
                }
            })
        });
    };
    let data = Context {
        root: root.into(),
        scope,
        api: state.api_service.clone(),
        auth: state.domains.auth.state.auth_service.clone(),
        displayed_proposal: state.domains.search.state.discovery_id,
    };
    if data.auth.session_changes().is_none() {
        return Subscription::none();
    }
    Subscription::run_with(data, |context| {
        let context = context.clone();
        iced::stream::channel(1, async move |mut output| {
            let mut inbox = None;
            loop {
                tokio::time::sleep(Duration::from_millis(500)).await;
                if inbox.is_none() {
                    inbox = Inbox::open(context.root.clone()).ok();
                }
                let Some(inbox) = &inbox else {
                    continue;
                };
                let _=inbox.status(&json!({"version":2,"feature":"discovery-diagnostics","status":"authenticated","recorded_at":Utc::now()}));
                if let Ok(Some((command, source_hash))) = inbox.next() {
                    let Some(mut session) = context.auth.session_changes()
                    else {
                        return;
                    };
                    drop(session.borrow_and_update());
                    let fresh_session = || {
                        !session.has_changed().unwrap_or(true)
                            && session.borrow().user().is_some_and(|u| {
                                u.id == context.scope.account_id
                            })
                    };
                    let Some(snapshot) = &context.scope.snapshot else {
                        return;
                    };
                    let binding = Binding::from_snapshot(
                        context.scope.server_url.clone(),
                        snapshot,
                    );
                    let result = process(
                        &*context.api,
                        inbox,
                        &command,
                        &binding,
                        context.displayed_proposal,
                        fresh_session,
                        Some((&mut output, &context.scope)),
                    )
                    .await;
                    let receipt = match result {
                        Ok(mut value) => {
                            value["source_command_sha256"] = json!(source_hash);
                            value
                        }
                        Err(status) => {
                            json!({"version":2,"driver":"ferrex-native-discovery-v2","command_id":command.command_id,"scenario":command.scenario,"stage":command.stage,"request_id":command.action.request_id(),"source_command_sha256":source_hash,"status":status,"recorded_at":Utc::now(),"recovery":"Read the original operation; never replay inference automatically."})
                        }
                    };
                    let _ = inbox.write_new(
                        "receipts",
                        &format!("{}.json", command.command_id),
                        &receipt,
                    );
                }
            }
        })
    })
}

type NativeBridge<'a> = Option<(
    &'a mut iced::futures::channel::mpsc::Sender<DomainMessage>,
    &'a ContentTaskAuthority,
)>;
async fn native(
    bridge: &mut NativeBridge<'_>,
    binding: &Binding,
    action: diagnostics::Action,
) -> Result<Value, String> {
    let Some((output, scope)) = bridge.as_mut() else {
        return Err("native_controller_unavailable".into());
    };
    let (tx, rx) = tokio::sync::oneshot::channel();
    output
        .send(DomainMessage::ContentScoped {
            authority: (*scope).clone(),
            message: Box::new(exploration::message(
                exploration::Message::Diagnostic(diagnostics::Envelope {
                    action,
                    authority: binding.authority.clone(),
                    reply: Arc::new(std::sync::Mutex::new(Some(tx))),
                }),
            )),
        })
        .await
        .map_err(|_| "native_controller_unavailable")?;
    tokio::time::timeout(Duration::from_secs(10), rx)
        .await
        .map_err(|_| "native_controller_timeout")?
        .map_err(|_| "stale_native_controller")?
}

async fn checked_snapshot(
    api: &dyn ApiService,
    binding: &Binding,
    current: &impl Fn() -> bool,
) -> Result<ContentAccessReceipt, String> {
    if !current() {
        return Err("stale_authority".into());
    }
    let s = api
        .fetch_content_access_snapshot()
        .await
        .map_err(|_| "authorization_unavailable")?;
    if !current() || !binding.matches(&s) {
        return Err("stale_authority".into());
    }
    Ok(s)
}

async fn target_record(
    api: &dyn ApiService,
    target: &Target,
    binding: &Binding,
) -> Result<DiscoveryRunRecord, String> {
    match target {
        Target::Request { request_id } => {
            let operation = api
                .read_discovery_operation(*request_id)
                .await
                .map_err(|_| "operation_unavailable")?;
            if operation.request_id != *request_id
                || operation.authority != binding.authority
            {
                return Err("stale_authority".into());
            }
            Ok(operation.record)
        }
        Target::Proposal { proposal_id } => {
            let record = api
                .read_discovery(*proposal_id)
                .await
                .map_err(|_| "proposal_unavailable")?;
            if record.proposal_id != *proposal_id {
                return Err("proposal_identity_mismatch".into());
            }
            Ok(record)
        }
    }
}

async fn process(
    api: &dyn ApiService,
    inbox: &Inbox,
    command: &Command,
    binding: &Binding,
    _displayed_proposal: Option<Uuid>,
    current: impl Fn() -> bool,
    mut bridge: NativeBridge<'_>,
) -> Result<Value, String> {
    command.validate()?;
    if !current()
        || command
            .expected_authority
            .as_ref()
            .is_some_and(|expected| expected != binding)
    {
        return Err("stale_authority".into());
    }
    let started = Utc::now();
    let mut effective = command.action.effective_request()?;
    let mut hash = digest(
        &serde_json::to_vec(&effective)
            .map_err(|_| "request_encoding_failed")?,
    );
    let pre = tokio::time::timeout(
        Duration::from_secs(15),
        checked_snapshot(api, binding, &current),
    )
    .await
    .map_err(|_| "authorization_timeout")??;
    let mut admitted_caps = None;
    if let Action::DispatchPrepared {
        request_id,
        effective_request_sha256,
    } = &command.action
    {
        let state =
            native(&mut bridge, binding, diagnostics::Action::State).await?;
        let prepared = &state["prepared"];
        if prepared["request_id"] != json!(request_id)
            || prepared["effective_request_sha256"]
                != json!(effective_request_sha256)
        {
            return Err("prepared_request_mismatch".into());
        }
        effective = prepared["effective_request"].clone();
        hash = digest(
            &serde_json::to_vec(&effective)
                .map_err(|_| "request_encoding_failed")?,
        );
        let admission = inbox.admission(command, binding, &hash)?;
        let caps = api
            .discovery_pipeline_capabilities()
            .await
            .map_err(|_| "capabilities_unavailable")?;
        if diagnostics::digest(&Some(&caps)) != admission.capabilities_sha256
            || prepared["pipeline"] != json!(admission.pipeline)
            || !caps.enabled
            || !matches!(caps.version, 1 | 2 | 3)
            || !caps.profiles.contains(&DiscoveryPipelineProfile::Hosted)
            || admission.pipeline.planner_profile
                != DiscoveryPipelineProfile::Hosted
            || admission.pipeline.selector_profile
                != DiscoveryPipelineProfile::Hosted
            || (admission.pipeline.classifier_enabled
                && !caps.classifier_available)
            || admission.pipeline.max_evaluated_candidates
                > caps.max_evaluated_candidates
        {
            return Err("capabilities_mismatch".into());
        }
        checked_snapshot(api, binding, &current).await?;
        if command.expires_at <= Utc::now() {
            return Err("admission_expired".into());
        }
        inbox.claim_request(command, &hash)?;
        admitted_caps = Some(admission.capabilities_sha256);
    }
    if !current() {
        return Err("stale_authority".into());
    }
    let response = tokio::time::timeout(Duration::from_secs(30), async {
        let value = match &command.action {
            Action::Preflight { search } => {
                let profiles = api.discovery_profiles().await.map_err(|_| "profile_unavailable")?;
                let search = if let Some(request) = search {
                    Some(api.global_search(request.clone()).await.map_err(|_| "search_unavailable")?)
                } else { None };
                let caps=api.discovery_pipeline_capabilities().await.map_err(|_|"capabilities_unavailable")?;
                let native_state=native(&mut bridge,binding,diagnostics::Action::State).await.map_err(|_|"native_controller_unavailable")?;
                json!({"binding":binding,"profiles":profiles,"capabilities":caps,"capabilities_sha256":diagnostics::digest(&Some(&caps)),"search":search,"displayed_proposal_id":native_state["current"]["record"]["proposal_id"],"native_state":native_state,"parallel_funding":"Separate server configuration and ledger; not authorized by model capabilities."})
            }
            Action::NativeState=>native(&mut bridge,binding,diagnostics::Action::State).await.map_err(|_|"native_state_unavailable")?,
            Action::PrepareDiscover {prompt,target_count}=>native(&mut bridge,binding,diagnostics::Action::PrepareDiscover {prompt:prompt.clone(),target_count:*target_count}).await.map_err(|_|"native_preparation_rejected; read_native_state")?,
            Action::PrepareContinue=>native(&mut bridge,binding,diagnostics::Action::PrepareContinue).await.map_err(|_|"native_preparation_rejected; read_native_state")?,
            Action::PrepareRefine {instruction}=>native(&mut bridge,binding,diagnostics::Action::PrepareRefine {instruction:instruction.clone()}).await.map_err(|_|"native_preparation_rejected; read_native_state")?,
            Action::DispatchPrepared {request_id,effective_request_sha256}=>native(&mut bridge,binding,diagnostics::Action::Dispatch {request_id:*request_id,effective_request_sha256:effective_request_sha256.clone(),capabilities_sha256:admitted_caps.clone().ok_or("missing_admission")?,expires_at:command.expires_at}).await.map_err(|_|"native_dispatch_uncertain; read_original_request")?,
            Action::ReadOperation { request_id } => {
                let op = api.read_discovery_operation(*request_id).await.map_err(|_| "operation_unavailable")?;
                if op.request_id != *request_id || op.authority != binding.authority { return Err("stale_authority"); }
                json!(op)
            }
            Action::ReadEvaluatedEvidence { proposal_id, query } => {
                let page = api.discovery_evaluated_evidence(*proposal_id, query.clone()).await.map_err(|_| "evidence_export_unavailable")?;
                if page.version != 1 || page.proposal_id != *proposal_id || page.evaluation.revision != query.evaluation_revision
                    || page.offset != query.offset || page.items.len() > query.limit || page.total != page.evaluation.evaluated_count
                    || page.offset > page.total || page.items.len() != query.limit.min(page.total - page.offset)
                    || page.next_offset != ((page.offset + page.items.len() < page.total).then_some(page.offset + page.items.len())) {
                    return Err("evidence_export_binding_changed");
                }
                json!(page)
            }
            Action::ReadProposal { proposal_id } => json!(target_record(api, &Target::Proposal { proposal_id: *proposal_id }, binding).await.map_err(|_| "proposal_unavailable")?),
            Action::ReadEvents { target, after_sequence, limit } => {
                let record = target_record(api, target, binding).await.map_err(|_| "operation_unavailable")?;
                let events = api.read_discovery_events(record.run_id, *after_sequence, *limit).await.map_err(|_| "event_replay_unavailable")?;
                json!({"proposal_id":record.proposal_id,"run_id":record.run_id,"status_at_read":record.status,
                    "terminal_at_read":matches!(record.status, ProposalStatus::Succeeded | ProposalStatus::Failed | ProposalStatus::Cancelled),"replay":events})
            }
            Action::CancelDiscovery { target } => {
                let record = target_record(api, target, binding).await.map_err(|_| "operation_unavailable")?;
                api.cancel_discovery(record.proposal_id).await.map_err(|_| "cancellation_uncertain")?;
                json!({"proposal_id":record.proposal_id,"cancellation_requested":true})
            }
        };
        Ok::<Value, &str>(value)
    }).await.map_err(|_| "uncertain; read_original_request")?.map_err(str::to_owned)?;
    let post = tokio::time::timeout(
        Duration::from_secs(15),
        checked_snapshot(api, binding, &current),
    )
    .await
    .map_err(|_| "authorization_timeout")??;
    let output_bytes = serde_json::to_vec(&response)
        .map_err(|_| "response_encoding_failed")?;
    if output_bytes.len() as u64 > inbox::MAX_BYTES {
        return Err("response_too_large".into());
    }
    if !current() {
        return Err("stale_authority".into());
    }
    // All restricted content stays in one atomically published private receipt.
    Ok(
        json!({"version":2,"driver":"ferrex-native-discovery-v2","package_version":env!("CARGO_PKG_VERSION"),
        "command_id":command.command_id,"scenario":command.scenario,"stage":command.stage,
        "request_id":command.action.request_id(),"status":"complete","started_at":started,"received_at":Utc::now(),
        "effective_request":effective,"effective_request_sha256":hash,"pre_authority":pre.snapshot(),"post_authority":post.snapshot(),
        "response_bytes":output_bytes.len(),"response_sha256":digest(&output_bytes),"response":response}),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use ferrex_player_api::testing::stubs::api::access_receipt;
    use std::sync::Mutex;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    mod native_loopback;
    fn binding() -> (Binding, ContentAccessSnapshot) {
        let snapshot = ContentAccessSnapshot {
            account_id: Uuid::new_v4(),
            server_id: Uuid::new_v4(),
            policy_revision: 1,
            corpus_revision: 1,
            permitted_library_ids: vec![],
            verified_at: Utc::now(),
            expires_at: Utc::now() + chrono::Duration::hours(1),
        };
        (
            Binding::from_snapshot("http://fixture".into(), &snapshot),
            snapshot,
        )
    }
    fn json_response(value: impl Serialize) -> (String, String) {
        (
            "application/json".into(),
            json!({"status":"success","data":value}).to_string(),
        )
    }
    async fn server(
        snapshot: &ContentAccessSnapshot,
        responses: Vec<(String, String)>,
        mut replacement: Option<ContentAccessSnapshot>,
    ) -> (
        ferrex_player_api::ApiClientAdapter,
        Arc<Mutex<Vec<(String, Value)>>>,
        tokio::task::JoinHandle<()>,
    ) {
        let listener =
            tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let client = Arc::new(ferrex_player_api::ApiClient::new(url));
        // Synthetic loopback-only session. Never inspect a real auth store.
        client
            .set_token(Some(ferrex_core::player_prelude::AuthToken {
                access_token: "capture-fixture-access".into(),
                refresh_token: "capture-fixture-refresh".into(),
                expires_in: 900,
                session_id: None,
                device_session_id: None,
                user_id: Some(snapshot.account_id),
                scope: Default::default(),
            }))
            .await;
        // The connection lifecycle publishes the receipt locally. Reading
        // it before and after the operation makes no HTTP requests.
        client.publish_content_access(Some(access_receipt(snapshot.clone())));
        let publisher = client.clone();
        let calls = Arc::new(Mutex::new(Vec::new()));
        let seen = calls.clone();
        let handle = tokio::spawn(async move {
            for (kind, body) in responses {
                let (mut socket, _) = tokio::time::timeout(
                    Duration::from_secs(10),
                    listener.accept(),
                )
                .await
                .unwrap()
                .unwrap();
                let mut wire = Vec::new();
                let mut buffer = [0; 4096];
                let (head, end, size) = loop {
                    let n = socket.read(&mut buffer).await.unwrap();
                    assert!(n > 0);
                    wire.extend_from_slice(&buffer[..n]);
                    if let Some(end) =
                        wire.windows(4).position(|b| b == b"\r\n\r\n")
                    {
                        let head =
                            String::from_utf8(wire[..end].to_vec()).unwrap();
                        let size = head
                            .lines()
                            .find_map(|line| {
                                line.to_ascii_lowercase()
                                    .strip_prefix("content-length:")
                                    .map(|s| s.trim().parse::<usize>().unwrap())
                            })
                            .unwrap_or(0);
                        break (head, end + 4, size);
                    }
                };
                while wire.len() < end + size {
                    let n = socket.read(&mut buffer).await.unwrap();
                    assert!(n > 0);
                    wire.extend_from_slice(&buffer[..n]);
                }
                let request = if size == 0 {
                    Value::Null
                } else {
                    serde_json::from_slice(&wire[end..end + size]).unwrap()
                };
                seen.lock()
                    .unwrap()
                    .push((head.lines().next().unwrap().into(), request));
                let response = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: {kind}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                if let Some(changed) = replacement.take() {
                    publisher
                        .publish_content_access(Some(access_receipt(changed)));
                }
                socket.write_all(response.as_bytes()).await.unwrap();
            }
        });
        let api = ferrex_player_api::ApiClientAdapter::new(client);
        (api, calls, handle)
    }
    fn private_temp() -> tempfile::TempDir {
        use std::os::unix::fs::PermissionsExt;
        let temp = tempfile::tempdir().unwrap();
        std::fs::set_permissions(
            temp.path(),
            std::fs::Permissions::from_mode(0o700),
        )
        .unwrap();
        temp
    }
    pub(super) fn command() -> Command {
        Command {
            version: 2,
            command_id: Uuid::new_v4(),
            scenario: "fixture".into(),
            stage: "preflight".into(),
            expires_at: Utc::now() + chrono::Duration::minutes(5),
            expected_authority: None,
            action: Action::Preflight { search: None },
        }
    }
    #[tokio::test]
    async fn frozen_export_uses_bound_authenticated_get_without_dispatch() {
        use ferrex_core::api::types::semantic_discovery::*;
        let (binding, snapshot) = binding();
        let temp = private_temp();
        let inbox = Inbox::open(temp.path().into()).unwrap();
        let proposal_id = Uuid::new_v4();
        let mut c = command();
        c.expected_authority = Some(binding.clone());
        let query = DiscoveryEvidenceExportRequest {
            export_id: c.command_id,
            evaluation_revision: "a".repeat(64),
            offset: 0,
            limit: 4,
        };
        c.action = Action::ReadEvaluatedEvidence {
            proposal_id,
            query: query.clone(),
        };
        c.validate().unwrap();
        assert_eq!(
            c.action.effective_request().unwrap(),
            query.admission_body(proposal_id)
        );
        let page = json!({"version":1,"proposal_id":proposal_id,"run_id":Uuid::new_v4(),
            "evaluation":{"version":2,"revision":query.evaluation_revision,"query_plan_revision":"fixture","evaluated_count":0,"classified_count":0,"inspected_count":0,"complete":true,"partial_reason":null},
            "query_plan":{"version":3,"explicit_filters":{},"hard_filters":{},"semantic_criteria":[],"assumptions":[],"recognized_clauses":[],"conflicts":[]},
            "request":{"request_id":Uuid::new_v4(),"pipeline":DiscoveryPipelineOptions::default(),"prompt":"Frozen fixture","target_count":2,"use_watch_history":false,"language":null},
            "items":[],"offset":0,"next_offset":null,"total":0});
        let (api, calls, server) =
            server(&snapshot, vec![json_response(&page)], None).await;
        let receipt = process(&api, &inbox, &c, &binding, None, || true, None)
            .await
            .unwrap();
        server.await.unwrap();
        let calls = calls.lock().unwrap();
        assert_eq!(calls.len(), 1);
        assert!(calls.iter().all(|(line, _)| line.starts_with("GET ")));
        assert!(calls[0].0.contains("/evaluated-evidence?"));
        assert!(calls[0].0.contains(&format!("export_id={}", c.command_id)));
        assert!(calls[0].0.contains(&format!(
            "evaluation_revision={}",
            query.evaluation_revision
        )));
        assert_eq!(receipt["pre_authority"], json!(snapshot));
        assert_eq!(receipt["post_authority"], json!(snapshot));
        assert_eq!(receipt["response"]["proposal_id"], json!(proposal_id));
        assert_eq!(
            std::fs::read_dir(temp.path().join("requests"))
                .unwrap()
                .count(),
            0
        );
    }

    #[tokio::test]
    async fn failed_proposal_audit_is_read_only_and_retains_rejection_and_dispatch_events()
     {
        let (binding, snapshot) = binding();
        let temp = private_temp();
        let inbox = Inbox::open(temp.path().into()).unwrap();
        let proposal_id = Uuid::new_v4();
        let run_id = Uuid::new_v4();
        let mut c = command();
        c.expected_authority = Some(binding.clone());
        c.action = Action::ReadEvents {
            target: Target::Proposal { proposal_id },
            after_sequence: None,
            limit: 64,
        };
        let payload = json!({"model_dispatch_reservation":{"ordinal":1,"limit":3,"schema":"selection"},"rejected_references":[{"reference":"c1","reason":"identity mismatch"}]});
        let event = json!({"event_id":Uuid::new_v4(),"run_id":run_id,"sequence":1,"event_kind":"failed","payload":payload});
        let record = DiscoveryRunRecord {
            proposal_id,
            run_id,
            status: ProposalStatus::Failed,
            proposal: None,
            error: Some("No verified choices".into()),
            failure: None,
        };
        let (api, calls, server) = server(
            &snapshot,
            vec![
                json_response(&record),
                ("text/event-stream".into(), format!("data: {event}\n\n")),
            ],
            None,
        )
        .await;
        let receipt = process(&api, &inbox, &c, &binding, None, || true, None)
            .await
            .unwrap();
        server.await.unwrap();
        assert!(
            calls
                .lock()
                .unwrap()
                .iter()
                .all(|(line, _)| line.starts_with("GET "))
        );
        assert_eq!(
            receipt["response"]["replay"]["events"][0]["payload"],
            payload
        );
        assert_eq!(receipt["response"]["terminal_at_read"], true);
    }

    #[tokio::test]
    async fn changed_authority_discards_late_proposal_content() {
        let (binding, snapshot) = binding();
        let mut changed = snapshot.clone();
        changed.policy_revision += 1;
        let temp = private_temp();
        let inbox = Inbox::open(temp.path().into()).unwrap();
        let proposal_id = Uuid::new_v4();
        let mut c = command();
        c.expected_authority = Some(binding.clone());
        c.action = Action::ReadProposal { proposal_id };
        let record = DiscoveryRunRecord {
            proposal_id,
            run_id: Uuid::new_v4(),
            status: ProposalStatus::Failed,
            proposal: None,
            error: Some("private fixture content".into()),
            failure: None,
        };
        let (api, _, server) =
            server(&snapshot, vec![json_response(&record)], Some(changed))
                .await;
        let error = process(&api, &inbox, &c, &binding, None, || true, None)
            .await
            .unwrap_err();
        server.await.unwrap();
        assert_eq!(error, "stale_authority");
        assert_eq!(
            std::fs::read_dir(temp.path().join("receipts"))
                .unwrap()
                .count(),
            0
        );
    }
}
