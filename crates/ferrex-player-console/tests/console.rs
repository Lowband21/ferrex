//! The console in a window without a window: fed with answers as a server
//! gives them, pressed like a person would, and drawn page by page.
//!
//! Set `FERREX_CONSOLE_PICTURES` to a folder to keep what was drawn.

use ferrex_console::{
    access::Access,
    activity,
    ask::{Answer, Ask},
    clock::Clock,
    connections::{
        Connections, Part,
        draft::{Blank, Edit as Fill, Way},
    },
    desk::{self, Message as Do, Place, Subject, Tab},
    libraries::Edit as Change,
    page::{MENU, Page},
    people::Edit,
    question::Question,
    sample::{
        NOW, answer, changes, connections, coverage, devices, history, jobs,
        key, libraries, news, only_people, only_reads, people, place, poster,
        reply, settings, statistics,
    },
};
use ferrex_player_console::{Effect, Message, Window};
use ferrex_player_kit::{Kit, Panes, focus};
use ferrex_settings::Value;
use iced::{
    Event, Point, Rectangle, Size, Vector,
    advanced::widget::{
        Id, Operation,
        operation::{self, Focusable, Outcome, Scrollable},
    },
    event::Status,
    keyboard::{Key, Modifiers, key::Named},
    mouse,
    time::Instant,
    widget::image::Handle,
};
use iced_test::{
    Selector,
    core::clipboard,
    runtime::{
        UserInterface,
        user_interface::{Cache, State},
    },
    selector::Candidate,
};
use serde::Serialize;
use std::{collections::HashSet, path::PathBuf};
use uuid::Uuid;

#[path = "../../ferrex-player-kit/tests/stage/mod.rs"]
mod stage;
use stage::Stage;

const BACKUP: &str = "ferrex-20261224-030000-schedule.tar";

/// The usual size of the text, and the largest one that all of it is made for.
const USUAL: f32 = 1.0;
const LARGE: f32 = 1.5;

/// The button beside a secret. Tab goes past it, because Ctrl+H does the same
/// while the secret is being typed.
const EYE: &str = "Show or hide";

fn ok(data: &impl Serialize) -> Answer {
    Ok((200, answer(data)))
}

/// A console that has not heard anything yet.
fn window(access: Access) -> Window {
    let place = Place {
        server: "Attic".into(),
        person: "Anna".into(),
    };
    Window::new(place, access, Panes::default())
}

/// A console that has heard from its server.
fn desk() -> Window {
    let mut desk = window(Access::all());
    for message in news() {
        act(&mut desk, message);
    }
    if let Some(folder) = std::env::var_os("FERREX_CONSOLE_ART") {
        for number in 1..=5_u128 {
            let file = PathBuf::from(&folder).join(format!("{number}.jpg"));
            let picture = Handle::from_bytes(std::fs::read(file).unwrap());
            let wide = activity::picture(Uuid::from_u128(number));
            for address in [poster(number), wide] {
                desk.update(Message::Picture(address, picture.clone()));
            }
        }
    }
    desk
}

/// Does something on the desk, and returns what it asks for.
fn act(window: &mut Window, message: Do) -> Vec<desk::Effect> {
    let effects = window.update(Message::Desk(message));
    let effects = effects.into_iter().filter_map(|effect| match effect {
        Effect::Desk(effect) => Some(effect),
        Effect::KeepPanes(_) => None,
    });
    effects.collect()
}

/// Has the server answer what the desk asks, and what it asks because of
/// that. It never asks for what the account may not do.
fn settle(window: &mut Window, mut effects: Vec<desk::Effect>) {
    while let Some(effect) = effects.pop() {
        let desk::Effect::Ask(request) = effect else {
            continue;
        };
        let (method, path) = (request.method, &request.path);
        assert!(window.console.access.allows(method, path), "{path}");
        if let Some(answer) = reply(&request) {
            effects.extend(act(window, Do::Answered(request.ask, answer)));
        }
    }
}

/// Does something, and waits until the server has answered.
fn go(window: &mut Window, message: Do) {
    let effects = act(window, message);
    settle(window, effects);
}

