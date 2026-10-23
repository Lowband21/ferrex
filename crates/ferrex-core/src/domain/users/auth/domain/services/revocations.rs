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
pub struct AuthRevocations(Arc<Mutex<Vec<Observer>>>);
impl AuthRevocations {
    pub fn observe(&self, observer: Observer) {
        self.0.lock().unwrap().push(observer);
    }
    pub(crate) fn publish(
        &self,
        events: impl IntoIterator<Item = AuthDeviceRevocation>,
    ) {
        let observers = self.0.lock().unwrap().clone();
        for event in events {
            for observer in &observers {
                observer(event);
            }
        }
    }
}
