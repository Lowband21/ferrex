//! Native row measurements shared by rendering, demand and retained focus.
#[path = "geometry/channels.rs"]
mod channels;
use super::{
    demand::{CountState, Failure, RowKey},
    runtime::{self, RowSpec},
};
use crate::{domains::ui::messages::UiMessage, state::State};
pub use channels::observe as observe_channel_slots;
pub(super) use channels::observe_desktop;
use iced::{
    Element, Event, Length, Rectangle, Renderer, Size, Theme, Vector,
    advanced::{
        Clipboard, Layout, Shell, Widget, layout, overlay, renderer,
        widget::{Operation, Tree, tree},
    },
    mouse,
};
use uuid::Uuid;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Kind {
    Carousel { active: bool },
    Status { label: &'static str, retry: bool },
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Descriptor {
    pub key: RowKey,
    pub title: &'static str,
    pub kind: Kind,
}
#[derive(Debug, Clone, PartialEq)]
pub struct MeasuredRow {
    pub descriptor: Descriptor,
    pub height: f32,
}
#[derive(Debug, Clone, PartialEq)]
pub struct Report {
    pub visit: Uuid,
    pub generation: u64,
    pub width: f32,
    pub content_width: f32,
    pub scale: f32,
    pub title_size: f32,
    pub subtitle_size: f32,
    pub row_height: f32,
    pub font: iced::Font,
    pub font_version: iced_wgpu::graphics::text::Version,
    pub text_size: iced::Pixels,
    pub rows: Vec<MeasuredRow>,
}
#[derive(Debug, Clone, PartialEq)]
pub struct Section {
    pub descriptor: Descriptor,
    pub top: f32,
    pub height: f32,
    pub measured: bool,
}
impl Section {
    pub fn intersects(&self, viewport: &std::ops::Range<f32>) -> bool {
        self.top < viewport.end && self.top + self.height > viewport.start
    }
}

/// Match the preserved carousel renderer, including simultaneous hover and
/// keyboard rails. The view renders this captured value rather than sampling
/// the hover deadline again after constructing the geometry descriptor.
pub fn carousel_active(
    state: &State,
    key: &super::super::views::virtual_carousel::types::CarouselKey,
    now: std::time::Instant,
) -> bool {
    let focus = &state.domains.ui.state.carousel_focus;
    (focus.should_prefer_hover(now, crate::infra::constants::virtual_carousel::focus::HOVER_SWITCH_WINDOW_MS)
        && focus.hovered_key.as_ref() == Some(key))
        || focus.keyboard_active_key.as_ref() == Some(key)
}
pub fn descriptor(state: &State, spec: &RowSpec) -> Descriptor {
    let rows = &runtime::controller(state).rows;
    let count = rows.count(&spec.key);
    let kind = if count.total().is_some()
        && state
            .domains
            .ui
            .state
            .carousel_registry
            .get(&spec.key.carousel)
            .is_some()
    {
        Kind::Carousel {
            active: carousel_active(
                state,
                &spec.key.carousel,
                std::time::Instant::now(),
            ),
        }
    } else {
        let retry = rows.retry_required(&spec.key);
        let label = match rows.failure(&spec.key) {
            Some(Failure::Unsupported) => {
                "This row is unavailable on this server."
            }
            Some(Failure::Failed(_) | Failure::PresentationCapacity) => {
                "This row could not be loaded."
            }
            Some(Failure::Preparing { .. }) if retry => {
                "This row is still preparing."
            }
            _ if count == CountState::Empty => "Nothing to show.",
            _ => "Loading titles…",
        };
        Kind::Status { label, retry }
    };
    Descriptor {
        key: spec.key.clone(),
        title: spec.title,
        kind,
    }
}

/// Until native layout reports a status, retain the former full-section estimate
/// for planning only. The view constructs bounded native representatives and
/// renders visible rows; other unmeasured rows remain conservative spacers.
pub fn sections(state: &State, specs: &[RowSpec], width: f32) -> Vec<Section> {
    let home = runtime::controller(state);
    let scale = state.domains.ui.state.scaled_layout.scale;
    let title_size = state.domains.ui.state.size_provider.font.title;
    let measurements = home.measurements.as_ref().filter(|m| {
        m.visit == home.rows.visit()
            && m.width == width
            && m.scale == scale
            && m.title_size == title_size
            && m.subtitle_size
                == state.domains.ui.state.size_provider.font.subtitle
            && m.row_height == state.domains.ui.state.scaled_layout.row_height
            && m.font_version == font_version()
    });
    let previous_heights: std::collections::HashMap<&RowKey, f32> =
        if measurements.is_some() {
            match state
                .tab_manager
                .get_tab(crate::domains::ui::tabs::TabId::Home)
            {
                Some(crate::domains::ui::tabs::TabState::Home(tab)) => tab
                    .focus
                    .section_geometry
                    .iter()
                    .filter(|row| {
                        row.measured
                            && matches!(
                                row.descriptor.kind,
                                Kind::Status { .. }
                            )
                    })
                    .map(|row| (&row.descriptor.key, row.height))
                    .collect(),
                _ => Default::default(),
            }
        } else {
            Default::default()
        };
    let mut top = 20.0 * scale;
    specs
        .iter()
        .map(|spec| {
            let descriptor = descriptor(state, spec);
            let measured = measurements.and_then(|m| {
                m.rows
                    .iter()
                    .find(|r| same_template(&r.descriptor, &descriptor))
            });
            let previous_status = measurements.and_then(|m| {
                m.rows.iter().find(|r| {
                    r.descriptor.key == descriptor.key
                        && matches!(descriptor.kind, Kind::Status { .. })
                        && matches!(r.descriptor.kind, Kind::Status { .. })
                })
            });
            let previous_native_height =
                if matches!(descriptor.kind, Kind::Status { .. }) {
                    previous_heights.get(&&descriptor.key).copied()
                } else {
                    None
                };
            let height = measured
                .or(previous_status)
                .map(|m| m.height)
                .or(previous_native_height)
                .unwrap_or_else(|| runtime::section_height(state));
            let section = Section {
                descriptor,
                top,
                height,
                measured: measured.is_some(),
            };
            top += height + 30.0 * scale;
            section
        })
        .collect()
}
pub fn width(state: &State) -> f32 {
    runtime::controller(state)
        .measurements
        .as_ref()
        .map_or(state.window_size.width, |m| m.width)
}

/// Preserve a visible ready row at the same viewport coordinate. Prefer the
/// active visible row, then the first intersecting ready row; never anchor a row
/// that is itself changing from status to carousel. At entry, keep the top.
pub fn anchored_scroll(
    old: &[Section],
    new: &[Section],
    active: Option<&super::super::views::virtual_carousel::types::CarouselKey>,
    scroll: f32,
    viewport: f32,
) -> f32 {
    let visible = scroll..scroll + viewport.max(1.0);
    let survives = |row: &&Section| {
        row.intersects(&visible)
            && new
                .iter()
                .any(|next| same_anchor(&next.descriptor, &row.descriptor))
    };
    let anchor = old
        .iter()
        .filter(survives)
        .find(|row| active == Some(&row.descriptor.key.carousel))
        .or_else(|| {
            old.iter()
                .filter(|r| matches!(r.descriptor.kind, Kind::Carousel { .. }))
                .find(survives)
        });
    anchor
        .and_then(|row| {
            new.iter()
                .find(|next| same_anchor(&next.descriptor, &row.descriptor))
                .map(|next| (scroll + next.top - row.top).max(0.0))
        })
        .unwrap_or(scroll)
}

pub fn valid(state: &State, report: &Report) -> bool {
    let home = runtime::controller(state);
    let specs = runtime::specs(state);
    let current = sections(state, &specs, report.width);
    let visible = current
        .iter()
        .filter(|row| row.intersects(&runtime::vertical(state)))
        .count();
    let descriptors = current
        .iter()
        .map(|row| (&row.descriptor.key, &row.descriptor))
        .collect::<std::collections::HashMap<_, _>>();
    let mut seen = std::collections::HashSet::new();
    runtime::active(state)
        && runtime::has_current_authority_for_layout(state)
        && report.visit == home.rows.visit()
        && report.generation == home.rows.generation()
        && report.width.is_finite()
        && report.width > 0.0
        && report.content_width.is_finite()
        && report.content_width > 0.0
        && report.text_size.0.is_finite()
        && report.text_size.0 > 0.0
        && report.font_version == font_version()
        && report.scale == state.domains.ui.state.scaled_layout.scale
        && report.title_size == state.domains.ui.state.size_provider.font.title
        && report.subtitle_size
            == state.domains.ui.state.size_provider.font.subtitle
        && report.row_height == state.domains.ui.state.scaled_layout.row_height
        && report.rows.len()
            <= visible
                .saturating_add(MAX_NEW_MEASUREMENTS)
                .min(specs.len())
        && report.rows.iter().all(|row| {
            seen.insert(&row.descriptor.key)
                && descriptors
                    .get(&&row.descriptor.key)
                    .is_some_and(|descriptor| *descriptor == &row.descriptor)
                && row.height.is_finite()
                && row.height > 0.0
        })
}

/// Native content templates are reusable, but every incoming observation is
/// admitted only for its captured row/query, visit and generation. The fixed
/// title/status vocabulary keeps this cache small even with many libraries.
pub const MAX_NEW_MEASUREMENTS: usize = super::demand::MAX_WINDOWS;
pub const MAX_MEASUREMENT_CACHE: usize = 64;
/// Only a bounded representative of each missing native content template is
/// constructed offscreen. Every visible row is still rendered normally.
pub fn representatives(
    sections: &[Section],
    viewport: &std::ops::Range<f32>,
) -> Vec<usize> {
    let mut covered = sections
        .iter()
        .filter(|row| row.intersects(viewport))
        .map(|row| (row.descriptor.title, row.descriptor.kind))
        .collect::<std::collections::HashSet<_>>();
    let mut selected = Vec::new();
    for (index, section) in sections.iter().enumerate() {
        if !section.measured
            && !section.intersects(viewport)
            && covered
                .insert((section.descriptor.title, section.descriptor.kind))
        {
            selected.push(index);
            if selected.len() == MAX_NEW_MEASUREMENTS {
                break;
            }
        }
    }
    selected
}
/// Observe every normally constructed visible row, plus bounded offscreen
/// representatives. Native observation has no eight-row or 64-row viewport cap.
pub fn constructed_sections(
    sections: &[Section],
    viewport: &std::ops::Range<f32>,
) -> Vec<usize> {
    let extra = representatives(sections, viewport);
    sections
        .iter()
        .enumerate()
        .filter(|(index, row)| {
            row.intersects(viewport) || extra.contains(index)
        })
        .map(|(index, _)| index)
        .collect()
}

pub fn font_version() -> iced_wgpu::graphics::text::Version {
    iced_wgpu::graphics::text::font_system()
        .read()
        .expect("native font system")
        .version()
}
/// Active-rail changes affect native extent, but preserve the same ready body
/// for scrolling. Status-to-carousel transitions remain different anchors.
fn same_anchor(a: &Descriptor, b: &Descriptor) -> bool {
    a.key == b.key
        && a.title == b.title
        && (a.kind == b.kind
            || matches!(
                (a.kind, b.kind),
                (Kind::Carousel { .. }, Kind::Carousel { .. })
            ))
}
pub fn same_template(a: &Descriptor, b: &Descriptor) -> bool {
    a.title == b.title && a.kind == b.kind
}
pub fn merge(previous: Option<Report>, mut report: Report) -> Report {
    // All constructed visible extents were observed before compacting the
    // report into the bounded cache of geometry-identical native templates.
    let observed = std::mem::take(&mut report.rows);
    for row in observed {
        if report.rows.len() < MAX_MEASUREMENT_CACHE
            && !report
                .rows
                .iter()
                .any(|old| same_template(&old.descriptor, &row.descriptor))
        {
            report.rows.push(row);
        }
    }
    if let Some(previous) = previous.filter(|old| {
        old.visit == report.visit
            && old.width == report.width
            && old.content_width == report.content_width
            && old.scale == report.scale
            && old.title_size == report.title_size
            && old.subtitle_size == report.subtitle_size
            && old.row_height == report.row_height
            && old.font == report.font
            && old.font_version == report.font_version
            && old.text_size == report.text_size
    }) {
        for row in previous.rows {
            if report.rows.len() == MAX_MEASUREMENT_CACHE {
                break;
            }
            if !report
                .rows
                .iter()
                .any(|new| same_template(&new.descriptor, &row.descriptor))
            {
                report.rows.push(row);
            }
        }
    }
    report
}

/// Wrap the column itself: its native child nodes include actual wrapped text,
/// default button padding and populated carousel layout, with no extra node.
pub fn observe<'a>(
    state: &State,
    width: f32,
    measured: Vec<(usize, Descriptor)>,
    inner: Element<'a, UiMessage>,
) -> Element<'a, UiMessage> {
    Element::new(Measurements {
        inner,
        measured,
        context: Report {
            visit: runtime::controller(state).rows.visit(),
            generation: runtime::controller(state).rows.generation(),
            width,
            content_width: 0.0,
            scale: state.domains.ui.state.scaled_layout.scale,
            title_size: state.domains.ui.state.size_provider.font.title,
            subtitle_size: state.domains.ui.state.size_provider.font.subtitle,
            row_height: state.domains.ui.state.scaled_layout.row_height,
            font: iced::Font::default(),
            font_version: Default::default(),
            text_size: iced::Pixels(0.0),
            rows: Vec::new(),
        },
    })
}
fn observe_children(
    measured: &[(usize, Descriptor)],
    children: &[layout::Node],
) -> Vec<MeasuredRow> {
    measured
        .iter()
        .filter_map(|(index, descriptor)| {
            children.get(*index).map(|child| MeasuredRow {
                descriptor: descriptor.clone(),
                height: child.bounds().height,
            })
        })
        .collect()
}
struct Measurements<'a> {
    inner: Element<'a, UiMessage>,
    measured: Vec<(usize, Descriptor)>,
    context: Report,
}
#[derive(Default)]
struct Observation {
    laid_out: Option<Report>,
    published: Option<Report>,
}
impl Widget<UiMessage, Theme, Renderer> for Measurements<'_> {
    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<Observation>()
    }
    fn state(&self) -> tree::State {
        tree::State::new(Observation::default())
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
        let mut report = self.context.clone();
        use iced::advanced::text::Renderer as _;
        report.content_width = node.bounds().width;
        report.font_version = font_version();
        report.font = renderer.default_font();
        report.text_size = renderer.default_size();
        report.rows = observe_children(&self.measured, node.children());
        tree.state.downcast_mut::<Observation>().laid_out = Some(report);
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
        if matches!(
            event,
            Event::Window(iced::window::Event::RedrawRequested(_))
        ) {
            let observation = tree.state.downcast_mut::<Observation>();
            if observation.laid_out != observation.published {
                if let Some(report) = observation.laid_out.clone() {
                    shell.publish(
                        super::super::library_ui::LibraryUiMessage::HomeRows(
                            runtime::Message::Measured(report.clone()),
                        )
                        .into(),
                    );
                    observation.published = Some(report);
                }
            }
        }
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

#[cfg(test)]
#[path = "geometry_tests.rs"]
mod tests;
