//! Somebody with nothing but a keyboard in front of a page. They go to
//! everything that takes it, look where they are, and try what it does.

use super::{Page, frame, pressed, run};
use ferrex_player_kit::focus;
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
};
use iced_test::{
    Selector,
    core::{SmolStr, clipboard},
    runtime::user_interface::State,
    selector::Candidate,
};
use std::collections::HashSet;

/// The button beside a secret. Tab goes past it, because Ctrl+H does the same
/// while the secret is being typed.
const EYE: &str = "Show or hide";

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

/// Somebody who walks through a page.
pub struct Walk<'a, 'b, Message> {
    page: &'a mut Page<'b, Message>,
    renderer: &'a mut iced::Renderer,
    size: Size,
    /// The time in all pictures, so that they differ by nothing that moves.
    now: Instant,
    /// What the key says that shows or hides a secret, wherever it did.
    pub revealed: Vec<Message>,
    /// Whether the page left it to the app to move the keyboard.
    pub asked: bool,
    /// What they could not do or see.
    pub wrong: Vec<String>,
}

impl<'a, 'b, Message> Walk<'a, 'b, Message> {
    pub fn new(
        page: &'a mut Page<'b, Message>,
        renderer: &'a mut iced::Renderer,
        size: Size,
    ) -> Self {
        Self {
            page,
            renderer,
            size,
            now: Instant::now(),
            revealed: Vec::new(),
            asked: false,
            wrong: Vec::new(),
        }
    }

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

    /// Whether the page says exactly this somewhere.
    pub fn says(&mut self, words: &str) -> bool {
        let said = self.all(|one| match one {
            Candidate::Text { content, .. } => (content == words).then_some(()),
            _ => None,
        });
        !said.is_empty()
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

    /// Presses a key where the keyboard is. Returns whether anything took it,
    /// and what that says.
    pub fn press(
        &mut self,
        key: Key,
        modifiers: Modifiers,
    ) -> (bool, Vec<Message>) {
        let text = match &key {
            Key::Character(letter) => Some(letter.clone()),
            _ => None,
        };
        self.send(pressed(key, modifiers, text))
    }

    fn tab(&mut self, back: bool) {
        let shift = if back {
            Modifiers::SHIFT
        } else {
            Modifiers::empty()
        };
        let (taken, _) = self.press(Key::Named(Named::Tab), shift);
        // A question moves the keyboard itself, and elsewhere the app does.
        self.asked |= !taken;
        match (taken, back) {
            (true, _) => {}
            (_, true) => {
                run(self.page, self.renderer, focus::previous::<()>());
            }
            _ => run(self.page, self.renderer, focus::next::<()>()),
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

    /// Whether the control with the keyboard is to be seen, if there is one.
    pub fn sees(&mut self) -> Option<bool> {
        let held = self.stops().into_iter().find(|stop| stop.held)?;
        Some(self.is_in_sight(&held))
    }

    fn picture(&mut self) -> Vec<u8> {
        let cursor = mouse::Cursor::Unavailable;
        let (now, size) = (self.now, self.size);
        frame(self.page, self.renderer, cursor, now, size, 0.5)
    }

    /// Whether anybody can tell that the keyboard is at a stop.
    fn shows(&mut self, at: usize, place: Rectangle) -> bool {
        // A hint that opens beside it could pass for its ring. The wheel keeps
        // hints shut.
        let delta = mouse::ScrollDelta::Lines { x: 0.0, y: 0.0 };
        self.send(Event::Mouse(mouse::Event::WheelScrolled { delta }));
        let with = self.picture();
        run(self.page, self.renderer, Give { to: None, at: 0 });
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

    /// Presses the key that shows or hides a secret.
    fn reveal(&mut self) {
        let key = Key::Character("h".into());
        // This is the text that a window sends with it.
        let text = Some(SmolStr::new("\u{8}"));
        let (_, said) = self.send(pressed(key, Modifiers::CTRL, text));
        self.revealed.extend(said);
    }

    fn give(&mut self, to: usize) {
        let give = Give {
            to: Some(to),
            at: 0,
        };
        run(self.page, self.renderer, give);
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
    pub fn through(&mut self, drawn: &mut HashSet<String>) -> Option<()> {
        // A question takes the keyboard when it is drawn.
        self.picture();
        let all = self.stops();
        let count = all.len();
        let start = all.iter().position(|stop| stop.held);
        let start = start.map_or(0, |at| at + 1);
        let way: Vec<_> = (0..count).map(|at| (start + at) % count).collect();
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
            self.reveal();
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
        let revealed = self.revealed.len();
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

/// The places of all controls that the keyboard can use.
#[derive(Default)]
pub struct Keyboard(pub Vec<Rectangle>);

impl Keyboard {
    /// Looks for places where a pointer can press something and the keyboard
    /// cannot. Returns them, and how many there are to press at all. Nothing
    /// of the page may be scrolled yet, so this comes before a walk.
    pub fn misses<Message>(
        page: &mut Page<'_, Message>,
        renderer: &mut iced::Renderer,
        size: Size,
        around: f32,
    ) -> (Vec<Point>, usize) {
        let mut keyboard = Self::default();
        page.operate(renderer, &mut keyboard);
        let mut missed = Vec::new();
        let mut pressed = 0;
        for y in (6..size.height as u16).step_by(12) {
            for x in (6..size.width as u16).step_by(24) {
                let place = Point::new(x.into(), y.into());
                let (state, _) = page.update(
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
                if !keyboard.reaches(place, around) {
                    missed.push(place);
                }
            }
        }
        if !missed.is_empty() {
            keyboard.follow(&mut Walk::new(page, renderer, size));
            missed.retain(|place| !keyboard.reaches(*place, around));
        }
        (missed, pressed)
    }

    fn reaches(&self, place: Point, around: f32) -> bool {
        self.0.iter().any(|one| one.expand(around).contains(place))
    }

    /// Takes in what is one stop of Tab together with others, and what the
    /// arrow keys lead to from there.
    fn follow<Message>(&mut self, walk: &mut Walk<'_, '_, Message>) {
        for at in 0..walk.stops().len() {
            for way in [Named::ArrowRight, Named::ArrowDown] {
                walk.give(at);
                loop {
                    walk.press(Key::Named(way), Modifiers::empty());
                    let held = walk.stops().into_iter().find(|one| one.held);
                    match held {
                        Some(one) if !self.0.contains(&one.bounds) => {
                            self.0.push(one.bounds);
                        }
                        _ => break,
                    }
                }
            }
        }
    }
}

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
