//! The kit laid out as the pages of the server console.
//!
//! `cargo run -p ferrex-player-kit --example gallery` opens it in a window,
//! where seams drag and controls work. With `-- --shots DIRECTORY` it draws
//! every page in several sizes into PNG files instead and needs no window.

mod activity;
mod catalog;
mod fixtures;
mod overview;
mod parts;
mod review;
mod settings;
mod shots;
#[path = "../../tests/stage/mod.rs"]
mod stage;

use ferrex_design::palette::Colors;
use ferrex_player_kit::bar::{cell, foot, header};
use ferrex_player_kit::field;
use ferrex_player_kit::seam::{Change, Panes};
use ferrex_player_kit::workbench::{
    Rail, Room, STRIP, Workbench, rail, section, workbench,
};
use ferrex_player_kit::{
    Icon, Ink, Kit, Type, action, focus, icon, label, over, prose, ruled,
    scroll, use_palette,
};
use fixtures::Art;
use iced::keyboard::{self, Key, key::Named};
use iced::widget::Column;
use iced::{Element, Event, Font, Size, Subscription, Task, event, window};

/// The pages of the gallery.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Page {
    Overview,
    Activity,
    Libraries,
    Review,
    Catalog,
    Parts,
    Bars,
}

/// What can happen in the gallery.
#[derive(Debug, Clone)]
enum Message {
    Nothing,
    Go(Page),
    Pane(Change),
    Strip,
    Resized(Size),
    Tab { back: bool },
    Find(String),
    Library(usize),
    LibraryTab(usize),
    Setting(Option<usize>),
    Look(fixtures::Look),
    Every(String),
    Step(i32),
    Full(String),
    Keep(String),
    Folders(String),
    Skip(String),
    AddSkip,
    RemoveSkip(usize),
    Discard,
    Apply,
    Stream(Option<usize>),
    Candidate(usize),
    Doubt(usize),
    Row(usize),
    Sort(&'static str),
    Convert(bool),
    AtOnce(u8),
    Picture(fixtures::Picture),
    Space(f32),
    Colors(Colors),
    Genre,
    Pin(String),
    Secret(String),
    Reveal,
    Ask(bool),
    Scale(f32),
}

/// Everything the gallery remembers.
struct Gallery {
    kit: Kit,
    window: Size,
    page: Page,
    panes: Panes,
    art: Art,
    samples: Vec<Vec<f32>>,
    find: String,
    library: usize,
    library_tab: usize,
    setting: Option<usize>,
    look: fixtures::Look,
    every: String,
    full: String,
    keep: String,
    folders: String,
    skip: Vec<String>,
    skip_draft: String,
    stream: Option<usize>,
    candidate: usize,
    doubt: usize,
    row: Option<usize>,
    sort: (&'static str, bool),
    titles: Vec<fixtures::Title>,
    convert: bool,
    at_once: u8,
    picture: fixtures::Picture,
    space: f32,
    colors: Colors,
    drama: bool,
    pin: String,
    secret: String,
    revealed: bool,
    asking: bool,
}

impl Gallery {
    fn new(page: Page, window: Size, scale: f32) -> Self {
        Self {
            kit: Kit::new(scale),
            window,
            page,
            panes: Panes::default(),
            art: Art::load(),
            samples: fixtures::samples(),
            find: String::new(),
            library: 0,
            library_tab: 1,
            setting: Some(1),
            look: fixtures::Look::Timer,
            every: "5".into(),
            full: "15".into(),
            keep: "7".into(),
            folders: "8".into(),
            skip: ["part", "tmp", "!qB"].map(String::from).into(),
            skip_draft: String::new(),
            stream: Some(1),
            candidate: 0,
            doubt: 0,
            row: Some(3),
            sort: ("title", true),
            titles: fixtures::titles(4_000),
            convert: true,
            at_once: 0,
            picture: fixtures::Picture::Uhd,
            space: 34.0,
            colors: Colors::default(),
            drama: true,
            pin: "402".into(),
            secret: "tmdb-3f8c1b22".into(),
            revealed: false,
            asking: false,
        }
    }

