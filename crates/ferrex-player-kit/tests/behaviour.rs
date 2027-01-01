//! What the parts do with a pointer and a keyboard, with the real renderer
//! and layout.

mod stage;

use ferrex_design::palette::{Colors, Palette, Rgb, Seed};
use ferrex_player_kit::field;
use ferrex_player_kit::keyboard::{NativeAction, keyboard_action_with_id};
use ferrex_player_kit::modal_scope::content_modal_scope;
use ferrex_player_kit::paint::Paint;
use ferrex_player_kit::pinned::PinnedPanel;
use ferrex_player_kit::seam::{Change, Extent, Pane, Panes, Seam};
use ferrex_player_kit::table::column;
use ferrex_player_kit::tip::tip;
use ferrex_player_kit::workbench::{
    Room, inspector_seam, list_seam, workbench,
};
use ferrex_player_kit::{
    Icon, Ink, Kit, Type, above, action, alone, artwork, attention, bar, cell,
    changes, choice, decision, dialog, ends, entry, focus, framed, item, label,
    menu, notice::News, on_picture, over, picture, pin, popup, press, reaching,
    ruled, scroll, segments, setting, slider, split, statement, surface,
    switch, table, tabs, toast, tone, wheel,
};
use iced::advanced::input_method;
use iced::advanced::widget::{Id, Operation};
use iced::border::Radius;
use iced::keyboard::{self, Key, Modifiers, key::Named};
use iced::widget::{Column, Space, button, container, image, row};
use iced::{Color, Element, Event, Length, Rectangle, Size, mouse};
use iced_test::selector::{Candidate, Target};
use stage::{Stage, pressed};
use std::any::Any;
use std::cell::RefCell;
use std::sync::mpsc;

const NONE: Modifiers = Modifiers::empty();

fn kit() -> Kit {
    Kit::new(1.0)
}

/// Two panes with a button in each and a seam that can collapse.
struct Panels {
    panes: Panes,
    seen: Vec<Change>,
}

const LIST: Seam = Seam::units("list", 300.0)
    .min(200.0)
    .rest(300.0)
    .collapses_to(0.0);

#[derive(Debug, Clone, Copy, PartialEq)]
enum Panel {
    Pane(Change),
    Left,
    Right,
}

impl Panels {
    fn new() -> Self {
        Self {
            panes: Panes::default(),
            seen: Vec::new(),
        }
    }

    fn view(&self) -> Element<'_, Panel> {
        let kit = kit();
        let side = |name: &'static str, message| {
            action(&kit, name)
                .id(name)
                .width(Length::Fill)
                .on_press(message)
        };
        split(
            &kit,
            LIST,
            &self.panes,
            side("left", Panel::Left),
            side("right", Panel::Right),
        )
        .on_change(Panel::Pane)
        .into()
    }

    /// Takes over what the seam reported and returns everything else.
    fn take(&mut self, messages: Vec<Panel>) -> Vec<Panel> {
        let mut rest = Vec::new();
        for message in messages {
            match message {
                Panel::Pane(change) => {
                    self.panes.apply(change);
                    self.seen.push(change);
                }
                other => rest.push(other),
            }
        }
        rest
    }

    fn size(&self) -> f32 {
        let (size, _) = LIST.fit(self.panes.get(&LIST), 993.0, 1.0);
        size
    }
}

#[test]
fn a_seam_follows_the_pointer_and_settles_once() {
    let mut stage = Stage::new(1000.0, 400.0);
    let mut app = Panels::new();
    // Two pixels beside the line the pointer still takes hold of the seam and
    // not of the button below it.
    let messages = stage.point(app.view(), 298.0, 20.0);
    assert!(app.take(messages).is_empty());
    let messages = stage.press(app.view());
    assert!(app.take(messages).is_empty());
    for x in [310.0, 340.0, 398.0] {
        let messages = stage.point(app.view(), x, 20.0);
        app.take(messages);
    }
    assert_eq!(app.size(), 400.0);
    let messages = stage.release(app.view());
    assert!(app.take(messages).is_empty(), "no button was pressed");
    let settled = app.seen.iter().filter(|change| change.settled).count();
    assert_eq!(settled, 1);
    assert!(app.seen.last().unwrap().settled);
    // Letting go ends it.
    let messages = stage.point(app.view(), 600.0, 20.0);
    app.take(messages);
    assert_eq!(app.size(), 400.0);
}

#[test]
fn a_seam_stops_at_its_limits_and_folds_beyond_them() {
    let mut stage = Stage::new(1000.0, 400.0);
    let mut app = Panels::new();
    stage.point(app.view(), 303.0, 200.0);
    stage.press(app.view());
    for (x, size) in [(150.0, 200.0), (60.0, 0.0), (900.0, 693.0)] {
        let messages = stage.point(app.view(), x, 200.0);
        app.take(messages);
        assert_eq!(app.size(), size, "at {x}");
    }
    // Escape puts it back where it was taken.
    let messages = stage.key(app.view(), Named::Escape, NONE);
    app.take(messages);
    assert_eq!(app.size(), 300.0);
    assert!(app.panes.get(&LIST).is_none());
}

#[test]
fn a_double_click_puts_a_seam_back() {
    let mut stage = Stage::new(1000.0, 400.0);
    let mut app = Panels::new();
    app.panes.apply(Change {
        key: LIST.key(),
        pane: Some(Pane {
            size: Extent::Units(500.0),
            collapsed: false,
        }),
        settled: true,
        shut: false,
    });
    stage.point(app.view(), 503.0, 200.0);
    for _ in 0..2 {
        let messages = stage.press(app.view());
        app.take(messages);
        let messages = stage.release(app.view());
        app.take(messages);
    }
    assert!(app.panes.get(&LIST).is_none());
    assert_eq!(app.size(), 300.0);
}

#[test]
fn a_seam_works_with_the_keyboard_alone() {
    let mut stage = Stage::new(1000.0, 400.0);
    let mut app = Panels::new();
    let id = "seam:list";
    let mut key = |app: &mut Panels, key, modifiers| {
        let messages = stage.key(app.view(), key, modifiers);
        app.take(messages);
        app.size()
    };
    // Without the keyboard it does not listen.
    assert_eq!(key(&mut app, Named::ArrowRight, NONE), 300.0);
    stage.operate(app.view(), focus::on::<()>(Id::new(id)));
    let mut key = |app: &mut Panels, key, modifiers| {
        let messages = stage.key(app.view(), key, modifiers);
        app.take(messages);
        app.size()
    };
    assert_eq!(key(&mut app, Named::ArrowRight, NONE), 316.0);
    assert_eq!(key(&mut app, Named::ArrowLeft, Modifiers::SHIFT), 252.0);
    assert_eq!(key(&mut app, Named::End, NONE), 693.0);
    assert_eq!(key(&mut app, Named::Home, NONE), 200.0);
    assert_eq!(key(&mut app, Named::Enter, NONE), 0.0);
    assert_eq!(key(&mut app, Named::Enter, NONE), 200.0);
}

#[test]
fn tab_goes_past_a_pane_that_is_folded_away() {
    let mut stage = Stage::new(1000.0, 400.0);
    let mut app = Panels::new();
    let mut reached = |app: &Panels| {
        stage.operate(app.view(), focus::next::<()>());
        stage.key(app.view(), Named::Enter, NONE)
    };
    assert_eq!(reached(&app), [Panel::Left]);
    assert!(matches!(reached(&app)[..], [Panel::Pane(_)]));
    assert_eq!(reached(&app), [Panel::Right]);
    app.panes.collapse(&LIST, true);
    // The seam stays, which is the way to open it again.
    assert!(matches!(reached(&app)[..], [Panel::Pane(_)]));
    assert_eq!(reached(&app), [Panel::Right]);
    assert!(matches!(reached(&app)[..], [Panel::Pane(_)]));
}

/// Details on the right, 334 units wide.
const DETAILS: Seam = inspector_seam("details");

fn with_details(panes: &Panes) -> Element<'static, Change> {
    split(&kit(), DETAILS, panes, Space::new(), Space::new())
        .second()
        .on_change(|change| change)
        .into()
}

#[test]
fn details_that_are_pushed_shut_close_and_keep_their_size() {
    let mut stage = Stage::new(1000.0, 400.0);
    let mut panes = Panes::default();
    stage.point(with_details(&panes), 662.0, 200.0);
    stage.press(with_details(&panes));
    let moved = stage.point(with_details(&panes), 980.0, 200.0);
    let [on_the_way] = moved[..] else { panic!() };
    assert!(!on_the_way.shut, "they can still be drawn back");
    panes.apply(on_the_way);
    assert!(panes.is_collapsed(&DETAILS));
    let let_go = stage.release(with_details(&panes));
    let [change] = let_go[..] else { panic!() };
    assert!(change.shut && change.settled);
    panes.apply(change);
    assert_eq!(DETAILS.fit(panes.get(&DETAILS), 993.0, 1.0), (334.0, false));
}

#[test]
fn a_seam_that_went_away_no_longer_has_the_keyboard() {
    let mut stage = Stage::new(1000.0, 400.0);
    let panes = Panes::default();
    let view = |alone: bool| -> Element<'_, Change> {
        split(&kit(), DETAILS, &panes, Space::new(), Space::new())
            .second()
            .on_change(|change| change)
            .alone(alone)
            .into()
    };
    let seam = Id::new("seam:details");
    stage.operate(view(false), focus::on::<()>(seam));
    let said = stage.key(view(false), Named::Enter, NONE);
    assert!(matches!(said[..], [Change { shut: true, .. }]));
    // The details closed. When the next ones open, the keyboard is elsewhere.
    assert!(stage.key(view(true), Named::ArrowLeft, NONE).is_empty());
    assert!(stage.key(view(false), Named::ArrowLeft, NONE).is_empty());
}

#[derive(Debug, Clone, PartialEq)]
enum Said {
    Row,
    Inner,
    Number(usize),
    Step(i32),
    Text(String),
    Cancel,
    Close,
    Pane,
}

#[test]
fn an_action_in_a_row_does_not_press_the_row() {
    let mut stage = Stage::new(400.0, 60.0);
    let view = || -> Element<'static, Said> {
        let kit = kit();
        let inner = action(&kit, "Retry").on_press(Said::Inner);
        let words = row![label(&kit, "Backup").fill(), inner];
        ruled(&kit, words).id("row").on_press(Said::Row).into()
    };
    let retry = stage.find(view(), "Retry").unwrap().center();
    stage.point(view(), retry.x, retry.y);
    stage.press(view());
    assert_eq!(stage.release(view()), [Said::Inner]);
    let row = stage.find(view(), "Backup").unwrap().center();
    stage.point(view(), row.x, row.y);
    stage.press(view());
    assert_eq!(stage.release(view()), [Said::Row]);
    // Enter and Space do what a press does, on the control that has the
    // keyboard, which is the one that was pressed last.
    assert_eq!(stage.key(view(), Named::Enter, NONE), [Said::Row]);
    assert_eq!(stage.key(view(), Named::Space, NONE), [Said::Row]);
}

#[test]
fn letting_go_beside_a_control_does_nothing() {
    let mut stage = Stage::new(400.0, 200.0);
    let view = || -> Element<'static, Said> {
        action(&kit(), "Stop").on_press(Said::Inner).into()
    };
    stage.point(view(), 20.0, 20.0);
    stage.press(view());
    stage.point(view(), 300.0, 150.0);
    assert!(stage.release(view()).is_empty());
}

#[test]
fn duration_is_centered_beside_both_track_lines() {
    for scale in [1.0, 1.5] {
        let mut stage = Stage::new(460.0, 140.0);
        let view = |unit: &'static str| -> Element<'static, Said> {
            entry(&Kit::new(scale), "Song")
                .detail("Artist", Ink::Soft)
                .aside("3:42", unit)
                .first()
                .into()
        };
        let [name, artist, duration] = ["Song", "Artist", "3:42"]
            .map(|word| stage.find(view(""), word).unwrap());
        let middle = (name.y + artist.y + artist.height) / 2.0;
        assert!(
            (duration.center_y() - middle).abs() < 1.0,
            "{scale}× {duration:?} against {name:?} and {artist:?}"
        );

        let [value, unit] = ["3:42", "left"]
            .map(|word| stage.find(view("left"), word).unwrap());
        assert!(value.y + value.height <= unit.y, "{value:?} over {unit:?}");
    }
}

#[test]
fn actions_go_below_a_name_before_they_crowd_it() {
    let mut stage = Stage::new(400.0, 120.0);
    let view = || -> Element<'static, Said> {
        let kit = kit();
        let steps = row![
            action(&kit, "Add").on_press(Said::Inner),
            action(&kit, "Move").on_press(Said::Row),
        ];
        let name = label(&kit, "Living room").fill();
        ends(name, steps).gap(12.0).keep(160.0).wraps().into()
    };
    let places = |stage: &mut Stage| {
        ["Living room", "Move"].map(|word| stage.find(view(), word).unwrap())
    };
    let [name, step] = places(&mut stage);
    assert!(name.x + name.width <= step.x, "beside it");
    assert!((name.center_y() - step.center_y()).abs() < 1.0);
    stage.reset(Size::new(240.0, 120.0));
    let [name, step] = places(&mut stage);
    assert!(name.y + name.height <= step.y, "below it");
}

#[test]
fn a_picture_keeps_its_room_beside_words() {
    let mut stage = Stage::new(500.0, 400.0);
    let view = || -> Element<'static, Said> {
        let kit = kit();
        let picture = surface(Paint::none(), label(&kit, "Picture"));
        let picture = picture.width(200.0).height(200.0);
        let words = label(&kit, "Words").fill();
        let both = ends(picture, words).leads();
        both.gap(20.0).keep(160.0).wraps().into()
    };
    let words = stage.find(view(), "Words").unwrap();
    assert!(words.x >= 220.0 && words.y < 200.0, "beside it");
    stage.reset(Size::new(300.0, 400.0));
    let words = stage.find(view(), "Words").unwrap();
    assert!(words.x < 1.0 && words.y >= 220.0, "below it");
}

