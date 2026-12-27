//! Read-only real-service bootstrap probe. Root executes after source review.
use super::*;
use ferrex_player_ui::domains::ui::{collections, shell_ui::UiShellMessage};
use serde_json::{Value, json};
use sha2::Digest;
use std::{cell::RefCell, rc::Rc};
struct Harness<P> {
    inner: P,
    latest: Rc<RefCell<Value>>,
    events: Rc<RefCell<Vec<Value>>>,
    output: PathBuf,
}
impl<P> Harness<P> {
    fn observe(&self, state: &State, label: &str) {
        let value = json!({"stage":label,"authenticated":state.is_authenticated,"preauth":matches!(state.domains.auth.state.auth_flow,ferrex_player_auth::types::AuthenticationFlow::PreAuthLogin{..}),"grant":state.content_access.as_ref().map(|g|json!({"account_id":g.account_id,"server_id":g.server_id,"policy_revision":g.policy_revision})),"libraries":state.domains.library.state.libraries.len(),"global_error":state.domains.ui.state.error_message,"monitor_denied":state.scan_monitor.denied,"monitor_error":state.scan_monitor.last_error,"scan_eligible":ferrex_player_ui::domains::library::update_handlers::scan_monitor::eligible(state),"active_scans":state.domains.library.state.active_scans.len(),"active_tab":format!("{:?}",state.tab_manager.active_tab_id()),"collections":collections::collections_tab(state).map_or(0,|t|t.summaries.len())});
        *self.latest.borrow_mut() = value.clone();
        self.events.borrow_mut().push(value);
        fs::write(
            self.output.join("bootstrap-states.json"),
            serde_json::to_vec_pretty(&*self.events.borrow()).unwrap(),
        )
        .unwrap();
    }
}
impl<P: Program<State = State, Message = DomainMessage, Theme = Theme>> Program
    for Harness<P>
where
    P::Renderer: 'static,
{
    type State = State;
    type Message = DomainMessage;
    type Theme = Theme;
    type Renderer = P::Renderer;
    type Executor = P::Executor;
    fn name() -> &'static str {
        P::name()
    }
    fn settings(&self) -> iced_test::core::Settings {
        self.inner.settings()
    }
    fn window(&self) -> Option<window::Settings> {
        self.inner.window()
    }
    fn boot(&self) -> (State, iced::Task<DomainMessage>) {
        let r = self.inner.boot();
        self.observe(&r.0, "boot");
        r
    }
    fn update(
        &self,
        state: &mut State,
        message: DomainMessage,
    ) -> iced::Task<DomainMessage> {
        let name = message.name();
        let result = self.inner.update(state, message);
        self.observe(state, name);
        result
    }
    fn view<'a>(
        &self,
        state: &'a State,
        window: window::Id,
    ) -> iced::Element<'a, DomainMessage, Theme, Self::Renderer> {
        self.inner.view(state, window)
    }
    fn subscription(&self, state: &State) -> iced::Subscription<DomainMessage> {
        self.inner.subscription(state)
    }
    fn theme(&self, state: &State, window: window::Id) -> Option<Theme> {
        self.inner.theme(state, window)
    }
    fn style(
        &self,
        state: &State,
        theme: &Theme,
    ) -> iced_test::core::theme::Style {
        self.inner.style(state, theme)
    }
    fn scale_factor(&self, state: &State, window: window::Id) -> f32 {
        self.inner.scale_factor(state, window)
    }
}
fn until<P: Program + 'static>(
    emulator: &mut Emulator<P>,
    program: &P,
    receiver: &mut mpsc::Receiver<Event<P>>,
    latest: &RefCell<Value>,
    label: &str,
    predicate: impl Fn(&Value) -> bool,
) {
    let deadline = Instant::now() + Duration::from_secs(25);
    loop {
        drain_available(emulator, program, receiver, None).unwrap();
        if predicate(&latest.borrow()) {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "035 stage {label}: {}",
            latest.borrow()
        );
        thread::sleep(Duration::from_millis(5));
    }
}
fn capture<
    P: Program<State = State, Message = DomainMessage, Theme = Theme> + 'static,
