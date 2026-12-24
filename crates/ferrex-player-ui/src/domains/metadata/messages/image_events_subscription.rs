use crate::common::messages::DomainMessage;
use crate::domains::metadata::messages::MetadataMessage;
use crate::infra::services::api::ApiService;
use base64::{
    Engine as _, engine::general_purpose::STANDARD as BASE64_STANDARD,
};
use ferrex_core::{
    api::routes::v1,
    player_prelude::ImageRequest,
    types::{ImageReadyEvent, events::ImageSseEventType},
};
use ferrex_player_library::messages::media_events_subscription::sse_run;
use futures::StreamExt;
use futures::stream::BoxStream;
use iced::Subscription;
use rkyv::{from_bytes, rancor::Error as RkyvError};
use std::hash::{Hash, Hasher};
use std::str::FromStr;
use std::sync::Arc;

#[derive(Debug, Clone)]
struct ImageEventsId {
    server_url: String,
    api: Arc<dyn ApiService>,
    scope: crate::domains::library::startup::SessionScope,
    fence: ferrex_player_api::admin::AdminSession,
    /// The host's run of this stream (D6): a new token runs it again.
    token: u64,
}

impl PartialEq for ImageEventsId {
    fn eq(&self, other: &Self) -> bool {
        self.scope == other.scope
            && self.server_url == other.server_url
            && Arc::ptr_eq(&self.api, &other.api)
            && self.token == other.token
    }
}

impl Eq for ImageEventsId {}

impl Hash for ImageEventsId {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.scope.hash(state);
        self.server_url.hash(state);
        Arc::as_ptr(&self.api).hash(state);
        self.token.hash(state);
    }
}

/// Subscribe to image readiness notifications (SSE). It never retries on its
/// own timer: it ends on its first failure and reports it to the connection
/// host, which runs it again (D6).
pub fn image_events(
    server_url: String,
    api_service: Arc<dyn ApiService>,
    scope: crate::domains::library::startup::SessionScope,
    fence: ferrex_player_api::admin::AdminSession,
    token: u64,
) -> Subscription<DomainMessage> {
    Subscription::run_with(
        ImageEventsId {
            server_url: server_url.clone(),
            api: Arc::clone(&api_service),
            scope,
            fence,
            token,
        },
        build_image_events_stream,
    )
}

fn build_image_events_stream(
    id: &ImageEventsId,
) -> BoxStream<'static, DomainMessage> {
    let url = format!("{}{}", id.server_url, v1::images::EVENTS);
    log::info!(
        "Creating image events SSE connection to: {}",
        ferrex_player_api::api_client::diagnostic_endpoint(&url)
    );
    let fence = id.fence.clone();
    let current = move || fence.is_current();
    Box::pin(sse_run(url, Arc::clone(&id.api), current).filter_map(
        |item| async move {
            match item {
                Ok(msg) => ImageEvents::handle_sse_message(msg)
                    .map(DomainMessage::Metadata),
                // The session it ran for ended: nothing to report.
                Err(end) => end.map(|end| {
                    DomainMessage::Connection(
                        crate::connection::Message::StreamEnded {
                            stream: crate::connection::Stream::ImageEvents,
                            end,
                        },
                    )
                }),
            }
        },
    ))
}

/// Decodes image readiness events.
struct ImageEvents;

impl ImageEvents {
    fn handle_sse_message(
        msg: eventsource_stream::Event,
    ) -> Option<MetadataMessage> {
        if matches!(msg.data.as_str(), "keepalive" | "keep-alive")
            || msg.data.is_empty()
        {
            return None;
        }

        let declared_event =
            ImageSseEventType::from_str(msg.event.as_str()).ok()?;
        if declared_event != ImageSseEventType::Ready {
            return None;
        }

        let event = decode_image_ready_event(&msg.data).ok()?;
        let request = ImageRequest::new(event.iid, event.imz);
        // Readiness only wakes a queue. Every disk or blob read needs a fresh manifest.
        Some(MetadataMessage::ImageBlobReady(request))
    }
}

fn decode_image_ready_event(payload: &str) -> Result<ImageReadyEvent, String> {
    let decoded = BASE64_STANDARD
        .decode(payload.trim())
        .map_err(|e| format!("base64 decode: {e}"))?;
    from_bytes::<ImageReadyEvent, RkyvError>(&decoded)
        .map_err(|e| format!("rkyv decode: {e}"))
}
