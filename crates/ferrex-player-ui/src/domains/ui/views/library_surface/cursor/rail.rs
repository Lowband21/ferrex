//! A single focusable edge control. Only the nearby runs have labels or hit
//! regions, independent of the number of titles or runs in the index.
mod paint;
mod thumb;
use super::{
    IDLE, LibraryUiMessage, Message, Order, SortBy, UiMessage, View,
    sweep::DURATION,
};
use iced::{
    Event, Length, Point, Rectangle, Renderer, Size, Theme,
    advanced::{
        Clipboard, Layout, Shell, Widget, layout, mouse, renderer,
        widget::{Operation, Tree, operation, tree},
    },
    keyboard::{self, Key, key::Named},
    touch, window,
};
use std::{
    cell::Cell,
    time::{Duration, Instant},
};

const FADE: Duration = Duration::from_millis(160);
const LABEL_START: f32 = 0.87;
const HOVER_LEAVE: Duration = Duration::from_millis(280);
pub(super) struct Track<'a>(pub View<'a>);

#[derive(Default)]
struct Input {
    order: Option<Order>,
    hover: bool,
    frame: Option<Instant>,
    opened: Option<Instant>,
    hover_until: Option<Instant>,
    dismissed: Option<Instant>,
    drag: Option<Drag>,
    pressed: bool,
    finger: Option<touch::Finger>,
    focus: bool,
    keyboard: bool,
    wheel: f32,
    // The five displayed rows share a fixed amount of shaping state.
    measured: [Cell<Option<(usize, f32, f32)>>; 5],
}

impl operation::Focusable for Input {
    fn is_focused(&self) -> bool {
        self.focus
    }
    fn focus(&mut self) {
        self.focus = true;
        self.keyboard = true;
    }
    fn unfocus(&mut self) {
        self.focus = false;
        self.keyboard = false;
    }
}

/// Keep the pointer's exact progress even between two group stops. Only a
/// change of stop should cause the grid to seek or the sweep to restart.
#[derive(Clone, Copy)]
struct Drag {
    fraction: f32,
    stop: usize,
    grab: Option<Grab>,
}

#[derive(Clone, Copy)]
struct Grab {
    pointer: f32,
    thumb: f32,
}

struct Panel {
    wings: Option<[f32; 2]>,
    track: Rectangle,
    start: f32,
    travel: f32,
    body: Rectangle,
    first: usize,
    end: usize,
    active: usize,
    scale: f32,
    thumb: f32,
}

impl Panel {
    fn new(view: View<'_>, bounds: Rectangle, drag: Option<Drag>) -> Self {
        let [width, near, far] = match view.field {
            SortBy::Title => [108., 73., 54.],
            SortBy::WatchProgress
            | SortBy::ReleaseDate
            | SortBy::Resolution
            | SortBy::ContentRating => [130., 96., 80.],
            SortBy::DateAdded | SortBy::CreatedAt | SortBy::LastWatched => {
                [148., 119., 104.]
            }
            SortBy::Rating | SortBy::Popularity => [144., 110., 96.],
            SortBy::FileSize | SortBy::Runtime | SortBy::Bitrate => {
                [174., 138., 120.]
            }
        };
        let scale = view
            .scale
            .min(bounds.width / (width + 24.))
            .min(bounds.height / 84.)
            .max(0.1);
        let track = Rectangle {
            x: bounds.x + bounds.width - 24. * scale,
            width: 24. * scale,
            ..bounds
        };
        let fraction = drag.map_or_else(
            || view.stop as f32 / view.last().max(1) as f32,
            |d| d.fraction,
        );
        let desktop = !view.target.order.tenfoot;
        // Use one travel range for picking, ticks and drawing. Reserve room
        // for the open handle at both ends even while it's folded.
        let inset = if desktop { 25. } else { 14. } * scale;
        let start = track.y + inset;
        let travel = (track.height - 2. * inset).max(1.);
        let thumb = start + travel * fraction;
        let radius =
            |space: f32| (((space / scale - 40.) / 44.) as usize).min(2);
        let center = if desktop {
            // A thumb can travel all the way to either edge. Clamp only the
            // label. Shorten the stack on the side nearest that edge.
            let inset = (42. * scale).min(bounds.height / 2.);
            thumb.clamp(
                bounds.y + inset,
                (bounds.y + bounds.height - inset).max(bounds.y + inset),
            )
        } else {
            bounds.center_y()
        };
        let first = view.active.saturating_sub(radius(center - bounds.y));
        let end = (view.active + 1 + radius(bounds.y + bounds.height - center))
            .min(view.groups.len());
        let height = (80. + (end - first - 1) as f32 * 44.) * scale;
        let anchor = (40. + (view.active - first) as f32 * 44.) * scale;
        let right = if desktop {
            track.center_x() + 2. * scale
        } else {
            track.x
        };
        let body = Rectangle {
            x: right - width * scale,
            y: if desktop {
                center - anchor
            } else {
                bounds.y
                    + (thumb - bounds.y - anchor)
                        .clamp(0., (bounds.height - height).max(0.))
            },
            width: width * scale,
            height,
        };
        Self {
            wings: desktop.then_some([near, far]),
            track,
            start,
            travel,
            body,
            first,
            end,
            active: view.active,
            scale,
            thumb,
        }
    }

