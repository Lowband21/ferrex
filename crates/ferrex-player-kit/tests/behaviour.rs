//! What the parts do with a pointer and a keyboard, with the real renderer
//! and layout.

mod stage;

use ferrex_player_kit::field;
use ferrex_player_kit::keyboard::keyboard_action_with_id;
use ferrex_player_kit::paint::Paint;
use ferrex_player_kit::seam::{Change, Extent, Pane, Panes, Seam};
use ferrex_player_kit::table::column;
use ferrex_player_kit::tip::tip;
use ferrex_player_kit::workbench::{
    Room, inspector_seam, list_seam, workbench,
};
use ferrex_player_kit::{
    Kit, above, action, attention, changes, choice, decision, dialog, focus,
    label, over, press, ruled, scroll, segments, split, table,
};
use iced::advanced::widget::Id;
use iced::keyboard::{Modifiers, key::Named};
use iced::widget::{Column, Space, button, row};
use iced::{Element, Length, Rectangle, Size};
use iced_test::selector::{Candidate, Target};
use stage::Stage;
use std::cell::RefCell;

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
    stage.operate(view(), focus::previous::<()>());
    assert_eq!(read(&mut stage), ["Monday"]);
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
                label(kit, index).into(),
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
