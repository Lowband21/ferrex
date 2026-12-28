//! The wallpaper and the colors in the whole app. Somebody takes others, finds
//! them on every page, and again after the next start.
use super::*;
use ferrex_design::{
    palette::{Colors, Pairing, Palette, Rgb, Seed},
    wallpaper::Wallpaper,
};
use ferrex_player_ui::{
    domains::{
        settings::{
            persistence, sections::theme::ThemeMessage, state::SettingsSection,
        },
        ui::{
            collections::CollectionsMessage,
            messages::UiMessage,
            search_sessions::Message as Session,
            settings_ui::SettingsUiMessage,
            shell_ui::{Destination, UiShellMessage},
        },
    },
    infra::{shader_widgets, theme, wallpaper},
};
use std::{
    cell::{Cell, RefCell},
    collections::HashMap,
    rc::Rc,
    sync::Arc,
};

/// What there is to see after an update.
#[derive(Debug, Clone, Default)]
struct Seen {
    page: String,
    behind: Option<Arc<Wallpaper>>,
    share: f32,
    offers: Vec<u32>,
    small: usize,
    /// The color below everything.
    ground: Option<iced::Color>,
}

impl Seen {
    fn number(&self) -> Option<u32> {
        self.behind.as_ref().map(|painted| painted.number())
    }
}

/// The app as it is, with an eye on its state.
struct Watched<P> {
    inner: P,
    window: Cell<Option<window::Id>>,
    start: RefCell<Option<State>>,
    seen: Rc<RefCell<Seen>>,
}

impl<P> Watched<P> {
    fn look(&self, state: &State) {
        let now = state.domains.settings.theme.wallpaper;
        let offers = state.wallpapers.offers(now);
        let small = offers.iter();
        let small = small.filter(|one| state.wallpapers.small(**one).is_some());
        let ground = &state.domains.ui.state.background_shader_state;
        *self.seen.borrow_mut() = Seen {
            page: format!("{:?}", state.domains.ui.state.view),
            behind: state.wallpapers.behind().cloned(),
            share: wallpaper::share(state),
            small: small.count(),
            offers: offers.to_vec(),
            ground: Some(ground.color_transitions.primary.to),
        };
    }
}

impl<P: Program<State = State, Message = DomainMessage, Theme = Theme>> Program
    for Watched<P>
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
        let state = self.start.borrow_mut().take().unwrap();
        self.look(&state);
        (state, iced::Task::none())
    }

    fn update(
        &self,
        state: &mut State,
        message: DomainMessage,
    ) -> iced::Task<DomainMessage> {
        let task = self.inner.update(state, message);
        self.look(state);
        task
    }

    fn view<'a>(
        &self,
        state: &'a State,
        window: window::Id,
    ) -> iced::Element<'a, DomainMessage, Theme, Self::Renderer> {
        self.window.set(Some(window));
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

/// The app in a window, with somebody who uses it.
struct Visit<P>
where
    P: Program<State = State, Message = DomainMessage, Theme = Theme> + 'static,
{
    program: Watched<P>,
    emulator: Emulator<Watched<P>>,
    receiver: mpsc::Receiver<Event<Watched<P>>>,
    seen: Rc<RefCell<Seen>>,
    size: Size,
}

