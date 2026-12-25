//! A long list of which only the visible part is there.

use crate::web;
use dioxus::{prelude::*, web::WebEventExt};
use std::ops::Range;

/// One column of a table.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Column {
    pub name: &'static str,
    /// Its width, as in a CSS grid.
    pub width: &'static str,
    /// Its width in a narrow table. Without one it is not there.
    pub narrow: Option<&'static str>,
    pub right: bool,
}

pub const fn column(name: &'static str, width: &'static str) -> Column {
    Column {
        name,
        width,
        narrow: Some(width),
        right: false,
    }
}

impl Column {
    pub const fn right(self) -> Self {
        Self {
            right: true,
            ..self
        }
    }

    /// Has another width in a narrow table.
    pub const fn or(self, narrow: &'static str) -> Self {
        Self {
            narrow: Some(narrow),
            ..self
        }
    }

    /// Leaves a narrow table, with all cells that have the class `leaves`.
    pub const fn leaves(self) -> Self {
        Self {
            narrow: None,
            ..self
        }
    }
}

/// The widths of columns, under the name by which the style sheet knows them.
fn widths(
    name: &'static str,
    columns: impl Iterator<Item = &'static str>,
) -> Attribute {
    let widths = columns.collect::<Vec<_>>().join(" ");
    Attribute::new(name, widths, Some("style"), false)
}

/// How many rows are drawn above and below what can be seen.
const SPARE: usize = 12;
/// How high the names of the columns are, as in the style sheet.
const HEAD: f64 = 32.0;

/// What can be seen of a table that is scrolled this far: the first row, and
/// how many fit.
fn seen(offset: f64, room: f64, height: f64) -> (usize, usize) {
    let top = (offset / height).max(0.0) as usize;
    (top, (room / height).ceil() as usize)
}

/// The rows that are drawn for it.
fn drawn((top, fit): (usize, usize), count: usize) -> Range<usize> {
    let last = (top + fit + SPARE).min(count);
    top.saturating_sub(SPARE).min(last)..last
}

/// The row that a key leads to, by the same keys as on the desktop.
fn led(key: &Key, from: usize, count: usize, page: usize) -> Option<usize> {
    let last = count.checked_sub(1)?;
    let to = match key {
        Key::ArrowUp => from.saturating_sub(1),
        Key::ArrowDown => from + 1,
        Key::PageUp => from.saturating_sub(page),
        Key::PageDown => from + page,
        Key::Home => 0,
        Key::End => last,
        _ => return None,
    };
    Some(to.min(last))
}

/// How far a table has to be scrolled to show a row, which is no further than
/// needed. `room` is what the names of the columns leave.
fn towards(offset: f64, room: f64, height: f64, row: usize) -> f64 {
    let above = row as f64 * height;
    offset.max(above + height - room).min(above)
}

