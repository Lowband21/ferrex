//! Run one Iced program on a television using SDL2 and OpenGL ES.
//! Only the event loop owns graphics resources. Tasks and subscriptions
//! communicate with it over Iced's bounded asynchronous action stream.
mod graphics;
mod input;
#[cfg(feature = "scroll-cache")]
pub mod scroll;
mod sdl;

use anyhow::{Result, ensure};
use graphics::Graphics;
use iced_program::{
    Program,
    core::{
        Event, Point, Renderer as _, Size, Theme, clipboard, event, mouse,
        renderer, theme, widget, window,
    },
    futures::{
        Executor, Runtime,
        futures::channel::{mpsc, oneshot},
        subscription,
    },
    runtime::{self, Action, Task, UserInterface, task, user_interface},
};
use iced_wgpu::Renderer;
use sdl::Window;
use std::time::{Duration, Instant};

const SIZE: Size = Size::new(1920., 1080.);
const FRAME: Duration = Duration::from_nanos(1_000_000_000 / 60);

/// Five-way navigation and optional shortcuts on a TV remote.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Remote {
    Up,
    Down,
    Left,
    Right,
    Enter,
    Back,
    Menu,
    Search,
    Play,
    Pause,
    PlayPause,
    Stop,
}

impl Remote {
    fn code(self) -> i32 {
        let mask = 1 << 30;
        match self {
            Self::Up => mask | 82,
            Self::Down => mask | 81,
            Self::Left => mask | 80,
            Self::Right => mask | 79,
            Self::Enter => 13,
            Self::Back => 27,
            Self::Menu => mask | 101,
            Self::Search => mask | 268,
            Self::Play => mask | 450,
            Self::Pause => mask | 72,
            Self::PlayPause => mask | 261,
            Self::Stop => mask | 260,
        }
    }
}

#[derive(Debug, Default)]
pub enum Command {
    #[default]
    Wait,
    Press(Remote),
    Standby(Duration),
    Capture,
    Done,
}

/// Optional test client. It can inspect application state but can only drive
/// the app by SDL events or capture a presented frame.
pub trait Driver<S> {
    fn active(&self) -> bool {
        true
    }
    fn next(&mut self, _state: &S) -> Result<Command> {
        Ok(Command::Wait)
    }
    fn capture(&mut self, _frame: window::Screenshot) -> Result<()> {
        Ok(())
    }
}

impl<S> Driver<S> for () {
    fn active(&self) -> bool {
        false
    }
}

/// Remote buttons address the TV controller, including when an editor
/// has keyboard focus. Ordinary typing and pointer events stay with Iced.
pub trait TvProgram: Program<Theme = Theme, Renderer = Renderer> {
    /// Native app transitions, separate from text field and keyboard focus.
    fn visibility(&self, _state: &mut Self::State, _visible: bool) {}
    fn memory_pressure(&self, _state: &mut Self::State) {}
    fn retained_scroll(&self) -> bool {
        false
    }
    fn system_keyboard(
        &self,
        _state: &Self::State,
        _cursor: mouse::Cursor,
    ) -> bool {
        true
    }
    fn remote(
        &self,
        state: &Self::State,
        id: window::Id,
        key: Remote,
        repeat: bool,
    ) -> Self::Message;
}

pub fn run<P: TvProgram>(program: P) -> Result<()> {
    run_with(program, &mut ())
}

pub fn run_with<P: TvProgram>(
    program: P,
    driver: &mut impl Driver<P::State>,
) -> Result<()> {
    Screen::open(&program)?.run_with(program, driver)
}

/// One SDL surface. Each run owns a new application and task runtime, so a
/// QA session can open several isolated examples in the same native window.
/// Field drop order keeps SDL's context current through the last GPU drop.
pub struct Screen {
    graphics: Graphics,
    win: Window,
    _instance: wgpu::Instance,
}