/// Every page as somebody finds it who uses it.
fn tour(kit: Kit, mut show: impl FnMut(&str, &Window, &Kit, Size)) {
    let usual = Size::new(1440.0, 900.0);
    let mut desk = desk();
    show("overview", &desk, &kit, usual);
    show("overview-wide", &desk, &kit, Size::new(2560.0, 1080.0));
    show("overview-small", &desk, &kit, Size::new(900.0, 640.0));

    act(&mut desk, Do::Look(Subject::Stream(key(2))));
    assert_eq!(desk.page(), Page::Activity, "a tile leads to its details");
    show("activity", &desk, &kit, usual);
    show("activity-small", &desk, &kit, Size::new(900.0, 640.0));
    let stop = Question::Stop {
        key: key(2),
        person: "Ben".into(),
        title: "Spirited Away".into(),
    };
    act(&mut desk, Do::Ask(stop));
    show("activity-question", &desk, &kit, usual);
    act(&mut desk, Do::No);
    act(&mut desk, Do::Tab(Tab::Statistics));
    act(&mut desk, Do::Answered(Ask::Statistics, ok(&statistics())));
    show("statistics", &desk, &kit, Size::new(1440.0, 1100.0));
    let effects = act(&mut desk, Do::Tab(Tab::History));
    show("history-asking", &desk, &kit, usual);
    let ask = effects.into_iter().find_map(|effect| match effect {
        desk::Effect::Ask(one) if matches!(one.ask, Ask::Viewing(_)) => {
            Some(one.ask)
        }
        _ => None,
    });
    act(&mut desk, Do::Answered(ask.unwrap(), ok(&history())));
    desk.update(Message::Strip);
    show("history-and-log", &desk, &kit, usual);
    desk.update(Message::Strip);

    let failed = jobs().failed.remove(0).which;
    act(&mut desk, Do::Open(Page::Jobs));
    act(&mut desk, Do::Look(Subject::Failure(failed)));
    show("jobs", &desk, &kit, usual);

    act(&mut desk, Do::Open(Page::Log));
    act(&mut desk, Do::Look(Subject::Line(238)));
    show("log", &desk, &kit, usual);

    act(&mut desk, Do::Open(Page::Backups));
    act(&mut desk, Do::Look(Subject::Backup(BACKUP.into())));
    show("backups", &desk, &kit, usual);

    let shelves = libraries().all;
    act(&mut desk, Do::Look(Subject::Library(shelves[1].id)));
    assert_eq!(desk.page(), Page::Libraries, "a tile leads to its details");
    show("libraries", &desk, &kit, usual);
    show("libraries-small", &desk, &kit, Size::new(900.0, 640.0));
    act(&mut desk, Do::Look(Subject::Library(shelves[2].id)));
    show("libraries-trouble", &desk, &kit, usual);
    act(&mut desk, Do::WriteLibrary(None));
    let begin = Ask::Folders(String::new());
    act(&mut desk, Do::Answered(begin, ok(&place())));
    act(
        &mut desk,
        Do::EditLibrary(Change::Take("/mnt/media/Films".into())),
    );
    act(&mut desk, Do::LookInto(None));
    let again = Ask::Folders(String::new());
    act(&mut desk, Do::Answered(again, ok(&place())));
    show("libraries-new", &desk, &kit, usual);
    act(&mut desk, Do::EditLibrary(Change::Regular(false)));
    act(&mut desk, Do::Tab(Tab::Scanning));
    show("libraries-question", &desk, &kit, usual);
    act(&mut desk, Do::Yes);
    act(
        &mut desk,
        Do::Type("scanning.watch.every".into(), "5".into()),
    );
    let history = Ask::History("scanning.watch.every".into());
    act(&mut desk, Do::Answered(history, ok(&Vec::<()>::new())));
    show("libraries-scanning", &desk, &kit, usual);

    let effects = act(&mut desk, Do::Open(Page::Review));
    settle(&mut desk, effects);
    show("review", &desk, &kit, usual);
    show("review-small", &desk, &kit, Size::new(900.0, 640.0));
    let effects = act(&mut desk, Do::Pick("export".into()));
    settle(&mut desk, effects);
    show("review-nothing", &desk, &kit, usual);
    for also in ["himmel", "the-fall"] {
        act(&mut desk, Do::Also(also.into()));
    }
    show("review-together", &desk, &kit, usual);

    act(&mut desk, Do::Open(Page::AllSettings));
    act(&mut desk, Do::Section("sign_in".into()));
    show("settings", &desk, &kit, usual);
    act(&mut desk, Do::Search("time".into()));
    show("search", &desk, &kit, usual);

    act(&mut desk, Do::Open(Page::Playback));
    let phone = devices()[1].id.to_string();
    act(&mut desk, Do::Look(Subject::Device(phone.clone())));
    act(
        &mut desk,
        Do::Answered(Ask::Coverage(phone), ok(&coverage())),
    );
    show("playback", &desk, &kit, usual);

    act(&mut desk, Do::Open(Page::People));
    let anna = people().accounts.remove(0).id;
    act(&mut desk, Do::Look(Subject::Account(anna)));
    show("people", &desk, &kit, usual);
    let tall = Size::new(1440.0, 1800.0);
    let clara = people().accounts.remove(2).id;
    act(&mut desk, Do::Look(Subject::Account(clara)));
    show("people-rights", &desk, &kit, usual);
    act(&mut desk, Do::AllRights(true));
    show("people-rights-all", &desk, &kit, tall);
    act(&mut desk, Do::WriteAccount(Some(clara)));
    let password = Edit::Password("secret words".into());
    for edit in [password, Edit::Active(false)] {
        act(&mut desk, Do::EditAccount(edit));
    }
    show("people-change", &desk, &kit, tall);
    act(&mut desk, Do::AllRights(false));
    act(&mut desk, Do::WriteAccount(None));
    act(&mut desk, Do::Yes);
    act(&mut desk, Do::EditAccount(Edit::Name("Dora".into())));
    act(&mut desk, Do::EditAccount(Edit::Everything(false)));
    show("people-new", &desk, &kit, usual);
    act(&mut desk, Do::Tab(Tab::Rules));
    act(&mut desk, Do::Yes);
    show("people-rules", &desk, &kit, usual);
    act(&mut desk, Do::Tab(Tab::Changes));
    act(&mut desk, Do::Answered(Ask::Changes(1), ok(&changes())));
    let first = changes().changes.remove(0).id;
    act(&mut desk, Do::Look(Subject::Change(first)));
    show("people-changes", &desk, &kit, usual);

    let tall = Size::new(1440.0, 1100.0);
    act(&mut desk, Do::Open(Page::Connections));
    show("connections", &desk, &kit, usual);
    show("connections-small", &desk, &kit, Size::new(900.0, 640.0));
    for (at, name) in [(1, "connections-program"), (2, "connections-by-hand")] {
        let id = connections().programs[at].id.clone();
        act(&mut desk, Do::Look(Subject::Connection(Part::Program, id)));
        show(name, &desk, &kit, usual);
    }
    act(&mut desk, Do::Connect(Part::Program));
    go(&mut desk, Do::EditConnection(Fill::Way(Way::Hand)));
    act(&mut desk, typed(Blank::Name, "TV recorder"));
    show("connections-name", &desk, &kit, usual);
    go(&mut desk, Do::SaveConnection);
    show("connections-address", &desk, &kit, usual);
    act(&mut desk, Do::Close);
    act(&mut desk, Do::Connect(Part::Program));
    act(&mut desk, typed(Blank::Address, "http://nas:8080"));
    act(&mut desk, typed(Blank::Key, "0123456789abcdef"));
    show("connections-new", &desk, &kit, usual);
    let effects = act(&mut desk, Do::TryDraft);
    settle(&mut desk, effects);
    show("connections-found", &desk, &kit, tall);
    let family = connections().targets[1].id.clone();
    act(
        &mut desk,
        Do::Look(Subject::Connection(Part::Target, family)),
    );
    act(&mut desk, Do::Yes);
    show("connections-messages", &desk, &kit, usual);
    act(&mut desk, Do::Connect(Part::Target));
    act(
        &mut desk,
        typed(Blank::Address, "https://ntfy.sh/attic-8Fq2v"),
    );
    let refused = r#"{"error":{"message":"It does not accept the token"}}"#;
    let refused = Ok((422, refused.to_owned()));
    let effects = act(&mut desk, Do::TryDraft);
    let [desk::Effect::Ask(test)] = effects.as_slice() else {
        panic!()
    };
    act(&mut desk, Do::Answered(test.ask.clone(), refused));
    show("connections-place", &desk, &kit, tall);
    act(&mut desk, Do::Tab(Tab::Keys));
    act(&mut desk, Do::Yes);
    act(&mut desk, Do::Connect(Part::Key));
    act(&mut desk, typed(Blank::Name, "Homepage"));
    show("connections-key", &desk, &kit, usual);
    let effects = act(&mut desk, Do::SaveConnection);
    settle(&mut desk, effects);
    show("connections-key-made", &desk, &kit, usual);
    act(&mut desk, Do::Close);
    let nothing = ok(&Connections::default());
    act(&mut desk, Do::Answered(Ask::Connections, nothing));
    show("connections-first", &desk, &kit, usual);

    for page in [Page::Metadata, Page::Network] {
        act(&mut desk, Do::Open(page));
        show(page.name(), &desk, &kit, usual);
    }
}

