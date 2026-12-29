//! Observe the actual Home tree, including ancestor scrollables. Measurements
//! are administrative; no configured ordinal is treated as viewport demand.
use crate::{
    domains::ui::{
        home_rows::{
            ChannelSlot,
            runtime::{channels, layout as home_layout},
        },
        messages::UiMessage,
        views::virtual_carousel::VirtualCarouselState,
    },
    state::State,
};
use iced::{
    Element, Event, Length, Rectangle, Renderer, Size, Theme, Vector,
    advanced::{
        Clipboard, Layout, Shell, Widget, layout, overlay, renderer,
        widget::{Id, Operation, Tree, operation, tree},
    },
    mouse,
};
use std::collections::{HashMap, HashSet};

/// Wrap the whole Home content, outside its vertical/horizontal scrollables.
/// Each supplied ID must be the actual slot container's ChannelSlot::widget_id.
pub fn observe<'a>(
    state: &State,
    slots: Vec<(ChannelSlot, Id)>,
    inner: Element<'a, UiMessage>,
) -> Element<'a, UiMessage> {
    observer(state, slots, Vec::new(), None, inner)
}
pub(in crate::domains::ui::home_rows) fn observe_desktop<'a>(
    state: &State,
    slots: Vec<(ChannelSlot, Id)>,
    media: Vec<(home_layout::OccurrenceKey, Id)>,
    rails: Vec<&'a VirtualCarouselState>,
    inner: Element<'a, UiMessage>,
) -> Element<'a, UiMessage> {
    observer(state, slots, media, Some(rails), inner)
}
fn observer<'a>(
    state: &State,
    slots: Vec<(ChannelSlot, Id)>,
    media: Vec<(home_layout::OccurrenceKey, Id)>,
    desktop_rails: Option<Vec<&'a VirtualCarouselState>>,
    inner: Element<'a, UiMessage>,
) -> Element<'a, UiMessage> {
    let context = channels::visibility_context(state);
    let media_context = desktop_rails
        .is_some()
        .then(|| home_layout::desktop_visibility_context(state))
        .flatten();
    let rails = desktop_rails.unwrap_or_default();
    if context.is_none() && media_context.is_none() && rails.is_empty() {
        return inner;
    }
    let slots = slots
        .into_iter()
        .filter(|(slot, id)| {
            channels::slot_current(state, slot) && *id == slot.widget_id()
        })
        .collect();
    let media = media
        .into_iter()
        .filter(|(key, id)| {
            home_layout::occurrence(state, key).is_some()
                && *id == home_layout::desktop_slot_id(key)
        })
        .collect();
    Element::new(Observer {
        inner,
        rails,
        slots,
        context,
        media,
        media_context,
    })
}
struct Observer<'a> {
    inner: Element<'a, UiMessage>,
    rails: Vec<&'a VirtualCarouselState>,
    slots: Vec<(ChannelSlot, Id)>,
    context: Option<channels::VisibilityContext>,
    media: Vec<(home_layout::OccurrenceKey, Id)>,
    media_context: Option<home_layout::DesktopVisibilityContext>,
}
struct RailPosition {
    id: Id,
    stride: f32,
    end: f32,
    x: f32,
}
#[derive(Default)]
struct Observed {
    rails: Vec<RailPosition>,
    published: Option<(channels::VisibilityKey, channels::VisibilityGeometry)>,
    media_published: Option<(
        home_layout::DesktopVisibilityKey,
        Vec<home_layout::OccurrenceKey>,
    )>,
}
fn shift(bounds: Rectangle, offset: Vector) -> Rectangle {
    Rectangle {
        x: bounds.x + offset.x,
        y: bounds.y + offset.y,
        ..bounds
    }
}
struct Probe {
    index: HashMap<Id, usize>,
    found: Vec<Option<bool>>,
    fully: Vec<bool>,
    offset: Vector,
    clip: Option<Rectangle>,
    capacity: Size,
    pending_scroll: Option<(Vector, Option<Rectangle>, Size)>,
    rows: HashSet<Id>,
    outer: Option<Id>,
    viewports: HashMap<Id, (f32, f32)>,
    outer_viewport: Option<(f32, f32)>,
}
impl Operation for Probe {
    fn traverse(&mut self, f: &mut dyn FnMut(&mut dyn Operation)) {
        if let Some((offset, clip, capacity)) = self.pending_scroll.take() {
            let previous = (self.offset, self.clip, self.capacity);
            self.offset = offset;
            self.clip = clip;
            self.capacity = capacity;
            f(self);
            self.offset = previous.0;
            self.clip = previous.1;
            self.capacity = previous.2;
        } else {
            f(self);
        }
    }
    fn container(&mut self, id: Option<&Id>, bounds: Rectangle) {
        self.bounds(id, bounds);
    }
    fn focusable(
        &mut self,
        id: Option<&Id>,
        bounds: Rectangle,
        _: &mut dyn operation::Focusable,
    ) {
        self.bounds(id, bounds);
    }
    fn scrollable(
        &mut self,
        id: Option<&Id>,
        bounds: Rectangle,
        _: Rectangle,
        translation: Vector,
        _: &mut dyn operation::Scrollable,
    ) {
        let drawn = shift(bounds, self.offset);
        let clip = self.clip.and_then(|parent| parent.intersection(&drawn));
        self.pending_scroll = Some((
            self.offset - translation,
            clip,
            Size::new(
                self.capacity.width.min(bounds.width),
                self.capacity.height.min(bounds.height),
            ),
        ));
        if let Some(id) = id.filter(|id| self.rows.contains(*id)) {
            if clip.is_some_and(|r| r.width > 0.0 && r.height > 0.0) {
                self.viewports
                    .insert(id.clone(), (translation.x, translation.y));
            }
        }
        if id.is_some()
            && id == self.outer.as_ref()
            && clip.is_some_and(|r| r.width > 0.0 && r.height > 0.0)
        {
            self.outer_viewport = Some((translation.y, bounds.height));
        }
    }
}
impl Probe {
    fn bounds(&mut self, id: Option<&Id>, bounds: Rectangle) {
        let Some(index) = id.and_then(|id| self.index.get(id)).copied() else {
            return;
        };
        let drawn = shift(bounds, self.offset);
        let visible = self
            .clip
            .and_then(|clip| clip.intersection(&drawn))
            .is_some_and(|r| r.width > 0.0 && r.height > 0.0);
        self.found[index] = Some(self.found[index].unwrap_or(false) || visible);
        self.fully[index] |= self.clip.is_some_and(|clip| {
            clip.intersection(&drawn).is_some_and(|area| {
                area.width > 0.0
                    && area.height > 0.0
                    && area.width + 1.0 >= drawn.width.min(self.capacity.width)
                    && area.height + 1.0
                        >= drawn.height.min(self.capacity.height)
            })
        });
    }
    fn geometry(
        &self,
        context: &channels::VisibilityContext,
        slots: &[(ChannelSlot, Id)],
    ) -> channels::VisibilityGeometry {
        channels::VisibilityGeometry {
            fully_visible: slots
                .iter()
                .zip(&self.fully)
                .filter(|(_, full)| **full)
                .map(|((slot, _), _)| slot.clone())
                .collect(),
            present: slots
                .iter()
                .zip(&self.found)
                .filter(|(_, found)| found.is_some())
                .map(|((slot, _), _)| slot.clone())
                .collect(),
            visible: slots
                .iter()
                .zip(&self.found)
                .filter(|(_, found)| **found == Some(true))
                .map(|((slot, _), _)| slot.clone())
                .collect(),
            viewports: context
                .row_ids()
                .iter()
                .filter_map(|id| {
                    let (x, y) = self.viewports.get(id)?;
                    context.viewport_for_row(id, *x, *y)
                })
                .collect(),
            outer: self.outer_viewport,
        }
    }
}
impl Observer<'_> {
    fn publish(
        &mut self,
        tree: &mut Tree,
        layout: Layout<'_>,
        renderer: &Renderer,
        shell: &mut Shell<'_, UiMessage>,
        viewport: &Rectangle,
    ) {
        if self.context.is_none() && self.media_context.is_none() {
            return;
        }
        let ids = self
            .slots
            .iter()
            .map(|(_, id)| id)
            .chain(self.media.iter().map(|(_, id)| id));
        let mut probe = Probe {
            index: ids.enumerate().map(|(i, id)| (id.clone(), i)).collect(),
            found: vec![None; self.slots.len() + self.media.len()],
            fully: vec![false; self.slots.len() + self.media.len()],
            offset: Vector::ZERO,
            clip: Some(*viewport),
            capacity: Size::new(viewport.width, viewport.height),
            pending_scroll: None,
            rows: self
                .context
                .as_ref()
                .map(|c| c.row_ids().into_iter().collect())
                .unwrap_or_default(),
            outer: self.context.as_ref().map(|c| c.outer_id()),
            viewports: HashMap::new(),
            outer_viewport: None,
        };
        self.inner.as_widget_mut().operate(
            &mut tree.children[0],
            layout,
            renderer,
            &mut probe,
        );
        let observed = tree.state.downcast_mut::<Observed>();
        if let Some(context) = &self.context {
            let geometry = probe.geometry(context, &self.slots);
            let value = (context.key.clone(), geometry.clone());
            if observed.published.as_ref() != Some(&value) {
                shell.publish(channels::visibility_message(
                    context.clone(),
                    geometry,
                ));
                observed.published = Some(value);
            }
        }
        if let Some(context) = &self.media_context {
            let visible = self
                .media
                .iter()
                .zip(probe.found.iter().skip(self.slots.len()))
                .filter(|(_, found)| **found == Some(true))
                .map(|((key, _), _)| key.clone())
                .collect::<Vec<_>>();
            let value = (context.key.clone(), visible.clone());
            if observed.media_published.as_ref() != Some(&value) {
                shell.publish(home_layout::desktop_visibility_message(
                    context.clone(),
                    visible,
                ));
                observed.media_published = Some(value);
            }
        }
    }
}
impl Widget<UiMessage, Theme, Renderer> for Observer<'_> {
    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<Observed>()
    }
    fn state(&self) -> tree::State {
        tree::State::new(Observed::default())
    }
    fn children(&self) -> Vec<Tree> {
        vec![Tree::new(&self.inner)]
    }
    fn diff(&self, tree: &mut Tree) {
        tree.diff_children(std::slice::from_ref(&self.inner));
    }
    fn size(&self) -> Size<Length> {
        self.inner.as_widget().size()
    }
    fn size_hint(&self) -> Size<Length> {
        self.inner.as_widget().size_hint()
    }
    fn layout(
        &mut self,
        tree: &mut Tree,
        renderer: &Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        let node = self.inner.as_widget_mut().layout(
            &mut tree.children[0],
            renderer,
            limits,
        );
        // Iced keeps pixels, but Home retains a card index and a possibly
        // shorter final step. Restore it on mount or a change of geometry,
        // before measuring visible artwork. Leave ordinary scrolling alone.
        let previous = &mut tree.state.downcast_mut::<Observed>().rails;
        previous.truncate(self.rails.len());
        for (i, rail) in self.rails.iter().enumerate() {
            let current = RailPosition {
                id: rail.scrollable_id.clone(),
                stride: rail.item_width + rail.item_spacing,
                end: rail.max_scroll,
                x: rail.scroll_x,
            };
            let restore = if let Some(old) = previous.get_mut(i) {
                let changed = old.id != current.id
                    || (old.x != current.x
                        && (old.stride != current.stride
                            || old.end != current.end));
                *old = current;
                changed
            } else {
                previous.push(current);
                rail.scroll_x > 0.
            };
            if restore {
                let mut scroll = operation::scrollable::scroll_to(
                    rail.scrollable_id.clone(),
                    operation::scrollable::AbsoluteOffset {
                        x: Some(rail.scroll_x),
                        y: None,
                    },
                );
                self.inner.as_widget_mut().operate(
                    &mut tree.children[0],
                    Layout::new(&node),
                    renderer,
                    &mut scroll,
                );
            }
        }
        node
    }
    fn draw(
        &self,
        tree: &Tree,
        renderer: &mut Renderer,
        theme: &Theme,
        style: &renderer::Style,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
    ) {
        self.inner.as_widget().draw(
            &tree.children[0],
            renderer,
            theme,
            style,
            layout,
            cursor,
            viewport,
        );
    }
    fn operate(
        &mut self,
        tree: &mut Tree,
        layout: Layout<'_>,
        renderer: &Renderer,
        operation: &mut dyn Operation,
    ) {
        self.inner.as_widget_mut().operate(
            &mut tree.children[0],
            layout,
            renderer,
            operation,
        );
    }
    fn update(
        &mut self,
        tree: &mut Tree,
        event: &Event,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        renderer: &Renderer,
        clipboard: &mut dyn Clipboard,
        shell: &mut Shell<'_, UiMessage>,
        viewport: &Rectangle,
    ) {
        // Publish before child activation and again after native scrolling, so
        // actual receipts do not borrow an earlier configured/overscan window.
        self.publish(tree, layout, renderer, shell, viewport);
        self.inner.as_widget_mut().update(
            &mut tree.children[0],
            event,
            layout,
            cursor,
            renderer,
            clipboard,
            shell,
            viewport,
        );
        self.publish(tree, layout, renderer, shell, viewport);
    }
    fn mouse_interaction(
        &self,
        tree: &Tree,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
        renderer: &Renderer,
    ) -> mouse::Interaction {
        self.inner.as_widget().mouse_interaction(
            &tree.children[0],
            layout,
            cursor,
            viewport,
            renderer,
        )
    }
    fn overlay<'a>(
        &'a mut self,
        tree: &'a mut Tree,
        layout: Layout<'a>,
        renderer: &Renderer,
        viewport: &Rectangle,
        translation: Vector,
    ) -> Option<overlay::Element<'a, UiMessage, Theme, Renderer>> {
        self.inner.as_widget_mut().overlay(
            &mut tree.children[0],
            layout,
            renderer,
            viewport,
            translation,
        )
    }
}
