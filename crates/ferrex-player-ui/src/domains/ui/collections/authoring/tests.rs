use super::*;
use ferrex_core::{
    domain::content_access::ContentAccessSnapshot,
    player_prelude::AuthToken,
    query::types::{MediaFilters, SortCriteria},
};
use ferrex_player_api::{ApiClient, collection_authoring::*};
use serde_json::{Value, json};
use std::{
    io::{Read, Write},
    net::TcpListener,
    thread,
    time::{Duration, Instant},
};
const ACCOUNT: Uuid = Uuid::from_u128(1);
const SERVER: Uuid = Uuid::from_u128(2);
fn fixture(
    enabled: bool,
    last: Option<Option<(u16, Value)>>,
) -> (String, thread::JoinHandle<Vec<String>>) {
    fixture_many(enabled, last.into_iter().collect())
}
fn fixture_many(
    enabled: bool,
    last: Vec<Option<(u16, Value)>>,
) -> (String, thread::JoinHandle<Vec<String>>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let now = chrono::Utc::now();
    let identity = ContentAccessSnapshot {
        account_id: ACCOUNT,
        server_id: SERVER,
        policy_revision: 1,
        corpus_revision: 2,
        permitted_library_ids: vec![],
        verified_at: now,
        expires_at: now + chrono::Duration::hours(1),
    };
    let capabilities = json!({"schema_version":1,"browse_query_v1":enabled,"atomic_edit_v1":false,"live_order_v1":false,"supported_media_types":[],"supported_sorts":[],"supported_search_modes":[],"max_query_members":100,"max_batch_edits":0});
    let mut replies = vec![
        Some((200, json!({"status":"success","data":identity}))),
        Some((200, json!({"status":"success","data":capabilities}))),
    ];
    replies.extend(last);
    let join = thread::spawn(move || {
        let mut requests = Vec::new();
        for reply in replies {
            let deadline = Instant::now() + Duration::from_secs(8);
            let mut stream = loop {
                match listener.accept() {
                    Ok((stream, _)) => break stream,
                    Err(error)
                        if error.kind() == std::io::ErrorKind::WouldBlock
                            && Instant::now() < deadline =>
                    {
                        thread::sleep(Duration::from_millis(5))
                    }
                    Err(error) => panic!("fixture accept failed: {error}"),
                }
            };
            stream
                .set_read_timeout(Some(Duration::from_secs(5)))
                .unwrap();
            let mut bytes = Vec::new();
            loop {
                let mut buf = [0; 4096];
                let count = stream.read(&mut buf).unwrap();
                assert!(count > 0);
                bytes.extend_from_slice(&buf[..count]);
                if let Some(end) =
                    bytes.windows(4).position(|w| w == b"\r\n\r\n")
                {
                    let header = String::from_utf8_lossy(&bytes[..end]);
                    let length = header
                        .lines()
                        .find_map(|line| {
                            line.to_lowercase()
                                .strip_prefix("content-length:")
                                .and_then(|v| v.trim().parse::<usize>().ok())
                        })
                        .unwrap_or(0);
                    if bytes.len() >= end + 4 + length {
                        break;
                    }
                }
            }
            requests.push(String::from_utf8(bytes).unwrap());
            if let Some((status, value)) = reply {
                let body = value.to_string();
                write!(stream,"HTTP/1.1 {status} Test\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",body.len()).unwrap();
            }
        }
        requests
    });
    (url, join)
}
async fn client(url: String) -> ApiClient {
    let client = ApiClient::new(url);
    client
        .set_token(Some(AuthToken {
            access_token: "fixture".into(),
            refresh_token: "fixture".into(),
            expires_in: 3600,
            session_id: None,
            device_session_id: None,
            user_id: None,
            scope: Default::default(),
        }))
        .await;
    client
}
fn request(
    session: &CollectionAuthoringSession,
) -> CreateBrowseCollectionRequest {
    CreateBrowseCollectionRequest {
        schema_version: 1,
        operation_id: Uuid::from_u128(3),
        title: "Applied query".into(),
        input: BrowseCollectionInput::Expression {
            query: CollectionBrowseQuery {
                filters: MediaFilters::default(),
                search: None,
                expression: None,
                sort: SortCriteria::default(),
            },
        },
        expected_observation: BrowseCollectionObservation {
            query_hash: "query".into(),
            authority: session.authority().clone(),
            ordered_membership_hash: "ordered".into(),
            member_count: 2,
        },
    }
}

