//! Captured-session, bounded presentation summaries. Never canonical `Media`.
use crate::{ApiClient, api_client::NativeLineage, history::Delivery};
use ferrex_core::api::types::{catalog_indices::*, media_cards::*};
use ferrex_model::MediaID;
use ferrex_player_foundation::repository::{RepositoryError, RepositoryResult};
use std::{collections::HashSet, time::Duration};

#[derive(Clone)]
pub struct CardSessionFence {
    client: ApiClient,
    lineage: NativeLineage,
}
impl std::fmt::Debug for CardSessionFence {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("CardSessionFence")
    }
}
impl CardSessionFence {
    pub(crate) fn new(client: ApiClient, lineage: NativeLineage) -> Self {
        Self { client, lineage }
    }
    pub fn is_current(&self) -> bool {
        self.client
            .check_native_lineage(&self.lineage, Delivery::ReadOnly)
            .is_ok()
    }
}
#[derive(Debug, Clone)]
pub struct CardCapabilities {
    pub supported: bool,
    pub library_scoped_indices: bool,
    pub home_row_windows: bool,
    pub session_fence: Option<CardSessionFence>,
}
impl CardCapabilities {
    pub fn is_current(&self) -> bool {
        self.session_fence
            .as_ref()
            .is_none_or(CardSessionFence::is_current)
    }
}
#[derive(Debug, Clone)]
pub struct CardSummaryRequest {
    pub authority: crate::content_access::ContentAccessReceipt,
    pub wire: ResolveMediaCardsRequest,
}
#[derive(Debug, Clone)]
pub struct CardSummaryResponse {
    pub wire: ResolveMediaCardsResponse,
    pub session_fence: Option<CardSessionFence>,
}
fn invalid(message: &str) -> RepositoryError {
    RepositoryError::QueryFailed(message.into())
}
pub(crate) const INDEX_CHANGED: &str = "media_card_index_changed";

/// Only the server's exact stale-index response warrants a second index
/// read. Other 409s include timeouts and retries would amplify that load.
#[derive(Debug, Clone, Copy, Eq, PartialEq, thiserror::Error)]
pub enum CardReadError {
    #[error("The library changed. Reload titles to continue.")]
    IndexChanged,
    #[error("Title summaries could not be loaded. Try again.")]
    Unavailable,
}
pub type CardReadResult = Result<CardSummaryResponse, CardReadError>;

impl From<crate::history::HistoryError> for CardReadError {
    fn from(error: crate::history::HistoryError) -> Self {
        if error.status == Some(409)
            && error.conflict
                == Some(crate::history::HistoryConflict::MediaCardIndexChanged)
        {
            Self::IndexChanged
        } else {
            Self::Unavailable
        }
    }
}

