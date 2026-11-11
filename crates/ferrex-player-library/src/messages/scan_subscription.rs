use super::LibraryMessage;
use super::media_events_subscription::sse_run;
use base64::{Engine, engine::general_purpose::STANDARD as BASE64_STANDARD};
use ferrex_core::player_prelude::{ScanLifecycleStatus, ScanProgressEvent};
use rkyv::{from_bytes, rancor::Error as RkyvError};
use uuid::Uuid;

use std::hash::{Hash, Hasher};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

use ferrex_player_api::{api_client::StreamEnd, services::api::ApiService};

use futures::StreamExt;
use futures::stream::BoxStream;

/// Stable identifier for the scan-progress stream.
#[derive(Debug, Clone)]
pub struct ScanProgressId {
    server_url: String,
    scan_id: Uuid,
    api: Arc<dyn ApiService>,
}

impl ScanProgressId {
    /// Build a scan-progress stream identifier.
    pub fn new(
        server_url: String,
        api: Arc<dyn ApiService>,
        scan_id: Uuid,
    ) -> Self {
        Self {
            server_url,
            scan_id,
            api,
        }
    }
}

impl PartialEq for ScanProgressId {
    fn eq(&self, other: &Self) -> bool {
        self.scan_id == other.scan_id
            && self.server_url == other.server_url
            && Arc::ptr_eq(&self.api, &other.api)
    }
}

impl Eq for ScanProgressId {}

impl Hash for ScanProgressId {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.server_url.hash(state);
        self.scan_id.hash(state);
        Arc::as_ptr(&self.api).hash(state);
    }
}

/// What a scan-progress stream yields: progress frames, then how it ended
/// (D6). It never retries on its own timer; the host runs it again.
#[derive(Debug, Clone)]
pub enum ScanProgressItem {
    /// A progress frame.
    Message(LibraryMessage),
    /// The stream ended before the scan did.
    Ended(StreamEnd),
}

/// Creates a message stream for library scan progress via Server-Sent Events
/// (SSE): one run (`sse_run`). Once the scan's terminal frame arrives the
/// stream ends with no report, since the server closes it then.
pub fn scan_progress_stream(
    id: &ScanProgressId,
) -> BoxStream<'static, ScanProgressItem> {
    let base = id.server_url.trim_end_matches('/');
    let url = format!("{}/api/v1/scan/{}/progress", base, id.scan_id);
    let scan_id = id.scan_id;
    let finished = Arc::new(AtomicBool::new(false));
    let running = {
        let finished = Arc::clone(&finished);
        move || !finished.load(Ordering::Acquire)
    };
    Box::pin(sse_run(url, Arc::clone(&id.api), running).filter_map(
        move |item| {
            let finished = Arc::clone(&finished);
            async move {
                match item {
                    Ok(event) => {
                        handle_sse_message(event, scan_id).map(|event| {
                            if crate::scan_status_from_progress(&event.status)
                                .is_some_and(|status| {
                                    matches!(
                                        status,
                                        ScanLifecycleStatus::Completed
                                            | ScanLifecycleStatus::Failed
                                            | ScanLifecycleStatus::Canceled
                                    )
                                })
                            {
                                finished.store(true, Ordering::Release);
                            }
                            ScanProgressItem::Message(
                                LibraryMessage::ScanProgressFrame(event),
                            )
                        })
                    }
                    Err(end) => end.map(ScanProgressItem::Ended),
                }
            }
        },
    ))
}

fn handle_sse_message(
    msg: eventsource_stream::Event,
    scan_id: Uuid,
) -> Option<ScanProgressEvent> {
    if matches!(msg.data.as_str(), "keepalive" | "keep-alive")
        || msg.data.is_empty()
    {
        return None;
    }

    match decode_scan_progress_event(&msg.data, scan_id) {
        Ok(event) => {
            log::debug!(
                "SSE progress event: scan={}, seq={}, status={}, completed={}/{}",
                event.scan_id,
                event.sequence,
                event.status,
                event.completed_items,
                event.total_items
            );
            Some(event)
        }
        Err(err) => {
            log::error!(
                "Failed to decode scan progress event for {}: {} (payload={})",
                scan_id,
                err,
                msg.data
            );
            None
        }
    }
}

