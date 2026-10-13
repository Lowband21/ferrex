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

/// Structured personal-channel failures. These are client types, not wire DTOs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PersonalChannelCode {
    PreviewStale,
    TurnLimitExceeded,
    SourceIdentityUnavailable,
    UpgradeRequired,
    CommandIdReused,
    Unsupported,
    Authentication,
    AccessDenied,
    Transport,
    Protocol,
    OtherServer(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PersonalDelivery {
    ReadOnly,
    NotDispatched,
    Rejected,
    Uncertain,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PersonalChannelError {
    pub code: PersonalChannelCode,
    pub delivery: PersonalDelivery,
    pub status: Option<u16>,
}

pub type PersonalResult<T> = Result<T, PersonalChannelError>;

impl PersonalChannelError {
    pub fn unsupported() -> Self {
        Self {
            code: PersonalChannelCode::Unsupported,
            delivery: PersonalDelivery::NotDispatched,
            status: None,
        }
    }

    pub fn protocol(delivery: PersonalDelivery) -> Self {
        Self {
            code: PersonalChannelCode::Protocol,
            delivery,
            status: None,
        }
    }

    /// Existing HTTP helpers erase structured server codes. Until the owner
    /// supplies a preserving helper, post-dispatch mutations stay uncertain.
    pub fn from_http(error: anyhow::Error, mutation: bool) -> Self {
        let status = error
            .downcast_ref::<crate::api_client::HttpStatusError>()
            .map(|e| e.status.as_u16());
        let code = match status {
            Some(401) => PersonalChannelCode::Authentication,
            Some(403) => PersonalChannelCode::AccessDenied,
            _ if error.downcast_ref::<reqwest::Error>().is_some() => {
                PersonalChannelCode::Transport
            }
            _ => PersonalChannelCode::Protocol,
        };
        Self {
            code,
            delivery: if mutation {
                PersonalDelivery::Uncertain
            } else {
                PersonalDelivery::ReadOnly
            },
            status,
        }
    }

    /// Accept only a bounded stable code from the backend's structured envelope.
    /// `no_commit` is supplied by the reviewed transport adapter, never inferred
    /// from status, error wording or equality of a later aggregate snapshot.
    /// Parse only structured stable fields, with a bounded body. Recognized
    /// admission codes have reviewed no-commit semantics for this submission;
    /// prior uncertainty still belongs to the immutable operation record.
    pub fn from_server_response(
        status: u16,
        mutation: bool,
        body: &[u8],
    ) -> Self {
        if body.len() > 8192 {
            return Self::protocol(if mutation {
                PersonalDelivery::Uncertain
            } else {
                PersonalDelivery::ReadOnly
            });
        }
        let envelope = serde_json::from_slice::<serde_json::Value>(body).ok();
        let code = envelope.as_ref().and_then(|v| {
            v.pointer("/error/code")
                .or_else(|| v.get("code"))
                .and_then(|v| v.as_str())
                .or_else(|| v.get("error").and_then(|v| v.as_str()))
        });
        if let Some(code) = code {
            let rejected = (matches!(
                code,
                "channel_preview_stale"
                    | "channel_turn_limit_exceeded"
                    | "channel_source_identity_unavailable"
                    | "channel_personal_upgrade_required"
                    | "command_id_reused"
            ) && matches!(status, 400 | 404 | 409 | 410 | 422))
                || (code == "watch_state_initialization_required"
                    && status == 409);
            return Self::from_server_code(code, status, mutation, rejected);
        }
        Self {
            code: match status {
                401 => PersonalChannelCode::Authentication,
                403 => PersonalChannelCode::AccessDenied,
                500..=599 => PersonalChannelCode::Transport,
                _ => PersonalChannelCode::Protocol,
            },
            delivery: if mutation {
                PersonalDelivery::Uncertain
            } else {
                PersonalDelivery::ReadOnly
            },
            status: Some(status),
        }
    }

    pub fn from_server_code(
        code: &str,
        status: u16,
        mutation: bool,
        no_commit: bool,
    ) -> Self {
        let code = match code {
            "channel_preview_stale" => PersonalChannelCode::PreviewStale,
            "channel_turn_limit_exceeded" => {
                PersonalChannelCode::TurnLimitExceeded
            }
            "channel_source_identity_unavailable" => {
                PersonalChannelCode::SourceIdentityUnavailable
            }
            "channel_personal_upgrade_required" => {
                PersonalChannelCode::UpgradeRequired
            }
            "command_id_reused" => PersonalChannelCode::CommandIdReused,
            value
                if !value.is_empty()
                    && value.len() <= 96
                    && value.bytes().all(|b| {
                        b.is_ascii_lowercase()
                            || b.is_ascii_digit()
                            || b == b'_'
                    }) =>
            {
                PersonalChannelCode::OtherServer(value.to_owned())
            }
            _ => PersonalChannelCode::Protocol,
        };
        Self {
            code,
            delivery: if !mutation {
                PersonalDelivery::ReadOnly
            } else if no_commit {
                PersonalDelivery::Rejected
            } else {
                PersonalDelivery::Uncertain
            },
            status: Some(status),
        }
    }
}

impl std::fmt::Display for PersonalChannelError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        use PersonalChannelCode::*;
        f.write_str(match self.code {
            PreviewStale => "Upcoming turns changed. Refresh the preview before saving.",
            TurnLimitExceeded => "This turn is larger than the server supports.",
            SourceIdentityUnavailable => "This source could not be identified. Choose another source.",
            UpgradeRequired | Unsupported => "Personal channels are unavailable on this server.",
            CommandIdReused => "This request conflicts with an earlier action. Reload its result.",
            Authentication => "Sign in again to continue.",
            AccessDenied => "This action is no longer available to your account.",
            Transport => "Couldn’t reach the server. Retry when connected.",
            OtherServer(ref code) if code == "watch_state_initialization_required" =>
                "Channel playback needs watch-history setup for this account. Ask your server administrator to initialize it, then choose Play or Resume.",
            Protocol | OtherServer(_) if self.delivery == PersonalDelivery::Rejected =>
                "The server rejected this action. Reload the channel before trying again.",
            Protocol | OtherServer(_) => "Couldn’t confirm the server response. Reload or retry the same action.",
        })
    }
}
impl std::error::Error for PersonalChannelError {}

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

