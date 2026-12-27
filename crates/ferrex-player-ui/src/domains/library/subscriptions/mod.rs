//! Iced subscriptions for the library event streams.

mod media_events_subscription;
mod scan_subscription;

use crate::common::messages::DomainMessage;
use crate::state::State;
use ferrex_player_library::messages::subscriptions::{
    LibraryStreamPlan, LibrarySubscriptionInputs, stream_plan,
};
use iced::Subscription;
use std::collections::HashSet;
use std::sync::Arc;

/// Creates all library-related subscriptions.
///
/// The library data crate plans dependency-light stream descriptors and this UI
/// adapter turns those descriptors into concrete Iced subscriptions.
pub fn subscription(state: &State) -> Subscription<DomainMessage> {
    if state.server_url.is_empty() {
        return Subscription::none();
    }

    let scan_ids: HashSet<_> = state
        .domains
        .library
        .state
        .active_scans
        .keys()
        .copied()
        .collect();

    let plans = stream_plan(LibrarySubscriptionInputs {
        load_state: state.domains.library.state.load_state.clone(),
        server_url: state.api_service.base_url().to_owned(),
        active_scan_ids: scan_ids,
        api_service: Arc::clone(&state.api_service),
    });

    Subscription::batch(plans.into_iter().map(|plan| {
        match plan {
            // Runs while network actions are allowed, until it ends (D6).
            LibraryStreamPlan::MediaEvents {
                server_url,
                api_service,
            } => state
                .connection
                .stream(crate::connection::Stream::MediaEvents)
                .map_or_else(Subscription::none, |token| {
                    media_events_subscription::media_events(
                        server_url,
                        api_service,
                        token,
                    )
                }),
            // Runs while network actions are allowed, until it ends (D6).
            LibraryStreamPlan::ScanProgress {
                server_url,
                api_service,
                scan_id,
            } => state
                .connection
                .stream(crate::connection::Stream::ScanProgress(scan_id))
                .map_or_else(Subscription::none, |token| {
                    scan_subscription::scan_progress(
                        server_url,
                        api_service,
                        scan_id,
                        token,
                    )
                }),
        }
    }))
}
