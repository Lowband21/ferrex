//! Seams between panes, which can be moved.
//!
//! They follow the rules of the desktop's: a pane that is pushed well below
//! its smallest size folds, and keeps its size for later.

use crate::{bench::Bench, web};
use dioxus::{prelude::*, web::WebEventExt};
use ferrex_console::desk::Message;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// What somebody made of a pane.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
struct Pane {
    /// Its size while it is open.
    size: f64,
    #[serde(default)]
    folded: bool,
}

/// The panes that somebody moved, by the names of their seams.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Panes(BTreeMap<String, Pane>);

/// The line between two panes, and how large the one it belongs to may be.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Seam {
    key: &'static str,
    /// In pixels, or in percent of everything around both panes.
    start: f64,
    min: f64,
    max: f64,
    unit: Unit,
    /// What is left of the pane once it is folded, if it can be.
    rest: Option<f64>,
    /// Whether nobody needs what lies in the pane once it was pushed shut.
    closes: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Unit {
    Pixels,
    Percent,
}

/// The sections. Their signs are left when they are folded.
pub const RAIL: Seam = pixels("rail", 196.0, 150.0, 300.0).folds_to(56.0);
pub const STRIP: Seam = pixels("strip", 260.0, 120.0, 620.0);

/// A seam whose pane has a size of its own, in pixels.
pub const fn pixels(key: &'static str, start: f64, min: f64, max: f64) -> Seam {
    Seam {
        key,
        start,
        min,
        max,
        unit: Unit::Pixels,
        rest: None,
        closes: false,
    }
}

/// The seam of a list on the left.
pub const fn list(key: &'static str) -> Seam {
    pixels(key, 262.0, 200.0, 480.0).folds_to(0.0)
}

/// The seam of the details on the right, which close when they are pushed
/// shut.
pub const fn details(key: &'static str) -> Seam {
    Seam {
        closes: true,
        ..companion(key)
    }
}

/// The same where something is always chosen. They stay folded until somebody
/// pulls them out again.
pub const fn companion(key: &'static str) -> Seam {
    pixels(key, 334.0, 260.0, 620.0).folds_to(0.0)
}

/// A seam that divides what there is, in percent.
pub const fn share(key: &'static str, start: f64) -> Seam {
    Seam {
        unit: Unit::Percent,
        ..pixels(key, start, 22.0, 78.0)
    }
}

impl Seam {
    const fn folds_to(self, rest: f64) -> Self {
        Self {
            rest: Some(rest),
            ..self
        }
    }

    /// How much of the pane is to be seen.
    fn shown(self, pane: Pane) -> f64 {
        match self.rest {
            Some(rest) if pane.folded => rest,
            _ => pane.size,
        }
    }

    /// The pane after its edge was moved. `before` is the pane as it was when
    /// the move began: one that folds remembers that size, not the last one
    /// on the way.
    fn moved(self, before: Pane, to: f64) -> Pane {
        if self.rest.is_some_and(|rest| to < (rest + self.min) / 2.0) {
            return Pane {
                folded: true,
                ..before
            };
        }
        Pane {
            size: to.clamp(self.min, self.max),
            folded: false,
        }
    }

    /// The pane after an arrow key moved its edge a little.
    fn stepped(self, pane: Pane, by: f64) -> Pane {
        if pane.folded {
            // The first step out brings the old size back.
            return Pane {
                folded: by < 0.0,
                ..pane
            };
        }
        if by < 0.0 && pane.size <= self.min {
            return Pane {
                folded: self.rest.is_some(),
                ..pane
            };
        }
        self.moved(pane, (pane.size + by).max(self.min))
    }

    /// The pane after a key, while the line has the keyboard. `less` and
    /// `more` are the arrows that make it smaller and larger.
    fn pressed(
        self,
        pane: Pane,
        key: Key,
        far: bool,
        [less, more]: [Key; 2],
    ) -> Option<Pane> {
        let step = match self.unit {
            Unit::Pixels => 16.0,
            Unit::Percent => 2.0,
        };
        let step = if far { 4.0 * step } else { step };
        if key == less {
            return Some(self.stepped(pane, -step));
        }
        if key == more {
            return Some(self.stepped(pane, step));
        }
        match key {
            Key::Home => Some(self.moved(pane, self.min)),
            Key::End => Some(self.moved(pane, self.max)),
            Key::Enter if self.rest.is_some() => Some(Pane {
                folded: !pane.folded,
                ..pane
            }),
            Key::Character(space) if space == " " => {
                self.pressed(pane, Key::Enter, far, [less, more])
            }
            _ => None,
        }
    }