#[cfg(test)]
mod personal_failure_tests {
    use super::*;
    #[test]
    fn personal_readiness_rejection_requires_its_reviewed_admission_status() {
        let body =
            br#"{"error":{"code":"watch_state_initialization_required"}}"#;
        let rejection =
            PersonalChannelError::from_server_response(409, true, body);
        assert_eq!(rejection.delivery, PersonalDelivery::Rejected);
        assert_eq!(
            rejection.code,
            PersonalChannelCode::OtherServer(
                "watch_state_initialization_required".into()
            )
        );
        for status in [400, 403, 422, 500, 503] {
            assert_eq!(
                PersonalChannelError::from_server_response(status, true, body)
                    .delivery,
                PersonalDelivery::Uncertain,
            );
        }
    }
    #[tokio::test]
    async fn personal_readiness_transport_rejection_preserves_prior_uncertainty()
     {
        use ferrex_core::player_prelude::AuthToken;
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        use uuid::Uuid;

        for (envelope_status, delivery, expected) in [
            (409, Some("rejected"), PersonalDelivery::Rejected),
            (500, Some("rejected"), PersonalDelivery::Uncertain),
            (409, None, PersonalDelivery::Uncertain),
        ] {
            let listener =
                tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let address = listener.local_addr().unwrap();
            let body = serde_json::json!({"error": {
                "code": "watch_state_initialization_required",
                "status": envelope_status,
                "delivery": delivery,
            }})
            .to_string();
            let request = PersonalChannelCommandRequest {
                command_id: Uuid::new_v4(),
                expected_mode_revision: 0,
                expected_session_revision: Some(0),
                expected_definition_revision: Some(1),
                device_id: Uuid::new_v4(),
                command: PersonalChannelCommand::Start {
                    channel_id: Uuid::new_v4(),
                },
            };
            let expected_request = request.clone();
            let server = tokio::spawn(async move {
                let (mut stream, _) = listener.accept().await.unwrap();
                let mut bytes = Vec::new();
                let start = loop {
                    let mut chunk = [0; 4096];
                    let count = stream.read(&mut chunk).await.unwrap();
                    assert!(count > 0 && bytes.len() + count < 16_384);
                    bytes.extend_from_slice(&chunk[..count]);
                    if let Some(end) =
                        bytes.windows(4).position(|part| part == b"\r\n\r\n")
                    {
                        let headers = String::from_utf8_lossy(&bytes[..end]);
                        let length = headers
                            .lines()
                            .find_map(|line| {
                                line.to_ascii_lowercase()
                                    .strip_prefix("content-length:")
                                    .and_then(|value| {
                                        value.trim().parse::<usize>().ok()
                                    })
                            })
                            .unwrap();
                        if bytes.len() >= end + 4 + length {
                            break end + 4;
                        }
                    }
                };
                let headers = String::from_utf8_lossy(&bytes[..start]);
                assert!(
                    headers
                        .lines()
                        .next()
                        .unwrap()
                        .starts_with("POST /api/v1/channel-mode/commands?")
                );
                let received: PersonalChannelCommandRequest =
                    serde_json::from_slice(&bytes[start..]).unwrap();
                assert_eq!(received, expected_request);
                stream.write_all(format!(
                    "HTTP/1.1 409 Conflict\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()
                ).as_bytes()).await.unwrap();
            });
            let client = ApiClient::new(format!("http://{address}"));
            client
                .set_token(Some(AuthToken {
                    access_token: "fixture-access".into(),
                    refresh_token: "fixture-refresh".into(),
                    expires_in: 3600,
                    session_id: None,
                    device_session_id: None,
                    user_id: None,
                    scope: Default::default(),
                }))
                .await;
            let api = client.personal_channel_api().unwrap();
            let prepared = api.prepare_command(&request).unwrap();
            let error = tokio::time::timeout(
                std::time::Duration::from_secs(5),
                api.execute_personal_command(&prepared),
            )
            .await
            .expect("personal command timed out")
            .unwrap_err();
            tokio::time::timeout(std::time::Duration::from_secs(5), server)
                .await
                .expect("personal command fixture did not finish")
                .unwrap();
            assert_eq!(error.delivery, expected);
            assert_eq!(
                error.code,
                PersonalChannelCode::OtherServer(
                    "watch_state_initialization_required".into()
                )
            );
            assert_eq!(prepared.command_id(), request.command_id);
            assert_eq!(prepared.body, serde_json::to_vec(&request).unwrap());
            let mut fresh = PersonalChannelCommandPort::default();
            fresh.begin(request.clone()).unwrap();
            assert_eq!(
                fresh.observe_failure(&error),
                expected == PersonalDelivery::Uncertain
            );
            let mut uncertain = PersonalChannelCommandPort::default();
            uncertain.begin(request.clone()).unwrap();
            uncertain.observe_failure(&PersonalChannelError::protocol(
                PersonalDelivery::Uncertain,
            ));
            assert!(uncertain.observe_failure(&error));
            assert_eq!(uncertain.pending.as_ref(), Some(&request));
        }
    }
    #[test]
    fn structured_code_and_commit_certainty_are_independent() {
        let error = PersonalChannelError::from_server_code(
            "channel_preview_stale",
            409,
            true,
            false,
        );
        assert_eq!(error.code, PersonalChannelCode::PreviewStale);
        assert_eq!(error.delivery, PersonalDelivery::Uncertain);
        let rejected = PersonalChannelError::from_server_code(
            "channel_preview_stale",
            409,
            true,
            true,
        );
        assert_eq!(rejected.delivery, PersonalDelivery::Rejected);
        let untyped = PersonalChannelError::from_http(
            anyhow::Error::new(crate::api_client::HttpStatusError {
                status: reqwest::StatusCode::CONFLICT,
                detail: "channel_preview_stale".into(),
            }),
            true,
        );
        assert_eq!(untyped.delivery, PersonalDelivery::Uncertain);
        assert_eq!(untyped.code, PersonalChannelCode::Protocol);
    }
    #[test]
    fn arbitrary_server_text_never_becomes_display_copy_or_an_error_code() {
        let error = PersonalChannelError::from_server_code(
            "secret/path and server prose",
            500,
            false,
            false,
        );
        assert_eq!(error.code, PersonalChannelCode::Protocol);
        assert!(!error.to_string().contains("secret"));
        assert_eq!(error.delivery, PersonalDelivery::ReadOnly);
    }
}

