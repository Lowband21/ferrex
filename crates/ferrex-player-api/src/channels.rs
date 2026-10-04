//! Channel HTTP operations and a command port independent of the playback engine.
//!
//! Reads and authoring never yield a playback directive. Only an acknowledged
//! explicit command may do so. Retrying a pending command preserves its identity.
use crate::ApiClient;
use ferrex_core::api::types::channels::*;
/// Channel authoring failures preserve transport uncertainty separately from a
/// server rejection. Human-readable error text is never used as authority.
#[derive(Debug, Clone)]
pub enum ChannelWriteError {
    Rejected { status: u16, detail: String },
    Unknown(String),
    Unavailable,
}
impl std::fmt::Display for ChannelWriteError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Rejected { status, detail } => {
                write!(f, "Channel request rejected ({status}): {detail}")
            }
            Self::Unknown(detail) => {
                write!(f, "Channel Save outcome is not confirmed: {detail}")
            }
            Self::Unavailable => {
                f.write_str("Channel authoring is unavailable on this service")
            }
        }
    }
}
impl std::error::Error for ChannelWriteError {}
impl ChannelWriteError {
    pub fn from_http(error: anyhow::Error) -> Self {
        if let Some(status) =
            error.downcast_ref::<crate::api_client::HttpStatusError>()
        {
            if matches!(status.status.as_u16(), 400 | 404 | 409 | 410 | 422) {
                return Self::Rejected {
                    status: status.status.as_u16(),
                    detail: status.detail.clone(),
                };
            }
        }
        Self::Unknown(error.to_string())
    }
}

impl ApiClient {
    pub async fn channel_capabilities(
        &self,
    ) -> anyhow::Result<ChannelCapabilities> {
        self.get("/api/v1/channels/capabilities").await
    }
    pub async fn list_channels(
        &self,
    ) -> anyhow::Result<Vec<ChannelDefinition>> {
        self.get("/api/v1/channels").await
    }
    pub async fn preview_channel(
        &self,
        request: &ChannelPreviewRequest,
    ) -> anyhow::Result<ChannelPreview> {
        self.post("/api/v1/channels/preview", request).await
    }
    pub async fn save_channel(
        &self,
        request: &SaveChannelRequest,
    ) -> anyhow::Result<ChannelDefinition> {
        self.post("/api/v1/channels", request).await
    }
    pub async fn update_channel(
        &self,
        id: uuid::Uuid,
        request: &UpdateChannelRequest,
    ) -> anyhow::Result<ChannelDefinition> {
        self.put(&format!("/api/v1/channels/{id}"), request).await
    }
    pub async fn archive_channel(
        &self,
        id: uuid::Uuid,
        request: &ArchiveChannelRequest,
    ) -> anyhow::Result<ChannelDefinition> {
        self.post(&format!("/api/v1/channels/{id}/archive"), request)
            .await
    }
    pub async fn channel_mode(&self) -> anyhow::Result<ChannelModeResponse> {
        self.get("/api/v1/channel-mode").await
    }
    pub async fn channel_command(
        &self,
        request: &ChannelCommandRequest,
    ) -> anyhow::Result<ChannelCommandResponse> {
        self.post("/api/v1/channel-mode/commands", request).await
    }
}

/// Keeps retry identity and acknowledged playback delivery out of view code.
#[derive(Debug, Default)]
pub struct ChannelCommandPort {
    pub pending: Option<ChannelCommandRequest>,
    delivered: std::collections::HashSet<uuid::Uuid>,
    directive: Option<ChannelPlaybackTicket>,
}
impl ChannelCommandPort {
    pub fn begin(
        &mut self,
        request: ChannelCommandRequest,
    ) -> Result<(), &'static str> {
        if self.pending.is_some() {
            return Err("Retry or resolve the pending command first");
        }
        self.pending = Some(request);
        Ok(())
    }
    pub fn acknowledge(
        &mut self,
        command_id: uuid::Uuid,
        response: &ChannelCommandResponse,
    ) -> bool {
        if self.pending.as_ref().map(|r| r.command_id) != Some(command_id) {
            return false;
        }
        self.pending = None;
        if let Some(ticket) = &response.directive {
            if self.delivered.insert(ticket.directive_id) {
                self.directive = Some(ticket.clone());
            }
        }
        true
    }
    /// Only the playback bridge consumes this after a committed server response.
    pub fn take_directive(&mut self) -> Option<ChannelPlaybackTicket> {
        self.directive.take()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use uuid::Uuid;
    #[test]
    fn lost_response_retry_keeps_identity_and_delivery_is_once() {
        let mut port = ChannelCommandPort::default();
        let command_id = Uuid::new_v4();
        let channel_id = Uuid::new_v4();
        let request = ChannelCommandRequest {
            command_id,
            expected_mode_revision: 0,
            expected_session_revision: Some(0),
            expected_definition_revision: None,
            device_id: Uuid::new_v4(),
            command: ChannelCommand::Start { channel_id },
        };
        port.begin(request.clone()).unwrap();
        assert_eq!(port.pending.as_ref(), Some(&request));
        assert!(port.begin(request.clone()).is_err());
        let ticket = ChannelPlaybackTicket {
            directive_id: Uuid::new_v4(),
            channel_id,
            session_id: Uuid::new_v4(),
            occurrence_id: Uuid::new_v4(),
            server_generation: 1,
            lease_epoch: None,
            media_id: ferrex_model::MediaID::default(),
            resume_position_ms: 123_000,
        };
        let response = ChannelCommandResponse {
            mode: ChannelMode::default(),
            session: None,
            directive: Some(ticket.clone()),
        };
        assert!(!port.acknowledge(Uuid::new_v4(), &response));
        assert!(port.take_directive().is_none());
        assert!(port.acknowledge(command_id, &response));
        assert_eq!(port.take_directive(), Some(ticket));
        assert!(!port.acknowledge(command_id, &response));
        assert!(port.take_directive().is_none());
        port.begin(request).unwrap();
        assert!(port.acknowledge(command_id, &response));
        assert!(port.take_directive().is_none());
    }
}

#[cfg(test)]
mod write_error_tests {
    use super::*;
    #[test]
    fn rejection_requires_typed_http_status_not_human_error_text() {
        for code in [400, 404, 409, 410, 422] {
            let error =
                anyhow::Error::new(crate::api_client::HttpStatusError {
                    status: reqwest::StatusCode::from_u16(code).unwrap(),
                    detail: "rejected".into(),
                });
            assert!(
                matches!(ChannelWriteError::from_http(error), ChannelWriteError::Rejected { status, .. } if status == code)
            );
        }
        for code in [401, 403, 500, 502, 503] {
            let error =
                anyhow::Error::new(crate::api_client::HttpStatusError {
                    status: reqwest::StatusCode::from_u16(code).unwrap(),
                    detail: "not definitive about an earlier write".into(),
                });
            assert!(matches!(
                ChannelWriteError::from_http(error),
                ChannelWriteError::Unknown(_)
            ));
        }
        assert!(matches!(
            ChannelWriteError::from_http(anyhow::anyhow!(
                "409 conflict: text is not authority"
            )),
            ChannelWriteError::Unknown(_)
        ));
    }
}
