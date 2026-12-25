//! Library data domain for Ferrex player clients.
//!
//! This crate owns the library state container, library messages,
//! repository snapshot/index structures, and server-backed library scan/media
//! subscriptions. The desktop app supplies app-shell context around these data
//! primitives instead of forcing the data domain to import the final root state.

/// Library messages and realtime subscription DTOs.
pub mod messages;
/// Repository snapshot DTOs used to hydrate cache/index state.
pub mod repo_snapshot;
/// Compatibility re-exports for the extracted repository crate.
pub mod repository;
/// Payloads that are loaded alongside the libraries.
pub mod types;
/// UI-agnostic library reducer logic.
pub mod update;
/// Focused update-handler helpers.
pub mod update_handlers;

use ferrex_core::player_prelude::{
    Library, LibraryId, LibraryMediaCache, ScanLifecycleStatus,
    ScanProgressEvent, ScanRunMode, ScanSnapshotDto,
};
use ferrex_player_api::services::api::ApiService;
use ferrex_player_foundation::domain::DomainTask;
use repository::accessor::{Accessor, ReadWrite};
use std::{collections::HashMap, sync::Arc};
#[cfg(feature = "demo")]
use std::{collections::HashSet, path::PathBuf};
use uuid::Uuid;

/// Cross-domain events relevant to the library data domain.
pub trait LibraryExternalEvent {
    /// Whether the event represents an authenticated user.
    fn is_user_authenticated(&self) -> bool {
        false
    }

    /// Whether the backing database/cache was cleared.
    fn is_database_cleared(&self) -> bool {
        false
    }

    /// Whether library state should be cleared for the current session.
    fn is_clear_libraries(&self) -> bool {
        false
    }
}

/// Library domain state owned by this crate.
#[derive(Debug)]
pub struct LibraryDomainState {
    /// Cached media references keyed by library id.
    pub library_media_cache: HashMap<Uuid, LibraryMediaCache>,
    /// The scans that run or are paused, keyed by scan id.
    pub active_scans: HashMap<Uuid, ScanSnapshotDto>,
    /// Load-state marker for library bootstrap.
    pub load_state: LibrariesLoadState,

    /// Optional API service used by server-backed library actions.
    pub api_service: Option<Arc<dyn ApiService>>,

    /// Loaded libraries for the current session/user.
    pub libraries: Vec<Library>,

    /// Read/write repository accessor for cached media references.
    pub repo_accessor: Accessor<ReadWrite>,
    /// Demo-mode controls and seeded library ids.
    #[cfg(feature = "demo")]
    pub demo_controls: DemoControlsState,
}

/// Demo-mode controls mirrored into the library domain.
#[cfg(feature = "demo")]
#[derive(Debug, Clone, Default)]
pub struct DemoControlsState {
    /// Whether a demo operation is loading initial state.
    pub is_loading: bool,
    /// Whether a demo resize/reset operation is in flight.
    pub is_updating: bool,
    /// Last demo operation error.
    pub error: Option<String>,
    /// Libraries managed by demo mode.
    pub demo_library_ids: HashSet<LibraryId>,
    /// Current movie count in the demo library.
    pub movies_current: Option<usize>,
    /// Current series count in the demo library.
    pub series_current: Option<usize>,
    /// Pending movie-count input from UI.
    pub movies_input: String,
    /// Pending series-count input from UI.
    pub series_input: String,
    /// Demo filesystem root, when known.
    pub demo_root: Option<PathBuf>,
    /// Demo username, when known.
    pub demo_username: Option<String>,
}

impl LibraryDomainState {
    /// Build library domain state from optional API and required repository access.
    pub fn new(
        api_service: Option<Arc<dyn ApiService>>,
        repo_accessor: Accessor<ReadWrite>,
    ) -> Self {
        Self {
            library_media_cache: HashMap::new(),
            active_scans: HashMap::new(),
            load_state: LibrariesLoadState::NotStarted,
            api_service,
            libraries: Vec::new(),
            repo_accessor,
            #[cfg(feature = "demo")]
            demo_controls: DemoControlsState::default(),
        }
    }

    /// Replace the running scans with those that the server names, the newest
    /// for each library and mode.
    pub fn replace_active_scan_snapshots(
        &mut self,
        snapshots: Vec<ScanSnapshotDto>,
    ) {
        let mut deduped: HashMap<(LibraryId, ScanRunMode), ScanSnapshotDto> =
            HashMap::new();

        for snapshot in snapshots
            .into_iter()
            .filter(|snapshot| snapshot.status.is_active())
        {
            let key = (snapshot.library_id, snapshot.mode);
            match deduped.get_mut(&key) {
                Some(existing) => {
                    if should_replace_active_snapshot(existing, &snapshot) {
                        *existing = snapshot;
                    }
                }
                None => {
                    deduped.insert(key, snapshot);
                }
            }
        }

        self.active_scans = deduped
            .into_values()
            .map(|snapshot| (snapshot.scan_id, snapshot))
            .collect();
    }