>(
    emulator: &Emulator<Harness<P>>,
    program: &Harness<P>,
    path: &Path,
    size: Size,
) where
    P::Renderer: 'static,
{
    use iced_test::{
        core::{clipboard, mouse, renderer::Headless},
        runtime::{UserInterface, user_interface},
    };
    let settings = program.settings();
    let mut renderer = executor::block_on(P::Renderer::new(
        settings.default_font,
        settings.default_text_size,
        None,
    ))
    .expect("native capture renderer");
    let theme = emulator.theme(program).unwrap();
    let style = iced_test::core::theme::Base::base(&theme);
    let mut ui = UserInterface::build(
        emulator.view(program),
        size,
        user_interface::Cache::default(),
        &mut renderer,
    );
    let mut clipboard = clipboard::Null;
    let physical_size =
        iced_test::core::Size::new(size.width as u32, size.height as u32);
    let mut rgba = vec![];
    for _ in 0..3 {
        ui.update(
            &[iced_test::core::Event::Window(
                window::Event::RedrawRequested(Instant::now()),
            )],
            mouse::Cursor::Unavailable,
            &mut renderer,
            &mut clipboard,
            &mut vec![],
        );
        ui.draw(
            &mut renderer,
            &theme,
            &iced_test::core::renderer::Style {
                text_color: style.text_color,
            },
            mouse::Cursor::Unavailable,
        );
        rgba = renderer.screenshot(physical_size, 1.0, style.background_color);
        thread::sleep(Duration::from_millis(40));
    }
    write_png(
        path,
        &window::Screenshot {
            rgba: rgba.into(),
            size: physical_size,
            scale_factor: 1.0,
        },
    )
    .unwrap();
}

