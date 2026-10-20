use super::*;
use futures::StreamExt;
use iced::{
    Event, Rectangle, Size,
    advanced::{
        renderer::Headless,
        widget::{Id, Operation, operation},
    },
    mouse,
};
use iced_runtime::{Action, UserInterface, user_interface::Cache};

#[derive(Default, Debug)]
struct Inputs {
    query: Option<Rectangle>,
    focused: Vec<Option<Id>>,
}
impl Operation for Inputs {
    fn traverse(&mut self, f: &mut dyn FnMut(&mut dyn Operation)) {
        f(self);
    }
    fn text_input(
        &mut self,
        _: Option<&Id>,
        bounds: Rectangle,
        _: &mut dyn operation::TextInput,
    ) {
        assert!(
            self.query.replace(bounds).is_none(),
            "one production artwork query"
        );
    }
    fn focusable(
        &mut self,
        id: Option<&Id>,
        _: Rectangle,
        state: &mut dyn operation::Focusable,
    ) {
        if state.is_focused() {
            self.focused.push(id.cloned());
        }
    }
}

struct Frame {
    state: Box<State>,
    renderer: iced::Renderer,
    cache: Cache,
}
impl Frame {
    fn editor(&self) -> &Editor {
        self.state.domains.ui.state.artwork.editor.as_ref().unwrap()
    }
    fn inputs(&mut self) -> Inputs {
        let mut ui = UserInterface::build(
            editor_view(&self.state).unwrap(),
            Size::new(1440.0, 836.0),
            std::mem::take(&mut self.cache),
            &mut self.renderer,
        );
        let mut inputs = Inputs::default();
        ui.operate(&self.renderer, &mut inputs);
        self.cache = ui.into_cache();
        inputs
    }
    fn point(&mut self, id: Id) -> iced::Point {
        use iced_test::Selector;
        let mut ui = UserInterface::build(
            editor_view(&self.state).unwrap(),
            Size::new(1440.0, 836.0),
            std::mem::take(&mut self.cache),
            &mut self.renderer,
        );
        let mut finder = id.find();
        ui.operate(&self.renderer, &mut operation::black_box(&mut finder));
        let operation::Outcome::Some(target) = finder.finish() else {
            panic!("visible production control")
        };
        let point = target.unwrap().visible_bounds().unwrap().center();
        self.cache = ui.into_cache();
        point
    }
    fn event(
        &mut self,
        events: Vec<Event>,
        cursor: mouse::Cursor,
    ) -> Vec<Message> {
        let mut ui = UserInterface::build(
            editor_view(&self.state).unwrap(),
            Size::new(1440.0, 836.0),
            std::mem::take(&mut self.cache),
            &mut self.renderer,
        );
        let mut messages = Vec::new();
        ui.update(
            &events,
            cursor,
            &mut self.renderer,
            &mut iced::advanced::clipboard::Null,
            &mut messages,
        );
        self.cache = ui.into_cache();
        messages
            .into_iter()
            .map(|message| match message {
                UiMessage::Artwork(message) => {
                    // Apply the real reducer synchronously. Search futures remain
                    // unpolled; completions below use their actual request tokens.
                    drop(update(&mut self.state, message.clone()));
                    message
                }
                _ => panic!(
                    "unexpected artwork native message: {}",
                    message.name()
                ),
            })
            .collect()
    }
    fn click(&mut self, point: iced::Point) {
        self.event(
            iced_test::simulator::click().collect(),
            mouse::Cursor::Available(point),
        );
    }
    fn tap(
        &mut self,
        key: iced::keyboard::key::Named,
        text: Option<&str>,
    ) -> Vec<Message> {
        self.event(
            iced_test::simulator::tap_key(
                iced::keyboard::Key::Named(key),
                text.map(Into::into),
            )
            .collect(),
            mouse::Cursor::Unavailable,
        )
    }
    fn focus(&mut self, id: Id) {
        let mut ui = UserInterface::build(
            editor_view(&self.state).unwrap(),
            Size::new(1440.0, 836.0),
            std::mem::take(&mut self.cache),
            &mut self.renderer,
        );
        let mut next: Option<Box<dyn Operation>> =
            Some(Box::new(crate::common::input_focus::ensure(
                id,
                crate::common::input_focus::Placement::Preserve,
            )));
        while let Some(mut operation) = next.take() {
            ui.operate(&self.renderer, &mut operation);
            if let operation::Outcome::Chain(chain) = operation.finish() {
                next = Some(chain);
            }
        }
        self.cache = ui.into_cache();
    }
}

