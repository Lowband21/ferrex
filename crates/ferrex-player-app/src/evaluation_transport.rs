//! Explicit private commands through the player's existing signed-in ApiService.
//! No credentials, alternate client, automatic inference, or product result writes.
mod inbox;

use crate::{
    common::messages::{ContentTaskAuthority, DomainMessage},
    infra::services::{api::ApiService, auth::AuthService},
    state::State,
};
use chrono::{DateTime, Utc};
use ferrex_core::{
    api::types::{
        lab::ProposalStatus, search::GlobalSearchRequest, semantic_discovery::*,
    },
    domain::content_access::ContentAccessSnapshot,
};
use iced::Subscription;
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
    fn matches(&self, s: &ContentAccessSnapshot) -> bool {
        s.is_current_at(Utc::now())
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
    StartDiscovery {
        request: DiscoveryRequest,
    },
    RefineDiscovery {
        request: DiscoveryRefinementRequest,
    },
    ReadOperation {
        request_id: Uuid,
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
    fn inference(&self) -> bool {
        matches!(
            self,
            Self::StartDiscovery { .. } | Self::RefineDiscovery { .. }
        )
    }
    fn request_id(&self) -> Option<Uuid> {
        match self {
            Self::StartDiscovery { request } => Some(request.request_id),
            Self::RefineDiscovery { request } => Some(request.request_id),
            Self::ReadOperation { request_id } => Some(*request_id),
            Self::ReadEvents {
                target: Target::Request { request_id },
                ..
            }
            | Self::CancelDiscovery {
                target: Target::Request { request_id },
            } => Some(*request_id),
            _ => None,
        }
    }
    fn effective_request(&self) -> Result<Value, String> {
        match self {
            Self::StartDiscovery { request } => serde_json::to_value(request),
            Self::RefineDiscovery { request } => serde_json::to_value(request),
            _ => serde_json::to_value(self),
        }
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
        if self.version != 1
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
        self.scope.api_identity.hash(h);
        if let Some(s) = &self.scope.snapshot {
            s.server_id.hash(h);
            s.policy_revision.hash(h);
            s.corpus_revision.hash(h);
            s.permitted_library_ids.hash(h);
        }
        self.displayed_proposal.hash(h);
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
    let Some(scope) = ContentTaskAuthority::capture(state) else {
        return Subscription::none();
    };
    if !scope.is_current(state)
        || scope.snapshot.is_none()
        || state.domains.search.state.is_discovering
    {
        return Subscription::none();
    }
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
        iced::futures::stream::unfold(
            (context.clone(), None),
            |(context, mut inbox)| async move {
                tokio::time::sleep(Duration::from_millis(500)).await;
                if inbox.is_none() {
                    // Invalid configuration stays inert. Never log command contents or auth state.
                    inbox = Inbox::open(context.root.clone()).ok();
                }
                if let Some(inbox) = &inbox {
                    if let Ok(Some((command, source_hash))) = inbox.next() {
                        let Some(mut session) = context.auth.session_changes()
                        else {
                            return None;
                        };
                        // AuthService clones its long-lived receiver. Establish
                        // this command's baseline before fencing later changes.
                        drop(session.borrow_and_update());
                        let fresh_session = || {
                            !session.has_changed().unwrap_or(true)
                                && session.borrow().user().is_some_and(|u| {
                                    u.id == context.scope.account_id
                                })
                        };
                        let Some(snapshot) = &context.scope.snapshot else {
                            return None;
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
                        )
                        .await;
                        let receipt = match result {
                            Ok(mut receipt) => {
                                receipt["source_command_sha256"] =
                                    json!(source_hash);
                                receipt
                            }
                            Err(status) => {
                                json!({"version":1, "driver":"ferrex-private-discovery-v1", "command_id":command.command_id,
                            "scenario":command.scenario,"stage":command.stage,"request_id":command.action.request_id(),
                            "source_command_sha256":source_hash,"status":status,"recorded_at":Utc::now(),
                            "recovery":"Read the original operation; never replay inference automatically."})
                            }
                        };
                        let _ = inbox.write_new(
                            "receipts",
                            &format!("{}.json", command.command_id),
                            &receipt,
                        );
                    }
                }
                Some((DomainMessage::NoOp, (context, inbox)))
            },
        )
    })
}

