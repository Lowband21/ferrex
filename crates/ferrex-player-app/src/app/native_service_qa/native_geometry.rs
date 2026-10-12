//! Read-only operation on the existing Main → Home → Continue widget tree.
//! Iced reports untransformed bounds and positive scroll translations. Only
//! native scrollable clips and the existing Main scope bound constrain this
//! witness; arbitrary containers are not assumed to clip their children.
use iced::{
    Rectangle, Vector,
    advanced::widget::{Id, Operation, operation},
    window,
};
use serde_json::{Value, json};
use std::ops::Range;

use super::{home, native_epoch::Epoch};
use crate::{
    common::{input_focus, messages::ContentTaskAuthority},
    domains::ui::{
        tabs::{TabId, TabState},
        widgets::image_for::shader_text_zone_height_for_display,
        windows::WindowKind,
    },
    infra::shader_widgets::poster::{
        PosterInstanceKey, animation::AnimatedPosterBounds,
    },
    state::State,
};
use ferrex_core::player_prelude::{LibraryId, MediaID};
use std::sync::Arc;

pub(super) const FRESH: std::time::Duration =
    std::time::Duration::from_millis(400);
pub(super) const MAX_QUERIES: u16 = 128;
const MAX_CALLBACKS: usize = 4096;
const MAX_DEPTH: usize = 64;
// One eighth of a logical pixel, including sequential f32 row arithmetic.
// Cap the content extent so this stays a subpixel check, never a card tolerance.
const FLOAT_PX: f32 = 0.125;
const MAX_CONTENT_PX: f32 = 262_144.0;

