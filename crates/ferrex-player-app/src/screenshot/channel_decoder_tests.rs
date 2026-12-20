//! Opt-in real decoder gate. Production controller/resolver/backend; isolated
//! channel authority and a loopback diagnostic clip, never real library video.
use super::*;
use crate::domains::{
    player::messages::PlayerMessage,
    ui::{messages::UiMessage, types::ViewState, windows::WindowKind},
};
use ferrex_core::api::types::channels::*;
use iced_test::{
    core::{clipboard, mouse, renderer::Headless},
    runtime::{UserInterface, user_interface},
};
use serde_json::{Value, json};
use std::{
    cell::RefCell,
    collections::{HashMap, HashSet},
    io::{Read, Write},
    net::{TcpListener, TcpStream},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
};

const SYNTHETIC_TICKET: &str = "isolated-channel-decoder-diagnostic";

/// Own only an ephemeral loopback listener and exact fixture stream paths.
/// Range support retains the real resolver and backend resume behavior.
struct ClipServer {
    url: String,
    stop: Arc<AtomicBool>,
    requests: Arc<Mutex<Vec<Value>>>,
    thread: Option<std::thread::JoinHandle<()>>,
}
impl ClipServer {
    fn start(
        listener: TcpListener,
        clip: &Path,
        paths: HashSet<String>,
    ) -> Self {
        Self::start_sources(listener, vec![(clip.to_path_buf(), paths)])
    }
    fn start_sources(
        listener: TcpListener,
        sources: Vec<(PathBuf, HashSet<String>)>,
    ) -> Self {
        let mut clips = HashMap::new();
        for (clip, paths) in sources {
            let bytes =
                Arc::new(fs::read(clip).expect("explicit diagnostic clip"));
            assert!(!bytes.is_empty());
            for path in paths {
                assert!(
                    clips.insert(path, bytes.clone()).is_none(),
                    "one diagnostic per stream path"
                );
            }
        }
        let clips = Arc::new(clips);
        listener.set_nonblocking(true).unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let stop = Arc::new(AtomicBool::new(false));
        let requests = Arc::new(Mutex::new(Vec::new()));
        let running = stop.clone();
        let log = requests.clone();
        let thread = std::thread::spawn(move || {
            while !running.load(Ordering::Acquire) {
                match listener.accept() {
                    Ok((mut socket, _)) => {
                        let _ = serve_clip(&mut socket, &clips, &log);
                    }
                    Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                        std::thread::sleep(Duration::from_millis(5))
                    }
                    Err(_) => break,
                }
            }
        });
        Self {
            url,
            stop,
            requests,
            thread: Some(thread),
        }
    }
}
impl Drop for ClipServer {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        if let Some(thread) = self.thread.take() {
            thread.join().unwrap();
        }
    }
}
fn serve_clip(
    socket: &mut TcpStream,
    clips: &HashMap<String, Arc<Vec<u8>>>,
    requests: &Mutex<Vec<Value>>,
) -> io::Result<()> {
    socket.set_read_timeout(Some(Duration::from_secs(2)))?;
    socket.set_write_timeout(Some(Duration::from_secs(2)))?;
    let mut request = Vec::new();
    while !request.ends_with(b"\r\n\r\n") && request.len() < 16384 {
        let mut byte = [0];
        if socket.read(&mut byte)? == 0 {
            return Ok(());
        }
        request.push(byte[0]);
    }
    let request = String::from_utf8_lossy(&request);
    let mut lines = request.split("\r\n");
    let mut first = lines.next().unwrap_or_default().split_whitespace();
    let method = first.next().unwrap_or_default();
    let path = first.next().unwrap_or_default();
    let mut authorized = false;
    let mut range = None;
    for line in lines {
        if let Some((name, value)) = line.split_once(':') {
            if name.eq_ignore_ascii_case("authorization") {
                authorized =
                    value.trim() == format!("Bearer {SYNTHETIC_TICKET}");
            }
            if name.eq_ignore_ascii_case("range") {
                range = Some(value.trim());
            }
        }
    }
    if !authorized
        || !clips.contains_key(path)
        || !matches!(method, "GET" | "HEAD")
    {
        requests.lock().unwrap().push(json!({"method":method,"path":path,"authorized":authorized,"status":403}));
        return socket.write_all(b"HTTP/1.1 403 Forbidden\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
    }
    let bytes = &clips[path];
    let mut start = 0;
    let mut end = bytes.len() - 1;
    if let Some(value) = range {
        let Some((from, through)) =
            value.strip_prefix("bytes=").and_then(|v| v.split_once('-'))
        else {
            return socket.write_all(b"HTTP/1.1 416 Range Not Satisfiable\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
        };
        if from.is_empty() {
            start = bytes
                .len()
                .saturating_sub(through.parse::<usize>().unwrap_or(0));
        } else {
            start = from.parse::<usize>().unwrap_or(bytes.len());
            if !through.is_empty() {
                end = through.parse::<usize>().unwrap_or(0).min(end);
            }
        }
        if start > end {
            return socket.write_all(b"HTTP/1.1 416 Range Not Satisfiable\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
        }
    }
    let status = if range.is_some() {
        "206 Partial Content"
    } else {
        "200 OK"
    };
    let extra = if range.is_some() {
        format!("Content-Range: bytes {start}-{end}/{}\r\n", bytes.len())
    } else {
        String::new()
    };
    let header = format!(
        "HTTP/1.1 {status}\r\nContent-Type: video/mp4\r\nAccept-Ranges: bytes\r\nContent-Length: {}\r\n{extra}Connection: close\r\n\r\n",
        end - start + 1
    );
    requests.lock().unwrap().push(json!({"method":method,"path":path,"authorized":true,"status":if range.is_some(){206}else{200},"range_start":start,"range_end":end}));
    socket.write_all(header.as_bytes())?;
    if method == "GET" {
        socket.write_all(&bytes[start..=end])?;
    }
    Ok(())
}

#[derive(Default)]
struct Probe {
    latest: Value,
    observations: Vec<Value>,
    captures: Vec<Value>,
    capture_next: Option<PathBuf>,
    hold_presentations: bool,
    presentations: Vec<Value>,
}
struct EvidenceGuard {
    path: PathBuf,
    probe: Arc<Mutex<Probe>>,
    api: Arc<crate::infra::testing::stubs::TestApiService>,
    requests: Arc<Mutex<Vec<Value>>>,
}
impl Drop for EvidenceGuard {
    fn drop(&mut self) {
        let probe = self.probe.lock().unwrap_or_else(|e| e.into_inner());
        let effects=self.api.channel_acceptance_effects().iter().map(|e|json!({"command_id":e.command_id,"directive":e.directive,"watch_observation":e.watch_observation})).collect::<Vec<_>>();
        let authority = self
            .api
            .channel_acceptance_snapshot()
            .map(|s| json!({"definitions":s.definitions,"mode":s.mode}));
        let saves=self.api.channel_acceptance_save_requests().into_iter().map(|r|match r {
            crate::infra::testing::stubs::api::ChannelAcceptanceWriteRequest::Save(request)=>json!({"kind":"save","request":request}),
            crate::infra::testing::stubs::api::ChannelAcceptanceWriteRequest::Update{id,request}=>json!({"kind":"update","id":id,"request":request}),
        }).collect::<Vec<_>>();
        let report = json!({"unwinding":std::thread::panicking(),"latest":probe.latest,"observations":probe.observations,"captures":probe.captures,"presentations":probe.presentations,"commands":self.api.channel_acceptance_command_requests(),"saves":saves,"authority":authority,"effects":effects,"requests":*self.requests.lock().unwrap_or_else(|e|e.into_inner())});
        let _ =
            fs::write(&self.path, serde_json::to_vec_pretty(&report).unwrap());
    }
}

struct Surface<R> {
    renderer: R,
    cache: user_interface::Cache,
}
/// Observe production state after updates without intercepting any message,
/// task, source or backend. Keep one Emulator alive throughout. Retain the
/// production playback/UI subscriptions; unrelated account/catalog background
/// subscriptions are outside this explicitly isolated diagnostic.
struct Observed<P: Program> {
    inner: P,
    probe: Arc<Mutex<Probe>>,
    surface: RefCell<Option<Surface<P::Renderer>>>,
    size: Size,
    started: Instant,
    last_present: RefCell<Instant>,
}
fn state_record(state: &State) -> Value {
    let player = &state.domains.player.state;
    let channels = &state.domains.ui.state.channels;
    let snapshot = player.playback_snapshot();
    json!({
        "view":format!("{:?}",state.domains.ui.state.view),
        "player_view":matches!(state.domains.ui.state.view,ViewState::Player),
        "channel_view":matches!(state.domains.ui.state.view,ViewState::Channels),
        "loading":player.is_loading_video || player.is_resolving_stream_url,
        "suspended":player.channel_suspended,
        "attempt":player.playback_attempt,
        "generation":player.playback_generation.get(),
        "media_id":player.current_media_id,
        "playback_context":format!("{:?}",player.playback_context),
        "snapshot":snapshot.map(|s| json!({"state":format!("{:?}",s.state),"target":format!("{:?}",s.target),"position_ms":s.position.as_millis(),"duration_ms":s.duration.map(|v|v.as_millis()),"last_position_sequence":s.last_position_sequence.map(|v|v.get()),"error":s.last_error.as_ref().map(|e|format!("{e:?}"))})),
        "selected":channels.selected,
        "mode":channels.mode,
        "busy":channels.busy,
        "queue_open":player.queue_open,
        "item_navigation":player.channel_item_navigation,
        "guide_navigation":channels.personal.item_navigation,
        "tenfoot":state.interface_mode.is_tenfoot(),
        "draft":channels.draft.is_some(),
        "preview":channels.preview.is_some(),
        "save_phase":channels.save_attempt.as_ref().map(|a|format!("{:?}",a.phase)),
        "error":channels.error,
        "player_error":state.domains.ui.state.error_message,
    })
}
impl<P> Program for Observed<P>
where
    P: Program<State = State, Message = DomainMessage, Theme = Theme>,
    P::Renderer: 'static,
{
    type State = State;
    type Message = DomainMessage;
    type Theme = Theme;
    type Renderer = P::Renderer;
    type Executor = P::Executor;
    fn name() -> &'static str {
        "isolated_channel_decoder"
    }
    fn settings(&self) -> iced::Settings {
        self.inner.settings()
    }
    fn window(&self) -> Option<window::Settings> {
        self.inner.window()
    }
    fn boot(&self) -> (State, iced::Task<DomainMessage>) {
        self.inner.boot()
    }
    fn presets(&self) -> &[Preset<State, DomainMessage>] {
        self.inner.presets()
    }
    fn theme(&self, state: &State, window: window::Id) -> Option<Theme> {
        self.inner.theme(state, window)
    }
    fn subscription(&self, state: &State) -> iced::Subscription<DomainMessage> {
        iced::Subscription::batch([
            crate::domains::player::messages::subscriptions::subscription(
                state,
            ),
            crate::domains::ui::messages::subscriptions::subscription(state),
            // A real window services widget redraw requests even after its
            // controls hide. Emulator does not run that window loop; supply a
            // paced host wake so present() submits the actual widget/GPU work.
            // This carries no decoder position, state, Play or EOF event.
            iced::time::every(Duration::from_millis(100))
                .map(|now| DomainMessage::Ui(UiMessage::FrameTick(now))),
        ])
    }
    fn view<'a>(
        &self,
        state: &'a State,
        window: window::Id,
    ) -> iced::Element<'a, DomainMessage, Theme, Self::Renderer> {
        let notice = iced::widget::container(
            iced::widget::text("DIAGNOSTIC CLIP · isolated channel authority")
                .size(12)
                .color(iced::Color::WHITE),
        )
        .padding(6)
        .style(|_| iced::widget::container::Style {
            background: Some(iced::Color::from_rgb(0.15, 0.08, 0.02).into()),
            ..Default::default()
        });
        iced::widget::stack![
            self.inner.view(state, window),
            iced::widget::container(notice)
                .width(iced::Length::Fill)
                .height(iced::Length::Fill)
                .align_x(iced::Alignment::End)
                .align_y(iced::Alignment::End)
        ]
        .into()
    }
    fn update(
        &self,
        state: &mut State,
        message: DomainMessage,
    ) -> iced::Task<DomainMessage> {
        let task = self.inner.update(state, message);
        let record = state_record(state);
        let capture = {
            let mut probe = self.probe.lock().unwrap();
            if record["snapshot"] != probe.latest["snapshot"]
                || record["mode"] != probe.latest["mode"]
            {
                probe.observations.push(record.clone());
            }
            probe.latest = record;
            probe.capture_next.take()
        };
        let redraw = matches!(state.domains.ui.state.view, ViewState::Player)
            && !self.probe.lock().unwrap().hold_presentations
            && self.last_present.borrow().elapsed()
                >= Duration::from_millis(100);
        if capture.is_some() || redraw {
            *self.last_present.borrow_mut() = Instant::now();
            let emitted = self.present(state, capture.as_deref());
            return iced::Task::batch(
                std::iter::once(task)
                    .chain(emitted.into_iter().map(iced::Task::done)),
            );
        }
        task
    }
}
impl<P> Observed<P>
where
    P: Program<State = State, Message = DomainMessage, Theme = Theme>,
    P::Renderer: 'static,
{
    // Subwave processes its actual GStreamer bus on widget redraw. Emulator
    // subscription polling alone is not a native window presentation loop.
    fn present(
        &self,
        state: &State,
        path: Option<&Path>,
    ) -> Vec<DomainMessage> {
        let mut surface = self.surface.borrow_mut();
        let surface = surface.get_or_insert_with(|| Surface {
            renderer: executor::block_on(P::Renderer::new(
                self.settings().default_font,
                self.settings().default_text_size,
                None,
            ))
            .expect("native capture renderer"),
            cache: user_interface::Cache::default(),
        });
        let window = state.windows.get(WindowKind::Main).unwrap();
        let theme = self.inner.theme(state, window).unwrap();
        let style = self.inner.style(state, &theme);
        let mut ui = UserInterface::build(
            self.view(state, window),
            self.size,
            std::mem::take(&mut surface.cache),
            &mut surface.renderer,
        );
        let mut clipboard = clipboard::Null;
        let mut messages = Vec::new();
        let _ = ui.update(
            &[iced_test::core::Event::Window(
                window::Event::RedrawRequested(Instant::now()),
            )],
            mouse::Cursor::Unavailable,
            &mut surface.renderer,
            &mut clipboard,
            &mut messages,
        );
        ui.draw(
            &mut surface.renderer,
            &theme,
            &iced_test::core::renderer::Style {
                text_color: style.text_color,
            },
            mouse::Cursor::Unavailable,
        );
        // Every draw must reach GPU preparation. Subwave consumes its upload
        // flag while drawing; dropping these primitives before submission loses
        // the frame. Headless screenshot is this renderer's submission API.
        let size = iced_test::core::Size::new(
            self.size.width as u32,
            self.size.height as u32,
        );
        let pixels =
            surface
                .renderer
                .screenshot(size, 1.0, style.background_color);
        let mut region_hash = 0xcbf29ce484222325u64;
        let mut colored_pixels = 0usize;
        // Measure the centre of the supplied clip independently of its
        // dimensions, away from player chrome and outside the letterbox.
        let middle_x = size.width as usize / 2;
        let middle_y = size.height as usize / 2;
        for y in middle_y - 60..middle_y + 60 {
            for x in middle_x - 215..middle_x + 215 {
                let offset = (y * size.width as usize + x) * 4;
                let rgb = &pixels[offset..offset + 3];
                if rgb.iter().max().unwrap() - rgb.iter().min().unwrap() > 48 {
                    colored_pixels += 1;
                }
                for byte in rgb {
                    region_hash = (region_hash ^ u64::from(*byte))
                        .wrapping_mul(0x100000001b3);
                }
            }
        }
        self.probe.lock().unwrap().presentations.push(json!({
            "elapsed_ms":self.started.elapsed().as_millis(),"state":state_record(state),
            "video_region_fnv1a64":format!("{region_hash:016x}"),"colored_pixels":colored_pixels,
        }));
        if let Some(path) = path {
            write_png(
                path,
                &window::Screenshot {
                    rgba: pixels.into(),
                    size,
                    scale_factor: 1.0,
                },
            )
            .unwrap();
            self.probe
                .lock()
                .unwrap()
                .captures
                .push(json!({"path":path,"state":state_record(state)}));
        }
        surface.cache = ui.into_cache();
        messages
    }
}

