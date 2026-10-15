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
async fn durable_reenrollment_adopts_live_presence_without_registering_or_replaying()
 {
    for late in [false, true] {
        let temporary = tempfile::tempdir().unwrap();
        let root = temporary.path().join("receiver");
        let requests = Arc::new(Mutex::new(Vec::<String>::new()));
        let seen = requests.clone();
        let (url, server) = serve(4, move |request| {
            assert_eq!(
                request.method, "GET",
                "Only the live connection may register a receiver"
            );
            seen.lock().unwrap().push(request.path.clone());
            let data = if request.path == "/api/v1/companion/receivers/current"
            {
                presence_at(6, "fresh")
            } else if request.path.ends_with("/enrollment") {
                assert!(request.path.contains(&Uuid::from_u128(6).to_string()));
                json!({"version":1,"receiver":presence_at(6,"fresh"),"control_epoch":4,"local_sequence":7,"snapshot_sequence":21,"server_time":chrono::Utc::now()})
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
        let api = current_api(url).await;
        let completion = output(
            runtime
                .re_enroll(api.companion_session().await.unwrap(), &mut player),
        )
        .await;
        if late {
            drop(runtime.update_retired(completion.clone(), &mut player));
            assert_eq!(runtime.status(), RuntimeStatus::Revoked);
            assert_eq!(runtime.identity(), &old);
            drop(runtime.update_retired(completion, &mut player));
        } else {
            drop(runtime.update(completion.clone(), &mut player, None));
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
            let installed = runtime.identity().clone();
            drop(runtime.update(completion, &mut player, None));
            assert_eq!(runtime.identity(), &installed);
        }
        assert!(player.video_opt.is_none());
        assert!(player.current_media_id.is_none());
        assert_eq!(player.playback_generation, generation);
        server.join().unwrap();
        assert_eq!(requests.lock().unwrap().len(), 4);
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