#[derive(Clone, Debug, PartialEq)]
pub(super) struct Spec {
    pub root: Id,
    pub home: Id,
    pub carousel: Id,
    pub index: usize,
    pub total: usize,
    pub constructed: Range<usize>,
    pub width: f32,
    pub height: f32,
    pub spacing: f32,
}
#[derive(Clone, Debug)]
pub(super) struct Target {
    pub spec: Spec,
    pub main: window::Id,
    pub input_generation: u64,
    pub poster: PosterInstanceKey,
    pub observation: Value,
    render_context: Value,
    authority: ContentTaskAuthority,
}
impl Target {
    pub fn capture(
        state: &State,
        media: MediaID,
        library: LibraryId,
    ) -> Result<Self, String> {
        let observation = home::observe(state, media, library)?;
        if observation["ready"] != true {
            return Err(
                "native witness requires current ready Home data".into()
            );
        }
        let main = state
            .windows
            .get(WindowKind::Main)
            .ok_or("native witness Main missing")?;
        let input_generation = state.focus.input_generation();
        let Some(TabState::Home(tab)) = state.tab_manager.get_tab(TabId::Home)
        else {
            return Err("native witness Home tab missing".into());
        };
        let rows = &state.domains.ui.state.home_rows.rows;
        let key = home::row();
        let loaded =
            rows.loaded(&key).ok_or("native witness window missing")?;
        let (offset, member) = loaded
            .members
            .iter()
            .enumerate()
            .find(|(_, m)| {
                m.card.media_id == media && m.card.library_id == library
            })
            .ok_or("native witness member missing")?;
        let index = loaded
            .window
            .range
            .start
            .checked_add(offset)
            .ok_or("native witness index overflow")?;
        let vc = state
            .domains
            .ui
            .state
            .carousel_registry
            .get(&key.carousel)
            .ok_or("native witness carousel missing")?;
        let layout = &state.domains.ui.state.scaled_layout;
        // Home's image_for(display_size).title(...) uses exactly these fixed
        // shader reservations. No viewport or card width is inferred from the
        // window. A settings/config mismatch is a failure, not an estimate.
        let (width, height) = AnimatedPosterBounds::new(
            layout.poster_width,
            layout.poster_height,
        )
        .with_text_zone_height(shader_text_zone_height_for_display(
            layout.poster_height,
        ))
        .layout_bounds();
        if !close(width, vc.item_width) || !close(width, layout.container_width)
        {
            return Err(
                "native witness renderer/carousel fixed widths differ".into()
            );
        }
        let spec = Spec {
            root: input_focus::scope_id(main, input_generation),
            home: tab.focus.scrollable_id.clone(),
            carousel: vc.scrollable_id.clone(),
            index,
            total: loaded.total,
            constructed: vc.visible_range.clone(),
            width,
            height,
            spacing: vc.item_spacing,
        };
        spec.validate()?;
        let font_version = iced_wgpu::graphics::text::font_system()
            .read()
            .expect("native font system")
            .version();
        Ok(Self {
            spec,
            main,
            input_generation,
            poster: member.poster_key(rows.visit(), key.carousel, &key.query),
            observation,
            render_context: json!({"window":[state.window_size.width,state.window_size.height],
                "scale":layout.scale,"fonts":format!("{:?}", state.domains.ui.state.size_provider.font),
                "font_version":format!("{:?}", font_version)}),
            authority: ContentTaskAuthority::capture(state)
                .ok_or("native witness authority missing")?,
        })
    }
    pub fn binding(&self) -> Value {
        json!({"main_window":format!("{:?}",self.main),"input_generation":self.input_generation,
            "root_id":format!("{:?}",self.spec.root),"home_id":format!("{:?}",self.spec.home),
            "continue_id":format!("{:?}",self.spec.carousel),"index":self.spec.index,"total":self.spec.total,
            "constructed":[self.spec.constructed.start,self.spec.constructed.end],
            "renderer_fixed_card":[self.spec.width,self.spec.height],"spacing":self.spec.spacing,
            "render_context":self.render_context})
    }
    pub fn is_current(
        &self,
        state: &State,
        media: MediaID,
        library: LibraryId,
    ) -> bool {
        self.authority.is_current(state)
            && Self::capture(state, media, library).is_ok_and(|current| {
                self.main == current.main
                    && self.input_generation == current.input_generation
                    && self.spec == current.spec
                    && self.poster == current.poster
                    && self.observation == current.observation
                    && self.render_context == current.render_context
            })
    }
}
impl Spec {
    fn validate(&self) -> Result<(), String> {
        if self.root == self.home
            || self.root == self.carousel
            || self.home == self.carousel
            || self.index >= self.total
            || !self.constructed.contains(&self.index)
            || self.constructed.end > self.total
            || self.constructed.start >= self.constructed.end
            || !self.width.is_finite()
            || self.width <= 0.0
            || !self.height.is_finite()
            || self.height <= 0.0
            || !self.spacing.is_finite()
            || self.spacing < 0.0
            || !self.content_width().is_finite()
            || self.content_width() > MAX_CONTENT_PX
        {
            return Err("native witness fixed metric/index bound".into());
        }
        Ok(())
    }
    fn content_width(&self) -> f32 {
        let stride = self.width + self.spacing;
        let n = self.constructed.end - self.constructed.start;
        self.constructed.start as f32 * stride
            + n as f32 * self.width
            + (n - 1) as f32 * self.spacing
            + (self.total - self.constructed.end) as f32 * stride
    }
}

#[derive(Clone, Copy, Debug)]
struct Context {
    translation: Vector,
    clip: Option<Rectangle>,
    blocked: bool,
    main: bool,
    home: bool,
}
impl Default for Context {
    fn default() -> Self {
        Self {
            translation: Vector::ZERO,
            clip: None,
            blocked: false,
            main: false,
            home: false,
        }
    }
}
#[derive(Clone, Copy, Debug)]
struct Scroll {
    bounds: Rectangle,
    content: Rectangle,
    translation: Vector,
    clip: Option<Rectangle>,
}
#[derive(Clone, Debug)]
pub(super) struct Report {
    epoch: u64,
    pub home_offset: Vector,
    pub carousel_offset: Vector,
    pub card: Rectangle,
    pub clip: Rectangle,
    pub visible: bool,
    home: Scroll,
    carousel: Scroll,
}
impl Report {
    pub fn is_current(&self, epoch: &Epoch) -> bool {
        epoch.matches(self.epoch)
    }

    pub fn same_offsets(&self, other: &Self) -> bool {
        [
            self.home_offset.x - other.home_offset.x,
            self.home_offset.y - other.home_offset.y,
            self.carousel_offset.x - other.carousel_offset.x,
            self.carousel_offset.y - other.carousel_offset.y,
        ]
        .into_iter()
        .all(|v| v.is_finite() && v.abs() <= 0.75)
    }
    pub fn value(&self) -> Value {
        fn rect(r: Rectangle) -> Value {
            json!([r.x, r.y, r.width, r.height])
        }
        json!({"boundary":"read-only live Main/Home/Continue widget operation", "native_epoch":self.epoch,
            "home_offset":[self.home_offset.x,self.home_offset.y],
            "continue_offset":[self.carousel_offset.x,self.carousel_offset.y],
            "card":rect(self.card),"clip":rect(self.clip),"fully_visible":self.visible,
            "home_bounds":rect(self.home.bounds),"continue_bounds":rect(self.carousel.bounds),
            "continue_content":rect(self.carousel.content)})
    }
}

