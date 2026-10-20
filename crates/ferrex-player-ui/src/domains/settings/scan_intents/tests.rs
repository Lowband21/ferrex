use super::*;
use serde_json::json;
use std::sync::{
    Arc,
    atomic::{AtomicBool, AtomicUsize, Ordering},
};

struct Fake {
    rows: Mutex<Vec<Value>>,
    commands: Mutex<BTreeMap<Uuid, wire::Command>>,
    posts: Mutex<Vec<(LibraryId, Uuid, Uuid)>>,
    durable: AtomicBool,
    unsupported: AtomicBool,
    unreadable: AtomicBool,
    initial_failure: AtomicBool,
    no_active_authority: AtomicBool,
    current: AtomicBool,
    status: Mutex<ScanLifecycleStatus>,
    overlap: Option<Arc<tokio::sync::Barrier>>,
    reads: AtomicUsize,
    reuse_race: AtomicBool,
}
impl Fake {
    fn new() -> Self {
        Self {
            rows: Mutex::new(vec![]),
            commands: Mutex::new(BTreeMap::new()),
            posts: Mutex::new(vec![]),
            durable: AtomicBool::new(false),
            unsupported: AtomicBool::new(false),
            unreadable: AtomicBool::new(false),
            initial_failure: AtomicBool::new(false),
            no_active_authority: AtomicBool::new(false),
            current: AtomicBool::new(true),
            status: Mutex::new(ScanLifecycleStatus::Completed),
            overlap: None,
            reads: AtomicUsize::new(0),
            reuse_race: AtomicBool::new(false),
        }
    }
    fn readable(&self) -> Result<(), String> {
        if self.initial_failure.load(Ordering::SeqCst)
            || (self.unreadable.load(Ordering::SeqCst)
                && !self.posts.lock().unwrap().is_empty())
        {
            Err("Read connection lost".into())
        } else {
            Ok(())
        }
    }
}
fn record(
    id: LibraryId,
    scan: Uuid,
    correlation: Option<Uuid>,
    status: &str,
) -> Value {
    json!({"library_id":id,"scan_id":scan,"correlation_id":correlation,"status":status,"mode":"manual","sequence":3,
        "completed_items":0,"total_items":0,"retrying_items":0,"dead_lettered_items":0,
        "started_at":"2026-10-20T00:00:00Z","updated_at":"2026-10-20T00:00:01Z",
        "terminal_at":if matches!(status,"completed"|"failed"|"canceled") {Some("2026-10-20T00:00:01Z")}else{None},"last_error":null})
}
#[async_trait::async_trait]
impl Client for Fake {
    fn is_current(&self) -> bool {
        self.current.load(Ordering::SeqCst)
    }
    async fn capabilities(&self, _id: LibraryId) -> Result<Support, String> {
        if self.unsupported.load(Ordering::SeqCst) {
            return wire::Capabilities {
                version: 2,
                durable_run_status: true,
                durable_start_commands: true,
                start_command_replay: true,
                library_active_runs: true,
            }
            .negotiate();
        }
        let durable = self.durable.load(Ordering::SeqCst);
        Ok(Support {
            durable,
            active: durable,
        })
    }
    async fn command(
        &self,
        _id: LibraryId,
        command: Uuid,
    ) -> Result<Option<wire::Command>, String> {
        self.readable()?;
        let mut result = self.commands.lock().unwrap().get(&command).cloned();
        if let Some(c) = &mut result
            && let Some(row) = self
                .rows
                .lock()
                .unwrap()
                .iter()
                .find(|r| r["scan_id"] == json!(c.run.scan_id))
        {
            c.run = serde_json::from_value(row.clone()).unwrap();
        }
        Ok(result)
    }
    async fn run(
        &self,
        _id: LibraryId,
        scan: Uuid,
    ) -> Result<Option<wire::Run>, String> {
        self.readable()?;
        Ok(self
            .rows
            .lock()
            .unwrap()
            .iter()
            .find(|r| r["scan_id"] == json!(scan))
            .cloned()
            .map(|r| serde_json::from_value(r).unwrap()))
    }
    async fn active(
        &self,
        id: LibraryId,
        _support: Support,
    ) -> Result<Option<bool>, String> {
        if self.no_active_authority.load(Ordering::SeqCst) {
            return Ok(None);
        }
        self.readable()?;
        Ok(Some(
            records(self.rows.lock().unwrap().clone())?.iter().any(|r| {
                r.library_id == id
                    && r.mode == ScanRunMode::Manual
                    && r.status.is_active()
            }),
        ))
    }
    async fn scans(&self) -> Result<Vec<Value>, String> {
        let read = self.reads.fetch_add(1, Ordering::SeqCst);
        if let Some(barrier) = &self.overlap
            && read < 2
        {
            barrier.wait().await;
        }
        self.readable()?;
        Ok(self.rows.lock().unwrap().clone())
    }
    async fn dispatch(
        &self,
        id: LibraryId,
        command: Uuid,
    ) -> Result<ScanCommandAcceptedResponse, String> {
        let durable = self.durable.load(Ordering::SeqCst);
        let scan = Uuid::new_v4();
        let canonical = if durable { scan } else { command };
        let disposition = if self.reuse_race.load(Ordering::SeqCst) {
            ScanStartDisposition::Reused
        } else {
            ScanStartDisposition::Created
        };
        self.posts.lock().unwrap().push((id, command, scan));
        let status = self.status.lock().unwrap().clone();
        let row = record(id, scan, Some(canonical), status.as_str());
        self.rows.lock().unwrap().push(row.clone());
        let admission = ScanCommandAcceptedResponse {
            scan_id: scan,
            correlation_id: canonical,
            status: ScanLifecycleStatus::Pending,
            mode: ScanRunMode::Manual,
            idempotency_key: "library-run-key".into(),
            run_key: ScanRunMode::Manual.run_key(id),
            disposition,
        };
        if durable {
            self.commands.lock().unwrap().insert(
                command,
                wire::Command {
                    command_id: command,
                    library_id: id,
                    mode: ScanRunMode::Manual,
                    admission: admission.clone(),
                    run: serde_json::from_value(row).unwrap(),
                    admitted_at: chrono::Utc::now(),
                },
            );
        }
        if self.unreadable.load(Ordering::SeqCst) {
            return Err("Acknowledgement connection lost".into());
        }
        Ok(admission)
    }
}
fn store() -> (tempfile::TempDir, Journal) {
    let temp = tempfile::tempdir().unwrap();
    let journal = Journal(temp.path().join("scan-intents.json"));
    (temp, journal)
}
#[tokio::test]
async fn lost_ack_and_read_recovery_preserve_one_original_operation() {
    let (_temp, journal) = store();
    let api = Fake::new();
    api.unreadable.store(true, Ordering::SeqCst);
    let library = LibraryId::new();
    assert!(
        start_with(&api, &journal, "scope", library, None)
            .await
            .is_err()
    );
    let original = journal.current("scope").unwrap().unwrap();
    assert!(original.dispatched);
    api.unreadable.store(false, Ordering::SeqCst);
    let recovered = check_with(&api, &journal, "scope", library).await.unwrap();
    assert_eq!(recovered.intent.unwrap().correlation, original.correlation);
    assert!(
        journal
            .current("scope")
            .unwrap()
            .unwrap()
            .terminal
            .is_some()
    );
    let again = start_with(
        &api,
        &journal,
        "scope",
        library,
        Some(original.correlation),
    )
    .await
    .unwrap();
    assert_eq!(again.intent.unwrap().correlation, original.correlation);
    assert_eq!(api.posts.lock().unwrap().len(), 1);
}
#[tokio::test]
async fn explicit_new_after_terminal_archives_original_and_sends_one_new_identity()
 {
    let (_temp, journal) = store();
    let api = Fake::new();
    let library = LibraryId::new();
    let first = start_with(&api, &journal, "scope", library, None)
        .await
        .unwrap();
    let original = first.intent.unwrap().correlation;
    let old_scan = first.scan.unwrap().scan_id;
    let second = new_with(
        &api,
        &journal,
        "scope",
        library,
        Some(original),
        Consent::Terminal,
    )
    .await
    .unwrap();
    let new = second.intent.unwrap();
    assert_ne!(new.correlation, original);
    assert_eq!(new.previous.len(), 1);
    assert_eq!(new.previous[0].correlation, original);
    assert_eq!(new.previous[0].scan_id, Some(old_scan));
    assert_eq!(new.previous[0].status, Some(ScanLifecycleStatus::Completed));
    assert_eq!(api.posts.lock().unwrap().len(), 2);
    assert!(
        new_with(
            &api,
            &journal,
            "scope",
            library,
            Some(original),
            Consent::Terminal
        )
        .await
        .is_err()
    );
    assert_eq!(api.posts.lock().unwrap().len(), 2);
}
#[tokio::test]
async fn active_missing_or_other_active_run_cannot_replace_original_receipt_without_unknown_consent()
 {
    let (_temp, journal) = store();
    let api = Fake::new();
    let library = LibraryId::new();
    *api.status.lock().unwrap() = ScanLifecycleStatus::Running;
    let first = start_with(&api, &journal, "scope", library, None)
        .await
        .unwrap();
    let original = first.intent.unwrap().correlation;
    let saved = std::fs::read(&journal.0).unwrap();
    let cases = [
        api.rows.lock().unwrap().clone(),
        vec![],
        vec![
            record(
                library,
                first.scan.unwrap().scan_id,
                Some(original),
                "running",
            ),
            record(library, Uuid::new_v4(), Some(Uuid::new_v4()), "running"),
        ],
    ];
    for rows in cases {
        *api.rows.lock().unwrap() = rows;
        assert!(
            new_with(
                &api,
                &journal,
                "scope",
                library,
                Some(original),
                Consent::Terminal
            )
            .await
            .is_err()
        );
        assert_eq!(std::fs::read(&journal.0).unwrap(), saved);
        assert_eq!(api.posts.lock().unwrap().len(), 1);
    }
}
#[tokio::test]
async fn overlapping_start_callers_dispatch_only_once() {
    let (_temp, journal) = store();
    let mut api = Fake::new();
    api.overlap = Some(Arc::new(tokio::sync::Barrier::new(2)));
    let library = LibraryId::new();
    let prepared = Intent::new(vec![]);
    let command = prepared.correlation;
    journal
        .update(|all| {
            all.insert("scope".into(), prepared);
            Ok(())
        })
        .unwrap();
    let (a, b) = tokio::join!(
        start_with(&api, &journal, "scope", library, Some(command)),
        start_with(&api, &journal, "scope", library, Some(command))
    );
    assert!(a.is_ok() || b.is_ok());
    assert_eq!(api.posts.lock().unwrap().len(), 1);
    assert_eq!(
        journal.current("scope").unwrap().unwrap().correlation,
        command
    );
}
#[tokio::test]
async fn corrupt_journal_and_retired_session_never_dispatch_or_replace() {
    let (_temp, journal) = store();
    let api = Fake::new();
    let library = LibraryId::new();
    std::fs::write(&journal.0, b"unreadable").unwrap();
    assert!(
        start_with(&api, &journal, "scope", library, None)
            .await
            .is_err()
    );
    assert_eq!(std::fs::read(&journal.0).unwrap(), b"unreadable");
    assert!(api.posts.lock().unwrap().is_empty());
    std::fs::remove_file(&journal.0).unwrap();
    api.current.store(false, Ordering::SeqCst);
    assert!(
        start_with(&api, &journal, "scope", library, None)
            .await
            .is_err()
    );
    assert!(!journal.0.exists());
    assert!(api.posts.lock().unwrap().is_empty());
}
#[test]
fn legacy_receipt_uses_exact_library_mode_and_id_without_fabricating_canonical_correlation()
 {
    let library = LibraryId::new();
    let original = Uuid::new_v4();
    let accepted = Uuid::new_v4();
    let intent: Intent = serde_json::from_value(
        json!({"correlation":original,"dispatched":true,"accepted":accepted}),
    )
    .unwrap();
    assert!(intent.previous.is_empty());
    let rows =
        records(vec![record(library, accepted, None, "completed")]).unwrap();
    let status =
        matching(&rows, library, intent.correlation, intent.accepted).unwrap();
    assert_eq!(status.scan_id, accepted);
    assert_eq!(status.correlation_id, None);
    assert!(
        matching(&rows, LibraryId::new(), original, Some(accepted)).is_none()
    );
    let mut maintenance = record(library, accepted, None, "completed");
    maintenance["mode"] = json!("maintenance");
    assert!(
        matching(
            &records(vec![maintenance]).unwrap(),
            library,
            original,
            Some(accepted)
        )
        .is_none()
    );
}
#[tokio::test]
async fn stale_start_action_cannot_dispatch_a_replacement_identity() {
    let (_temp, journal) = store();
    let api = Fake::new();
    let library = LibraryId::new();
    let prepared = Intent::new(vec![]);
    let command = prepared.correlation;
    journal
        .update(|all| {
            all.insert("scope".into(), prepared);
            Ok(())
        })
        .unwrap();
    let saved = std::fs::read(&journal.0).unwrap();
    assert!(
        start_with(&api, &journal, "scope", library, None)
            .await
            .is_err()
    );
    assert_eq!(std::fs::read(&journal.0).unwrap(), saved);
    assert!(api.posts.lock().unwrap().is_empty());
    assert!(
        start_with(&api, &journal, "scope", library, Some(command))
            .await
            .is_ok()
    );
    assert_eq!(api.posts.lock().unwrap().len(), 1);
}
#[tokio::test]
async fn terminal_fact_survives_reload_history_eviction_and_server_restart() {
    let (_temp, journal) = store();
    let api = Fake::new();
    let library = LibraryId::new();
    let first = start_with(&api, &journal, "scope", library, None)
        .await
        .unwrap();
    let command = first.intent.unwrap().correlation;
    api.rows.lock().unwrap().clear();
    let reloaded = Journal(journal.0.clone());
    let local = Observation::local(reloaded.current("scope").unwrap());
    assert!(local.saved_terminal);
    assert!(!local.can_start_new());
    let checked = check_with(&api, &reloaded, "scope", library).await.unwrap();
    assert!(checked.saved_terminal);
    assert_eq!(checked.consent(), Some(Consent::Terminal));
    assert!(
        new_with(
            &api,
            &reloaded,
            "scope",
            library,
            Some(command),
            Consent::Terminal
        )
        .await
        .is_ok()
    );
    assert_eq!(api.posts.lock().unwrap().len(), 2);
}
#[tokio::test]
async fn durable_created_and_reused_ack_loss_follow_actual_identity_not_submitted_uuid()
 {
    for reused in [false, true] {
        let (_temp, journal) = store();
        let api = Fake::new();
        api.durable.store(true, Ordering::SeqCst);
        api.reuse_race.store(reused, Ordering::SeqCst);
        api.unreadable.store(true, Ordering::SeqCst);
        let library = LibraryId::new();
        assert!(
            start_with(&api, &journal, "scope", library, None)
                .await
                .is_err()
        );
        let command = journal.current("scope").unwrap().unwrap().correlation;
        api.unreadable.store(false, Ordering::SeqCst);
        let checked =
            check_with(&api, &journal, "scope", library).await.unwrap();
        let scan = checked.scan.unwrap();
        assert_ne!(scan.scan_id, command);
        assert_ne!(scan.correlation_id, Some(command));
        assert_eq!(
            checked.admission.unwrap().disposition,
            if reused {
                ScanStartDisposition::Reused
            } else {
                ScanStartDisposition::Created
            }
        );
        assert_eq!(api.posts.lock().unwrap().len(), 1);
        assert_eq!(checked.intent.unwrap().correlation, command);
    }
}
#[tokio::test]
async fn historical_missing_alias_needs_explicit_unknown_consent_and_retains_checkable_original()
 {
    let (_temp, journal) = store();
    let api = Fake::new();
    let library = LibraryId::new();
    api.unreadable.store(true, Ordering::SeqCst);
    assert!(
        start_with(&api, &journal, "scope", library, None)
            .await
            .is_err()
    );
    let original = journal.current("scope").unwrap().unwrap().correlation;
    api.unreadable.store(false, Ordering::SeqCst);
    api.durable.store(true, Ordering::SeqCst);
    // A coincident history correlation is not a durable caller-private command alias.
    let checked = check_with(&api, &journal, "scope", library).await.unwrap();
    assert!(checked.scan.is_none());
    assert_eq!(checked.consent(), Some(Consent::KeepUnresolved));
    assert!(
        new_with(
            &api,
            &journal,
            "scope",
            library,
            Some(original),
            Consent::Terminal
        )
        .await
        .is_err()
    );
    let next = new_with(
        &api,
        &journal,
        "scope",
        library,
        Some(original),
        Consent::KeepUnresolved,
    )
    .await
    .unwrap();
    let receipt = next.intent.unwrap();
    assert_eq!(receipt.previous[0].correlation, original);
    assert!(receipt.previous[0].dispatched);
    assert!(receipt.previous[0].terminal.is_none());
    assert!(receipt.previous[0].status.is_none());
    assert_eq!(api.posts.lock().unwrap().len(), 2);
}
#[tokio::test]
async fn durable_null_and_unavailable_no_active_authority_do_not_infer_completion_or_allow_new()
 {
    let (_temp, journal) = store();
    let api = Fake::new();
    api.durable.store(true, Ordering::SeqCst);
    let library = LibraryId::new();
    let mut receipt = Intent::new(vec![]);
    receipt.dispatched = true;
    let command = receipt.correlation;
    journal
        .update(|all| {
            all.insert("scope".into(), receipt);
            Ok(())
        })
        .unwrap();
    api.no_active_authority.store(true, Ordering::SeqCst);
    let checked = check_with(&api, &journal, "scope", library).await.unwrap();
    assert!(checked.scan.is_none());
    assert!(checked.consent().is_none());
    assert!(
        new_with(
            &api,
            &journal,
            "scope",
            library,
            Some(command),
            Consent::KeepUnresolved
        )
        .await
        .is_err()
    );
    assert!(api.posts.lock().unwrap().is_empty());
    assert!(
        journal
            .current("scope")
            .unwrap()
            .unwrap()
            .terminal
            .is_none()
    );
}
#[tokio::test]
async fn initial_read_failure_check_then_start_uses_same_unsent_uuid() {
    let (_temp, journal) = store();
    let api = Fake::new();
    let library = LibraryId::new();
    api.initial_failure.store(true, Ordering::SeqCst);
    assert!(
        start_with(&api, &journal, "scope", library, None)
            .await
            .is_err()
    );
    let unsent = journal.current("scope").unwrap().unwrap();
    assert!(!unsent.dispatched);
    assert!(api.posts.lock().unwrap().is_empty());
    api.initial_failure.store(false, Ordering::SeqCst);
    assert!(
        check_with(&api, &journal, "scope", library)
            .await
            .unwrap()
            .consent()
            .is_none()
    );
    assert!(api.posts.lock().unwrap().is_empty());
    start_with(&api, &journal, "scope", library, Some(unsent.correlation))
        .await
        .unwrap();
    assert_eq!(api.posts.lock().unwrap()[0].1, unsent.correlation);
    assert_eq!(api.posts.lock().unwrap().len(), 1);
}
#[tokio::test]
async fn mismatched_durable_command_cannot_replace_saved_binding() {
    let (_temp, journal) = store();
    let api = Fake::new();
    api.durable.store(true, Ordering::SeqCst);
    let library = LibraryId::new();
    let result = start_with(&api, &journal, "scope", library, None)
        .await
        .unwrap();
    let command = result.intent.unwrap().correlation;
    let saved = std::fs::read(&journal.0).unwrap();
    api.commands
        .lock()
        .unwrap()
        .get_mut(&command)
        .unwrap()
        .command_id = Uuid::new_v4();
    assert!(check_with(&api, &journal, "scope", library).await.is_err());
    assert_eq!(std::fs::read(&journal.0).unwrap(), saved);
    assert_eq!(api.posts.lock().unwrap().len(), 1);
}

