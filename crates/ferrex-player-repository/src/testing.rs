//! Test support. The test servers stamp `verified_at` on the test's wall clock,
//! so only here may a receipt's grant be derived from the wall (D6).

use crate::ContentAccessReceipt;

/// A test receipt: a lease for the rest of the snapshot's interval while the
/// wall clock is inside it, otherwise one that has lapsed.
pub(crate) fn receipt(
    snapshot: &ferrex_core::domain::content_access::ContentAccessSnapshot,
) -> ContentAccessReceipt {
    use ferrex_model::chrono::Utc;
    let now = crate::host_now().mono_us;
    let left = (snapshot.expires_at - Utc::now()).num_microseconds();
    let deadline = match left {
        Some(left) if snapshot.is_current_at(Utc::now()) => now + left as u64,
        _ => now,
    };
    ferrex_presentation::access_lease::AccessReceipt::new(
        snapshot.clone(),
        ferrex_presentation::access_lease::AccessGrant::Lease {
            received_mono_us: now,
            deadline_mono_us: deadline,
        },
    )
}