/// Something that a part of a page explains.
fn something(page: Page, tab: Tab) -> Option<Subject> {
    Some(match (page, tab) {
        (Page::Activity, Tab::Now) => Subject::Stream(key(2)),
        (Page::Jobs, _) => Subject::Failure(jobs().failed.remove(0).which),
        (Page::Log, _) => Subject::Line(238),
        (Page::Backups, _) => Subject::Backup(BACKUP.into()),
        (Page::Playback, _) => Subject::Device(devices()[1].id.to_string()),
        (Page::Libraries, Tab::Scanning) => {
            Subject::Setting("scanning.watch.every".into())
        }
        (Page::People, Tab::Accounts) => {
            Subject::Account(people().accounts.remove(2).id)
        }
        (Page::People, Tab::Changes) => {
            Subject::Change(changes().changes.remove(0).id)
        }
        _ => return None,
    })
}

/// What somebody finds who may do less: every part of the pages that open for
/// them, with something explained, a page that does not open, and the forms
/// that they may fill in.
fn visit(
    who: &str,
    access: Access,
    kit: Kit,
    mut show: impl FnMut(&str, &Window, &Kit, Size),
) {
    let mut desk = window(access.clone());
    go(&mut desk, Do::Tick(Clock::new(NOW, 60)));
    let all = || MENU.iter().flat_map(|group| group.pages).copied();
    let open = all().filter(|page| access.opens(*page));
    let closed = all().find(|page| !access.opens(*page));
    for page in open.chain(closed) {
        let tabs = access.tabs(page).skip(1).map(Do::Tab);
        let steps = std::iter::once(Do::Open(page)).chain(tabs);
        for (part, step) in steps.enumerate() {
            go(&mut desk, step);
            if let Some(subject) = something(page, desk.tab) {
                go(&mut desk, Do::Look(subject));
            }
            let name = format!("{who}-{}-{part}", page.name());
            show(&name, &desk, &kit, Size::new(1440.0, 900.0));
        }
    }
    let clara = people().accounts.remove(2).id;
    for (form, account) in [("change", Some(clara)), ("new", None)] {
        go(&mut desk, Do::Open(Page::People));
        let write = Do::WriteAccount(account);
        if !desk.may(&write) {
            continue;
        }
        go(&mut desk, write);
        go(&mut desk, Do::AllRights(true));
        let tall = Size::new(1440.0, 1800.0);
        show(&format!("{who}-{form}"), &desk, &kit, tall);
    }
}

/// What two people find who may do less.
fn visits(kit: Kit, mut show: impl FnMut(&str, &Window, &Kit, Size)) {
    visit("only-reads", only_reads(), kit, &mut show);
    visit("only-people", only_people(), kit, &mut show);
}

/// All of it.
fn everywhere(text: f32, mut show: impl FnMut(&str, &Window, &Kit, Size)) {
    tour(Kit::new(text), &mut show);
    visits(Kit::new(text), &mut show);
}

#[test]
fn every_page_can_be_drawn() {
    let mut stage = Stage::new(1440.0, 900.0);
    let folder = std::env::var_os("FERREX_CONSOLE_PICTURES");
    for (text, also) in [(USUAL, ""), (LARGE, "-large-text")] {
        everywhere(text, |name, desk, kit, size| {
            stage.reset(size);
            // The first frames ask for images and fonts, and later ones have
            // them.
            let before = if folder.is_some() { 6 } else { 0 };
            for _ in 0..before {
                stage.draw(desk.view(kit));
            }
            let pixels = stage.draw(desk.view(kit));
            let first = &pixels[..4];
            let drawn = pixels.chunks(4).any(|pixel| pixel != first);
            assert!(drawn, "{name}{also} is empty");
            let Some(folder) = &folder else { return };
            let file = PathBuf::from(folder).join(format!("{name}{also}.png"));
            let (width, height) = (size.width as u32, size.height as u32);
            image::RgbaImage::from_raw(width, height, pixels)
                .unwrap()
                .save(file)
                .unwrap();
        });
    }
}

