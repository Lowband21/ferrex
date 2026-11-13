//! Shared Home section geometry for native carousel rendering and retained focus.
#[path = "geometry/channels.rs"]
mod channels;
use super::{demand::RowKey, runtime::RowSpec};
use crate::state::State;
pub use channels::observe as observe_channel_slots;
pub(super) use channels::observe_desktop;
use ferrex_core::api::types::home::HomeRowState;
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Carousel { active: bool },
    Status { label: &'static str, retry: bool },
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Descriptor {
    pub key: RowKey,
    pub title: String,
    pub kind: Kind,
}
#[derive(Debug, Clone, PartialEq)]
pub struct Section {
    pub descriptor: Descriptor,
    pub top: f32,
    pub height: f32,
}
impl Section {
    pub fn intersects(&self, viewport: &std::ops::Range<f32>) -> bool {
        self.top < viewport.end && self.top + self.height > viewport.start
    }
}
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

pub fn sections(state: &State, specs: &[RowSpec]) -> Vec<Section> {
    use crate::infra::constants::virtual_carousel::layout as vcl;
    let scale = state.domains.ui.state.scaled_layout.scale;
    let mut top = 20.0 * scale;
    specs
        .iter()
        .map(|spec| {
            let ready = spec.state == HomeRowState::Ready && spec.total > 0;
            let kind = if ready {
                Kind::Carousel {
                    active: carousel_active(
                        state,
                        &spec.key.carousel,
                        std::time::Instant::now(),
                    ),
                }
            } else {
                Kind::Status {
                    label: if spec.state == HomeRowState::Unavailable {
                        "This row is unavailable."
                    } else {
                        "Nothing here yet."
                    },
                    retry: spec.state == HomeRowState::Unavailable,
                }
            };
            let height = if ready {
                super::view::row_geometry(state, spec.kind).card_height
                    + (vcl::HEADER_HEIGHT_EST + vcl::HEADER_SCROLL_SPACING)
                        * scale
            } else if spec.kind
                == ferrex_core::api::types::home::HomeRowKind::ContinueWatching
            {
                164.0 * scale
            } else {
                104.0 * scale
            };
            let height = height
                + if super::runtime::row_info_open(state, &spec.key.query) {
                    96.0 * scale
                } else {
                    0.0
                };
            let section = Section {
                descriptor: Descriptor {
                    key: spec.key.clone(),
                    title: spec.title.clone(),
                    kind,
                },
                top,
                height,
            };
            top += height + 16.0 * scale;
            section
        })
        .collect()
}
fn same_anchor(a: &Descriptor, b: &Descriptor) -> bool {
    a.key == b.key
}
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