pub(super) type ResultReport = Result<Report, String>;
pub(super) struct Observe {
    epoch: Arc<Epoch>,
    spec: Spec,
    context: Context,
    pending: Option<Context>,
    depth: usize,
    callbacks: usize,
    roots: usize,
    home: Option<Scroll>,
    carousel: Option<Scroll>,
    error: Option<String>,
}
impl Observe {
    pub fn new(spec: Spec, epoch: Arc<Epoch>) -> Self {
        let error = spec.validate().err();
        Self {
            epoch,
            spec,
            context: Context::default(),
            pending: None,
            depth: 0,
            callbacks: 0,
            roots: 0,
            home: None,
            carousel: None,
            error,
        }
    }
    fn callback(&mut self) -> bool {
        self.callbacks += 1;
        if self.callbacks > MAX_CALLBACKS {
            self.reject("native widget callback bound");
        }
        self.error.is_none()
    }
    fn reject(&mut self, error: &str) {
        if self.error.is_none() {
            self.error = Some(error.into());
        }
    }
    fn result(&self) -> ResultReport {
        if let Some(error) = &self.error {
            return Err(error.clone());
        }
        if self.roots != 1 {
            return Err("native Main scope missing/ambiguous".into());
        }
        let home = self.home.ok_or("native Home scrollable missing")?;
        let carousel =
            self.carousel.ok_or("native Continue scrollable missing")?;
        if !close(carousel.content.width, self.spec.content_width())
            || carousel.content.height + FLOAT_PX < self.spec.height
        {
            return Err(
                "native content disagrees with fixed rendered card metrics"
                    .into(),
            );
        }
        let clip =
            carousel.clip.ok_or("native Continue has no visible clip")?;
        let card = Rectangle {
            x: carousel.content.x - carousel.translation.x
                + self.spec.index as f32
                    * (self.spec.width + self.spec.spacing),
            y: carousel.content.y - carousel.translation.y,
            width: self.spec.width,
            height: self.spec.height,
        };
        // No tolerance expands the visible region: float tolerance applies only
        // to content-metric consistency, never to an actionable clipped card.
        let visible = finite(card)
            && card.x >= clip.x
            && card.y >= clip.y
            && card.x + card.width <= clip.x + clip.width
            && card.y + card.height <= clip.y + clip.height;
        Ok(Report {
            epoch: self
                .epoch
                .current()
                .ok_or("native epoch exhausted or active Main overlay")?,
            home_offset: home.translation,
            carousel_offset: carousel.translation,
            card,
            clip,
            visible,
            home,
            carousel,
        })
    }
}
impl Operation<ResultReport> for Observe {
    fn container(&mut self, id: Option<&Id>, bounds: Rectangle) {
        if !self.callback() {
            return;
        }
        let mut next = self.context;
        if id == Some(&self.spec.root) {
            self.roots += 1;
            if self.roots != 1 || self.context.main || !finite(bounds) {
                self.reject("native Main scope duplicate/invalid");
                return;
            }
            next.main = true;
            let bounds = shifted(bounds, self.context.translation);
            next.clip = if next.blocked {
                None
            } else {
                intersect(next.clip, bounds)
            };
            next.blocked = next.clip.is_none();
        }
        self.pending = Some(next);
    }
    fn scrollable(
        &mut self,
        id: Option<&Id>,
        bounds: Rectangle,
        content: Rectangle,
        translation: Vector,
        _state: &mut dyn operation::Scrollable,
    ) {
        if !self.callback() {
            return;
        }
        if !finite(bounds)
            || !finite(content)
            || !translation.x.is_finite()
            || !translation.y.is_finite()
            || translation.x < 0.0
            || translation.y < 0.0
        {
            self.reject("invalid native scroll geometry");
            return;
        }
        let bounds = shifted(bounds, self.context.translation);
        let content = shifted(content, self.context.translation);
        let clip = if self.context.blocked {
            None
        } else {
            intersect(self.context.clip, bounds)
        };
        let scroll = Scroll {
            bounds,
            content,
            translation,
            clip,
        };
        let mut next = self.context;
        if id == Some(&self.spec.home) {
            if !next.main || next.home || self.home.is_some() {
                self.reject("native Home ownership/duplicate");
                return;
            }
            self.home = Some(scroll);
            next.home = true;
        }
        if id == Some(&self.spec.carousel) {
            if !next.main || !next.home || self.carousel.is_some() {
                self.reject("native Continue ancestry/duplicate");
                return;
            }
            self.carousel = Some(scroll);
        }
        next.translation = next.translation + translation;
        // An empty ancestor clip must remain empty, not become unlimited on a
        // descendant. Failure is conservative; this probe never scrolls it.
        next.blocked = clip.is_none();
        next.clip = clip;
        self.pending = Some(next);
    }
    fn traverse(
        &mut self,
        operate: &mut dyn FnMut(&mut dyn Operation<ResultReport>),
    ) {
        if !self.callback() {
            return;
        }
        if self.depth >= MAX_DEPTH {
            self.reject("native widget depth bound");
            return;
        }
        let previous = self.context;
        self.context = self.pending.take().unwrap_or(previous);
        self.depth += 1;
        operate(self);
        self.depth -= 1;
        self.context = previous;
        self.pending = None;
    }
    fn focusable(
        &mut self,
        _: Option<&Id>,
        _: Rectangle,
        _: &mut dyn operation::Focusable,
    ) {
        self.callback();
    }
    fn text_input(
        &mut self,
        _: Option<&Id>,
        _: Rectangle,
        _: &mut dyn operation::TextInput,
    ) {
        self.callback();
    }
    fn text(&mut self, _: Option<&Id>, _: Rectangle, _: &str) {
        self.callback();
    }
    fn custom(
        &mut self,
        _: Option<&Id>,
        _: Rectangle,
        _: &mut dyn std::any::Any,
    ) {
        self.callback();
    }
    fn finish(&self) -> operation::Outcome<ResultReport> {
        operation::Outcome::Some(self.result())
    }
}
fn close(a: f32, b: f32) -> bool {
    a.is_finite() && b.is_finite() && (a - b).abs() <= FLOAT_PX
}
fn finite(r: Rectangle) -> bool {
    [r.x, r.y, r.width, r.height]
        .into_iter()
        .all(f32::is_finite)
        && r.width > 0.0
        && r.height > 0.0
}
fn shifted(mut rect: Rectangle, translation: Vector) -> Rectangle {
    rect.x -= translation.x;
    rect.y -= translation.y;
    rect
}
fn intersect(clip: Option<Rectangle>, rect: Rectangle) -> Option<Rectangle> {
    clip.map_or(Some(rect), |clip| clip.intersection(&rect))
}