fn mapped(error: crate::history::HistoryError) -> RepositoryError {
    if let Some(status) = error.status {
        RepositoryError::HttpStatus {
            status,
            detail: error.to_string(),
        }
    } else {
        invalid(&error.to_string())
    }
}
impl CardSummaryRequest {
    pub fn validate(&self) -> RepositoryResult<()> {
        let ids = &self.wire.media_ids;
        if self.wire.schema_version != MEDIA_CARDS_VERSION
            || self.wire.request_id.is_nil()
            || ids.is_empty()
            || ids.len() > MEDIA_CARDS_LIMIT
            || ids.iter().copied().collect::<HashSet<_>>().len() != ids.len()
            || ids.iter().any(|id| match id {
                MediaID::Movie(id) => id.0.is_nil(),
                MediaID::Series(id) => id.0.is_nil(),
                _ => true,
            })
            || !self.authority.is_current(crate::content_access::now())
            || self
                .wire
                .expected
                .as_ref()
                .is_some_and(|stamp| !self.permits_stamp(stamp))
        {
            return Err(invalid("Invalid card summary request"));
        }
        Ok(())
    }
    fn permits_stamp(&self, stamp: &AllLibraryIndexStamp) -> bool {
        stamp.account_id == self.authority.account_id
            && stamp.server_id == self.authority.server_id
            && stamp.policy_revision == self.authority.policy_revision
            && stamp.corpus_revision == self.authority.corpus_revision
            && stamp.catalog_sequence >= 0
            && stamp.watch_sequence >= 0
    }
    pub fn validate_response(
        &self,
        response: &CardSummaryResponse,
    ) -> RepositoryResult<()> {
        self.validate()?;
        let wire = &response.wire;
        if wire.schema_version != MEDIA_CARDS_VERSION
            || wire.request_id != self.wire.request_id
            || wire.items.len() != self.wire.media_ids.len()
            || !self.permits_stamp(&wire.stamp)
            || self
                .wire
                .expected
                .as_ref()
                .is_some_and(|s| s != &wire.stamp)
            || response
                .session_fence
                .as_ref()
                .is_some_and(|f| !f.is_current())
        {
            return Err(invalid(
                "Card summary response belongs to another request or authority",
            ));
        }
        for (id, item) in self.wire.media_ids.iter().zip(&wire.items) {
            if id != &item.media_id
                || item.library_id.is_some() != item.summary.is_some()
            {
                return Err(invalid(
                    "Card summary response has an unexpected identity",
                ));
            }
            if let Some(library) = item.library_id {
                if library.0.is_nil()
                    || !self.authority.permitted_library_ids.contains(&library)
                {
                    return Err(invalid(
                        "Card summary response has an unauthorized owner",
                    ));
                }
            }
            if let Some(summary) = &item.summary {
                if summary.synopsis.as_ref().is_some_and(|s| {
                    s.chars().count() > MEDIA_CARDS_SYNOPSIS_CHARACTERS
                }) || summary.poster_iid.is_some_and(|id| id.is_nil())
                    || summary.backdrop_iid.is_some_and(|id| id.is_nil())
                {
                    return Err(invalid("Invalid card summary fields"));
                }
            }
        }
        Ok(())
    }
}
impl ApiClient {
    pub fn card_capabilities(
        &self,
    ) -> impl std::future::Future<Output = RepositoryResult<CardCapabilities>>
    + Send
    + 'static {
        let lineage = self.capture_native_lineage();
        let client = self.clone();
        async move {
            let lineage = lineage.map_err(mapped)?;
            // Same endpoint as the index read; shares its per-login memo.
            let caps = tokio::time::timeout(
                Duration::from_secs(MEDIA_CARDS_DEADLINE_SECONDS),
                client.index_capabilities(
                    &lineage,
                    MEDIA_CARDS_MAX_RESPONSE_BYTES,
                ),
            )
            .await
            .map_err(|_| invalid("Card capabilities timed out"))?
            .map_err(mapped)?;
            if caps.schema_version != ALL_LIBRARY_INDEX_VERSION {
                return Err(invalid("Unsupported card capabilities schema"));
            }
            Ok(CardCapabilities {
                supported: caps.card_summaries_v1,
                library_scoped_indices: caps.library_scoped_indices_v1,
                home_row_windows: caps.home_row_windows_v1,
                session_fence: Some(CardSessionFence { client, lineage }),
            })
        }
    }
    pub fn resolve_media_cards(
        &self,
        request: CardSummaryRequest,
    ) -> impl std::future::Future<Output = CardReadResult> + Send + 'static
    {
        let lineage = self.capture_native_lineage();
        let client = self.clone();
        async move {
            use ferrex_core::api::routes::v1;
            request.validate().map_err(|_| CardReadError::Unavailable)?;
            let lineage = lineage?;
            let body = serde_json::to_vec(&request.wire)
                .map_err(|_| CardReadError::Unavailable)?;
            let wire: ResolveMediaCardsResponse = tokio::time::timeout(
                Duration::from_secs(MEDIA_CARDS_DEADLINE_SECONDS),
                client.native_request_bounded(
                    &lineage,
                    reqwest::Method::POST,
                    v1::media::RESOLVE_CARDS,
                    &[],
                    Some(&body),
                    false,
                    MEDIA_CARDS_MAX_RESPONSE_BYTES,
                ),
            )
            .await
            .map_err(|_| CardReadError::Unavailable)??;
            let response = CardSummaryResponse {
                wire,
                session_fence: Some(CardSessionFence { client, lineage }),
            };
            request
                .validate_response(&response)
                .map_err(|_| CardReadError::Unavailable)?;
            Ok(response)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ferrex_core::domain::content_access::ContentAccessSnapshot;
    use ferrex_core::player_prelude::{
        AuthToken, LibraryId, MovieID, SeriesID,
    };
    use uuid::Uuid;
    #[test]
    fn card_index_recovery_requires_the_specific_read_conflict() {
        use crate::history::HistoryError;
        let classify = |status, mutation, body: &[u8]| {
            CardReadError::from(HistoryError::http(status, mutation, body))
        };
        let stale =
            br#"{"error":{"status":409,"message":"media_card_index_changed"}}"#;
        assert_eq!(classify(409, false, stale), CardReadError::IndexChanged);
        assert_eq!(classify(409, true, stale), CardReadError::Unavailable);
        assert_eq!(classify(403, false, stale), CardReadError::Unavailable);
        for body in [
            &br#"{"error":{"status":409,"message":"media_card_index_changed_or_timeout"}}"#[..],
            br#"{"error":{"status":403,"message":"media_card_index_changed"}}"#,
            br#"{"error":{"status":409,"code":"other","message":"media_card_index_changed"}}"#,
            br#"{"error":{"message":"media_card_index_changed"}}"#,
            br#"{"error":{"status":409,"message":"media_card_timeout"}}"#,
            b"media_card_index_changed",
        ] {
            assert_eq!(classify(409,false,body),CardReadError::Unavailable);
        }
    }

    fn request() -> CardSummaryRequest {
        let now = chrono::Utc::now();
        let authority = ContentAccessSnapshot {
            account_id: Uuid::from_u128(1),
            server_id: Uuid::from_u128(2),
            policy_revision: 3,
            corpus_revision: 4,
            permitted_library_ids: vec![LibraryId(Uuid::from_u128(5))],
            verified_at: now,
            expires_at: now + chrono::Duration::hours(1),
        };
        CardSummaryRequest {
            wire: ResolveMediaCardsRequest {
                schema_version: 1,
                request_id: Uuid::new_v4(),
                media_ids: vec![
                    MediaID::Movie(MovieID(Uuid::from_u128(6))),
                    MediaID::Series(SeriesID(Uuid::from_u128(6))),
                ],
                expected: Some(AllLibraryIndexStamp {
                    account_id: authority.account_id,
                    server_id: authority.server_id,
                    policy_revision: 3,
                    corpus_revision: 4,
                    catalog_sequence: 7,
                    watch_sequence: 8,
                }),
            },
            authority: crate::testing::stubs::api::access_receipt(authority),
        }
    }
    fn response(request: &CardSummaryRequest) -> CardSummaryResponse {
        CardSummaryResponse {
            session_fence: None,
            wire: ResolveMediaCardsResponse {
                schema_version: 1,
                request_id: request.wire.request_id,
                stamp: request.wire.expected.clone().unwrap(),
                items: request
                    .wire
                    .media_ids
                    .iter()
                    .map(|id| ResolvedMediaCard {
                        media_id: *id,
                        library_id: Some(
                            request.authority.permitted_library_ids[0],
                        ),
                        summary: Some(MediaCardSummary {
                            facts: Default::default(),
                            title: "A Unicode title 東京".into(),
                            year: None,
                            synopsis: Some("界".repeat(200)),
                            poster_iid: Some(Uuid::from_u128(9)),
                            backdrop_iid: None,
                            theme_color: None,
                            available_seasons: None,
                            number_of_seasons: None,
                        }),
                    })
                    .collect(),
            },
        }
    }
    fn token(value: &str) -> AuthToken {
        AuthToken {
            access_token: value.into(),
            refresh_token: "fixture".into(),
            expires_in: 900,
            session_id: None,
            device_session_id: None,
            user_id: None,
            scope: Default::default(),
        }
    }
    #[test]
    fn summary_response_binds_typed_order_owner_full_stamp_and_original_expiry()
    {
        let request = request();
        let valid = response(&request);
        request.validate_response(&valid).unwrap();
        let mut altered = valid.clone();
        altered.wire.items.swap(0, 1);
        assert!(
            request.validate_response(&altered).is_err(),
            "same UUID across Movie/Series must retain typed order"
        );
        let mut altered = valid.clone();
        altered.wire.stamp.watch_sequence += 1;
        assert!(request.validate_response(&altered).is_err());
        let mut altered = valid.clone();
        altered.wire.items[0].library_id =
            Some(LibraryId(Uuid::from_u128(100)));
        assert!(request.validate_response(&altered).is_err());
        let mut altered = valid.clone();
        altered.wire.items[0].summary = None;
        assert!(request.validate_response(&altered).is_err());
        let mut altered = valid.clone();
        altered.wire.items[0].summary.as_mut().unwrap().synopsis =
            Some("界".repeat(201));
        assert!(request.validate_response(&altered).is_err());
        let mut denied = valid.clone();
        denied.wire.items[0].library_id = None;
        denied.wire.items[0].summary = None;
        request.validate_response(&denied).unwrap();
        let mut expired = request;
        crate::testing::stubs::api::edit_receipt(&mut expired.authority, |a| {
            a.expires_at = chrono::Utc::now() - chrono::Duration::seconds(1)
        });
        assert!(
            expired.validate_response(&valid).is_err(),
            "fresh reply cannot extend original grant"
        );
    }
    #[tokio::test]
    async fn queued_summary_and_capability_reads_cannot_adopt_replacement_login()
     {
        let client = ApiClient::new("http://127.0.0.1:9".into());
        client.set_token(Some(token("old"))).await;
        let summary = client.resolve_media_cards(request());
        let caps = client.card_capabilities();
        client.set_token(Some(token("new"))).await;
        assert!(summary.await.is_err());
        assert!(caps.await.is_err());
    }
    #[tokio::test]
    async fn decoded_summary_fence_rejects_a_replaced_native_session() {
        let client = ApiClient::new("http://127.0.0.1:9".into());
        client.set_token(Some(token("old"))).await;
        let request = request();
        let mut response = response(&request);
        response.session_fence = Some(CardSessionFence {
            lineage: client.capture_native_lineage().unwrap(),
            client: client.clone(),
        });
        request.validate_response(&response).unwrap();
        client.set_token(Some(token("new"))).await;
        assert!(request.validate_response(&response).is_err());
    }
    fn server(
        body: Vec<u8>,
        expected: ResolveMediaCardsRequest,
    ) -> (String, std::thread::JoinHandle<()>) {
        use std::io::{Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let handle = std::thread::spawn(move || {
            let (mut socket, _) = listener.accept().unwrap();
            socket
                .set_read_timeout(Some(Duration::from_secs(10)))
                .unwrap();
            let mut bytes = Vec::new();
            let mut buffer = [0; 8192];
            loop {
                let len = socket.read(&mut buffer).unwrap();
                assert!(len > 0);
                bytes.extend_from_slice(&buffer[..len]);
                if let Some(header) =
                    bytes.windows(4).position(|w| w == b"\r\n\r\n")
                {
                    let text = String::from_utf8_lossy(&bytes[..header]);
                    let length = text
                        .lines()
                        .find_map(|line| {
                            line.to_ascii_lowercase()
                                .strip_prefix("content-length:")
                                .and_then(|s| s.trim().parse::<usize>().ok())
                        })
                        .unwrap_or(0);
                    if bytes.len() >= header + 4 + length {
                        assert!(
                            text.starts_with(
                                "POST /api/v1/media/cards:resolve "
                            )
                        );
                        let received: ResolveMediaCardsRequest =
                            serde_json::from_slice(
                                &bytes[header + 4..header + 4 + length],
                            )
                            .unwrap();
                        assert_eq!(received.request_id, expected.request_id);
                        assert_eq!(received.media_ids, expected.media_ids);
                        assert_eq!(received.expected, expected.expected);
                        break;
                    }
                }
            }
            write!(socket, "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len()).unwrap();
            // Oversize rejection may close the socket before the body is written.
            let _ = socket.write_all(&body);
        });
        (url, handle)
    }
    #[tokio::test]
    async fn real_summary_transport_uses_wire_envelope_and_finite_payload_ceiling()
     {
        for oversized in [false, true] {
            let request = request();
            let mut reply = response(&request).wire;
            if oversized {
                reply.items[0].summary.as_mut().unwrap().title =
                    "x".repeat(MEDIA_CARDS_MAX_RESPONSE_BYTES);
            }
            let body = serde_json::to_vec(
                &ferrex_core::api::types::ApiResponse::success(reply),
            )
            .unwrap();
            let (url, handle) = server(body, request.wire.clone());
            let client = ApiClient::new(url);
            client.set_token(Some(token("fixture"))).await;
            let result = client.resolve_media_cards(request.clone()).await;
            if oversized {
                assert!(result.is_err());
            } else {
                let reply = result.unwrap();
                request.validate_response(&reply).unwrap();
                assert!(reply.session_fence.is_some());
            }
            handle.join().unwrap();
        }
    }
}