/// A long list in a scrolling area.
fn long_list() -> Element<'static, Said> {
    let kit = kit();
    let rows = (0..60).map(|index| {
        press(&kit, label(&kit, format!("Row {index}")), |_| Paint::none())
            .width(Length::Fill)
            .height(40.0)
            .id(format!("row-{index}"))
            .on_press(Said::Number(index))
            .into()
    });
    let rows = focus::arrows(focus::Walk::Down, Column::with_children(rows));
    scroll(&kit, rows).into()
}

#[test]
fn tab_scrolls_what_it_reaches_into_view_and_wraps_around() {
    let mut stage = Stage::new(300.0, 200.0);
    assert!(
        stage.find(long_list(), "Row 12").is_none(),
        "below the fold"
    );
    for _ in 0..13 {
        stage.operate(long_list(), focus::next::<()>());
    }
    let row = stage
        .find(long_list(), "Row 12")
        .expect("scrolled into view");
    assert!(row.y >= 0.0 && row.y + row.height <= 200.0);
    assert_eq!(
        stage.key(long_list(), Named::Enter, NONE),
        [Said::Number(12)]
    );
    // Back from the first one comes the last one.
    for _ in 0..13 {
        stage.operate(long_list(), focus::previous::<()>());
    }
    assert!(stage.find(long_list(), "Row 59").is_some());
    assert_eq!(
        stage.key(long_list(), Named::Enter, NONE),
        [Said::Number(59)]
    );
}

#[test]
fn a_row_that_barely_fits_is_shown_whole() {
    // Each of the rows is 40 units high.
    let mut stage = Stage::new(300.0, 44.0);
    for at in 0..4 {
        stage.operate(long_list(), focus::next::<()>());
        let row = stage.find(long_list(), Id::from(format!("row-{at}")));
        assert_eq!(row.map(|row| row.height), Some(40.0), "row {at}");
    }
}

#[test]
fn the_keyboard_goes_into_a_card_that_does_not_take_it_itself() {
    let view = || -> Element<'static, Said> {
        let kit = kit();
        let cards = (0..3).map(|at| {
            let lock = action(&kit, "Lock").on_press(Said::Number(at));
            let card = Column::new().push(label(&kit, "A title")).push(lock);
            iced::widget::container(card)
                .id(format!("card-{at}"))
                .into()
        });
        Column::with_children(cards).into()
    };
    let mut stage = Stage::new(300.0, 300.0);
    stage.operate(view(), focus::inside::<()>("card-1"));
    assert_eq!(stage.key(view(), Named::Enter, NONE), [Said::Number(1)]);
    // Where there is no such card, it stays where it is.
    stage.operate(view(), focus::inside::<()>("card-7"));
    assert_eq!(stage.key(view(), Named::Enter, NONE), [Said::Number(1)]);
}

#[test]
fn a_part_comes_into_view_while_the_keyboard_stays() {
    let view = || -> Element<'static, Said> {
        let kit = kit();
        let tries = action(&kit, "Try it").on_press(Said::Inner);
        let lines = (0..30).map(|at| label(&kit, format!("Line {at}")).into());
        let answer = container(label(&kit, "It works")).id("answer");
        let name = field::text(&kit, "").id("name").on_input(Said::Text);
        let all = Column::new().push(tries).push(name).extend(lines);
        scroll(&kit, all.push(answer)).into()
    };
    let mut stage = Stage::new(300.0, 200.0);
    stage.operate(view(), focus::next::<()>());
    assert!(stage.find(view(), "It works").is_none(), "below the fold");
    stage.operate(view(), focus::show::<()>("answer"));
    assert!(stage.find(view(), "It works").is_some());
    assert!(stage.find(view(), "Line 0").is_none());
    assert_eq!(stage.key(view(), Named::Enter, NONE), [Said::Inner]);
    // Where there is no such part, nothing moves.
    stage.operate(view(), focus::show::<()>("question"));
    assert!(stage.find(view(), "It works").is_some());
    let name = Id::new("name");
    assert!(stage.find(view(), name.clone()).is_none(), "far above");
    stage.operate(view(), focus::show::<()>("name"));
    assert!(stage.find(view(), name).is_some());
    assert_eq!(stage.key(view(), Named::Enter, NONE), [Said::Inner]);
}

#[test]
fn long_words_scroll_with_the_keyboard_alone() {
    let view = |lines: usize| -> Element<'static, Said> {
        let kit = kit();
        let line = |at| label(&kit, format!("Line {at}")).into();
        let words = Column::with_children((0..lines).map(line));
        let below = action(&kit, "Below").on_press(Said::Inner);
        Column::new().push(scroll(&kit, words)).push(below).into()
    };
    let mut stage = Stage::new(300.0, 236.0);
    // All of a few lines is there, and Tab goes past them.
    stage.operate(view(3), focus::next::<()>());
    assert_eq!(stage.key(view(3), Named::Enter, NONE), [Said::Inner]);
    stage.reset(stage.size);
    stage.operate(view(90), focus::next::<()>());
    for (key, seen, hidden) in [
        (Named::ArrowDown, "Line 4", "Line 0"),
        (Named::End, "Line 89", "Line 4"),
        (Named::PageUp, "Line 80", "Line 89"),
        (Named::Home, "Line 0", "Line 80"),
    ] {
        assert!(stage.key(view(90), key, NONE).is_empty());
        assert!(stage.find(view(90), seen).is_some(), "{key:?}");
        assert!(stage.find(view(90), hidden).is_none(), "{key:?}");
    }
    stage.operate(view(90), focus::next::<()>());
    assert_eq!(stage.key(view(90), Named::Enter, NONE), [Said::Inner]);
}

#[test]
fn arrow_keys_walk_through_a_group() {
    let mut stage = Stage::new(300.0, 200.0);
    stage.operate(long_list(), focus::on::<()>(Id::new("row-3")));
    stage.key(long_list(), Named::ArrowDown, NONE);
    stage.key(long_list(), Named::ArrowDown, NONE);
    let said = stage.key(long_list(), Named::Enter, NONE);
    assert_eq!(said, [Said::Number(5)]);
    stage.key(long_list(), Named::Home, NONE);
    stage.key(long_list(), Named::ArrowUp, NONE);
    let said = stage.key(long_list(), Named::Enter, NONE);
    assert_eq!(said, [Said::Number(0)]);
}

#[test]
fn the_keyboard_reads_a_drawing_as_one_stop() {
    const DAYS: [&str; 3] = ["Monday", "Tuesday", "Wednesday"];
    let mut stage = Stage::new(400.0, 200.0);
    let view = || -> Element<'static, Said> {
        let kit = kit();
        let days = DAYS.map(|day| {
            let square = Space::new().width(40.0).height(40.0);
            tip(&kit, square, day).stop().into()
        });
        let days = focus::arrows(focus::Walk::Across, row(days)).one_stop();
        let below = action(&kit, "Below").on_press(Said::Inner);
        Column::new().push(days).push(below).into()
    };
    let read = |stage: &mut Stage| -> Vec<&str> {
        stage.wait(view(), 16);
        let open = |day: &&str| stage.find(view(), *day).is_some();
        DAYS.into_iter().filter(open).collect()
    };
    stage.key(view(), Named::Tab, NONE);
    stage.operate(view(), focus::next::<()>());
    assert_eq!(read(&mut stage), ["Monday"]);
    for (key, day) in [
        (Named::ArrowRight, "Tuesday"),
        (Named::End, "Wednesday"),
        (Named::ArrowRight, "Wednesday"),
        (Named::ArrowLeft, "Tuesday"),
    ] {
        stage.key(view(), key, NONE);
        assert_eq!(read(&mut stage), [day], "{key:?}");
    }
    // Tab goes on from wherever the arrow keys led, and comes back as before.
    stage.operate(view(), focus::next::<()>());
    assert!(read(&mut stage).is_empty());
    assert_eq!(stage.key(view(), Named::Enter, NONE), [Said::Inner]);
    stage.key(view(), Named::Tab, Modifiers::SHIFT);
    stage.operate(view(), focus::previous::<()>());
    assert_eq!(read(&mut stage), ["Monday"]);
}

#[test]
fn a_hint_opens_for_a_key_that_leads_there_and_not_for_the_page() {
    const HINTS: [&str; 2] = ["Shows a panel", "Hides the panel"];
    let mut stage = Stage::new(400.0, 200.0);
    let view = |open: bool| -> Element<'static, Said> {
        let kit = kit();
        let [shows, hides] = HINTS;
        let show = action(&kit, "Open").id("open").on_press(Said::Row);
        let hide = action(&kit, "Close").id("close").on_press(Said::Inner);
        Column::new()
            .push(tip(&kit, show, shows))
            .push(open.then(|| tip(&kit, hide, hides)))
            .spacing(60.0)
            .into()
    };
    let read = |stage: &mut Stage, open: bool| -> Vec<&str> {
        stage.wait(view(open), 16);
        let shown = |hint: &&str| stage.find(view(open), *hint).is_some();
        HINTS.into_iter().filter(shown).collect()
    };
    stage.key(view(false), Named::Tab, NONE);
    stage.operate(view(false), focus::next::<()>());
    assert_eq!(read(&mut stage, false), [HINTS[0]]);
    // It opens a panel, which takes the keyboard and gives it back later.
    let said = stage.key(view(false), Named::Enter, NONE);
    assert_eq!(said, [Said::Row]);
    for id in ["close", "open"] {
        stage.operate(view(true), focus::on::<()>(Id::new(id)));
        assert!(read(&mut stage, true).is_empty(), "{id}");
    }
    stage.key(view(true), Named::Tab, NONE);
    stage.operate(view(true), focus::next::<()>());
    assert_eq!(read(&mut stage, true), [HINTS[1]]);
    // The same with the pointer.
    let at = stage.find(view(true), Id::new("close")).unwrap().center();
    stage.point(view(true), at.x, at.y);
    stage.press(view(true));
    stage.leave();
    stage.operate(view(true), focus::on::<()>(Id::new("open")));
    assert!(read(&mut stage, true).is_empty());
}

fn films(chosen: usize) -> Element<'static, Said> {
    let names = ["Automatic", "One", "Two", "Three", "Ten"];
    let kit = kit();
    let list = choice(
        &kit,
        names.into_iter().enumerate(),
        Some(&chosen),
        Said::Number,
    )
    .id("films");
    let below = action(&kit, "Below").on_press(Said::Inner);
    Column::new()
        .push(list)
        .push(Space::new().height(140.0))
        .push(below)
        .into()
}

#[test]
fn a_list_opens_moves_and_chooses_with_the_keyboard() {
    let mut stage = Stage::new(400.0, 400.0);
    let key = |stage: &mut Stage, key| stage.key(films(1), key, NONE);
    stage.operate(films(1), focus::on::<()>(Id::new("films")));
    assert!(key(&mut stage, Named::ArrowDown).is_empty(), "only opens");
    assert!(key(&mut stage, Named::ArrowDown).is_empty());
    assert_eq!(key(&mut stage, Named::Enter), [Said::Number(2)]);
    // Escape leaves the value alone.
    key(&mut stage, Named::Enter);
    key(&mut stage, Named::End);
    assert!(key(&mut stage, Named::Escape).is_empty());
    // It closed, so Enter opens it again instead of choosing.
    assert!(key(&mut stage, Named::Enter).is_empty());
    key(&mut stage, Named::Escape);
    // Letters go to the next name that starts with them.
    stage.letter(films(1), "t");
    assert_eq!(key(&mut stage, Named::Enter), [Said::Number(2)]);
    stage.letter(films(1), "t");
    stage.letter(films(1), "e");
    assert_eq!(key(&mut stage, Named::Enter), [Said::Number(4)]);
}

#[test]
fn a_list_without_entries_takes_no_keyboard() {
    let mut stage = Stage::new(400.0, 400.0);
    let view = || -> Element<'static, Said> {
        let kit = kit();
        let nothing: [(usize, &str); 0] = [];
        let list = choice(&kit, nothing, None, Said::Number);
        let after = action(&kit, "After").on_press(Said::Inner);
        row![list, after].into()
    };
    stage.operate(view(), focus::next::<()>());
    assert_eq!(stage.key(view(), Named::Enter, NONE), [Said::Inner]);
}

#[test]
fn small_moves_of_a_touchpad_add_up_in_a_list() {
    let mut stage = Stage::new(400.0, 400.0);
    stage.operate(films(0), focus::on::<()>(Id::new("films")));
    stage.key(films(0), Named::ArrowDown, NONE);
    let delta = mouse::ScrollDelta::Pixels { x: 0.0, y: -12.0 };
    let little = Event::Mouse(mouse::Event::WheelScrolled { delta });
    // An entry is 34 units high.
    for _ in 0..6 {
        stage.send(films(0), std::slice::from_ref(&little));
    }
    let said = stage.key(films(0), Named::Enter, NONE);
    assert_eq!(said, [Said::Number(2)]);
}

#[test]
fn a_press_beside_an_open_list_only_closes_it() {
    let mut stage = Stage::new(400.0, 400.0);
    stage.point(films(0), 40.0, 18.0);
    stage.press(films(0));
    stage.release(films(0));
    // The third entry lies about 34 units below the second.
    stage.point(films(0), 40.0, 38.0 + 34.0 * 2.5);
    assert_eq!(stage.press(films(0)), [Said::Number(2)]);
    stage.release(films(0));
    stage.point(films(0), 40.0, 18.0);
    stage.press(films(0));
    stage.release(films(0));
    stage.point(films(0), 300.0, 380.0);
    assert!(stage.press(films(0)).is_empty());
    assert!(stage.release(films(0)).is_empty());
    let below = stage.find(films(0), "Below").unwrap().center();
    stage.point(films(0), below.x, below.y);
    stage.press(films(0));
    assert_eq!(stage.release(films(0)), [Said::Inner], "closed again");
}