    fn update(&mut self, message: Message) -> Task<Message> {
        match message {
            Message::Nothing => {}
            Message::Go(page) => self.page = page,
            Message::Pane(change) => self.panes.apply(change),
            Message::Strip => self.panes.toggle(&STRIP),
            Message::Resized(size) => self.window = size,
            Message::Tab { back } => {
                return if back {
                    iced::advanced::widget::operate(focus::previous())
                } else {
                    iced::advanced::widget::operate(focus::next())
                };
            }
            Message::Find(find) => self.find = find,
            Message::Library(library) => self.library = library,
            Message::LibraryTab(tab) => self.library_tab = tab,
            Message::Setting(setting) => self.setting = setting,
            Message::Look(look) => self.look = look,
            Message::Every(every) => self.every = every,
            Message::Step(step) => {
                let every = self.every.parse().unwrap_or(0) + step;
                self.every = every.clamp(1, 1440).to_string();
            }
            Message::Full(full) => self.full = full,
            Message::Keep(keep) => self.keep = keep,
            Message::Folders(folders) => self.folders = folders,
            Message::Skip(draft) => self.skip_draft = draft,
            Message::AddSkip => {
                let draft = std::mem::take(&mut self.skip_draft);
                if !draft.trim().is_empty() {
                    self.skip.push(draft.trim().to_owned());
                }
            }
            Message::RemoveSkip(index) => {
                self.skip.remove(index);
            }
            Message::Discard | Message::Apply => self.every = "2".into(),
            Message::Stream(stream) => self.stream = stream,
            Message::Candidate(candidate) => self.candidate = candidate,
            Message::Doubt(doubt) => self.doubt = doubt,
            Message::Row(row) => self.row = Some(row),
            Message::Sort(key) => {
                let rising = self.sort.0 != key || !self.sort.1;
                self.sort = (key, rising);
                fixtures::sort(&mut self.titles, key, rising);
            }
            Message::Convert(convert) => self.convert = convert,
            Message::AtOnce(films) => self.at_once = films,
            Message::Picture(picture) => self.picture = picture,
            Message::Space(space) => self.space = space,
            Message::Colors(colors) => {
                self.colors = colors;
                use_palette(colors.into());
            }
            Message::Genre => self.drama = !self.drama,
            Message::Pin(pin) => self.pin = pin,
            Message::Secret(secret) => self.secret = secret,
            Message::Reveal => self.revealed = !self.revealed,
            Message::Ask(asking) => self.asking = asking,
            Message::Scale(scale) => self.kit = Kit::new(scale),
        }
        Task::none()
    }

    fn view(&self) -> Element<'_, Message> {
        let page = match self.page {
            Page::Overview => overview::view(self),
            Page::Activity => activity::view(self),
            Page::Libraries => settings::view(self),
            Page::Review => review::view(self),
            Page::Catalog => catalog::view(self),
            Page::Parts => parts::view(self),
            Page::Bars => parts::bars(&self.kit),
        };
        over(page, self.asking.then(|| parts::question(self)))
    }

    fn room(&self) -> Room {
        Room::new(&self.kit, self.window)
    }

    /// The frame all pages share.
    fn bench<'a>(
        &'a self,
        main: impl Into<Element<'a, Message>>,
    ) -> Workbench<'a, Message, fn(Change) -> Message> {
        let kit = &self.kit;
        let search = field::search(
            kit,
            &self.find,
            "Find a setting, person, title or log line",
        )
        .shortcut("Ctrl K")
        .id("find")
        .on_input(Message::Find);
        let header = header(
            kit,
            [
                cell(kit, "Ferrex")
                    .icon(Icon::ChevronLeft)
                    .on_press(Message::Go(Page::Parts)),
                cell(kit, "Attic")
                    .strong()
                    .note("0.207.0", Ink::Dim)
                    .selected(true),
            ],
            search,
            [
                cell(kit, "2")
                    .strong()
                    .icon(Icon::TriangleAlert)
                    .ink(Ink::Attention)
                    .on_press(Message::Go(Page::Overview)),
                cell(kit, "Anna").on_press(Message::Nothing),
            ],
        );
        let open = !self.panes.is_collapsed(&STRIP);
        let foot = foot(
            kit,
            "19:58:02",
            "Films: 12 folders changed, 3 new titles found",
            [
                action(kit, "Films 41%").on_press(Message::Go(Page::Libraries)),
                action(kit, "Log")
                    .icon(if open {
                        Icon::ChevronDown
                    } else {
                        Icon::ChevronUp
                    })
                    .id("log")
                    .on_press(Message::Strip),
            ],
        );
        workbench(
            kit,
            self.room(),
            &self.panes,
            Message::Pane as fn(Change) -> Message,
            format!("{:?}", self.page),
            main,
        )
        .header(header)
        .rail(self.rail())
        .strip(foot, log(kit))
    }

    fn rail(&self) -> Rail<'_, Message> {
        let to = |page| (Message::Go(page), self.page == page);
        let (overview, on_overview) = to(Page::Overview);
        let (activity, on_activity) = to(Page::Activity);
        let (libraries, on_libraries) = to(Page::Libraries);
        let (review, on_review) = to(Page::Review);
        let (catalog, on_catalog) = to(Page::Catalog);
        let nothing = Message::Nothing;
        rail(&self.kit)
            .group(
                "Watch over",
                [
                    section(Icon::House, "Overview", overview)
                        .selected(on_overview),
                    section(Icon::Activity, "Activity", activity)
                        .count(3)
                        .selected(on_activity),
                    section(Icon::Clock, "Jobs", nothing.clone()).count(1),
                    section(Icon::AlignLeft, "Logs", nothing.clone()),
                ],
            )
            .group(
                "Manage",
                [
                    section(Icon::Library, "Libraries", libraries)
                        .attention(true)
                        .selected(on_libraries),
                    section(Icon::ListChecks, "Review", review)
                        .count(19)
                        .selected(on_review),
                    section(Icon::Users, "People", nothing.clone()).count(6),
                    section(Icon::SquarePlay, "Playback", nothing.clone()),
                    section(Icon::Tag, "Metadata", catalog)
                        .selected(on_catalog),
                ],
            )
            .group(
                "Server",
                [
                    section(Icon::Globe, "Network", nothing.clone()),
                    section(Icon::Archive, "Backups", nothing.clone())
                        .attention(true),
                    section(Icon::Plug, "Connections", nothing.clone()),
                    section(Icon::SlidersVertical, "All settings", nothing),
                ],
            )
    }
}

