use crate::messages::LibraryMessage;
use base64::{
    Engine as _, engine::general_purpose::STANDARD as BASE64_STANDARD,
};
use ferrex_core::{
    api::routes::v1, player_prelude::MediaEvent,
    types::events::MediaSseEventType,
};
use ferrex_player_api::{
    api_client::StreamEnd,
    api_types::{Media, MediaID},
    services::api::ApiService,
};
use futures::StreamExt;
use futures::stream::{self, BoxStream};
use rkyv::{from_bytes, rancor::Error as RkyvError};
use tokio::sync::mpsc;

use std::hash::{Hash, Hasher};
use std::str::FromStr;
use std::sync::Arc;

/// Stable identifier for the media-events stream.
#[derive(Debug, Clone)]
pub struct MediaEventsId {
    server_url: String,
    api: Arc<dyn ApiService>,
}

impl MediaEventsId {
    /// Build a media-events stream identifier.
    pub fn new(server_url: String, api: Arc<dyn ApiService>) -> Self {
        Self { server_url, api }
    }
}

impl PartialEq for MediaEventsId {
    fn eq(&self, other: &Self) -> bool {
        self.server_url == other.server_url
            && Arc::ptr_eq(&self.api, &other.api)
    }
}

impl Eq for MediaEventsId {}

impl Hash for MediaEventsId {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.server_url.hash(state);
        Arc::as_ptr(&self.api).hash(state);
    }
}

/// What the media-events stream yields: library messages, then how it ended
/// (D6). It never retries on its own timer; the host runs it again.
#[derive(Debug, Clone)]
pub enum MediaEventsItem {
    /// A media change.
    Message(LibraryMessage),
    /// The stream ended.
    Ended(StreamEnd),
}

/// Creates a message stream for server-sent library media changes.
pub fn media_events_stream(
    id: &MediaEventsId,
) -> BoxStream<'static, MediaEventsItem> {
    let server_url = id.server_url.clone();
    let api = Arc::clone(&id.api);
    Box::pin(stream::unfold(
        Some(MediaEventState::new(server_url.to_owned(), api)),
        |state| async move {
            let mut state = state?;
            match state.next_event().await {
                Ok(message) => {
                    Some((MediaEventsItem::Message(message), Some(state)))
                }
                Err(end) => Some((MediaEventsItem::Ended(end), None)),
            }
        },
    ))
}

/// How an SSE stream ended, for the connection lifecycle (D6): no answer, a
/// transient status or a closed stream is `Unreachable`; a 401 on `bearer`,
/// when it is still the current token, is `Unauthorized`; anything else is
/// `Refused`.
pub async fn sse_end(
    error: &reqwest_eventsource::Error,
    api: &dyn ApiService,
    bearer: Option<&str>,
) -> StreamEnd {
    use reqwest_eventsource::Error as E;
    match error {
        E::Transport(_) | E::StreamEnded => StreamEnd::Unreachable,
        E::InvalidStatusCode(status, _)
            if *status == reqwest::StatusCode::UNAUTHORIZED =>
        {
            let current = api.get_token().await.map(|t| t.access_token);
            if bearer.is_some() && current.as_deref() == bearer {
                StreamEnd::Unauthorized
            } else {
                StreamEnd::Refused
            }
        }
        E::InvalidStatusCode(status, _)
            if *status == reqwest::StatusCode::REQUEST_TIMEOUT
                || *status == reqwest::StatusCode::TOO_MANY_REQUESTS
                || status.is_server_error() =>
        {
            StreamEnd::Unreachable
        }
        _ => StreamEnd::Refused,
    }
}

/// Internal event type for channel communication
#[derive(Debug)]
enum MediaSseEvent {
    Open,
    Message(eventsource_stream::Event),
    Ended(StreamEnd),
}

/// State machine for media events SSE subscription
struct MediaEventState {
    server_url: String,
    event_receiver: Option<mpsc::UnboundedReceiver<MediaSseEvent>>,
    task_handle: Option<tokio::task::JoinHandle<()>>,
    api_service: Arc<dyn ApiService>,
}

impl MediaEventState {
    fn new(server_url: String, api_service: Arc<dyn ApiService>) -> Self {
        Self {
            server_url,
            event_receiver: None,
            task_handle: None,
            api_service,
        }
    }

