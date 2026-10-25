//! Opt-in native controller bridge. Preparation invokes the same handlers as the
//! UI, but holds their exact request before `begin` mutates the operation journal.
use super::*;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::sync::{Arc, Mutex};

#[derive(Debug, Default)]
pub struct Session {
    pub enabled: bool,
    preparing: bool,
    prepared: Option<Prepared>,
    pub(super) admitted: Option<Uuid>,
    pub(super) admitted_capabilities:
        Option<(String, chrono::DateTime<chrono::Utc>)>,
}
#[derive(Debug)]
struct Prepared {
    command: Command,
    context: String,
    authority: DiscoveryAuthority,
    expires_at: chrono::DateTime<chrono::Utc>,
    pipeline: DiscoveryPipelineOptions,
}
#[derive(Clone, Debug)]
pub enum Action {
    State,
    PrepareDiscover {
        prompt: String,
        target_count: usize,
    },
    PrepareContinue,
    PrepareRefine {
        instruction: String,
    },
    Dispatch {
        request_id: Uuid,
        effective_request_sha256: String,
        capabilities_sha256: String,
        expires_at: chrono::DateTime<chrono::Utc>,
    },
}
#[derive(Clone)]
pub struct Envelope {
    pub action: Action,
    pub authority: DiscoveryAuthority,
    pub reply:
        Arc<Mutex<Option<tokio::sync::oneshot::Sender<Result<Value, String>>>>>,
}

impl std::fmt::Debug for Envelope {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DiagnosticEnvelope").finish_non_exhaustive()
    }
}

pub fn digest(value: &impl serde::Serialize) -> String {
    // Value uses sorted object keys, matching the inbox's canonical JSON bytes.
    let value =
        serde_json::to_value(value).expect("serializable diagnostic value");
    format!("{:x}", Sha256::digest(serde_json::to_vec(&value).unwrap()))
}
pub(super) fn active(state: &State) -> bool {
    state.domains.ui.state.exploration.diagnostics.enabled
        || (cfg!(target_os = "linux")
            && std::env::var_os("FERREX_EVALUATION_INBOX").is_some())
}
fn effective(command: &Command) -> Value {
    match command {
        Command::Discover(r) => json!(r),
        Command::Refine(r) => json!(r),
        _ => Value::Null,
    }
}
fn context(state: &State) -> String {
    let e = &state.domains.ui.state.exploration;
    let search = &state.domains.search.state;
    digest(
        &json!({"epoch":e.epoch,"journal":e.journal,"current":e.current,
        "query":search.query,"filters":search.filters,"library_id":search.library_id,
        "capabilities":e.pipeline_capabilities}),
    )
}
fn snapshot(state: &State) -> Value {
    let e = &state.domains.ui.state.exploration;
    let prepared = e.diagnostics.prepared.as_ref().map(|p| json!({
        "request_id":p.command.id(),"effective_request":effective(&p.command),
        "effective_request_sha256":digest(&effective(&p.command)),
        "pipeline":p.pipeline,"expires_at":p.expires_at,
        "authority":p.authority,
        "capabilities_sha256":digest(&e.pipeline_capabilities),
        "kind":match &p.command {Command::Discover(_)=>"discover", Command::Refine(r) if r.continue_evaluation=>"continue",_=>"refine"}
    }));
    json!({"ready":e.journal.is_some() && !e.loading && !e.blocked && e.quarantined.is_none(),
        "loading":e.loading,"busy":e.busy,"error":e.error,"capabilities":e.pipeline_capabilities,
        "capabilities_sha256":digest(&e.pipeline_capabilities),"prepared":prepared,
        "pending_request_id":e.pending().map(|p|p.command.id()),
        "current":e.current,"preview":e.preview,"failed_operation":e.failed_operation,
        "can_continue":e.can_continue()})
}

/// Called by the ordinary `begin`, including indirect/manual controller paths.
/// Only an exact admitted request may cross into the normal journal/network path.
pub(super) fn hold(state: &mut State, command: &Command) -> bool {
    let e = &state.domains.ui.state.exploration;
    if !active(state) {
        return false;
    }
    if e.diagnostics.admitted == Some(command.id()) {
        return false;
    }
    if !e.diagnostics.preparing
        || !matches!(command, Command::Discover(_) | Command::Refine(_))
    {
        state.domains.ui.state.exploration.error =
            Some("Discovery is controlled by the diagnostic inbox.".into());
        return true;
    }
    let Some((_, grant)) = authority(state) else {
        return true;
    };
    let pipeline = match command {
        Command::Discover(r) => r.pipeline.clone(),
        Command::Refine(_) => match &e.current {
            Some(op) => op.rule.pipeline.clone(),
            None => return true,
        },
        _ => return true,
    };
    let prepared = Prepared {
        command: command.clone(),
        context: context(state),
        authority: grant,
        expires_at: chrono::Utc::now() + chrono::Duration::minutes(10),
        pipeline,
    };
    state.domains.ui.state.exploration.diagnostics.prepared = Some(prepared);
    true
}

