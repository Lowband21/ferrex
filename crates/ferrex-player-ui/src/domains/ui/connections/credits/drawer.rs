//! A drawer always lays out its contents at their natural size. Only the
//! space reserved in the page and the window through which we draw change.
//! The clock is local to the widget, so a response or a reversed gesture
//! can retarget the moving edge without another timer or a second animation.
use super::{Action, Phase, Row, UiMessage, Uuid};
use iced::advanced::Renderer as _;
use iced::advanced::{
    Clipboard, Layout, Shell, Widget,
    layout::{Limits, Node},
    mouse, overlay, renderer,
    widget::{Operation, Tree, tree},
};
use iced::{
    Element, Event, Length, Point, Rectangle, Size, Vector, time::Instant,
};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum Motion {
    #[default]
    Still,
    Open,
    Close,
}

#[derive(Default)]
struct Slide {
    height: f32,
    from: f32,
    target: f32,
    start: Option<Instant>,
    measured: Option<(Uuid, f32, bool)>,
}

impl Slide {
    fn aim(&mut self, motion: Motion, natural: f32, loading: bool) {
        let target = match motion {
            Motion::Still => {
                self.height = natural;
                natural
            }
            Motion::Close => 0.,
            // Keep the previous footprint while changing people in a row.
            Motion::Open if loading => self.height.max(natural),
            Motion::Open => natural,
        };
        if target != self.target {
            self.from = self.height;
            self.target = target;
            self.start = None;
        }
    }

    fn advance(&mut self, now: Instant) -> bool {
        if self.height == self.target {
            return false;
        }
        let elapsed =
            now.saturating_duration_since(*self.start.get_or_insert(now));
        let t = elapsed.as_secs_f32();
        let fraction = if self.target == 0. {
            let t = (t / 0.17).min(1.);
            t * t * (3. - 2. * t)
        } else {
            let duration = if self.from == 0. { 0.232 } else { 0.172 };
            1. - (1. - (t / duration).min(1.)).powi(3)
        };
        self.height = if fraction >= 1. {
            self.target
        } else {
            self.from + (self.target - self.from) * fraction
        };
        true
    }
}

struct Drawer<'a> {
    body: Element<'a, UiMessage>,
    ticket: Uuid,
    motion: Motion,
    loading: bool,
    scale: f32,
}

pub(crate) fn reveal<'a>(
    row: &Row,
    body: Element<'a, UiMessage>,
    scale: f32,
) -> Element<'a, UiMessage> {
    Element::new(Drawer {
        body,
        ticket: row.ticket,
        motion: row.drawer,
        loading: row.phase == Phase::Loading,
        scale,
    })
}