#[test]
fn segments_choose_with_the_arrow_keys_and_stop_at_the_ends() {
    let mut stage = Stage::new(400.0, 60.0);
    let view = |chosen: usize| -> Element<'static, Said> {
        let names = [(0, "4K"), (1, "1080p"), (2, "720p")];
        segments(&kit(), names, &chosen, Said::Number)
            .id("picture")
            .into()
    };
    stage.operate(view(1), focus::on::<()>(Id::new("picture")));
    let mut key = |chosen, key| stage.key(view(chosen), key, NONE);
    assert_eq!(key(1, Named::ArrowRight), [Said::Number(2)]);
    assert!(key(2, Named::ArrowRight).is_empty());
    assert_eq!(key(2, Named::Home), [Said::Number(0)]);
    assert!(key(0, Named::ArrowLeft).is_empty());
}

#[test]
fn a_press_anywhere_in_a_field_edits_it_and_arrows_step_it() {
    let mut stage = Stage::new(400.0, 60.0);
    let view = || -> Element<'static, Said> {
        field::number(&kit(), "5", "minutes")
            .on_input(Said::Text)
            .on_step(Said::Step)
            .into()
    };
    assert!(stage.key(view(), Named::ArrowUp, NONE).is_empty());
    // The very corner, far away from the digit.
    stage.point(view(), 3.0, 33.0);
    stage.press(view());
    stage.release(view());
    assert_eq!(stage.key(view(), Named::ArrowUp, NONE), [Said::Step(1)]);
    assert_eq!(
        stage.key(view(), Named::ArrowDown, Modifiers::SHIFT),
        [Said::Step(-10)]
    );
    assert_eq!(stage.letter(view(), "7"), [Said::Text("75".into())]);
}

/// A table that counts which rows it was asked for.
struct Long {
    count: usize,
    selected: Option<usize>,
    asked: RefCell<Vec<usize>>,
}

impl Long {
    fn view(&self) -> Element<'_, Said> {
        self.asked.borrow_mut().clear();
        let columns = [
            column("name", "Name", 100.0).grows(1),
            column("size", "Size", 80.0).right().leaves(1),
        ];
        table(&kit(), "rows", columns, self.count, |index, kit| {
            self.asked.borrow_mut().push(index);
            vec![
                label(kit, format!("Row {index}")).fill().into(),
                surface(Paint::none(), label(kit, index)).into(),
            ]
        })
        .selected(self.selected)
        .on_select(Said::Number)
        .into()
    }

    fn follow(&mut self, messages: Vec<Said>) {
        for message in messages {
            if let Said::Number(row) = message {
                self.selected = Some(row);
            }
        }
    }
}

#[test]
fn a_long_table_builds_only_what_it_shows_up_to_its_very_end() {
    let mut stage = Stage::new(500.0, 452.0);
    let mut long = Long {
        count: 100_000,
        selected: None,
        asked: RefCell::default(),
    };
    assert!(stage.find(long.view(), "Row 0").is_some());
    assert!(long.asked.borrow().len() <= 12);
    assert!(stage.find(long.view(), "Row 99999").is_none());

    stage.operate(long.view(), focus::on::<()>(Id::new("rows")));
    let said = stage.key(long.view(), Named::End, NONE);
    long.follow(said);
    assert_eq!(long.selected, Some(99_999));
    let last = stage.find(long.view(), "Row 99999").expect("in view");
    assert!(last.y + last.height <= 452.0);
    assert!(long.asked.borrow().len() <= 12);

    // Beyond the end nothing moves, and one step up shows the row before.
    stage.point(long.view(), 200.0, 200.0);
    stage.wheel(long.view(), 5.0);
    assert!(stage.find(long.view(), "Row 99999").is_some());
    stage.wheel(long.view(), -40.0);
    assert!(stage.find(long.view(), "Row 99999").is_none());
    assert!(stage.find(long.view(), "Row 99935").is_some());

    // The list became short while it was scrolled down.
    long.count = 3;
    long.selected = None;
    assert!(stage.find(long.view(), "Row 0").is_some());
    assert!(stage.find(long.view(), "Row 2").is_some());
    assert_eq!(*long.asked.borrow(), [0, 1, 2]);
    long.count = 0;
    assert!(stage.find(long.view(), "Row 0").is_none());
}

#[test]
fn a_column_leaves_a_narrow_table_with_what_is_in_its_cells() {
    let mut stage = Stage::new(500.0, 452.0);
    let long = Long {
        count: 3,
        selected: None,
        asked: RefCell::default(),
    };
    for (width, stays) in [(500.0, true), (150.0, false)] {
        stage.reset(Size::new(width, 452.0));
        stage.wait(long.view(), 16);
        assert!(stage.find(long.view(), "Row 2").is_some());
        let size = stage.find(long.view(), "2");
        assert_eq!(size.is_some(), stays, "at {width}");
    }
}

#[test]
fn a_selection_from_elsewhere_is_brought_into_view() {
    let mut stage = Stage::new(500.0, 452.0);
    let mut long = Long {
        count: 5_000,
        selected: Some(2),
        asked: RefCell::default(),
    };
    assert!(stage.find(long.view(), "Row 2").is_some());
    long.selected = Some(1_234);
    assert!(stage.find(long.view(), "Row 1234").is_some());
    // The user may scroll away from it again.
    stage.point(long.view(), 200.0, 200.0);
    stage.wheel(long.view(), 100.0);
    assert!(stage.find(long.view(), "Row 1234").is_none());
    // A press selects the row under the pointer.
    stage.press(long.view());
    let said = stage.release(long.view());
    assert!(said.is_empty(), "the press already selected");
}

#[test]
fn the_keyboard_scrolls_a_table_without_a_selection() {
    let mut stage = Stage::new(500.0, 452.0);
    let view = |count: usize| -> Element<'static, Said> {
        let kit = kit();
        let columns = [column("name", "Name", 100.0).grows(1)];
        let cells = |index: usize, kit: &Kit| {
            vec![label(kit, format!("Row {index}")).fill().into()]
        };
        let rows = table(&kit, "rows", columns, count, cells);
        let below = action(&kit, "Below").on_press(Said::Inner);
        Column::new().push(rows).push(below).into()
    };
    // All of a short one is there, and Tab goes past it.
    stage.operate(view(3), focus::next::<()>());
    assert_eq!(stage.key(view(3), Named::Enter, NONE), [Said::Inner]);
    stage.reset(stage.size);
    stage.operate(view(400), focus::next::<()>());
    for (key, row) in [
        (Named::ArrowDown, "Row 10"),
        (Named::PageDown, "Row 19"),
        (Named::End, "Row 399"),
        (Named::PageUp, "Row 382"),
        (Named::Home, "Row 0"),
    ] {
        assert!(stage.key(view(400), key, NONE).is_empty());
        assert!(stage.find(view(400), row).is_some(), "{key:?}");
    }
}

#[test]
fn a_narrow_table_leaves_a_column_out() {
    let view = || -> Element<'static, Said> {
        let columns = [
            column("name", "Name", 200.0),
            column("device", "Device", 200.0).leaves(1),
        ];
        let cells = |_: usize, kit: &Kit| {
            let cell =
                |name: &'static str| action(kit, name).on_press(Said::Row);
            vec![cell("Film").into(), cell("Phone").into()]
        };
        table(&kit(), "rows", columns, 3, cells).into()
    };
    let mut stage = Stage::new(500.0, 300.0);
    for (width, fits) in [(500.0, true), (300.0, false)] {
        stage.reset(Size::new(width, 300.0));
        stage.draw(view());
        assert!(stage.find(view(), "Film").is_some());
        for word in ["Device", "Phone"] {
            assert_eq!(stage.find(view(), word).is_some(), fits, "{word}");
        }
    }
}

fn asking(open: bool) -> Element<'static, Said> {
    let kit = kit();
    let page = Column::new()
        .push(action(&kit, "Page").id("page").on_press(Said::Row))
        .push(Space::new().height(Length::Fill));
    let question = open.then(|| {
        dialog(&kit, "Stop the scan?", Said::Cancel)
            .say("What was found stays.")
            .action(action(&kit, "Go on").id("stay").on_press(Said::Close))
            .action(action(&kit, "Stop").danger().on_press(Said::Inner))
            .starts_on("stay")
    });
    over(page, question)
}

#[test]
fn a_dialog_keeps_the_pointer_and_the_keyboard_to_itself() {
    let mut stage = Stage::new(800.0, 600.0);
    stage.wait(asking(false), 16);
    stage.point(asking(false), 30.0, 15.0);
    stage.press(asking(false));
    assert_eq!(stage.release(asking(false)), [Said::Row]);

    stage.wait(asking(true), 16);
    stage.press(asking(true));
    assert!(
        stage.release(asking(true)).is_empty(),
        "the page is covered"
    );
    // The harmless action has the keyboard from the start.
    let said = stage.key(asking(true), Named::Enter, NONE);
    assert_eq!(said, [Said::Close]);
    // Tab goes around inside the dialog. The page never hears of the key, so
    // it cannot be the one that moves the keyboard.
    let back = Modifiers::SHIFT;
    for (tab, reached) in [
        (NONE, Said::Inner),
        (NONE, Said::Close),
        (back, Said::Inner),
        (back, Said::Close),
    ] {
        assert!(stage.key(asking(true), Named::Tab, tab).is_empty());
        let said = stage.key(asking(true), Named::Enter, NONE);
        assert_eq!(said, [reached]);
    }
    let said = stage.key(asking(true), Named::Escape, NONE);
    assert_eq!(said, [Said::Cancel]);
}

#[test]
fn a_press_beside_a_question_cancels_it_where_that_loses_nothing() {
    let view = |cancels: bool| -> Element<'static, Said> {
        let kit = kit();
        let page = action(&kit, "Page").on_press(Said::Row);
        let question = dialog(&kit, "Clear the history?", Said::Cancel)
            .action(action(&kit, "Keep it").on_press(Said::Close));
        let question = match cancels {
            true => question.cancels_beside(),
            false => question,
        };
        over(page, Some(question))
    };
    for cancels in [false, true] {
        let mut stage = Stage::new(800.0, 600.0);
        stage.point(view(cancels), 20.0, 15.0);
        let right = mouse::Event::ButtonPressed(mouse::Button::Right);
        assert!(stage.send(view(cancels), &[Event::Mouse(right)]).is_empty());
        let mut said = stage.press(view(cancels));
        said.extend(stage.release(view(cancels)));
        let expected = cancels.then_some(Said::Cancel);
        assert_eq!(said, Vec::from_iter(expected), "cancels: {cancels}");

        let keep = stage.find(view(cancels), "Keep it").unwrap().center();
        stage.point(view(cancels), keep.x, keep.y);
        assert!(stage.press(view(cancels)).is_empty());
        assert_eq!(stage.release(view(cancels)), [Said::Close]);
    }
}

/// Two actions, the second of which can open a menu.
fn with_menu(open: bool) -> Element<'static, Said> {
    let kit = kit();
    let more = action(&kit, "More").id("more").on_press(Said::Row);
    let line = row![action(&kit, "First").on_press(Said::Inner), more];
    let lines = open.then(|| {
        let rename = item(&kit, "Rename").on_press(Said::Number(0));
        let delete = item(&kit, "Delete").danger();
        menu(&kit, [rename, item(&kit, "Copy")])
            .then([delete.on_press(Said::Number(1))])
            .into()
    });
    popup(&kit, line, lines, Said::Close).below("more").into()
}

#[test]
fn a_menu_opens_below_its_control_and_has_the_keyboard_to_itself() {
    let mut stage = Stage::new(600.0, 400.0);
    let more = stage.find(with_menu(false), Id::new("more")).unwrap();
    let first = stage.find(with_menu(true), "Rename").unwrap();
    assert!(first.y > more.y + more.height && first.x > more.x);
    let mut key = |key| stage.key(with_menu(true), key, NONE);
    assert_eq!(key(Named::Enter), [Said::Number(0)]);
    // The line that cannot be used is passed over.
    assert!(key(Named::ArrowDown).is_empty());
    assert_eq!(key(Named::Enter), [Said::Number(1)]);
    assert!(key(Named::Tab).is_empty());
    assert_eq!(key(Named::Enter), [Said::Number(0)]);
    for (end, line) in [(Named::End, 1), (Named::End, 1), (Named::Home, 0)] {
        assert!(key(end).is_empty());
        assert_eq!(key(Named::Enter), [Said::Number(line)], "{end:?}");
    }
    assert_eq!(key(Named::Escape), [Said::Close]);
    // A press beside it closes it and does nothing to what lies below.
    stage.point(with_menu(true), 10.0, 10.0);
    assert_eq!(stage.press(with_menu(true)), [Said::Close]);
    assert!(stage.release(with_menu(true)).is_empty());
}

/// A row that may have lost one of its controls, and a menu of more lines
/// than there is room for.
fn with_long_menu(narrow: bool, open: bool) -> Element<'static, Said> {
    let kit = kit();
    let control =
        |name: &'static str| action(&kit, name).id(name).on_press(Said::Row);
    let line = if narrow {
        row![control("First"), control("More")]
    } else {
        row![control("First"), control("Sort"), control("More")]
    };
    let lines = open.then(|| {
        let back = action(&kit, "Back").on_press(Said::Cancel);
        let close = action(&kit, "Close").on_press(Said::Close);
        let lines = (0..20).map(|line| {
            item(&kit, format!("Line {line}")).on_press(Said::Number(line))
        });
        menu(&kit, [])
            .header(bar(&kit, "Sort by").back(back).action(close))
            .push(field::text(&kit, "").on_input(Said::Text))
            .then(lines)
            .id("lines")
            .into()
    });
    popup(&kit, line, lines, Said::Close)
        .below("Sort")
        .below("More")
        .into()
}