/// Captured login lineage for personal reads and writes. Capture this handle
/// synchronously in the root adapter before queueing any asynchronous work.
#[derive(Clone)]
pub struct PersonalChannelApi {
    client: ApiClient,
    lineage: crate::api_client::NativeLineage,
}
impl std::fmt::Debug for PersonalChannelApi {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PersonalChannelApi").finish_non_exhaustive()
    }
}

/// Serialized once, including command and expected revisions. Retry this value;
/// a rejected retry cannot settle an earlier uncertain submission on its own.
#[derive(Clone)]
pub struct PreparedPersonal<T> {
    lineage: crate::api_client::NativeLineage,
    method: reqwest::Method,
    path: String,
    body: Vec<u8>,
    command_id: uuid::Uuid,
    response: std::marker::PhantomData<T>,
}
impl<T> std::fmt::Debug for PreparedPersonal<T> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PreparedPersonal")
            .field("command_id", &self.command_id)
            .finish_non_exhaustive()
    }
}
impl<T> PreparedPersonal<T> {
    pub fn command_id(&self) -> uuid::Uuid {
        self.command_id
    }
}
impl ApiClient {
    pub fn personal_channel_api(&self) -> PersonalResult<PersonalChannelApi> {
        let lineage = self
            .capture_personal_lineage()
            .map_err(personal_lineage_error)?;
        Ok(PersonalChannelApi {
            client: self.clone(),
            lineage,
        })
    }
}
fn personal_lineage_error(
    error: crate::history::HistoryError,
) -> PersonalChannelError {
    use crate::history::{Delivery, HistoryFailure};
    let code = match error.failure {
        HistoryFailure::Unsupported => PersonalChannelCode::Unsupported,
        HistoryFailure::Reauthentication | HistoryFailure::IdentityChanged => {
            PersonalChannelCode::Authentication
        }
        HistoryFailure::AccessDenied => PersonalChannelCode::AccessDenied,
        HistoryFailure::Unavailable => PersonalChannelCode::Transport,
        _ => PersonalChannelCode::Protocol,
    };
    // The existing helper does not preserve personal server codes/no-commit
    // proof. Conservatively retain uncertainty for dispatched HTTP mutations;
    // the owner-applied structured helper can improve this without fallback.
    let delivery = match error.delivery {
        Delivery::NotDispatched => PersonalDelivery::NotDispatched,
        Delivery::ReadOnly => PersonalDelivery::ReadOnly,
        Delivery::Rejected | Delivery::Uncertain => PersonalDelivery::Uncertain,
    };
    PersonalChannelError {
        code,
        delivery,
        status: error.status,
    }
}
impl PersonalChannelApi {
    pub fn check_current(&self) -> PersonalResult<()> {
        self.client
            .check_native_lineage(
                &self.lineage,
                crate::history::Delivery::NotDispatched,
            )
            .map_err(personal_lineage_error)
    }
    async fn read<T: serde::de::DeserializeOwned>(
        &self,
        path: &str,
        negotiated: bool,
    ) -> PersonalResult<T> {
        let negotiation = [
            ("personal_channels_version", "1".to_owned()),
            ("collection_source_version", "1".to_owned()),
        ];
        let query = if negotiated { &negotiation[..] } else { &[] };
        self.read_query(path, query).await
    }
    async fn read_query<T: serde::de::DeserializeOwned>(
        &self,
        path: &str,
        query: &[(&str, String)],
    ) -> PersonalResult<T> {
        self.client
            .personal_request(
                &self.lineage,
                reqwest::Method::GET,
                path,
                query,
                None,
                false,
            )
            .await
    }
    /// Authorized collection browsing retains the same captured login lineage.
    pub async fn source_collections(
        &self,
        cursor: Option<&str>,
    ) -> PersonalResult<
        ferrex_core::api::types::collections::ListCollectionsResponse,
    > {
        let mut query = vec![
            ("limit", "50".into()),
            ("include_archived", "false".into()),
            ("include_item_counts", "true".into()),
        ];
        if let Some(cursor) = cursor {
            query.push(("cursor", cursor.to_owned()));
        }
        self.read_query(
            ferrex_core::api::routes::v1::collections::COLLECTION,
            &query,
        )
        .await
    }
    pub async fn source_collection(
        &self,
        id: ferrex_core::api::types::collections::CollectionId,
    ) -> PersonalResult<
        ferrex_core::api::types::collections::GetCollectionDetailResponse,
    > {
        self.read(
            &ferrex_core::api::routes::v1::collections::ITEM
                .replace("{collection_id}", &id.0.to_string()),
            false,
        )
        .await
    }
    /// Presentation summaries are validated against fresh server-owned access;
    /// denied/missing results stay absent and never become canonical Media.
    pub async fn source_series_names(
        &self,
        account_id: uuid::Uuid,
        media_ids: Vec<ferrex_model::MediaID>,
    ) -> PersonalResult<
        ferrex_core::api::types::media_cards::ResolveMediaCardsResponse,
    > {
        use ferrex_core::api::types::media_cards::*;
        let authority: ferrex_core::domain::content_access::ContentAccessSnapshot = self.read("/api/v1/users/me/content-access", false).await?;
        if authority.account_id != account_id || authority.server_id.is_nil() {
            return Err(PersonalChannelError::protocol(
                PersonalDelivery::ReadOnly,
            ));
        }
        let request = crate::media_cards::CardSummaryRequest {
            authority,
            wire: ResolveMediaCardsRequest {
                schema_version: MEDIA_CARDS_VERSION,
                request_id: uuid::Uuid::new_v4(),
                media_ids,
                expected: None,
            },
        };
        request.validate().map_err(|_| {
            PersonalChannelError::protocol(PersonalDelivery::ReadOnly)
        })?;
        let body = serde_json::to_vec(&request.wire).map_err(|_| {
            PersonalChannelError::protocol(PersonalDelivery::ReadOnly)
        })?;
        let wire = self
            .client
            .personal_request_bounded(
                &self.lineage,
                reqwest::Method::POST,
                ferrex_core::api::routes::v1::media::RESOLVE_CARDS,
                &[],
                Some(&body),
                false,
                MEDIA_CARDS_MAX_RESPONSE_BYTES,
            )
            .await?;
        let response = crate::media_cards::CardSummaryResponse {
            wire,
            session_fence: None,
        };
        request.validate_response(&response).map_err(|_| {
            PersonalChannelError::protocol(PersonalDelivery::ReadOnly)
        })?;
        self.check_current()?;
        Ok(response.wire)
    }
    fn prepare<T, P: serde::Serialize>(
        &self,
        command_id: uuid::Uuid,
        method: reqwest::Method,
        path: String,
        request: &P,
    ) -> PersonalResult<PreparedPersonal<T>> {
        self.check_current()?;
        if command_id.is_nil() {
            return Err(PersonalChannelError::protocol(
                PersonalDelivery::NotDispatched,
            ));
        }
        let body = serde_json::to_vec(request).map_err(|_| {
            PersonalChannelError::protocol(PersonalDelivery::NotDispatched)
        })?;
        if body.len() > 1024 * 1024 {
            return Err(PersonalChannelError::protocol(
                PersonalDelivery::NotDispatched,
            ));
        }
        Ok(PreparedPersonal {
            lineage: self.lineage.clone(),
            method,
            path,
            body,
            command_id,
            response: std::marker::PhantomData,
        })
    }
    pub async fn execute<T: serde::de::DeserializeOwned>(
        &self,
        prepared: &PreparedPersonal<T>,
    ) -> PersonalResult<T> {
        if !self.lineage.same(&prepared.lineage) {
            return Err(PersonalChannelError {
                code: PersonalChannelCode::Authentication,
                delivery: PersonalDelivery::NotDispatched,
                status: None,
            });
        }
        self.client
            .personal_request(
                &prepared.lineage,
                prepared.method.clone(),
                &prepared.path,
                &[
                    ("personal_channels_version", "1".to_owned()),
                    ("collection_source_version", "1".to_owned()),
                ],
                Some(&prepared.body),
                true,
            )
            .await
    }
    pub async fn capabilities(&self) -> PersonalResult<ChannelCapabilities> {
        self.read("/api/v1/channels/capabilities", false).await
    }
    pub async fn list(&self) -> PersonalResult<Vec<ChannelDocument>> {
        self.read("/api/v1/channels", true).await
    }
    pub async fn definition(
        &self,
        id: uuid::Uuid,
    ) -> PersonalResult<ChannelDocument> {
        self.read(&format!("/api/v1/channels/{id}"), true).await
    }
    pub async fn session(
        &self,
        id: uuid::Uuid,
    ) -> PersonalResult<ChannelSessionDocument> {
        self.read(&format!("/api/v1/channels/{id}/session"), true)
            .await
    }
    pub async fn mode(&self) -> PersonalResult<NegotiatedChannelModeResponse> {
        self.read("/api/v1/channel-mode", true).await
    }
    pub async fn forecast(
        &self,
        id: uuid::Uuid,
        limit: u16,
    ) -> PersonalResult<ChannelForecastV2> {
        if !(1..=50).contains(&limit) {
            return Err(PersonalChannelError::protocol(
                PersonalDelivery::NotDispatched,
            ));
        }
        self.read(
            &format!("/api/v1/channels/{id}/forecast?limit={limit}"),
            true,
        )
        .await
    }
    pub async fn preview(
        &self,
        request: &PersonalChannelPreviewRequest,
    ) -> PersonalResult<PersonalChannelPreviewV2> {
        let bytes = serde_json::to_vec(request).map_err(|_| {
            PersonalChannelError::protocol(PersonalDelivery::NotDispatched)
        })?;
        self.client
            .personal_request(
                &self.lineage,
                reqwest::Method::POST,
                "/api/v1/channels/personal-preview",
                &[
                    ("personal_channels_version", "1".to_owned()),
                    ("collection_source_version", "1".to_owned()),
                ],
                Some(&bytes),
                false,
            )
            .await
    }
    pub fn prepare_save(
        &self,
        request: &SaveChannelRequest,
    ) -> PersonalResult<PreparedPersonal<ChannelDocument>> {
        self.prepare(
            request.command_id,
            reqwest::Method::POST,
            "/api/v1/channels".into(),
            request,
        )
    }
    pub fn prepare_update(
        &self,
        id: uuid::Uuid,
        request: &UpdateChannelRequest,
    ) -> PersonalResult<PreparedPersonal<ChannelDocument>> {
        self.prepare(
            request.command_id,
            reqwest::Method::PUT,
            format!("/api/v1/channels/{id}"),
            request,
        )
    }
    pub fn prepare_command(
        &self,
        request: &PersonalChannelCommandRequest,
    ) -> PersonalResult<PreparedPersonal<NegotiatedChannelCommandResponse>>
    {
        self.prepare(
            request.command_id,
            reqwest::Method::POST,
            "/api/v1/channel-mode/commands".into(),
            request,
        )
    }
    pub async fn execute_personal_command(
        &self,
        prepared: &PreparedPersonal<NegotiatedChannelCommandResponse>,
    ) -> PersonalResult<PersonalChannelCommandResponse> {
        normalize_personal_command_response(self.execute(prepared).await?)
    }
    pub async fn global_watch(
        &self,
        media_ids: Vec<ferrex_model::MediaID>,
    ) -> PersonalResult<ferrex_core::domain::watch::GlobalWatchResponse> {
        use ferrex_core::domain::watch::*;
        if media_ids.is_empty() || media_ids.len() > GLOBAL_WATCH_MAX_TARGETS {
            return Err(PersonalChannelError::protocol(
                PersonalDelivery::NotDispatched,
            ));
        }
        let bytes = serde_json::to_vec(&GlobalWatchQuery {
            version: GLOBAL_WATCH_VERSION,
            media_ids,
        })
        .map_err(|_| {
            PersonalChannelError::protocol(PersonalDelivery::NotDispatched)
        })?;
        self.client
            .personal_request(
                &self.lineage,
                reqwest::Method::POST,
                "/api/v1/watch/global/query",
                &[],
                Some(&bytes),
                false,
            )
            .await
    }
    pub fn prepare_watch(
        &self,
        request: &ferrex_core::domain::watch::WatchCommandRequest,
    ) -> PersonalResult<
        PreparedPersonal<ferrex_core::domain::watch::WatchCommandResponse>,
    > {
        self.prepare(
            request.command_id,
            reqwest::Method::POST,
            "/api/v1/watch/commands".into(),
            request,
        )
    }
    pub fn prepare_follow(
        &self,
        request: &FollowChannelRequest,
    ) -> PersonalResult<PreparedPersonal<FollowChannelResponse>> {
        self.prepare(
            request.command_id,
            reqwest::Method::POST,
            "/api/v1/channels/follow".into(),
            request,
        )
    }
    pub async fn following(&self) -> PersonalResult<FollowingResponse> {
        self.read("/api/v1/channels/following", true).await
    }
    /// Shared ordinary reporter only. Channel observations use personal commands.
    pub fn prepare_ordinary_viewing(
        &self,
        request: &ferrex_core::domain::watch::BeginOrdinaryViewingRequest,
    ) -> PersonalResult<
        PreparedPersonal<ferrex_core::domain::watch::OrdinaryViewingBinding>,
    > {
        self.prepare(
            request.command_id,
            reqwest::Method::POST,
            "/api/v1/watch/viewings".into(),
            request,
        )
    }
    pub fn prepare_ordinary_observation(
        &self,
        request: &ferrex_core::domain::watch::OrdinaryViewingObservationRequest,
    ) -> PersonalResult<
        PreparedPersonal<ferrex_core::domain::watch::OrdinaryViewingReceipt>,
    > {
        self.prepare(
            request.command_id,
            reqwest::Method::POST,
            format!(
                "/api/v1/watch/viewings/{}/observations",
                request.binding.viewing_id
            ),
            request,
        )
    }
}