/// What the strip at the bottom pulls up, the latest first.
fn log(kit: &Kit) -> Element<'_, Message> {
    let lines = fixtures::LOG.iter().rev().map(|(time, ink, line)| {
        let words = iced::widget::row![
            label(kit, *time).size(Type::Small).mono().ink(Ink::Dim),
            label(kit, *line).size(Type::Small).mono().ink(*ink).fill(),
        ]
        .spacing(kit.px(14.0));
        ruled(kit, words).height(28.0).first().into()
    });
    scroll(kit, Column::with_children(lines)).into()
}

/// A short paragraph with a name, as inspectors have them.
fn note<'a>(kit: &Kit, name: &'a str, words: &'a str) -> Element<'a, Message> {
    Column::new()
        .push(label(kit, name).size(Type::Small).ink(Ink::Text).strong())
        .push(prose(kit, words, Type::Small, Ink::Soft))
        .spacing(kit.px(3.0))
        .into()
}

/// A device and who sits before it.
fn who<'a>(kit: &Kit, sign: Icon, words: &'a str) -> Element<'a, Message> {
    iced::widget::row![
        icon(kit, sign).ink(Ink::Dim),
        label(kit, words).size(Type::Small).ink(Ink::Soft).fill(),
    ]
    .spacing(kit.px(9.0))
    .align_y(iced::Alignment::Center)
    .into()
}

fn listen(
    event: Event,
    status: event::Status,
    _: window::Id,
) -> Option<Message> {
    match event {
        Event::Window(window::Event::Resized(size)) => {
            Some(Message::Resized(size))
        }
        Event::Keyboard(keyboard::Event::KeyPressed {
            key: Key::Named(Named::Tab),
            modifiers,
            ..
        }) if status == event::Status::Ignored => Some(Message::Tab {
            back: modifiers.shift(),
        }),
        Event::Keyboard(keyboard::Event::KeyPressed {
            key: Key::Character(key),
            modifiers,
            ..
        }) if modifiers.command() => match key.as_str() {
            "1" => Some(Message::Scale(1.0)),
            "2" => Some(Message::Scale(1.5)),
            "3" => Some(Message::Scale(2.0)),
            _ => None,
        },
        _ => None,
    }
}

fn main() -> iced::Result {
    let mut arguments = std::env::args().skip(1);
    if arguments.next().as_deref() == Some("--shots") {
        let directory = arguments.next().unwrap_or_else(|| ".".into());
        shots::take(directory.as_ref(), arguments.next().as_deref());
        return Ok(());
    }
    ferrex_player_kit::typeface::bring();
    let window = Size::new(1440.0, 900.0);
    iced::application(
        move || Gallery::new(Page::Overview, window, 1.0),
        Gallery::update,
        Gallery::view,
    )
    .title("Ferrex kit")
    .subscription(|_| -> Subscription<Message> { event::listen_with(listen) })
    .font(lucide_icons::lucide_font_bytes())
    .default_font(Font::with_name("Inter"))
    .window_size(window)
    .run()
}
