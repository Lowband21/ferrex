use super::*;
#[tokio::test]
async fn endpoint_drain_pending_driver_cold_dispatch_and_no_executor_stay_distinct()
 {
    let receiver =
        super::super::driver::tests::receiver("http://fixture.invalid".into())
            .await;
    let temporary = tempfile::tempdir().unwrap();
    let mut runtime =
        Runtime::open(receiver, temporary.path().join("receiver"))
            .await
            .unwrap();
    let mut player = PlayerDomainState::default();
    let driver = runtime.driver.take().unwrap();
    runtime.revoke(&mut player);
    assert_eq!(
        runtime.endpoint_drain_classification(),
        DrainClassification::Pending
    );
    let message = Message::Completed(Completion {
        run: runtime.identity().run_id,
        value: Arc::new(Mutex::new(Some((
            driver,
            IoOutcome::Poll(Ok(vec![])),
        )))),
    });
    drop(runtime.update(message, &mut player, None));
    assert_eq!(
        runtime.endpoint_drain_classification(),
        DrainClassification::NoExecutorJoined
    );
    assert!(runtime.take_retired_executor().is_none());
    runtime.driver.take().unwrap().close().await.unwrap();
    let receiver =
        super::super::driver::tests::receiver("http://fixture.invalid".into())
            .await;
    let mut cold = Runtime::open(receiver, temporary.path().join("cold"))
        .await
        .unwrap();
    super::super::driver::tests::historical_permit(
        cold.driver.as_mut().unwrap(),
    )
    .await;
    cold.revoke(&mut player);
    assert_eq!(
        cold.endpoint_drain_classification(),
        DrainClassification::Refused,
        "cold historical executor/dispatch is not joined native authority"
    );
    cold.driver.take().unwrap().close().await.unwrap();
}