    /// How large the pane beside a line is drawn, which may be less than
    /// somebody wanted, and how much of its unit one pixel is.
    fn measure(
        self,
        line: &web_sys::Element,
        after: bool,
        down: bool,
    ) -> Option<(f64, f64)> {
        let length = |one: web_sys::Element| {
            let area = one.get_bounding_client_rect();
            if down { area.height() } else { area.width() }
        };
        let pane = if after {
            line.next_element_sibling()
        } else {
            line.previous_element_sibling()
        };
        let pixel = match self.unit {
            Unit::Pixels => 1.0,
            Unit::Percent => 100.0 / length(line.parent_element()?).max(1.0),
        };
        Some((length(pane?) * pixel, pixel))
    }
}

impl Panes {
    /// The panes as this browser remembers them.
    pub fn recall() -> Self {
        let stored = web::recall("panes");
        let read = stored.and_then(|text| serde_json::from_str(&text).ok());
        read.unwrap_or_default()
    }

    fn keep(&self) {
        if let Ok(text) = serde_json::to_string(self) {
            web::remember("panes", &text);
        }
    }

    /// The pane that a seam belongs to.
    fn get(&self, seam: Seam) -> Pane {
        let pane = self.0.get(seam.key).copied().unwrap_or(Pane {
            size: seam.start,
            folded: false,
        });
        // Another version may have allowed something else.
        Pane {
            size: pane.size.clamp(seam.min, seam.max),
            folded: pane.folded && seam.rest.is_some(),
        }
    }

    fn set(&mut self, seam: Seam, pane: Pane) {
        self.0.insert(seam.key.to_owned(), pane);
    }

    /// The size of its pane for a style, such as `262px`.
    pub fn length(&self, seam: Seam) -> String {
        let unit = match seam.unit {
            Unit::Pixels => "px",
            Unit::Percent => "%",
        };
        format!("{:.1}{unit}", seam.shown(self.get(seam)))
    }

    /// Whether its pane is folded.
    pub fn is_folded(&self, seam: Seam) -> bool {
        self.get(seam).folded
    }
}

/// A move is over. What was pushed shut closes, and its pane keeps its size
/// for what comes next.
fn settle(bench: Bench, seam: Seam) {
    let mut panes = bench.panes;
    let pane = panes.peek().get(seam);
    let shut = seam.closes && pane.folded;
    if shut {
        let open = Pane {
            folded: false,
            ..pane
        };
        panes.write().set(seam, open);
    }
    panes.peek().keep();
    if shut {
        bench.act(Message::Shut);
    }
}

/// Where the seam was taken hold of.
#[derive(Debug, Clone, Copy)]
struct Grip {
    pointer: f64,
    before: Pane,
    /// How large the pane was drawn.
    size: f64,
    /// How much of the unit one pixel is.
    pixel: f64,
}

