//! The console in a window without a window: fed with answers as a server
//! gives them, pressed like a person would, and drawn page by page.
//!
//! Set `FERREX_CONSOLE_PICTURES` to a folder to keep what was drawn.

use ferrex_console::{
    activity,
    ask::{Answer, Ask},
    desk::{self, Message as Do, Place, Subject, Tab},
    libraries::Edit as Change,
    page::Page,
    people::Edit,
    sample::{
        answer, changes, coverage, devices, history, jobs, key, libraries,
        news, people, place, poster, reply, settings, statistics,
    },
};
use ferrex_player_console::{Effect, Message, Window};
use ferrex_player_kit::{Kit, Panes};
use ferrex_settings::Value;
use iced::{
    Point, Rectangle, Size,
    advanced::widget::{Id, Operation, operation::Focusable},
    mouse,
    widget::image::Handle,
};
use iced_test::{
    core::clipboard,
    runtime::{
        UserInterface,
        user_interface::{Cache, State},
    },
};
use serde::Serialize;
use std::path::PathBuf;
use uuid::Uuid;

#[path = "../../ferrex-player-kit/tests/stage/mod.rs"]
mod stage;
use stage::Stage;

fn ok(data: &impl Serialize) -> Answer {
    Ok((200, answer(data)))
}

/// A console that has heard from its server.
fn desk() -> Window {
    let place = Place {
        server: "Attic".into(),
        person: "Anna".into(),
    };
    let mut desk = Window::new(place, Panes::default());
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
/// that.
fn settle(window: &mut Window, mut effects: Vec<desk::Effect>) {
    while let Some(effect) = effects.pop() {
        let desk::Effect::Ask(request) = effect else {
            continue;
        };
        if let Some(answer) = reply(&request) {
            effects.extend(act(window, Do::Answered(request.ask, answer)));
        }
    }
}

fn keep(name: &str, desk: &Window, kit: &Kit, size: Size) {
    let mut stage = Stage::new(size.width, size.height);
    // The first frames ask for images and fonts, and later ones have them.
    for _ in 0..6 {
        stage.draw(desk.view(kit));
    }
    let pixels = stage.draw(desk.view(kit));
    let first = &pixels[..4];
    let drawn = pixels.chunks(4).any(|pixel| pixel != first);
    assert!(drawn, "{name} is empty");
    if let Some(folder) = std::env::var_os("FERREX_CONSOLE_PICTURES") {
        let file = PathBuf::from(folder).join(format!("{name}.png"));
        let (width, height) = (size.width as u32, size.height as u32);
        image::RgbaImage::from_raw(width, height, pixels)
            .unwrap()
            .save(file)
            .unwrap();
    }
}

/// Every page as somebody finds it who uses it.
fn tour(mut show: impl FnMut(&str, &Window, &Kit, Size)) {
    let kit = Kit::new(1.0);
    let usual = Size::new(1440.0, 900.0);
    let mut desk = desk();
    show("overview", &desk, &kit, usual);
    show("overview-wide", &desk, &kit, Size::new(2560.0, 1080.0));
    show("overview-small", &desk, &kit, Size::new(900.0, 640.0));
    show("overview-large-text", &desk, &Kit::new(1.5), usual);

    act(&mut desk, Do::Look(Subject::Stream(key(2))));
    assert_eq!(desk.page(), Page::Activity, "a tile leads to its details");
    show("activity", &desk, &kit, usual);
    show("activity-small", &desk, &kit, Size::new(900.0, 640.0));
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
    let backup = "ferrex-20261224-030000-schedule.tar";
    act(&mut desk, Do::Look(Subject::Backup(backup.into())));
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
    act(&mut desk, Do::Tab(Tab::Scanning));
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
    show("people-change", &desk, &kit, tall);
    act(&mut desk, Do::AllRights(false));
    act(&mut desk, Do::WriteAccount(None));
    act(&mut desk, Do::EditAccount(Edit::Name("Dora".into())));
    act(&mut desk, Do::EditAccount(Edit::Everything(false)));
    show("people-new", &desk, &kit, usual);
    act(&mut desk, Do::Tab(Tab::Rules));
    show("people-rules", &desk, &kit, usual);
    act(&mut desk, Do::Tab(Tab::Changes));
    act(&mut desk, Do::Answered(Ask::Changes(1), ok(&changes())));
    let first = changes().changes.remove(0).id;
    act(&mut desk, Do::Look(Subject::Change(first)));
    show("people-changes", &desk, &kit, usual);

    for page in [Page::Metadata, Page::Network] {
        act(&mut desk, Do::Open(page));
        show(page.name(), &desk, &kit, usual);
    }
}

#[test]
fn every_page_can_be_drawn() {
    tour(keep);
}

/// The places of everything that takes the keyboard.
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
}

#[test]
fn the_keyboard_reaches_whatever_the_pointer_can_press() {
    let mut stage = Stage::new(1440.0, 900.0);
    let renderer = &mut stage.renderer;
    tour(|page, desk, kit, size| {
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
                // A switch also takes a press 6 pixels around itself, and each
                // control rounds on its own.
                let mut all = keyboard.0.iter();
                let reached = all.any(|one| one.expand(7.0).contains(place));
                assert!(reached, "{page}: only the pointer gets to {place:?}");
            }
        }
        assert!(pressed > 100, "{page}: {pressed}");
    });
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
    use ferrex_player_kit::focus;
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
fn details_that_are_pushed_shut_open_again_with_the_next_row() {
    use ferrex_player_kit::focus;
    use iced::keyboard::{Modifiers, key::Named};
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
