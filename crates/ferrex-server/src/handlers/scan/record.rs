//! Scans that somebody starts, holds or stops, in the record of changes.

use ferrex_core::{
    domain::server_changes::{Author, Change, Target},
    error::Result,
    types::LibraryId,
};
use serde_json::json;

use crate::infra::{
    app_state::AppState, scan::scan_manager::ScanCommandAccepted,
};

#[derive(Debug, Clone, Copy)]
pub(crate) enum ScanCommand {
    Start,
    Pause,
    Resume,
    Stop,
}

/// Call it once the command was carried out. Libraries of files that are not
/// films are scanned at once and have no `scan` to name.
pub(crate) async fn record_scan(
    state: &AppState,
    author: &Author,
    library: LibraryId,
    command: ScanCommand,
    scan: Option<&ScanCommandAccepted>,
) -> Result<()> {
    let (action, words) = match command {
        ScanCommand::Start => ("scan.start", "Started a scan of"),
        ScanCommand::Pause => ("scan.pause", "Paused the scan of"),
        ScanCommand::Resume => ("scan.resume", "Resumed the scan of"),
        ScanCommand::Stop => ("scan.stop", "Stopped the scan of"),
    };
    let postgres = state.postgres();
    let library = Target::find_library(postgres.pool(), library).await?;
    let summary = format!("{words} {}", library.name());
    let mut change = Change::new(action, library, summary);
    if let Some(scan) = scan {
        change =
            change.after(json!({"scan_id": scan.scan_id, "mode": scan.mode}));
        // An app that lost the answer to a start asks again, and gets the
        // same scan.
        if matches!(command, ScanCommand::Start | ScanCommand::Stop) {
            change = change.once(scan.scan_id);
        }
    }
    author.record(postgres.pool(), change).await
}