    /// Take over what a progress frame says about a running scan. One that
    /// ended leaves. Says whether the scan was known.
    pub fn apply_scan_progress_frame(
        &mut self,
        frame: ScanProgressEvent,
    ) -> bool {
        let Some(snapshot) = self.active_scans.get_mut(&frame.scan_id) else {
            return false;
        };
        snapshot.completed_items = frame.completed_items;
        snapshot.total_items = frame.total_items;
        snapshot.validated_items = frame.validated_items;
        snapshot.known_unchanged_items = frame.known_unchanged_items;
        snapshot.skipped_items = frame.skipped_items;
        snapshot.failed_items = frame.failed_items;
        snapshot.needs_attention_items = frame.needs_attention_items;
        snapshot.retrying_items = frame.retrying_items;
        snapshot.reason_details = frame.reason_details;
        snapshot.current_path = frame.current_path;
        snapshot.terminal_at = frame.terminal_at;
        snapshot.sequence = frame.sequence;
        if let Some(status) = scan_status_from_progress(&frame.status) {
            snapshot.status = status;
        }

        if snapshot.status.is_terminal() {
            self.remove_active_scan(frame.scan_id);
        }
        true
    }

    /// Forget a scan.
    pub fn remove_active_scan(&mut self, scan_id: Uuid) {
        self.active_scans.remove(&scan_id);
    }

    /// Forget every scan.
    pub fn clear_scan_tracking(&mut self) {
        self.active_scans.clear();
    }
}

fn should_replace_active_snapshot(
    existing: &ScanSnapshotDto,
    candidate: &ScanSnapshotDto,
) -> bool {
    match candidate.started_at.cmp(&existing.started_at) {
        std::cmp::Ordering::Greater => true,
        std::cmp::Ordering::Less => false,
        std::cmp::Ordering::Equal => {
            (candidate.sequence, candidate.scan_id.as_u128())
                > (existing.sequence, existing.scan_id.as_u128())
        }
    }
}

pub(crate) fn scan_status_from_progress(
    status: &str,
) -> Option<ScanLifecycleStatus> {
    match status {
        "pending" | "initializing" => Some(ScanLifecycleStatus::Pending),
        "running" | "discovering" | "processing" | "quiescing" | "retrying" => {
            Some(ScanLifecycleStatus::Running)
        }
        "paused" => Some(ScanLifecycleStatus::Paused),
        "completed" => Some(ScanLifecycleStatus::Completed),
        "failed" | "failed_needs_attention" | "needs_attention" | "skipped" => {
            Some(ScanLifecycleStatus::Failed)
        }
        "canceled" | "cancelled" => Some(ScanLifecycleStatus::Canceled),
        _ => None,
    }
}

/// Library domain wrapper used by app shells to route cross-domain events.
#[derive(Debug)]
pub struct LibraryDomain {
    /// Mutable library state owned by the domain.
    pub state: LibraryDomainState,
}

impl LibraryDomain {
    /// Build a library domain wrapper from existing state.
    pub fn new(state: LibraryDomainState) -> Self {
        Self { state }
    }

    /// Handle a cross-domain event through an explicit data-domain view of the event.
    pub fn handle_event<E>(
        &mut self,
        event: &E,
    ) -> DomainTask<messages::LibraryMessage>
    where
        E: LibraryExternalEvent,
    {
        if event.is_database_cleared() || event.is_clear_libraries() {
            self.state.library_media_cache.clear();
            self.state.clear_scan_tracking();
            self.state.load_state = LibrariesLoadState::NotStarted;
        }
        DomainTask::none()
    }
}

/// Bootstrap status for loading libraries into the player domain.
#[derive(Debug, Clone)]
pub enum LibrariesLoadState {
    /// No library load has been attempted in this state instance.
    NotStarted,
    /// A library load request is in flight.
    InProgress,
    /// Libraries were loaded successfully for the optional user/server pair.
    Succeeded {
        /// User id associated with the loaded libraries, when authenticated.
        user_id: Option<Uuid>,
        /// Server URL used to load the library state.
        server_url: String,
    },
    /// Library loading failed and retained an error for display/retry.
    Failed {
        /// Last load error message.
        last_error: String,
    },
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::repository::{accessor::ReadWrite, media_repo::MediaRepo};
    use chrono::{Duration, Utc};
    use ferrex_core::player_prelude::ScanStageLatencySummary;
    use parking_lot::RwLock;
    use std::sync::Arc;

    fn empty_state() -> LibraryDomainState {
        LibraryDomainState::new(
            None,
            Accessor::<ReadWrite>::new(Arc::new(RwLock::new(
                None::<MediaRepo>,
            ))),
        )
    }