/// Something that takes the keyboard.
#[derive(Debug, Clone, PartialEq)]
struct Stop {
    id: Option<Id>,
    /// Where it lies on the page, whether or not that is scrolled there.
    bounds: Rectangle,
    /// What the window shows of it.
    place: Rectangle,
    /// Whether the keyboard is here.
    held: bool,
}

/// Somebody with nothing but a keyboard, in front of a page.
struct Walk<'a, 'b> {
    page: &'a mut stage::Page<'b, Message>,
    renderer: &'a mut iced::Renderer,
    size: Size,
    /// The time in all pictures, so that they differ by nothing that moves.
    now: Instant,
    /// What they could not do or see.
    wrong: Vec<String>,
}

impl Walk<'_, '_> {
    fn all<T: Clone + Send>(
        &mut self,
        select: impl FnMut(Candidate<'_>) -> Option<T> + Send,
    ) -> Vec<T> {
        let mut all = select.find_all();
        self.page
            .operate(self.renderer, &mut operation::black_box(&mut all));
        match all.finish() {
            Outcome::Some(all) => all,
            _ => Vec::new(),
        }
    }

    /// Everything that takes the keyboard, in the order of Tab.
    fn stops(&mut self) -> Vec<Stop> {
        self.all(|one| match one {
            Candidate::Focusable {
                id,
                bounds,
                visible_bounds,
                state,
            } => Some(Stop {
                id: id.cloned(),
                bounds,
                place: visible_bounds.unwrap_or_default(),
                held: state.is_focused(),
            }),
            _ => None,
        })
    }

    /// Tells the page what happens. Returns whether anything took it, and what
    /// that says.
    fn send(&mut self, event: Event) -> (bool, Vec<Message>) {
        let mut said = Vec::new();
        let (_, taken) = self.page.update(
            &[event],
            mouse::Cursor::Unavailable,
            self.renderer,
            &mut clipboard::Null,
            &mut said,
        );
        (taken == [Status::Captured], said)
    }

    fn press(
        &mut self,
        key: Key,
        modifiers: Modifiers,
    ) -> (bool, Vec<Message>) {
        let text = match &key {
            Key::Character(letter) => Some(letter.clone()),
            _ => None,
        };
        self.send(stage::pressed(key, modifiers, text))
    }

    fn tab(&mut self, back: bool) {
        let shift = if back {
            Modifiers::SHIFT
        } else {
            Modifiers::empty()
        };
        let (taken, _) = self.press(Key::Named(Named::Tab), shift);
        // A question moves the keyboard itself, and elsewhere the app does.
        match (taken, back) {
            (true, _) => {}
            (_, true) => {
                stage::run(self.page, self.renderer, focus::previous::<()>());
            }
            _ => stage::run(self.page, self.renderer, focus::next::<()>()),
        }
    }

    /// Whether the keyboard is at one of the stops, and nowhere else.
    fn reached(&mut self, at: usize) -> Option<Stop> {
        let all = self.stops();
        let held: Vec<_> = all.iter().filter(|stop| stop.held).collect();
        let meant = all.get(at);
        if let [one] = held[..]
            && Some(one) == meant
        {
            return Some(one.clone());
        }
        let wrong = format!("Tab leads to {held:?} and not to {meant:?}");
        self.wrong.push(wrong);
        None
    }

    /// Whether all of a stop is to be seen, or as much of it as the area
    /// around it has room for.
    fn is_in_sight(&mut self, stop: &Stop) -> bool {
        let mut areas = self.all(|one| match one {
            Candidate::Scrollable { visible_bounds, .. } => visible_bounds,
            _ => None,
        });
        areas.push(Rectangle::with_size(self.size));
        let (whole, place) = (stop.bounds, stop.place);
        areas.into_iter().any(|area| {
            place.is_within(&area.expand(1.0))
                && place.width >= whole.width.min(area.width) - 1.0
                && place.height >= whole.height.min(area.height) - 1.0
        })
    }

    fn picture(&mut self) -> Vec<u8> {
        let cursor = mouse::Cursor::Unavailable;
        let (now, size) = (self.now, self.size);
        stage::frame(self.page, self.renderer, cursor, now, size, 0.5)
    }

    /// Whether anybody can tell that the keyboard is at a stop.
    fn shows(&mut self, at: usize, place: Rectangle) -> bool {
        // A hint that opens beside it could pass for its ring. The wheel keeps
        // hints shut.
        let delta = mouse::ScrollDelta::Lines { x: 0.0, y: 0.0 };
        self.send(Event::Mouse(mouse::Event::WheelScrolled { delta }));
        let with = self.picture();
        stage::run(self.page, self.renderer, Give { to: None, at: 0 });
        let without = self.picture();
        self.give(at);
        // The ring of some controls lies a little outside of them.
        let window = Rectangle::with_size(self.size);
        let Some(around) = place.expand(16.0).intersection(&window) else {
            return false;
        };
        let pixel = |at: f32| (at / 2.0) as usize;
        let wide = pixel(self.size.width);
        let (left, right) = (pixel(around.x), pixel(around.x + around.width));
        let mut lines = pixel(around.y)..pixel(around.y + around.height);
        lines.any(|y| {
            let line = 4 * (y * wide + left)..4 * (y * wide + right);
            let mut both = with[line.clone()].iter().zip(&without[line]);
            both.any(|(with, without)| with.abs_diff(*without) > 40)
        })
    }

    /// Whether the key for it shows or hides a secret here.
    fn reveals(&mut self) -> bool {
        let key = Key::Character("h".into());
        // This is the text that a window sends with it.
        let text = Some("\u{8}".into());
        let (_, said) = self.send(stage::pressed(key, Modifiers::CTRL, text));
        matches!(said[..], [Message::Desk(Do::Reveal(_))])
    }

    fn give(&mut self, to: usize) {
        let give = Give {
            to: Some(to),
            at: 0,
        };
        stage::run(self.page, self.renderer, give);
    }

    /// Whether some key does something at a stop.
    fn works(&mut self, at: usize) -> bool {
        let keys = [
            Key::Named(Named::Enter),
            Key::Named(Named::Space),
            Key::Character("7".into()),
            Key::Named(Named::ArrowDown),
            Key::Named(Named::ArrowUp),
            Key::Named(Named::ArrowLeft),
            Key::Named(Named::ArrowRight),
        ];
        let works = keys.into_iter().any(|key| {
            let (taken, _) = self.press(key, Modifiers::empty());
            // In a list the arrow keys only lead to its neighbour.
            taken && self.stops()[at].held
        });
        // This closes a list that opened.
        self.press(Key::Named(Named::Escape), Modifiers::empty());
        self.give(at);
        works
    }

    /// Goes to every stop and back again, and tries all of them. Those that
    /// were drawn before are not drawn again.
    fn through(&mut self, drawn: &mut HashSet<String>) -> Option<()> {
        // A question takes the keyboard when it is drawn.
        self.picture();
        let all = self.stops();
        let count = all.len();
        let start = all.iter().position(|stop| stop.held);
        let start = start.map_or(0, |at| at + 1);
        let way: Vec<_> = (0..count).map(|at| (start + at) % count).collect();
        let mut revealed = 0;
        for at in &way {
            self.tab(false);
            let stop = self.reached(*at)?;
            if !self.is_in_sight(&stop) {
                self.wrong.push(format!("not all of it shows: {stop:?}"));
            }
            if drawn.insert(format!("{:?} {:?}", stop.id, stop.place))
                && !self.shows(*at, stop.place)
            {
                self.wrong.push(format!("no ring: {stop:?}"));
            }
            if !self.works(*at) {
                self.wrong.push(format!("no key does anything: {stop:?}"));
            }
            revealed += usize::from(self.reveals());
        }
        self.tab(false);
        self.reached(*way.first()?)?;
        for at in way.iter().rev() {
            self.tab(true);
            self.reached(*at)?;
        }
        let mut passed = self.all(|one| match one {
            Candidate::Text {
                content, bounds, ..
            } => (content == EYE).then_some(bounds),
            _ => None,
        });
        // Tab does reach it where the secret itself cannot be typed.
        passed.retain(|eye| all.iter().all(|stop| stop.bounds != *eye));
        if passed.len() != revealed {
            let wrong = format!("a key shows {revealed} of {passed:?}");
            self.wrong.push(wrong);
        }
        let long = self.all(|one| match one {
            Candidate::Scrollable {
                bounds,
                content_bounds,
                visible_bounds: Some(_),
                ..
            } if content_bounds.height > bounds.height + 1.0 => {
                Some(content_bounds)
            }
            _ => None,
        });
        for words in long {
            let mut stops = all.iter().map(|stop| stop.bounds.center());
            if !stops.any(|stop| words.contains(stop)) {
                self.wrong.push(format!("only a pointer scrolls {words:?}"));
            }
        }
        Some(())
    }
}

/// Hands the keyboard to one of the stops, or takes it from all of them.
struct Give {
    to: Option<usize>,
    at: usize,
}

impl Operation for Give {
    fn traverse(&mut self, operate: &mut dyn FnMut(&mut dyn Operation)) {
        operate(self);
    }