impl Widget<UiMessage, iced::Theme, iced::Renderer> for Drawer<'_> {
    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<Slide>()
    }
    fn state(&self) -> tree::State {
        tree::State::new(Slide::default())
    }
    fn children(&self) -> Vec<Tree> {
        vec![Tree::new(&self.body)]
    }
    fn diff(&self, tree: &mut Tree) {
        tree.children[0].diff(&self.body);
    }
    fn size(&self) -> Size<Length> {
        self.body.as_widget().size()
    }
    fn layout(
        &mut self,
        tree: &mut Tree,
        renderer: &iced::Renderer,
        limits: &Limits,
    ) -> Node {
        let child = self.body.as_widget_mut().layout(
            &mut tree.children[0],
            renderer,
            limits,
        );
        let size = child.size();
        let slide = tree.state.downcast_mut::<Slide>();
        // Scrolling uses whole logical pixels. Reserve a whole number even
        // at rest so removing this drawer can leave the next portrait still.
        // Round up to fit the entire lower edge at fractional UI scales.
        let natural = size.height.ceil();
        slide.aim(self.motion, natural, self.loading);
        let height = slide.height.round();
        let hidden = 1. - (height / natural.max(1.)).min(1.);
        let lift = (12. * self.scale * hidden).round();
        Node::with_children(
            Size::new(size.width, height),
            vec![child.move_to(Point::new(0., -lift))],
        )
    }
    fn operate(
        &mut self,
        tree: &mut Tree,
        layout: Layout<'_>,
        renderer: &iced::Renderer,
        operation: &mut dyn Operation,
    ) {
        if self.motion != Motion::Close {
            self.body.as_widget_mut().operate(
                &mut tree.children[0],
                layout.children().next().unwrap(),
                renderer,
                operation,
            );
        }
    }
    fn update(
        &mut self,
        tree: &mut Tree,
        event: &Event,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        renderer: &iced::Renderer,
        clipboard: &mut dyn Clipboard,
        shell: &mut Shell<'_, UiMessage>,
        viewport: &Rectangle,
    ) {
        let bounds = layout.bounds();
        let slide = tree.state.downcast_mut::<Slide>();
        let settled = slide.height == slide.target
            && (!self.loading || self.motion == Motion::Close);
        let measured = (self.ticket, bounds.height, settled);
        // During travel the widget owns the clock. Report the end points
        // and the exact height at a click, without rebuilding the entire
        // Details view from a domain message on every frame.
        if slide.measured != Some(measured)
            && (slide.height == slide.target
                || matches!(event, Event::Mouse(_) | Event::Touch(_)))
        {
            slide.measured = Some(measured);
            shell.publish(
                super::Message::Credit(super::Event {
                    ticket: self.ticket,
                    action: Action::BandHeight(bounds.height, settled),
                })
                .into(),
            );
        }
        if let Event::Window(iced::window::Event::RedrawRequested(now)) = event
            && slide.advance(*now)
        {
            shell.invalidate_layout();
            shell.request_redraw();
        }
        if self.motion == Motion::Close {
            return;
        }
        let window = viewport
            .intersection(&bounds)
            .unwrap_or(Rectangle::with_size(Size::ZERO));
        let cursor = if cursor.is_over(window) {
            cursor
        } else {
            mouse::Cursor::Unavailable
        };
        self.body.as_widget_mut().update(
            &mut tree.children[0],
            event,
            layout.children().next().unwrap(),
            cursor,
            renderer,
            clipboard,
            shell,
            &window,
        );
    }
    fn draw(
        &self,
        tree: &Tree,
        renderer: &mut iced::Renderer,
        theme: &iced::Theme,
        style: &renderer::Style,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
    ) {
        let bounds = layout.bounds();
        let Some(clip) = viewport.intersection(&bounds) else {
            return;
        };
        let child = layout.children().next().unwrap();
        let draw = |renderer: &mut iced::Renderer| {
            self.body.as_widget().draw(
                &tree.children[0],
                renderer,
                theme,
                style,
                child,
                cursor,
                &clip,
            );
        };
        if bounds.height == child.bounds().height.ceil() {
            draw(renderer);
            return;
        }
        renderer.with_layer(clip, |renderer| {
            draw(renderer);
            // Keep both rules visible, even as the bottom one moves.
            let height = self.scale.max(1.);
            for (y, top) in
                [(bounds.y, true), (bounds.y + bounds.height - height, false)]
            {
                renderer.fill_quad(
                    renderer::Quad {
                        bounds: Rectangle {
                            y,
                            height,
                            ..bounds
                        },
                        ..Default::default()
                    },
                    super::glass::edge(top),
                );
            }
        });
    }
    fn overlay<'b>(
        &'b mut self,
        tree: &'b mut Tree,
        layout: Layout<'b>,
        renderer: &iced::Renderer,
        viewport: &Rectangle,
        translation: Vector,
    ) -> Option<overlay::Element<'b, UiMessage, iced::Theme, iced::Renderer>>
    {
        // Keep long title hints on the settled strip. A clipped or retiring
        // poster cannot leave its tooltip floating on the page.
        if self.motion != Motion::Still {
            return None;
        }
        self.body.as_widget_mut().overlay(
            &mut tree.children[0],
            layout.children().next().unwrap(),
            renderer,
            viewport,
            translation,
        )
    }

    fn mouse_interaction(
        &self,
        tree: &Tree,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
        renderer: &iced::Renderer,
    ) -> mouse::Interaction {
        if self.motion == Motion::Close || !cursor.is_over(layout.bounds()) {
            return mouse::Interaction::default();
        }
        self.body.as_widget().mouse_interaction(
            &tree.children[0],
            layout.children().next().unwrap(),
            cursor,
            viewport,
            renderer,
        )
    }
}