/// Personal delivery is never unwrapped into the finite command port.
pub fn normalize_personal_command_response(
    response: NegotiatedChannelCommandResponse,
) -> PersonalResult<PersonalChannelCommandResponse> {
    let session = match response.session {
        None => None,
        Some(ChannelSessionDocument::Personal(session)) => Some(session),
        Some(ChannelSessionDocument::Finite(_)) => {
            return Err(PersonalChannelError::protocol(
                PersonalDelivery::Uncertain,
            ));
        }
    };
    let directive = match response.directive {
        None => None,
        Some(ChannelPlaybackDirective::Personal(ticket)) => Some(ticket),
        Some(ChannelPlaybackDirective::Finite(_)) => {
            return Err(PersonalChannelError::protocol(
                PersonalDelivery::Uncertain,
            ));
        }
    };
    Ok(PersonalChannelCommandResponse {
        mode: response.mode,
        session,
        directive,
        receipt: response.receipt,
    })
}

/// Personal delivery is never unwrapped into the finite command port.
#[derive(Debug, Default)]
pub struct PersonalChannelCommandPort {
    was_uncertain: bool,
    pub pending: Option<PersonalChannelCommandRequest>,
    delivered: std::collections::VecDeque<uuid::Uuid>,
    directive: Option<PersonalChannelPlaybackTicket>,
}
impl PersonalChannelCommandPort {
    pub fn begin(
        &mut self,
        request: PersonalChannelCommandRequest,
    ) -> PersonalResult<()> {
        if self.pending.is_some() || request.command_id.is_nil() {
            return Err(PersonalChannelError::protocol(
                PersonalDelivery::NotDispatched,
            ));
        }
        self.pending = Some(request);
        self.was_uncertain = false;
        Ok(())
    }
    /// True means the original request still needs exact retry/readback.
    pub fn observe_failure(&mut self, error: &PersonalChannelError) -> bool {
        self.was_uncertain |= error.delivery == PersonalDelivery::Uncertain;
        if !self.was_uncertain
            && matches!(
                error.delivery,
                PersonalDelivery::NotDispatched | PersonalDelivery::Rejected
            )
        {
            self.pending = None;
        }
        self.pending.is_some()
    }
    pub fn acknowledge(
        &mut self,
        response: &PersonalChannelCommandResponse,
        current_mode_revision: u64,
    ) -> PersonalResult<bool> {
        let Some(request) = &self.pending else {
            return Ok(false);
        };
        if request.command_id != response.receipt.command_id {
            return Ok(false);
        }
        let may_load = matches!(
            request.command,
            PersonalChannelCommand::Start { .. }
                | PersonalChannelCommand::Resume { .. }
                | PersonalChannelCommand::Switch { .. }
                | PersonalChannelCommand::CompleteItem { .. }
                | PersonalChannelCommand::SkipTurn { .. }
                | PersonalChannelCommand::RetryCurrent { .. }
        );
        if !may_load && response.directive.is_some() {
            return Err(PersonalChannelError::protocol(
                PersonalDelivery::Uncertain,
            ));
        }
        let executable = response.receipt.directive_current
            && response.receipt.mode_revision == response.mode.revision
            && response.mode.revision >= current_mode_revision;
        if executable {
            if let Some(ticket) = &response.directive {
                let valid = !ticket.ticket.directive_id.is_nil()
                    && !ticket.ticket.occurrence_id.is_nil()
                    && ticket.viewing_binding.version == 1
                    && !ticket.viewing_binding.viewing_id.is_nil()
                    && !ticket.viewing_binding.turn_id.is_nil()
                    && !ticket.viewing_binding.source_id.is_nil()
                    && ticket.viewing_binding.canonical_media_key.is_valid()
                    && response.mode.active_channel_id
                        == Some(ticket.ticket.channel_id)
                    && response.session.as_ref().is_some_and(|s| {
                        s.schema_version == 2
                            && s.channel_id == ticket.ticket.channel_id
                            && s.id == ticket.ticket.session_id
                            && s.ticket.as_ref() == Some(ticket)
                            && response.receipt.session_revision
                                == Some(s.revision)
                            && s.current_turn.as_ref().is_some_and(|turn| {
                                let binding = &ticket.viewing_binding;
                                turn.turn_id == binding.turn_id
                                    && turn.source_id == binding.source_id
                                    && turn.progress_policy
                                        == binding.progress_policy
                                    && turn
                                        .items
                                        .get(usize::from(s.item_index))
                                        .is_some_and(|item| {
                                            item.occurrence_id
                                                == ticket.ticket.occurrence_id
                                                && item.media_id
                                                    == ticket.ticket.media_id
                                                && item.viewing_id
                                                    == binding.viewing_id
                                                && item.canonical_media_key
                                                    == binding
                                                        .canonical_media_key
                                                && item.progress_policy
                                                    == binding.progress_policy
                                                && item.cursor_id
                                                    == binding.cursor_id
                                                && item.cursor_cycle
                                                    == binding.cursor_cycle
                                        })
                            })
                    });
                if !valid {
                    return Err(PersonalChannelError::protocol(
                        PersonalDelivery::Uncertain,
                    ));
                }
            }
        }
        self.pending = None;
        if executable {
            if let Some(ticket) = &response.directive {
                if !self.delivered.contains(&ticket.ticket.directive_id) {
                    self.delivered.push_back(ticket.ticket.directive_id);
                    if self.delivered.len() > 256 {
                        self.delivered.pop_front();
                    }
                    self.directive = Some(ticket.clone());
                }
            }
        }
        Ok(true)
    }
    /// Consumed only by the owner-reviewed personal playback adapter.
    pub fn take_personal_directive(
        &mut self,
    ) -> Option<PersonalChannelPlaybackTicket> {
        self.directive.take()
    }
}

