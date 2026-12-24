//! A single successful feature negotiation for one client and login.
//! This stores server protocol support only. Authority, data and action
//! preconditions have to be checked on every request.

#[derive(Clone)]
pub(crate) struct CapabilityMemo<T>(
    std::sync::Arc<parking_lot::Mutex<Option<CachedCapabilities<T>>>>,
);
struct CachedCapabilities<T> {
    generation: u64,
    capabilities: T,
    fetched_at: std::time::Instant,
}
const CAPABILITIES_TTL: std::time::Duration =
    std::time::Duration::from_secs(5 * 60);
impl<T> Default for CapabilityMemo<T> {
    fn default() -> Self {
        Self(Default::default())
    }
}

impl<T: Clone> CapabilityMemo<T> {
    pub(crate) fn get(&self, generation: u64) -> Option<T> {
        self.0
            .lock()
            .as_ref()
            .filter(|entry| {
                entry.generation == generation
                    && entry.fetched_at.elapsed() < CAPABILITIES_TTL
            })
            .map(|entry| entry.capabilities.clone())
    }
    pub(crate) fn store(&self, generation: u64, capabilities: T) {
        *self.0.lock() = Some(CachedCapabilities {
            generation,
            capabilities,
            fetched_at: std::time::Instant::now(),
        });
    }
    pub(crate) fn invalidate(&self) {
        self.0.lock().take();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn capabilities_memo_expires_after_ttl_and_is_scoped_to_generation() {
        let memo = CapabilityMemo::default();
        assert!(memo.get(1).is_none());
        memo.store(1, 42_u16);
        assert!(memo.get(1).is_some(), "fresh entry for the same login");
        assert!(memo.get(2).is_none(), "another login never reuses it");
        // Backdate the entry past the TTL: it is no longer served.
        memo.0.lock().as_mut().unwrap().fetched_at = std::time::Instant::now()
            .checked_sub(CAPABILITIES_TTL + std::time::Duration::from_secs(1))
            .expect("host uptime exceeds the capabilities TTL");
        assert!(memo.get(1).is_none(), "expired entry is refetched");
        memo.store(1, 42_u16);
        memo.invalidate();
        assert!(memo.get(1).is_none(), "invalidate drops the entry");
    }
}