    fn grip(&self) -> f32 {
        self.track.center_x() + 2. * self.scale
    }

    fn over_grip(&self, at: Point) -> bool {
        self.wings.is_some()
            && at.x >= self.grip() - 22. * self.scale
            && at.x <= self.track.x + self.track.width
            && (at.y - self.thumb).abs() <= 27. * self.scale
    }

    fn row(&self, i: usize) -> Rectangle {
        let left = match (self.wings, i.abs_diff(self.active)) {
            (None, _) => self.body.x + 5. * self.scale,
            (Some(_), 0) => self.body.x,
            (Some(widths), d) => {
                self.grip() - (widths[d - 1] - 2.) * self.scale
            }
        };
        Rectangle {
            x: left,
            y: self.body.y
                + (5.
                    + (i - self.first) as f32 * 44.
                    + if i > self.active { 26. } else { 0. })
                    * self.scale,
            width: self.track.x - left
                + (if self.wings.is_some() { 4. } else { -5. }) * self.scale,
            height: if i == self.active { 70. } else { 44. } * self.scale,
        }
    }

    // Reveal the type at its natural width. During the first and last few
    // frames the grip and the shrinking edge limit where the ink can appear.
    fn revealed(&self, i: usize, alpha: f32) -> Rectangle {
        let mut row = self.row(i);
        if self.wings.is_some() {
            let inset = (self.grip() - row.x) * (1. - alpha) * 0.96;
            row.x += inset;
            row.width = (row.width - inset).max(0.);
        }
        row
    }

    fn hit(&self, at: Point) -> Option<usize> {
        (self.first..self.end).find(|&i| self.row(i).contains(at))
    }

    fn contains(&self, p: Point) -> bool {
        if self.wings.is_some() {
            self.hit(p).is_some()
        } else {
            self.body.contains(p)
        }
    }

    fn destination(&self, y: f32, last: usize) -> Drag {
        let fraction = ((y - self.start) / self.travel).clamp(0., 1.);
        Drag {
            fraction,
            stop: (fraction * last as f32).round() as usize,
            grab: None,
        }
    }

    fn drag(&self, y: f32, grab: Option<Grab>, last: usize) -> Drag {
        let Some(origin) = grab else {
            return self.destination(y, last);
        };
        // Keep the pointer's offset on the handle. A press near the very
        // top or bottom of the wider label can leave less pointer travel
        // than thumb travel. In that direction alone, scale the distance so
        // the final pixel in the window still reaches the end of the list.
        let delta = y - origin.pointer;
        let (room, distance) = if delta < 0. {
            (origin.pointer - self.track.y, origin.thumb - self.start)
        } else {
            (
                self.track.y + self.track.height - origin.pointer,
                self.start + self.travel - origin.thumb,
            )
        };
        let factor = (distance / (room - 1.).max(1.)).max(1.);
        Drag {
            grab,
            ..self.destination(origin.thumb + delta * factor, last)
        }
    }
}