// A single read-only capabilities reply creates the same current session used
// by production search admission. Catalog search uses the existing fake API.
pub(super) async fn session(state: &mut State) -> ArtworkSession {
    use std::{
        io::{Read, Write},
        net::TcpListener,
        time::{Duration, Instant},
    };
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let server_id = state.content_access.as_ref().unwrap().server_id;
    let server = std::thread::spawn(move || {
        let deadline = Instant::now() + Duration::from_secs(5);
        let mut stream = loop {
            match listener.accept() {
                Ok((stream, _)) => break stream,
                Err(error)
                    if error.kind() == std::io::ErrorKind::WouldBlock
                        && Instant::now() < deadline =>
                {
                    std::thread::sleep(Duration::from_millis(5))
                }
                Err(error) => panic!("bounded capabilities fixture: {error}"),
            }
        };
        stream
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        let mut request = Vec::new();
        while !request.windows(4).any(|part| part == b"\r\n\r\n") {
            let mut bytes = [0; 2048];
            let count = stream.read(&mut bytes).unwrap();
            assert!(count > 0 && request.len() < 16384);
            request.extend_from_slice(&bytes[..count]);
        }
        assert!(
            request
                .starts_with(b"GET /api/v1/native-capabilities HTTP/1.1\r\n")
        );
        let body = serde_json::json!({"status":"success","data":{"schema_version":1,"server_id":server_id,"artwork":{"version":1,"source_metadata_version":1}}}).to_string();
        write!(stream,"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",body.len()).unwrap();
    });
    state.server_url = url.clone();
    state.companion_api = ferrex_player_api::ApiClient::new(url);
    state
        .companion_api
        .set_token(Some(ferrex_core::player_prelude::AuthToken {
            access_token: "artwork-input-fixture".into(),
            refresh_token: "fixture".into(),
            expires_in: 3600,
            session_id: None,
            device_session_id: None,
            user_id: Some(state.content_access.as_ref().unwrap().account_id),
            scope: Default::default(),
        }))
        .await;
    let session = state.companion_api.artwork_session().await.unwrap();
    server.join().unwrap();
    session
}