#[cfg(test)]
mod tests {
    use super::*;
    use iced::{
        Element, Length, Size,
        advanced::{Layout, layout, widget::Tree},
        widget::{Space, column, container, row, scrollable},
    };

    fn sample_spec(index: usize) -> Spec {
        Spec {
            root: Id::new("qa-main"),
            home: Id::new("qa-home"),
            carousel: Id::new("qa-continue"),
            index,
            total: 5,
            constructed: 0..5,
            width: 100.0,
            height: 100.0,
            spacing: 10.0,
        }
    }
    #[derive(Clone, Debug, PartialEq)]
    enum NativeMessage {
        Ack,
        Viewport(f32),
    }
    fn laid_out(
        spec: &Spec,
    ) -> (
        Element<'static, NativeMessage, iced::Theme, ()>,
        Tree,
        layout::Node,
    ) {
        native_tree(spec, None)
    }
    fn native_tree(
        spec: &Spec,
        epoch: Option<Arc<Epoch>>,
    ) -> (
        Element<'static, NativeMessage, iced::Theme, ()>,
        Tree,
        layout::Node,
    ) {
        // Real Iced layout: outer width 350, child horizontal viewport 310.
        // Index2 ends at320 in content coordinates, so the old window-width
        // arithmetic accepts it while the actual padded widget clips10px.
        let cards =
            row((0..5)
                .map(|_| Element::from(Space::new().width(100).height(100))))
            .spacing(10);
        let rail = scrollable(cards)
            .id(spec.carousel.clone())
            .direction(scrollable::Direction::Horizontal(
                scrollable::Scrollbar::new().width(0).scroller_width(0),
            ))
            .width(Length::Fill)
            .height(100)
            .on_scroll(|viewport| {
                NativeMessage::Viewport(viewport.absolute_offset().x)
            });
        let home =
            scrollable(container(rail).padding([0, 20]).width(Length::Fill))
                .id(spec.home.clone())
                .width(Length::Fill)
                .height(200);
        let mut element: Element<'static, NativeMessage, iced::Theme, ()> =
            container(home)
                .id(spec.root.clone())
                .width(350)
                .height(200)
                .into();
        if let Some(epoch) = epoch {
            element = super::super::native_epoch::wrap(element, epoch);
        }
        let mut tree = Tree::new(&element);
        let node = element.as_widget_mut().layout(
            &mut tree,
            &(),
            &layout::Limits::new(Size::ZERO, Size::new(350.0, 200.0)),
        );
        (element, tree, node)
    }
    fn operate_tree(
        observe: &mut Observe,
        element: &mut Element<'_, NativeMessage, iced::Theme, ()>,
        tree: &mut Tree,
        node: &layout::Node,
    ) {
        element.as_widget_mut().operate(
            tree,
            Layout::new(node),
            &(),
            &mut operation::black_box(observe),
        );
    }
    #[test]
    fn laid_out_padded_scrollable_rejects_full_window_false_pass() {
        let spec = sample_spec(2);
        assert!(2.0 * 110.0 + 100.0 <= 350.0); // The former false pass.
        let (mut element, mut tree, node) = laid_out(&spec);
        let mut observe = Observe::new(spec, Arc::new(Epoch::default()));
        operate_tree(&mut observe, &mut element, &mut tree, &node);
        let report = observe.result().unwrap();
        assert_eq!(report.carousel.bounds.width, 310.0);
        assert_eq!(report.card.x, 240.0);
        assert!(!report.visible);
        let mut current =
            Observe::new(sample_spec(1), Arc::new(Epoch::default()));
        operate_tree(&mut current, &mut element, &mut tree, &node);
        assert!(current.result().unwrap().visible);
    }
    #[test]
    fn all_window_operation_rejects_duplicate_main_and_overlay_ids() {
        let spec = sample_spec(1);
        let (mut element, mut tree, node) = laid_out(&spec);
        let mut observe = Observe::new(spec, Arc::new(Epoch::default()));
        operate_tree(&mut observe, &mut element, &mut tree, &node);
        assert!(observe.result().unwrap().visible);
        // winit calls finish only after every UI and overlay has been visited.
        operate_tree(&mut observe, &mut element, &mut tree, &node);
        assert!(observe.result().is_err());
    }
    #[test]
    fn laid_out_other_window_or_sibling_continue_cannot_authorize_main() {
        let spec = sample_spec(1);
        let (mut element, mut tree, node) = laid_out(&spec);
        let mut wrong = spec.clone();
        wrong.root = Id::new("different-main-input-generation");
        let mut observe = Observe::new(wrong, Arc::new(Epoch::default()));
        operate_tree(&mut observe, &mut element, &mut tree, &node);
        assert!(observe.result().is_err());
        let mut element: Element<'_, NativeMessage, iced::Theme, ()> =
            container(column![
                scrollable(Space::new().width(10).height(10))
                    .id(spec.home.clone())
                    .height(10),
                scrollable(Space::new().width(540).height(100))
                    .id(spec.carousel.clone())
                    .height(100)
            ])
            .id(spec.root.clone())
            .width(350)
            .height(200)
            .into();
        let mut tree = Tree::new(&element);
        let node = element.as_widget_mut().layout(
            &mut tree,
            &(),
            &layout::Limits::new(Size::ZERO, Size::new(350.0, 200.0)),
        );
        let mut observe = Observe::new(spec, Arc::new(Epoch::default()));
        operate_tree(&mut observe, &mut element, &mut tree, &node);
        assert!(observe.result().is_err());
    }
    struct ReadOnly;
    impl operation::Scrollable for ReadOnly {
        fn snap_to(
            &mut self,
            _: operation::scrollable::RelativeOffset<Option<f32>>,
        ) {
            panic!("QA must not snap");
        }
        fn scroll_to(
            &mut self,
            _: operation::scrollable::AbsoluteOffset<Option<f32>>,
        ) {
            panic!("QA must not scroll");
        }
        fn scroll_by(
            &mut self,
            _: operation::scrollable::AbsoluteOffset,
            _: Rectangle,
            _: Rectangle,
        ) {
            panic!("QA must not scroll");
        }
    }
    fn rect(x: f32, y: f32, width: f32, height: f32) -> Rectangle {
        Rectangle {
            x,
            y,
            width,
            height,
        }
    }
    fn transformed(home_y: f32, extra_y: f32) -> ResultReport {
        let spec = sample_spec(1);
        let mut observe =
            Observe::new(spec.clone(), Arc::new(Epoch::default()));
        observe.container(Some(&spec.root), rect(0.0, 0.0, 350.0, 200.0));
        observe.traverse(&mut |operation| {
            operation.scrollable(
                None,
                rect(0.0, 0.0, 350.0, 200.0),
                rect(0.0, 0.0, 350.0, 600.0),
                Vector::new(0.0, extra_y),
                &mut ReadOnly,
            );
            operation.traverse(&mut |operation| {
                operation.scrollable(
                    Some(&spec.home),
                    rect(0.0, 30.0, 350.0, 200.0),
                    rect(0.0, 30.0, 350.0, 500.0),
                    Vector::new(0.0, home_y),
                    &mut ReadOnly,
                );
                operation.traverse(&mut |operation| {
                    operation.scrollable(
                        Some(&spec.carousel),
                        rect(20.0, 130.0, 310.0, 100.0),
                        rect(20.0, 130.0, 540.0, 100.0),
                        Vector::new(110.0, 0.0),
                        &mut ReadOnly,
                    );
                    operation.traverse(&mut |_| {});
                });
            });
        });
        observe.result()
    }
    #[test]
    fn nested_native_translations_and_clips_are_read_without_mutation() {
        let report = transformed(60.0, 30.0).unwrap();
        assert_eq!(report.card, rect(20.0, 40.0, 100.0, 100.0));
        assert!(report.visible);
        let clipped = transformed(140.0, 30.0).unwrap();
        assert_eq!(clipped.card.y, -40.0);
        assert!(!clipped.visible);
    }
    #[test]
    fn native_back_offsets_detect_unrestored_widgets_with_same_retained_origin()
    {
        let origin = transformed(60.0, 30.0).unwrap();
        let returned = transformed(60.0, 30.0).unwrap();
        assert!(origin.same_offsets(&returned));
        let wrong = transformed(61.0, 30.0).unwrap();
        assert!(!origin.same_offsets(&wrong));
    }
    #[test]
    fn real_content_width_mismatch_is_rejected_instead_of_estimated() {
        let mut spec = sample_spec(1);
        let (mut element, mut tree, node) = laid_out(&spec);
        spec.width = 99.0;
        let mut observe = Observe::new(spec, Arc::new(Epoch::default()));
        operate_tree(&mut observe, &mut element, &mut tree, &node);
        assert!(observe.result().is_err());
    }

