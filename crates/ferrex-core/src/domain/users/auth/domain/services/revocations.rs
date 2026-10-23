//! In-process committed auth notifications; no credential or remote state.
use std::sync::{Arc, Mutex};
use uuid::Uuid;
#[derive(Clone, Copy, Debug)]
pub struct AuthDeviceRevocation {
    pub account: Uuid,
    pub client: Uuid,
}
type Observer = Arc<dyn Fn(AuthDeviceRevocation) + Send + Sync>;
#[derive(Clone, Default)]
pub struct AuthRevocations(Arc<Mutex<Option<Observer>>>);
impl AuthRevocations {
    pub fn observe(&self, observer: Observer) {
        // One application-owned observer, replaced atomically with its owner.
        *self.0.lock().unwrap() = Some(observer);
    }
    pub(crate) fn publish(
        &self,
        events: impl IntoIterator<Item = AuthDeviceRevocation>,
    ) {
        let observer = self.0.lock().unwrap().clone();
        for event in events {
            if let Some(observer) = &observer {
                observer(event);
            }
        }
    }
}