#[test]
fn a_menu_opens_below_the_first_of_its_controls_that_is_there() {
    let mut stage = Stage::new(600.0, 400.0);
    for (narrow, opener) in [(false, "Sort"), (true, "More")] {
        let closed = with_long_menu(narrow, false);
        let opener = stage.find(closed, Id::new(opener)).unwrap();
        let open = with_long_menu(narrow, true);
        let lines = stage.find(open, Id::new("lines")).unwrap();
        assert_eq!(lines.x, opener.x + 1.0, "right inside its outline");
        assert!(lines.y > opener.y + opener.height);
    }
}

#[test]
fn the_bar_of_a_menu_stays_while_its_lines_scroll() {
    let mut stage = Stage::new(600.0, 400.0);
    let view = || with_long_menu(false, true);
    let name = stage.find(view(), "Sort by");
    assert!(name.is_some() && stage.find(view(), "Line 19").is_none());
    for reached in [Said::Cancel, Said::Close] {
        assert_eq!(stage.key(view(), Named::Enter, NONE), [reached]);
        assert!(stage.key(view(), Named::ArrowDown, NONE).is_empty());
    }
    let typed = stage.letter(view(), "x");
    assert_eq!(typed, [Said::Text("x".into())], "then what was put there");
    assert!(stage.key(view(), Named::ArrowDown, NONE).is_empty());
    let said = stage.key(view(), Named::Enter, NONE);
    assert_eq!(said, [Said::Number(0)]);
    // Around the start to the last line, which scrolls into view.
    for _ in 0..4 {
        assert!(stage.key(view(), Named::ArrowUp, NONE).is_empty());
    }
    let said = stage.key(view(), Named::Enter, NONE);
    assert_eq!(said, [Said::Number(19)]);
    assert!(stage.find(view(), "Line 19").is_some());
    assert_eq!(stage.find(view(), "Sort by"), name);
}

#[test]
fn what_a_menu_holds_begins_below_the_name_in_its_bar() {
    let kit = kit();
    let mut stage = Stage::new(600.0, 400.0);
    let [name, line, words] = ["Films", "Rename", "Two of ten"].map(|word| {
        let rename = item(&kit, "Rename").id("rename").on_press(Said::Inner);
        let lines = menu(&kit, [rename]).header(bar(&kit, "Films"));
        let lines = lines.push(label(&kit, "Two of ten"));
        letters(&mut stage, lines.into(), word).x
    });
    assert_eq!((name, name), (line, words));
}

#[test]
fn what_opened_may_move_the_keyboard_by_tab_itself() {
    let mut stage = Stage::new(600.0, 400.0);
    let view = || -> Element<'static, Said> {
        let kit = kit();
        let line = |line: usize| {
            item(&kit, format!("Line {line}")).on_press(Said::Number(line))
        };
        let lines = menu(&kit, [line(0), line(1)]);
        let lines = content_modal_scope(lines, |key, _, _, _| {
            matches!(key, Key::Named(Named::Tab)).then_some(Said::Inner)
        });
        popup(&kit, action(&kit, "More"), Some(lines), Said::Close).into()
    };
    assert_eq!(stage.key(view(), Named::Tab, NONE), [Said::Inner]);
    let said = stage.key(view(), Named::Enter, NONE);
    assert_eq!(said, [Said::Number(0)], "it stayed where it was");
    assert!(stage.key(view(), Named::ArrowDown, NONE).is_empty());
    let said = stage.key(view(), Named::Enter, NONE);
    assert_eq!(said, [Said::Number(1)]);
    assert_eq!(stage.key(view(), Named::Escape, NONE), [Said::Close]);
}

#[test]
fn a_long_menu_stays_off_its_control_and_inside_the_window() {
    let view = |above: f32, open: bool| -> Element<'static, Said> {
        let kit = kit();
        let more = action(&kit, "More").id("more").on_press(Said::Row);
        let lines = (0..20).map(|line| {
            item(&kit, format!("Line {line}")).on_press(Said::Number(line))
        });
        let lines = open.then(|| menu(&kit, lines).id("lines").into());
        let more = popup(&kit, more, lines, Said::Close);
        Column::new()
            .push(Space::new().height(above))
            .push(more)
            .into()
    };
    let mut stage = Stage::new(400.0, 400.0);
    let mut places = |above| {
        let more = stage.find(view(above, false), Id::new("more")).unwrap();
        let lines = stage.find(view(above, true), Id::new("lines")).unwrap();
        assert!(lines.y >= 0.0 && lines.y + lines.height <= 400.0);
        (more, lines)
    };
    let (more, lines) = places(40.0);
    assert!(lines.y >= more.y + more.height, "it opens below");
    let (more, lines) = places(300.0);
    assert!(lines.y + lines.height <= more.y, "it opens above");
}

#[test]
fn a_notice_can_be_followed_and_closed() {
    let mut stage = Stage::new(400.0, 80.0);
    let view = |leads: bool| -> Element<'static, Said> {
        toast(&kit(), News::Good, "Your videos are added.")
            .id("videos")
            .close_id("videos-close")
            .on_press_maybe(leads.then_some(Said::Row))
            .on_close(Said::Close)
            .into()
    };
    let mut press = |leads, x: f32| {
        stage.point(view(leads), x, 20.0);
        stage.press(view(leads));
        stage.release(view(leads))
    };
    assert_eq!(press(true, 100.0), [Said::Row]);
    assert!(press(false, 100.0).is_empty());
    assert_eq!(press(true, 342.0), [Said::Close]);
    let link = stage.find(view(true), Id::new("videos")).unwrap();
    let close = stage.find(view(true), Id::new("videos-close")).unwrap();
    assert!(close.x >= link.x + link.width);
    stage.operate(view(true), focus::on::<()>("videos-close"));
    assert_eq!(stage.key(view(true), Named::Enter, NONE), [Said::Close]);
}

#[test]
fn neither_a_toast_nor_field_guidance_moves_a_form_or_takes_its_keyboard() {
    let mut stage = Stage::new(780., 440.);
    let page = |wrong: Option<&'static str>, show: bool| {
        let kit = kit();
        let input = field::text(&kit, "")
            .id("draft")
            .on_input(Said::Text)
            .problem(wrong);
        let save = action(&kit, "Save").on_press(Said::Close);
        let page = Column::new().push(input).push(save).height(Length::Fill);
        let news = show
            .then(|| toast(&kit, News::Good, "Copied").on_close(Said::Cancel));
        ferrex_player_kit::with_toasts(&kit, page, Column::new().push(news))
    };
    let save = stage.find(page(None, false), "Save").unwrap();
    stage.operate(page(None, false), focus::on::<()>("draft"));
    for (why, toast) in [
        (None, true),
        (Some("Choose a name"), true),
        (Some("Try another name"), false),
        (None, false),
    ] {
        assert_eq!(stage.find(page(why, toast), "Save"), Some(save));
        assert_eq!(
            stage.letter(page(why, toast), "a"),
            [Said::Text("a".into())]
        );
    }
}

#[test]
fn an_explanation_takes_its_lines_from_the_fields_above_it() {
    let mut stage = Stage::new(420., 700.);
    let page = |why: Option<String>| -> Element<'static, Said> {
        let kit = kit();
        let input = field::text(&kit, "").id("draft").on_input(Said::Text);
        Column::new()
            .push(scroll(&kit, input))
            .push(field::explanation(&kit, why))
            .push(action(&kit, "Save").on_press(Said::Close))
            .into()
    };
    let (_, line) = kit().type_size(Type::Small);
    let input = Id::new("draft");
    let usual = stage.find(page(None), input.clone()).unwrap();
    let save = stage.find(page(None), "Save").unwrap();
    for (often, lines) in [(1, 1.0..=1.0), (8, 4.0..=9.0), (90, 14.0..=14.0)] {
        let why = "This is what to do about it. ".repeat(often);
        let page = || page(Some(why.clone()));
        let shown = stage.find(page(), &*why).unwrap().height / line;
        assert!(lines.contains(&shown.round()), "{shown} lines");
        assert_eq!(stage.find(page(), "Save"), Some(save));
        assert_eq!(stage.find(page(), input.clone()), Some(usual));
    }
    // In a low window the field that it may speak of and the button stay.
    let mut low = Stage::new(420., 220.);
    let page_of = |often| page(Some("This is what to do. ".repeat(often)));
    let button = low.find(page_of(90), "Save").unwrap();
    assert_eq!(button.height, save.height);
    let field = low.find(page_of(90), input.clone()).unwrap();
    assert_eq!(field.height, usual.height);
    let page = || page(Some("Do this.\nHere it failed.\nThere too.".into()));
    let first = stage.find(page(), "Do this.").unwrap();
    let more = stage.find(page(), "Here it failed.\nThere too.").unwrap();
    assert_eq!((more.height / line).round(), 2.0);
    assert!(more.y >= first.y + first.height, "a line of its own");
}

#[test]
fn a_long_centered_alert_keeps_its_actions_inside_a_small_window() {
    let mut stage = Stage::new(390., 260.);
    let page = || {
        let kit = kit();
        let alert = dialog(&kit, "Update failed", Said::Cancel)
            .centered()
            .warning("Long explanation. ".repeat(250))
            .action(
                action(&kit, "Dismiss").id("dismiss").on_press(Said::Cancel),
            )
            .action(action(&kit, "Retry").on_press(Said::Row))
            .starts_on("dismiss");
        over(
            Space::new().width(Length::Fill).height(Length::Fill),
            Some(alert),
        )
    };
    stage.wait(page(), 16);
    for words in ["Dismiss", "Retry"] {
        let rect = stage.find(page(), words).unwrap();
        assert!(rect.height > 0.0 && rect.y + rect.height <= stage.size.height);
    }
    assert_eq!(stage.key(page(), Named::Escape, NONE), [Said::Cancel]);
}

/// A form with nothing behind it.
fn signing_in(problem: Option<&'static str>) -> Element<'static, Said> {
    let kit = kit();
    let input = |id: &'static str| {
        let input = field::text(&kit, "").id(id).on_input(Said::Text);
        field::named(&kit, id, input)
    };
    alone(&kit, "Sign in")
        .aside(surface(Paint::none(), label(&kit, "Anna")))
        .push(input("name"))
        .push(input("password"))
        .push(input("device"))
        .problem(problem)
        .action(action(&kit, "Back").on_press(Said::Cancel))
        .action(action(&kit, "Go").lead().on_press(Said::Close))
        .starts_on("password")
        .into()
}

#[test]
fn a_dialog_keeps_what_is_being_edited_in_view() {
    let mut stage = Stage::new(900.0, 600.0);
    let edited = |stage: &mut Stage, problem| {
        // The first frame notices, the second shows it.
        stage.wait(signing_in(problem), 16);
        stage.wait(signing_in(problem), 16);
        let input = stage.find(signing_in(problem), Id::new("password"));
        assert!(input.unwrap().height >= 34.0, "all of it");
        let said = stage.letter(signing_in(problem), "x");
        assert_eq!(said, [Said::Text("x".into())]);
    };
    edited(&mut stage, None);
    assert!(stage.find(signing_in(None), "Anna").is_some());
    // The window gets smaller, and what stands aside leaves.
    stage.size = Size::new(480.0, 220.0);
    edited(&mut stage, None);
    assert!(stage.find(signing_in(None), "Anna").is_none());
    // The others would not fit beside it.
    for other in ["name", "device"] {
        let input = stage.find(signing_in(None), Id::new(other));
        assert!(input.is_none_or(|input| input.height < 34.0), "{other}");
    }
    // The guidance has a reserved place even before validation.
    let wrong = "The name or the password is not right.";
    edited(&mut stage, Some(wrong));
    assert!(stage.find(signing_in(Some(wrong)), wrong).is_some());
    assert!(stage.find(signing_in(Some(wrong)), "Go").is_some());
    // Nothing lies behind it that Escape could lead back to.
    let said = stage.key(signing_in(None), Named::Escape, NONE);
    assert!(said.is_empty());
}

#[test]
fn a_dialog_places_the_keyboard_again_for_its_next_question() {
    let mut stage = Stage::new(900.0, 600.0);
    let view = |step: usize| -> Element<'static, Said> {
        let kit = kit();
        let asks = dialog(&kit, "Watched or not", Said::Cancel);
        let asks = match step {
            0 => asks
                .action(action(&kit, "Mark").id("mark").on_press(Said::Row))
                .starts_on("mark"),
            1 => asks.push(label(&kit, "Looking for what can be marked.")),
            _ => asks
                .action(action(&kit, "Close").id("close").on_press(Said::Close))
                .starts_on("close"),
        };
        over(label(&kit, "Page"), Some(asks))
    };
    let mut enter = |step| {
        stage.wait(view(step), 16);
        stage.key(view(step), Named::Enter, NONE)
    };
    assert_eq!(enter(0), [Said::Row]);
    assert!(enter(1).is_empty(), "nothing to press while it works");
    assert_eq!(enter(2), [Said::Close]);
}

#[test]
fn the_arrow_keys_walk_between_the_actions_of_a_dialog() {
    let mut stage = Stage::new(900.0, 600.0);
    let view = || -> Element<'static, Said> {
        let kit = kit();
        let mark = action(&kit, "Mark watched").lead().on_press(Said::Row);
        let cancel = action(&kit, "Cancel").id("cancel");
        let asks = dialog(&kit, "Mark 24 episodes watched?", Said::Cancel)
            .action(cancel.on_press(Said::Close))
            .action(mark)
            .starts_on("cancel");
        over(label(&kit, "Page"), Some(asks))
    };
    stage.wait(view(), 16);
    for (key, reached) in [
        (Named::ArrowRight, Said::Row),
        (Named::ArrowRight, Said::Row),
        (Named::ArrowLeft, Said::Close),
    ] {
        assert!(stage.key(view(), key, NONE).is_empty());
        assert_eq!(stage.key(view(), Named::Enter, NONE), [reached]);
    }
}