#[test]
fn lookup_null_is_unknown_but_a_missing_discriminator_is_invalid() {
    assert!(
        serde_json::from_value::<wire::CommandLookup>(
            json!({"version":1,"command":null})
        )
        .unwrap()
        .command
        .is_none()
    );
    assert!(
        serde_json::from_value::<wire::CommandLookup>(json!({"version":1}))
            .is_err()
    );
    assert!(
        serde_json::from_value::<wire::RunLookup>(json!({"version":1}))
            .is_err()
    );
    assert!(
        !serde_json::from_value::<wire::Capabilities>(json!({"version":2}))
            .unwrap()
            .supported()
    );
}

#[tokio::test]
async fn previous_unresolved_request_remains_independently_reconcilable() {
    let (_temp, journal) = store();
    let api = Fake::new();
    let library = LibraryId::new();
    // Preserve an original whose outcome cannot currently be read.
    let mut original = Intent::new(vec![]);
    original.dispatched = true;
    let command = original.correlation;
    journal
        .update(|all| {
            all.insert("scope".into(), original);
            Ok(())
        })
        .unwrap();
    api.durable.store(true, Ordering::SeqCst);
    let current = new_with(
        &api,
        &journal,
        "scope",
        library,
        Some(command),
        Consent::KeepUnresolved,
    )
    .await
    .unwrap()
    .intent
    .unwrap()
    .correlation;
    // The old command finishes admission later; its durable private binding is now readable.
    let scan = Uuid::new_v4();
    let row = record(library, scan, Some(scan), "completed");
    let admission = ScanCommandAcceptedResponse {
        scan_id: scan,
        correlation_id: scan,
        status: ScanLifecycleStatus::Pending,
        mode: ScanRunMode::Manual,
        idempotency_key: String::new(),
        run_key: ScanRunMode::Manual.run_key(library),
        disposition: ScanStartDisposition::Reused,
    };
    api.rows.lock().unwrap().push(row.clone());
    api.commands.lock().unwrap().insert(
        command,
        wire::Command {
            command_id: command,
            library_id: library,
            mode: ScanRunMode::Manual,
            admission,
            run: serde_json::from_value(row).unwrap(),
            admitted_at: chrono::Utc::now(),
        },
    );
    let checked =
        check_selected(&api, &journal, "scope", library, Some(command))
            .await
            .unwrap();
    assert_eq!(checked.intent.unwrap().correlation, current);
    let old = journal
        .current("scope")
        .unwrap()
        .unwrap()
        .previous
        .remove(0);
    assert_eq!(old.correlation, command);
    assert_eq!(old.terminal.unwrap().scan_id, scan);
    assert_eq!(api.posts.lock().unwrap().len(), 1);
}

