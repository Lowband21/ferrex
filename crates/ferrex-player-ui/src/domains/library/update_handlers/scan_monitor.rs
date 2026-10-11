//! Grant-scoped background monitoring, separate from user scan commands.
use crate::{common::messages::ContentTaskAuthority, state::State};
use ferrex_player_foundation::repository::RepositoryError;
use ferrex_player_library::messages::{LibraryMessage, ScanMonitorOutcome};
use iced::Task;
use uuid::Uuid;

#[derive(Debug, Default)]
pub struct ScanMonitorState {
    authority: Option<ContentTaskAuthority>,
    request_id: Option<Uuid>,
    published_scan_ids: Vec<Uuid>,
    pub denied: bool,
    pub last_error: Option<String>,
}

pub fn eligible(state: &State) -> bool {
    let Some(authority) = ContentTaskAuthority::capture(state) else {
        return false;
    };
    authority.snapshot.as_ref().is_some_and(|s| {
        s.account_id == authority.account_id
            && s.is_current_at(chrono::Utc::now())
    }) && state
        .domains
        .auth
        .state
        .user_permissions
        .as_ref()
        .is_some_and(|p| {
            p.user_id == authority.account_id
                && p.has_permission("libraries:scan")
        })
}

pub fn fetch(state: &mut State) -> Task<LibraryMessage> {
    if !eligible(state) {
        state.scan_monitor = Default::default();
        state.domains.library.state.clear_scan_tracking();
        return Task::none();
    }
    if !state
        .scan_monitor
        .authority
        .as_ref()
        .is_some_and(|a| a.is_current(state))
    {
        if state.scan_monitor.authority.is_some() {
            state.domains.library.state.clear_scan_tracking();
        }
        state.scan_monitor = Default::default();
    }
    if state.scan_monitor.denied || state.scan_monitor.request_id.is_some() {
        return Task::none();
    }
    let request_id = Uuid::new_v4();
    state.scan_monitor.authority = ContentTaskAuthority::capture(state);
    state.scan_monitor.request_id = Some(request_id);
    let api = state.api_service.clone();
    Task::perform(
        async move {
            match api.fetch_active_scans().await {
                Ok(response) => ScanMonitorOutcome::Ready(response.scans),
                Err(RepositoryError::HttpStatus { status: 403, .. }) => {
                    ScanMonitorOutcome::Denied
                }
                Err(error) => ScanMonitorOutcome::Failed(error.to_string()),
            }
        },
        move |outcome| LibraryMessage::ScanMonitorCompleted {
            request_id,
            outcome,
        },
    )
}

pub fn complete(
    state: &mut State,
    request_id: Uuid,
    outcome: ScanMonitorOutcome,
) {
    if state.scan_monitor.request_id != Some(request_id) {
        return;
    }
    if !eligible(state)
        || !state
            .scan_monitor
            .authority
            .as_ref()
            .is_some_and(|a| a.is_current(state))
    {
        state.scan_monitor = Default::default();
        state.domains.library.state.clear_scan_tracking();
        return;
    }
    state.scan_monitor.request_id = None;
    state.scan_monitor.last_error = None;
    match outcome {
        ScanMonitorOutcome::Ready(scans) => {
            state.scan_monitor.published_scan_ids =
                scans.iter().map(|s| s.scan_id).collect();
            super::scan_updates::apply_active_scan_snapshot(state, scans);
        }
        ScanMonitorOutcome::Denied => {
            // The server also requires all_libraries, which is not disclosed
            // by ContentAccessSnapshot. Cache this denial for this grant only.
            state.scan_monitor.denied = true;
            for id in std::mem::take(&mut state.scan_monitor.published_scan_ids)
            {
                state.domains.library.state.remove_active_scan(id);
            }
        }
        ScanMonitorOutcome::Failed(error) => {
            log::warn!("Background scan monitoring failed: {error}");
            state.domains.ui.state.error_message = Some(error.clone());
            state.scan_monitor.last_error = Some(error);
        }
    }
    // Only a typed access denial is quiet. Transport/server and explicit scan
    // command failures retain their existing observable error behavior.
}

#[cfg(test)]
mod tests;