    fn focusable(
        &mut self,
        _id: Option<&Id>,
        _bounds: Rectangle,
        state: &mut dyn Focusable,
    ) {
        if self.to == Some(self.at) {
            state.focus();
        } else {
            state.unfocus();
        }
        self.at += 1;
    }
}

/// Uses all of the console without a pointer.
fn with_the_keyboard_alone(text: f32) {
    let mut stage = Stage::new(1440.0, 900.0);
    let mut drawn = HashSet::new();
    let mut wrong = Vec::new();
    everywhere(text, |name, desk, kit, size| {
        stage.reset(size);
        let said = stage.with(desk.view(kit), |page, renderer, _| {
            let mut walk = Walk {
                page,
                renderer,
                size,
                now: Instant::now(),
                wrong: Vec::new(),
            };
            walk.through(&mut drawn);
            // Escape shuts what lies over the page, but drops no form there.
            let sheet = walk.all(|one| match one {
                Candidate::Text { content, .. } => {
                    (content == "Details").then_some(())
                }
                _ => None,
            });
            let covered = !sheet.is_empty() || desk.question.is_some();
            let escape = Key::Named(Named::Escape);
            let (_, said) = walk.press(escape, Modifiers::empty());
            let closes = said
                .iter()
                .any(|one| matches!(one, Message::Desk(Do::Shut | Do::No)));
            if closes != covered {
                walk.wrong.push(format!("Escape says {said:?}"));
            }
            walk.wrong
        });
        wrong.extend(said.into_iter().map(|one| format!("{name}: {one}")));
    });
    assert!(wrong.is_empty(), "{wrong:#?}");
}

#[test]
fn every_page_can_be_used_with_the_keyboard_alone() {
    with_the_keyboard_alone(USUAL);
}

#[test]
fn every_page_can_be_used_with_the_keyboard_alone_and_large_text() {
    with_the_keyboard_alone(LARGE);
}

/// The places of all controls that the keyboard can use.
#[derive(Default)]
struct Keyboard(Vec<Rectangle>);

impl Operation for Keyboard {
    fn traverse(&mut self, operate: &mut dyn FnMut(&mut dyn Operation)) {
        operate(self);
    }

    fn focusable(
        &mut self,
        _id: Option<&Id>,
        bounds: Rectangle,
        _state: &mut dyn Focusable,
    ) {
        self.0.push(bounds);
    }

    fn text(&mut self, _id: Option<&Id>, bounds: Rectangle, text: &str) {
        if text == EYE {
            self.0.push(bounds);
        }
    }