/// The line itself. `after` says that the pane it belongs to comes after it,
/// and `down` that the panes lie above each other.
#[component]
pub fn Line(
    seam: Seam,
    #[props(default)] after: bool,
    #[props(default)] down: bool,
) -> Element {
    let bench = use_context::<Bench>();
    let mut panes = bench.panes;
    let mut grip = use_signal(|| None::<Grip>);
    let toward = if after { -1.0 } else { 1.0 };
    let place = move |event: &PointerEvent| {
        let at = event.client_coordinates();
        if down { at.y } else { at.x }
    };
    let take = move |event: PointerEvent| {
        let native = event.as_web_event();
        let Some(line) = web::element(&native, ".seam") else {
            return;
        };
        let _ = line.set_pointer_capture(native.pointer_id());
        let before = panes.peek().get(seam);
        let drawn = seam.measure(&line, after, down);
        let (size, pixel) = drawn.unwrap_or((seam.shown(before), 1.0));
        grip.set(Some(Grip {
            pointer: place(&event),
            before,
            size,
            pixel,
        }));
    };
    let mut drag = move |event: PointerEvent| {
        let Some(from) = *grip.peek() else { return };
        let by = (place(&event) - from.pointer) * from.pixel * toward;
        let pane = seam.moved(from.before, from.size + by);
        panes.write().set(seam, pane);
    };
    let mut release = move || {
        if grip.write().take().is_some() {
            settle(bench, seam);
        }
    };
    let press = move |event: KeyboardEvent| {
        // The arrows move the line. For a pane after it, that is the other
        // way around.
        let mut arrows = if down {
            [Key::ArrowUp, Key::ArrowDown]
        } else {
            [Key::ArrowLeft, Key::ArrowRight]
        };
        if after {
            arrows.reverse();
        }
        let far = event.modifiers().shift();
        let pane = panes.peek().get(seam);
        if let Some(pane) = seam.pressed(pane, event.key(), far, arrows) {
            event.prevent_default();
            panes.write().set(seam, pane);
            settle(bench, seam);
        }
    };
    let shown = seam.shown(panes.read().get(seam)).round();
    let least = seam.rest.unwrap_or(seam.min);
    rsx! {
        div {
            class: if down { "seam down" } else { "seam" },
            class: if grip.read().is_some() { "live" },
            role: "separator",
            tabindex: "0",
            title: "Drag to resize. Double-click to reset",
            "aria-label": "Size of the pane",
            "aria-orientation": if down { "horizontal" } else { "vertical" },
            "aria-valuenow": "{shown}",
            "aria-valuemin": "{least}",
            "aria-valuemax": "{seam.max}",
            onpointerdown: take,
            // Otherwise a move selects the text beside the line, and Safari
            // takes the next one for dragging that text somewhere else.
            onmousedown: move |event| event.prevent_default(),
            onpointermove: drag,
            onpointerup: move |event| {
                // Not every browser tells of the last stretch before.
                drag(event);
                release();
            },
            onpointercancel: move |_| release(),
            ondoubleclick: move |_| {
                panes.write().0.remove(seam.key);
                panes.peek().keep();
            },
            onkeydown: press,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const LIST: Seam = list("a.list");

    fn open(size: f64) -> Pane {
        Pane {
            size,
            folded: false,
        }
    }

    #[test]
    fn a_pane_never_gets_lost() {
        let mut panes = Panes::default();
        assert_eq!(panes.length(LIST), "262.0px");
        panes.set(LIST, LIST.moved(open(262.0), 150.0));
        assert_eq!(panes.length(LIST), "200.0px");
        // Another version may have allowed more.
        let text =
            r#"{"a.list":{"size":9e3},"strip":{"size":1,"folded":true}}"#;
        let older: Panes = serde_json::from_str(text).unwrap();
        assert_eq!(older.length(LIST), "480.0px");
        assert_eq!(older.length(STRIP), "120.0px");
        assert_eq!(panes.length(share("b", 45.0)), "45.0%");
    }

    #[test]
    fn a_pane_folds_and_comes_back_as_large_as_it_was() {
        let folded = LIST.moved(open(300.0), 90.0);
        assert_eq!((LIST.shown(folded), folded.size), (0.0, 300.0));
        let rail = RAIL.moved(open(196.0), -40.0);
        assert_eq!(RAIL.shown(rail), 56.0);
        // What divides everything there is does not fold.
        assert_eq!(share("b", 45.0).moved(open(45.0), 1.0), open(22.0));

        let arrows = [Key::ArrowLeft, Key::ArrowRight];
        let press = |pane, key| LIST.pressed(pane, key, false, arrows.clone());
        assert_eq!(press(folded, Key::ArrowRight), Some(open(300.0)));
        assert_eq!(press(folded, Key::ArrowLeft), Some(folded));
        assert_eq!(press(folded, Key::Enter), Some(open(300.0)));
        assert_eq!(press(open(300.0), Key::Enter), Some(folded));
        // It stops at its smallest size first.
        let smallest = press(open(205.0), Key::ArrowLeft).unwrap();
        assert_eq!(smallest, open(200.0));
        let shut = press(smallest, Key::ArrowLeft).unwrap();
        assert!(shut.folded);
        assert_eq!(press(open(300.0), Key::End), Some(open(480.0)));
        assert_eq!(press(open(300.0), Key::Escape), None);
    }
}