    /// The next media change, or how the stream ended.
    async fn next_event(&mut self) -> Result<LibraryMessage, StreamEnd> {
        if self.event_receiver.is_none() {
            self.create_event_source();
        }
        loop {
            let Some(receiver) = self.event_receiver.as_mut() else {
                return Err(StreamEnd::Refused);
            };
            match receiver.recv().await {
                Some(MediaSseEvent::Open) => {
                    log::info!("Library media events SSE connection opened");
                }
                Some(MediaSseEvent::Message(msg)) => {
                    if let Some(message) = self.handle_sse_message(msg) {
                        return Ok(message);
                    }
                }
                Some(MediaSseEvent::Ended(end)) => {
                    log::warn!(
                        "Library media events SSE stream ended: {end:?}"
                    );
                    return Err(end);
                }
                None => return Err(StreamEnd::Unreachable),
            }
        }
    }

    fn create_event_source(&mut self) {
        let url = format!("{}{}", self.server_url, v1::events::MEDIA);
        log::info!("Creating media events SSE connection to: {}", url);

        // Create channel for communication
        let (tx, rx) = mpsc::unbounded_channel();
        self.event_receiver = Some(rx);

        let api = Arc::clone(&self.api_service);
        // Spawn task to handle EventSource
        let task_handle = tokio::spawn(async move {
            let client = reqwest::Client::new();
            let mut request = client.get(&url);
            let bearer = api.get_token().await.map(|t| t.access_token);
            if let Some(token) = &bearer {
                request = request.bearer_auth(token);
            }

            let Ok(mut event_source) =
                reqwest_eventsource::EventSource::new(request)
            else {
                let _ = tx.send(MediaSseEvent::Ended(StreamEnd::Refused));
                return;
            };
            while let Some(event) = event_source.next().await {
                let sse_event = match event {
                    Ok(reqwest_eventsource::Event::Open) => MediaSseEvent::Open,
                    Ok(reqwest_eventsource::Event::Message(msg)) => {
                        MediaSseEvent::Message(msg)
                    }
                    // The first failure ends the stream: it never retries.
                    Err(error) => {
                        event_source.close();
                        let end =
                            sse_end(&error, api.as_ref(), bearer.as_deref())
                                .await;
                        let _ = tx.send(MediaSseEvent::Ended(end));
                        return;
                    }
                };
                if tx.send(sse_event).is_err() {
                    return;
                }
            }
            let _ = tx.send(MediaSseEvent::Ended(StreamEnd::Unreachable));
        });

        self.task_handle = Some(task_handle);
    }

    fn handle_sse_message(
        &mut self,
        msg: eventsource_stream::Event,
    ) -> Option<LibraryMessage> {
        // Skip keepalive messages silently
        if matches!(msg.data.as_str(), "keepalive" | "keep-alive")
            || msg.data.is_empty()
        {
            log::debug!("Received media event keepalive");
            return None;
        }

        let declared_event =
            match MediaSseEventType::from_str(msg.event.as_str()) {
                Ok(event_type) => event_type,
                Err(err) => {
                    log::debug!(
                        "Unknown media event type: {} with data: {} ({})",
                        msg.event,
                        msg.data,
                        err
                    );
                    return None;
                }
            };

        log::debug!(
            "Received media event '{}' with payload of {} bytes",
            declared_event.event_name(),
            msg.data.len()
        );

        match decode_media_event(&msg.data) {
            Ok(event) => {
                let actual_type = event.sse_event_type();
                if actual_type != declared_event {
                    log::warn!(
                        "Media event type mismatch: declared {:?}, payload {:?}",
                        declared_event,
                        actual_type
                    );
                }
                self.convert_media_event(event)
            }
            Err(err) => {
                log::error!(
                    "Failed to decode media event {}: {}",
                    msg.event,
                    err
                );
                None
            }
        }
    }