#[test]
fn rows_in_a_dialog_reach_its_edges_and_words_keep_off_them() {
    let mut stage = Stage::new(900.0, 600.0);
    let view = || -> Element<'static, Said> {
        let kit = kit();
        let line = |words: &'static str| -> Element<'static, Said> {
            item(&kit, words).id(words).on_press(Said::Row).into()
        };
        let save = action(&kit, "Save").named("Save Arrival to Comfort");
        let asks = dialog(&kit, "Save to collection", Said::Cancel)
            .say("Choose a collection.")
            .rows(Column::with_children([line("Comfort"), line("Heists")]))
            .done("Arrival was saved.")
            .action(save.id("save").lead().on_press(Said::Close));
        over(label(&kit, "Page"), Some(asks))
    };
    let save = stage.find(view(), Id::new("save")).unwrap();
    let mut bottom = 0.0;
    for (words, keeps_off) in [
        ("Choose a collection.", true),
        ("Comfort", false),
        ("Heists", false),
        ("Arrival was saved.", true),
    ] {
        let part = match keeps_off {
            true => stage.find(view(), words).unwrap(),
            false => stage.find(view(), Id::new(words)).unwrap(),
        };
        assert!(part.y >= bottom, "{words}");
        bottom = part.y + part.height;
        let reaches = part.x == save.x && part.width == save.width;
        assert_eq!(reaches, !keeps_off, "{words}: {part:?} in {save:?}");
    }
    // Its short word says enough here. Elsewhere it goes by its name.
    assert_eq!(stage.find(view(), "Save Arrival to Comfort"), Some(save));
}

#[test]
fn what_stands_before_the_actions_of_a_bar_keeps_off_them() {
    let mut stage = Stage::new(600.0, 44.0);
    let view = || -> Element<'static, Said> {
        let kit = kit();
        let stop = action(&kit, "Cancel").id("stop").on_press(Said::Cancel);
        let waits = label(&kit, "Working…");
        bar(&kit, "Artwork").trail(waits).action(stop).into()
    };
    let waits = stage.find(view(), "Working…").unwrap();
    let stop = stage.find(view(), Id::new("stop")).unwrap();
    let gap = stop.x - waits.x - waits.width;
    assert!(gap >= 12.0, "{gap}");
}

#[test]
fn a_row_below_the_room_of_a_dialog_can_be_pressed() {
    let mut stage = Stage::new(900.0, 600.0);
    let view = || -> Element<'static, Said> {
        let kit = kit();
        let body = alone(&kit, "Set up this server")
            .push(label(&kit, "Nobody has an account yet."));
        let quit = action(&kit, "Quit").on_press(Said::Close);
        PinnedPanel::new(body, quit).into()
    };
    let press = |stage: &mut Stage, x: f32, y: f32| {
        stage.point(view(), x, y);
        stage.press(view());
        stage.release(view())
    };
    // Beside the dialog, but in its room.
    assert!(press(&mut stage, 4.0, 4.0).is_empty());
    let quit = stage.find(view(), "Quit").unwrap().center();
    assert_eq!(press(&mut stage, quit.x, quit.y), [Said::Close]);
}

#[test]
fn tab_passes_the_eye_of_a_secret_and_a_key_does_the_same() {
    let mut stage = Stage::new(400.0, 120.0);
    let view = || -> Element<'static, Said> {
        let secret = |id: &'static str| {
            field::secret(&kit(), "key", false, Said::Inner)
                .id(id)
                .on_input(move |text| Said::Text(format!("{id}: {text}")))
        };
        Column::new()
            .push(secret("first"))
            .push(secret("again"))
            .into()
    };
    stage.operate(view(), focus::on::<()>(Id::new("first")));
    stage.operate(view(), focus::next::<()>());
    let said = stage.letter(view(), "s");
    assert_eq!(said, [Said::Text("again: keys".into())]);
    let shows = Key::Character("h".into());
    let shows = pressed(shows, Modifiers::CTRL, Some("\u{8}".into()));
    assert_eq!(stage.send(view(), &[shows]), [Said::Inner]);
    // The pointer finds the eye as before.
    let eye = stage.find(view(), "Show or hide").unwrap().center();
    stage.point(view(), eye.x, eye.y);
    stage.press(view());
    assert_eq!(stage.release(view()), [Said::Inner]);

    // Before anything is typed, the field names that key beside the eye.
    assert!(stage.find(view(), "Ctrl H").is_none());
    let empty = || -> Element<'static, Said> {
        let secret = field::secret(&kit(), "", false, Said::Inner);
        secret.placeholder("A key").on_input(Said::Text).into()
    };
    stage.reset(Size::new(400.0, 60.0));
    let words = stage.find(empty(), "A key").unwrap();
    let keys = stage.find(empty(), "Ctrl H").unwrap();
    let eye = stage.find(empty(), "Show or hide").unwrap();
    assert!(words.x + words.width < 200.0 && keys.x > 200.0);
    assert!(keys.x + keys.width < eye.x);
}

#[test]
fn a_pin_takes_digits_at_its_end_and_no_more_than_it_may_have() {
    let mut stage = Stage::new(400.0, 60.0);
    let view = |value: &'static str| -> Element<'static, Said> {
        pin(&kit(), value, 4..=6)
            .id("pin")
            .on_input(Said::Text)
            .on_submit(Said::Close)
            .into()
    };
    let typed = |text: &str| [Said::Text(text.into())];
    stage.operate(view("12"), focus::on::<()>(Id::new("pin")));
    assert_eq!(stage.letter(view("12"), "3"), typed("123"));
    // Nothing changed. A full PIN that was refused would be sent once more
    // with every key.
    assert!(stage.letter(view("123"), "x").is_empty());
    assert!(stage.letter(view("123456"), "7").is_empty());
    // The digit too many is not kept where nobody sees it.
    let seven = pressed(Key::Character("7".into()), NONE, Some("7".into()));
    let back = pressed(Key::Named(Named::Backspace), NONE, None);
    let said = stage.send(view("123456"), &[seven, back]);
    assert_eq!(said, typed("12345"));
    // A press before the first digit cannot lead the next one there, because
    // nobody would see it.
    stage.point(view("123"), 4.0, 20.0);
    stage.press(view("123"));
    stage.release(view("123"));
    assert_eq!(stage.letter(view("123"), "4"), typed("1234"));
    let said = stage.key(view("1234"), Named::Backspace, NONE);
    assert_eq!(said, typed("123"));
    assert_eq!(stage.key(view("1234"), Named::Enter, NONE), [Said::Close]);
    // A key that is held down sends it once.
    let mut held = pressed(Key::Named(Named::Enter), NONE, None);
    if let Event::Keyboard(keyboard::Event::KeyPressed { repeat, .. }) =
        &mut held
    {
        *repeat = true;
    }
    assert!(stage.send(view("1234"), &[held]).is_empty());
    // It has a cell for every digit that has to be there, and grows with more.
    let mut wide = |value| stage.find(view(value), Id::new("pin")).unwrap();
    assert_eq!(wide("").width, wide("1234").width);
    assert!(wide("12345").width > wide("1234").width);
}

#[test]
fn a_pin_that_is_marked_gives_way_to_what_comes_next() {
    let mut stage = Stage::new(400.0, 60.0);
    let view = |value: &'static str| -> Element<'static, Said> {
        pin(&kit(), value, 4..=6)
            .id("pin")
            .on_input(Said::Text)
            .into()
    };
    let typed = |text: &str| [Said::Text(text.into())];
    let mark = |stage: &mut Stage| {
        let all = Key::Character("a".into());
        let all = pressed(all, Modifiers::COMMAND, None);
        assert!(stage.send(view("1234"), &[all]).is_empty());
    };
    stage.operate(view("1234"), focus::on::<()>(Id::new("pin")));
    mark(&mut stage);
    assert_eq!(stage.letter(view("1234"), "5"), typed("5"));
    mark(&mut stage);
    let said = stage.key(view("1234"), Named::Backspace, NONE);
    assert_eq!(said, typed(""));
    // A letter that does not fit neither empties it nor lets go of it.
    mark(&mut stage);
    assert!(stage.letter(view("1234"), "x").is_empty());
    assert_eq!(stage.letter(view("1234"), "5"), typed("5"));
    // One press lets go of it, and the second one marks it.
    mark(&mut stage);
    stage.point(view("1234"), 40.0, 20.0);
    stage.press(view("1234"));
    stage.release(view("1234"));
    assert_eq!(stage.letter(view("1234"), "5"), typed("12345"));
    stage.press(view("1234"));
    stage.release(view("1234"));
    assert_eq!(stage.letter(view("1234"), "5"), typed("5"));
    // Whoever pastes a whole PIN does not want it behind the old one.
    let paste = |digits: &str| {
        Event::InputMethod(input_method::Event::Commit(digits.into()))
    };
    let said = stage.send(view("1397"), &[paste("2580")]);
    assert_eq!(said, typed("2580"));
    let said = stage.send(view("12"), &[paste("34")]);
    assert_eq!(said, typed("1234"));
}

#[test]
fn a_code_may_be_pasted_with_what_parts_its_groups() {
    let mut stage = Stage::new(500.0, 60.0);
    let view = |value: &'static str| -> Element<'static, Said> {
        let join = action(&kit(), "Join").on_press(Said::Inner);
        pin(&kit(), value, 6..=6)
            .code()
            .id("code")
            .on_input(Said::Text)
            .then(join)
            .into()
    };
    stage.operate(view(""), focus::on::<()>(Id::new("code")));
    let pasted = input_method::Event::Commit("abc-234".into());
    // Also over one that nobody knew.
    for before in ["", "xyz999"] {
        let pasted = Event::InputMethod(pasted.clone());
        let said = stage.send(view(before), &[pasted]);
        assert_eq!(said, [Said::Text("abc234".into())]);
    }
    // What happens with it is right behind the cells, which get narrower
    // before it is cut.
    let mut join = |width| {
        stage.reset(Size::new(width, 60.0));
        let cells = stage.find(view(""), Id::new("code")).unwrap();
        let join = stage.find(view(""), "Join").unwrap();
        assert!(join.x > cells.x + cells.width, "at {width}");
        assert!((join.center_y() - cells.center_y()).abs() <= 1.0);
        join.width
    };
    assert_eq!(join(500.0), join(220.0));
}

#[test]
fn a_press_on_the_words_of_a_switch_turns_it() {
    let mut stage = Stage::new(400.0, 60.0);
    let view = || -> Element<'static, Said> {
        switch(&kit(), false, |on| Said::Step(i32::from(on)))
            .named("Stay signed in")
            .into()
    };
    let words = stage.find(view(), "Stay signed in").unwrap();
    assert!(words.x > 40.0, "beside the block");
    stage.point(view(), words.x + 60.0, words.y + 8.0);
    stage.press(view());
    assert_eq!(stage.release(view()), [Said::Step(1)]);

    // The same with the name of a person, up to the end of the line.
    let person = || -> Element<'static, Said> {
        let kit = kit();
        let who = row![label(&kit, "Ada"), label(&kit, "@ada").fill()];
        switch(&kit, true, |on| Said::Step(i32::from(on)))
            .beside(who)
            .into()
    };
    stage.reset(Size::new(400.0, 60.0));
    stage.point(person(), 390.0, 10.0);
    stage.press(person());
    assert_eq!(stage.release(person()), [Said::Step(0)]);
}

/// Hears what each control would do, as somebody with a controller needs it.
struct Listen(mpsc::Sender<Said>);

impl Operation for Listen {
    fn traverse(&mut self, operate: &mut dyn FnMut(&mut dyn Operation)) {
        operate(self);
    }

    fn custom(
        &mut self,
        _id: Option<&Id>,
        _bounds: Rectangle,
        state: &mut dyn Any,
    ) {
        if let Some(action) = state.downcast_ref::<NativeAction<Said>>() {
            self.0.send(action.message.clone()).unwrap();
        }
    }
}

#[test]
fn a_switch_tells_what_a_press_would_do() {
    let (tell, heard) = mpsc::channel();
    let mut stage = Stage::new(400.0, 60.0);
    let view = |on: bool, waits: bool| -> Element<'static, Said> {
        switch(&kit(), on, |on| Said::Step(i32::from(on)))
            .disabled(waits)
            .into()
    };
    stage.operate(view(false, false), Listen(tell.clone()));
    stage.operate(view(true, false), Listen(tell.clone()));
    stage.operate(view(true, true), Listen(tell));
    let heard: Vec<_> = heard.iter().collect();
    assert_eq!(heard, [Said::Step(1), Said::Step(0)]);
}

/// Hears where the container with an ID is, as a page asks that wants to
/// scroll to it.
struct Locate(Id, mpsc::Sender<Rectangle>);

impl Operation for Locate {
    fn traverse(&mut self, operate: &mut dyn FnMut(&mut dyn Operation)) {
        operate(self);
    }

    fn container(&mut self, id: Option<&Id>, bounds: Rectangle) {
        if id == Some(&self.0) {
            self.1.send(bounds).unwrap();
        }
    }
}

#[test]
fn a_control_tells_once_where_it_is() {
    let (tell, heard) = mpsc::channel();
    let mut stage = Stage::new(400.0, 60.0);
    let view = || -> Element<'static, Said> {
        let delete = action(&kit(), "Delete").on_press(Said::Inner);
        delete.only_icon(Icon::X).id("delete").into()
    };
    let place = stage.find(view(), Id::new("delete")).unwrap();
    stage.operate(view(), Locate(Id::new("delete"), tell));
    assert_eq!(heard.iter().collect::<Vec<_>>(), [place]);
}