impl Screen {
    pub fn open(program: &impl TvProgram) -> Result<Self> {
        // Create wgpu's instance before SDL makes its own context current.
        let instance = wgpu::Instance::new(&wgpu::InstanceDescriptor {
            backends: wgpu::Backends::GL,
            ..Default::default()
        });
        let win = Window::open()?;
        let graphics = Graphics::open(
            &instance,
            &win,
            program.settings(),
            program.retained_scroll(),
        )?;
        Ok(Self {
            graphics,
            win,
            _instance: instance,
        })
    }
    pub fn run_with<P: TvProgram>(
        &mut self,
        program: P,
        driver: &mut impl Driver<P::State>,
    ) -> Result<()> {
        let Self { graphics, win, .. } = self;
        #[cfg(feature = "scroll-cache")]
        scroll::invalidate();
        let (sender, incoming) = mpsc::channel(128);
        let mut rt = Runtime::new(P::Executor::new()?, sender);
        let (state, boot) = rt.enter(|| program.boot());
        let mut display = Display::default();
        if let Some(settings) = program.window() {
            display
                .open(window::Id::unique(), settings.exit_on_close_request)?;
        }
        schedule(&mut rt, boot);
        let mut app = Application {
            incoming,
            state,
            program,
            rt,
            track: true,
            messages: Vec::new(),
        };
        let mut clock = FrameClock::new(Instant::now());
        let mut input = Vec::new();
        let mut resume_at = None;
        loop {
            let dirty = app.dispatch(&mut display, graphics, win)?;
            if display.exiting {
                break;
            }
            let Some(id) = display.id else {
                std::thread::sleep(Duration::from_millis(2));
                continue;
            };
            if dirty {
                clock.wake();
            }
            if resume_at.is_some_and(|at| Instant::now() >= at) {
                win.visibility(true)?;
                resume_at = None;
            }
            win.events(
                if display.hidden { 40 } else { clock.wait_ms() },
                &mut input,
            );
            for evt in input.drain(..) {
                let hidden = display.hidden;
                if matches!(evt, input::Event::MemoryPressure) {
                    app.program.memory_pressure(&mut app.state);
                }
                display.ingest(evt);
                if display.hidden != hidden {
                    app.program.visibility(&mut app.state, !display.hidden);
                }
                clock.wake();
            }
            if display.exiting {
                break;
            }
            let now = Instant::now();
            if display.hidden {
                win.keyboard(None);
                // Still notify subscriptions and run outstanding network and quit
                // work. A hidden app must not submit new frames to the compositor.
                for event in display.events.drain(..) {
                    app.rt.broadcast(subscription::Event::Interaction {
                        window: id,
                        event,
                        status: event::Status::Ignored,
                    });
                }
                continue;
            }
            if !clock.due(now) {
                continue;
            }
            let mut capture = false;
            match driver.next(&app.state)? {
                Command::Wait => {}
                Command::Press(key) => win.press(key)?,
                Command::Standby(duration) => {
                    win.visibility(false)?;
                    resume_at = Some(Instant::now() + duration);
                }
                Command::Capture => capture = true,
                Command::Done => break,
            }
            display.events.retain(|event| {
                let Some((key, pressed, repeat)) = input::remote(event) else {
                    return true;
                };
                if pressed {
                    app.messages
                        .push(app.program.remote(&app.state, id, key, repeat));
                }
                false
            });
            let request =
                app.frame(id, &mut display, graphics, win, capture, driver)?;
            clock.schedule(
                now,
                request,
                !app.messages.is_empty()
                    || !display.events.is_empty()
                    || driver.active(),
            );
        }
        if let Some(id) = display.id {
            app.rt.broadcast(subscription::Event::Interaction {
                window: id,
                event: Event::Window(window::Event::Closed),
                status: event::Status::Ignored,
            });
        }
        // All view resources must leave scope before SDL destroys the context.
        drop(display);
        drop(app);
        win.keyboard(None);
        Ok(())
    }
}

// A busy stream of task results must not defeat the 60 Hz cap. Quiet
// windows sleep until a redraw request, a timer, a task or input wakes them.
struct FrameClock {
    earliest: Instant,
    requested: Option<Instant>,
}

impl FrameClock {
    fn new(now: Instant) -> Self {
        Self {
            earliest: now,
            requested: Some(now),
        }
    }
    fn wake(&mut self) {
        self.requested = Some(self.earliest);
    }
    fn wait_ms(&self) -> i32 {
        // The Iced action queue and image worker are independent of SDL.
        // Wake periodically to check them without issuing idle frames.
        self.requested.map_or(16, |deadline| {
            let remaining = deadline.saturating_duration_since(Instant::now());
            remaining.as_micros().div_ceil(1000).min(16) as i32
        })
    }
    fn due(&self, now: Instant) -> bool {
        self.requested.is_some_and(|at| at <= now)
    }
    fn schedule(
        &mut self,
        now: Instant,
        request: window::RedrawRequest,
        messages: bool,
    ) {
        let earliest = now + FRAME;
        self.earliest = earliest;
        self.requested = match request {
            _ if messages => Some(earliest),
            window::RedrawRequest::NextFrame => Some(earliest),
            window::RedrawRequest::At(when) => Some(when.max(earliest)),
            window::RedrawRequest::Wait => None,
        };
    }
}

