use super::super::enrollment::tests::{Reply, api, presence, read, serve};
use super::*;
use serde_json::{Value, json};
use std::sync::{Arc, Mutex};
fn presence_at(incarnation: u128, state: &str) -> Value {
    let mut value = presence();
    value["incarnation"] = json!(Uuid::from_u128(incarnation));
    value["state"] = json!(state);
    value
}
async fn output(task: Task<Message>) -> Message {
    use futures::StreamExt;
    let mut stream =
        iced_runtime::task::into_stream(task).expect("reenrollment task");
    match stream.next().await.unwrap() {
        iced_runtime::Action::Output(message) => message,
        _ => panic!("C1 must not request a native runtime action"),
    }
}
async fn current_api(url: String) -> ferrex_player_api::ApiClient {
    let api = api(url).await;
    let mut token = api.get_token().await.unwrap();
    token.session_id = Some(Uuid::from_u128(30));
    api.set_refreshed_token(token).await;
    api
}
#[tokio::test]
async fn c1_reenrollment_uses_actual_cas_and_counters_and_lost_ack_is_get_only()
{
    for (lost, absent, late) in [
        (false, false, false),
        (true, false, false),
        (false, true, false),
        (false, false, true),
    ] {
        let temporary = tempfile::tempdir().unwrap();
        let root = temporary.path().join("receiver");
        let disk = root.clone();
        let requests =
            Arc::new(Mutex::new(Vec::<(String, String, Vec<u8>)>::new()));
        let seen = requests.clone();
        let mut registered = false;
        let mut original_request = None;
        let (url, server) = serve(if lost { 9 } else { 5 }, move |request| {
            seen.lock().unwrap().push((
                request.method.clone(),
                request.path.clone(),
                request.body.clone(),
            ));
            if request.method == "POST" {
                assert_eq!(request.path, "/api/v1/companion/receivers");
                let wire: ferrex_core::api::types::companion::RegisterReceiver =
                    serde_json::from_slice(&request.body).unwrap();
                assert_eq!(
                    wire.expected_incarnation,
                    (!absent).then_some(Uuid::from_u128(5))
                );
                assert!(wire.supported_actions.is_empty());
                original_request = Some(wire.request_id);
                let index: Vec<String> = serde_json::from_slice(
                    &std::fs::read(disk.join("index.json")).unwrap(),
                )
                .unwrap();
                let state: Value = serde_json::from_slice(
                    &std::fs::read(disk.join(&index[1]).join("state.json"))
                        .unwrap(),
                )
                .unwrap();
                assert!(
                    state["payload"]["registration"]["dispatched"]
                        .as_bool()
                        .unwrap()
                );
                let bytes: Vec<u8> = serde_json::from_value(
                    state["payload"]["registration"]["bytes"].clone(),
                )
                .unwrap();
                assert_eq!(bytes, request.body);
                assert_eq!(
                    state["payload"]["reenrollment"]["cas"]["incarnation"],
                    json!((!absent).then_some(Uuid::from_u128(5)))
                );
                assert!(state["payload"]["reenrollment"]["cas"].is_object());
                assert!(
                    state["payload"]["reenrollment"]["native_owner_id"]
                        .is_null()
                );
                registered = true;
                return Reply {
                    data: presence_at(6, "fresh"),
                    truncate: lost,
                    status: 200,
                };
            }
            assert_eq!(request.method, "GET");
            let data = if request.path == "/api/v1/companion/receivers/current"
            {
                if absent && !registered {
                    Value::Null
                } else {
                    presence_at(
                        if registered { 6 } else { 5 },
                        if registered { "fresh" } else { "revoked" },
                    )
                }
            } else if request
                .path
                .starts_with("/api/v1/companion/registrations/")
            {
                assert_eq!(
                    request.path,
                    format!(
                        "/api/v1/companion/registrations/{}",
                        original_request.unwrap()
                    )
                );
                presence_at(6, "fresh")
            } else if request.path.ends_with("/enrollment") {
                assert!(request.path.contains(&Uuid::from_u128(6).to_string()));
                json!({"version":1,"receiver":presence_at(6,"fresh"),"control_epoch":4,"local_sequence":7,"snapshot_sequence":Some(21u64),"server_time":chrono::Utc::now()})
            } else {
                read(&request.path, false)
            };
            Reply {
                data,
                truncate: false,
                status: 200,
            }
        });
        let receiver = super::super::driver::tests::receiver(url.clone()).await;
        let mut runtime = Runtime::open(receiver, root.clone()).await.unwrap();
        let old = runtime.identity().clone();
        let before = runtime.driver.as_ref().unwrap().snapshot().clone();
        let mut player = PlayerDomainState::default();
        let generation = player.playback_generation;
        runtime.revoke(&mut player);
        assert!(runtime.retired_executor.is_none());
        let api = current_api(url).await;
        let current = api.companion_session().await.unwrap();
        let completion =
            output(runtime.re_enroll(current.clone(), &mut player)).await;
        assert_eq!(
            runtime.endpoint_drain_classification(),
            DrainClassification::Pending
        );
        if late {
            drop(runtime.update_retired(completion.clone(), &mut player));
            assert_eq!(runtime.status(), RuntimeStatus::Revoked);
            assert_eq!(runtime.identity(), &old);
            assert_eq!(
                runtime.endpoint_drain_classification(),
                DrainClassification::NoExecutorJoined
            );
            assert!(runtime.take_retired_executor().is_none());
            assert!(player.video_opt.is_none());
            assert!(player.quiesce_idle_companion_admission().is_err());
            drop(runtime.update_retired(completion, &mut player));
            server.join().unwrap();
            continue;
        }
        drop(runtime.update(completion.clone(), &mut player, None));
        if lost {
            assert_eq!(runtime.status(), RuntimeStatus::Revoked);
            assert!(runtime.reenrollment.is_some());
            let completion =
                output(runtime.re_enroll(current, &mut player)).await;
            drop(runtime.update(completion, &mut player, None));
        }
        assert_eq!(runtime.status(), RuntimeStatus::Ready);
        assert_eq!(runtime.identity().incarnation, Uuid::from_u128(6));
        assert_ne!(runtime.identity().run_id, old.run_id);
        assert_eq!(
            runtime
                .driver
                .as_ref()
                .unwrap()
                .snapshot()
                .enrollment
                .as_ref()
                .unwrap()
                .control_epoch,
            4
        );
        assert!(runtime.projector.is_some());
        let installed = runtime.identity().clone();
        drop(runtime.update(completion, &mut player, None));
        assert_eq!(runtime.identity(), &installed);
        assert!(player.video_opt.is_none());
        assert_eq!(player.playback_generation, generation);
        assert!(player.current_media_id.is_none());
        server.join().unwrap();
        assert_eq!(
            requests
                .lock()
                .unwrap()
                .iter()
                .filter(|(method, _, _)| method == "POST")
                .count(),
            1
        );
        let index: Vec<String> = serde_json::from_slice(
            &std::fs::read(root.join("index.json")).unwrap(),
        )
        .unwrap();
        let value: Value = serde_json::from_slice(
            &std::fs::read(root.join(&index[0]).join("state.json")).unwrap(),
        )
        .unwrap();
        let retained: super::super::journal::Snapshot =
            serde_json::from_value(value["payload"].clone()).unwrap();
        assert_eq!(retained, before);
        runtime.driver.take().unwrap().close().await.unwrap();
    }
}
#[tokio::test]
async fn c1_reenrollment_rejects_other_account_before_io_and_native_birth_after_close()
 {
    let temporary = tempfile::tempdir().unwrap();
    let receiver =
        super::super::driver::tests::receiver("http://fixture.invalid".into())
            .await;
    let mut runtime =
        Runtime::open(receiver, temporary.path().join("receiver"))
            .await
            .unwrap();
    let mut player = PlayerDomainState::default();
    runtime.revoke(&mut player);
    let api = current_api("http://fixture.invalid".into()).await;
    let mut token = api.get_token().await.unwrap();
    token.user_id = Some(Uuid::from_u128(99));
    api.set_token(Some(token)).await;
    let message = output(
        runtime.re_enroll(api.companion_session().await.unwrap(), &mut player),
    )
    .await;
    drop(runtime.update(message, &mut player, None));
    assert!(matches!(
        runtime.reenrollment_error(),
        Some(DriverError::Fenced)
    ));
    assert_eq!(runtime.identity().incarnation, Uuid::from_u128(5));
    // A later local playback attempt changes the empty-owner admission boundary;
    // it cannot be reopened by an old C1 completion or another scope's task.
    player.begin_playback_attempt();
    assert!(!runtime.reenrollment_ready(&player));
}
