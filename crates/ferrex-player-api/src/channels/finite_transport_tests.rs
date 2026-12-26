use super::*;
use ferrex_core::{
    api::types::{
        ApiResponse,
        collections::{CollectionId, CollectionKind},
    },
    player_prelude::AuthToken,
};
use ferrex_model::{LibraryId, MediaID, MovieID};
use serde_json::{Value, json};
use std::{collections::BTreeMap, future::Future, time::Duration};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use uuid::Uuid;

struct Exchange {
    method: &'static str,
    path: String,
    query: BTreeMap<String, String>,
    request: Option<Value>,
    response: Value,
}

impl Exchange {
    fn read(path: &str, response: impl serde::Serialize) -> Self {
        Self {
            method: "GET",
            path: path.into(),
            query: BTreeMap::new(),
            request: None,
            response: serde_json::to_value(response).unwrap(),
        }
    }
    fn write(
        method: &'static str,
        path: &str,
        request: impl serde::Serialize,
        response: impl serde::Serialize,
    ) -> Self {
        Self {
            method,
            path: path.into(),
            query: BTreeMap::new(),
            request: Some(serde_json::to_value(request).unwrap()),
            response: serde_json::to_value(response).unwrap(),
        }
    }
    fn collection(mut self) -> Self {
        self.query
            .insert("collection_source_version".into(), "1".into());
        self
    }
    fn personal(mut self) -> Self {
        self.query
            .insert("personal_channels_version".into(), "1".into());
        self
    }
}

async fn bounded<T>(future: impl Future<Output = T>) -> T {
    tokio::time::timeout(Duration::from_secs(8), future)
        .await
        .expect("bounded finite-channel exchange")
}