#[test]
fn details_become_a_sheet_that_escape_closes_in_a_narrow_window() {
    let panes = Panes::default();
    let view = |width: f32| -> Element<'_, Said> {
        let kit = kit();
        let room = Room::new(&kit, Size::new(width, 600.0));
        let main = action(&kit, "Work").width(Length::Fill).on_press(Said::Row);
        workbench(&kit, room, &panes, |_| Said::Pane, "page", main)
            .list(list_seam("list"), label(&kit, "List"))
            .inspector(
                inspector_seam("inspector"),
                label(&kit, "About it"),
                Said::Close,
            )
            .into()
    };
    let mut stage = Stage::new(1200.0, 600.0);
    let wide = stage.find(view(1200.0), "About it").unwrap();
    let list = stage.find(view(1200.0), "List").unwrap();
    assert!(list.x < 200.0 && wide.x >= 1200.0 - 340.0);
    assert!(stage.find(view(1200.0), "Close").is_none());
    assert!(stage.key(view(1200.0), Named::Escape, NONE).is_empty());

    stage.reset(Size::new(900.0, 600.0));
    assert!(stage.find(view(900.0), "Close").is_some());
    let work = stage.find(view(900.0), "Work").unwrap();
    assert!(work.x < 700.0, "the work stays below the sheet");
    let said = stage.key(view(900.0), Named::Escape, NONE);
    assert_eq!(said, [Said::Close]);
    // The part of the page that is not covered still works.
    stage.point(view(900.0), 300.0, 15.0);
    stage.press(view(900.0));
    assert_eq!(stage.release(view(900.0)), [Said::Row]);
}

#[test]
fn tab_goes_past_what_lies_below_a_sheet() {
    let panes = Panes::default();
    let view = |width: f32| -> Element<'_, Said> {
        let kit = kit();
        let room = Room::new(&kit, Size::new(width, 600.0));
        let near = action(&kit, "Near").on_press(Said::Row);
        let far = action(&kit, "Far").on_press(Said::Inner);
        let main = row![near, Space::new().width(Length::Fill), far];
        let details = action(&kit, "Delete").on_press(Said::Cancel);
        let seam = inspector_seam("inspector");
        workbench(&kit, room, &panes, |_| Said::Pane, "page", main)
            .inspector(seam, details, Said::Close)
            .into()
    };
    let mut stage = Stage::new(1200.0, 600.0);
    let mut reaches = |width: f32, all: &[Said]| {
        stage.reset(Size::new(width, 600.0));
        for _ in 0..2 {
            for one in all {
                stage.operate(view(width), focus::next::<()>());
                let said = stage.key(view(width), Named::Enter, NONE);
                assert_eq!(said, std::slice::from_ref(one), "{width}");
            }
        }
    };
    reaches(1200.0, &[Said::Row, Said::Inner, Said::Pane, Said::Cancel]);
    reaches(900.0, &[Said::Row, Said::Close, Said::Cancel]);
}

#[test]
fn details_give_the_keyboard_back_when_they_close() {
    let panes = Panes::default();
    let view = |width: f32, details: bool| -> Element<'_, Said> {
        let kit = kit();
        let room = Room::new(&kit, Size::new(width, 600.0));
        let named = |name: &'static str, said| {
            action(&kit, name).id(name).on_press(said)
        };
        let main = row![named("Films", Said::Inner), named("Row", Said::Row)];
        let bench = workbench(&kit, room, &panes, |_| Said::Pane, "page", main);
        if !details {
            return bench.into();
        }
        let delete = named("Delete", Said::Cancel);
        let seam = inspector_seam("inspector");
        bench.inspector(seam, delete, Said::Close).into()
    };
    for width in [1200.0, 900.0] {
        let mut stage = Stage::new(width, 600.0);
        for name in ["Row", "Delete"] {
            stage.operate(view(width, true), focus::on::<()>(Id::new(name)));
            stage.wait(view(width, true), 16);
        }
        let said = stage.key(view(width, true), Named::Enter, NONE);
        assert_eq!(said, [Said::Cancel]);
        stage.wait(view(width, false), 16);
        let said = stage.key(view(width, false), Named::Enter, NONE);
        assert_eq!(said, [Said::Row], "at {width}");

        // Nothing lights up for somebody who uses the pointer.
        let delete = stage.find(view(width, true), Id::new("Delete"));
        let delete = delete.unwrap().center();
        stage.point(view(width, true), delete.x, delete.y);
        stage.press(view(width, true));
        assert_eq!(stage.release(view(width, true)), [Said::Cancel]);
        stage.wait(view(width, true), 16);
        stage.wait(view(width, false), 16);
        let said = stage.key(view(width, false), Named::Enter, NONE);
        assert!(said.is_empty(), "at {width}: {said:?}");
    }
}

/// A page with a field, whose value may be wrong, waiting or in the way.
fn editing(value: &'static str, details: bool) -> Element<'static, Said> {
    static PANES: std::sync::LazyLock<Panes> =
        std::sync::LazyLock::new(Panes::default);
    let kit = kit();
    let wrong = value.parse::<u8>().is_err().then_some("Not a number");
    let field = field::text(&kit, value)
        .id("value")
        .on_input(Said::Text)
        .problem(wrong);
    let rows = (0..40).map(|row| label(&kit, format!("Row {row}")).into());
    let page = scroll(&kit, Column::new().push(field).extend(rows));
    let bar = (value != "5").then(|| {
        changes(&kit, "1 change", "Nothing restarts.", Said::Cancel, None)
            .into()
    });
    let room = Room::new(&kit, Size::new(1200.0, 400.0));
    let page = above(page, bar);
    let bench = workbench(&kit, room, &PANES, |_| Said::Pane, "settings", page);
    let seam = inspector_seam("inspector");
    if details {
        bench
            .inspector(seam, label(&kit, "About it"), Said::Close)
            .into()
    } else {
        bench.into()
    }
}

#[test]
fn an_input_keeps_the_keyboard_while_the_page_around_it_changes() {
    let mut stage = Stage::new(1200.0, 400.0);
    stage.operate(editing("5", false), focus::on::<()>(Id::new("value")));
    let typed = |text: &str| [Said::Text(text.into())];
    assert_eq!(stage.letter(editing("5", false), "x"), typed("5x"));
    // Now a problem shows below it and the bar for changes comes up.
    assert_eq!(stage.letter(editing("5x", false), "y"), typed("5xy"));
    // An inspector opens beside the page.
    assert_eq!(stage.letter(editing("52", true), "1"), typed("521"));
    // Everything goes away again.
    assert_eq!(stage.letter(editing("5", false), "7"), typed("57"));
}

#[test]
fn a_bar_that_goes_away_gives_the_keyboard_back_to_the_page() {
    let mut stage = Stage::new(1200.0, 400.0);
    stage.operate(editing("52", false), focus::on::<()>(Id::new("value")));
    stage.wait(editing("52", false), 16);
    stage.operate(editing("52", false), focus::previous::<()>());
    stage.wait(editing("52", false), 16);
    let said = stage.key(editing("52", false), Named::Enter, NONE);
    assert_eq!(said, [Said::Cancel], "the change is taken back");
    stage.wait(editing("5", false), 16);
    let said = stage.letter(editing("5", false), "7");
    assert_eq!(said, [Said::Text("57".into())]);
}

#[test]
fn the_way_back_to_the_default_gives_the_keyboard_to_the_setting() {
    let view = |changed: bool, waits: bool| -> Element<'static, Said> {
        let kit = kit();
        let louder = action(&kit, "Louder").id("louder");
        let louder = louder.on_press_maybe((!waits).then_some(Said::Inner));
        let row = setting(&kit, "Volume", louder);
        let row = if changed { row.undo(Said::Cancel) } else { row };
        row.into()
    };
    for waits in [false, true] {
        let mut stage = Stage::new(900.0, 80.0);
        stage.operate(view(true, false), focus::previous::<()>());
        stage.wait(view(true, false), 16);
        let said = stage.key(view(true, false), Named::Enter, NONE);
        assert_eq!(said, [Said::Cancel]);
        // The control may have to wait for the answer to that.
        stage.wait(view(false, waits), 16);
        stage.wait(view(false, false), 16);
        let said = stage.key(view(false, false), Named::Enter, NONE);
        assert_eq!(said, [Said::Inner], "waits: {waits}");
    }
}

#[test]
fn a_search_keeps_the_keyboard_after_the_first_letter() {
    let mut stage = Stage::new(600.0, 56.0);
    let view = |value: &'static str| -> Element<'static, Said> {
        field::search(&kit(), value, "Find a title")
            .shortcut("Ctrl K")
            .id("find")
            .on_input(Said::Text)
            .into()
    };
    stage.operate(view(""), focus::on::<()>(Id::new("find")));
    assert_eq!(stage.letter(view(""), "a"), [Said::Text("a".into())]);
    assert_eq!(stage.letter(view("a"), "b"), [Said::Text("ab".into())]);
    assert!(stage.find(view("a"), "Find a title").is_none());
}

#[test]
fn the_input_of_a_bar_keeps_the_keyboard_while_the_bar_gives_way() {
    let mut stage = Stage::new(900.0, 56.0);
    let view = |wide: bool| -> Element<'static, Said> {
        let kit = kit();
        let find = field::search(&kit, "", "Titles").large().id("find");
        let go = action(&kit, "Search").id("go").lead().on_press(Said::Inner);
        let (name, go) = match wide {
            true => ("Your library", go),
            false => ("", go.only_icon(Icon::Search)),
        };
        let back = wide.then(|| action(&kit, "Back").on_press(Said::Cancel));
        bar(&kit, name)
            .back(back)
            .asks(find.on_input(Said::Text))
            .action(go)
            .into()
    };
    stage.operate(view(true), focus::on::<()>(Id::new("find")));
    for wide in [true, false, true] {
        let typed = stage.letter(view(wide), "a");
        assert_eq!(typed, [Said::Text("a".into())], "wide: {wide}");
    }
    let name = stage.find(view(true), "Your library").unwrap();
    let find = stage.find(view(true), Id::new("find")).unwrap();
    let go = stage.find(view(true), Id::new("go")).unwrap();
    assert!(name.x + name.width <= find.x);
    assert!(find.x + find.width <= go.x);
    // A sign alone lies in a square at the end of the bar.
    let go = stage.find(view(false), Id::new("go")).unwrap();
    assert_eq!((go.width, go.height), (55.0, 55.0));
    assert_eq!(go.x + go.width, 900.0);
}

#[test]
fn what_stands_beside_tabs_comes_and_goes_without_them() {
    let mut stage = Stage::new(600.0, 46.0);
    let view = |searching: bool| -> Element<'static, Said> {
        let kit = kit();
        let tab = |name: &'static str, at: usize| {
            cell(&kit, name).id(name).on_press(Said::Number(at))
        };
        let note: Option<Element<'static, Said>> =
            searching.then(|| label(&kit, "Searching").into());
        tabs(&kit, [tab("Movies", 0), tab("Series", 1)])
            .trail(note)
            .into()
    };
    let before = stage.find(view(false), Id::new("Series")).unwrap();
    stage.operate(view(false), focus::on::<()>(Id::new("Series")));
    for searching in [true, false] {
        let said = stage.key(view(searching), Named::Enter, NONE);
        assert_eq!(said, [Said::Number(1)], "searching: {searching}");
        let tab = stage.find(view(searching), Id::new("Series")).unwrap();
        assert_eq!(tab, before, "searching: {searching}");
    }
    let note = stage.find(view(true), "Searching").unwrap();
    let end = note.x + note.width;
    assert!((end - 582.0).abs() < 1.0, "it ends at {end}");
}

#[test]
fn tabs_move_together_and_onto_a_second_line_before_they_are_cut() {
    const NAMES: [&str; 4] =
        ["What it brings", "Catalogue", "Rules", "Who may watch"];
    let view = |room: f32| -> Element<'static, Said> {
        let kit = kit();
        let tab = |(at, name): (usize, &'static str)| {
            cell(&kit, name).id(name).on_press(Said::Number(at))
        };
        let all = NAMES.into_iter().enumerate().map(tab);
        Column::new().push(tabs(&kit, all).within(room)).into()
    };
    let mut stage = Stage::new(700.0, 200.0);
    let mut places = |room: f32| {
        stage.reset(Size::new(room, 200.0));
        NAMES.map(|name| stage.find(view(room), Id::new(name)).unwrap())
    };
    let (wide, close, two) = (places(700.0), places(430.0), places(320.0));
    for at in 0..4 {
        assert_eq!((wide[at].y, close[at].y), (wide[0].y, wide[0].y));
        assert!(close[at].width < wide[at].width, "{}", NAMES[at]);
    }
    assert!(close[3].x + close[3].width <= 430.0);
    assert_eq!(two[0].y, two[1].y);
    assert_eq!(two[2].x, two[0].x);
    assert!(two[2].y > two[0].y + two[0].height);
    assert!(two.iter().all(|one| one.width >= wide[3].width.min(159.0)));
}

#[test]
fn the_shortcut_of_a_search_leaves_before_its_words_are_cut() {
    let view = || -> Element<'static, Said> {
        let search = field::search(&kit(), "", "Find a title");
        search.shortcut("Ctrl K").into()
    };
    let mut stage = Stage::new(300.0, 56.0);
    let whole = stage.find(view(), "Find a title").unwrap();
    assert!(stage.find(view(), "Ctrl K").is_some());
    stage.reset(Size::new(whole.x + whole.width + 20.0, 56.0));
    let words = stage.find(view(), "Find a title").unwrap();
    assert_eq!(words.width, whole.width);
    assert!(stage.find(view(), "Ctrl K").is_none());
}

