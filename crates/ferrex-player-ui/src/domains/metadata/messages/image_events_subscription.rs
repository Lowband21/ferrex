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
use ferrex_player_api::api_client::StreamEnd;
use futures::StreamExt;
use futures::stream::{self, BoxStream};
use iced::Subscription;
use rkyv::{from_bytes, rancor::Error as RkyvError};
use std::hash::{Hash, Hasher};
use std::str::FromStr;
use std::sync::Arc;
use tokio::sync::mpsc;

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
    let server_url = id.server_url.clone();
    let api = Arc::clone(&id.api);
    Box::pin(stream::unfold(
        Some(ImageEventState::new(
            server_url.to_owned(),
            api,
            id.fence.clone(),
        )),
        |state| async move {
            let mut state = state?;
            match state.next_event().await {
                Ok(message) => {
                    Some((DomainMessage::Metadata(message), Some(state)))
                }
                Err(Some(end)) => Some((
                    DomainMessage::Connection(
                        crate::connection::Message::StreamEnded {
                            stream: crate::connection::Stream::ImageEvents,
                            end,
                        },
                    ),
                    None,
                )),
                // The session it ran for ended: nothing to report.
                Err(None) => None,
            }
        },
    ))
}

#[derive(Debug)]
enum ImageSseEvent {
    Open,
    Message(eventsource_stream::Event),
    Ended(StreamEnd),
}

struct ImageEventState {
    server_url: String,
    event_receiver: Option<mpsc::UnboundedReceiver<ImageSseEvent>>,
    task_handle: Option<tokio::task::JoinHandle<()>>,
    fence: ferrex_player_api::admin::AdminSession,
    api_service: Arc<dyn ApiService>,
}

impl ImageEventState {
    fn new(
        server_url: String,
        api_service: Arc<dyn ApiService>,
        fence: ferrex_player_api::admin::AdminSession,
    ) -> Self {
        Self {
            server_url,
            event_receiver: None,
            task_handle: None,
            fence,
            api_service,
        }
    }

    /// The next readiness message, or how the stream ended (none once the
    /// session it ran for is not current).
    async fn next_event(
        &mut self,
    ) -> Result<MetadataMessage, Option<StreamEnd>> {
        if !self.fence.is_current() {
            return Err(None);
        }
        if self.event_receiver.is_none() {
            self.create_event_source();
        }
        loop {
            let Some(receiver) = self.event_receiver.as_mut() else {
                return Err(Some(StreamEnd::Refused));
            };
            match receiver.recv().await {
                Some(ImageSseEvent::Open) => {
                    log::info!("Image events SSE connection opened");
                }
                Some(ImageSseEvent::Message(msg)) => {
                    if !self.fence.is_current() {
                        return Err(None);
                    }
                    if let Some(message) = self.handle_sse_message(msg) {
                        return Ok(message);
                    }
                }
                Some(ImageSseEvent::Ended(end)) => {
                    log::warn!("Image events SSE stream ended: {end:?}");
                    return Err(self.fence.is_current().then_some(end));
                }
                None => return Err(Some(StreamEnd::Unreachable)),
            }
        }
    }

    fn create_event_source(&mut self) {
        let url = format!("{}{}", self.server_url, v1::images::EVENTS);
        log::info!("Creating image events SSE connection to: {}", url);

        let (tx, rx) = mpsc::unbounded_channel();
        self.event_receiver = Some(rx);

        let api = Arc::clone(&self.api_service);
        let fence = self.fence.clone();
        let task_handle = tokio::spawn(async move {
            if !fence.is_current() {
                return;
            }
            let client = reqwest::Client::new();
            let mut request = client.get(&url);
            let bearer = api.get_token().await.map(|t| t.access_token);
            if let Some(token) = &bearer {
                request = request.bearer_auth(token);
            }

            let Ok(mut event_source) =
                reqwest_eventsource::EventSource::new(request)
            else {
                let _ = tx.send(ImageSseEvent::Ended(StreamEnd::Refused));
                return;
            };
            while let Some(event) = event_source.next().await {
                let sse_event = match event {
                    Ok(reqwest_eventsource::Event::Open) => ImageSseEvent::Open,
                    Ok(reqwest_eventsource::Event::Message(msg)) => {
                        ImageSseEvent::Message(msg)
                    }
                    // The first failure ends the stream: it never retries. A
                    // 401 on the current token asks the lifecycle to refresh.
                    Err(error) => {
                        event_source.close();
                        let end =
                            ferrex_player_library::messages::media_events_subscription::sse_end(
                                &error,
                                api.as_ref(),
                                bearer.as_deref(),
                            )
                            .await;
                        let _ = tx.send(ImageSseEvent::Ended(end));
                        return;
                    }
                };
                if tx.send(sse_event).is_err() {
                    return;
                }
            }
            let _ = tx.send(ImageSseEvent::Ended(StreamEnd::Unreachable));
        });

        self.task_handle = Some(task_handle);
    }

    fn handle_sse_message(
        &mut self,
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
        Some(MetadataMessage::ImageBlobReady(request, event.token))
    }
}

fn decode_image_ready_event(payload: &str) -> Result<ImageReadyEvent, String> {
    let decoded = BASE64_STANDARD
        .decode(payload.trim())
        .map_err(|e| format!("base64 decode: {e}"))?;
    from_bytes::<ImageReadyEvent, RkyvError>(&decoded)
        .map_err(|e| format!("rkyv decode: {e}"))
}

impl Drop for ImageEventState {
    fn drop(&mut self) {
        if let Some(handle) = self.task_handle.take() {
            handle.abort();
        }
    }
}
