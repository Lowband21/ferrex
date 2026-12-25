//! A long list of which only the visible part is there.

use dioxus::prelude::*;

/// One column of a table.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Column {
    pub name: &'static str,
    /// Its width, as in a CSS grid.
    pub width: &'static str,
    pub right: bool,
    /// Whether it goes when there is little room.
    pub leaves: bool,
}

pub const fn column(name: &'static str, width: &'static str) -> Column {
    Column {
        name,
        width,
        right: false,
        leaves: false,
    }
}

impl Column {
    pub const fn right(self) -> Self {
        Self {
            right: true,
            ..self
        }
    }

    pub const fn leaves(self) -> Self {
        Self {
            leaves: true,
            ..self
        }
    }
}

/// How many rows are drawn above and below what can be seen.
const SPARE: usize = 12;

/// Rows of one height. `cells` draws the cells of a row.
#[component]
pub fn Table(
    columns: Vec<Column>,
    count: usize,
    height: f64,
    chosen: Option<usize>,
    cells: Callback<usize, Element>,
    onchoose: Option<EventHandler<usize>>,
) -> Element {
    // The first row that can be seen, and how many fit.
    let mut view = use_signal(|| (0_usize, 40_usize));
    let widths = columns.iter().map(|column| column.width);
    let widths = widths.collect::<Vec<_>>().join(" ");
    let (top, fit) = view();
    let first = top.saturating_sub(SPARE).min(count);
    let last = (top + fit + SPARE).min(count);
    let above = first as f64 * height;
    let below = (count - last) as f64 * height;
    rsx! {
        div {
            class: "table",
            role: "table",
            "aria-rowcount": "{count}",
            onscroll: move |event| {
                let top = (event.scroll_top() / height).max(0.0) as usize;
                let room = f64::from(event.client_height());
                let now = (top, (room / height).ceil() as usize);
                // Moving within what is drawn changes nothing.
                if *view.peek() != now {
                    view.set(now);
                }
            },
            div { class: "row head", role: "row",
                grid_template_columns: "{widths}",
                for column in columns.iter() {
                    span {
                        role: "columnheader",
                        class: if column.right { "right" },
                        class: if column.leaves { "leaves" },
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
                    grid_template_columns: "{widths}",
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