#[tokio::test]
async fn explicit_unsupported_contract_is_not_legacy_history_alias_recovery() {
    let (_temp, journal) = store();
    let api = Fake::new();
    let library = LibraryId::new();
    let mut receipt = Intent::new(vec![]);
    receipt.dispatched = true;
    let command = receipt.correlation;
    journal
        .update(|all| {
            all.insert("scope".into(), receipt);
            Ok(())
        })
        .unwrap();
    api.rows.lock().unwrap().push(record(
        library,
        command,
        Some(command),
        "completed",
    ));
    api.unsupported.store(true, Ordering::SeqCst);
    let saved = std::fs::read(&journal.0).unwrap();
    let error = check_with(&api, &journal, "scope", library)
        .await
        .unwrap_err();
    assert!(error.contains("unsupported"));
    assert_eq!(api.reads.load(Ordering::SeqCst), 0);
    assert!(api.posts.lock().unwrap().is_empty());
    assert_eq!(std::fs::read(&journal.0).unwrap(), saved);
}

#[tokio::test]
async fn terminal_evidence_rejects_a_contradictory_run_without_replacing_receipt()
 {
    let (_temp, journal) = store();
    let api = Fake::new();
    api.durable.store(true, Ordering::SeqCst);
    let library = LibraryId::new();
    let first = start_with(&api, &journal, "scope", library, None)
        .await
        .unwrap();
    let scan = first.scan.unwrap().scan_id;
    let saved = std::fs::read(&journal.0).unwrap();
    *api.rows.lock().unwrap() =
        vec![record(library, scan, Some(scan), "running")];
    let error = check_with(&api, &journal, "scope", library)
        .await
        .unwrap_err();
    assert!(error.contains("contradicts"));
    assert_eq!(std::fs::read(&journal.0).unwrap(), saved);
    assert!(
        Observation::local(journal.current("scope").unwrap()).saved_terminal
    );
    assert_eq!(api.posts.lock().unwrap().len(), 1);
}
