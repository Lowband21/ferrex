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

pub fn subscription(state: &State) -> Subscription<DomainMessage> {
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
