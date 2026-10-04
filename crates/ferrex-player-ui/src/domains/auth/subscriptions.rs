//! Reflect rejected or ended manager sessions in the desktop's auth route.
use crate::{common::messages::DomainMessage, state::State};
use ferrex_player_auth::{messages::AuthMessage, state_types::AuthState};
use iced::Subscription;
use std::{
    hash::{Hash, Hasher},
    sync::Arc,
};
use tokio::sync::watch;

#[derive(Clone, Debug)]
struct SessionChanges {
    id: usize,
    receiver: watch::Receiver<AuthState>,
}
impl Hash for SessionChanges {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.id.hash(state);
    }
}

fn session_subscription(state: &State) -> Subscription<DomainMessage> {
    if !state.is_authenticated {
        return Subscription::none();
    }
    let service = &state.domains.auth.state.auth_service;
    let Some(receiver) = service.session_changes() else {
        return Subscription::none();
    };
    let data = SessionChanges {
        id: Arc::as_ptr(service) as *const () as usize,
        receiver,
    };
    Subscription::run_with(data, |data| {
        futures::stream::unfold(
            (data.receiver.clone(), true),
            |(mut receiver, mut first)| async move {
                loop {
                    if !first && receiver.changed().await.is_err() {
                        return None;
                    }
                    first = false;
                    let authenticated =
                        receiver.borrow_and_update().is_authenticated();
                    if !authenticated {
                        return Some((
                            DomainMessage::Auth(AuthMessage::SessionEnded),
                            (receiver, false),
                        ));
                    }
                }
            },
        )
    })
}

#[derive(Clone)]
struct ContentAuthority {
    account_id: uuid::Uuid,
    server_url: String,
    api: Arc<dyn ferrex_player_api::services::api::ApiService>,
}
impl Hash for ContentAuthority {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.account_id.hash(state);
        self.server_url.hash(state);
    }
}

pub fn subscription(state: &State) -> Subscription<DomainMessage> {
    use crate::common::messages::CrossDomainEvent;
    if !state.is_authenticated {
        return Subscription::none();
    }
    let session = session_subscription(state);
    let ferrex_player_auth::types::AuthenticationFlow::Authenticated {
        user,
        ..
    } = &state.domains.auth.state.auth_flow
    else {
        return session;
    };
    let data = ContentAuthority {
        account_id: user.id,
        server_url: state.server_url.clone(),
        api: state.api_service.clone(),
    };
    let verification = Subscription::run_with(data, |data| {
        futures::stream::unfold(
            (data.clone(), true),
            |(data, first)| async move {
                if !first {
                    tokio::time::sleep(std::time::Duration::from_secs(30))
                        .await;
                }
                let result = tokio::time::timeout(
                    std::time::Duration::from_secs(5),
                    data.api.fetch_content_access_snapshot(),
                )
                .await;
                let (snapshot, unreachable) = match result {
                Ok(Ok(snapshot)) => (Some(snapshot), false),
                Ok(Err(ferrex_player_foundation::repository::RepositoryError::StorageError(_))) | Err(_) => (None, true),
                Ok(Err(_)) => (None, false),
            };
                Some((
                    DomainMessage::Event(
                        CrossDomainEvent::ContentAccessChecked {
                            account_id: data.account_id,
                            server_url: data.server_url.clone(),
                            snapshot,
                            unreachable,
                        },
                    ),
                    (data, false),
                ))
            },
        )
    });
    let expiry =
        iced::time::every(std::time::Duration::from_secs(1)).map(|_| {
            DomainMessage::Event(CrossDomainEvent::ContentAccessExpiryCheck)
        });
    Subscription::batch([session, verification, expiry])
}