#[tokio::test]
async fn lost_reply_survives_restart_as_one_exact_operation() {
    let (url, http) = fixture(true, Some(None));
    let client = client(url).await;
    let session = client
        .collection_authoring_session(ACCOUNT, SERVER)
        .await
        .unwrap();
    let prepared = session.prepare_create(request(&session)).unwrap();
    let intent = prepared.stored_intent().unwrap();
    let root = tempfile::tempdir().unwrap();
    let scope = Scope::of(&intent);
    let journal = Journal::at(root.path().into(), scope.clone()).unwrap();
    let result = submit_to(journal, prepared, intent.clone()).await.unwrap();
    assert!(matches!(result.result, WriteResult::Unknown(_)));
    let requests = http.join().unwrap();
    assert_eq!(requests.len(), 3);
    assert!(requests[2].starts_with("POST /api/v1/collections/browse "));
    assert_eq!(
        requests[2].split_once("\r\n\r\n").unwrap().1.as_bytes(),
        intent.request_bytes()
    );
    let reopened = Journal::at(root.path().into(), scope).unwrap();
    let records = reopened.records().unwrap();
    assert_eq!(records.len(), 1);
    assert_eq!(records[0].intent, intent);
    assert!(matches!(records[0].phase, Phase::Dispatching));
}
#[tokio::test]
async fn filesystem_failure_prevents_submit_and_account_switch_cannot_retarget_it()
 {
    let (url, http) = fixture(true, None);
    let client = client(url).await;
    let session = client
        .collection_authoring_session(ACCOUNT, SERVER)
        .await
        .unwrap();
    let root = tempfile::tempdir().unwrap();
    let storage = root.path().join("storage");
    let prepared = session.prepare_create(request(&session)).unwrap();
    let intent = prepared.stored_intent().unwrap();
    let journal = Journal::at(storage.clone(), Scope::of(&intent)).unwrap();
    std::fs::remove_dir_all(&storage).unwrap();
    std::fs::write(&storage, b"blocked").unwrap();
    let original_request = request(&session);
    let BrowseCollectionInput::Expression { query } = original_request.input
    else {
        unreachable!()
    };
    let preview = BrowseCollectionPreview {
        schema_version: 1,
        normalized_query: query,
        observation: original_request.expected_observation,
        complete: true,
        sample: vec![],
        warnings: vec![],
    };
    let submitting = super::super::state::BrowseSavePhase::Submitting {
        session: session.clone(),
        operation_id: intent.operation_id(),
        intent: intent.clone(),
        preview: Some(preview.clone()),
    };
    let failure = submit_to(journal, prepared, intent.clone())
        .await
        .unwrap_err();
    assert!(matches!(failure, SubmitFailure::NotDispatched(_)));
    let (retry, error) = completed_browse_phase(
        &submitting,
        intent.operation_id(),
        Err(failure),
    )
    .unwrap();
    assert!(error.is_some());
    let super::super::state::BrowseSavePhase::Ready {
        preview: retained, ..
    } = retry
    else {
        panic!("pre-journal failure must remain retryable, not unknown")
    };
    assert_eq!(retained.observation, preview.observation);
    assert_eq!(
        serde_json::to_value(retained.normalized_query).unwrap(),
        serde_json::to_value(preview.normalized_query).unwrap()
    );
    std::fs::remove_file(&storage).unwrap();
    let prepared = session.prepare_create(request(&session)).unwrap();
    let intent = prepared.stored_intent().unwrap();
    let scope = Scope::of(&intent);
    let journal = Journal::at(storage.clone(), scope.clone()).unwrap();
    client.set_token(None).await;
    let outcome = submit_to(journal, prepared, intent.clone()).await.unwrap();
    assert_eq!(outcome.scope, scope);
    assert!(matches!(outcome.result, WriteResult::Rejected(_)));
    let reopened = Journal::at(storage, scope).unwrap();
    assert_eq!(reopened.records().unwrap()[0].intent, intent);
    assert_eq!(
        http.join().unwrap().len(),
        2,
        "only qualification reads; no POST"
    );
}