#[tokio::test(flavor = "current_thread")]
async fn artwork_native_pointer_query_spaces_keep_thumbnail_and_reject_old_poster_page()
 {
    let (state, collection, _) =
        super::super::super::collections::hydration::tests::fixture(0).await;
    let mut state = Box::new(state);
    let session = session(&mut state).await;
    let editor = search_editor(Entity::Collection(collection.0));
    let visit = editor.visit;
    let base = editor.base.clone();
    state.domains.ui.state.artwork = ArtworkState {
        authority: ContentTaskAuthority::capture(&state),
        generation: Uuid::new_v4(),
        session: Some(session),
        editor: Some(editor),
        ..Default::default()
    };
    let initial = update(&mut state, Message::Opened(visit, Ok(base))).task;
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
    let mut renderer = <iced::Renderer as Headless>::new(
        iced::Font::with_name("Inter"),
        iced::Pixels(16.0),
        None,
    )
    .await
    .unwrap();
    let mut ui = UserInterface::build(
        editor_view(&state).unwrap(),
        Size::new(1440.0, 836.0),
        Cache::default(),
        &mut renderer,
    );
    if let Some(mut stream) = iced_runtime::task::into_stream(initial) {
        while let Some(action) = stream.next().await {
            let Action::Widget(operation) = action else {
                panic!("opening only focuses the existing Poster action")
            };
            let mut next = Some(operation);
            while let Some(mut operation) = next.take() {
                ui.operate(&renderer, &mut operation);
                if let operation::Outcome::Chain(chain) = operation.finish() {
                    next = Some(chain);
                }
            }
        }
    }
    let cache = ui.into_cache();
    let mut frame = Frame {
        state,
        renderer,
        cache,
    };
    assert_eq!(
        frame.inputs().focused,
        vec![Some(Id::from("artwork-Poster"))]
    );
    let point = frame.point(Id::from("artwork-Thumbnail"));
    frame.click(point);
    assert_eq!(frame.editor().variant, Variant::Thumbnail);
    let query = frame.inputs().query.unwrap();
    assert!(
        query.y + query.height < 836.0,
        "actual query is visible before typing"
    );
    frame.click(query.center());
    let focused_before_typing = frame.inputs().focused;
    for c in "Artwork QA Beta".chars() {
        let key = if c == ' ' {
            iced::keyboard::Key::Named(iced::keyboard::key::Named::Space)
        } else {
            iced::keyboard::Key::Character(c.to_string().into())
        };
        let messages = frame.event(
            iced_test::simulator::tap_key(key, Some(c.to_string().into()))
                .collect(),
            mouse::Cursor::Unavailable,
        );
        assert_eq!(
            frame.editor().variant,
            Variant::Thumbnail,
            "typing {c:?} must not activate an old variant: focus={focused_before_typing:?}, messages={messages:?}"
        );
    }
    // Text Enter must not invoke an old action. Pointer and controller focus
    // transfers must still allow deliberate native Space/Enter activation.
    use iced::keyboard::key::Named;
    assert!(frame.tap(Named::Enter, None).is_empty());
    assert_eq!(frame.inputs().focused.len(), 1);
    let point = frame.point(Id::from("artwork-Backdrop"));
    frame.click(point);
    assert_eq!(
        frame.inputs().focused,
        vec![Some(Id::from("artwork-Backdrop"))]
    );
    for key in [Named::Space, Named::Enter] {
        assert!(matches!(
            frame.tap(key, None).as_slice(),
            [Message::Variant(Variant::Backdrop)]
        ));
    }
    frame.focus(Id::from("artwork-Thumbnail"));
    assert!(matches!(
        frame.tap(Named::Enter, None).as_slice(),
        [Message::Variant(Variant::Thumbnail)]
    ));
    let query = frame.inputs().query.unwrap();
    frame.click(iced::Point::new(
        query.x + query.width - 12.0,
        query.center().y,
    ));
    frame.tap(Named::Space, Some(" "));
    assert_eq!(frame.editor().search.query, "Artwork QA Beta ");
    frame.tap(Named::Backspace, None);
    // Touch uses the same existing native focus state and must release an old
    // action before text editing, just as the mouse does.
    frame.focus(Id::from("artwork-Poster"));
    let position =
        iced::Point::new(query.x + query.width - 12.0, query.center().y);
    frame.event(
        vec![
            Event::Touch(iced::touch::Event::FingerPressed {
                id: iced::touch::Finger(1),
                position,
            }),
            Event::Touch(iced::touch::Event::FingerLifted {
                id: iced::touch::Finger(1),
                position,
            }),
        ],
        mouse::Cursor::Available(position),
    );
    assert_eq!(frame.inputs().focused.len(), 1);
    assert!(frame.tap(Named::Enter, None).is_empty());
    // A rapid synthetic touch may select the last word as a double click.
    // Set the native caret explicitly before checking an appended space.
    frame.tap(Named::End, None);
    frame.tap(Named::Space, Some(" "));
    assert_eq!(frame.editor().variant, Variant::Thumbnail);
    assert_eq!(frame.editor().search.query, "Artwork QA Beta ");
    frame.tap(Named::Backspace, None);
    let editor = frame.editor();
    assert_eq!(editor.search.query, "Artwork QA Beta");
    let current = editor.search.request.clone().unwrap();
    assert_eq!(current.variant, Variant::Thumbnail);
    let original_overrides = editor.overrides.clone();
    let mut retired_poster = current.clone();
    retired_poster.id = Uuid::new_v4();
    retired_poster.variant = Variant::Poster;
    let page = || candidates::Page {
        choices: vec![candidates::Choice {
            title: "Artwork QA Beta".into(),
            iid: Uuid::new_v4(),
            category: ArtworkImageCategory::Poster,
        }],
        more: false,
    };
    drop(update(
        &mut frame.state,
        Message::CandidatesLoaded(retired_poster, Ok(page())),
    ));
    let editor = frame.editor();
    assert!(editor.search.choices.is_empty());
    assert_eq!(editor.search.request.as_ref().unwrap().id, current.id);
    drop(update(
        &mut frame.state,
        Message::CandidatesLoaded(current, Ok(page())),
    ));
    let editor = frame.editor();
    assert_eq!(editor.variant, Variant::Thumbnail);
    assert_eq!(editor.search.query, "Artwork QA Beta");
    assert_eq!(editor.search.choices.len(), 1);
    assert_eq!(editor.overrides, original_overrides);
    assert!(editor.command.is_none());
    assert_eq!(
        frame.inputs().focused.len(),
        1,
        "query exclusively owns native focus"
    );
}