    fn update_tree(
        element: &mut Element<'_, NativeMessage, iced::Theme, ()>,
        tree: &mut Tree,
        node: &layout::Node,
        event: &iced::Event,
        messages: &mut Vec<NativeMessage>,
    ) -> iced::event::Status {
        let mut shell = iced::advanced::Shell::new(messages);
        element.as_widget_mut().update(
            tree,
            event,
            Layout::new(node),
            iced::mouse::Cursor::Available(iced::Point::new(50.0, 50.0)),
            &(),
            &mut iced::advanced::clipboard::Null,
            &mut shell,
            &Rectangle::with_size(Size::new(350.0, 200.0)),
        );
        shell.event_status()
    }
    fn native_report(
        spec: &Spec,
        epoch: &Arc<Epoch>,
        element: &mut Element<'_, NativeMessage, iced::Theme, ()>,
        tree: &mut Tree,
        node: &layout::Node,
    ) -> Report {
        let mut observe = Observe::new(spec.clone(), Arc::clone(epoch));
        operate_tree(&mut observe, element, tree, node);
        // Iced calls finish after every window/overlay has been traversed.
        // Checking currentness here also proves our read-only operation does
        // not invalidate itself when the forwarding wrapper sees it.
        let report = observe.result().unwrap();
        assert!(report.is_current(epoch));
        report
    }
    #[test]
    fn retained_raw_scroll_invalidates_queued_ack_before_viewport_message() {
        let spec = sample_spec(0);
        let epoch = Arc::new(Epoch::default());
        let (mut element, mut tree, node) =
            native_tree(&spec, Some(Arc::clone(&epoch)));
        let old = native_report(&spec, &epoch, &mut element, &mut tree, &node);
        assert!(old.visible);
        // Pinned winit queues operation Output first, then next AboutToWait
        // mutates retained widgets from raw input and appends on_scroll. No
        // application update or retained-model fingerprint change is required.
        let mut messages = vec![NativeMessage::Ack];
        let status = update_tree(
            &mut element,
            &mut tree,
            &node,
            &iced::Event::Mouse(iced::mouse::Event::WheelScrolled {
                delta: iced::mouse::ScrollDelta::Pixels { x: -40.0, y: 0.0 },
            }),
            &mut messages,
        );
        assert_eq!(status, iced::event::Status::Captured);
        assert_eq!(messages.first(), Some(&NativeMessage::Ack));
        assert!(messages.iter().skip(1).any(
            |message| matches!(message, NativeMessage::Viewport(x) if *x > 0.0)
        ));
        // The old model still says offset0 at ACK admission. Both an action
        // and a NoOp Return ACK must reject it using the native epoch instead.
        assert_eq!(old.carousel_offset.x, 0.0);
        assert!(!old.is_current(&epoch));
        let fresh =
            native_report(&spec, &epoch, &mut element, &mut tree, &node);
        assert!(fresh.carousel_offset.x > 0.0);
        assert!(!fresh.visible);
    }
    #[test]
    fn retained_scroll_operation_and_relayout_invalidate_native_ack() {
        let spec = sample_spec(0);
        let epoch = Arc::new(Epoch::default());
        let (mut element, mut tree, node) =
            native_tree(&spec, Some(Arc::clone(&epoch)));
        let old = native_report(&spec, &epoch, &mut element, &mut tree, &node);
        let mut scroll = operation::scrollable::scroll_to::<()>(
            spec.carousel.clone(),
            operation::scrollable::AbsoluteOffset {
                x: Some(40.0),
                y: None,
            },
        );
        element.as_widget_mut().operate(
            &mut tree,
            Layout::new(&node),
            &(),
            &mut scroll,
        );
        assert!(!old.is_current(&epoch));
        let moved =
            native_report(&spec, &epoch, &mut element, &mut tree, &node);
        assert_eq!(moved.carousel_offset.x, 40.0);
        assert!(!moved.visible);
        let node = element.as_widget_mut().layout(
            &mut tree,
            &(),
            &layout::Limits::new(Size::ZERO, Size::new(350.0, 200.0)),
        );
        assert!(!moved.is_current(&epoch));
        let unchanged =
            native_report(&spec, &epoch, &mut element, &mut tree, &node);
        assert!(moved.same_offsets(&unchanged));
    }
    #[test]
    fn retained_harmless_redraw_preserves_native_ack_and_forwarding() {
        let spec = sample_spec(1);
        let epoch = Arc::new(Epoch::default());
        let (mut element, mut tree, node) =
            native_tree(&spec, Some(Arc::clone(&epoch)));
        let report =
            native_report(&spec, &epoch, &mut element, &mut tree, &node);
        let mut messages = vec![];
        let status = update_tree(
            &mut element,
            &mut tree,
            &node,
            &iced::Event::Window(iced::window::Event::RedrawRequested(
                iced::time::Instant::now(),
            )),
            &mut messages,
        );
        assert_eq!(status, iced::event::Status::Ignored);
        assert!(report.is_current(&epoch));
        // Default auto_scroll=false: a redraw can publish its normal initial
        // viewport notification but cannot advance the native scroll offset.
        assert!(messages.iter().all(
            |message| matches!(message, NativeMessage::Viewport(x) if *x == 0.0)
        ));
        let fresh =
            native_report(&spec, &epoch, &mut element, &mut tree, &node);
        assert!(report.same_offsets(&fresh));
        assert_eq!(report.card, fresh.card);
        assert!(fresh.visible);
    }
}