#[tokio::test]
async fn explicit_retry_checks_receipt_then_reuses_exact_bytes_and_never_recreates_deleted_result()
 {
    let root = tempfile::tempdir().unwrap();
    // Temporary XDG mutation is deliberately avoided: exercise the same consumed
    // lifecycle with an explicitly scoped real journal below.
    let expected = CreateBrowseCollectionRequest {
        schema_version: 1,
        operation_id: Uuid::from_u128(3),
        title: "Applied query".into(),
        input: BrowseCollectionInput::Expression {
            query: CollectionBrowseQuery {
                filters: MediaFilters::default(),
                search: None,
                expression: None,
                sort: SortCriteria::default(),
            },
        },
        expected_observation: BrowseCollectionObservation {
            query_hash: "query".into(),
            authority: CollectionAuthoringAuthority {
                server_id: SERVER,
                policy_revision: 1,
                corpus_revision: 2,
            },
            ordered_membership_hash: "ordered".into(),
            member_count: 2,
        },
    };
    let hash = ferrex_core::application::lab_selection::canonical_hash(&(
        "create_browse",
        &expected,
    ))
    .unwrap();
    let mut receipt = json!({"schema_version":1,"operation_id":expected.operation_id,"payload_hash":hash,"collection_id":Uuid::new_v4(),"base_revision":null,"result_revision":1,"definition_hash":"definition","membership_hash":"members","member_count":2,"outcomes":[],"available":true,"replayed":false});
    let saved = receipt.clone();
    receipt["available"] = json!(false);
    receipt["replayed"] = json!(true);
    let (url, http) = fixture_many(
        true,
        vec![
            None,
            Some((404, json!({"error":"missing"}))),
            Some((200, json!({"status":"success","data":saved}))),
            Some((200, json!({"status":"success","data":receipt}))),
        ],
    );
    let client = client(url).await;
    let session = client
        .collection_authoring_session(ACCOUNT, SERVER)
        .await
        .unwrap();
    let prepared = session.prepare_create(expected).unwrap();
    let intent = prepared.stored_intent().unwrap();
    let scope = Scope::of(&intent);
    let journal = Journal::at(root.path().into(), scope.clone()).unwrap();
    assert!(matches!(
        submit_to(journal, prepared, intent.clone())
            .await
            .unwrap()
            .result,
        WriteResult::Unknown(_)
    ));
    let journal = Journal::at(root.path().into(), scope.clone()).unwrap();
    let saved = retry_original_in(journal, session.clone(), intent.clone())
        .await
        .unwrap();
    assert!(matches!(saved.result, WriteResult::Saved(_)));
    let journal = Journal::at(root.path().into(), scope).unwrap();
    let deleted = retry_original_in(journal, session, intent.clone())
        .await
        .unwrap();
    assert!(matches!(deleted.result,WriteResult::Saved(r) if !r.available));
    let requests = http.join().unwrap();
    assert_eq!(requests.len(), 6);
    assert!(
        requests[3]
            .starts_with("GET /api/v1/collections/authoring-operations/")
            || requests[3]
                .starts_with("GET /api/v1/collections/authoring-operations/")
    );
    assert_eq!(
        requests[2].split_once("\r\n\r\n").unwrap().1.as_bytes(),
        intent.request_bytes()
    );
    assert_eq!(
        requests[4].split_once("\r\n\r\n").unwrap().1.as_bytes(),
        intent.request_bytes()
    );
    assert!(
        requests[5].starts_with("GET "),
        "deleted receipt must not trigger POST"
    );
}