fn decode_scan_progress_event(
    payload: &str,
    scan_id: Uuid,
) -> Result<ScanProgressEvent, String> {
    if payload.trim().is_empty() {
        return Err("empty payload".to_string());
    }

    if let Ok(bytes) = BASE64_STANDARD.decode(payload.as_bytes()) {
        match from_bytes::<ScanProgressEvent, RkyvError>(&bytes) {
            Ok(event) => return Ok(event),
            Err(err) => {
                log::warn!(
                    "Failed to decode rkyv scan progress for {}: {}. Falling back to JSON parsing",
                    scan_id,
                    err
                );
            }
        }
    }

    serde_json::from_str::<ScanProgressEvent>(payload)
        .map_err(|err| err.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use base64::{
        Engine, engine::general_purpose::STANDARD as BASE64_STANDARD,
    };
    use chrono::Utc;
    use ferrex_core::player_prelude::{
        LibraryId, ScanPathReasonCategory, ScanPathReasonDetail,
        ScanStageLatencySummary,
    };
    use ferrex_model::SubjectKey;
    use rkyv::rancor::Error as RkyvError;
    use rkyv::to_bytes;

    fn sample_progress_event() -> ScanProgressEvent {
        ScanProgressEvent {
            version: "1.0".to_string(),
            scan_id: Uuid::now_v7(),
            library_id: LibraryId::new(),
            status: "running".to_string(),
            completed_items: 10,
            total_items: 100,
            validated_items: 7,
            known_unchanged_items: 2,
            skipped_items: 1,
            failed_items: 2,
            needs_attention_items: 2,
            retrying_items: 1,
            sequence: 42,
            current_path: Some("/path".to_string()),
            path_key: Some(SubjectKey::path("/path").expect("path key")),
            p95_stage_latencies_ms: ScanStageLatencySummary {
                scan: 1,
                analyze: 2,
                index: 3,
            },
            correlation_id: Uuid::now_v7(),
            idempotency_key: "idem".to_string(),
            emitted_at: Utc::now(),
            terminal_at: None,
            reason_details: vec![ScanPathReasonDetail {
                category: ScanPathReasonCategory::NeedsAttention,
                reason_code: "needs_attention".to_string(),
                message: Some(
                    "Review this path and rescan when it is ready".to_string(),
                ),
                path: Some("/path".to_string()),
                path_key: Some(SubjectKey::path("/path").expect("path key")),
                retryable: false,
                action_hint: Some("rescan_library".to_string()),
            }],
        }
    }

    #[test]
    fn decode_scan_progress_rkyv_roundtrip() {
        let event = sample_progress_event();
        let bytes = to_bytes::<RkyvError>(&event).expect("serialize rkyv");
        let encoded = BASE64_STANDARD.encode(bytes.as_slice());

        let decoded = decode_scan_progress_event(&encoded, event.scan_id)
            .expect("decode rkyv event");
        assert_eq!(decoded.version, event.version);
        assert_eq!(decoded.scan_id, event.scan_id);
        assert_eq!(decoded.library_id, event.library_id);
        assert_eq!(decoded.status, event.status);
        assert_eq!(decoded.completed_items, event.completed_items);
        assert_eq!(decoded.total_items, event.total_items);
        assert_eq!(decoded.sequence, event.sequence);
        assert_eq!(decoded.current_path, event.current_path);
        assert_eq!(decoded.path_key, event.path_key);
        assert_eq!(
            decoded.p95_stage_latencies_ms,
            event.p95_stage_latencies_ms
        );
        assert_eq!(decoded.correlation_id, event.correlation_id);
        assert_eq!(decoded.idempotency_key, event.idempotency_key);
        assert_eq!(decoded.retrying_items, event.retrying_items);
        assert_eq!(decoded.failed_items, event.failed_items);
        assert_eq!(decoded.needs_attention_items, event.needs_attention_items);
        assert_eq!(decoded.reason_details, event.reason_details);
        assert_eq!(
            decoded.emitted_at.timestamp(),
            event.emitted_at.timestamp()
        );
    }

    #[test]
    fn decode_scan_progress_json_fallback() {
        let event = sample_progress_event();
        let json = serde_json::to_string(&event).expect("json encode");
        assert!(!json.contains("dead_lettered_items"));
        assert!(json.contains("needs_attention_items"));

        let decoded = decode_scan_progress_event(&json, event.scan_id)
            .expect("decode json event");
        assert_eq!(decoded, event);
    }

    #[test]
    fn decode_scan_progress_legacy_json_maps_attention_count() {
        let event = sample_progress_event();
        let mut value = serde_json::to_value(&event).expect("json value");
        let object = value.as_object_mut().expect("object payload");
        object.remove("failed_items");
        object.remove("needs_attention_items");
        object.insert("dead_lettered_items".to_string(), serde_json::json!(4));
        let json = serde_json::to_string(&value).expect("legacy json");

        let decoded = decode_scan_progress_event(&json, event.scan_id)
            .expect("decode legacy json event");
        assert_eq!(decoded.failed_items, 4);
        assert_eq!(decoded.needs_attention_items, 4);
        assert_eq!(decoded.retrying_items, event.retrying_items);
    }
}
