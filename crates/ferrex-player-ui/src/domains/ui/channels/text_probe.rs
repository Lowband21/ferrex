//! Opt-in draw-time diagnostics for the four synthetic channel sidebar labels.
//!
//! Requires both the explicit preset marker and FERREX_CHANNEL_TEXT_PROBE=1.
//! Emits one stderr line per label draw: `FERREX_CHANNEL_TEXT_PROBE {json}`.
//! The wrapper delegates the text widget's tree identity and every operation;
//! it adds no layout node, rendering command, paragraph clone, or retained state.
//!
//! Records describe widget draw, before WGPU text preparation. Nonzero runs here
//! do not prove that the later weak upgrade, TextArea clipping, atlas upload, or
//! GPU draw succeeded. Sequence numbers identify draws, not presented frames.
//! The pinned iced_test screenshot consumes its UI cache; this probe does not
//! repair that separate limitation or imply equivalence to a live compositor.
use super::UiMessage;
use iced::{
    Element, Event, Length, Rectangle, Renderer, Size, Theme, Vector,
    advanced::{
        Clipboard, Layout, Shell, Widget, layout, overlay, renderer,
        text::Paragraph as _,
        widget::{Operation, Tree, tree},
    },
    mouse,
    widget::text::{self, Text},
};
use iced_wgpu::graphics::text::Paragraph;
use serde_json::{Value, json};
use std::sync::atomic::{AtomicU64, Ordering};
use uuid::Uuid;

pub(super) fn enabled(synthetic_fixture: bool) -> bool {
    synthetic_fixture
        && std::env::var_os("FERREX_CHANNEL_TEXT_PROBE")
            .is_some_and(|value| value == "1")
}

pub(super) fn label<'a>(
    enabled: bool,
    channel_id: Uuid,
    role: &'static str,
    text: Text<'a>,
) -> Element<'a, UiMessage> {
    let inner = text.into();
    if enabled {
        Element::new(TextProbe {
            inner,
            channel_id,
            role,
        })
    } else {
        inner
    }
}

struct TextProbe<'a> {
    inner: Element<'a, UiMessage>,
    channel_id: Uuid,
    role: &'static str,
}

impl Widget<UiMessage, Theme, Renderer> for TextProbe<'_> {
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
        renderer: &Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        self.inner.as_widget_mut().layout(tree, renderer, limits)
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
        static DRAW_SEQUENCE: AtomicU64 = AtomicU64::new(0);
        let state = tree.state.downcast_ref::<text::State<Paragraph>>();
        let paragraph = state.raw();
        let buffer = paragraph.buffer();
        let bounds = layout.bounds();
        let anchor = bounds.anchor(
            paragraph.min_bounds(),
            paragraph.align_x(),
            paragraph.align_y(),
        );
        let runs: Vec<_> = buffer
            .layout_runs()
            .map(|run| {
                json!({
                    "line": run.line_i,
                    "glyph_count": run.glyphs.len(),
                    "top": scalar(run.line_top),
                    "baseline": scalar(run.line_y),
                    "height": scalar(run.line_height),
                    "width": scalar(run.line_w),
                })
            })
            .collect();
        let glyph_count: usize =
            buffer.layout_runs().map(|run| run.glyphs.len()).sum();
        let (buffer_width, buffer_height) = buffer.size();
        let metrics = buffer.metrics();
        let record = json!({
            "schema_version": 1,
            "phase": "widget_draw_before_renderer_prepare",
            "draw_sequence": DRAW_SEQUENCE.fetch_add(1, Ordering::Relaxed),
            "channel_id": self.channel_id.to_string(),
            "role": self.role,
            "content": state.content(),
            "widget_bounds": rectangle(bounds),
            "viewport": rectangle(*viewport),
            "widget_clip_intersection": bounds.intersection(viewport).map(rectangle),
            "paragraph_bounds": size(paragraph.bounds()),
            "paragraph_min_bounds": size(paragraph.min_bounds()),
            "anchor": [scalar(anchor.x), scalar(anchor.y)],
            "paragraph_clip_intersection": Rectangle::new(anchor, paragraph.min_bounds())
                .intersection(viewport).map(rectangle),
            // These four labels have no explicit text-color override.
            "inherited_rgba": [style.text_color.r, style.text_color.g, style.text_color.b, style.text_color.a],
            "font": format!("{:?}", paragraph.font()),
            "buffer_size": [buffer_width.map(scalar), buffer_height.map(scalar)],
            "buffer_scroll": format!("{:?}", buffer.scroll()),
            "buffer_lines": buffer.lines.iter().map(|line| line.text()).collect::<Vec<_>>(),
            "font_size": scalar(metrics.font_size),
            "line_height": scalar(metrics.line_height),
            "layout_run_count": runs.len(),
            "glyph_count": glyph_count,
            "runs": runs,
        });
        eprintln!("FERREX_CHANNEL_TEXT_PROBE {record}");
        self.inner
            .as_widget()
            .draw(tree, renderer, theme, style, layout, cursor, viewport);
    }

    fn operate(
        &mut self,
        tree: &mut Tree,
        layout: Layout<'_>,
        renderer: &Renderer,
        operation: &mut dyn Operation,
    ) {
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
        renderer: &Renderer,
        clipboard: &mut dyn Clipboard,
        shell: &mut Shell<'_, UiMessage>,
        viewport: &Rectangle,
    ) {
        self.inner.as_widget_mut().update(
            tree, event, layout, cursor, renderer, clipboard, shell, viewport,
        );
    }

    fn mouse_interaction(
        &self,
        tree: &Tree,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
        renderer: &Renderer,
    ) -> mouse::Interaction {
        self.inner
            .as_widget()
            .mouse_interaction(tree, layout, cursor, viewport, renderer)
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
            tree,
            layout,
            renderer,
            viewport,
            translation,
        )
    }
}

fn scalar(value: f32) -> Value {
    if value.is_finite() {
        json!(value)
    } else {
        // Distinguish unconstrained layout bounds from a missing JSON value.
        json!(value.to_string())
    }
}

fn size(value: Size) -> Value {
    json!({ "width": scalar(value.width), "height": scalar(value.height) })
}

fn rectangle(value: Rectangle) -> Value {
    json!({
        "x": scalar(value.x), "y": scalar(value.y),
        "width": scalar(value.width), "height": scalar(value.height),
    })
}
