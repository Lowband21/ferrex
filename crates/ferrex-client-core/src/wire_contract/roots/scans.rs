//! Durable scan fixtures with a caller-private command that joins an
//! existing run. Never confuse the two correlation IDs.
use super::{STATUS, account::effective, id, references::grant, unit_enum};
use crate::{
    account::{
        AccountClient,
        administration::scans::{ScanClient, ScanControl, ScanPhase},
    },
    wire_contract::{Fixture, Root},
};
use ferrex_api_types::{
    api::types::{ApiResponse, scan::*},
    types::{LibraryId, chrono::DateTime},
};

fn success(value: impl serde::Serialize) -> Vec<u8> {
    serde_json::to_vec(&ApiResponse::success(value)).unwrap()
}

fn caps() -> ScanRecoveryCapabilities {
    ScanRecoveryCapabilities {
        version: 1,
        durable_run_status: true,
        durable_start_commands: true,
        start_command_replay: false,
        library_active_runs: true,
    }
}

fn client() -> ScanClient {
    let mut rights = effective();
    rights["permissions"]["libraries:scan"] = serde_json::json!(true);
    let account =
        AccountClient::new(&grant(), &id(0xd2).to_string(), true).unwrap();
    account
        .administration(200, None, &success(rights))
        .unwrap()
        .scans(&id(0xa1).to_string(), 200, None, &success(caps()))
        .unwrap()
}

fn active() -> ScanRunStatusDto {
    let now = DateTime::from_timestamp(1_700_000_000, 0).unwrap();
    ScanRunStatusDto {
        scan_id: id(0x61),
        library_id: LibraryId(id(0xa1)),
        mode: ScanRunMode::Manual,
        correlation_id: id(0x62),
        status: ScanLifecycleStatus::Running,
        sequence: 10,
        completed_items: 8,
        total_items: 20,
        retrying_items: 1,
        dead_lettered_items: 0,
        started_at: now,
        updated_at: now,
        terminal_at: None,
        last_error: None,
    }
}

fn lookup() -> ScanStartCommandLookupResponse {
    let run = active();
    let admission = ScanCommandAcceptedResponse {
        scan_id: run.scan_id,
        correlation_id: run.correlation_id,
        status: ScanLifecycleStatus::Running,
        mode: run.mode,
        idempotency_key: "example".into(),
        run_key: "run".into(),
        disposition: ScanStartDisposition::Reused,
    };
    ScanStartCommandLookupResponse {
        version: 1,
        command: Some(ScanStartCommandStatus {
            command_id: id(0x63),
            library_id: run.library_id,
            mode: run.mode,
            admission,
            admitted_at: run.updated_at,
            run,
        }),
    }
}

pub(super) fn root() -> Root {
    Root {
        name: "admin_scans",
        what: "GET /api/v1/libraries/{id}/scans:active, ScanActiveRunsResponse",
        fixtures: || {
            vec![Fixture::success(
                "manual",
                ScanActiveRunsResponse {
                    version: 1,
                    runs: vec![active()],
                },
            )]
        },
        decode: |s, r, b| {
            Ok(format!("{:#?}\n", client().decode_active(s, r, b)?))
        },
        enums: || {
            vec![
                (
                    "$.data.runs[].mode",
                    unit_enum!(ScanRunMode, Manual, Maintenance, Resume),
                ),
                (
                    "$.data.runs[].status",
                    unit_enum!(
                        ScanLifecycleStatus,
                        Pending,
                        Running,
                        Paused,
                        Completed,
                        Failed,
                        Canceled
                    ),
                ),
            ]
        },
        refused: &[
            ("$.data.runs[].status", "completed"),
            ("$.data.runs[].status", "failed"),
            ("$.data.runs[].status", "canceled"),
        ],
        checked: &[STATUS],
        opaque: &[],
        sets: &[],
        maps: &[],
    }
}

