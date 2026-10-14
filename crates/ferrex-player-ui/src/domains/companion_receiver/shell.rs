//! Thin retained shell seam. The root supplies its actual ApiClient, explicit
//! storage path, acknowledged context and existing reporter request.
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
};
use uuid::Uuid;

#[derive(Debug)]
pub struct Coordinator {
    api: ApiClient,
    root: PathBuf,
    bootstrap: Option<Uuid>,
    runtime: Option<Runtime>,
    revoked: bool,
    unavailable: bool,
}
#[derive(Debug, Clone)]
pub enum Message {
    RetryBootstrap,
    Runtime(runtime::Message),
    Bootstrapped(BootstrapCompletion),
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
    /// Explicit configuration is the enablement boundary. Merely rendering a
    /// view or switching standard/ten-foot mode never creates this coordinator.
    pub fn new(api: ApiClient, root: PathBuf) -> Self {
        Self {
            api,
            root,
            bootstrap: None,
            runtime: None,
            revoked: false,
            unavailable: false,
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
    pub fn retire_commands(
        &mut self,
        current: ferrex_player_api::companion::CompanionSession,
    ) -> Task<Message> {
        self.runtime.as_mut().map_or_else(Task::none, |runtime| {
            runtime.retire_commands(current).map(Message::Runtime)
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
            return runtime
                .tick(player, context, progress)
                .map(Message::Runtime);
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
                    runtime
                        .update(message, player, context)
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
            }
            drop(shell.update(
                Message::Bootstrapped(completion.clone()),
                &mut player,
                None,
            ));
            assert_eq!(shell.runtime.is_some(), !revoke);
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
}