fn pump_until<P, F>(
    emulator: &mut Emulator<P>,
    program: &P,
    receiver: &mut mpsc::Receiver<Event<P>>,
    probe: &Arc<Mutex<Probe>>,
    label: &str,
    timeout: Duration,
    condition: F,
) where
    P: Program<State = State, Message = DomainMessage, Theme = Theme> + 'static,
    F: Fn(&Value) -> bool,
{
    let deadline = Instant::now() + timeout;
    loop {
        drain_available(emulator, program, receiver, None).unwrap();
        if condition(&probe.lock().unwrap().latest) {
            return;
        }
        if Instant::now() >= deadline {
            let data = probe.lock().unwrap().latest.clone();
            panic!(
                "{label}: view {}, snapshot {}, details {}",
                data["view"], data["snapshot"], data
            );
        }
        thread::sleep(Duration::from_millis(10));
    }
}
fn capture<P>(
    emulator: &mut Emulator<P>,
    program: &P,
    probe: &Arc<Mutex<Probe>>,
    path: &Path,
) where
    P: Program<State = State, Message = DomainMessage, Theme = Theme> + 'static,
{
    probe.lock().unwrap().capture_next = Some(path.into());
    emulator.update(
        program,
        DomainMessage::Ui(UiMessage::FrameTick(Instant::now())),
    );
}
fn click<P>(
    emulator: &mut Emulator<P>,
    program: &P,
    receiver: &mut mpsc::Receiver<Event<P>>,
    instruction: &str,
) where
    P: Program<State = State, Message = DomainMessage, Theme = Theme> + 'static,
{
    emulator.run(program, iced_test::Instruction::parse(instruction).unwrap());
    wait_until_ready(emulator, program, receiver, None).unwrap();
}