#[test]
#[ignore = "root-reviewed read-only035 service bootstrap; private credentials and isolated native XDG required"]
fn native_restricted_bootstrap_has_no_scan_banner() {
    use ferrex_player_auth::{DeviceIdentity, messages::AuthMessage};
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let _context = runtime.enter();
    let manifest_path = PathBuf::from(
        std::env::var_os("FERREX_NATIVE_SERVICE_MANIFEST").unwrap(),
    );
    let bytes = fs::read(&manifest_path).unwrap();
    assert_eq!(
        format!("{:x}", sha2::Sha256::digest(&bytes)),
        "c170427cc79a5456d1fd89dc362f98d5143e68dbe4307f26cd3929ab70e2d953"
    );
    let manifest: Value = serde_json::from_slice(&bytes).unwrap();
    let root = manifest_path.parent().unwrap();
    let output =
        PathBuf::from(std::env::var_os("FERREX_DESIGN_CAPTURE_DIR").unwrap());
    assert!(output.starts_with(root));
    fs::create_dir_all(&output).unwrap();
    assert!(fs::read_dir(&output).unwrap().next().is_none());
    for key in [
        "XDG_CONFIG_HOME",
        "XDG_DATA_HOME",
        "XDG_STATE_HOME",
        "XDG_CACHE_HOME",
    ] {
        assert!(
            PathBuf::from(std::env::var_os(key).unwrap()).starts_with(root)
        );
    }
    let origin = manifest["origin"].as_str().unwrap();
    assert!(
        origin
            .strip_prefix("http://127.0.0.1:")
            .unwrap()
            .parse::<u16>()
            .unwrap()
            > 0
    );
    #[derive(serde::Deserialize)]
    struct Credentials {
        username: String,
        password: String,
        device_id: uuid::Uuid,
    }
    let credentials_path = PathBuf::from(
        std::env::var_os("FERREX_NATIVE_SERVICE_CREDENTIALS").unwrap(),
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            fs::metadata(&credentials_path)
                .unwrap()
                .permissions()
                .mode()
                & 0o777,
            0o600
        );
    }
    let credentials: Credentials =
        serde_json::from_slice(&fs::read(credentials_path).unwrap()).unwrap();
    executor::block_on(
        DeviceIdentity {
            id: credentials.device_id,
            fingerprint: format!(
                "native035-{}",
                manifest["fixture_id"].as_str().unwrap()
            ),
            created_at: chrono::Utc::now(),
            name: "Isolated035 read-only bootstrap".into(),
        }
        .save(),
    )
    .unwrap();
    let latest = Rc::new(RefCell::new(Value::Null));
    let events = Rc::new(RefCell::new(vec![]));
    let program = Harness {
        inner: app::application(AppConfig::new(origin).with_test_stubs(false)),
        latest: latest.clone(),
        events: events.clone(),
        output: output.clone(),
    };
    {
        let mut fonts =
            iced_wgpu::graphics::text::font_system().write().unwrap();
        for font in program.settings().fonts {
            fonts.load_font(font);
        }
    }
    let (sender, mut receiver) = mpsc::channel(100);
    let size = Size::new(1280., 900.);
    let mut emulator =
        create_emulator(sender, &program, Mode::Immediate, size, None).unwrap();
    until(
        &mut emulator,
        &program,
        &mut receiver,
        &latest,
        "preauth",
        |s| s["preauth"] == true,
    );
    emulator.update(
        &program,
        DomainMessage::Ui(
            UiShellMessage::MainWindowOpened(window::Id::unique()).into(),
        ),
    );
    emulator.update(
        &program,
        DomainMessage::Ui(
            ferrex_player_ui::domains::ui::window_ui::WindowUiMessage::WindowResized(size)
                .into(),
        ),
    );
    for message in [
        AuthMessage::PreAuthUpdateUsername(credentials.username),
        AuthMessage::UpdateCredential(credentials.password),
        AuthMessage::PreAuthSubmit,
    ] {
        emulator.update(&program, DomainMessage::Auth(message));
    }
    until(
        &mut emulator,
        &program,
        &mut receiver,
        &latest,
        "login",
        |s| s["authenticated"] == true,
    );
    let login = latest.borrow().clone();
    assert!(login["global_error"].is_null());
    until(
        &mut emulator,
        &program,
        &mut receiver,
        &latest,
        "library-ready and monitoring decision",
        |s| {
            s["libraries"].as_u64().unwrap_or(0) > 0
                && !s["grant"].is_null()
                && (s["monitor_denied"] == true || s["scan_eligible"] == false)
        },
    );
    assert_eq!(
        latest.borrow()["grant"]["account_id"],
        manifest["identities"]["account_id"]
    );
    assert_eq!(
        latest.borrow()["grant"]["server_id"],
        manifest["identities"]["server_id"]
    );
    let ready = latest.borrow().clone();
    assert!(ready["global_error"].is_null());
    assert_eq!(ready["active_scans"], 0);
    capture(
        &emulator,
        &program,
        &output.join("01-library-ready.png"),
        size,
    );
    let completions = || {
        events
            .borrow()
            .iter()
            .filter(|v| v["stage"] == "Library::ScanMonitorCompleted")
            .count()
    };
    let before = completions();
    for _ in 0..3 {
        emulator.update(&program,DomainMessage::Library(ferrex_player_library::messages::LibraryMessage::FetchActiveScans));
    }
    settle(&mut emulator, &program, &mut receiver, 300).unwrap();
    assert_eq!(before, completions());
    emulator.run(
        &program,
        iced_test::Instruction::parse("click \"Collections\"").unwrap(),
    );
    until(
        &mut emulator,
        &program,
        &mut receiver,
        &latest,
        "Collections directory",
        |s| {
            s["active_tab"] == "Collections"
                && s["collections"].as_u64().unwrap_or(0) >= 2
        },
    );
    let directory = latest.borrow().clone();
    assert!(directory["global_error"].is_null());
    assert_eq!(directory["active_scans"], 0);
    assert!(
        events
            .borrow()
            .iter()
            .filter(|s| s["authenticated"] == true)
            .all(|s| s["global_error"].is_null()),
        "an intermediate authenticated state displayed a global error"
    );
    capture(
        &emulator,
        &program,
        &output.join("02-collections.png"),
        size,
    );
    fs::write(output.join("bootstrap-proof.json"),serde_json::to_vec_pretty(&json!({"source_revision":std::env::var("FERREX_NATIVE_SOURCE_REVISION").unwrap(),"login":login,"library_ready":ready,"collections":directory,"monitor_completions":before,"repeated_poll_attempts":3,"repeated_poll_completions":completions()-before,"read_only":true,"limits":"Login/session establishment and read-only library/Collections requests only; no Save/reset/grant change/inference. Root owns independent service operation counts. Physical input unverified."})).unwrap()).unwrap();
}
