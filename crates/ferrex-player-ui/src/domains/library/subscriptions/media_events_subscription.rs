use crate::common::messages::DomainMessage;
use crate::connection::{Message, Stream};
use ferrex_player_api::services::api::ApiService;
use ferrex_player_library::messages::media_events_subscription::{
    MediaEventsId, MediaEventsItem, media_events_stream,
};
use iced::Subscription;
use std::sync::Arc;

/// Creates an Iced subscription to server-sent events for library media
/// changes, run `token` of it (D6): its end is reported to the connection
/// host, which runs it again.
pub fn media_events(
    server_url: String,
    api_service: Arc<dyn ApiService>,
    token: u64,
) -> Subscription<DomainMessage> {
    Subscription::run_with(
        MediaEventsId::new(server_url, api_service),
        media_events_stream,
    )
    .with(token)
    .map(|(_, item)| match item {
        MediaEventsItem::Message(message) => DomainMessage::Library(message),
        MediaEventsItem::Ended(end) => {
            DomainMessage::Connection(Message::StreamEnded {
                stream: Stream::MediaEvents,
                end,
            })
        }
    })
}