// The gate is added below after the shared acceptance fixture/preset is frozen.

#[test]
#[ignore = "requires real GStreamer decoder, isolated renderer/XDG, and explicit generated clip"]
fn native_channel_real_decoder_resume_stop_preserves_cursor_and_explicit_pause()
{
    use ferrex_core::player_prelude::{EpisodeLike, Media, MovieLike};
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let _context = runtime.enter();
    let clip = PathBuf::from(
        std::env::var_os("FERREX_CHANNEL_DIAGNOSTIC_CLIP")
            .expect("explicit generated diagnostic clip required"),
    );
    let evidence = PathBuf::from(
        std::env::var_os("FERREX_DESIGN_CAPTURE_DIR")
            .expect("explicit evidence directory required"),
    );
    fs::create_dir_all(&evidence).unwrap();
    // Use one endpoint throughout this visit. Changing the URL after
    // sign-in correctly revokes all channel drafts and receipts.
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let initial = AppConfig::new(&base).with_test_stubs(true);
    let (mut state, api) = presets::channels::acceptance_fixture(&initial);
    // Exercise capability discovery on the actual post-save reload.
    // The two-item EOF run still covers older servers.
    api.enable_channel_acceptance_item_navigation().unwrap();
    let accepted = state.domains.ui.state.channels.preview.clone().unwrap();
    let mapping=accepted.entries.iter().map(|entry| {
        let media=state.domains.ui.state.repo_accessor.get(&entry.media_id).unwrap();
        let file=match media {Media::Movie(movie)=>movie.file(),Media::Episode(episode)=>episode.file(),_=>panic!("concrete playable fixture only")};
        json!({"media_id":entry.media_id,"media_file_id":file.id,"stream_path":format!("/api/v1/stream/{}",file.id),"clip":clip})
    }).collect::<Vec<_>>();
    let server = ClipServer::start(
        listener,
        &clip,
        mapping
            .iter()
            .map(|m| m["stream_path"].as_str().unwrap().to_string())
            .collect(),
    );
    assert_eq!(state.server_url, server.url);
    state.domains.player.state.volume = 0.0;
    state.domains.player.state.is_muted = true;
    api.set_playback_ticket(SYNTHETIC_TICKET);
    let started = Instant::now();
    let retained = RefCell::new(Some(state));
    let preset = Preset::new("ChannelDecoder", move || {
        (retained.borrow_mut().take().unwrap(), iced::Task::none())
    });
    let inner = app::application_with_presets(
        AppConfig::new(&server.url).with_test_stubs(true),
        vec![preset],
    );
    let probe = Arc::new(Mutex::new(Probe::default()));
    let size = Size::new(1280.0, 900.0);
    let program = Observed {
        inner,
        probe: probe.clone(),
        surface: RefCell::new(None),
        size,
        started,
        last_present: RefCell::new(Instant::now()),
    };
    {
        let mut fonts =
            iced_wgpu::graphics::text::font_system().write().unwrap();
        for font in program.settings().fonts {
            fonts.load_font(font);
        }
    }
    let (sender, mut receiver) = mpsc::channel(256);
    let mut emulator = create_emulator(
        sender,
        &program,
        Mode::Immediate,
        size,
        program.presets().first(),
    )
    .unwrap();
    let _evidence_guard = EvidenceGuard {
        path: evidence.join("checkpoints.json"),
        probe: probe.clone(),
        api: api.clone(),
        requests: server.requests.clone(),
    };
    wait_until_ready(&mut emulator, &program, &mut receiver, None).unwrap();
    ensure_main_window(&mut emulator, &program, &mut receiver).unwrap();
    inject_viewport(
        &mut emulator,
        &program,
        &mut receiver,
        Viewport {
            width: 1280,
            height: 900,
        },
    )
    .unwrap();
    capture(
        &mut emulator,
        &program,
        &probe,
        &evidence.join("01-accepted-review.png"),
    );
    assert!(api.channel_acceptance_command_requests().is_empty());
    click(
        &mut emulator,
        &program,
        &mut receiver,
        "click \"Save channel\"",
    );
    pump_until(
        &mut emulator,
        &program,
        &mut receiver,
        &probe,
        "Save readonly verification",
        Duration::from_secs(15),
        |v| {
            v["draft"] == false
                && v["save_phase"].is_null()
                && !v["selected"].is_null()
        },
    );
    use crate::domains::ui::channels::ChannelsMessage;
    emulator.update(
        &program,
        DomainMessage::Ui(UiMessage::Channels(ChannelsMessage::Refresh)),
    );
    pump_until(
        &mut emulator,
        &program,
        &mut receiver,
        &probe,
        "item navigation advertised by the guide",
        Duration::from_secs(10),
        |v| v["busy"] == false && v["guide_navigation"] == true,
    );
    let saved = api.channel_acceptance_snapshot().unwrap();
    let saved_id = probe.lock().unwrap().latest["selected"]
        .as_str()
        .unwrap()
        .parse::<uuid::Uuid>()
        .unwrap();
    let saved_definition =
        saved.definitions.iter().find(|d| d.id == saved_id).unwrap();
    assert_eq!(saved_definition.preview, accepted);
    assert_eq!(api.channel_acceptance_save_requests().len(), 1);
    assert!(api.channel_acceptance_command_requests().is_empty());
    assert!(
        server.requests.lock().unwrap().is_empty(),
        "Save must not open media"
    );
    capture(
        &mut emulator,
        &program,
        &probe,
        &evidence.join("02-saved-silent.png"),
    );
    click(
        &mut emulator,
        &program,
        &mut receiver,
        "click \"Start channel\"",
    );
    pump_until(
        &mut emulator,
        &program,
        &mut receiver,
        &probe,
        "backend created",
        Duration::from_secs(15),
        |v| v["player_view"] == true && !v["snapshot"].is_null(),
    );
    emulator
        .update(&program, DomainMessage::Player(PlayerMessage::ShowControls));
    pump_until(
        &mut emulator,
        &program,
        &mut receiver,
        &probe,
        "real decoded position",
        Duration::from_secs(20),
        |v| {
            v["player_view"] == true
                && v["snapshot"]["state"] == "Playing"
                && v["snapshot"]["position_ms"].as_u64().unwrap_or(0) > 1500
                && (44_900..=45_100).contains(
                    &v["snapshot"]["duration_ms"].as_u64().unwrap_or(0),
                )
                && v["snapshot"]["last_position_sequence"].as_u64().is_some()
        },
    );
    let session = || {
        api.channel_acceptance_snapshot()
            .unwrap()
            .mode
            .sessions
            .into_iter()
            .find(|s| s.channel_id == saved_id)
            .unwrap()
    };
    let paused_guide = |v: &Value| {
        let session = session();
        v["channel_view"] == true
            && v["busy"] == false
            && v["media_id"].is_null()
            && session.status == ChannelSessionStatus::Paused
            && session.ticket.is_none()
    };
    let first = session();
    let first_ticket = first.ticket.clone().unwrap();
    let first_generation =
        probe.lock().unwrap().latest["generation"].as_u64().unwrap();
    assert!(
        probe.lock().unwrap().latest["snapshot"]["target"]
            .as_str()
            .unwrap()
            .contains("GStreamer")
    );
    capture(
        &mut emulator,
        &program,
        &probe,
        &evidence.join("03-playing-frame-a.png"),
    );
    let first_position =
        probe.lock().unwrap().latest["snapshot"]["position_ms"]
            .as_u64()
            .unwrap();
    emulator
        .update(&program, DomainMessage::Player(PlayerMessage::ShowControls));
    pump_until(
        &mut emulator,
        &program,
        &mut receiver,
        &probe,
        "continued decoded position",
        Duration::from_secs(5),
        |v| {
            v["snapshot"]["position_ms"].as_u64().unwrap_or(0)
                > first_position + 750
        },
    );
    capture(
        &mut emulator,
        &program,
        &probe,
        &evidence.join("04-playing-frame-b.png"),
    );
    // Invoke the production Pause action directly: global keyboard subscription
    // input is not faithfully broadcast by this pinned Emulator.
    emulator.update(&program, DomainMessage::Player(PlayerMessage::Pause));
    pump_until(
        &mut emulator,
        &program,
        &mut receiver,
        &probe,
        "local Pause and confirmed checkpoint",
        Duration::from_secs(8),
        |v| {
            v["snapshot"]["state"] == "Paused"
                && v["busy"] == false
                && api
                    .channel_acceptance_snapshot()
                    .unwrap()
                    .mode
                    .sessions
                    .iter()
                    .any(|s| {
                        s.channel_id == saved_id
                            && s.ticket.as_ref() == Some(&first_ticket)
                            && s.position_ms > 1500
                            && s.status == ChannelSessionStatus::Playing
                    })
        },
    );
    let checkpoint = session();
    assert!(checkpoint.position_ms > 1500 && checkpoint.position_ms < 45_000);
    assert_eq!(checkpoint.duration_ms, Some(45_000));
    // An in-player pause keeps the engine and ticket. Only leaving
    // playback releases the ticket and marks the session paused.
    let pause_request = api
        .channel_acceptance_command_requests()
        .into_iter()
        .rev()
        .find(|r| matches!(r.command, ChannelCommand::Checkpoint { .. }))
        .unwrap();
    let ChannelCommand::Checkpoint { observation } = pause_request.command
    else {
        unreachable!()
    };
    assert_eq!(observation.ticket, first_ticket);
    assert_eq!(observation.position_ms, checkpoint.position_ms);
    assert_eq!(observation.local_engine_generation, first_generation);
    capture(
        &mut emulator,
        &program,
        &probe,
        &evidence.join("05-paused.png"),
    );
    // A low-resolution clip used to shrink the whole overlay. Exercise
    // both actual lineup buttons on the same paused channel occurrence.
    let toggle_layout = || {
        DomainMessage::Ui(
            crate::domains::ui::shell_ui::UiShellMessage::ToggleInterfaceMode
                .into(),
        )
    };
    let lineup_button =
        format!(r#"click "{}""#, lucide_icons::Icon::ListVideo.unicode());
    for (tenfoot, layout) in [(false, "desktop"), (true, "tenfoot")] {
        if tenfoot {
            emulator.update(&program, toggle_layout());
        }
        emulator.update(
            &program,
            DomainMessage::Player(PlayerMessage::ShowControls),
        );
        capture(
            &mut emulator,
            &program,
            &probe,
            &evidence.join(format!("05a-{layout}-controls.png")),
        );
        click(&mut emulator, &program, &mut receiver, &lineup_button);
        {
            let current = probe.lock().unwrap();
            assert_eq!(current.latest["tenfoot"], tenfoot);
            assert_eq!(
                current.latest["queue_open"], true,
                "Lineup must be reachable on the {layout} controls"
            );
            assert_eq!(current.latest["generation"], first_generation);
        }
        capture(
            &mut emulator,
            &program,
            &probe,
            &evidence.join(format!("05b-{layout}-lineup.png")),
        );
        click(
            &mut emulator,
            &program,
            &mut receiver,
            if tenfoot {
                r#"click "Back""#
            } else {
                r#"click "Close""#
            },
        );
        assert_eq!(probe.lock().unwrap().latest["queue_open"], false);
    }
    emulator.update(&program, toggle_layout());
    assert_eq!(session().ticket.as_ref(), Some(&first_ticket));
    let effects_before_hold = api.channel_acceptance_effects().len();
    settle(&mut emulator, &program, &mut receiver, 1200).unwrap();
    assert_eq!(
        api.channel_acceptance_effects().len(),
        effects_before_hold,
        "paused wall time cannot create watch effects"
    );
    emulator
        .update(&program, DomainMessage::Player(PlayerMessage::NavigateBack));
    pump_until(
        &mut emulator,
        &program,
        &mut receiver,
        &probe,
        "paused guide",
        Duration::from_secs(5),
        paused_guide,
    );
    capture(
        &mut emulator,
        &program,
        &probe,
        &evidence.join("06-guide-paused.png"),
    );
    // The decoder can settle on a later frame after the pause request.
    // Resume must use the final Exit observation, down to the millisecond.
    let paused = session();
    let last_exit = api
        .channel_acceptance_command_requests()
        .into_iter()
        .rev()
        .find_map(|r| {
            if let ChannelCommand::Exit { observation } = r.command {
                observation
            } else {
                None
            }
        })
        .unwrap();
    assert_eq!(last_exit.ticket, first_ticket);
    assert_eq!(last_exit.local_engine_generation, first_generation);
    assert_eq!(last_exit.position_ms, paused.position_ms);
    assert!(paused.position_ms.abs_diff(checkpoint.position_ms) < 250);
    probe.lock().unwrap().hold_presentations = true;
    click(
        &mut emulator,
        &program,
        &mut receiver,
        "click \"Resume channel\"",
    );
    pump_until(
        &mut emulator,
        &program,
        &mut receiver,
        &probe,
        "replacement backend created",
        Duration::from_secs(15),
        |v| {
            v["player_view"] == true
                && v["generation"].as_u64().unwrap_or(0) > first_generation
        },
    );
    let interrupted_ticket = session().ticket.unwrap();
    assert_eq!(interrupted_ticket.resume_position_ms, paused.position_ms);
    assert_eq!(interrupted_ticket.occurrence_id, first_ticket.occurrence_id);
    assert_ne!(interrupted_ticket.directive_id, first_ticket.directive_id);
    // A real window may not redraw between backend creation and a user Pause.
    // Delay only presentation, not backend/authority events or source resolution.
    emulator
        .update(&program, DomainMessage::Player(PlayerMessage::ShowControls));
    pump_until(
        &mut emulator,
        &program,
        &mut receiver,
        &probe,
        "resume seek prerolled before explicit pause",
        Duration::from_secs(8),
        |v| {
            v["snapshot"]["state"] == "Paused"
                && v["snapshot"]["position_ms"]
                    .as_u64()
                    .is_some_and(|p| p.abs_diff(paused.position_ms) <= 2)
        },
    );
    emulator.update(&program, DomainMessage::Player(PlayerMessage::Pause));
    probe.lock().unwrap().hold_presentations = false;
    pump_until(
        &mut emulator,
        &program,
        &mut receiver,
        &probe,
        "explicit pause during seek completion",
        Duration::from_secs(8),
        |v| {
            v["snapshot"]["state"] == "Paused"
                && v["busy"] == false
                && api
                    .channel_acceptance_snapshot()
                    .unwrap()
                    .mode
                    .sessions
                    .iter()
                    .any(|s| {
                        s.channel_id == saved_id
                            && s.ticket.as_ref() == Some(&interrupted_ticket)
                            && s.status == ChannelSessionStatus::Playing
                    })
                // The decoder was already paused for preroll. The Pause
                // action dispatches its checkpoint asynchronously. Begin
                // measuring idle time only after that delivery is settled.
                && api.channel_acceptance_command_requests().iter().any(|r| {
                    matches!(
                        &r.command,
                        ChannelCommand::Checkpoint { observation }
                            if observation.ticket == interrupted_ticket
                    ) && api.channel_acceptance_effects().iter().any(|effect| {
                        effect.command_id == r.command_id
                    })
                })
        },
    );
    capture(
        &mut emulator,
        &program,
        &probe,
        &evidence.join("07-explicit-pause-during-resume.png"),
    );
    let before_pause_hold = api.channel_acceptance_effects().len();
    settle(&mut emulator, &program, &mut receiver, 900).unwrap();
    assert_eq!(
        probe.lock().unwrap().latest["snapshot"]["state"],
        "Paused",
        "async completion must not override explicit pause"
    );
    assert_eq!(api.channel_acceptance_effects().len(), before_pause_hold);
    let prerolled = session().position_ms;
    let decoded = probe.lock().unwrap().latest["snapshot"].clone();
    assert!(
        prerolled.abs_diff(paused.position_ms) <= 2,
        "After pause during preroll, expected {}, received {prerolled}. Decoder {decoded}. Last command {:?}",
        paused.position_ms,
        api.channel_acceptance_command_requests().last()
    );
    let interrupted_generation =
        probe.lock().unwrap().latest["generation"].as_u64().unwrap();
    emulator
        .update(&program, DomainMessage::Player(PlayerMessage::NavigateBack));
    pump_until(
        &mut emulator,
        &program,
        &mut receiver,
        &probe,
        "explicitly paused guide",
        Duration::from_secs(5),
        paused_guide,
    );
    let second_paused = session();
    assert!(
        second_paused.position_ms.abs_diff(paused.position_ms) <= 2,
        "Exit persisted {} instead of {}",
        second_paused.position_ms,
        paused.position_ms
    );
    click(
        &mut emulator,
        &program,
        &mut receiver,
        "click \"Resume channel\"",
    );
    pump_until(
        &mut emulator,
        &program,
        &mut receiver,
        &probe,
        "final replacement backend",
        Duration::from_secs(15),
        |v| {
            v["player_view"] == true
                && v["generation"].as_u64().unwrap_or(0)
                    > interrupted_generation
        },
    );
    emulator
        .update(&program, DomainMessage::Player(PlayerMessage::ShowControls));
    pump_until(
        &mut emulator,
        &program,
        &mut receiver,
        &probe,
        "resumed actual decoder",
        Duration::from_secs(20),
        |v| {
            v["generation"].as_u64().unwrap_or(0) > first_generation
                && v["snapshot"]["state"] == "Playing"
                && v["snapshot"]["position_ms"].as_u64().unwrap_or(0)
                    >= paused.position_ms + 750
        },
    );
    let resumed = session();
    let resumed_ticket = resumed.ticket.clone().unwrap();
    assert_ne!(resumed_ticket.directive_id, first_ticket.directive_id);
    assert_eq!(resumed_ticket.occurrence_id, first_ticket.occurrence_id);
    assert_eq!(resumed_ticket.resume_position_ms, second_paused.position_ms);
    assert_ne!(resumed_ticket.directive_id, interrupted_ticket.directive_id);
    capture(
        &mut emulator,
        &program,
        &probe,
        &evidence.join("08-resumed-frame-a.png"),
    );
    let resumed_position =
        probe.lock().unwrap().latest["snapshot"]["position_ms"]
            .as_u64()
            .unwrap();
    emulator
        .update(&program, DomainMessage::Player(PlayerMessage::ShowControls));
    pump_until(
        &mut emulator,
        &program,
        &mut receiver,
        &probe,
        "paced resumed position",
        Duration::from_secs(5),
        |v| {
            v["snapshot"]["position_ms"].as_u64().unwrap_or(0)
                > resumed_position + 750
        },
    );
    capture(
        &mut emulator,
        &program,
        &probe,
        &evidence.join("09-resumed-frame-b.png"),
    );
    emulator.update(&program, DomainMessage::Player(PlayerMessage::Stop));
    pump_until(
        &mut emulator,
        &program,
        &mut receiver,
        &probe,
        "authoritative channel Exit",
        Duration::from_secs(8),
        |_| {
            api.channel_acceptance_snapshot()
                .unwrap()
                .mode
                .mode
                .active_channel_id
                .is_none()
        },
    );
    let stopped = session();
    assert_eq!(stopped.status, ChannelSessionStatus::Paused);
    assert!(stopped.ticket.is_none());
    assert!(stopped.position_ms >= paused.position_ms + 750);
    let effects_after_exit = api.channel_acceptance_effects().len();
    settle(&mut emulator, &program, &mut receiver, 600).unwrap();
    assert_eq!(api.channel_acceptance_effects().len(), effects_after_exit);
    pump_until(
        &mut emulator,
        &program,
        &mut receiver,
        &probe,
        "stopped guide",
        Duration::from_secs(5),
        paused_guide,
    );
    capture(
        &mut emulator,
        &program,
        &probe,
        &evidence.join("10-guide-stopped.png"),
    );
    // The previous title in a channel may even be a movie. Step out and
    // back across formats and layouts without asking a series for its queue.
    click(
        &mut emulator,
        &program,
        &mut receiver,
        r#"click "Resume channel""#,
    );
    pump_until(
        &mut emulator,
        &program,
        &mut receiver,
        &probe,
        "ready for item controls",
        Duration::from_secs(20),
        |v| {
            v["player_view"] == true
                && v["busy"] == false
                && v["snapshot"]["state"] == "Playing"
                && v["snapshot"]["position_ms"].as_u64().unwrap_or(0)
                    > stopped.position_ms + 400
        },
    );
    for (target, icon, file) in [
        (1, lucide_icons::Icon::SkipForward, "11-next-title.png"),
        (0, lucide_icons::Icon::SkipBack, "12-previous-title.png"),
    ] {
        if target == 0 {
            emulator.update(&program, toggle_layout());
        }
        emulator.update(
            &program,
            DomainMessage::Player(PlayerMessage::ShowControls),
        );
        {
            let observed = probe.lock().unwrap();
            assert_eq!(observed.latest["guide_navigation"], true);
            assert_eq!(observed.latest["item_navigation"], true);
        }
        let source = session().ticket.unwrap();
        let generation =
            probe.lock().unwrap().latest["generation"].as_u64().unwrap();
        click(
            &mut emulator,
            &program,
            &mut receiver,
            &format!(r#"click "{}""#, icon.unicode()),
        );
        pump_until(
            &mut emulator,
            &program,
            &mut receiver,
            &probe,
            "replacement item decoder",
            Duration::from_secs(15),
            |v| {
                v["player_view"] == true
                    && v["generation"].as_u64().unwrap_or(0) > generation
            },
        );
        emulator.update(
            &program,
            DomainMessage::Player(PlayerMessage::ShowControls),
        );
        pump_until(
            &mut emulator,
            &program,
            &mut receiver,
            &probe,
            "new occurrence playing",
            Duration::from_secs(15),
            |v| {
                v["busy"] == false
                    && v["snapshot"]["state"] == "Playing"
                    && v["snapshot"]["position_ms"].as_u64().unwrap_or(0) > 500
                    && session().cursor == target
            },
        );
        assert_eq!(probe.lock().unwrap().latest["tenfoot"], target == 0);
        let now = session().ticket.unwrap();
        assert_eq!(now.channel_id, saved_id);
        assert_eq!(now.media_id, accepted.entries[target].media_id);
        assert_ne!(now.occurrence_id, first_ticket.occurrence_id);
        assert_ne!(now.directive_id, source.directive_id);
        let commands = api.channel_acceptance_command_requests();
        let samples = commands
            .iter()
            .filter_map(|request| match &request.command {
                ChannelCommand::NextItem {
                    ticket,
                    observation,
                } if target == 1 && ticket == &source => observation.as_ref(),
                ChannelCommand::PreviousItem {
                    ticket,
                    observation,
                } if target == 0 && ticket == &source => observation.as_ref(),
                _ => None,
            })
            .collect::<Vec<_>>();
        assert_eq!(
            samples.len(),
            1,
            "expected one observation for target {target}, got {commands:?}"
        );
        assert_eq!(samples[0].local_engine_generation, generation);
        assert_eq!(samples[0].ticket, source);
        capture(&mut emulator, &program, &probe, &evidence.join(file));
    }
    emulator.update(&program, DomainMessage::Player(PlayerMessage::Stop));
    pump_until(
        &mut emulator,
        &program,
        &mut receiver,
        &probe,
        "stopped after replay",
        Duration::from_secs(8),
        paused_guide,
    );
    let requests = server.requests.lock().unwrap().clone();
    assert!(!requests.is_empty());
    assert!(requests.iter().all(|r| r["authorized"] == true));
    let effects=api.channel_acceptance_effects().iter().map(|effect|json!({"command_id":effect.command_id,"directive":effect.directive,"watch_observation":effect.watch_observation})).collect::<Vec<_>>();
    let probe = probe.lock().unwrap();
    let moving = probe
        .presentations
        .iter()
        .filter(|p| {
            p["state"]["snapshot"]["state"] == "Playing"
                && p["colored_pixels"].as_u64().unwrap_or(0) > 5000
        })
        .collect::<Vec<_>>();
    assert!(
        moving.len() >= 6,
        "at least six submitted playing video frames"
    );
    assert!(
        moving.windows(2).any(|pair| pair[0]["video_region_fnv1a64"]
            != pair[1]["video_region_fnv1a64"]),
        "real video-region pixels must change"
    );
    for generation in [first_generation, interrupted_generation + 1] {
        let frames = moving
            .iter()
            .filter(|p| p["state"]["generation"].as_u64() == Some(generation))
            .collect::<Vec<_>>();
        assert!(
            frames.len() >= 3,
            "submitted playing frames for generation{generation}"
        );
        let first = frames.first().unwrap();
        let last = frames.last().unwrap();
        let wall = last["elapsed_ms"].as_u64().unwrap()
            - first["elapsed_ms"].as_u64().unwrap();
        let media = last["state"]["snapshot"]["position_ms"].as_u64().unwrap()
            - first["state"]["snapshot"]["position_ms"].as_u64().unwrap();
        assert!(
            wall >= 500 && media >= 750 && media <= wall + 750,
            "paced native position: generation{generation}, wall{wall}, media{media}"
        );
    }
    let report = json!({"status":"real decoder/controller gate passed; pixels require separate review","elapsed_seconds":started.elapsed().as_secs_f64(),"clip":clip,"clip_provenance":"target/design-study/channel-native-decoder-002/clip-provenance.json","mapping":mapping,"requests":requests,"first_ticket":first_ticket,"resume_ticket":resumed_ticket,"interrupted_resume_ticket":interrupted_ticket,"second_paused":second_paused,"paused":paused,"stopped":stopped,"commands":api.channel_acceptance_command_requests(),"effects":effects,"observations":probe.observations,"captures":probe.captures,"presentations":probe.presentations,"limits":["Isolated in-memory channel authority; no live account/database or provider.","Generated diagnostic clip substitutes for named library media; it proves decoding/presentation, not real-title availability.","One continuous Emulator lifetime with production playback/UI subscriptions; unrelated account/catalog background subscriptions excluded. Normal production video-widget redraws drain the actual GStreamer bus in a retained renderer; captures borrow current State. No injected position/duration/EOF or resolver bypass.","Save, Start, Resume, Next, Previous and both player lineups use pointer instructions. Pause/Back/Stop/ShowControls are production messages, not claimed keyboard/pointer coverage.","No EOF/Switch/broadcast/MPV/HDR/platform acceptance.","Applied watch_observation effects are recorded; durable watch-state persistence is untested."]});
    fs::write(
        evidence.join("run.json"),
        serde_json::to_vec_pretty(&report).unwrap(),
    )
    .unwrap();
    drop(probe);
    // Closing the owned test runtime drops the paused decoder and listener.
    drop(emulator);
}

mod continuation;