impl<P> Visit<P>
where
    P: Program<State = State, Message = DomainMessage, Theme = Theme> + 'static,
{
    fn new(inner: P, state: State, size: Size) -> Self {
        let seen = Rc::new(RefCell::new(Seen::default()));
        let program = Watched {
            inner,
            window: Cell::new(None),
            start: RefCell::new(Some(state)),
            seen: seen.clone(),
        };
        let mut fonts =
            iced_wgpu::graphics::text::font_system().write().unwrap();
        for font in program.settings().fonts {
            fonts.load_font(font);
        }
        drop(fonts);
        let (sender, mut receiver) = mpsc::channel(100);
        let mode = Mode::Immediate;
        let mut emulator =
            create_emulator(sender, &program, mode, size, None).unwrap();
        wait_until_ready(&mut emulator, &program, &mut receiver, None).unwrap();
        drop(emulator.view(&program));
        let window = program.window.get().unwrap();
        let mut visit = Self {
            program,
            emulator,
            receiver,
            seen,
            size,
        };
        visit.send(UiShellMessage::MainWindowOpened(window));
        visit.send(WindowUiMessage::WindowResized(size));
        visit
    }

    fn send(&mut self, message: impl Into<UiMessage>) {
        let message = DomainMessage::Ui(message.into());
        self.emulator.update(&self.program, message);
        self.settle();
    }

    fn click(&mut self, words: &str) {
        let click = format!("click \"{words}\"");
        let click = iced_test::Instruction::parse(&click).unwrap();
        self.emulator.run(&self.program, click);
        self.settle();
    }

    fn settle(&mut self) {
        let Self {
            program,
            emulator,
            receiver,
            ..
        } = self;
        settle(emulator, program, receiver, 100).unwrap();
    }

    /// Waits for what comes from other threads.
    fn until(&mut self, what: &str, holds: impl Fn(&Seen) -> bool) -> Seen {
        let end = Instant::now() + Duration::from_secs(60);
        loop {
            self.settle();
            let seen = self.seen.borrow().clone();
            if holds(&seen) {
                return seen;
            }
            assert!(Instant::now() < end, "{what}: {seen:?}");
        }
    }

    /// Looks at one page after the other, and at the settings last. What it
    /// brings back leaves out the page with the ready-made sets, which has the
    /// colors of all of them.
    fn walk(&mut self, name: &str) -> Vec<(&'static str, Vec<u8>)> {
        let mut pictures = Vec::new();
        for (page, open) in pages() {
            self.send(open);
            let name = format!("{name}-{page}");
            pictures.push((page, self.picture(&name)));
        }
        self.send(UiShellMessage::CloseSearch);
        self.send(SettingsUiMessage::ShowSettings);
        let section = SettingsSection::Playback;
        self.send(SettingsUiMessage::NavigateToSection(section));
        pictures.push(("settings", self.picture(&format!("{name}-settings"))));
        let section = SettingsSection::Theme;
        self.send(SettingsUiMessage::NavigateToSection(section));
        self.until("the small ones", |seen| seen.small == 6);
        self.picture(&format!("{name}-appearance"));
        pictures
    }

    /// The page as it is on the screen.
    fn picture(&self, name: &str) -> Vec<u8> {
        let settings = self.program.settings();
        let renderer = executor::block_on(<P::Renderer as Headless>::new(
            settings.default_font,
            settings.default_text_size,
            None,
        ));
        let theme = self.emulator.theme(&self.program).unwrap();
        let page = self.emulator.view(&self.program);
        let picture = drawn(page, renderer.unwrap(), &theme, self.size);
        keep(&picture, self.size, name);
        picture
    }
}

use iced_test::core::renderer::Headless;

