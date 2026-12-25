use crate::domains::library::messages::LibraryMessage;
use crate::state::State;
use ferrex_core::player_prelude::{ScanProgressEvent, ScanSnapshotDto};
use iced::Task;

pub fn handle_fetch_active_scans(state: &mut State) -> Task<LibraryMessage> {
    super::scan_monitor::fetch(state)
}

pub fn apply_active_scan_snapshot(
    state: &mut State,
    snapshots: Vec<ScanSnapshotDto>,
) {
    if snapshots.is_empty() {
        log::debug!("Active scan snapshot list empty");
    } else {
        log::info!(
            "Received {} active scan snapshot(s) from server",
            snapshots.len()
        );
    }

    state
        .domains
        .library
        .state
        .replace_active_scan_snapshots(snapshots);
}

pub fn apply_scan_progress_frame(state: &mut State, frame: ScanProgressEvent) {
    log::debug!(
        "Scan progress frame received: scan={}, seq={}, status={}, completed={}/{}",
        frame.scan_id,
        frame.sequence,
        frame.status,
        frame.completed_items,
        frame.total_items
    );

    let scan_id = frame.scan_id;
    if !state.domains.library.state.apply_scan_progress_frame(frame) {
        log::warn!(
            "Progress frame received for scan {scan_id} but no active snapshot is registered"
        );
    }
}
