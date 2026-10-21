use super::*;
#[tokio::test]
async fn stop_joins_borrowed_transfer_driver_without_clearing_historical_effect()
 {
    let receiver =
        super::super::driver::tests::receiver("http://fixture.invalid".into())
            .await;
    let temporary = tempfile::tempdir().unwrap();
    let mut runtime =
        Runtime::open(receiver, temporary.path().join("receiver"))
            .await
            .unwrap();
    let permit = super::super::driver::tests::historical_permit(
        runtime.driver.as_mut().unwrap(),
    )
    .await;
    runtime
        .driver
        .as_mut()
        .unwrap()
        .mark_unknown(permit.operation_id)
        .await
        .unwrap();
    let before = runtime.driver.as_ref().unwrap().snapshot().records
        [&permit.operation_id]
        .clone();
    runtime.transfer_admission = true;
    let driver = runtime.driver.take().unwrap();
    let old_gate = runtime.receiver.effect_fence().local_gate();
    let mut player = PlayerDomainState::default();
    runtime.request_transfer_stop(&mut player);
    assert!(
        runtime
            .receiver
            .effect_fence()
            .check(runtime.identity().run_id, old_gate)
            .is_err(),
        "Stop fences authorizations even while an HTTP task owns the only driver"
    );
    assert!(
        runtime.driver.is_none(),
        "Stop must not manufacture a second executor"
    );
    let completed = Message::Completed(Completion {
        run: runtime.identity().run_id,
        value: Arc::new(Mutex::new(Some((
            driver,
            IoOutcome::Transfer(Box::new(
                transfer::TransferIo::SourceAuthorized(Err(
                    DriverError::Unknown,
                )),
            )),
        )))),
    });
    drop(runtime.update(completed, &mut player, None));
    let driver = runtime.driver.take().unwrap();
    assert_eq!(
        driver.snapshot().records[&permit.operation_id],
        before,
        "cancelled input does not erase an already-dispatched unknown effect"
    );
    assert!(driver.snapshot().records[&permit.operation_id].unknown);
    assert!(
        player.video_opt.is_none(),
        "late transfer completion cannot allocate or load"
    );
    assert!(
        !runtime.input_requires_transfer_resolution(),
        "navigation no longer queues behind stopped work"
    );
    driver.close().await.unwrap();
}
#[tokio::test]
async fn companion_receiver_runtime_duplicate_root_completion_is_consumed_once()
{
    let receiver =
        super::super::driver::tests::receiver("http://fixture.invalid".into())
            .await;
    let temporary = tempfile::tempdir().unwrap();
    let mut runtime =
        Runtime::open(receiver, temporary.path().join("receiver"))
            .await
            .unwrap();
    let driver = runtime.driver.take().unwrap();
    let completion = Completion {
        run: runtime.identity().run_id,
        value: Arc::new(Mutex::new(Some((
            driver,
            IoOutcome::Poll(Ok(vec![])),
        )))),
    };
    let mut player = PlayerDomainState::default();
    drop(runtime.update(
        Message::Completed(completion.clone()),
        &mut player,
        None,
    ));
    let held = runtime.driver.take().unwrap();
    drop(runtime.update(Message::Completed(completion), &mut player, None));
    assert!(
        runtime.driver.is_none(),
        "a duplicate message cannot restore a second driver or execute another permit"
    );
    held.close().await.unwrap();
}