    fn snapshot(
        library_id: LibraryId,
        scan_id: Uuid,
        mode: ScanRunMode,
        status: ScanLifecycleStatus,
        sequence: u64,
        started_offset_secs: i64,
    ) -> ScanSnapshotDto {
        ScanSnapshotDto {
            scan_id,
            library_id,
            status,
            mode,
            completed_items: sequence,
            total_items: 100,
            validated_items: sequence,
            known_unchanged_items: 0,
            skipped_items: 0,
            failed_items: 0,
            needs_attention_items: 0,
            retrying_items: 0,
            correlation_id: Uuid::now_v7(),
            idempotency_key: format!("scan-{scan_id}"),
            run_key: mode.run_key(library_id),
            disposition: None,
            current_path: None,
            started_at: Utc::now() + Duration::seconds(started_offset_secs),
            terminal_at: None,
            sequence,
            reason_details: Vec::new(),
        }
    }

    fn progress(
        library_id: LibraryId,
        scan_id: Uuid,
        status: &str,
    ) -> ScanProgressEvent {
        ScanProgressEvent {
            version: "1".into(),
            scan_id,
            library_id,
            status: status.into(),
            completed_items: 12,
            total_items: 24,
            validated_items: 11,
            known_unchanged_items: 1,
            skipped_items: 0,
            failed_items: 0,
            needs_attention_items: 2,
            retrying_items: 1,
            sequence: 2,
            current_path: Some("/media/movie.mkv".into()),
            path_key: None,
            p95_stage_latencies_ms: ScanStageLatencySummary {
                scan: 1,
                analyze: 1,
                index: 1,
            },
            correlation_id: Uuid::now_v7(),
            idempotency_key: format!("scan-{scan_id}"),
            emitted_at: Utc::now(),
            terminal_at: None,
            reason_details: Vec::new(),
        }
    }

    fn scanning(library_id: LibraryId, scan_id: Uuid) -> LibraryDomainState {
        let mut state = empty_state();
        state.replace_active_scan_snapshots(vec![snapshot(
            library_id,
            scan_id,
            ScanRunMode::Manual,
            ScanLifecycleStatus::Running,
            1,
            0,
        )]);
        state
    }

    #[test]
    fn active_snapshots_are_deduplicated_by_library_and_mode() {
        let library_id = LibraryId(Uuid::now_v7());
        let old_manual_scan_id = Uuid::now_v7();
        let current_manual_scan_id = Uuid::now_v7();
        let maintenance_scan_id = Uuid::now_v7();
        let terminal_scan_id = Uuid::now_v7();
        let mut state = scanning(library_id, old_manual_scan_id);

        state.replace_active_scan_snapshots(vec![
            snapshot(
                library_id,
                old_manual_scan_id,
                ScanRunMode::Manual,
                ScanLifecycleStatus::Running,
                9,
                -10,
            ),
            snapshot(
                library_id,
                current_manual_scan_id,
                ScanRunMode::Manual,
                ScanLifecycleStatus::Running,
                1,
                10,
            ),
            snapshot(
                library_id,
                maintenance_scan_id,
                ScanRunMode::Maintenance,
                ScanLifecycleStatus::Paused,
                1,
                0,
            ),
            snapshot(
                library_id,
                terminal_scan_id,
                ScanRunMode::Resume,
                ScanLifecycleStatus::Completed,
                1,
                20,
            ),
        ]);

        assert_eq!(state.active_scans.len(), 2);
        assert!(state.active_scans.contains_key(&current_manual_scan_id));
        assert!(state.active_scans.contains_key(&maintenance_scan_id));
    }

    #[test]
    fn a_progress_frame_brings_a_running_scan_up_to_date() {
        let library_id = LibraryId(Uuid::now_v7());
        let scan_id = Uuid::now_v7();
        let mut state = scanning(library_id, scan_id);

        assert!(state.apply_scan_progress_frame(progress(
            library_id,
            scan_id,
            "quiescing"
        )));

        let scan = &state.active_scans[&scan_id];
        assert_eq!(scan.status, ScanLifecycleStatus::Running);
        assert_eq!((scan.completed_items, scan.total_items), (12, 24));
        assert_eq!(scan.needs_attention_items, 2);
        assert_eq!(scan.current_path.as_deref(), Some("/media/movie.mkv"));
    }

    #[test]
    fn a_scan_that_ended_leaves_whatever_became_of_it() {
        for status in
            ["completed", "failed", "failed_needs_attention", "canceled"]
        {
            let library_id = LibraryId(Uuid::now_v7());
            let scan_id = Uuid::now_v7();
            let mut state = scanning(library_id, scan_id);

            assert!(state.apply_scan_progress_frame(progress(
                library_id, scan_id, status
            )));

            assert!(state.active_scans.is_empty(), "{status}");
        }
    }
}