// The fixture implements the observed admission rule: a missing/wrong version
// gets the server's rejection, rather than a conveniently successful empty list.
async fn fixture(
    exchanges: Vec<Exchange>,
) -> (ApiClient, tokio::task::JoinHandle<usize>) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let server = tokio::spawn(async move {
        bounded(async move {
            let count = exchanges.len();
            for exchange in exchanges {
                let (mut stream, _) = listener.accept().await.unwrap();
                let mut bytes = Vec::new();
                let end = loop {
                    let mut chunk = [0; 4096];
                    let n = stream.read(&mut chunk).await.unwrap();
                    assert!(n > 0 && bytes.len() + n <= 65_536);
                    bytes.extend_from_slice(&chunk[..n]);
                    if let Some(end) = bytes.windows(4).position(|v| v == b"\r\n\r\n") {
                        let headers = String::from_utf8_lossy(&bytes[..end]);
                        let length = headers.lines().find_map(|line| line.to_ascii_lowercase()
                            .strip_prefix("content-length:").map(|v| v.trim().parse::<usize>().unwrap())).unwrap_or(0);
                        if bytes.len() == end + 4 + length { break end + 4; }
                    }
                };
                let headers = String::from_utf8_lossy(&bytes[..end]);
                let mut line = headers.lines().next().unwrap().split_whitespace();
                assert_eq!(line.next(), Some(exchange.method));
                let target = reqwest::Url::parse(&format!("http://fixture{}", line.next().unwrap())).unwrap();
                assert_eq!(target.path(), exchange.path);
                assert!(headers.lines().any(|h| h.to_ascii_lowercase() == "authorization: bearer fixture-access"));
                let request = (!bytes[end..].is_empty()).then(|| serde_json::from_slice::<Value>(&bytes[end..]).unwrap());
                assert_eq!(request, exchange.request, "original command and expected revisions must be unchanged");
                let query = target.query_pairs().into_owned().collect::<BTreeMap<_, _>>();
                let (status, body) = if query == exchange.query {
                    (200, serde_json::to_string(&ApiResponse::success(exchange.response)).unwrap())
                } else {
                    (409, json!({"error":{"code":"channel_source_upgrade_required","status":409,"delivery":"rejected"}}).to_string())
                };
                stream.write_all(format!("HTTP/1.1 {status} Fixture\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).as_bytes()).await.unwrap();
            }
            count
        }).await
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
    (client, server)
}

fn definition() -> ChannelDefinition {
    let library = LibraryId(Uuid::from_u128(21));
    let collection = CollectionId(Uuid::from_u128(51));
    let entries = [(102, "Beta"), (101, "Alpha")]
        .into_iter()
        .map(|(id, title)| ChannelEntry {
            occurrence_id: Uuid::from_u128(id + 1000),
            media_id: MediaID::Movie(MovieID(Uuid::from_u128(id))),
            title: title.into(),
            duration_ms: Some(60_000),
            resume_position_ms: 0,
            source_media_id: MediaID::Movie(MovieID(Uuid::from_u128(id))),
            locked: false,
        })
        .collect();
    ChannelDefinition {
        id: Uuid::from_u128(9),
        schema_version: 1,
        revision: 1,
        archived: false,
        collection_source_state: Some(CollectionSourceState::Available),
        preview: ChannelPreview {
            preview_id: Uuid::from_u128(8),
            schema_version: 1,
            expires_at: i64::MAX,
            content_hash: "fixture-preview".into(),
            warnings: vec![],
            authoring_provenance: None,
            entries,
            request: ChannelPreviewRequest {
                title: "Saved source".into(),
                library_id: library,
                additional_library_ids: vec![],
                source: ChannelSource::Collection {
                    collection_id: collection,
                },
                policy: ChannelPolicy::default(),
            },
            collection_source: Some(CollectionSourceEvidence {
                version: 1,
                server_id: Uuid::from_u128(901),
                owner_id: Uuid::from_u128(902),
                collection_id: collection,
                definition_revision: 7,
                kind: CollectionKind::Manual,
                rule_hash: None,
                published_revision: None,
                policy_revision: 3,
                corpus_revision: 8,
                libraries: vec![library],
                logical_count: 2,
                logical_hash: "fixture-logical".into(),
                expanded_count: 2,
                expansion_hash: "fixture-expanded".into(),
                programming_hash: "fixture-programming".into(),
                expansion_version: 1,
                complete: true,
                evaluated_at: 42,
            }),
        },
    }
}

fn finite_session() -> ChannelSession {
    let d = definition();
    ChannelSession {
        id: Uuid::from_u128(500),
        channel_id: d.id,
        revision: 2,
        lineup: ChannelLineup {
            id: Uuid::from_u128(600),
            definition_revision: d.revision,
            content_hash: "fixture-lineup".into(),
            entries: d.preview.entries,
        },
        cursor: 0,
        has_started: false,
        position_ms: 0,
        duration_ms: Some(60_000),
        status: ChannelSessionStatus::Paused,
        ticket: None,
        last_engine_generation: None,
        last_event_sequence: None,
    }
}

fn manual_definition() -> ChannelDefinition {
    let mut d = definition();
    d.preview.collection_source = None;
    d.collection_source_state = None;
    d.preview.request.source = ChannelSource::Manual {
        media_ids: d
            .preview
            .entries
            .iter()
            .map(|entry| entry.media_id.clone())
            .collect(),
    };
    d
}

fn channel_idea() -> builder::ChannelBuildRequest {
    builder::ChannelBuildRequest {
        request_id: Uuid::new_v4(),
        prompt: "A movie night".into(),
        answers: vec![],
        use_defaults: false,
    }
}

#[tokio::test]
async fn channel_builder_one_authenticated_post_is_bound_to_its_request() {
    for stale in [false, true] {
        let mut caps = modern_capabilities();
        caps.builder_version = Some(1);
        let request = channel_idea();
        let answer = builder::ChannelBuildResponse {
            request_id: if stale {
                Uuid::new_v4()
            } else {
                request.request_id
            },
            suggestion: builder::ChannelSuggestion::Question {
                question: "How should the night end?".into(),
                choices: vec![
                    "Stop after a few movies".into(),
                    "Keep playing".into(),
                ],
            },
        };
        let (client, server) = fixture(vec![
            Exchange::read("/api/v1/channels/capabilities", &caps),
            Exchange::write(
                "POST",
                "/api/v1/channels/build",
                &request,
                &answer,
            ),
        ])
        .await;
        let api = client.personal_channel_api().unwrap();
        let result = bounded(api.build_channel(&request)).await;
        if stale {
            assert_eq!(result.unwrap_err().code, PersonalChannelCode::Protocol);
        } else {
            assert_eq!(result.unwrap(), answer);
        }
        assert_eq!(bounded(server).await.unwrap(), 2);
    }
}

#[tokio::test]
async fn channel_builder_never_sends_ideas_to_an_unsupported_server() {
    for version in [None, Some(2)] {
        let mut caps = modern_capabilities();
        caps.builder_version = version;
        let (client, server) = fixture(vec![Exchange::read(
            "/api/v1/channels/capabilities",
            &caps,
        )])
        .await;
        let api = client.personal_channel_api().unwrap();
        let mut request = channel_idea();
        request.prompt.clear();
        assert_eq!(
            bounded(api.build_channel(&request)).await.unwrap_err().code,
            PersonalChannelCode::Protocol
        );
        let result = bounded(api.build_channel(&channel_idea())).await;
        assert_eq!(result.unwrap_err().code, PersonalChannelCode::Unsupported);
        assert_eq!(bounded(server).await.unwrap(), 1);
    }
}

fn modern_capabilities() -> ChannelCapabilities {
    ChannelCapabilities {
        collection_source: Some(CollectionSourceCapability::default()),
        personal_channels: Some(PersonalChannelsCapability {
            version: 1,
            definition_schema_version: 2,
            session_schema_version: 2,
            source_orders: vec![SourceOrder::Ordered],
            turn_lengths: vec!["one_item".into()],
            collection_processing: vec![CollectionProcessing::AfterEpisode],
            progress_policies: vec![ChannelProgressPolicy::Ordinary],
            independent_start: vec![IndependentStart::Beginning],
            caught_up: vec![CaughtUpBehavior::Wait],
            follow: true,
            identified_ordinary_viewings: true,
            manual_watch_commands: true,
            bulk_watch_commands: true,
            undo: true,
            max_sources: 50,
            max_turn_items: 50,
            max_forecast_items: 50,
            refresh_after_ms: 30_000,
        }),
        ..Default::default()
    }
}

#[tokio::test]
async fn finite_list_negotiates_collection_source_and_preserves_finite_documents()
 {
    let expected = vec![definition()];
    let (client, server) = fixture(vec![
        Exchange::read("/api/v1/channels", &expected).collection(),
    ])
    .await;
    assert_eq!(bounded(client.list_channels()).await.unwrap(), expected);
    assert_eq!(bounded(server).await.unwrap(), 1);
}

#[tokio::test]
async fn finite_save_update_negotiate_without_changing_original_commands() {
    let save = SaveChannelRequest {
        preview_id: Uuid::from_u128(8),
        command_id: Uuid::from_u128(301),
    };
    let update = UpdateChannelRequest {
        preview_id: Uuid::from_u128(18),
        command_id: Uuid::from_u128(302),
        expected_revision: 1,
    };
    let first = definition();
    let mut second = first.clone();
    second.revision = 2;
    second.preview.preview_id = update.preview_id;
    let (client, server) = fixture(vec![
        Exchange::write("POST", "/api/v1/channels", &save, &first).collection(),
        Exchange::write(
            "PUT",
            &format!("/api/v1/channels/{}", first.id),
            &update,
            &second,
        )
        .collection(),
    ])
    .await;
    assert_eq!(bounded(client.save_channel(&save)).await.unwrap(), first);
    assert_eq!(
        bounded(client.update_channel(first.id, &update))
            .await
            .unwrap(),
        second
    );
    assert_eq!(bounded(server).await.unwrap(), 2);
}

#[tokio::test]
async fn collection_preview_uses_the_strict_collection_route_and_dto() {
    let d = definition();
    let collection_id =
        d.preview.collection_source.as_ref().unwrap().collection_id;
    let request = CollectionChannelPreviewRequest {
        title: d.preview.request.title.clone(),
        collection_id,
        policy: d.preview.request.policy.clone(),
    };
    let (client, server) = fixture(vec![
        Exchange::write(
            "POST",
            "/api/v1/channels/collection-preview",
            request,
            &d.preview,
        )
        .collection(),
    ])
    .await;
    assert_eq!(
        bounded(client.preview_channel(&d.preview.request))
            .await
            .unwrap(),
        d.preview
    );
    assert_eq!(bounded(server).await.unwrap(), 1);
}

#[tokio::test]
async fn manual_preview_retains_its_existing_request_and_route() {
    let d = manual_definition();
    let (client, server) = fixture(vec![Exchange::write(
        "POST",
        "/api/v1/channels/preview",
        &d.preview.request,
        &d.preview,
    )])
    .await;
    assert_eq!(
        bounded(client.preview_channel(&d.preview.request))
            .await
            .unwrap(),
        d.preview
    );
    assert_eq!(bounded(server).await.unwrap(), 1);
}

#[tokio::test]
async fn finite_mode_preserves_authoritative_mode_and_unwraps_only_finite_sessions()
 {
    let finite = finite_session();
    let personal = PersonalChannelSessionV2 {
        id: Uuid::from_u128(800),
        channel_id: Uuid::from_u128(801),
        schema_version: 2,
        revision: 0,
        definition_revision: 1,
        scheduler_revision: 0,
        status: PersonalSessionStatus::Paused,
        round: RoundState {
            round_id: Uuid::from_u128(802),
            number: 0,
            source_ids: vec![],
            next_index: 0,
            visited_source_ids: vec![],
        },
        previous_item: None,
        next_item: None,
        item_replay: false,
        current_turn: None,
        item_index: 0,
        position_ms: 0,
        duration_ms: None,
        ticket: None,
        source_states: vec![],
        future: Default::default(),
    };
    let mode = ChannelMode {
        revision: 9,
        active_channel_id: Some(personal.channel_id),
        device_id: Some(Uuid::from_u128(77)),
        generation: 41,
    };
    let negotiated = NegotiatedChannelModeResponse {
        mode: mode.clone(),
        sessions: vec![
            ChannelSessionDocument::Personal(personal),
            ChannelSessionDocument::Finite(finite.clone()),
        ],
    };
    let (client, server) = fixture(vec![
        Exchange::read("/api/v1/channels/capabilities", modern_capabilities()),
        Exchange::read("/api/v1/channel-mode", negotiated)
            .collection()
            .personal(),
    ])
    .await;
    assert_eq!(
        bounded(client.channel_mode()).await.unwrap(),
        ChannelModeResponse {
            mode,
            sessions: vec![finite]
        }
    );
    assert_eq!(bounded(server).await.unwrap(), 2);
}

#[tokio::test]
async fn absent_personal_capability_keeps_the_legacy_finite_mode_dto() {
    let expected = ChannelModeResponse {
        mode: Default::default(),
        sessions: vec![finite_session()],
    };
    let (client, server) = fixture(vec![
        Exchange::read(
            "/api/v1/channels/capabilities",
            ChannelCapabilities::default(),
        ),
        Exchange::read("/api/v1/channel-mode", &expected),
    ])
    .await;
    assert_eq!(bounded(client.channel_mode()).await.unwrap(), expected);
    assert_eq!(bounded(server).await.unwrap(), 2);
}

#[tokio::test]
async fn qualified_archive_validates_its_receipt_then_reads_the_same_definition()
 {
    let mut d = definition();
    d.revision = 2;
    d.archived = true;
    let request = ArchiveChannelRequest {
        expected_revision: 1,
        archived: true,
    };
    let receipt = CollectionChannelArchiveReceipt {
        channel_id: d.id,
        revision: 2,
        archived: true,
    };
    let (client, server) = fixture(vec![
        Exchange::read("/api/v1/channels/capabilities", modern_capabilities()),
        Exchange::write(
            "POST",
            &format!("/api/v1/channels/{}/archive", d.id),
            &request,
            receipt,
        )
        .collection(),
        Exchange::read(&format!("/api/v1/channels/{}", d.id), &d).collection(),
    ])
    .await;
    assert_eq!(
        bounded(client.archive_channel(d.id, &request))
            .await
            .unwrap(),
        d
    );
    assert_eq!(
        bounded(server).await.unwrap(),
        3,
        "exactly one archive write"
    );
}

#[tokio::test]
async fn archive_rejects_a_different_acknowledgement_or_stale_readback() {
    for wrong_receipt in [true, false] {
        let d = definition();
        let request = ArchiveChannelRequest {
            expected_revision: 1,
            archived: true,
        };
        let receipt = CollectionChannelArchiveReceipt {
            channel_id: if wrong_receipt {
                Uuid::from_u128(999)
            } else {
                d.id
            },
            revision: 2,
            archived: true,
        };
        let mut exchanges = vec![
            Exchange::read(
                "/api/v1/channels/capabilities",
                modern_capabilities(),
            ),
            Exchange::write(
                "POST",
                &format!("/api/v1/channels/{}/archive", d.id),
                &request,
                receipt,
            )
            .collection(),
        ];
        if !wrong_receipt {
            exchanges.push(
                Exchange::read(&format!("/api/v1/channels/{}", d.id), &d)
                    .collection(),
            );
        }
        let (client, server) = fixture(exchanges).await;
        let error = bounded(client.archive_channel(d.id, &request))
            .await
            .unwrap_err();
        assert!(error.to_string().contains(if wrong_receipt {
            "acknowledgement"
        } else {
            "readback"
        }));
        assert_eq!(
            bounded(server).await.unwrap(),
            if wrong_receipt { 2 } else { 3 }
        );
    }
}

#[tokio::test]
async fn absent_collection_capability_keeps_the_legacy_archive_response() {
    let mut d = manual_definition();
    d.revision = 2;
    d.archived = true;
    let request = ArchiveChannelRequest {
        expected_revision: 1,
        archived: true,
    };
    let (client, server) = fixture(vec![
        Exchange::read(
            "/api/v1/channels/capabilities",
            ChannelCapabilities::default(),
        ),
        Exchange::write(
            "POST",
            &format!("/api/v1/channels/{}/archive", d.id),
            &request,
            &d,
        ),
    ])
    .await;
    assert_eq!(
        bounded(client.archive_channel(d.id, &request))
            .await
            .unwrap(),
        d
    );
    assert_eq!(bounded(server).await.unwrap(), 2);
}

#[tokio::test]
async fn unsupported_capabilities_are_not_downgraded_or_used_to_dispatch_archive()
 {
    for personal in [false, true] {
        let mut capabilities = modern_capabilities();
        if personal {
            capabilities.personal_channels.as_mut().unwrap().version = 2;
        } else {
            capabilities.collection_source.as_mut().unwrap().version = 2;
        }
        let (client, server) = fixture(vec![Exchange::read(
            "/api/v1/channels/capabilities",
            capabilities,
        )])
        .await;
        let error = if personal {
            bounded(client.channel_mode()).await.unwrap_err()
        } else {
            bounded(client.archive_channel(
                Uuid::from_u128(9),
                &ArchiveChannelRequest {
                    expected_revision: 1,
                    archived: true,
                },
            ))
            .await
            .unwrap_err()
        };
        assert!(error.to_string().contains("unsupported"));
        assert_eq!(
            bounded(server).await.unwrap(),
            1,
            "no guessed protocol or archive dispatch"
        );
    }
}

#[tokio::test]
async fn finite_command_keeps_original_identity_and_body_with_collection_negotiation()
 {
    let request = ChannelCommandRequest {
        command_id: Uuid::from_u128(301),
        expected_mode_revision: 9,
        expected_session_revision: Some(2),
        expected_definition_revision: Some(1),
        device_id: Uuid::from_u128(77),
        command: ChannelCommand::Start {
            channel_id: Uuid::from_u128(9),
        },
    };
    let response = ChannelCommandResponse {
        mode: ChannelMode {
            revision: 10,
            active_channel_id: Some(Uuid::from_u128(9)),
            device_id: Some(request.device_id),
            generation: 42,
        },
        session: Some(finite_session()),
        directive: None,
    };
    let (client, server) = fixture(vec![
        Exchange::write(
            "POST",
            "/api/v1/channel-mode/commands",
            &request,
            &response,
        )
        .collection(),
    ])
    .await;
    assert_eq!(
        bounded(client.channel_command(&request)).await.unwrap(),
        response
    );
    assert_eq!(bounded(server).await.unwrap(), 1);
}

#[tokio::test]
async fn bulk_watch_preview_and_retry_keep_scope_count_id_and_body() {
    use ferrex_core::domain::watch::*;
    let scope = BulkWatchScope::Season {
        id: Uuid::from_u128(70),
    };
    let preview = BulkWatchPreviewRequest {
        version: 1,
        watched: false,
        scope: scope.clone(),
    };
    let request = BulkWatchRequest {
        version: 1,
        command_id: Uuid::from_u128(71),
        watched: false,
        scope,
        expected_resolved: Some(18),
    };
    let receipt = BulkWatchResponse {
        resolved: 18,
        changed: 14,
        unchanged: 4,
        ordinary_watch_revision: 90,
    };
    let (client, server) = fixture(vec![
        Exchange::write(
            "POST",
            "/api/v1/watch/bulk/preview",
            &preview,
            &receipt,
        ),
        Exchange::write("POST", "/api/v1/watch/bulk", &request, &receipt)
            .personal()
            .collection(),
        Exchange::write("POST", "/api/v1/watch/bulk", &request, &receipt)
            .personal()
            .collection(),
    ])
    .await;
    let api = client.personal_channel_api().unwrap();
    assert_eq!(
        bounded(api.preview_bulk_watch(&preview)).await.unwrap(),
        receipt
    );
    let prepared = api.prepare_bulk_watch(&request).unwrap();
    let body = prepared.body().to_vec();
    assert_eq!(
        serde_json::from_slice::<BulkWatchRequest>(&body).unwrap(),
        request
    );
    assert_eq!(bounded(api.execute(&prepared)).await.unwrap(), receipt);
    assert_eq!(bounded(api.execute(&prepared)).await.unwrap(), receipt);
    assert_eq!(prepared.body(), body);
    assert_eq!(bounded(server).await.unwrap(), 3);
}