#[tokio::test]
async fn companion_receiver_runtime_epoch_http_follows_durable_bytes_and_late_revocation_fences_completion()
 {
    use futures::StreamExt;
    use std::{
        io::{Read, Write},
        net::TcpListener,
        thread,
    };
    for revoke in [false, true] {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let receiver = super::super::driver::tests::receiver(url).await;
        let temporary = tempfile::tempdir().unwrap();
        let root = temporary.path().join("receiver");
        let mut runtime = Runtime::open(receiver, root.clone()).await.unwrap();
        let original = runtime.identity().clone();
        let (reached, ready) = tokio::sync::oneshot::channel();
        let (resume, wait) = std::sync::mpsc::channel();
        let server = thread::spawn(move || {
            let (mut socket, _) = listener.accept().unwrap();
            socket
                .set_read_timeout(Some(Duration::from_secs(5)))
                .unwrap();
            let mut request = Vec::new();
            let body = loop {
                let mut bytes = [0; 4096];
                let count = socket.read(&mut bytes).unwrap();
                assert!(count > 0);
                request.extend_from_slice(&bytes[..count]);
                if let Some(end) =
                    request.windows(4).position(|bytes| bytes == b"\r\n\r\n")
                {
                    let head = String::from_utf8_lossy(&request[..end]);
                    let len: usize = head
                        .lines()
                        .find_map(|line| {
                            line.to_ascii_lowercase()
                                .strip_prefix("content-length: ")
                                .and_then(|value| value.parse().ok())
                        })
                        .unwrap();
                    if request.len() >= end + 4 + len {
                        assert!(head.starts_with(
                            "POST /api/v1/companion/connected/receivers/"
                        ));
                        break request[end + 4..end + 4 + len].to_vec();
                    }
                }
            };
            let index: Vec<String> = serde_json::from_slice(
                &std::fs::read(root.join("index.json")).unwrap(),
            )
            .unwrap();
            let stored: serde_json::Value = serde_json::from_slice(
                &std::fs::read(root.join(&index[0]).join("state.json"))
                    .unwrap(),
            )
            .unwrap();
            let durable_bytes: Vec<u8> = serde_json::from_value(
                stored["payload"]["epoch"]["request"]["bytes"].clone(),
            )
            .unwrap();
            assert_eq!(durable_bytes, body);
            assert!(stored["payload"]["epoch"]["acknowledged"].is_null());
            let _ = reached.send(());
            wait.recv_timeout(Duration::from_secs(5)).unwrap();
            let body =
                serde_json::json!({"status":"success","data":1}).to_string();
            write!(socket,"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",body.len(),body).unwrap();
        });
        let task = runtime.bootstrap(LocalSupersession {
            expected_control_epoch: 0,
            local_sequence: 1,
        });
        let mut player = PlayerDomainState::default();
        let outputs = async move {
            let mut stream = iced_runtime::task::into_stream(task).unwrap();
            match stream.next().await.unwrap() {
                iced_runtime::Action::Output(message) => message,
                _ => panic!("feature task requested a native runtime action"),
            }
        };
        let control = async {
            ready.await.unwrap();
            if revoke {
                runtime.revoke(&mut player);
            }
            resume.send(()).unwrap();
        };
        let (message, ()) = tokio::join!(outputs, control);
        server.join().unwrap();
        drop(runtime.update(message, &mut player, None));
        assert_eq!(
            runtime.identity(),
            &original,
            "no mode/recovery completion creates a new receiver"
        );
        assert_eq!(runtime.projector.is_some(), !revoke);
        if revoke {
            assert_eq!(runtime.status(), RuntimeStatus::Revoked);
            assert!(runtime.retirement_refused());
            assert!(
                runtime.take_retired_executor().is_none(),
                "an absent native owner cannot prove a drain"
            );
        }
        runtime.driver.take().unwrap().close().await.unwrap();
    }
}

#[tokio::test]
async fn restart_bootstrap_completion_cannot_cross_local_intent_or_revocation()
{
    for revoked in [false, true] {
        let receiver = super::super::driver::tests::receiver(
            "http://fixture.invalid".into(),
        )
        .await;
        let temporary = tempfile::tempdir().unwrap();
        let mut runtime =
            Runtime::open(receiver, temporary.path().join("receiver"))
                .await
                .unwrap();
        let gate = runtime.receiver.effect_fence().local_gate();
        let driver = runtime.driver.take().unwrap();
        let mut player = PlayerDomainState::default();
        if revoked {
            runtime.revoke(&mut player);
        } else {
            runtime.local_intent(&mut player);
        }
        let completed = Message::Completed(Completion {
            run: runtime.identity().run_id,
            value: Arc::new(Mutex::new(Some((
                driver,
                IoOutcome::BootstrapPublished {
                    gate,
                    idle: true,
                    result: Ok(()),
                },
            )))),
        });
        drop(runtime.update(completed, &mut player, None));
        assert!(!runtime.bootstrap_published);
        assert!(runtime.bootstrap_idle_gate.is_none());
        assert!(runtime.take_process_recovery_notice().is_none());
        if revoked {
            let driver = runtime.driver.take().unwrap();
            let completed = Message::Completed(Completion {
                run: runtime.identity().run_id,
                value: Arc::new(Mutex::new(Some((
                    driver,
                    IoOutcome::ProcessReady(Ok(())),
                )))),
            });
            drop(runtime.update(completed, &mut player, None));
            assert!(!runtime.process_ready);
            assert!(runtime.take_process_recovery_notice().is_none());
        }
        assert!(player.native_owner_identity().is_none());
        runtime.driver.take().unwrap().close().await.unwrap();
    }
}

#[test]
fn restart_recovery_acknowledgement_clears_only_its_own_warning() {
    let mut displayed = None;
    let mut error = None;
    ProcessRecoveryNotice::WaitingForState.apply(&mut displayed, &mut error);
    assert!(
        error
            .as_deref()
            .unwrap()
            .contains("publish its playback status")
    );
    ProcessRecoveryNotice::ClosureBlocked.apply(&mut displayed, &mut error);
    assert!(
        error
            .as_deref()
            .unwrap()
            .contains("not been confirmed closed")
    );
    error = Some("A different operation has an unknown outcome".into());
    ProcessRecoveryNotice::Recovered.apply(&mut displayed, &mut error);
    assert_eq!(
        error.as_deref(),
        Some("A different operation has an unknown outcome")
    );
    assert!(displayed.is_none());
    error = None;
    ProcessRecoveryNotice::ConnectionUnavailable
        .apply(&mut displayed, &mut error);
    ProcessRecoveryNotice::Recovered.apply(&mut displayed, &mut error);
    assert!(error.is_none());
}