    fn convert_media_event(&self, event: MediaEvent) -> Option<LibraryMessage> {
        match event {
            // These events indicate we should refresh our library data
            MediaEvent::MovieAdded { movie } => {
                log::info!("Movie added: {}", movie.title.as_str());
                Some(LibraryMessage::MediaDiscovered(vec![Media::Movie(
                    Box::new(movie),
                )]))
            }
            MediaEvent::MovieBatchFinalized {
                library_id,
                batch_id,
            } => {
                log::info!(
                    "Movie batch finalized: library {} batch {}",
                    library_id,
                    batch_id
                );
                Some(LibraryMessage::FetchMovieBatch {
                    library_id,
                    batch_id,
                })
            }
            MediaEvent::SeriesAdded { series } => {
                log::info!(
                    "Discarding empty series match: {}",
                    series.title.as_str()
                );
                None
            }
            MediaEvent::SeriesBundleFinalized {
                library_id,
                series_id,
            } => {
                log::info!(
                    "Series Bundle finalized: library {} series id {}",
                    library_id,
                    series_id
                );
                Some(LibraryMessage::FetchSeriesBundle {
                    library_id,
                    series_id,
                })
            }
            // Updates require refreshing existing data
            MediaEvent::MovieUpdated { movie } => {
                log::info!(
                    "Movie updated MediaEvent received, no action taken: {}",
                    movie.title.as_str()
                );
                // Some(LibraryMessage::MediaUpdated(Media::Movie(Box::new(
                //     movie,
                // ))))
                None
            }
            MediaEvent::SeriesUpdated { series } => {
                log::info!(
                    "Series updated MediaEvent received, no action taken: {}",
                    series.title.as_str()
                );
                // Some(LibraryMessage::MediaUpdated(Media::Series(Box::new(
                //     series,
                // ))))
                None
            }

            // Deletion events
            MediaEvent::MediaDeleted { id } => {
                log::info!("Media deleted: {:?}", id);
                Some(LibraryMessage::MediaDeleted(id))
            }

            // Scan events are already handled by scan subscription
            MediaEvent::ScanStarted { scan_id, .. } => {
                log::debug!(
                    "Ignoring ScanStarted event {} - handled by scan subscription",
                    scan_id
                );
                None
            }
            MediaEvent::ScanCompleted { scan_id, .. } => {
                log::debug!(
                    "Ignoring ScanCompleted event {} - handled by scan subscription",
                    scan_id
                );
                None
            }
            MediaEvent::ScanProgress { scan_id, .. } => {
                log::debug!(
                    "Ignoring ScanProgress event {} - handled by scan subscription",
                    scan_id
                );
                None
            }
            MediaEvent::ScanFailed { scan_id, error, .. } => {
                log::error!("Scan {} failed: {}", scan_id, error);
                // Could emit a scan failed message if needed
                None
            }
        }
    }
}

fn decode_media_event(payload: &str) -> Result<MediaEvent, String> {
    if payload.trim().is_empty() {
        return Err("empty payload".to_string());
    }

    if let Ok(bytes) = BASE64_STANDARD.decode(payload.as_bytes()) {
        match from_bytes::<MediaEvent, RkyvError>(&bytes) {
            Ok(event) => return Ok(event),
            Err(err) => {
                log::warn!(
                    "Failed to decode media event from rkyv bytes: {}. Falling back to JSON",
                    err
                );
            }
        }
    }

    serde_json::from_str::<MediaEvent>(payload).map_err(|err| err.to_string())
}
impl Drop for MediaEventState {
    fn drop(&mut self) {
        // Clean up the spawned task when the state is dropped
        if let Some(handle) = self.task_handle.take() {
            handle.abort();
        }
    }
}

// Helper extension to convert Media to legacy MediaFile if needed
impl LibraryMessage {
    /// Create a MediaDiscovered message from media references
    pub fn media_discovered(references: Vec<Media>) -> Self {
        LibraryMessage::MediaDiscovered(references)
    }

    /// Create a MediaUpdated message from a media reference
    pub fn media_updated(reference: Media) -> Self {
        LibraryMessage::MediaUpdated(reference)
    }

    /// Create a MediaDeleted message from a media ID
    pub fn media_deleted(id: MediaID) -> Self {
        LibraryMessage::MediaDeleted(id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use base64::engine::general_purpose::STANDARD as BASE64_STANDARD;
    use ferrex_core::player_prelude::{MediaID, MovieID};
    use rkyv::rancor::Error as RkyvError;
    use rkyv::to_bytes;

    fn sample_event() -> MediaEvent {
        MediaEvent::MediaDeleted {
            id: MediaID::Movie(MovieID::new()),
        }
    }

    #[test]
    fn decode_media_event_rkyv_roundtrip() {
        let event = sample_event();
        let bytes = to_bytes::<RkyvError>(&event).expect("serialize rkyv");
        let encoded = BASE64_STANDARD.encode(bytes.as_slice());

        let decoded = decode_media_event(&encoded).expect("decode rkyv");
        assert_eq!(decoded, event);
    }

    #[test]
    fn decode_media_event_json_fallback() {
        let event = sample_event();
        let json = serde_json::to_string(&event).expect("json encode");

        let decoded = decode_media_event(&json).expect("decode json");
        assert_eq!(decoded, event);
    }
}