#[test]
fn a_page_keeps_its_place_when_details_open_and_loses_it_to_another_page() {
    let mut stage = Stage::new(1200.0, 400.0);
    stage.point(editing("5", false), 200.0, 200.0);
    stage.wheel(editing("5", false), 8.0);
    assert!(stage.find(editing("5", false), "Row 0").is_none());
    assert!(stage.find(editing("5", true), "Row 0").is_none());
    let kit = kit();
    let panes = Panes::default();
    let other = || -> Element<'_, Said> {
        let rows = (0..40).map(|row| label(&kit, format!("Row {row}")).into());
        let page = above(scroll(&kit, Column::with_children(rows)), None);
        let room = Room::new(&kit, Size::new(1200.0, 400.0));
        workbench(&kit, room, &panes, |_| Said::Pane, "other", page).into()
    };
    assert!(stage.find(other(), "Row 0").is_some());
}

/// Puts another button below something, which shows where that ends.
fn on_top<'a>(
    kit: &Kit,
    tested: impl Into<Element<'a, Said>>,
) -> Element<'a, Said> {
    let below = action(kit, "Below").id("below").on_press(Said::Row);
    Column::new().push(tested).push(below).into()
}

/// Where the letters of a word are. Its button has the same name.
fn letters(
    stage: &mut Stage,
    view: Element<'_, Said>,
    word: &'static str,
) -> Rectangle {
    let find = move |candidate: Candidate<'_>| match candidate {
        Candidate::Text {
            id: None, content, ..
        } if content == word => Some(Target::from(candidate)),
        _ => None,
    };
    stage.find(view, find).expect(word)
}

#[test]
fn a_decision_never_cuts_its_actions_while_there_is_another_line() {
    const WORDS: [&str; 3] = ["Keep as new", "Ignore", "Use The Fall (2006)"];
    for scale in [1.0, 1.5] {
        let kit = Kit::new(scale);
        let view = || {
            let named = |word: &'static str| {
                action(&kit, word).id(word).on_press(Said::Inner)
            };
            let [first, second, last] = WORDS.map(named);
            let actions = [first, second, last.lead()];
            on_top(&kit, decision(&kit, "Its length fits", actions))
        };
        let mut stage = Stage::new(900.0 * scale, 400.0);
        let words = |stage: &mut Stage| {
            WORDS.map(|word| letters(stage, view(), word).width)
        };
        let whole = words(&mut stage);
        assert!(stage.find(view(), "Its length fits").is_some());
        let tall = [900.0, 428.0, 300.0].map(|room| {
            stage.reset(Size::new(room * scale, 400.0));
            assert_eq!(words(&mut stage), whole, "{room} at {scale}");
            let lead = stage.find(view(), Id::new(WORDS[2])).unwrap();
            assert_eq!(lead.x + lead.width, room * scale);
            let end = stage.find(view(), Id::new("below")).unwrap().y;
            assert_eq!(lead.y + lead.height, end, "it stays the last one");
            end
        });
        assert_eq!(tall[0], tall[1]);
        assert!(tall[1] < tall[2]);
        assert!(stage.find(view(), "Its length fits").is_none());
    }
}

#[test]
fn words_that_nobody_may_miss_are_whole_at_every_width() {
    const WORDS: &str = "Mira and family can play 1,291 titles as soon as \
                         you agree, and nobody else gets in by this link.";
    const ACTIONS: [&str; 2] = ["Refuse", "Let Mira and family in"];
    for scale in [1.0, 1.5] {
        let kit = Kit::new(scale);
        let view = || {
            let named = |word: &'static str| {
                action(&kit, word).id(word).on_press(Said::Inner)
            };
            let [refuse, agree] = ACTIONS.map(named);
            let bar = decision(&kit, WORDS, [refuse, agree.lead()]);
            on_top(&kit, bar.whole())
        };
        let mut stage = Stage::new(1600.0 * scale, 400.0);
        let line = letters(&mut stage, view(), WORDS);
        let mut is_above = Vec::new();
        for room in [1600.0, 900.0, 480.0, 428.0, 300.0] {
            stage.reset(Size::new(room * scale, 400.0));
            let words = letters(&mut stage, view(), WORDS);
            let lines = words.height / line.height;
            assert!(words.width * lines >= line.width, "{room} at {scale}");
            let [first, last] =
                ACTIONS.map(|word| stage.find(view(), Id::new(word)).unwrap());
            let above = words.y + words.height < first.y;
            assert!(above || words.x + words.width < first.x);
            assert_eq!(last.x + last.width, room * scale);
            let end = stage.find(view(), Id::new("below")).unwrap().y;
            assert_eq!(last.y + last.height, end);
            is_above.push(above);
        }
        assert_eq!(is_above, [false, false, true, true, true]);
    }
}

#[test]
fn a_remark_that_somebody_has_to_read_goes_below_its_heading() {
    const NAME: &str = "Waits until then";
    const NOTE: &str = "29 of its 41 films. The other 12 play from your own \
                        files.";
    for scale in [1.0, 1.5] {
        let kit = Kit::new(scale);
        let view = || {
            let add = action(&kit, "Add").id("add").on_press(Said::Inner);
            on_top(&kit, bar(&kit, NAME).note(NOTE).action(add).whole())
        };
        let mut stage = Stage::new(900.0 * scale, 400.0);
        let line = letters(&mut stage, view(), NOTE);
        for room in [900.0, 480.0, 300.0] {
            stage.reset(Size::new(room * scale, 400.0));
            let name = letters(&mut stage, view(), NAME);
            let note = letters(&mut stage, view(), NOTE);
            let lines = note.height / line.height;
            assert!(note.width * lines >= line.width, "{room} at {scale}");
            let is_beside = note.y < name.y + name.height;
            assert_eq!(is_beside, room > 480.0, "{room} at {scale}");
            let add = stage.find(view(), Id::new("add")).unwrap();
            assert!(note.x + note.width < add.x);
            // What belongs to the right end is as high as all of it.
            let end = stage.find(view(), Id::new("below")).unwrap().y;
            assert_eq!((add.y, add.height), (0.0, end - 1.0));
        }
    }
}

#[test]
fn choices_beside_what_is_chosen_stay_whole_above_the_actions() {
    const ACTIONS: [&str; 3] = ["Clear", "Leave out", "Take 3 films"];
    for scale in [1.0, 1.5] {
        let kit = Kit::new(scale);
        let view = || {
            let named = |word: &'static str| {
                action(&kit, word).id(word).on_press(Said::Inner)
            };
            let [clear, leave, take] = ACTIONS.map(named);
            let library = Space::new().width(kit.px(200.0)).height(30.0);
            let bar = decision(&kit, "", [clear, leave, take.lead()])
                .summary("3 films chosen")
                .also(named("Choose all"))
                .also(container(library).id("library"));
            on_top(&kit, bar.whole())
        };
        let mut stage = Stage::new(1400.0 * scale, 400.0);
        let all = letters(&mut stage, view(), "Choose all").width;
        for room in [1400.0, 672.0, 480.0, 320.0] {
            stage.reset(Size::new(room * scale, 400.0));
            let words = letters(&mut stage, view(), "Choose all");
            assert_eq!(words.width, all, "{room} at {scale}");
            let library = stage.find(view(), Id::new("library")).unwrap();
            assert_eq!(library.width, kit.px(200.0), "{room} at {scale}");
            let [first, .., last] =
                ACTIONS.map(|word| stage.find(view(), Id::new(word)).unwrap());
            let is_above = library.y + library.height <= first.y;
            let is_beside = library.x + library.width <= first.x;
            assert!(is_above || is_beside, "{room} at {scale}");
            assert!(last.x + last.width <= room * scale);
        }
    }
}

#[test]
fn a_row_shows_all_that_somebody_has_to_read_in_it() {
    const STATE: &str = "Its owner has not agreed yet";
    for scale in [1.0, 1.5] {
        let kit = Kit::new(scale);
        let row = |whole: bool| {
            let row = entry(&kit, "Cinema Berg").detail(STATE, Ink::Attention);
            let row = row.aside("12,340", "titles").on_press(Said::Inner);
            on_top(&kit, if whole { row.whole() } else { row })
        };
        let mut stage = Stage::new(900.0 * scale, 400.0);
        let line = letters(&mut stage, row(true), STATE);
        let mut end = |room: f32, whole: bool| {
            stage.reset(Size::new(room * scale, 400.0));
            let words = letters(&mut stage, row(whole), STATE);
            let below = stage.find(row(whole), Id::new("below")).unwrap();
            let air = below.y - words.y - words.height;
            assert!(air >= kit.px(8.0), "{room} at {scale}: {air}");
            (words.height / line.height, below.y)
        };
        assert_eq!(end(900.0, true), end(900.0, false));
        let (one, two) = (end(190.0, false), end(190.0, true));
        assert_eq!((one.0, two.0), (1.0, 2.0), "{scale}");
        assert!(two.1 >= one.1, "the row is as high as its words need");
    }
}

#[test]
fn a_sentence_on_top_of_a_page_goes_on_on_a_second_line() {
    const SENTENCE: &str = "The last backup is from yesterday 04:00";
    for scale in [1.0, 1.5] {
        let kit = Kit::new(scale);
        let view = || {
            let again = action(&kit, "Back up now").id("again");
            let again = again.on_press(Said::Inner);
            on_top(&kit, statement(&kit, SENTENCE).trail(again))
        };
        let mut stage = Stage::new(900.0 * scale, 400.0);
        let lines = [900.0, 430.0, 220.0].map(|room| {
            stage.reset(Size::new(room * scale, 400.0));
            let sentence = letters(&mut stage, view(), SENTENCE);
            let again = stage.find(view(), Id::new("again")).unwrap();
            assert!(sentence.x + sentence.width <= room * scale);
            let below = again.y >= sentence.y + sentence.height;
            assert_eq!(below, room < 900.0, "{room} at {scale}");
            sentence.height / kit.px(30.0)
        });
        // Two lines are enough at 430. At 220 the second one is cut.
        assert_eq!(lines, [1.0, 2.0, 2.0]);
    }
}

#[test]
fn the_lower_part_of_a_short_page_reaches_the_end_of_the_window() {
    let mut stage = Stage::new(300.0, 700.0);
    let mut lower = |upper: f32, lower: f32| {
        let part = |id: &'static str, height: f32| {
            container(Space::new().height(height)).id(id).width(50.0)
        };
        let page = reaching(400.0, part("upper", upper), part("lower", lower));
        let view: Element<'_, Said> = page.into();
        let lower = stage.find(view, Id::new("lower")).unwrap();
        (lower.x, lower.y, lower.y + lower.height)
    };
    assert_eq!(lower(100.0, 50.0), (0.0, 100.0, 400.0));
    // A longer page keeps its length, whatever is above.
    assert_eq!(lower(100.0, 500.0), (0.0, 100.0, 600.0));
    assert_eq!(lower(450.0, 50.0), (0.0, 450.0, 500.0));
}

#[test]
fn a_long_value_among_facts_goes_on_below_its_beginning() {
    const COMMAND: &str = "sudo grep TOKEN /var/lib/service/secrets.env";
    let kit = kit();
    let view = || {
        let known = [("NixOS", COMMAND.into())];
        on_top(&kit, ferrex_player_kit::facts(&kit, known))
    };
    let mut stage = Stage::new(900.0, 400.0);
    let one = letters(&mut stage, view(), COMMAND);
    stage.reset(Size::new(300.0, 400.0));
    let two = letters(&mut stage, view(), COMMAND);
    assert_eq!((two.x, two.height), (one.x, 2.0 * one.height));
    let below = stage.find(view(), Id::new("below")).unwrap();
    assert!(below.y >= two.y + two.height);
}

#[test]
fn a_warning_in_a_narrow_page_has_ordinary_buttons_below_its_words() {
    const DETAIL: &str = "They are missing until that is solved.";
    for scale in [1.0, 1.5] {
        let kit = Kit::new(scale);
        let view = || {
            let look = action(&kit, "Look at them")
                .id("look")
                .on_press(Said::Inner);
            let title = "14 files or folders could not be used";
            on_top(&kit, attention(&kit, title, DETAIL).action(look))
        };
        let mut stage = Stage::new(900.0 * scale, 400.0);
        let places = |stage: &mut Stage| {
            let words = letters(stage, view(), DETAIL);
            let button = stage.find(view(), Id::new("look")).unwrap();
            let below = stage.find(view(), Id::new("below")).unwrap();
            (words, button, below.y)
        };
        // Beside the words it is as high as the block.
        let (words, button, end) = places(&mut stage);
        assert!(button.x >= words.x + words.width);
        assert_eq!(button.y + button.height, end);
        stage.reset(Size::new(430.0 * scale, 400.0));
        let (words, button, end) = places(&mut stage);
        assert_eq!(button.x, words.x);
        assert_eq!(button.height, kit.px(36.0));
        assert!(button.y >= words.y + words.height);
        assert_eq!(end - button.y - button.height, kit.px(12.0));
        // The form that does not suit the width is out of reach.
        for said in [Said::Inner, Said::Row, Said::Inner] {
            stage.operate(view(), focus::next::<()>());
            assert_eq!(stage.key(view(), Named::Enter, NONE), [said]);
        }
    }
}

#[test]
fn an_action_keeps_the_keyboard_when_its_word_changes() {
    let mut stage = Stage::new(300.0, 60.0);
    let view = |paused: bool| -> Element<'static, Said> {
        let word = if paused { "Resume" } else { "Pause" };
        action(&kit(), word)
            .id("pause")
            .on_press(Said::Inner)
            .into()
    };
    stage.operate(view(false), focus::on::<()>(Id::new("pause")));
    assert_eq!(stage.key(view(false), Named::Enter, NONE), [Said::Inner]);
    assert_eq!(stage.key(view(true), Named::Enter, NONE), [Said::Inner]);
}