type Dispatch<E, M> = Runtime<E, mpsc::Sender<Action<M>>, Action<M>>;

// Drop order matters. Disconnect the receiver before shutting down the task
// executor, and release view state while its graphics context still exists.
struct Application<P: Program> {
    incoming: mpsc::Receiver<Action<P::Message>>,
    state: P::State,
    program: P,
    rt: Dispatch<P::Executor, P::Message>,
    track: bool,
    messages: Vec<P::Message>,
}

impl<P: TvProgram> Application<P> {
    fn dispatch(
        &mut self,
        display: &mut Display,
        graphics: &mut Graphics,
        win: &Window,
    ) -> Result<bool> {
        let mut dirty = graphics.notified();
        #[cfg(feature = "scroll-cache")]
        if dirty {
            scroll::invalidate();
        }
        // A busy download or network subscription must never starve SDL.
        for _ in 0..128 {
            let Ok(action) = self.incoming.try_recv() else {
                break;
            };
            dirty = true;
            match action {
                Action::Output(message) => self.messages.push(message),
                Action::Exit => display.exiting = true,
                Action::Window(request) => display.action(request, win)?,
                Action::Widget(op) => display.operations.push(op),
                Action::Reload => display.cache = user_interface::Cache::new(),
                Action::LoadFont { bytes, channel } => {
                    iced_wgpu::graphics::text::font_system()
                        .write()
                        .unwrap()
                        .load_font(bytes);
                    let _ = channel.send(Ok(()));
                }
                Action::Clipboard(runtime::clipboard::Action::Read {
                    channel,
                    ..
                }) => {
                    let _ = channel.send(None);
                }
                Action::Clipboard(runtime::clipboard::Action::Write {
                    ..
                }) => {}
                Action::System(runtime::system::Action::GetTheme(tx)) => {
                    let _ = tx.send(theme::Mode::Dark);
                }
                Action::System(runtime::system::Action::NotifyTheme(mode)) => {
                    self.rt.broadcast(subscription::Event::SystemThemeChanged(
                        mode,
                    ))
                }
                Action::System(runtime::system::Action::GetInformation(tx)) => {
                    let _ = tx.send(runtime::system::Information {
                        system_name: Some(std::env::consts::OS.to_string()),
                        system_kernel: None,
                        system_version: None,
                        system_short_version: None,
                        cpu_brand: String::new(),
                        cpu_cores: std::thread::available_parallelism()
                            .ok()
                            .map(Into::into),
                        memory_total: 0,
                        memory_used: None,
                        graphics_backend: "OpenGL ES".into(),
                        graphics_adapter: "SDL2".into(),
                    });
                }
                Action::Image(runtime::image::Action::Allocate(handle, tx)) => {
                    graphics.renderer.allocate_image(&handle, move |answer| {
                        let _ = tx.send(answer);
                    });
                }
            }
            if display.exiting {
                break;
            }
        }
        if display.exiting {
            return Ok(false);
        }
        if !self.messages.is_empty() {
            self.track = true;
            dirty = true;
            for m in self.messages.drain(..) {
                let task =
                    self.rt.enter(|| self.program.update(&mut self.state, m));
                schedule(&mut self.rt, task);
            }
        }
        if self.track {
            let requests = self
                .rt
                .enter(|| self.program.subscription(&self.state))
                .map(Action::Output);
            self.rt.track(subscription::into_recipes(requests));
            self.track = false;
        }
        Ok(dirty)
    }