#[cfg(test)]
mod personal_preview_transport_tests {
    use super::*;
    use ferrex_core::{
        api::types::{ApiResponse, collections::CollectionId},
        player_prelude::AuthToken,
    };
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use uuid::Uuid;

    #[tokio::test]
    async fn personal_preview_negotiates_saved_collection_sources() {
        let request = PersonalChannelPreviewRequest {
            channel_id: None,
            expected_definition_revision: None,
            draft: PersonalChannelDraft {
                title: "Saved collection channel".into(),
                source_order: SourceOrder::Ordered,
                turn_length: TurnLength::OneItem,
                sources: vec![SourceEntryDraft {
                    source_id: Uuid::from_u128(1),
                    source: PersonalChannelSource::Collection {
                        collection_id: CollectionId(Uuid::from_u128(2)),
                    },
                    collection_processing: CollectionProcessing::AfterTurn,
                    progress_policy: ChannelProgressPolicy::Ordinary,
                    independent_start: None,
                    caught_up: CaughtUpBehavior::Wait,
                }],
            },
        };
        let expected = PersonalChannelPreviewV2 {
            schema_version: 2,
            preview_id: Uuid::from_u128(3),
            expires_at: i64::MAX,
            content_hash: "fixture-preview".into(),
            channel_id: None,
            expected_definition_revision: None,
            draft: request.draft.clone(),
            source_evidence: vec![],
            initialization: vec![],
            forecast: ChannelForecastV2::default(),
            warnings: vec![],
        };
        let listener =
            tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let expected_request = request.clone();
        let response = expected.clone();
        let server = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut bytes = Vec::new();
            let body_start = loop {
                let mut chunk = [0; 4096];
                let count = stream.read(&mut chunk).await.unwrap();
                assert!(count > 0 && bytes.len() + count < 16_384);
                bytes.extend_from_slice(&chunk[..count]);
                if let Some(end) =
                    bytes.windows(4).position(|part| part == b"\r\n\r\n")
                {
                    let headers = String::from_utf8_lossy(&bytes[..end]);
                    let length = headers
                        .lines()
                        .find_map(|line| {
                            line.to_ascii_lowercase()
                                .strip_prefix("content-length:")
                                .and_then(|value| {
                                    value.trim().parse::<usize>().ok()
                                })
                        })
                        .unwrap();
                    if bytes.len() >= end + 4 + length {
                        break end + 4;
                    }
                }
            };
            let headers = String::from_utf8_lossy(&bytes[..body_start]);
            let mut line = headers.lines().next().unwrap().split_whitespace();
            assert_eq!(line.next(), Some("POST"));
            let target = reqwest::Url::parse(&format!(
                "http://fixture{}",
                line.next().unwrap()
            ))
            .unwrap();
            assert_eq!(target.path(), "/api/v1/channels/personal-preview");
            let received: PersonalChannelPreviewRequest =
                serde_json::from_slice(&bytes[body_start..]).unwrap();
            assert_eq!(received, expected_request);
            let query: std::collections::HashMap<_, _> =
                target.query_pairs().into_owned().collect();
            let negotiated = query
                .get("personal_channels_version")
                .map(String::as_str)
                == Some("1")
                && query.get("collection_source_version").map(String::as_str)
                    == Some("1");
            let (status, body) = if negotiated {
                (
                    200,
                    serde_json::to_string(&ApiResponse::success(response))
                        .unwrap(),
                )
            } else {
                (
                    409,
                    serde_json::json!({"error": {
                        "code": "channel_source_upgrade_required",
                        "status": 409, "delivery": "rejected"
                    }})
                    .to_string(),
                )
            };
            stream.write_all(format!(
                "HTTP/1.1 {status} Fixture\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()
            ).as_bytes()).await.unwrap();
        });
        let client = ApiClient::new(format!("http://{address}"));
        client
            .set_token(Some(AuthToken {
                access_token: "fixture-access".into(),
                refresh_token: "fixture-refresh".into(),
                expires_in: 3600,
                session_id: None,
                device_session_id: None,
                user_id: None,
                scope: Default::default(),
            }))
            .await;
        let api = client.personal_channel_api().unwrap();
        let result = tokio::time::timeout(
            std::time::Duration::from_secs(5),
            api.preview(&request),
        )
        .await
        .expect("preview transport timed out");
        assert_eq!(result.unwrap(), expected);
        tokio::time::timeout(std::time::Duration::from_secs(5), server)
            .await
            .expect("preview fixture did not finish")
            .unwrap();
    }
}

