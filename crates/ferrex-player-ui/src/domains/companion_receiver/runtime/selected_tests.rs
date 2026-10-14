use super::super::enrollment::tests::{Reply, api, serve};
use super::*;
use ferrex_player_api::adapters::api_client_adapter::ApiClientAdapter;
use serde_json::json;
async fn output(task: Task<Message>) -> Message {
    use futures::StreamExt;
    let mut stream =
        iced_runtime::task::into_stream(task).expect("capability task");
    match stream.next().await.unwrap() {
        iced_runtime::Action::Output(message) => message,
        _ => panic!("capability capture cannot dispatch native effects"),
    }
}
#[tokio::test]
async fn selected_idle_capability_gate_and_revoked_return_never_allocate_or_seed_native_generation()
 {
    for revoked in [false, true] {
        let (url, server) = serve(1, move |request| {
            assert_eq!(request.method, "GET");
            assert_eq!(
                request.path,
                "/api/v1/companion/connected/capabilities"
            );
            Reply {
                status: 200,
                truncate: false,
                data: json!({"version":1,"contexts":["ordinary"],"actions":["play_selected"],"target_state":revoked,"command_lifecycle":revoked,"queue":false,"transfer":false,"max_queue_entries":16,"max_event_page":32,"command_seconds":30,"execution_seconds":15}),
            }
        });
        let receiver = super::super::driver::tests::receiver(url.clone()).await;
        let temporary = tempfile::tempdir().unwrap();
        let mut runtime =
            Runtime::open(receiver, temporary.path().join("receiver"))
                .await
                .unwrap();
        runtime.set_source_api(Arc::new(ApiClientAdapter::new(Arc::new(
            api(url).await,
        ))));
        let mut player = PlayerDomainState::default();
        let generation = player.playback_generation;
        let message = output(runtime.tick(&mut player, None, None)).await;
        assert_eq!(
            runtime.endpoint_drain_classification(),
            DrainClassification::Pending
        );
        if revoked {
            runtime.revoke(&mut player);
        }
        drop(runtime.update(message, &mut player, None));
        if !revoked {
            drop(runtime.tick(&mut player, None, None));
            assert_eq!(runtime.idle_capabilities, Some(false));
        } else {
            assert_eq!(runtime.status(), RuntimeStatus::Revoked);
            assert_eq!(
                runtime.endpoint_drain_classification(),
                DrainClassification::NoExecutorJoined
            );
            assert!(runtime.idle_capabilities.is_none());
        }
        assert!(player.video_opt.is_none());
        assert_eq!(player.playback_generation, generation);
        assert!(runtime.idle_allocation.is_none());
        assert!(runtime.take_started_ordinary().is_none());
        assert!(
            runtime
                .driver
                .as_ref()
                .unwrap()
                .snapshot()
                .executor
                .is_none()
        );
        server.join().unwrap();
        runtime.driver.take().unwrap().close().await.unwrap();
    }
}