    fn frame(
        &mut self,
        id: window::Id,
        display: &mut Display,
        graphics: &mut Graphics,
        win: &mut Window,
        capture: bool,
        driver: &mut impl Driver<P::State>,
    ) -> Result<window::RedrawRequest> {
        let now = Instant::now();
        display
            .events
            .push(Event::Window(window::Event::RedrawRequested(now)));
        let (outcome, statuses) = self.rt.enter(|| {
            let mut ui = UserInterface::build(
                self.program.view(&self.state, id),
                SIZE,
                std::mem::take(&mut display.cache),
                &mut graphics.renderer,
            );
            for mut op in display.operations.drain(..) {
                loop {
                    ui.operate(&graphics.renderer, op.as_mut());
                    match op.finish() {
                        widget::operation::Outcome::Chain(next) => op = next,
                        _ => break,
                    }
                }
            }
            let outcome = ui.update(
                &display.events,
                display.cursor,
                &mut graphics.renderer,
                &mut clipboard::Null,
                &mut self.messages,
            );
            let theme =
                self.program.theme(&self.state, id).unwrap_or(Theme::Dark);
            let style = self.program.style(&self.state, &theme);
            #[cfg(feature = "scroll-cache")]
            scroll::begin_frame();
            ui.draw(
                &mut graphics.renderer,
                &theme,
                &renderer::Style {
                    text_color: style.text_color,
                },
                display.cursor,
            );
            display.cache = ui.into_cache();
            outcome
        });
        for (event, status) in display.events.drain(..).zip(statuses) {
            self.rt.broadcast(subscription::Event::Interaction {
                window: id,
                event,
                status,
            });
        }
        let request = match outcome {
            user_interface::State::Updated {
                input_method,
                redraw_request,
                ..
            } => {
                let cursor = match input_method {
                    iced_program::core::InputMethod::Enabled {
                        cursor, ..
                    } if self
                        .program
                        .system_keyboard(&self.state, display.cursor) =>
                    {
                        Some(cursor)
                    }
                    _ => None,
                };
                if let Some(event) = win.keyboard(cursor) {
                    display.events.push(Event::InputMethod(event));
                }
                redraw_request
            }
            user_interface::State::Outdated => window::RedrawRequest::NextFrame,
        };
        if let Some(shot) =
            graphics.present(win, capture || !display.shots.is_empty())?
        {
            for tx in display.shots.drain(..) {
                let _ = tx.send(shot.clone());
            }
            if capture {
                driver.capture(shot)?;
            }
        }
        Ok(request)
    }
}

fn schedule<E: Executor, M: Send + 'static>(
    rt: &mut Dispatch<E, M>,
    task: Task<M>,
) {
    if let Some(stream) = task::into_stream(task) {
        rt.run(stream);
    }
}

#[derive(Default)]
struct Display {
    id: Option<window::Id>,
    exit_on_close: bool,
    exiting: bool,
    hidden: bool,
    cursor: mouse::Cursor,
    cache: user_interface::Cache,
    events: Vec<Event>,
    shots: Vec<oneshot::Sender<window::Screenshot>>,
    operations: Vec<Box<dyn widget::Operation>>,
}