#[cfg(test)]
mod personal_command_tests {
    use super::*;
    use uuid::Uuid;
    fn runtime_wire_response(
        directive: Option<ChannelPlaybackDirective>,
    ) -> NegotiatedChannelCommandResponse {
        NegotiatedChannelCommandResponse {
            mode: ChannelMode::default(),
            session: None,
            directive,
            receipt: ChannelCommandReceipt {
                command_id: Uuid::new_v4(),
                mode_revision: 0,
                session_revision: None,
                replayed: false,
                directive_current: false,
            },
        }
    }
    fn runtime_wire_ticket() -> PersonalChannelPlaybackTicket {
        PersonalChannelPlaybackTicket {
            ticket: ChannelPlaybackTicket {
                directive_id: Uuid::new_v4(),
                channel_id: Uuid::new_v4(),
                session_id: Uuid::new_v4(),
                occurrence_id: Uuid::new_v4(),
                server_generation: 1,
                lease_epoch: None,
                media_id: ferrex_model::MediaID::default(),
                resume_position_ms: 42,
            },
            viewing_binding: ChannelViewingBinding {
                version: 1,
                turn_id: Uuid::new_v4(),
                source_id: Uuid::new_v4(),
                viewing_id: Uuid::new_v4(),
                canonical_media_key: CanonicalMediaKey::Movie {
                    provider: CanonicalProvider::Tmdb,
                    movie_id: 1,
                },
                progress_policy: ChannelProgressPolicy::Independent,
                cursor_id: Some(Uuid::new_v4()),
                cursor_cycle: Some(2),
            },
        }
    }
    #[test]
    fn personal_runtime_wire_decodes_tagged_ticket_without_policy_loss() {
        let ticket = runtime_wire_ticket();
        let bytes = serde_json::to_vec(&runtime_wire_response(Some(
            ChannelPlaybackDirective::Personal(ticket.clone()),
        )))
        .unwrap();
        let wire: NegotiatedChannelCommandResponse =
            serde_json::from_slice(&bytes).unwrap();
        let local = normalize_personal_command_response(wire).unwrap();
        assert_eq!(local.directive, Some(ticket));
        let mut loss: serde_json::Value =
            serde_json::from_slice(&bytes).unwrap();
        loss["directive"]["ticket"]
            .as_object_mut()
            .unwrap()
            .remove("viewing_binding");
        assert!(
            serde_json::from_value::<NegotiatedChannelCommandResponse>(loss)
                .is_err()
        );
    }
    #[test]
    fn personal_runtime_wire_rejects_finite_and_accepts_no_directive_exit() {
        let finite = runtime_wire_response(Some(
            ChannelPlaybackDirective::Finite(runtime_wire_ticket().ticket),
        ));
        assert_eq!(
            normalize_personal_command_response(finite)
                .unwrap_err()
                .delivery,
            PersonalDelivery::Uncertain
        );
        let exit =
            normalize_personal_command_response(runtime_wire_response(None))
                .unwrap();
        assert!(exit.session.is_none());
        assert!(exit.directive.is_none());
    }
    #[test]
    fn personal_ticket_requires_binding_and_finite_ticket_bytes_stay_finite() {
        let ticket = ChannelPlaybackTicket {
            directive_id: Uuid::new_v4(),
            channel_id: Uuid::new_v4(),
            session_id: Uuid::new_v4(),
            occurrence_id: Uuid::new_v4(),
            server_generation: 1,
            lease_epoch: None,
            media_id: ferrex_model::MediaID::default(),
            resume_position_ms: 0,
        };
        let bytes = serde_json::to_vec(&ticket).unwrap();
        assert!(
            serde_json::from_slice::<ChannelPlaybackTicket>(&bytes).is_ok()
        );
        assert!(
            serde_json::from_slice::<PersonalChannelPlaybackTicket>(&bytes)
                .is_err()
        );
    }
    #[test]
    fn rejected_retry_cannot_discard_an_uncertain_personal_command() {
        let request = PersonalChannelCommandRequest {
            command_id: Uuid::new_v4(),
            expected_mode_revision: 0,
            expected_session_revision: None,
            expected_definition_revision: Some(1),
            device_id: Uuid::new_v4(),
            command: PersonalChannelCommand::Start {
                channel_id: Uuid::new_v4(),
            },
        };
        let mut port = PersonalChannelCommandPort::default();
        port.begin(request.clone()).unwrap();
        assert!(port.observe_failure(&PersonalChannelError::protocol(
            PersonalDelivery::Uncertain
        )));
        assert!(
            port.observe_failure(&PersonalChannelError::from_server_code(
                "channel_preview_stale",
                409,
                true,
                true
            ))
        );
        assert_eq!(port.pending.as_ref(), Some(&request));
        let mut definite = PersonalChannelCommandPort::default();
        definite.begin(request).unwrap();
        assert!(
            !definite.observe_failure(&PersonalChannelError::unsupported())
        );
    }
}
