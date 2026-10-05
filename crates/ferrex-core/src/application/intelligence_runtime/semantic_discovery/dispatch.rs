//! A conservative model-call bound, separate from metadata request accounting.
use super::*;
use std::sync::atomic::{AtomicUsize, Ordering};

pub(super) struct ModelDispatchBudget {
    pub limit: usize,
    used: AtomicUsize,
}

impl ModelDispatchBudget {
    pub fn new(comparison: bool) -> Self {
        Self {
            limit: if comparison { 2 } else { 3 },
            used: AtomicUsize::new(0),
        }
    }

    // Never refund a reservation, including cancellation or unknown outcomes.
    // PreparedDiscoveryRun is consumed once; persisted request replay/recovery
    // never constructs an executable replacement for the same request ID.
    pub fn reserve(&self) -> Result<usize> {
        self.used
            .fetch_update(Ordering::SeqCst, Ordering::SeqCst, |used| {
                (used < self.limit).then_some(used + 1)
            })
            .map(|previous| previous + 1)
            .map_err(|_| invalid("Discovery model-call limit exhausted"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn concurrent_dispatch_reservations_cannot_exceed_the_total_limit() {
        for comparison in [false, true] {
            let budget = ModelDispatchBudget::new(comparison);
            let mut accepted = std::thread::scope(|scope| {
                let handles: Vec<_> = (0..32)
                    .map(|_| scope.spawn(|| budget.reserve().ok()))
                    .collect();
                handles
                    .into_iter()
                    .filter_map(|h| h.join().unwrap())
                    .collect::<Vec<_>>()
            });
            accepted.sort_unstable();
            assert_eq!(accepted, (1..=budget.limit).collect::<Vec<_>>());
            assert!(budget.reserve().is_err());
        }
    }
}