#[test]
fn command_recovery_checks_both_sides_of_a_reused_admission() {
    let c = client();
    assert!(!c.supports_replay());
    let key = id(0x63).to_string();
    let body = c.start(&key).unwrap().body.unwrap();
    let start: StartScanRequest = serde_json::from_slice(&body).unwrap();
    assert_eq!(start.correlation_id, Some(id(0x63)));
    let result = c
        .decode_command(&key, None, 200, None, &success(lookup()))
        .unwrap()
        .unwrap();
    assert!(result.admission.reused);
    assert_ne!(result.admission.correlation, key);
    let mut prior = result.admission;
    prior.scan = id(2).to_string();
    assert!(
        c.decode_command(&key, Some(&prior), 200, None, &success(lookup()))
            .is_err()
    );
    let mut other = lookup();
    other.command.as_mut().unwrap().run.correlation_id = id(4);
    assert!(
        c.decode_command(&key, None, 200, None, &success(other))
            .is_err()
    );
    assert!(
        c.decode_command(
            &key,
            None,
            200,
            None,
            &success(serde_json::json!({"version":1}))
        )
        .is_err()
    );
    assert_eq!(
        c.decode_command(
            &key,
            None,
            200,
            None,
            &success(ScanStartCommandLookupResponse {
                version: 1,
                command: None
            })
        )
        .unwrap(),
        None
    );
}

#[test]
fn only_authorized_live_runs_can_be_controlled() {
    let c = client();
    let read = |row| {
        c.decode_active(
            200,
            None,
            &success(ScanActiveRunsResponse {
                version: 1,
                runs: vec![row],
            }),
        )
    };
    let mut run = read(active()).unwrap().remove(0);
    assert_eq!(run.phase, ScanPhase::Running);
    let body = c.control(&run, ScanControl::Pause).unwrap().body.unwrap();
    assert_eq!(
        serde_json::from_slice::<ScanCommandRequest>(&body)
            .unwrap()
            .scan_id,
        id(0x61)
    );
    assert!(c.control(&run, ScanControl::Resume).is_err());
    run.library = id(42).to_string();
    assert!(c.control(&run, ScanControl::Cancel).is_err());
    let mut stale = active();
    stale.library_id = LibraryId(id(42));
    assert!(read(stale).is_err());
    let mut done = active();
    done.status = ScanLifecycleStatus::Completed;
    assert!(read(done.clone()).is_err());
    done.terminal_at = Some(done.updated_at);
    assert!(read(done.clone()).is_err());
    let lookup = success(ScanRunLookupResponse {
        version: 1,
        run: Some(done),
    });
    let terminal = c
        .decode_lookup(&id(0x61).to_string(), 200, None, &lookup)
        .unwrap()
        .unwrap();
    assert!(c.control(&terminal, ScanControl::Pause).is_err());
    assert!(
        c.decode_lookup(&id(5).to_string(), 200, None, &lookup)
            .is_err()
    );
}

#[test]
fn admission_needs_durable_keys_and_the_matching_http_status() {
    let c = client();
    let key = id(0x63).to_string();
    let mut receipt = lookup().command.unwrap().admission;
    assert!(
        c.decode_start(&key, 200, None, &success(&receipt))
            .unwrap()
            .reused
    );
    assert!(c.decode_start(&key, 202, None, &success(&receipt)).is_err());
    receipt.disposition = ScanStartDisposition::Created;
    assert!(
        !c.decode_start(&key, 202, None, &success(&receipt))
            .unwrap()
            .reused
    );
    assert!(c.decode_start(&key, 200, None, &success(&receipt)).is_err());
    for field in [
        "mode",
        "status",
        "disposition",
        "run_key",
        "idempotency_key",
    ] {
        let mut data = serde_json::to_value(lookup()).unwrap();
        let missing = &mut data["command"]["admission"];
        missing.as_object_mut().unwrap().remove(field);
        assert!(c.decode_start(&key, 200, None, &success(missing)).is_err());
        assert!(
            c.decode_command(&key, None, 200, None, &success(data))
                .is_err()
        );
    }
    let mut invalid = active();
    invalid.sequence = u64::MAX;
    assert!(
        c.decode_active(
            200,
            None,
            &success(ScanActiveRunsResponse {
                version: 1,
                runs: vec![invalid]
            })
        )
        .is_err()
    );
}