impl Display {
    fn open(&mut self, id: window::Id, exit: bool) -> Result<()> {
        ensure!(self.id.is_none(), "TV mode has one full-screen window");
        self.id = Some(id);
        self.exit_on_close = exit;
        self.events.extend(
            [
                window::Event::Opened {
                    position: Some(Point::ORIGIN),
                    size: SIZE,
                },
                window::Event::Resized(SIZE),
                window::Event::Focused,
            ]
            .map(Event::Window),
        );
        Ok(())
    }
    fn ingest(&mut self, evt: input::Event) {
        match evt {
            input::Event::Expose => self
                .events
                .push(Event::Window(window::Event::Resized(SIZE))),
            input::Event::MemoryPressure => {
                #[cfg(feature = "scroll-cache")]
                scroll::invalidate();
            }
            input::Event::Visibility(visible) => {
                if self.hidden == visible {
                    self.hidden = !visible;
                    self.cursor = mouse::Cursor::Unavailable;
                    #[cfg(feature = "scroll-cache")]
                    scroll::invalidate();
                    self.events.push(Event::Window(if visible {
                        window::Event::Focused
                    } else {
                        window::Event::Unfocused
                    }));
                }
            }
            input::Event::Button {
                position,
                button,
                pressed,
            } if !self.hidden => {
                self.cursor = mouse::Cursor::Available(position);
                self.events
                    .push(Event::Mouse(mouse::Event::CursorMoved { position }));
                self.events.push(Event::Mouse(if pressed {
                    mouse::Event::ButtonPressed(button)
                } else {
                    mouse::Event::ButtonReleased(button)
                }));
            }
            input::Event::Button { .. } => {}
            input::Event::Iced(event) => {
                match &event {
                    Event::Mouse(_)
                    | Event::Keyboard(_)
                    | Event::InputMethod(_)
                        if self.hidden =>
                    {
                        return;
                    }
                    Event::InputMethod(
                        iced_program::core::input_method::Event::Commit(_),
                    ) => self.events.push(Event::InputMethod(
                        iced_program::core::input_method::Event::Preedit(
                            String::new(),
                            None,
                        ),
                    )),
                    Event::Window(window::Event::CloseRequested)
                        if self.exit_on_close =>
                    {
                        self.exiting = true
                    }
                    Event::Mouse(mouse::Event::CursorMoved { position }) => {
                        self.cursor = mouse::Cursor::Available(*position)
                    }
                    Event::Mouse(mouse::Event::CursorLeft)
                    | Event::Keyboard(_) => {
                        self.cursor = mouse::Cursor::Unavailable
                    }
                    _ => (),
                }
                self.events.push(event);
            }
        }
    }
    fn action(
        &mut self,
        request: runtime::window::Action,
        win: &Window,
    ) -> Result<()> {
        use runtime::window::Action as W;
        match request {
            W::Open(id, settings, reply) => {
                self.open(id, settings.exit_on_close_request)?;
                let _ = reply.send(id);
            }
            W::Close(id) if self.id == Some(id) => self.exiting = true,
            W::GainFocus(id) if self.id == Some(id) => win.focus(),
            W::GetLatest(reply) | W::GetOldest(reply) => {
                let _ = reply.send(self.id);
            }
            W::GetSize(id, reply) if self.id == Some(id) => {
                let _ = reply.send(SIZE);
            }
            W::GetMonitorSize(_, reply) => {
                let _ = reply.send(Some(SIZE));
            }
            W::GetMaximized(_, reply) => {
                let _ = reply.send(true);
            }
            W::GetMinimized(_, reply) => {
                let _ = reply.send(Some(self.hidden));
            }
            W::GetPosition(_, reply) => {
                let _ = reply.send(Some(Point::ORIGIN));
            }
            W::GetScaleFactor(_, reply) => {
                let _ = reply.send(1.0);
            }
            W::GetMode(_, reply) => {
                let _ = reply.send(window::Mode::Fullscreen);
            }
            W::GetRawId(_, reply) => {
                let _ = reply.send(u64::from(win.id()));
            }
            W::Screenshot(id, reply) if self.id == Some(id) => {
                self.shots.push(reply)
            }
            W::Resize(id, _) if self.id == Some(id) => {
                self.ingest(input::Event::Expose)
            }
            // Redraw and relayout requests already invalidate this frame.
            // There are no desktop decorations or additional surfaces.
            _ => {}
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_idle_window_only_draws_on_demand() {
        let now = Instant::now();
        let mut clock = FrameClock::new(now);
        assert!(clock.due(now));
        clock.schedule(now, window::RedrawRequest::Wait, false);
        assert!(!clock.due(now + Duration::from_secs(10)));
        clock.wake();
        assert!(!clock.due(now));
        assert!(clock.due(now + FRAME));
        let later = now + Duration::from_millis(300);
        clock.schedule(now, window::RedrawRequest::At(later), false);
        assert!(!clock.due(now + FRAME));
        assert!(clock.due(later));
        clock.schedule(now, window::RedrawRequest::At(later), true);
        assert!(clock.due(now + FRAME));
    }
    #[test]
    fn hiding_an_open_window_preserves_its_identity_and_focus_transitions() {
        let id = window::Id::unique();
        let mut display = Display::default();
        display.open(id, true).unwrap();
        display.events.clear();
        for visible in [false, false, true, true] {
            display.ingest(input::Event::Visibility(visible));
        }
        assert!(!display.hidden);
        assert_eq!(display.id, Some(id));
        assert!(matches!(
            &display.events[..],
            [
                Event::Window(window::Event::Unfocused),
                Event::Window(window::Event::Focused)
            ]
        ));
        display.ingest(input::Event::Iced(Event::Window(
            window::Event::CloseRequested,
        )));
        assert!(display.exiting);
    }
}
