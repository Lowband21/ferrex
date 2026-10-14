//! Thin retained shell seam. The root supplies its actual ApiClient, explicit
//! storage path, acknowledged context and existing reporter request.
use super::runtime::DrainClassification;
use super::{
    driver::{DriverError, RetiredExecutor},
    runtime::{self, Runtime, RuntimeStatus},
};
use ferrex_core::api::types::companion::connected::{
    IdentifiedObservation, PlaybackContext,
};
use ferrex_player_api::ApiClient;
use ferrex_player_playback::PlayerDomainState;
use iced::Task;
use std::{
    path::PathBuf,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
use uuid::Uuid;

#[derive(Debug)]
pub struct Coordinator {
    api: ApiClient,
    source_api: Arc<dyn ferrex_player_api::services::api::ApiService>,
    root: PathBuf,
    bootstrap: Option<Uuid>,
    runtime: Option<Runtime>,
    revoked: bool,
    unavailable: bool,
    renewal_capture: bool,
    renewal_current: Option<ferrex_player_api::companion::CompanionSession>,
    next_renewal: Instant,
}
#[derive(Debug, Clone)]
pub enum Message {
    CurrentForReenrollment(CurrentPublication),
    RetryReenrollment,
    RetryBootstrap,
    Runtime(runtime::Message),
    Bootstrapped(BootstrapCompletion),
}
#[derive(Debug, Clone)]
pub struct CurrentPublication {
    value: Arc<
        Mutex<
            Option<
                Result<
                    ferrex_player_api::companion::CompanionSession,
                    ferrex_player_api::companion::CompanionError,
                >,
            >,
        >,
    >,
}
#[derive(Debug, Clone)]
pub struct BootstrapCompletion {
    ticket: Uuid,
    value: Arc<Mutex<Option<Result<Runtime, DriverError>>>>,
}
impl Coordinator {
    /// Ordinary State/service construction uses the platform's real data root.
    /// Missing storage is unavailable; no cwd/temp fallback or preference gate.
    pub fn from_standard_storage(api: ApiClient) -> Option<Self> {
        dirs::data_local_dir().map(|root| {
            Self::new(api, root.join("ferrex/companion-receiver/v1"))
        })
    }
    /// The root constructs one coordinator with its actual API and storage.
    /// Presentation changes retain it; tests may supply an isolated directory.
    pub fn new(api: ApiClient, root: PathBuf) -> Self {
        let source_api=Arc::new(ferrex_player_api::adapters::api_client_adapter::ApiClientAdapter::new(Arc::new(api.clone())));
        Self {
            api,
            source_api,
            root,
            bootstrap: None,
            runtime: None,
            revoked: false,
            unavailable: false,
            renewal_capture: false,
            renewal_current: None,
            next_renewal: Instant::now(),
        }
    }
    pub fn status(&self) -> RuntimeStatus {
        if self.revoked {
            RuntimeStatus::Revoked
        } else if self.unavailable {
            RuntimeStatus::Unavailable
        } else {
            self.runtime
                .as_ref()
                .map_or(RuntimeStatus::Unavailable, Runtime::status)
        }
    }
    pub fn endpoint_drain_classification(&self) -> DrainClassification {
        if !self.revoked || self.bootstrap.is_some() {
            return DrainClassification::Pending;
        }
        self.runtime.as_ref().map_or(
            DrainClassification::NoExecutorJoined,
            Runtime::endpoint_drain_classification,
        )
    }
    /// Exact callable seam for the existing endpoint owner. Status inspection
    /// neither consumes the original proof nor creates another receiver.
    pub fn endpoint_drain_status(&self) -> crate::endpoint::DrainStatus {
        use crate::endpoint::DrainStatus;
        match self.endpoint_drain_classification() {
            DrainClassification::Pending => DrainStatus::Pending,
            DrainClassification::ExecutorDrained => {
                DrainStatus::ExecutorDrained
            }
            DrainClassification::NoExecutorJoined => {
                DrainStatus::NoExecutorJoined
            }
            DrainClassification::Refused => DrainStatus::Refused,
        }
    }
    pub fn revoke(&mut self, player: &mut PlayerDomainState) {
        self.revoked = true;
        self.api.invalidate_companion_sessions();
        if let Some(runtime) = self.runtime.as_mut() {
            runtime.revoke(player);
        } else {
            player.invalidate_companion_execution();
        }
    }
    pub fn local_intent(&mut self, player: &mut PlayerDomainState) {
        if let Some(runtime) = self.runtime.as_mut() {
            runtime.local_intent(player);
        } else {
            player.invalidate_companion_execution();
        }
    }
    pub fn take_retired_executor(&mut self) -> Option<RetiredExecutor> {
        self.runtime
            .as_mut()
            .and_then(Runtime::take_retired_executor)
    }
    pub fn offer_eof(
        &mut self,
        input: runtime::EofInput,
        player: &PlayerDomainState,
    ) -> Result<(), runtime::EofInput> {
        match self.runtime.as_mut() {
            Some(runtime) => runtime.offer_eof(input, player),
            None => Err(input),
        }
    }
    pub fn source_observation_needed(
        &self,
    ) -> Option<&super::driver::PausedSource> {
        self.runtime
            .as_ref()
            .and_then(Runtime::source_observation_needed)
    }
    pub fn transfer_source_observation_needed(
        &self,
    ) -> Option<&super::driver::PausedTransferSource> {
        self.runtime
            .as_ref()
            .and_then(Runtime::transfer_source_observation_needed)
    }
    pub fn offer_transfer_checkpoint(
        &mut self,
        input: runtime::SourceObservationInput,
        player: &mut PlayerDomainState,
    ) -> Result<(), runtime::SourceObservationInput> {
        match self.runtime.as_mut() {
            Some(runtime) => runtime.offer_transfer_checkpoint(input, player),
            None => Err(input),
        }
    }
    pub fn take_accepted_transfer_source(
        &mut self,
    ) -> Option<runtime::AcceptedTransferSource> {
        self.runtime
            .as_mut()
            .and_then(Runtime::take_accepted_transfer_source)
    }
    pub fn take_transfer_source_idle(
        &mut self,
    ) -> Option<runtime::TransferSourceIdle> {
        self.runtime
            .as_mut()
            .and_then(Runtime::take_transfer_source_idle)
    }
    pub fn transfer_receipt(
        &self,
    ) -> Option<&ferrex_core::api::types::companion::connected::TransferReceipt>
    {
        self.runtime.as_ref().and_then(Runtime::transfer_receipt)
    }
    pub fn acknowledge_transfer_checkpoint(
        &mut self,
        operation: Uuid,
        receipt: super::journal::NormalObservationReceipt,
    ) -> Result<Task<Message>, super::journal::NormalObservationReceipt> {
        match self.runtime.as_mut() {
            Some(runtime) => runtime
                .acknowledge_transfer_checkpoint(operation, receipt)
                .map(|work| work.map(Message::Runtime)),
            None => Err(receipt),
        }
    }
    pub fn normal_boundary_reporters_installed(
        &mut self,
        player: &mut PlayerDomainState,
    ) {
        if let Some(runtime) = self.runtime.as_mut() {
            runtime.normal_boundary_reporters_installed(player);
        }
    }
    pub fn take_accepted_source(&mut self) -> Option<runtime::AcceptedSource> {
        self.runtime
            .as_mut()
            .and_then(Runtime::take_accepted_source)
    }
    pub fn acknowledge_source_observation(
        &mut self,
        operation: Uuid,
        receipt: super::journal::NormalEofReceipt,
    ) -> Result<Task<Message>, super::journal::NormalEofReceipt> {
        match self.runtime.as_mut() {
            Some(runtime) => runtime
                .acknowledge_source_observation(operation, receipt)
                .map(|work| work.map(Message::Runtime)),
            None => Err(receipt),
        }
    }
    pub fn offer_source_observation(
        &mut self,
        input: runtime::SourceObservationInput,
        player: &mut PlayerDomainState,
    ) -> Result<(), runtime::SourceObservationInput> {
        match self.runtime.as_mut() {
            Some(runtime) => runtime.offer_source_observation(input, player),
            None => Err(input),
        }
    }
    pub fn take_normal_eof_delegate(
        &mut self,
    ) -> Option<super::driver::NormalEofDelegation> {
        self.runtime
            .as_mut()
            .and_then(Runtime::take_normal_eof_delegate)
    }
    pub fn take_normal_eof_continuation(
        &mut self,
        player: &PlayerDomainState,
    ) -> Option<super::driver::NormalEofContinuation> {
        self.runtime
            .as_mut()
            .and_then(|runtime| runtime.take_normal_eof_continuation(player))
    }
    pub fn acknowledge_normal_eof(
        &mut self,
        delegate: super::driver::NormalEofDelegation,
        receipt: super::journal::NormalEofReceipt,
    ) -> Result<
        Task<Message>,
        (
            super::driver::NormalEofDelegation,
            super::journal::NormalEofReceipt,
        ),
    > {
        match self.runtime.as_mut() {
            Some(runtime) => runtime
                .acknowledge_normal_eof(delegate, receipt)
                .map(|task| task.map(Message::Runtime)),
            None => Err((delegate, receipt)),
        }
    }
    pub fn take_accepted_eof(&mut self) -> Option<runtime::AcceptedEof> {
        self.runtime.as_mut().and_then(Runtime::take_accepted_eof)
    }
    pub fn acknowledge_accepted_eof(
        &mut self,
        operation: Uuid,
        receipt: super::journal::NormalObservationReceipt,
    ) -> Result<Task<Message>, super::journal::NormalObservationReceipt> {
        match self.runtime.as_mut() {
            Some(runtime) => runtime
                .acknowledge_accepted_eof(operation, receipt)
                .map(|work| work.map(Message::Runtime)),
            None => Err(receipt),
        }
    }
    pub fn queue_boundary_receipt(
        &self,
    ) -> Option<
        &ferrex_core::api::types::companion::connected::QueueBoundaryReceipt,
    > {
        self.runtime
            .as_ref()
            .and_then(Runtime::queue_boundary_receipt)
    }
    pub fn take_started_channel(
        &mut self,
    ) -> Option<super::runtime::StartedChannel> {
        self.runtime
            .as_mut()
            .and_then(Runtime::take_started_channel)
    }
    pub fn channel_start_facts(
        &self,
    ) -> Option<&ferrex_core::api::types::companion::connected::ChannelStartReply>
    {
        self.runtime.as_ref().and_then(Runtime::channel_start_facts)
    }
    pub fn take_started_ordinary(
        &mut self,
    ) -> Option<runtime::StartedOrdinary> {
        self.runtime
            .as_mut()
            .and_then(Runtime::take_started_ordinary)
    }
    pub fn retire_commands(
        &mut self,
        current: ferrex_player_api::companion::CompanionSession,
    ) -> Task<Message> {
        self.runtime.as_mut().map_or_else(Task::none, |runtime| {
            runtime.retire_commands(current).map(Message::Runtime)
        })
    }
    pub fn re_enroll(
        &mut self,
        current: ferrex_player_api::companion::CompanionSession,
        player: &mut PlayerDomainState,
    ) -> Task<Message> {
        if self.revoked {
            return Task::none();
        }
        self.runtime.as_mut().map_or_else(Task::none, |runtime| {
            runtime.re_enroll(current, player).map(Message::Runtime)
        })
    }
    pub fn tick(
        &mut self,
        authenticated: bool,
        player: &mut PlayerDomainState,
        context: Option<PlaybackContext>,
        progress: Option<IdentifiedObservation>,
    ) -> Task<Message> {
        if !authenticated
            && !self.revoked
            && (self.runtime.is_some() || self.bootstrap.is_some())
        {
            self.revoke(player);
        }
        if let Some(runtime) = self.runtime.as_mut() {
            runtime.set_source_api(self.source_api.clone());
            let work = runtime
                .tick(player, context, progress)
                .map(Message::Runtime);
            if !self.revoked
                && runtime.reenrollment_ready(player)
                && Instant::now() >= self.next_renewal
            {
                self.next_renewal = Instant::now() + Duration::from_secs(1);
                if let Some(current) = self.renewal_current.as_ref() {
                    if current.check_current().is_err() {
                        self.renewal_current = None;
                    } else if current.identity().auth_session_id
                        != runtime.identity().credentials.auth_session_id
                    {
                        if matches!(runtime.reenrollment_error(),Some(DriverError::Transport(error)) if error.delivery==ferrex_player_api::companion::Delivery::Rejected)
                            || matches!(
                                runtime.reenrollment_error(),
                                Some(
                                    DriverError::Fenced
                                        | DriverError::Journal(_)
                                )
                            )
                        {
                            return work;
                        }
                        let renewal = if runtime.needs_factual_retirement() {
                            runtime.retire_commands(current.clone())
                        } else {
                            runtime.re_enroll(current.clone(), player)
                        };
                        return Task::batch([
                            work,
                            renewal.map(Message::Runtime),
                        ]);
                    }
                }
                if !self.renewal_capture {
                    self.renewal_capture = true;
                    let api = self.api.clone();
                    return Task::batch([
                        work,
                        Task::perform(
                            async move { api.companion_session().await },
                            |value| {
                                Message::CurrentForReenrollment(
                                    CurrentPublication {
                                        value: Arc::new(Mutex::new(Some(
                                            value,
                                        ))),
                                    },
                                )
                            },
                        ),
                    ]);
                }
            }
            return work;
        }
        if !authenticated
            || self.revoked
            || self.unavailable
            || self.bootstrap.is_some()
        {
            return Task::none();
        }
        let ticket = Uuid::new_v4();
        self.bootstrap = Some(ticket);
        let api = self.api.clone();
        let root = self.root.clone();
        Task::perform(
            async move {
                match api.companion_session().await {
                    Ok(session) => Runtime::enroll(session, root).await,
                    Err(error) => Err(DriverError::Transport(error)),
                }
            },
            move |value| {
                Message::Bootstrapped(BootstrapCompletion {
                    ticket,
                    value: Arc::new(Mutex::new(Some(value))),
                })
            },
        )
    }
    pub fn update(
        &mut self,
        message: Message,
        player: &mut PlayerDomainState,
        context: Option<PlaybackContext>,
    ) -> Task<Message> {
        match message {
            Message::CurrentForReenrollment(publication) => {
                if let Some(result) = publication
                    .value
                    .lock()
                    .ok()
                    .and_then(|mut value| value.take())
                {
                    self.renewal_capture = false;
                    if !self.revoked {
                        self.renewal_current = result.ok();
                    }
                }
                Task::none()
            }
            Message::RetryReenrollment => {
                if !self.revoked {
                    self.renewal_current = None;
                    self.next_renewal = Instant::now();
                    if let Some(runtime) = self.runtime.as_mut() {
                        runtime.retry_reenrollment();
                    }
                }
                Task::none()
            }
            Message::RetryBootstrap => {
                if !self.revoked
                    && self.runtime.is_none()
                    && self.bootstrap.is_none()
                {
                    self.unavailable = false;
                }
                Task::none()
            }
            Message::Runtime(message) => {
                self.runtime.as_mut().map_or_else(Task::none, |runtime| {
                    (if self.revoked {
                        runtime.update_retired(message, player)
                    } else {
                        runtime.update(message, player, context)
                    })
                    .map(Message::Runtime)
                })
            }
            Message::Bootstrapped(completion) => {
                // Extract once even when the root rejects an obsolete ticket;
                // dropping an uninstalled bootstrap has never dispatched native work.
                let Some(result) = completion
                    .value
                    .lock()
                    .ok()
                    .and_then(|mut value| value.take())
                else {
                    return Task::none();
                };
                if self.bootstrap != Some(completion.ticket) {
                    return Task::none();
                }
                self.bootstrap = None;
                if self.revoked {
                    return Task::none();
                }
                match result {
                    Ok(runtime)
                        if runtime.scope_is_current()
                            && self.runtime.is_none() =>
                    {
                        self.runtime = Some(runtime)
                    }
                    _ => self.unavailable = true,
                }
                Task::none()
            }
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn receiver_enrollment_shell_obsolete_and_cloned_bootstrap_cannot_install_another_driver()
     {
        for revoke in [false, true] {
            let receiver = super::super::driver::tests::receiver(
                "http://fixture.invalid".into(),
            )
            .await;
            let temporary = tempfile::tempdir().unwrap();
            let runtime =
                Runtime::open(receiver, temporary.path().join("receiver"))
                    .await
                    .unwrap();
            let mut shell = Coordinator::new(
                ApiClient::new("http://fixture.invalid".into()),
                temporary.path().join("receiver"),
            );
            let mut player = PlayerDomainState::default();
            drop(shell.tick(false, &mut player, None, None));
            assert!(
                !shell.revoked,
                "an unbound configured shell can wait for its first sign-in"
            );
            let ticket = Uuid::new_v4();
            shell.bootstrap = Some(ticket);
            let completion = BootstrapCompletion {
                ticket,
                value: Arc::new(Mutex::new(Some(Ok(runtime)))),
            };
            if revoke {
                shell.revoke(&mut player);
                assert_eq!(
                    shell.endpoint_drain_status(),
                    crate::endpoint::DrainStatus::Pending,
                    "the original bootstrap task has not returned"
                );
            }
            drop(shell.update(
                Message::Bootstrapped(completion.clone()),
                &mut player,
                None,
            ));
            assert_eq!(shell.runtime.is_some(), !revoke);
            if revoke {
                assert_eq!(
                    shell.endpoint_drain_status(),
                    crate::endpoint::DrainStatus::NoExecutorJoined,
                    "an uninstalled bootstrap never owns native execution"
                );
            }
            let held = shell.runtime.take();
            drop(shell.update(
                Message::Bootstrapped(completion),
                &mut player,
                None,
            ));
            assert!(
                shell.runtime.is_none(),
                "a cloned root message cannot restore the consumed runtime/driver"
            );
            drop(held);
            drop(shell.update(Message::RetryBootstrap, &mut player, None));
            assert_eq!(
                shell.revoked, revoke,
                "Retry cannot rearm an explicit logout tombstone"
            );
        }
    }
    #[tokio::test]
    async fn c1_shell_refresh_uses_existing_runtime_and_explicit_retry_after_rejection()
     {
        use super::super::enrollment::tests::{
            Reply, api, presence, read, serve,
        };
        use futures::StreamExt;
        use serde_json::json;
        async fn output(task: Task<Message>) -> Message {
            let mut stream =
                iced_runtime::task::into_stream(task).expect("C1 task");
            match stream.next().await.unwrap() {
                iced_runtime::Action::Output(message) => message,
                _ => panic!("C1 never requests a native action"),
            }
        }
        let posts = Arc::new(Mutex::new(Vec::new()));
        let seen = posts.clone();
        let mut initial = true;
        let mut installed = false;
        let (url, server) = serve(13, move |request| {
            let mut receiver = presence();
            if installed {
                receiver["incarnation"] = json!(Uuid::from_u128(6));
            }
            if !initial && !installed {
                receiver["state"] = json!("revoked");
            }
            let mut status = 200;
            let data = if request.method == "POST" {
                assert_eq!(request.path, "/api/v1/companion/receivers");
                let body: ferrex_core::api::types::companion::RegisterReceiver =
                    serde_json::from_slice(&request.body).unwrap();
                assert_eq!(body.expected_incarnation, Some(Uuid::from_u128(5)));
                let mut seen = seen.lock().unwrap();
                seen.push(body.request_id);
                if seen.len() == 1 {
                    status = 409;
                    receiver
                } else {
                    installed = true;
                    receiver["incarnation"] = json!(Uuid::from_u128(6));
                    receiver["state"] = json!("fresh");
                    receiver
                }
            } else if request.path.ends_with("/enrollment") {
                initial = false;
                json!({"version":1,"receiver":receiver,"control_epoch":4,"local_sequence":7,"snapshot_sequence":21,"server_time":chrono::Utc::now()})
            } else if request.path == "/api/v1/companion/receivers/current" {
                receiver
            } else {
                read(&request.path, false)
            };
            Reply {
                data,
                status,
                truncate: false,
            }
        });
        let api = api(url).await;
        let temporary = tempfile::tempdir().unwrap();
        let root = temporary.path().join("receiver");
        let runtime = Runtime::enroll(
            api.companion_session().await.unwrap(),
            root.clone(),
        )
        .await
        .unwrap();
        let old = runtime.identity().clone();
        let mut shell = Coordinator::new(api.clone(), root);
        shell.runtime = Some(runtime);
        let mut player = PlayerDomainState::default();
        let generation = player.playback_generation;
        let mut token = api.get_token().await.unwrap();
        token.session_id = Some(Uuid::from_u128(30));
        api.set_refreshed_token(token).await;
        let publication =
            output(shell.tick(true, &mut player, None, None)).await;
        drop(shell.update(publication, &mut player, None));
        shell.next_renewal = Instant::now();
        let rejected = output(shell.tick(true, &mut player, None, None)).await;
        drop(shell.update(rejected, &mut player, None));
        assert!(
            matches!(shell.runtime.as_ref().unwrap().reenrollment_error(),Some(DriverError::Transport(error)) if error.delivery==ferrex_player_api::companion::Delivery::Rejected)
        );
        shell.next_renewal = Instant::now();
        assert!(
            iced_runtime::task::into_stream(shell.tick(
                true,
                &mut player,
                None,
                None
            ))
            .is_none(),
            "a definite refusal cannot spin new C1 nonces"
        );
        drop(shell.update(Message::RetryReenrollment, &mut player, None));
        let publication =
            output(shell.tick(true, &mut player, None, None)).await;
        drop(shell.update(publication, &mut player, None));
        shell.next_renewal = Instant::now();
        let ready = output(shell.tick(true, &mut player, None, None)).await;
        drop(shell.update(ready, &mut player, None));
        assert_eq!(shell.status(), RuntimeStatus::Ready);
        assert_eq!(
            shell.runtime.as_ref().unwrap().identity().incarnation,
            Uuid::from_u128(6)
        );
        assert_ne!(
            shell.runtime.as_ref().unwrap().identity().run_id,
            old.run_id
        );
        assert_eq!(player.playback_generation, generation);
        assert!(player.video_opt.is_none());
        server.join().unwrap();
        let seen = posts.lock().unwrap();
        assert_eq!(seen.len(), 2);
        assert_ne!(seen[0], seen[1]);
        shell.revoke(&mut player);
        drop(shell.update(Message::RetryReenrollment, &mut player, None));
        assert!(
            shell.revoked,
            "explicit retry never clears endpoint/logout revocation"
        );
    }
}