    fn scrollable(
        &mut self,
        _id: Option<&Id>,
        bounds: Rectangle,
        _content: Rectangle,
        _offset: Vector,
        _state: &mut dyn Scrollable,
    ) {
        // Long words take the keyboard to be scrolled, not to be pressed.
        self.0.pop_if(|last| *last == bounds);
    }
}

#[test]
fn the_keyboard_reaches_whatever_the_pointer_can_press() {
    let mut stage = Stage::new(1440.0, 900.0);
    let renderer = &mut stage.renderer;
    let mut reach = |page: &str, desk: &Window, kit: &Kit, size: Size| {
        let mut view = UserInterface::build(
            desk.view(kit),
            size,
            Cache::default(),
            renderer,
        );
        let mut keyboard = Keyboard::default();
        view.operate(renderer, &mut keyboard);
        let mut pressed = 0;
        for y in (6..size.height as u16).step_by(12) {
            for x in (6..size.width as u16).step_by(24) {
                let place = Point::new(x.into(), y.into());
                let (state, _) = view.update(
                    &[],
                    mouse::Cursor::Available(place),
                    renderer,
                    &mut clipboard::Null,
                    &mut Vec::new(),
                );
                let State::Updated {
                    mouse_interaction: mouse::Interaction::Pointer,
                    ..
                } = state
                else {
                    continue;
                };
                pressed += 1;
                // A switch also takes a press a little around itself, and each
                // control rounds on its own.
                let around = kit.px(6.0) + 1.0;
                let mut all = keyboard.0.iter();
                let reached = all.any(|one| one.expand(around).contains(place));
                assert!(reached, "{page}: only the pointer gets to {place:?}");
            }
        }
        // A page that does not open has little more than the menu, and a
        // question lets nobody get to more than its answers.
        let all = desk.console.access.is_administrator();
        let asks = desk.question.is_some();
        let enough = if all && !asks { 100 } else { 20 };
        assert!(pressed > enough, "{page}: {pressed}");
    };
    everywhere(USUAL, &mut reach);
    everywhere(LARGE, &mut reach);
}

#[test]
fn whatever_can_be_pressed_is_allowed() {
    let mut stage = Stage::new(1440.0, 900.0);
    let renderer = &mut stage.renderer;
    let mut offered = 0;
    visits(Kit::new(USUAL), |page, desk, kit, _| {
        // All of a page fits into this.
        let size = Size::new(1440.0, 2400.0);
        let mut view = UserInterface::build(
            desk.view(kit),
            size,
            Cache::default(),
            renderer,
        );
        let mut keyboard = Keyboard::default();
        view.operate(renderer, &mut keyboard);
        let mut said = Vec::new();
        for control in &keyboard.0 {
            // Some have several choices beside each other.
            for share in [0.2, 0.5, 0.8] {
                let x = control.x + share * control.width;
                let position = Point::new(x, control.center_y());
                let button = mouse::Button::Left;
                let press = [
                    mouse::Event::CursorMoved { position },
                    mouse::Event::ButtonPressed(button),
                    mouse::Event::ButtonReleased(button),
                ];
                // The second press closes a list that the first one opened.
                for _ in 0..2 {
                    view.update(
                        &press.map(Event::Mouse),
                        mouse::Cursor::Available(position),
                        renderer,
                        &mut clipboard::Null,
                        &mut said,
                    );
                }
            }
        }
        for message in said {
            let Message::Desk(message) = message else {
                continue;
            };
            assert!(desk.may(&message), "{page}: {message:?}");
            offered += 1;
        }
    });
    assert!(offered > 100, "{offered}");
}

#[test]
fn whoever_only_looks_finds_no_button_that_changes_something() {
    let mut stage = Stage::new(1440.0, 1800.0);
    let kit = Kit::new(USUAL);
    visit("only-reads", only_reads(), kit, |name, desk, kit, _| {
        let mut has = |words: &str| stage.find(desk.view(kit), words).is_some();
        let missing: &[&str] = match (desk.page(), desk.tab) {
            // The disks belong to the libraries.
            (Page::Overview, _) => &["Storage"],
            (Page::Activity, _) => &["Stop"],
            (Page::Jobs, _) => &["Run now", "Try again", "Forget"],
            (Page::Playback, _) => &["Test hardware"],
            (Page::Backups, _) => {
                &["Bring one in", "Back up now", "Restore", "Delete"]
            }
            (Page::People, Tab::Accounts) => {
                &["Add a person", "Sign out", "Change", "Delete"]
            }
            (Page::Network, _) => {
                // The phone apps name both the page and this setting.
                assert!(has("Web address") && has("Read only"));
                &[]
            }
            _ => &[],
        };
        for words in missing {
            assert!(!has(words), "{name}: {words}");
        }
    });
}

fn typed(blank: Blank, text: &str) -> Do {
    Do::EditConnection(Fill::Text(blank, text.into()))
}

fn asked(effects: &[Effect]) -> Vec<String> {
    let asked = effects.iter().filter_map(|effect| match effect {
        Effect::Desk(desk::Effect::Ask(request)) => {
            Some(format!("{} {}", request.method.name(), request.path))
        }
        _ => None,
    });
    asked.collect()
}

/// Presses the word `name` where it is drawn, and passes on what it causes.
fn press(stage: &mut Stage, desk: &mut Window, name: &str) -> Vec<Effect> {
    let kit = Kit::new(1.0);
    let place = stage.find(desk.view(&kit), name);
    let place = place.unwrap_or_else(|| panic!("there is no {name:?}"));
    let middle = place.center();
    let mut messages = stage.point(desk.view(&kit), middle.x, middle.y);
    messages.extend(stage.press(desk.view(&kit)));
    messages.extend(stage.release(desk.view(&kit)));
    messages
        .into_iter()
        .flat_map(|one| desk.update(one))
        .collect()
}

#[test]
fn stopping_a_film_asks_first() {
    let mut stage = Stage::new(1440.0, 900.0);
    let mut desk = desk();
    press(&mut stage, &mut desk, "Activity");
    assert_eq!(desk.page(), Page::Activity);
    press(&mut stage, &mut desk, "Spirited Away");
    let effects = press(&mut stage, &mut desk, "Stop");
    assert_eq!(asked(&effects), Vec::<String>::new(), "not yet");
    let effects = press(&mut stage, &mut desk, "Cancel");
    assert_eq!(asked(&effects), Vec::<String>::new(), "they thought again");
    press(&mut stage, &mut desk, "Stop");
    // Pressing Enter once more than somebody meant to is not a yes.
    let kit = Kit::new(USUAL);
    stage.wait(desk.view(&kit), 16);
    let said = stage.key(desk.view(&kit), Named::Enter, Modifiers::empty());
    assert!(matches!(said[..], [Message::Desk(Do::No)]), "{said:?}");
    let effects = desk.update(Message::Desk(Do::Yes));
    assert_eq!(asked(&effects), ["POST /api/v1/admin/playback/stop"]);
}

#[test]
fn a_library_is_added_and_its_scan_is_stopped() {
    let mut stage = Stage::new(1440.0, 900.0);
    let mut desk = desk();
    act(&mut desk, Do::Open(Page::Libraries));
    press(&mut stage, &mut desk, "Films");
    let effects = press(&mut stage, &mut desk, "Stop");
    let films = libraries().all[1].id;
    let scan = format!("POST /api/v1/admin/libraries/{films}/scan");
    assert_eq!(asked(&effects), [scan]);

    let effects = press(&mut stage, &mut desk, "Add a library");
    assert_eq!(asked(&effects), ["GET /api/v1/admin/folders"]);
    let begin = Ask::Folders(String::new());
    act(&mut desk, Do::Answered(begin, ok(&place())));
    let effects = press(&mut stage, &mut desk, "Concerts");
    let inside = "GET /api/v1/admin/folders?in=%2Fmnt%2Fmedia%2FConcerts";
    assert_eq!(asked(&effects), [inside]);
    press(&mut stage, &mut desk, "Take this folder");
    let effects = press(&mut stage, &mut desk, "Save");
    assert_eq!(asked(&effects), ["POST /api/v1/admin/libraries"]);
}

#[test]
fn a_file_gets_another_title() {
    let mut stage = Stage::new(1440.0, 900.0);
    let mut desk = desk();
    let effects = act(&mut desk, Do::Open(Page::Review));
    settle(&mut desk, effects);
    press(&mut stage, &mut desk, "2019, short film");
    let effects = press(&mut stage, &mut desk, "Use The Fall (2019)");
    assert_eq!(asked(&effects), ["POST /api/v1/admin/review/decide"]);
}

#[test]
fn a_right_is_denied_to_one_person() {
    let mut stage = Stage::new(1440.0, 1800.0);
    let mut desk = desk();
    act(&mut desk, Do::Open(Page::People));
    press(&mut stage, &mut desk, "Ben");
    press(&mut stage, &mut desk, "Change");
    press(&mut stage, &mut desk, "All rights");
    // The first one is about playing films.
    press(&mut stage, &mut desk, "Deny");
    let ben = people().accounts[1].id;
    let effects = press(&mut stage, &mut desk, "Save");
    assert_eq!(asked(&effects), [format!("PUT /api/v1/admin/people/{ben}")]);
    let bodies = effects.iter().filter_map(|effect| match effect {
        Effect::Desk(desk::Effect::Ask(request)) => request.body.as_deref(),
        _ => None,
    });
    let denied = r#""exceptions":[{"right":"media:stream","allowed":false}]"#;
    assert!(bodies.collect::<String>().contains(denied));
}

#[test]
fn a_place_for_messages_is_tried_and_added() {
    let mut stage = Stage::new(1440.0, 1100.0);
    let mut desk = desk();
    press(&mut stage, &mut desk, "Connections");
    assert_eq!(desk.page(), Page::Connections);
    press(&mut stage, &mut desk, "Messages");
    press(&mut stage, &mut desk, "Add a place");
    let kit = Kit::new(1.0);
    let password = "Password or token";
    assert!(stage.find(desk.view(&kit), password).is_some(), "for ntfy");
    press(&mut stage, &mut desk, "Discord");
    assert!(stage.find(desk.view(&kit), password).is_none(), "not here");
    let effects = press(&mut stage, &mut desk, "Send a test");
    assert_eq!(asked(&effects), Vec::<String>::new(), "it has no address");
    assert!(
        stage
            .find(desk.view(&kit), "Something is missing")
            .is_some()
    );
    let address = "https://discord.com/api/webhooks/2237/secret";
    act(&mut desk, typed(Blank::Address, address));
    let effects = press(&mut stage, &mut desk, "Send a test");
    let sent = "POST /api/v1/admin/connections/notify/try";
    assert_eq!(asked(&effects), [sent]);
    let effects = press(&mut stage, &mut desk, "Save");
    assert_eq!(asked(&effects), ["POST /api/v1/admin/connections/notify"]);
}

#[test]
fn a_program_that_ferrex_cannot_set_up_gets_an_address() {
    let mut stage = Stage::new(1440.0, 900.0);
    let mut desk = desk();
    press(&mut stage, &mut desk, "Connections");
    press(&mut stage, &mut desk, "Connect one");
    let kit = Kit::new(1.0);
    let shows = |stage: &mut Stage, desk: &Window, words: &str| {
        stage.find(desk.view(&kit), words).is_some()
    };
    assert!(shows(&mut stage, &desk, "It is set up"));
    assert!(shows(&mut stage, &desk, "API key"));
    let effects = press(&mut stage, &mut desk, "By hand");
    let programs = "POST /api/v1/admin/connections/programs";
    assert_eq!(asked(&effects), [format!("{programs}/look")]);
    assert!(!shows(&mut stage, &desk, "API key"), "nobody needs it");
    act(&mut desk, typed(Blank::Name, "TV recorder"));
    let effects = press(&mut stage, &mut desk, "Make the address");
    assert_eq!(asked(&effects), [programs]);
    let effects = effects.into_iter().filter_map(|effect| match effect {
        Effect::Desk(effect) => Some(effect),
        Effect::KeepPanes(_) => None,
    });
    settle(&mut desk, effects.collect());
    let script = "For a script, with your own path";
    assert!(shows(&mut stage, &desk, script));
    press(&mut stage, &mut desk, "Done");
    assert_eq!(desk.connection, None);
}

#[test]
fn a_folder_without_a_library_gets_one() {
    let mut stage = Stage::new(1440.0, 900.0);
    let mut desk = desk();
    act(&mut desk, Do::Open(Page::Connections));
    press(&mut stage, &mut desk, "Series finder");
    press(&mut stage, &mut desk, "Add a library");
    assert_eq!(desk.page(), Page::Libraries);
    let draft = desk.library.as_ref().unwrap();
    assert_eq!(draft.folders, ["/mnt/media/anime"]);
}

#[test]
fn a_line_below_any_page_leads_to_the_log() {
    let mut stage = Stage::new(1440.0, 900.0);
    let mut desk = desk();
    // The menu says "Log" too.
    let effects = desk.update(Message::Strip);
    let kept = effects
        .iter()
        .any(|one| matches!(one, Effect::KeepPanes(_)));
    assert!(kept, "the strip stays open next time");
    press(&mut stage, &mut desk, "3 titles have new artwork");
    assert_eq!(desk.page(), Page::Log);
    let place = stage.find(desk.view(&Kit::new(1.0)), "The whole line");
    assert!(place.is_some(), "the line explains itself there");
}

#[test]
fn whoever_is_led_to_a_setting_types_at_once() {
    use ferrex_console::health::Remedy;
    let mut stage = Stage::new(1440.0, 900.0);
    let mut desk = desk();
    let key = "metadata.tmdb_key".to_owned();
    let help = Remedy::OpenSetting { key: key.clone() };
    let effects = act(&mut desk, Do::Remedy(help));
    assert!(effects.contains(&desk::Effect::Show(key.clone())));
    let kit = Kit::new(1.0);
    let row = format!("setting:{key}");
    stage.operate(desk.view(&kit), focus::inside::<()>(row));
    let said = stage.letter(desk.view(&kit), "7");
    let typed = said.iter().any(|one| {
        let Message::Desk(Do::Type(to, text)) = one else {
            return false;
        };
        *to == key && text == "7"
    });
    assert!(typed, "{said:?}");
}

#[test]
fn an_explanation_nobody_asked_for_does_not_cover_the_setting() {
    let mut stage = Stage::new(1440.0, 900.0);
    let mut desk = desk();
    let key = "scanning.watch.every";
    act(&mut desk, Do::Open(Page::Libraries));
    act(&mut desk, Do::Tab(Tab::Scanning));
    act(&mut desk, Do::Type(key.into(), "5".into()));
    let mut explains = |desk: &Window, text: f32| {
        let words = "Keep it in your flake";
        stage.find(desk.view(&Kit::new(text)), words).is_some()
    };
    assert!(explains(&desk, USUAL));
    assert!(!explains(&desk, LARGE), "it lies over the field there");
    act(&mut desk, Do::Look(Subject::Setting(key.into())));
    assert!(explains(&desk, LARGE), "somebody wants to see it");
}

#[test]
fn escape_shuts_details_over_the_work_but_drops_no_form() {
    let mut stage = Stage::new(900.0, 640.0);
    let mut desk = desk();
    let escape = |stage: &mut Stage, desk: &mut Window| {
        let view = desk.view(&Kit::new(USUAL));
        let said = stage.key(view, Named::Escape, Modifiers::empty());
        for message in said {
            desk.update(message);
        }
    };
    act(&mut desk, Do::Look(Subject::Library(libraries().all[1].id)));
    escape(&mut stage, &mut desk);
    assert_eq!(desk.subject, None);

    act(&mut desk, Do::Open(Page::People));
    act(&mut desk, Do::WriteAccount(None));
    act(&mut desk, Do::EditAccount(Edit::Name("Dora".into())));
    escape(&mut stage, &mut desk);
    assert!(desk.account.is_some(), "somebody was typing");
    press(&mut stage, &mut desk, "Close");
    assert!(desk.account.is_none(), "the button drops it");
}

#[test]
fn details_that_are_pushed_shut_open_again_with_the_next_row() {
    let mut stage = Stage::new(1440.0, 900.0);
    let mut desk = desk();
    let kit = Kit::new(1.0);
    press(&mut stage, &mut desk, "Activity");
    press(&mut stage, &mut desk, "Spirited Away");
    stage.operate(
        desk.view(&kit),
        focus::on::<()>("seam:activity.details".to_owned()),
    );
    let said = stage.key(desk.view(&kit), Named::Enter, Modifiers::empty());
    for message in said {
        desk.update(message);
    }
    assert_eq!(desk.subject, None);
    press(&mut stage, &mut desk, "Spirited Away");
    let why = stage.find(desk.view(&kit), "Why it is not the original");
    assert!(why.is_some());
}

#[test]
fn a_setting_waits_until_it_is_applied() {
    let mut stage = Stage::new(1440.0, 900.0);
    let mut desk = desk();
    press(&mut stage, &mut desk, "Libraries");
    press(&mut stage, &mut desk, "Folders and scanning");
    act(
        &mut desk,
        Do::Type("scanning.watch.every".into(), "5".into()),
    );
    assert!(desk.has_drafts());
    let effects = press(&mut stage, &mut desk, "Apply");
    assert_eq!(asked(&effects), ["PUT /api/v1/admin/settings"]);
    let applied = settings(&[("scanning.watch.every", Value::from("5m"))]);
    act(&mut desk, Do::Answered(Ask::Apply, ok(&applied)));
    assert!(!desk.has_drafts());
}