/// Rows of one height. `cells` draws the cells of a row. With `measured` they
/// stay narrow enough to read in a very wide window. Where rows can be chosen,
/// all of them are one stop for Tab, and the keys lead from one to the next.
#[component]
pub fn Table(
    columns: Vec<Column>,
    count: usize,
    height: f64,
    #[props(default)] measured: bool,
    chosen: Option<usize>,
    cells: Callback<usize, Element>,
    onchoose: Option<EventHandler<usize>>,
) -> Element {
    // The first row that can be seen, and how many fit.
    let mut view = use_signal(|| (0_usize, 40_usize));
    // The row that had the keyboard last.
    let mut here = use_signal(|| None::<usize>);
    // Where a key led: the table, how far it is scrolled then, and the row,
    // which has to be drawn first.
    let mut lead = use_signal(|| None::<(web_sys::Element, f64, usize)>);
    use_effect(move || {
        if let Some((table, offset, row)) = lead() {
            web::lead_down(&table, offset, row);
        }
    });
    let widths = vec![
        widths("--columns", columns.iter().map(|column| column.width)),
        widths("--few-columns", columns.iter().flat_map(|one| one.narrow)),
    ];
    let rows = drawn(view(), count);
    let above = rows.start as f64 * height;
    let below = (count - rows.end) as f64 * height;
    let there = [chosen, here()]
        .into_iter()
        .flatten()
        .find(|row| rows.contains(row));
    // The one that Tab leads to.
    let stop = there.unwrap_or(view().0.min(count.saturating_sub(1)));
    // The one that the keys go on from, even if it is not drawn. The chosen
    // one comes first, because new lines move it but not the keyboard.
    let from = there.or(chosen).or(here()).unwrap_or(stop);
    let press = move |event: KeyboardEvent| {
        let table = web::element(&event.as_web_event(), ".table");
        let (Some(choose), Some(table)) = (onchoose, table) else {
            return;
        };
        if !event.modifiers().is_empty() {
            return;
        }
        if event.key() == Key::Enter {
            choose.call(from);
            return;
        }
        let all = f64::from(table.client_height());
        let room = all - HEAD;
        let page = ((room / height) as usize).max(1);
        let Some(to) = led(&event.key(), from, count, page) else {
            return;
        };
        event.prevent_default();
        let offset = f64::from(table.scroll_top());
        let offset = towards(offset, room, height, to);
        view.set(seen(offset, all, height));
        here.set(Some(to));
        lead.set(Some((table, offset, to)));
        // Whoever chooses a row again wants to see less of it.
        if chosen != Some(to) {
            choose.call(to);
        }
    };
    rsx! {
        div {
            class: "table",
            class: if measured { "measured" },
            role: "table",
            "aria-rowcount": "{count}",
            // Where no row takes the keyboard, the arrow keys scroll all of
            // them, which Safari does not see to by itself. Where one does,
            // the table only has it as long as that row is not drawn.
            tabindex: if onchoose.is_some() { "-1" } else { "0" },
            onkeydown: press,
            onscroll: move |event| {
                let room = f64::from(event.client_height());
                let now = seen(event.scroll_top(), room, height);
                // Moving within what is drawn changes nothing.
                if *view.peek() == now {
                    return;
                }
                let leaves = |row: usize| !drawn(now, count).contains(&row);
                if here.peek().is_some_and(leaves) {
                    web::keep_in(&event);
                }
                view.set(now);
            },
            ..widths,
            div { class: "row head", role: "row",
                for column in columns.iter() {
                    span {
                        role: "columnheader",
                        class: if column.right { "right" },
                        class: if column.narrow.is_none() { "leaves" },
                        "{column.name}"
                    }
                }
            }
            div { height: "{above}px" }
            for row in rows {
                div {
                    key: "{row}",
                    class: "row",
                    class: if chosen == Some(row) { "selected" },
                    class: if onchoose.is_some() { "leads" },
                    role: "row",
                    "aria-rowindex": "{row + 1}",
                    tabindex: onchoose
                        .map(|_| if row == stop { "0" } else { "-1" }),
                    height: "{height}px",
                    onfocus: move |_| here.set(Some(row)),
                    onclick: move |_| {
                        if let Some(choose) = onchoose { choose.call(row); }
                    },
                    {cells.call(row)}
                }
            }
            div { height: "{below}px" }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_lead_to_a_row_and_stop_at_the_ends() {
        let led_from = |from, key| led(&key, from, 100, 10);
        assert_eq!(led_from(5, Key::ArrowDown), Some(6));
        assert_eq!(led_from(99, Key::ArrowDown), Some(99));
        assert_eq!(led_from(0, Key::ArrowUp), Some(0));
        assert_eq!(led_from(95, Key::PageDown), Some(99));
        assert_eq!(led_from(5, Key::PageUp), Some(0));
        assert_eq!(led_from(50, Key::Home), Some(0));
        assert_eq!(led_from(50, Key::End), Some(99));
        assert_eq!(led_from(50, Key::Tab), None);
        // The list became shorter meanwhile, or nothing is left of it.
        assert_eq!(led_from(400, Key::ArrowUp), Some(99));
        assert_eq!(led(&Key::ArrowDown, 0, 0, 10), None);
    }

    #[test]
    fn a_row_is_brought_into_view_by_the_shortest_way() {
        let scrolled = |from, row| towards(from, 300.0, 30.0, row);
        assert_eq!(scrolled(60.0, 5), 60.0);
        assert_eq!(scrolled(60.0, 12), 90.0);
        assert_eq!(scrolled(600.0, 3), 90.0);
        // Where not even one row fits, its beginning is what can be seen.
        assert_eq!(towards(0.0, 20.0, 30.0, 5), 150.0);
        // It is drawn before the table is scrolled there.
        for row in [0, 40, 99] {
            let view = seen(scrolled(0.0, row), 332.0, 30.0);
            assert!(drawn(view, 100).contains(&row));
        }
    }
}
