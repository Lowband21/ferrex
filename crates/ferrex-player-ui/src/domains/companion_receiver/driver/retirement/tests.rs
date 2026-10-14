//! Historical assertion fixtures test factual transport/storage only. No live
//! RetiredExecutor/native witness is fabricated or extracted in this module.
use super::*;
use ferrex_core::player_prelude::AuthToken;
use ferrex_player_api::ApiClient;
use std::{
    io::{Read, Write},
    net::TcpListener,
    thread,
};

async fn historical(
    root: PathBuf,
    url: String,
) -> (Driver, RetireReceiverCommand, Uuid) {
    let receiver = super::super::tests::receiver(url).await;
    let mut driver = Driver::open(&receiver, root).await.unwrap();
    let permit = super::super::tests::historical_permit(&mut driver).await;
    driver
        .write(Transition::CloseExecutor {
            instance_id: Uuid::from_u128(90),
            dispatch_barrier: 1,
        })
        .await
        .unwrap();
    let request = RetireReceiverCommand {
        version: 1,
        request_id: Uuid::now_v7(),
        issued_at: chrono::Utc::now(),
        original_auth_session_id: driver.identity.credentials.auth_session_id,
        execution_id: permit.execution_id,
        expected: permit.expected.fence,
        quiescence: RetiredExecutorQuiescence {
            witness_id: Uuid::now_v7(),
            executor_instance_id: Uuid::from_u128(90),
            dispatch_barrier: 1,
            drained_through: 1,
        },
    };
    driver.fence.revoke();
    (driver, request, permit.operation_id)
}
async fn current(url: String, account: Uuid) -> CompanionSession {
    let api = ApiClient::new(url);
    api.set_token(Some(AuthToken {
        access_token: "renewed-fixture".into(),
        refresh_token: "fixture".into(),
        expires_in: 3600,
        session_id: Some(Uuid::from_u128(30)),
        device_session_id: Some(Uuid::from_u128(4)),
        user_id: Some(account),
        scope: Default::default(),
    }))
    .await;
    api.companion_session().await.unwrap()
}
#[tokio::test]
async fn receiver_retirement_exact_factual_replay_keeps_original_packet_and_uncertainty()
 {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("receiver");
    let (mut driver, packet, operation) =
        historical(root.clone(), url.clone()).await;
    driver
        .write(Transition::RetirementPrepared {
            operation,
            request: StoredRequest {
                bytes: serde_json::to_vec(&packet).unwrap(),
                request: packet.clone(),
            },
        })
        .await
        .unwrap();
    driver
        .write(Transition::RetirementDispatched(operation))
        .await
        .unwrap();
    let original = driver.durable.records[&operation].clone();
    let bytes = original.retirement.as_ref().unwrap().request.bytes.clone();
    let mut receipt = original.delivery.receipt.clone();
    receipt.execution = Execution::Superseded;
    receipt.execution_id = Some(packet.execution_id);
    receipt.sequence = 3;
    receipt.reason = Some("retired_authority_effect_unknown".into());
    let returned = RetiredReceiverFacts {
        version: 1,
        operation_id: operation,
        request_id: packet.request_id,
        witness_id: packet.quiescence.witness_id,
        authority_retired: true,
        requires_fresh_selection: true,
        effect_unknown: true,
        target_failed_before_effect: None,
        receipt,
    };
    let reply = returned.clone();
    let server = thread::spawn(move || {
        for index in 0..2 {
            let (mut socket, _) = listener.accept().unwrap();
            socket
                .set_read_timeout(Some(Duration::from_secs(5)))
                .unwrap();
            let mut request = Vec::new();
            let (end, len) = loop {
                let mut buf = [0; 4096];
                let n = socket.read(&mut buf).unwrap();
                assert!(n > 0);
                request.extend_from_slice(&buf[..n]);
                if let Some(end) =
                    request.windows(4).position(|b| b == b"\r\n\r\n")
                {
                    let head = String::from_utf8_lossy(&request[..end]);
                    let len = head
                        .lines()
                        .find_map(|l| {
                            l.to_ascii_lowercase()
                                .strip_prefix("content-length: ")
                                .and_then(|v| v.parse::<usize>().ok())
                        })
                        .unwrap_or(0);
                    if request.len() >= end + 4 + len {
                        break (end, len);
                    }
                }
            };
            let head = String::from_utf8_lossy(&request[..end]);
            let data = if index == 0 {
                assert!(head.starts_with("GET "));
                serde_json::json!({"schema_version":1,"server_id":Uuid::from_u128(1),"home":null,"history":null,"discovery_progress":null})
            } else {
                assert!(head.starts_with(&format!("POST /api/v1/companion/connected/commands/{operation}/retire-receiver ")));
                assert_eq!(request[end + 4..end + 4 + len], bytes);
                let index: Vec<String> = serde_json::from_slice(
                    &std::fs::read(root.join("index.json")).unwrap(),
                )
                .unwrap();
                let payload: serde_json::Value = serde_json::from_slice(
                    &std::fs::read(root.join(&index[0]).join("state.json"))
                        .unwrap(),
                )
                .unwrap();
                assert!(payload["payload"]["records"][operation.to_string()]["retirement"]["dispatched"].as_bool().unwrap());
                serde_json::to_value(&reply).unwrap()
            };
            let body =
                serde_json::json!({"status":"success","data":data}).to_string();
            write!(socket,"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",body.len(),body).unwrap();
        }
    });
    let result = driver
        .reconcile_retirement(current(url, Uuid::from_u128(2)).await, operation)
        .await
        .unwrap();
    server.join().unwrap();
    assert_eq!(result, returned);
    let after = &driver.durable.records[&operation];
    assert_eq!(after.permit, original.permit);
    assert_eq!(after.receipt, original.receipt);
    assert_eq!(
        after.retirement.as_ref().unwrap().request,
        original.retirement.as_ref().unwrap().request
    );
    assert_eq!(after.retirement.as_ref().unwrap().response, Some(returned));
    assert!(driver.live_owner.is_none());
    driver.close().await.unwrap();
}
#[tokio::test]
async fn receiver_retirement_packet_refuses_changed_barrier_and_missing_authorization()
 {
    let temp = tempfile::tempdir().unwrap();
    let (mut driver, packet, operation) = historical(
        temp.path().join("receiver"),
        "http://fixture.invalid".into(),
    )
    .await;
    let original = driver.durable.clone();
    let mut changed = packet.clone();
    changed.quiescence.drained_through = 2;
    assert!(matches!(
        driver
            .write(Transition::RetirementPrepared {
                operation,
                request: StoredRequest {
                    bytes: serde_json::to_vec(&changed).unwrap(),
                    request: changed
                }
            })
            .await,
        Err(DriverError::Journal(journal::JournalError::Conflict))
    ));
    assert_eq!(driver.durable, original);
    driver
        .write(Transition::RetirementPrepared {
            operation,
            request: StoredRequest {
                bytes: serde_json::to_vec(&packet).unwrap(),
                request: packet.clone(),
            },
        })
        .await
        .unwrap();
    let mut record = driver.durable.records[&operation].clone();
    record.permit = None;
    record.retired_facts = None;
    assert!(matches!(
        original_authorization(&record),
        Err(DriverError::RecoveryRequired)
    ));
    let mut facts = record.delivery.receipt.clone();
    facts.execution_id = Some(packet.execution_id);
    facts.execution = Execution::Authorized;
    record.retired_facts = Some(RetiredCommandFacts {
        channel_start_outcome: None,
        version: 1,
        original_auth_session_id: driver.durable.scope.auth_session_id,
        endpoint: RecoveredEndpoint::Receiver,
        authority_retired: true,
        requires_fresh_selection: true,
        last_receipt: facts,
        effect_unknown: true,
        target_failed_before_effect: None,
    });
    assert_eq!(
        original_authorization(&record).unwrap(),
        (packet.execution_id, packet.expected)
    );
    record.authorization = None;
    assert!(matches!(
        original_authorization(&record),
        Err(DriverError::RecoveryRequired)
    ));
    let wrong =
        current("http://fixture.invalid".into(), Uuid::from_u128(99)).await;
    assert!(matches!(
        driver.reconcile_retirement(wrong, operation).await,
        Err(DriverError::Fenced)
    ));
    driver.close().await.unwrap();
}
