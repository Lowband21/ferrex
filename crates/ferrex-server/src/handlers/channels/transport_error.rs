//! The same delivery contract covers local channel commands and a synced
//! screen's watch requests. Clients can safely replace a rejected action.
//! An uncertain one needs to be reconciled against its original receipt.
use crate::infra::errors::AppError;
use axum::{
    Json,
    response::{IntoResponse, Response},
};
use ferrex_core::error::MediaError;
use serde_json::json;

#[derive(Debug)]
pub struct ChannelTransportError(AppError);

impl From<AppError> for ChannelTransportError {
    fn from(e: AppError) -> Self {
        Self(e)
    }
}

impl From<MediaError> for ChannelTransportError {
    fn from(e: MediaError) -> Self {
        Self(e.into())
    }
}

impl IntoResponse for ChannelTransportError {
    fn into_response(self) -> Response {
        let e = self.0;
        let code = channel_error_code(&e.message, e.status.as_u16());
        let rejected = e.status.is_client_error()
            || matches!(code, "channel_retry" | "watch_retry");
        let body = json!({
            "error": {
                "code": code,
                "message": e.message,
                "status": e.status.as_u16(),
                "delivery": if rejected { "rejected" } else { "uncertain" }
            }
        });
        (e.status, Json(body)).into_response()
    }
}

// Finite reducers predate coded errors; keep their useful messages while
// giving each playback precondition the same stable code as personal channels.
fn channel_error_code(message: &str, status: u16) -> &str {
    match message {
        "channel_command_id_reused" | "watch_command_id_reused" => {
            "command_id_reused"
        }
        "channel mode revision changed; reload before retrying" => {
            "channel_mode_revision_changed"
        }
        "channel session revision changed; reload before retrying" => {
            "channel_session_revision_changed"
        }
        "stale channel playback ticket" => "channel_stale_ticket",
        "channels are active on another device; takeover is not supported" => {
            "channel_playback_owned_by_another_device"
        }
        "duplicate or out-of-order channel observation" => {
            "channel_duplicate_observation"
        }
        "engine generation changed without an acknowledged ticket" => {
            "channel_engine_generation_changed"
        }
        "no confirmed observation is accepted from a failed load" => {
            "channel_load_not_confirmed"
        }
        "channel is exhausted; start again explicitly"
        | "channel has no playable upcoming entries" => "channel_exhausted",
        "channel definition changed; review the updated lineup before starting" => {
            "channel_definition_changed"
        }
        "use switch to preserve the active channel cursor" => {
            "channel_switch_required"
        }
        "archived channels cannot start" => "channel_archived",
        "advance observation has a different ticket" => {
            "channel_ticket_mismatch"
        }
        "EOF requires confirmed final observation" => {
            "channel_eof_observation_required"
        }
        "invalid confirmed playback duration or position" => {
            "channel_observation_bounds"
        }
        "command already committed but playback state has advanced; reload current mode" => {
            "channel_receipt_reconcile_required"
        }
        _ if message.starts_with("channel_")
            || message.starts_with("watch_") =>
        {
            message
        }
        _ => match status {
            400 => "channel_request_invalid",
            401 => "channel_authentication_required",
            403 => "channel_access_denied",
            404 => "channel_target_unavailable",
            409 => "channel_reconcile_required",
            429 => "channel_rate_limited",
            _ => "channel_request_uncertain",
        },
    }
}

#[cfg(test)]
mod command_error_tests {
    use super::*;
    use serde_json::Value;

    #[tokio::test]
    async fn stale_screen_conflicts_are_definitive_rejections() {
        let response = ChannelTransportError::from(AppError::conflict(
            "watch_channel_play_changed",
        ))
        .into_response();
        assert_eq!(response.status(), axum::http::StatusCode::CONFLICT);
        let bytes = axum::body::to_bytes(response.into_body(), 8192)
            .await
            .unwrap();
        let body: Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(body["error"]["code"], "watch_channel_play_changed");
        assert_eq!(body["error"]["status"], 409);
        assert_eq!(body["error"]["delivery"], "rejected");
    }

    #[tokio::test]
    async fn stable_command_error_envelopes_preserve_delivery_certainty() {
        let fixtures: Vec<Value> = serde_json::from_str(include_str!(
            "../../../tests/fixtures/channels/command-errors.json"
        ))
        .unwrap();
        for expected in fixtures {
            let status = axum::http::StatusCode::from_u16(
                expected["error"]["status"].as_u64().unwrap() as u16,
            )
            .unwrap();
            let response = ChannelTransportError(AppError::new(
                status,
                expected["error"]["message"].as_str().unwrap(),
            ))
            .into_response();
            assert_eq!(response.status(), status);
            let bytes = axum::body::to_bytes(response.into_body(), 8192)
                .await
                .unwrap();
            assert_eq!(
                serde_json::from_slice::<Value>(&bytes).unwrap(),
                expected
            );
        }
        for code in ["channel_retry", "watch_retry"] {
            let response = ChannelTransportError::from(
                MediaError::RetryableTransaction(code),
            )
            .into_response();
            assert_eq!(
                response.status(),
                axum::http::StatusCode::SERVICE_UNAVAILABLE
            );
            let bytes = axum::body::to_bytes(response.into_body(), 8192)
                .await
                .unwrap();
            assert_eq!(
                serde_json::from_slice::<Value>(&bytes).unwrap()["error"]["delivery"],
                "rejected"
            );
        }
    }
}