/// Production naming widgets under the same modal style as the shell. The
/// fixture qualifies a session through two GETs and never dispatches a write.
#[tokio::test]
#[ignore = "native renderer; isolated XDG and explicit capture directory required"]
async fn native_browse_naming_component_states() {
    use crate::{
        common::messages::ContentTaskAuthority,
        domains::ui::{
            collections::{
                CollectionsMessage as M,
                state::{BrowseSaveDraft, BrowseSavePhase as P},
            },
            theme,
        },
        state::State,
    };
    use ferrex_player_auth::{AuthenticationFlow, types::AuthenticationMode};
    let output = std::path::PathBuf::from(
        std::env::var_os("FERREX_DESIGN_CAPTURE_DIR")
            .expect("explicit capture directory"),
    );
    std::fs::create_dir_all(&output).unwrap();
    let (url, http) = fixture(true, None);
    let client = client(url.clone()).await;
    let session = client
        .collection_authoring_session(ACCOUNT, SERVER)
        .await
        .unwrap();
    let mut request = request(&session);
    request.title = "Movie night".into();
    if let BrowseCollectionInput::Expression { query } = &mut request.input {
        query.filters.media_type =
            Some(ferrex_core::query::types::MediaTypeFilter::Movie);
        query.filters.genres = vec!["Science fiction".into()];
    }
    let input = request.input.clone();
    let intent = session
        .prepare_create(request.clone())
        .unwrap()
        .stored_intent()
        .unwrap();
    let mut state = State::new(url);
    state.window_size = iced::Size::new(600.0, 500.0);
    state.is_authenticated = true;
    state.domains.auth.state.is_authenticated = true;
    let now = chrono::Utc::now();
    state.domains.auth.state.auth_flow = AuthenticationFlow::Authenticated {
        user: ferrex_core::domain::users::user::User {
            id: ACCOUNT,
            username: "fixture".into(),
            display_name: "Fixture".into(),
            avatar_url: None,
            created_at: now,
            updated_at: now,
            last_login: None,
            is_active: true,
            email: None,
            preferences: Default::default(),
        },
        mode: AuthenticationMode::Online,
    };
    crate::connection::testing::bind(&mut state);
    state.domains.auth.state.user_permissions =
        Some(ferrex_core::domain::users::rbac::UserPermissions {
            user_id: ACCOUNT,
            ..Default::default()
        });
    let authority = ContentTaskAuthority::capture(&state).unwrap();
    let origin =
        crate::domains::ui::collection_save::capture_origin(&state, None)
            .unwrap();
    let preview = BrowseCollectionPreview {
        schema_version: 1,
        normalized_query: match &input {
            BrowseCollectionInput::Expression { query } => query.clone(),
            _ => unreachable!(),
        },
        observation: request.expected_observation.clone(),
        complete: true,
        sample: vec![],
        warnings: vec![],
    };
    super::super::collections_tab_mut(&mut state).browse_save =
        Some(BrowseSaveDraft {
            visible: true,
            authority,
            origin,
            generation: Uuid::new_v4(),
            input: input.clone(),
            title: request.title.clone(),
            error: None,
            phase: P::Ready {
                session: session.clone(),
                preview: preview.clone(),
            },
            result_checked: false,
            checking_result: false,
        });
    iced::advanced::graphics::text::font_system()
        .write()
        .unwrap()
        .load_font(
            include_bytes!(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/../../design/assets/fonts/Inter.ttf"
            ))
            .into(),
        );
    capture_browse_panel(&state, &output.join("01-ready.png"), 0, None, false);
    super::super::collections_tab_mut(&mut state)
        .browse_save
        .as_mut()
        .unwrap()
        .phase = P::Submitting {
        session: session.clone(),
        operation_id: intent.operation_id(),
        intent: intent.clone(),
        preview: Some(preview),
    };
    capture_browse_panel(
        &state,
        &output.join("02-writing.png"),
        0,
        None,
        false,
    );
    super::super::collections_tab_mut(&mut state)
        .browse_save
        .as_mut()
        .unwrap()
        .phase = P::Unknown {
        session,
        operation_id: intent.operation_id(),
        intent: intent.clone(),
    };
    // Before a read check only Close/Check are focusable. Afterwards the
    // third target emits exactly the original Retry.
    capture_browse_panel(
        &state,
        &output.join("03-unknown-before-check.png"),
        1,
        Some(false),
        false,
    );
    super::super::collections_tab_mut(&mut state)
        .browse_save
        .as_mut()
        .unwrap()
        .result_checked = true;
    capture_browse_panel(
        &state,
        &output.join("04-unknown-after-check.png"),
        3,
        Some(true),
        false,
    );
    state.window_size.height = 320.0;
    capture_browse_panel(
        &state,
        &output.join("05-small-height.png"),
        0,
        None,
        false,
    );
    capture_browse_panel(
        &state,
        &output.join("06-small-height-scrolled.png"),
        3,
        Some(true),
        true,
    );
    let _ = update_browse(&mut state, M::CancelBrowseSave);
    assert!(!browse_save_visible(&state));
    let _ = update_browse(
        &mut state,
        M::BeginBrowseSave(BrowseCollectionInput::Expression {
            query: CollectionBrowseQuery {
                filters: MediaFilters::default(),
                search: None,
                expression: None,
                sort: SortCriteria::default(),
            },
        }),
    );
    let retained = super::super::collections_tab(&state)
        .unwrap()
        .browse_save
        .as_ref()
        .unwrap();
    assert!(browse_save_visible(&state));
    assert_eq!(retained.title, "Movie night");
    assert_eq!(
        serde_json::to_value(&retained.input).unwrap(),
        serde_json::to_value(&input).unwrap()
    );
    assert!(
        matches!(&retained.phase,P::Unknown {intent:stored,..} if stored==&intent)
    );
    assert_eq!(
        http.join().unwrap().len(),
        2,
        "component navigation must dispatch no write HTTP"
    );
    std::fs::write(output.join("acceptance.json"),serde_json::to_vec_pretty(&json!({"verified":["production naming/writing/unknown widgets","Retry absent before check and keyboard reachable afterwards","Close/reopen retains exact name/input/operation","small-height wheel scroll exposes full Retry target and real Enter emits its exact intent"],"http":"two qualification GETs; zero writes","limits":["component renderer, not full shell modal focus isolation","no physical input or actual-service write claim"]})).unwrap()).unwrap();
    let _ = theme::MediaServerTheme::theme();
}

