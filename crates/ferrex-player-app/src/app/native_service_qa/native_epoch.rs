//! Transparent QA-only native mutation fence. No parallel renderer/tree, event
//! status changes or application messages. The counter never wraps into validity.
use iced::{
    Element, Event, Length, Rectangle, Size, Vector,
    advanced::{
        Clipboard, Layout, Shell, Widget, layout, mouse, overlay, renderer,
        widget::{Operation, Tree, tree},
    },
};
use std::sync::{
    Arc,
    atomic::{AtomicBool, AtomicU64, Ordering},
};

#[derive(Default)]
pub(super) struct Epoch {
    revision: AtomicU64,
    overlay: AtomicBool,
}
impl Epoch {
    fn bump(&self) {
        let _ = self.revision.fetch_update(
            Ordering::AcqRel,
            Ordering::Acquire,
            |value| value.checked_add(1),
        );
    }
    fn overlay(&self, present: bool) {
        // This journey does not prove occlusion under a native overlay. Keep
        // forwarding it normally, but reject geometry admission while present.
        // A disappearing overlay also invalidates every prior observation.
        if self.overlay.swap(present, Ordering::AcqRel) != present {
            self.bump();
        }
    }
    pub fn current(&self) -> Option<u64> {
        let value = self.revision.load(Ordering::Acquire);
        (value != u64::MAX && !self.overlay.load(Ordering::Acquire))
            .then_some(value)
    }
    pub fn matches(&self, observed: u64) -> bool {
        self.current() == Some(observed)
    }
}
fn redraw(event: &Event) -> bool {
    matches!(
        event,
        Event::Window(iced::window::Event::RedrawRequested(_))
    )
}
pub(super) fn wrap<'a, M: 'a, T: 'a, R: renderer::Renderer + 'a>(
    inner: Element<'a, M, T, R>,
    epoch: Arc<Epoch>,
) -> Element<'a, M, T, R> {
    Element::new(Forward { inner, epoch })
}
struct Forward<'a, M, T, R> {
    inner: Element<'a, M, T, R>,
    epoch: Arc<Epoch>,
}
impl<M, T, R: renderer::Renderer> Widget<M, T, R> for Forward<'_, M, T, R> {
    fn tag(&self) -> tree::Tag {
        self.inner.as_widget().tag()
    }
    fn state(&self) -> tree::State {
        self.inner.as_widget().state()
    }
    fn children(&self) -> Vec<Tree> {
        self.inner.as_widget().children()
    }
    fn diff(&self, tree: &mut Tree) {
        self.epoch.bump();
        self.inner.as_widget().diff(tree);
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
        renderer: &R,
        limits: &layout::Limits,
    ) -> layout::Node {
        self.epoch.bump();
        self.inner.as_widget_mut().layout(tree, renderer, limits)
    }
    fn draw(
        &self,
        tree: &Tree,
        renderer: &mut R,
        theme: &T,
        style: &renderer::Style,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
    ) {
        self.inner
            .as_widget()
            .draw(tree, renderer, theme, style, layout, cursor, viewport);
    }
    fn operate(
        &mut self,
        tree: &mut Tree,
        layout: Layout<'_>,
        renderer: &R,
        operation: &mut dyn Operation,
    ) {
        // Operation has no read/mutate discriminator. Fence before forwarding
        // every operation, including scroll_to/snap_to/scroll_by. Our observation
        // records the epoch only at finish, after root and overlay traversal.
        self.epoch.bump();
        self.inner
            .as_widget_mut()
            .operate(tree, layout, renderer, operation);
    }
    fn update(
        &mut self,
        tree: &mut Tree,
        event: &Event,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        renderer: &R,
        clipboard: &mut dyn Clipboard,
        shell: &mut Shell<'_, M>,
        viewport: &Rectangle,
    ) {
        if !redraw(event) {
            self.epoch.bump();
        }
        self.inner.as_widget_mut().update(
            tree, event, layout, cursor, renderer, clipboard, shell, viewport,
        );
        // Pinned Home/Continue scrollables keep auto_scroll=false: redraw alone
        // cannot advance their offsets. Measurements publish app messages only.
        // Still fence any redraw requesting relayout/rebuild before app messages.
        if redraw(event)
            && (shell.is_layout_invalid() || shell.are_widgets_invalid())
        {
            self.epoch.bump();
        }
    }
    fn mouse_interaction(
        &self,
        tree: &Tree,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
        renderer: &R,
    ) -> mouse::Interaction {
        self.inner
            .as_widget()
            .mouse_interaction(tree, layout, cursor, viewport, renderer)
    }
    fn overlay<'a>(
        &'a mut self,
        tree: &'a mut Tree,
        layout: Layout<'a>,
        renderer: &R,
        viewport: &Rectangle,
        translation: Vector,
    ) -> Option<overlay::Element<'a, M, T, R>> {
        let epoch = Arc::clone(&self.epoch);
        let inner = self.inner.as_widget_mut().overlay(
            tree,
            layout,
            renderer,
            viewport,
            translation,
        );
        epoch.overlay(inner.is_some());
        inner.map(|inner| {
            overlay::Element::new(Box::new(ForwardOverlay { inner, epoch }))
        })
    }
}
struct ForwardOverlay<'a, M, T, R> {
    inner: overlay::Element<'a, M, T, R>,
    epoch: Arc<Epoch>,
}
impl<M, T, R: renderer::Renderer> overlay::Overlay<M, T, R>
    for ForwardOverlay<'_, M, T, R>
{
    fn layout(&mut self, renderer: &R, bounds: Size) -> layout::Node {
        self.epoch.bump();
        self.inner.as_overlay_mut().layout(renderer, bounds)
    }
    fn draw(
        &self,
        renderer: &mut R,
        theme: &T,
        style: &renderer::Style,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
    ) {
        self.inner
            .as_overlay()
            .draw(renderer, theme, style, layout, cursor);
    }
    fn operate(
        &mut self,
        layout: Layout<'_>,
        renderer: &R,
        operation: &mut dyn Operation,
    ) {
        self.epoch.bump();
        self.inner
            .as_overlay_mut()
            .operate(layout, renderer, operation);
    }
    fn update(
        &mut self,
        event: &Event,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        renderer: &R,
        clipboard: &mut dyn Clipboard,
        shell: &mut Shell<'_, M>,
    ) {
        if !redraw(event) {
            self.epoch.bump();
        }
        self.inner
            .as_overlay_mut()
            .update(event, layout, cursor, renderer, clipboard, shell);
        if redraw(event)
            && (shell.is_layout_invalid() || shell.are_widgets_invalid())
        {
            self.epoch.bump();
        }
    }
    fn mouse_interaction(
        &self,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        renderer: &R,
    ) -> mouse::Interaction {
        self.inner
            .as_overlay()
            .mouse_interaction(layout, cursor, renderer)
    }
    fn overlay<'a>(
        &'a mut self,
        layout: Layout<'a>,
        renderer: &R,
    ) -> Option<overlay::Element<'a, M, T, R>> {
        let epoch = Arc::clone(&self.epoch);
        self.inner
            .as_overlay_mut()
            .overlay(layout, renderer)
            .map(|inner| {
                overlay::Element::new(Box::new(ForwardOverlay { inner, epoch }))
            })
    }
    fn index(&self) -> f32 {
        self.inner.as_overlay().index()
    }
}