async fn checked_snapshot(
    api: &dyn ApiService,
    binding: &Binding,
    current: &impl Fn() -> bool,
) -> Result<ContentAccessSnapshot, String> {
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
    displayed_proposal: Option<Uuid>,
    current: impl Fn() -> bool,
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
    let effective = command.action.effective_request()?;
    let hash = digest(
        &serde_json::to_vec(&effective)
            .map_err(|_| "request_encoding_failed")?,
    );
    let pre = tokio::time::timeout(
        Duration::from_secs(15),
        checked_snapshot(api, binding, &current),
    )
    .await
    .map_err(|_| "authorization_timeout")??;
    if command.action.inference() {
        let admission = inbox.admission(command, binding, &hash)?;
        let profiles = api
            .discovery_profiles()
            .await
            .map_err(|_| "profile_unavailable")?;
        if !profiles.iter().any(|p| {
            p.id == "super" && p.is_default && p.model == admission.model
        }) {
            return Err("profile_mismatch".into());
        }
        checked_snapshot(api, binding, &current).await?;
        if command.expires_at <= Utc::now() {
            return Err("admission_expired".into());
        }
        inbox.claim_request(command, &hash)?;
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
                json!({"binding":binding,"profiles":profiles,"search":search,"displayed_proposal_id":displayed_proposal})
            }
            Action::StartDiscovery { request } => json!(api.start_discovery(request.clone()).await.map_err(|_| "uncertain; read_original_request")?),
            Action::RefineDiscovery { request } => json!(api.refine_discovery(request.clone()).await.map_err(|_| "uncertain; read_original_request")?),
            Action::ReadOperation { request_id } => {
                let op = api.read_discovery_operation(*request_id).await.map_err(|_| "operation_unavailable")?;
                if op.request_id != *request_id || op.authority != binding.authority { return Err("stale_authority"); }
                json!(op)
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
        json!({"version":1,"driver":"ferrex-private-discovery-v1","package_version":env!("CARGO_PKG_VERSION"),
        "command_id":command.command_id,"scenario":command.scenario,"stage":command.stage,
        "request_id":command.action.request_id(),"status":"complete","started_at":started,"received_at":Utc::now(),
        "effective_request":effective,"effective_request_sha256":hash,"pre_authority":pre,"post_authority":post,
        "response_bytes":output_bytes.len(),"response_sha256":digest(&output_bytes),"response":response}),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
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
        responses: Vec<(String, String)>,
    ) -> (
        crate::infra::adapters::api_client_adapter::ApiClientAdapter,
        Arc<Mutex<Vec<(String, Value)>>>,
        tokio::task::JoinHandle<()>,
    ) {
        let listener =
            tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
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
                socket.write_all(response.as_bytes()).await.unwrap();
            }
        });
        let client = Arc::new(crate::infra::api_client::ApiClient::new(url));
        // Synthetic loopback-only session. Never inspect a real auth store.
        client
            .set_token(Some(ferrex_core::player_prelude::AuthToken {
                access_token: "capture-fixture-access".into(),
                refresh_token: "capture-fixture-refresh".into(),
                expires_in: 900,
                session_id: None,
                device_session_id: None,
                user_id: None,
                scope: Default::default(),
            }))
            .await;
        let api =
            crate::infra::adapters::api_client_adapter::ApiClientAdapter::new(
                client,
            );
        (api, calls, handle)
    }
    fn discovery() -> DiscoveryRequest {
        DiscoveryRequest {
            pipeline: Default::default(),
            request_id: Uuid::new_v4(),
            prompt: "Exact approved fixture prompt".into(),
            library_ids: vec![],
            filters: Default::default(),
            reference_media_ids: vec![],
            pinned_media_ids: vec![],
            target_count: 2,
            use_watch_history: false,
            language: None,
        }
    }
    fn admit(inbox: &Inbox, command: &Command, binding: &Binding) {
        let hash = digest(
            &serde_json::to_vec(&command.action.effective_request().unwrap())
                .unwrap(),
        );
        inbox
            .write_new(
                "admissions",
                &format!("{}.json", command.command_id),
                &Admission {
                    version: 1,
                    command_id: command.command_id,
                    scenario: command.scenario.clone(),
                    stage: command.stage.clone(),
                    request_id: command.action.request_id().unwrap(),
                    effective_request_sha256: hash,
                    expected_authority: binding.clone(),
                    model: NEMOTRON_MODEL.into(),
                    expires_at: command.expires_at,
                },
            )
            .unwrap();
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
            version: 1,
            command_id: Uuid::new_v4(),
            scenario: "fixture".into(),
            stage: "preflight".into(),
            expires_at: Utc::now() + chrono::Duration::minutes(5),
            expected_authority: None,
            action: Action::Preflight { search: None },
        }
    }
    #[tokio::test]
    async fn missing_or_stale_authority_cannot_dispatch_inference() {
        use crate::infra::testing::stubs::TestApiService;
        let api = TestApiService::default();
        let root = private_temp();
        let inbox = Inbox::open(root.path().into()).unwrap();
        let binding = Binding {
            server_url: "http://localhost:3000".into(),
            authority: DiscoveryAuthority {
                owner_id: Uuid::new_v4(),
                server_id: Uuid::new_v4(),
                policy_revision: 1,
                corpus_revision: 1,
            },
            permitted_library_ids: vec![],
        };
        let mut c = command();
        c.action = Action::StartDiscovery {
            request: DiscoveryRequest {
                pipeline: Default::default(),
                request_id: Uuid::new_v4(),
                prompt: "fixture".into(),
                library_ids: vec![],
                filters: Default::default(),
                reference_media_ids: vec![],
                pinned_media_ids: vec![],
                target_count: 2,
                use_watch_history: false,
                language: None,
            },
        };
        assert!(
            process(&api, &inbox, &c, &binding, None, || true)
                .await
                .is_err()
        );
        c.expected_authority = Some(binding.clone());
        assert!(
            process(&api, &inbox, &c, &binding, None, || false)
                .await
                .is_err()
        );
        c.expected_authority
            .as_mut()
            .unwrap()
            .authority
            .policy_revision += 1;
        assert!(
            process(&api, &inbox, &c, &binding, None, || true)
                .await
                .is_err()
        );
        assert!(api.discovery_requests().is_empty());
        assert!(!api.supports_private_discovery_capture());
    }

    #[tokio::test]
    async fn admitted_start_and_refinement_preserve_payload_and_never_reclaim_identity()
     {
        for action in [
            Action::StartDiscovery {
                request: discovery(),
            },
            Action::RefineDiscovery {
                request: DiscoveryRefinementRequest {
                    continue_evaluation: false,
                    reviewed_media_ids: None,
                    request_id: Uuid::new_v4(),
                    base_proposal_id: Uuid::new_v4(),
                    base_revision: "opaque-reviewed-revision".into(),
                    scope: DiscoveryRefinementScope::Remaining,
                    steering: DiscoverySteering {
                        target: DiscoveryRefinementTarget::Results,
                        instruction: "More atmospheric".into(),
                    },
                    keep_media_ids: vec![],
                    exclude_media_ids: vec![],
                },
            },
        ] {
            let (binding, snapshot) = binding();
            let temp = private_temp();
            let inbox = Inbox::open(temp.path().into()).unwrap();
            let mut c = command();
            c.action = action;
            c.expected_authority = Some(binding.clone());
            admit(&inbox, &c, &binding);
            let ack = DiscoveryStartResponse {
                proposal_id: Uuid::new_v4(),
                run_id: Uuid::new_v4(),
            };
            let (api, calls, server) = server(vec![
                json_response(&snapshot),
                json_response(vec![DiscoveryProviderProfile {
                    id: "super".into(),
                    model: NEMOTRON_MODEL.into(),
                    is_default: true,
                    max_output_tokens: 2500,
                }]),
                json_response(&snapshot),
                json_response(&ack),
                json_response(&snapshot),
            ])
            .await;
            let receipt = process(&api, &inbox, &c, &binding, None, || true)
                .await
                .unwrap();
            server.await.unwrap();
            let calls = calls.lock().unwrap();
            assert_eq!(calls.len(), 5);
            assert_eq!(calls[3].1, c.action.effective_request().unwrap());
            assert_eq!(
                receipt["response"]["proposal_id"],
                ack.proposal_id.to_string()
            );
            assert!(
                inbox
                    .claim_request(
                        &c,
                        receipt["effective_request_sha256"].as_str().unwrap()
                    )
                    .is_err()
            );
            assert!(
                temp.path()
                    .join("requests")
                    .join(format!("{}.json", c.action.request_id().unwrap()))
                    .is_file()
            );
        }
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
        let (api, calls, server) = server(vec![
            json_response(&snapshot),
            json_response(&record),
            ("text/event-stream".into(), format!("data: {event}\n\n")),
            json_response(&snapshot),
        ])
        .await;
        let receipt = process(&api, &inbox, &c, &binding, None, || true)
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
        let (api, _, server) = server(vec![
            json_response(&snapshot),
            json_response(&record),
            json_response(&changed),
        ])
        .await;
        let error = process(&api, &inbox, &c, &binding, None, || true)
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