pub fn handle(state: &mut State, envelope: Envelope) -> Task<DomainMessage> {
    let (task, result) = execute(state, envelope.action, &envelope.authority);
    if let Some(reply) = envelope.reply.lock().unwrap().take() {
        let _ = reply.send(result);
    }
    task
}
pub(super) fn execute(
    state: &mut State,
    action: Action,
    grant: &DiscoveryAuthority,
) -> (Task<DomainMessage>, Result<Value, String>) {
    let fail = |message: &str| (Task::none(), Err(message.to_owned()));
    if !active(state) {
        return fail("diagnostics_disabled");
    }
    state.domains.ui.state.exploration.diagnostics.enabled = true;
    if authority(state).as_ref().map(|(_, g)| g) != Some(grant) {
        return fail("stale_authority");
    }
    if matches!(action, Action::State) {
        let task = if state.domains.ui.state.exploration.journal.is_none()
            && !state.domains.ui.state.exploration.loading
        {
            initialize(state)
        } else {
            Task::none()
        };
        return (task, Ok(snapshot(state)));
    }
    let e = &state.domains.ui.state.exploration;
    if e.loading
        || e.blocked
        || e.quarantined.is_some()
        || e.journal.is_none()
        || e.busy
        || e.pending().is_some()
        || e.preview.is_some()
    {
        return fail("native_controller_not_ready");
    }
    if let Action::Dispatch {
        request_id,
        effective_request_sha256,
        capabilities_sha256,
        expires_at,
    } = action
    {
        let Some(p) = e.diagnostics.prepared.as_ref() else {
            return fail(
                "prepared_request_unavailable; prepare_again_without_reusing_claimed_request",
            );
        };
        if p.command.id() != request_id
            || digest(&effective(&p.command)) != effective_request_sha256
            || p.authority != *grant
            || p.expires_at <= chrono::Utc::now()
            || expires_at <= chrono::Utc::now()
            || p.context != context(state)
            || digest(&e.pipeline_capabilities) != capabilities_sha256
        {
            return fail("prepared_request_changed_or_expired");
        }
        let Some(caps) = &e.pipeline_capabilities else {
            return fail("capabilities_unavailable");
        };
        let target_count = match &p.command {
            Command::Discover(r) => r.target_count,
            _ => e
                .current
                .as_ref()
                .map_or(usize::MAX, |op| op.rule.target_count),
        };
        if target_count > caps.max_requested_count
            || !pipeline_supported(&p.pipeline, caps)
            || p.pipeline.planner_profile != DiscoveryPipelineProfile::Hosted
            || p.pipeline.selector_profile != DiscoveryPipelineProfile::Hosted
        {
            return fail("unsupported_diagnostic_pipeline");
        }
        let command = state
            .domains
            .ui
            .state
            .exploration
            .diagnostics
            .prepared
            .take()
            .unwrap()
            .command;
        state.domains.ui.state.exploration.diagnostics.admitted =
            Some(request_id);
        state
            .domains
            .ui
            .state
            .exploration
            .diagnostics
            .admitted_capabilities = Some((capabilities_sha256, expires_at));
        let task = begin(state, command);
        return (
            task,
            Ok(
                json!({"status":"native_dispatch_scheduled","request_id":request_id,"state":snapshot(state)}),
            ),
        );
    }
    // Preparation replaces only an undispatched in-memory draft. Request claims
    // and submitted operation journals are never reset by this interface.
    state.domains.ui.state.exploration.diagnostics.prepared = None;
    state.domains.ui.state.exploration.diagnostics.preparing = true;
    state.domains.ui.state.exploration.error = None;
    let task = match action {
        Action::PrepareDiscover {
            prompt,
            target_count,
        } => {
            if prompt.trim().is_empty()
                || prompt.len() > 4096
                || !(1..=10000).contains(&target_count)
            {
                state.domains.ui.state.exploration.diagnostics.preparing =
                    false;
                return fail("invalid_native_discover_input");
            }
            state.domains.search.state.query = prompt;
            let settings = update_task(
                state,
                Message::RequestedCount(target_count.to_string()),
            );
            let prepare = update_task(state, Message::Start);
            Task::batch([settings, prepare])
        }
        Action::PrepareContinue => update_task(state, Message::Continue),
        Action::PrepareRefine { instruction } => {
            if instruction.trim().is_empty() || instruction.len() > 512 {
                state.domains.ui.state.exploration.diagnostics.preparing =
                    false;
                return fail("invalid_native_refinement_input");
            }
            let open = update_task(state, Message::Refine(None));
            let edit = update_task(state, Message::Instruction(instruction));
            let prepare = update_task(state, Message::SubmitRefinement);
            Task::batch([open, edit, prepare])
        }
        _ => unreachable!(),
    };
    state.domains.ui.state.exploration.diagnostics.preparing = false;
    let result = if state
        .domains
        .ui
        .state
        .exploration
        .diagnostics
        .prepared
        .is_some()
    {
        Ok(snapshot(state))
    } else {
        Err(state
            .domains
            .ui
            .state
            .exploration
            .error
            .clone()
            .unwrap_or_else(|| "native_controller_rejected_preparation".into()))
    };
    (task, result)
}