fn capture_browse_panel(
    state: &crate::state::State,
    path: &std::path::Path,
    tabs: usize,
    retry: Option<bool>,
    scroll_to_footer: bool,
) {
    use crate::domains::ui::{
        collections::CollectionsMessage as M, messages::UiMessage, theme,
    };
    use iced::{
        advanced::{
            renderer::Headless,
            widget::{Operation, operation::Focusable},
        },
        widget::container,
    };
    use iced_test::{
        Selector,
        core::{clipboard, mouse},
        runtime::{UserInterface, user_interface},
    };
    let size = state.window_size;
    let mut renderer =
        futures::executor::block_on(<iced::Renderer as Headless>::new(
            iced::Font::with_name("Inter"),
            iced::Pixels(16.0),
            None,
        ))
        .unwrap();
    let surfaces = crate::infra::design_tokens::SurfaceTokens::from_sizes(
        &state.domains.ui.state.size_provider,
    );
    let panel = container(super::super::view::browse_save_view(state).unwrap())
        .style(theme::resolved_modal_style(surfaces));
    let element: iced::Element<'_, UiMessage> = container(panel)
        .center_x(size.width)
        .center_y(size.height)
        .into();
    let mut ui = UserInterface::build(
        element,
        size,
        user_interface::Cache::default(),
        &mut renderer,
    );
    if scroll_to_footer {
        ui.update(
            &[iced::Event::Mouse(mouse::Event::WheelScrolled {
                delta: mouse::ScrollDelta::Lines { x: 0.0, y: -8.0 },
            })],
            mouse::Cursor::Available(iced::Point::new(
                size.width / 2.0,
                size.height / 2.0,
            )),
            &mut renderer,
            &mut clipboard::Null,
            &mut vec![],
        );
        let mut operation = Selector::find("Retry original Save");
        ui.operate(
            &renderer,
            &mut iced::advanced::widget::operation::black_box(&mut operation),
        );
        let iced::advanced::widget::operation::Outcome::Some(Some(target)) =
            operation.finish()
        else {
            panic!("Retry target missing after wheel scroll");
        };
        let visible =
            target.visible_bounds().expect("scrolled Retry is visible");
        let bounds = target.bounds();
        // Selector layout bounds precede the scroll translation; compare
        // extents, then check the translated target against the window.
        assert!(
            (visible.width - bounds.width).abs() < 0.1
                && (visible.height - bounds.height).abs() < 0.1
                && visible.y >= 0.0
                && visible.y + visible.height <= size.height,
            "scrolled Retry must be fully visible: {visible:?} vs {bounds:?}"
        );
    }
    if let Some(retry) = retry {
        struct Count(usize);
        impl Operation for Count {
            fn traverse(
                &mut self,
                children: &mut dyn FnMut(&mut dyn Operation),
            ) {
                children(self);
            }
            fn focusable(
                &mut self,
                _: Option<&iced::widget::Id>,
                _: iced::Rectangle,
                _: &mut dyn Focusable,
            ) {
                self.0 += 1;
            }
        }
        let mut count = Count(0);
        ui.operate(&renderer, &mut count);
        assert_eq!(count.0, if retry { 3 } else { 2 });
    }
    for _ in 0..tabs {
        let mut operation: Box<dyn Operation> =
            Box::new(iced::advanced::widget::operation::scope(
                iced::widget::Id::new("collection-browse-modal-content"),
                iced::advanced::widget::operation::focusable::focus_next(),
            ));
        loop {
            ui.operate(&renderer, operation.as_mut());
            match operation.finish() {
                iced::advanced::widget::operation::Outcome::Chain(next) => {
                    operation = next;
                }
                _ => break,
            }
        }
    }
    let mut rgba = vec![];
    for _ in 0..3 {
        ui.update(
            &[iced::Event::Window(iced::window::Event::RedrawRequested(
                std::time::Instant::now(),
            ))],
            mouse::Cursor::Unavailable,
            &mut renderer,
            &mut clipboard::Null,
            &mut vec![],
        );
        ui.draw(
            &mut renderer,
            &theme::MediaServerTheme::theme(),
            &iced::advanced::renderer::Style {
                text_color: iced::Color::from_rgb8(242, 242, 235),
            },
            mouse::Cursor::Unavailable,
        );
        rgba = <iced::Renderer as Headless>::screenshot(
            &mut renderer,
            iced::Size::new(size.width as u32, size.height as u32),
            1.0,
            iced::Color::from_rgb8(10, 17, 23),
        );
    }
    ::image::save_buffer_with_format(
        path,
        &rgba,
        size.width as u32,
        size.height as u32,
        ::image::ColorType::Rgba8,
        ::image::ImageFormat::Png,
    )
    .unwrap();
    if let Some(retry) = retry {
        let key = iced::keyboard::Key::Named(iced::keyboard::key::Named::Enter);
        let mut messages = vec![];
        ui.update(
            &[iced::Event::Keyboard(iced::keyboard::Event::KeyPressed {
                key: key.clone(),
                modified_key: key,
                physical_key: iced::keyboard::key::Physical::Unidentified(
                    iced::keyboard::key::NativeCode::Unidentified,
                ),
                location: iced::keyboard::Location::Standard,
                modifiers: iced::keyboard::Modifiers::empty(),
                text: None,
                repeat: false,
            })],
            mouse::Cursor::Unavailable,
            &mut renderer,
            &mut clipboard::Null,
            &mut messages,
        );
        assert_eq!(messages.len(), 1);
        assert!(
            matches!(
                &messages[0],
                UiMessage::Collections(M::RetryBrowseSaveOriginal)
            ) == retry,
            "wrong focused action: {messages:?}"
        );
        if !retry {
            assert!(matches!(
                &messages[0],
                UiMessage::Collections(M::CancelBrowseSave)
            ));
        }
    }
}