impl Track<'_> {
    fn alpha(&self, input: &Input, now: Instant) -> f32 {
        if input.hover || input.pressed || input.keyboard || self.0.remote() {
            return 1.;
        }
        let close = self
            .0
            .selection
            .filter(|s| Some(s.last_motion) != input.dismissed)
            .map(|s| s.last_motion + IDLE)
            .max(input.hover_until);
        let Some(close) = close else { return 0. };
        let left = close.saturating_duration_since(now);
        if left.is_zero() {
            0.
        } else if self.0.reduced {
            1.
        } else {
            (left.as_secs_f32() / FADE.as_secs_f32()).min(1.)
        }
    }

    fn expansion(&self, input: &Input, now: Instant) -> f32 {
        let entry = input.opened.map_or(1., |opened| {
            let t = (now.saturating_duration_since(opened).as_secs_f32()
                / FADE.as_secs_f32())
            .min(1.);
            1. - (1. - t).powi(3)
        });
        let left = self.alpha(input, now);
        // Mirror the opening curve when the desktop grip closes, so the
        // lettering has time to fade before its surface contracts.
        let exit = if self.0.target.order.tenfoot {
            left
        } else {
            1. - (1. - left).powi(3)
        };
        exit * entry
    }

    fn send(&self, i: usize, shell: &mut Shell<'_, UiMessage>) {
        shell.publish(
            LibraryUiMessage::Cursor(Message::Choose(self.0.target, i)).into(),
        );
        shell.capture_event();
        shell.request_redraw();
    }

    fn redraw(&self, now: Instant, shell: &mut Shell<'_, UiMessage>) {
        if let Some(s) = self.0.selection {
            let end = s.entered + DURATION;
            let close = s.last_motion + IDLE;
            if self.0.reduced {
                if now < end {
                    shell.request_redraw_at(end);
                }
                if now < close {
                    shell.request_redraw_at(close);
                }
            } else if now < end || (now >= close - FADE && now < close) {
                shell.request_redraw();
            } else if now < close {
                shell.request_redraw_at(close - FADE);
            }
        }
    }
    fn handle(
        &self,
        input: &mut Input,
        event: &Event,
        bounds: Rectangle,
        cursor: mouse::Cursor,
        shell: &mut Shell<'_, UiMessage>,
        viewport: &Rectangle,
    ) {
        if let Event::Window(window::Event::RedrawRequested(now)) = event {
            // Use one frame time for the vector contour, text and shader.
            input.frame = Some(*now);
            if self.alpha(input, *now) > 0. && !self.0.reduced {
                // Start from the same event as the card sweep. A deep seek
                // can materialize a new row before the first frame arrives.
                let opened = *input.opened.get_or_insert_with(|| {
                    self.0
                        .selection
                        .filter(|s| {
                            now.saturating_duration_since(s.last_motion) < IDLE
                        })
                        .map_or(*now, |s| s.entered)
                });
                let duration = if self.0.paper.is_some() {
                    DURATION
                } else {
                    FADE
                };
                if now.saturating_duration_since(opened) < duration {
                    shell.request_redraw();
                }
            } else {
                input.opened = None;
            }
            if let Some(until) = input.hover_until {
                if *now >= until {
                    input.hover_until = None;
                } else if self.0.reduced {
                    shell.request_redraw_at(until);
                } else if *now < until - FADE {
                    shell.request_redraw_at(until - FADE);
                } else {
                    shell.request_redraw();
                }
            }
            self.redraw(*now, shell);
            return;
        }
        let panel = Panel::new(self.0, bounds, input.drag);
        let finger = match event {
            Event::Touch(
                touch::Event::FingerPressed { id, .. }
                | touch::Event::FingerMoved { id, .. }
                | touch::Event::FingerLifted { id, .. }
                | touch::Event::FingerLost { id, .. },
            ) => Some(*id),
            _ => None,
        };
        if input.pressed
            && finger != input.finger
            && matches!(event, Event::Mouse(_) | Event::Touch(_))
        {
            return;
        }
        let at = match event {
            Event::Touch(
                touch::Event::FingerPressed { position, .. }
                | touch::Event::FingerMoved { position, .. },
            ) => Some(*position),
            // A poster overlay can mask the widget cursor. A held mouse
            // still reports window coordinates across the entire grid.
            Event::Mouse(mouse::Event::CursorMoved { position })
                if input.drag.is_some() =>
            {
                Some(*position)
            }
            _ => cursor.position(),
        };
        let on_track = at.is_some_and(|p| {
            viewport.contains(p)
                && (panel.track.contains(p) || panel.over_grip(p))
        });
        // Invisible labels must stop taking clicks during retraction.
        let threshold = if panel.wings.is_some() {
            LABEL_START
        } else {
            0.
        };
        let alpha = self.expansion(input, Instant::now());
        let on_body = alpha > threshold
            && at.is_some_and(|p| {
                viewport.contains(p)
                    && if panel.wings.is_some() {
                        panel.hit(p).is_some_and(|i| {
                            panel.revealed(i, alpha).contains(p)
                        })
                    } else {
                        panel.contains(p)
                    }
            });
        let over = on_track || on_body;
        let last = self.0.last();
        match event {
            Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left))
            | Event::Touch(touch::Event::FingerPressed { .. }) => {
                if input.focus {
                    shell.request_redraw();
                }
                input.focus = over && !self.0.target.order.tenfoot;
                input.keyboard = false;
                let Some(at) =
                    at.filter(|_| over && !shell.is_event_captured())
                else {
                    return;
                };
                input.pressed = true;
                input.finger = finger;
                let grabbed = panel.over_grip(at)
                    || (panel.wings.is_some()
                        && on_body
                        && panel.hit(at) == Some(panel.active));
                if on_track || grabbed {
                    let grab = grabbed.then_some(Grab {
                        pointer: at.y,
                        thumb: panel.thumb,
                    });
                    let drag = panel.drag(at.y, grab, last);
                    input.drag = Some(drag);
                    self.send(drag.stop, shell);
                } else if let Some(ordinal) = panel.hit(at) {
                    self.send(ordinal, shell);
                } else {
                    shell.capture_event();
                }
            }
            Event::Mouse(mouse::Event::CursorMoved { .. })
            | Event::Touch(touch::Event::FingerMoved { .. }) => {
                if let Some(old) = input.drag
                    && let Some(point) = at
                {
                    let drag = panel.drag(point.y, old.grab, last);
                    input.drag = Some(drag);
                    if old.stop != drag.stop {
                        self.send(drag.stop, shell);
                    }
                    shell.request_redraw();
                    shell.capture_event();
                }
                if matches!(event, Event::Mouse(_))
                    && (input.hover != over || over)
                {
                    input.hover = over;
                    input.hover_until = if over {
                        None
                    } else {
                        // Crossing the contour between rows should not make
                        // the target disappear under a moving pointer.
                        input.wheel = 0.;
                        Some(Instant::now() + HOVER_LEAVE)
                    };
                    shell.request_redraw();
                }
            }
            Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left))
            | Event::Touch(
                touch::Event::FingerLifted { .. }
                | touch::Event::FingerLost { .. },
            ) => {
                if std::mem::take(&mut input.pressed) {
                    input.drag = None;
                    input.finger = None;
                    shell.capture_event();
                    shell.request_redraw();
                }
            }
            Event::Mouse(mouse::Event::CursorLeft)
            | Event::Window(window::Event::Unfocused) => {
                input.hover = false;
                input.hover_until = None;
                input.drag = None;
                input.pressed = false;
                input.finger = None;
                input.wheel = 0.;
                shell.request_redraw();
            }
            Event::Mouse(mouse::Event::WheelScrolled { delta })
                if (on_track || (on_body && input.hover))
                    && !shell.is_event_captured() =>
            {
                let direction = match delta {
                    mouse::ScrollDelta::Lines { y, .. } => *y,
                    mouse::ScrollDelta::Pixels { y, .. } => {
                        input.wheel += y;
                        if input.wheel.abs() < 32. {
                            shell.capture_event();
                            return;
                        }
                        std::mem::take(&mut input.wheel)
                    }
                };
                let next = if direction > 0. {
                    self.0.nudge(false)
                } else if direction < 0. {
                    self.0.nudge(true)
                } else {
                    return;
                };
                self.send(next, shell);
            }
            Event::Keyboard(keyboard::Event::KeyPressed {
                key: Key::Named(key),
                modifiers,
                ..
            }) if input.focus
                && !shell.is_event_captured()
                && !modifiers.control()
                && !modifiers.alt()
                && !modifiers.logo() =>
            {
                let next = match key {
                    Named::ArrowUp => self.0.nudge(false),
                    Named::ArrowDown => self.0.nudge(true),
                    Named::Home => 0,
                    Named::End => last,
                    Named::Escape => {
                        *input = Input {
                            order: input.order,
                            dismissed: self.0.selection.map(|s| s.last_motion),
                            ..Input::default()
                        };
                        shell.capture_event();
                        shell.request_redraw();
                        return;
                    }
                    _ => return,
                };
                input.keyboard = true;
                self.send(next, shell);
            }
            _ => {}
        }
    }
}