/// Pages with the wallpaper behind them, and how somebody gets there.
fn pages() -> [(&'static str, UiShellMessage); 5] {
    let place = UiShellMessage::SelectDestination;
    [
        ("home", place(Destination::Home)),
        ("browse", place(Destination::BrowseAll)),
        ("collections", place(Destination::Collections)),
        ("channels", place(Destination::Channels)),
        ("search", UiShellMessage::OpenSearchOverlay),
    ]
}

/// Draws something a few times, until its pictures are there.
fn drawn<Message, Renderer: iced_test::core::Renderer + Headless>(
    content: iced::Element<'_, Message, Theme, Renderer>,
    mut renderer: Renderer,
    theme: &Theme,
    size: Size,
) -> Vec<u8> {
    use iced_test::{
        core::{clipboard, mouse, theme::Base},
        runtime::{UserInterface, user_interface::Cache},
    };
    let style = theme.base();
    let physical =
        iced_test::core::Size::new(size.width as u32, size.height as u32);
    let cache = Cache::default();
    let mut ui = UserInterface::build(content, size, cache, &mut renderer);
    let mut rgba = Vec::new();
    for _ in 0..3 {
        let redraw = window::Event::RedrawRequested(Instant::now());
        ui.update(
            &[iced_test::core::Event::Window(redraw)],
            mouse::Cursor::Unavailable,
            &mut renderer,
            &mut clipboard::Null,
            &mut Vec::new(),
        );
        let words = iced_test::core::renderer::Style {
            text_color: style.text_color,
        };
        let nowhere = mouse::Cursor::Unavailable;
        ui.draw(&mut renderer, theme, &words, nowhere);
        rgba = renderer.screenshot(physical, 1.0, style.background_color);
        thread::sleep(Duration::from_millis(40));
    }
    rgba
}

/// Writes a picture where whoever runs the test wants to see it.
fn keep(rgba: &[u8], size: Size, name: &str) {
    let Some(folder) = std::env::var_os("FERREX_DESIGN_CAPTURE_DIR") else {
        return;
    };
    let folder = PathBuf::from(folder);
    fs::create_dir_all(&folder).unwrap();
    let picture = window::Screenshot {
        rgba: rgba.to_vec().into(),
        size: iced_test::core::Size::new(size.width as u32, size.height as u32),
        scale_factor: 1.0,
    };
    write_png(&folder.join(format!("{name}.png")), &picture).unwrap();
}

/// The wallpaper with nothing in front of it.
pub(super) fn alone(
    painted: &Arc<Wallpaper>,
    share: f32,
    size: Size,
) -> Vec<u8> {
    let renderer = executor::block_on(<iced::Renderer as Headless>::new(
        iced::Font::DEFAULT,
        iced::Pixels(16.0),
        None,
    ));
    let painted = painted.clone();
    let content = shader_widgets::wallpaper::wallpaper::<()>(painted, share);
    drawn(content, renderer.unwrap(), &Theme::Dark, size)
}

/// Nothing covers the right edge of a page, so the wallpaper shows there.
pub(super) fn is_seen(page: &[u8], alone: &[u8], size: Size, name: &str) {
    let (width, height) = (size.width as usize, size.height as usize);
    for y in (height * 3 / 5..height * 9 / 10).step_by(10) {
        for x in width - 4..width - 1 {
            let point = 4 * (y * width + x);
            let [is, was] = [page, alone].map(|all| &all[point..point + 3]);
            let off = is.iter().zip(was).map(|(is, was)| is.abs_diff(*was));
            assert!(
                off.max() <= Some(1),
                "{name} covers the wallpaper at {x}, {y}: {is:?} for {was:?}"
            );
        }
    }
}

/// How far two pictures are apart, on average over all points.
fn apart(one: &[u8], other: &[u8]) -> f32 {
    let off = one.iter().zip(other);
    let off = off.map(|(one, other)| f32::from(one.abs_diff(*other)));
    off.sum::<f32>() / one.len() as f32
}

#[test]
#[ignore = "native renderer and isolated XDG directories required"]
fn native_wallpaper_is_behind_every_page_and_there_after_the_next_start() {
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let _context = runtime.enter();
    let config = AppConfig::new("http://127.0.0.1:9").with_test_stubs(true);
    let scenario = PlayerScenario::DesktopCollectionsManualEditor;
    let size = Size::new(1440.0, 900.0);

    let state = scenario.build(&config);
    let folder = state.domains.settings.folder.clone().unwrap();
    let mut visit = Visit::new(app::application(config.clone()), state, size);
    // The scene starts with a question, which darkens the page behind it.
    visit.send(CollectionsMessage::ToggleCreateForm);
    visit.send(UiShellMessage::SelectDestination(Destination::Home));
    let first = visit.until("the usual one", |seen| seen.number() == Some(0));
    let first = alone(&first.behind.unwrap(), first.share, size);
    is_seen(&visit.picture("1-home"), &first, size, "Home");

    // Others are painted once somebody looks for them.
    visit.send(SettingsUiMessage::ShowSettings);
    visit.click("Appearance");
    let before = visit.until("the small ones", |seen| seen.small == 6);
    visit.picture("2-appearance");
    let taken = before.offers[4];
    visit.send(SettingsUiMessage::Theme(ThemeMessage::Wallpaper(taken)));
    let after = visit.until("the one that somebody took", |seen| {
        seen.number() == Some(taken)
    });
    assert_eq!(after.offers, before.offers);
    let second = alone(&after.behind.unwrap(), after.share, size);
    // Nobody has to look closely to see that it is another one.
    let off = apart(&first, &second);
    assert!(off > 3.0, "the new one looks like the one before: {off}");
    visit.picture("3-taken");

    for (name, open) in pages() {
        visit.send(open);
        let picture = visit.picture(&format!("4-{name}"));
        is_seen(&picture, &second, size, name);
    }
    visit.send(UiMessage::SearchSession(Session::History));
    assert!(visit.seen.borrow().page.contains("History"));
    is_seen(&visit.picture("5-history"), &second, size, "The history");
    visit.send(UiShellMessage::CloseSearch);

    // More and less of it, at once.
    visit.send(UiShellMessage::SelectDestination(Destination::Home));
    for (percent, brighter) in [(100.0, true), (10.0, false)] {
        let shows = ThemeMessage::WallpaperShows(percent);
        visit.send(SettingsUiMessage::Theme(shows));
        let seen = visit.seen.borrow().clone();
        let picture = alone(&seen.behind.unwrap(), seen.share, size);
        let bright =
            |rgba: &[u8]| rgba.iter().map(|part| f32::from(*part)).sum::<f32>();
        assert_eq!(bright(&picture) > bright(&second), brighter);
        let name = format!("6-shows-{percent}");
        is_seen(&visit.picture(&name), &picture, size, &name);
    }
    visit.send(SettingsUiMessage::Theme(ThemeMessage::WallpaperShows(50.0)));
    visit.send(SettingsUiMessage::Theme(ThemeMessage::Keep));
    drop(visit);

    // The same one is there after the next start, and in a small window.
    let mut state = scenario.build(&config);
    persistence::open(&mut state, Some(folder.clone()));
    let small = Size::new(900.0, 600.0);
    let mut visit = Visit::new(app::application(config), state, small);
    visit.send(UiShellMessage::SelectDestination(Destination::Home));
    let seen =
        visit.until("the one of before", |seen| seen.number() == Some(taken));
    let again = alone(&seen.behind.unwrap(), seen.share, small);
    is_seen(&visit.picture("7-again"), &again, small, "The next start");
    fs::remove_dir_all(folder).unwrap();
}

/// The colors of surfaces, lines and words, and those that stand out.
fn tones(palette: &Palette) -> [(&'static str, Rgb); 18] {
    let p = palette;
    [
        ("well", p.well),
        ("canvas", p.canvas),
        ("track", p.track),
        ("panel", p.panel),
        ("raised", p.raised),
        ("hover", p.hover),
        ("selected", p.selected),
        ("pressed", p.pressed),
        ("seam", p.seam),
        ("strong seam", p.seam_strong),
        ("text", p.text),
        ("soft words", p.soft),
        ("dim words", p.dim),
        ("lit dim words", p.dim_lit),
        ("first", p.first),
        ("second", p.second),
        ("third", p.third),
        ("warm", p.warm),
    ]
}

/// How many points of a picture have each color.
fn counted(rgba: &[u8]) -> HashMap<[u8; 3], usize> {
    let mut counted = HashMap::new();
    for point in rgba.chunks_exact(4) {
        *counted.entry([point[0], point[1], point[2]]).or_default() += 1;
    }
    counted
}

#[test]
#[ignore = "native renderer and isolated XDG directories required"]
fn native_one_color_reaches_every_page_and_is_there_after_the_next_start() {
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let _context = runtime.enter();
    let config = AppConfig::new("http://127.0.0.1:9").with_test_stubs(true);
    let scenario = PlayerScenario::DesktopCollectionsManualEditor;
    let size = Size::new(1440.0, 900.0);
    let state = scenario.build(&config);
    let folder = state.domains.settings.folder.clone().unwrap();
    let mut visit = Visit::new(app::application(config.clone()), state, size);
    let before = visit.walk("drawn");

    let colors = Colors {
        seed: Seed {
            hue: 330.0,
            strength: 65.0,
            light: 72.0,
        },
        pairing: Pairing::Three,
        ..Colors::default()
    };
    let chosen = Palette::from(colors);
    let ground = |Rgb([r, g, b])| Some(iced::Color::from_rgb8(r, g, b));
    // Everything follows a handle that is still held.
    let halfway = Colors {
        pairing: Pairing::Split,
        ..colors
    };
    visit.send(SettingsUiMessage::Theme(ThemeMessage::Try(halfway)));
    let seen = visit.seen.borrow().ground;
    assert_eq!(seen, ground(Palette::from(halfway).canvas));
    visit.send(SettingsUiMessage::Theme(ThemeMessage::Choose(colors)));
    // The page from before the settings was left with the colors of before.
    for _ in 0..4 {
        if visit.seen.borrow().page.contains("Settings") {
            visit.send(UiShellMessage::NavigateBack);
        }
    }
    let seen = visit.seen.borrow().clone();
    assert!(!seen.page.contains("Settings"), "{}", seen.page);
    assert_eq!(seen.ground, ground(chosen.canvas));

    let after = visit.walk("chosen");
    let mut left = Vec::new();
    for ((page, before), (_, after)) in before.iter().zip(&after) {
        let [before, after] = [before, after].map(|rgba| counted(rgba));
        let all = after.values().sum::<usize>();
        let points = |of: &HashMap<[u8; 3], usize>, color: Rgb| {
            of.get(&color.0).copied().unwrap_or_default()
        };
        let drawn = tones(&Palette::DRAWN).into_iter().zip(tones(&chosen));
        for ((tone, old), (_, new)) in drawn {
            let shared = tones(&chosen).iter().any(|(_, new)| *new == old);
            let old_ones = points(&after, old);
            if !shared && old_ones > all / 2000 {
                left.push(format!("{page}: {old_ones} points of {tone}"));
            }
            // What was seen well then is seen as well now.
            let [then, now] = [points(&before, old), points(&after, new)];
            if !shared && then > all / 200 && now < then / 2 {
                left.push(format!("{page}: {now} of {then} points of {tone}"));
            }
        }
    }
    assert!(left.is_empty(), "{left:#?}");
    drop(visit);

    // The next start begins with the usual ones, and reads the others.
    theme::reset_accent();
    let mut state = scenario.build(&config);
    persistence::open(&mut state, Some(folder.clone()));
    assert_eq!(state.domains.settings.theme.colors, colors);
    let Rgb([r, g, b]) = chosen.first;
    assert_eq!(theme::accent(), iced::Color::from_rgb8(r, g, b));
    theme::reset_accent();
    fs::remove_dir_all(folder).unwrap();
}
