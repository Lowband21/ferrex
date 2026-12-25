//! A long list of which only the visible part is there.

use dioxus::prelude::*;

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

/// Rows of one height. `cells` draws the cells of a row. With `measured` they
/// stay narrow enough to read in a very wide window.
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
    let widths = vec![
        widths("--columns", columns.iter().map(|column| column.width)),
        widths("--few-columns", columns.iter().flat_map(|one| one.narrow)),
    ];
    let (top, fit) = view();
    let first = top.saturating_sub(SPARE).min(count);
    let last = (top + fit + SPARE).min(count);
    let above = first as f64 * height;
    let below = (count - last) as f64 * height;
    rsx! {
        div {
            class: "table",
            class: if measured { "measured" },
            role: "table",
            "aria-rowcount": "{count}",
            // Where no row takes the keyboard, the arrow keys scroll all of
            // them. Safari does not see to that by itself.
            tabindex: if onchoose.is_none() { "0" },
            onscroll: move |event| {
                let top = (event.scroll_top() / height).max(0.0) as usize;
                let room = f64::from(event.client_height());
                let now = (top, (room / height).ceil() as usize);
                // Moving within what is drawn changes nothing.
                if *view.peek() != now {
                    view.set(now);
                }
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
            for row in first..last {
                div {
                    key: "{row}",
                    class: "row",
                    class: if chosen == Some(row) { "selected" },
                    class: if onchoose.is_some() { "leads" },
                    role: "row",
                    "aria-rowindex": "{row + 1}",
                    tabindex: if onchoose.is_some() { "0" },
                    height: "{height}px",
                    onclick: move |_| {
                        if let Some(choose) = onchoose { choose.call(row); }
                    },
                    onkeydown: move |event| {
                        if event.key() == Key::Enter
                            && let Some(choose) = onchoose
                        {
                            choose.call(row);
                        }
                    },
                    {cells.call(row)}
                }
            }
            div { height: "{below}px" }
        }
    }
}