#[test]
fn an_action_keeps_the_keyboard_when_there_is_no_room_for_its_word() {
    let mut stage = Stage::new(300.0, 120.0);
    let view = |narrow: bool| -> Element<'static, Said> {
        let edit = action(&kit(), "Edit").id("edit").on_press(Said::Inner);
        if narrow {
            edit.only_icon(Icon::Pencil).into()
        } else {
            edit.icon(Icon::Pencil).into()
        }
    };
    stage.operate(view(false), focus::on::<()>(Id::new("edit")));
    for narrow in [false, true, false] {
        stage.wait(view(narrow), 16);
        let said = stage.key(view(narrow), Named::Enter, NONE);
        assert_eq!(said, [Said::Inner], "narrow: {narrow}");
        // The hint of the sign alone does not stay behind without words.
        assert_eq!(stage.find(view(narrow), ""), None, "narrow: {narrow}");
    }
}

#[test]
fn a_control_that_waits_keeps_its_place_for_the_keyboard() {
    let view = |waits: bool| -> Element<'static, Said> {
        let kit = kit();
        let turn = switch(&kit, false, |_| Said::Number(1));
        row![
            action(&kit, "Before").on_press(Said::Number(0)),
            turn.id("turn").disabled(waits),
            action(&kit, "After").on_press(Said::Number(2)),
        ]
        .into()
    };
    let mut stage = Stage::new(400.0, 60.0);
    stage.operate(view(false), focus::on::<()>(Id::new("turn")));
    let turned = stage.key(view(false), Named::Enter, NONE);
    assert_eq!(turned, [Said::Number(1)]);
    // Tab goes on from it while the answer is on its way, and only one of
    // them has the keyboard after that.
    stage.operate(view(true), focus::next::<()>());
    let after = stage.key(view(true), Named::Enter, NONE);
    assert_eq!(after, [Said::Number(2)]);
    let after = stage.key(view(false), Named::Enter, NONE);
    assert_eq!(after, [Said::Number(2)]);
}

#[test]
fn a_button_drawn_elsewhere_shows_its_ring_for_the_keyboard_only() {
    let mut stage = Stage::new(120.0, 60.0);
    let view = || -> Element<'static, Said> {
        let play = button("Play").on_press(Said::Inner);
        keyboard_action_with_id(play, Said::Inner, 1.0, "play")
    };
    let rest = stage.draw(view());
    stage.point(view(), 20.0, 15.0);
    stage.press(view());
    assert_eq!(stage.release(view()), [Said::Inner]);
    stage.leave();
    assert!(stage.draw(view()) == rest);

    // The pointer left the keyboard here all the same, and a key shows it.
    assert_eq!(stage.key(view(), Named::Enter, NONE), [Said::Inner]);
    assert!(stage.draw(view()) != rest);
}

#[test]
fn a_keyboard_action_keeps_the_caption_tooltip_on_its_content() {
    let view = || -> Element<'static, Said> {
        let caption = iced::widget::tooltip(
            "Film",
            "The complete title",
            iced::widget::tooltip::Position::Bottom,
        );
        keyboard_action_with_id(caption, Said::Inner, 1.0, "film")
    };
    let mut stage = Stage::new(240., 100.);
    let rest = stage.draw(view());
    stage.point(view(), 8., 8.);
    assert!(stage.draw(view()) != rest);
    stage.point(view(), 200., 80.);
    assert!(stage.draw(view()) == rest);
}

#[test]
fn a_chosen_card_keeps_the_keyboard_and_has_its_frame_above_it() {
    let view = |chosen: bool| -> Element<'static, Said> {
        let kit = kit();
        let name = field::text(&kit, "A").id("name").on_input(Said::Text);
        let card = surface(Paint::fill(tone::raised()), name).fill();
        framed(&kit, chosen, 0.0, card)
    };
    let mut stage = Stage::new(200.0, 80.0);
    let corner = |pixels: Vec<u8>| [pixels[0], pixels[1], pixels[2]];
    let plain = corner(stage.draw(view(false)));
    let chosen = corner(stage.draw(view(true)));
    assert_ne!(chosen, plain, "the card hides its frame");
    // Being chosen changes nothing else.
    stage.operate(view(false), focus::on::<()>(Id::new("name")));
    for chosen in [true, false] {
        let typed = stage.letter(view(chosen), "b");
        assert_eq!(typed, [Said::Text("Ab".into())]);
    }
}

#[test]
fn covers_of_every_size_have_a_corner_that_can_be_seen() {
    let corner = |width, height| picture::corner(Size::new(width, height));
    // The usual poster, the one on the page of a title, and a still.
    assert_eq!(corner(200.0, 300.0), 6.0);
    assert_eq!(corner(300.0, 450.0), 9.0);
    assert_eq!(corner(320.0, 180.0), 5.4);
    // A share of these would hardly be a pixel.
    assert_eq!(corner(32.0, 48.0), 3.0);
    assert_eq!(corner(85.0, 48.0), 3.0);
}

#[test]
fn a_cover_is_round_and_so_is_the_frame_of_a_chosen_one() {
    const SIZE: Size = Size::new(200.0, 300.0);
    let mut stage = Stage::new(SIZE.width, SIZE.height);
    let mut draw = |view: Element<'static, Said>| {
        let pixels = stage.draw(view);
        // Its corner, and the middle of its upper edge.
        [0, 100].map(|x: usize| pixels[4 * x..4 * x + 3].to_vec())
    };
    let cover = || artwork(&kit(), None, "", SIZE);
    let corner = picture::corner(SIZE);
    let nothing = draw(Space::new().into());
    let plain = draw(cover());
    assert_eq!(plain[0], nothing[0], "the cover is square");
    assert_ne!(plain[1], nothing[1]);
    let chosen = draw(framed(&kit(), true, corner, cover()));
    assert_eq!(chosen[0], nothing[0], "the frame is square");
    assert_ne!(chosen[1], plain[1]);
}

#[test]
fn a_picture_is_round_at_the_corners_that_were_chosen() {
    const SIDE: usize = 64;
    let white = image::Handle::from_rgba(64, 64, vec![255; 4 * SIDE * SIDE]);
    let mut stage = Stage::new(64.0, 64.0);
    for chosen in 0..4 {
        let mut radii = [0.0; 4];
        radii[chosen] = 20.0;
        let [top_left, top_right, bottom_right, bottom_left] = radii;
        let round = Radius {
            top_left,
            top_right,
            bottom_right,
            bottom_left,
        };
        let picture: Element<'static, Said> = image(white.clone())
            .border_radius(picture::corners(round))
            .into();
        let pixels = stage.draw(picture);
        let last = SIDE - 1;
        let cut = [(0, 0), (last, 0), (last, last), (0, last)]
            .map(|(x, y)| pixels[4 * (y * SIDE + x)] < 128);
        // Once Iced takes the corners as they are, `corners` has to go.
        assert_eq!(cut, radii.map(|radius| radius > 0.0));
    }
}

/// Every pixel as light, which is how the renderer mixes colors.
fn lights(pixels: &[u8]) -> Vec<f32> {
    let light = |pixel: &[u8]| {
        let color = Color::from_rgb8(pixel[0], pixel[1], pixel[2]);
        let [red, green, blue, _] = color.into_linear();
        0.2126 * red + 0.7152 * green + 0.0722 * blue
    };
    pixels.chunks(4).map(light).collect()
}

/// The contrast of a sign to what lies right beside its strokes on a white
/// picture, the weakest place first.
fn beside_strokes(
    stage: &mut Stage,
    view: impl Fn(Color) -> Element<'static, Said>,
) -> Vec<f32> {
    // On black only the sign shows. What is lighter on white is the picture.
    let sign = lights(&stage.draw(view(Color::BLACK)));
    let all = lights(&stage.draw(view(Color::WHITE)));
    let ink = sign.iter().copied().fold(0.0, f32::max);
    let row = stage.size.width as usize;
    let mut contrasts = Vec::new();
    for at in row..sign.len() - row {
        let around = [at - row, at - 1, at + 1, at + row];
        let stroke = around.iter().any(|at| sign[*at] > 0.5 * ink);
        if stroke && sign[at] < 0.1 * ink {
            contrasts.push((ink + 0.05) / (all[at] - sign[at] + 0.05));
        }
    }
    contrasts.sort_by(f32::total_cmp);
    contrasts
}

#[test]
fn a_bare_sign_on_a_white_picture_has_a_shadow_and_no_plate() {
    let mut stage = Stage::new(140.0, 140.0);
    for scale in [1.0, 1.1, 1.25, 1.5, 2.0] {
        // Such a dark color is only lightened as much as it needs.
        let dark = Palette {
            first: Rgb([150, 12, 20]),
            ..Palette::DRAWN
        };
        let kit = Kit::new(scale).with_lines_of(&dark);
        for icon in [
            Icon::Play,
            Icon::Ellipsis,
            Icon::X,
            Icon::CircleQuestionMark,
        ] {
            let view = |ground: Color| -> Element<'static, Said> {
                let sign = on_picture(&kit, icon, "Sign");
                surface(Paint::fill(ground), sign).fill().center().into()
            };
            stage.leave();
            let rest = beside_strokes(&mut stage, view);
            stage.point(view(Color::WHITE), 70.0, 70.0);
            let pointed = beside_strokes(&mut stage, view);
            for contrasts in [rest, pointed] {
                let least = contrasts[0];
                assert!(least >= 3.0, "{icon:?} at {scale}: {least}");
            }
            // Its square is large enough for a finger and shows no edge.
            let square = stage.find(view(Color::WHITE), "Sign").unwrap();
            assert!(square.width >= 44.0 * scale - 0.5);
            let pixels = stage.draw(view(Color::WHITE));
            for (at, pixel) in pixels.chunks(4).enumerate() {
                let (x, y) = ((at % 140) as f32, (at / 140) as f32);
                let across = (x + 0.5 - square.center_x()).abs();
                let down = (y + 0.5 - square.center_y()).abs();
                if across.max(down) > square.width / 2.0 - 1.0 {
                    assert!(pixel[1] >= 253, "{icon:?} at {scale}: {x}, {y}");
                }
            }
        }
    }
}

#[test]
fn a_wheel_follows_the_pointer_and_tells_once_when_it_settles() {
    let mut stage = Stage::new(232.0, 232.0);
    // It says new colors, and nothing once they are settled.
    let view = |colors: Colors| -> Element<'static, Option<Colors>> {
        wheel(&kit(), colors, Some).on_release(None).into()
    };
    let one = |said: Vec<Option<Colors>>| match said[..] {
        [Some(colors)] => colors,
        _ => panic!("{said:?}"),
    };
    let usual = Colors::default();
    // Taking hold of the first handle changes nothing yet.
    stage.point(view(usual), 80.0, 152.0);
    assert!(stage.press(view(usual)).is_empty());
    // It stays at the edge when the pointer goes further.
    let right = one(stage.point(view(usual), 900.0, 116.0));
    assert!((right.seed.hue - 90.0).abs() < 1.0, "{right:?}");
    assert_eq!(right.seed.strength, 100.0);
    assert_eq!(stage.release(view(right)), [None]);

    // A press beside the handles brings the first one there, and Escape takes
    // it back.
    stage.point(view(usual), 116.0, 40.0);
    let top = one(stage.press(view(usual)));
    assert!(top.seed.hue < 1.0 && top.seed.strength > 70.0, "{top:?}");
    assert_eq!(stage.key(view(top), Named::Escape, NONE), [Some(usual)]);
    assert!(stage.release(view(usual)).is_empty());

    let turned = stage.key(view(usual), Named::ArrowRight, NONE);
    let [Some(turned), None] = turned[..] else {
        panic!("{turned:?}");
    };
    assert_eq!(turned.seed.hue, Seed::SEA.hue + 1.0);

    // The corners do not belong to it.
    stage.point(view(usual), 4.0, 4.0);
    assert!(stage.press(view(usual)).is_empty());
    assert!(stage.key(view(usual), Named::ArrowRight, NONE).is_empty());
}

#[test]
fn a_slider_follows_the_pointer_and_tells_once_when_it_settles() {
    let mut stage = Stage::new(210.0, 36.0);
    let view = |amount: f32| -> Element<'static, Said> {
        slider(&kit(), 0.0..=100.0, amount, |amount| {
            Said::Number(amount as usize)
        })
        .rest(15.0)
        .on_release(Said::Close)
        .into()
    };
    stage.point(view(15.0), 105.0, 18.0);
    assert_eq!(stage.press(view(15.0)), [Said::Number(50)]);
    // The pointer may leave it, above or beyond its end.
    assert_eq!(stage.point(view(50.0), 500.0, 90.0), [Said::Number(100)]);
    assert!(stage.point(view(100.0), 600.0, 90.0).is_empty());
    assert_eq!(stage.release(view(100.0)), [Said::Close]);

    let less = stage.key(view(100.0), Named::ArrowLeft, NONE);
    assert_eq!(less, [Said::Number(99), Said::Close]);
    assert!(stage.key(view(100.0), Named::ArrowRight, NONE).is_empty());

    // While it is off, Tab goes on from it.
    let off = || -> Element<'static, Said> {
        let level = slider(&kit(), 0.0..=100.0, 40.0, |_| Said::Row);
        level.disabled(true).into()
    };
    stage.send(off(), &[pressed(Key::Named(Named::Shift), NONE, None)]);
    let less = stage.key(view(100.0), Named::ArrowLeft, NONE);
    assert_eq!(less, [Said::Number(99), Said::Close]);

    stage.point(view(40.0), 85.0, 18.0);
    assert!(stage.press(view(40.0)).is_empty());
    assert!(stage.release(view(40.0)).is_empty());
    let usual = stage.press(view(40.0));
    assert_eq!(usual, [Said::Number(15), Said::Close]);
}
