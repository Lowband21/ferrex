use crate::common::messages::DomainMessage;
use crate::connection::{Message, Stream};
use ferrex_player_api::services::api::ApiService;
use ferrex_player_library::messages::scan_subscription::{
    ScanProgressId, ScanProgressItem, scan_progress_stream,
};
use iced::Subscription;
use std::sync::Arc;
use uuid::Uuid;

/// Creates an Iced subscription to monitor library scan progress via SSE,
/// run `token` of this scan's stream (D6): an end before the scan's is
/// reported to the connection host, which runs it again.
pub fn scan_progress(
    server_url: String,
    api_service: Arc<dyn ApiService>,
    scan_id: Uuid,
    token: u64,
) -> Subscription<DomainMessage> {
    Subscription::run_with(
        ScanProgressId::new(server_url, api_service, scan_id),
        scan_progress_stream,
    )
    .with((scan_id, token))
    .map(|((scan, _), item)| match item {
        ScanProgressItem::Message(message) => DomainMessage::Library(message),
        ScanProgressItem::Ended(end) => {
            DomainMessage::Connection(Message::StreamEnded {
                stream: Stream::ScanProgress(scan),
                end,
            })
        }
    })
}