impl Widget<UiMessage, Theme, Renderer> for Track<'_> {
    fn size(&self) -> Size<Length> {
        Size::new(Length::Fill, Length::Fill)
    }

    fn layout(
        &mut self,
        _: &mut Tree,
        _: &Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        layout::atomic(limits, Length::Fill, Length::Fill)
    }

    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<Input>()
    }

    fn state(&self) -> tree::State {
        tree::State::new(Input {
            order: Some(self.0.target.order),
            ..Input::default()
        })
    }

    fn diff(&self, tree: &mut Tree) {
        if tree.state.downcast_ref::<Input>().order != Some(self.0.target.order)
        {
            tree.state = self.state();
        }
    }

    fn operate(
        &mut self,
        tree: &mut Tree,
        layout: Layout<'_>,
        _: &Renderer,
        op: &mut dyn Operation,
    ) {
        if !self.0.target.order.tenfoot {
            let panel = Panel::new(self.0, layout.bounds(), None);
            op.focusable(None, panel.track, tree.state.downcast_mut::<Input>());
        }
    }

    fn update(
        &mut self,
        tree: &mut Tree,
        event: &Event,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        _: &Renderer,
        _: &mut dyn Clipboard,
        shell: &mut Shell<'_, UiMessage>,
        viewport: &Rectangle,
    ) {
        let input = tree.state.downcast_mut::<Input>();
        self.handle(input, event, layout.bounds(), cursor, shell, viewport);
    }

    fn mouse_interaction(
        &self,
        tree: &Tree,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        _: &Rectangle,
        _: &Renderer,
    ) -> mouse::Interaction {
        let input = tree.state.downcast_ref::<Input>();
        let panel = Panel::new(self.0, layout.bounds(), input.drag);
        if input.drag.is_some() {
            mouse::Interaction::Grabbing
        } else if cursor.is_over(panel.track)
            || cursor.position().is_some_and(|p| {
                panel.over_grip(p)
                    || (input.hover
                        && panel.wings.is_some()
                        && panel.hit(p) == Some(panel.active))
            })
        {
            mouse::Interaction::Grab
        } else if input.hover
            && cursor.position().is_some_and(|p| panel.contains(p))
        {
            mouse::Interaction::Pointer
        } else {
            mouse::Interaction::None
        }
    }

    fn draw(
        &self,
        tree: &Tree,
        renderer: &mut Renderer,
        _: &Theme,
        _: &renderer::Style,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
    ) {
        let input = tree.state.downcast_ref::<Input>();
        let view = self.0;
        let panel = Panel::new(view, layout.bounds(), input.drag);
        let Some(clip) = viewport.intersection(&layout.bounds()) else {
            return;
        };
        self.paint(renderer, input, &panel, cursor, clip);
    }
}

#[cfg(test)]
mod tests;
