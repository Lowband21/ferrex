//! Native measurements, single-row priorities and responsive focus fallback.
use crate::domains::ui::views::library_surface::ViewMode;
use iced::Size;

/// Measure with the renderer's native font system and shaping, at user scale.
/// This is called by responsive layout, never from a window-width breakpoint.
fn text_width(label: &str, size: f32) -> f32 {
    use iced::advanced::text::{Paragraph as _, Shaping, Text, Wrapping};
    iced::advanced::graphics::text::Paragraph::with_text(Text {
        content: label,
        bounds: Size::new(f32::INFINITY, f32::INFINITY),
        size: size.into(),
        line_height: Default::default(),
        font: iced::Font::with_name("Inter"),
        align_x: Default::default(),
        align_y: iced::alignment::Vertical::Top,
        shaping: Shaping::Advanced,
        wrapping: Wrapping::None,
    })
    .min_bounds()
    .width
    .ceil()
}
pub(super) fn elide(label: &str, width: f32, size: f32) -> String {
    if text_width(label, size) <= width {
        return label.into();
    }
    let chars: Vec<_> = label.chars().collect();
    let (mut low, mut high) = (0, chars.len());
    while low < high {
        let mid = (low + high).div_ceil(2);
        let candidate = format!("{}…", chars[..mid].iter().collect::<String>());
        if text_width(&candidate, size) <= width {
            low = mid;
        } else {
            high = mid - 1;
        }
    }
    format!("{}…", chars[..low].iter().collect::<String>())
}

#[derive(Clone, Copy)]
pub(super) struct Fit {
    pub(super) query_inline: bool,
    pub(super) query: bool,
    pub(super) pair: bool,
    pub(super) details: bool,
    pub(super) mode: bool,
    pub(super) sort: bool,
    pub(super) filters: bool,
    pub(super) compact: bool,
}
impl Fit {
    pub(super) fn more(self, editing: bool) -> bool {
        editing || !self.details || !self.mode || !self.sort || !self.filters
    }
    pub(super) fn controls_width(
        self,
        scale: f32,
        editing: bool,
        primary: &str,
        sort: &str,
        mode: &str,
    ) -> f32 {
        let label = |s: &str, icon: bool| {
            text_width(s, 16.0 * scale)
                + (24.0 + if icon { 24.0 } else { 0.0 }) * scale
        };
        let mut widths = vec![];
        if self.query {
            widths.push(if self.query_inline {
                260.0 * scale
            } else {
                44.0 * scale
            });
        }
        if self.filters {
            widths.push(label("Filters", true));
        }
        if self.sort {
            widths.push(label(sort, true));
        }
        if self.mode {
            widths.push(if self.pair {
                label("Wide", false) + label("Posters", false) + 4.0 * scale
            } else {
                label(mode, true)
            });
        }
        if self.more(editing) {
            widths.push(if self.compact {
                44.0 * scale
            } else {
                label(if editing { "Actions" } else { "More" }, false)
            });
        }
        if editing {
            widths.push(if self.compact {
                44.0 * scale
            } else {
                label("Cancel", false)
            });
            widths.push(label(
                if self.compact {
                    if primary == "Check result" {
                        "Check"
                    } else if primary == "Save changes" {
                        "Save"
                    } else {
                        primary
                    }
                } else {
                    primary
                },
                false,
            ));
        } else {
            widths.push(if self.compact {
                44.0 * scale
            } else {
                label(primary, true)
            });
        }
        if self.details {
            widths.push(label("Details ▾", true));
        }
        widths.iter().sum::<f32>() + widths.len() as f32 * 12.0 * scale
    }
}
pub(super) fn fit(
    width: f32,
    scale: f32,
    editing: bool,
    primary: &str,
    sort: &str,
    mode: &str,
) -> Fit {
    let mut p = Fit {
        query_inline: true,
        query: true,
        pair: true,
        details: true,
        mode: true,
        sort: true,
        filters: true,
        compact: false,
    };
    for step in 0..8 {
        if p.controls_width(scale, editing, primary, sort, mode) + 100.0 * scale
            <= width
        {
            return p;
        }
        match step {
            0 => p.query_inline = false,
            1 => p.pair = false,
            2 => p.details = false,
            3 => p.mode = false,
            4 => p.sort = false,
            5 => p.filters = false,
            6 => {
                p.compact = true;
                if editing {
                    p.query = false;
                }
            }
            _ => {}
        }
    }
    p
}

/// Caller-owned mapping for a removed control; foundation retains surviving IDs.
pub(super) fn toolbar_focus_fallback(
    old: &iced::widget::Id,
    plan: Fit,
    editing: bool,
    mode: ViewMode,
) -> Option<iced::widget::Id> {
    let matches = |ids: &[&'static str]| {
        ids.iter().any(|id| old == &iced::widget::Id::new(*id))
    };
    let overflow = if editing {
        "collection-toolbar-actions"
    } else if plan.more(false) {
        "collection-toolbar-more"
    } else {
        "collection-toolbar-details"
    };
    let target =
        if matches(&["collection-title-filter", "collection-toolbar-query"]) {
            if plan.query_inline {
                "collection-title-filter"
            } else if plan.query {
                "collection-toolbar-query"
            } else {
                "collection-toolbar-actions"
            }
        } else if matches(&[
            "collection-toolbar-wide",
            "collection-toolbar-posters",
            "collection-toolbar-mode",
        ]) {
            if plan.mode && !plan.pair {
                "collection-toolbar-mode"
            } else if plan.mode && plan.pair {
                if mode == ViewMode::Wide {
                    "collection-toolbar-wide"
                } else {
                    "collection-toolbar-posters"
                }
            } else {
                overflow
            }
        } else {
            overflow
        };
    Some(iced::widget::Id::new(target))
}
