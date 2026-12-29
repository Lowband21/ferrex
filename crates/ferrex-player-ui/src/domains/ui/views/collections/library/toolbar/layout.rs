//! Which controls have room in the one row, and where the keyboard goes when
//! one of them has to leave it.
use super::controls::{MODES, QUERY};
use crate::domains::ui::views::library_surface::ViewMode;
use ferrex_player_kit::{Kit, Type, space};
use iced::{Size, widget::Id};

/// The room in units that the title of the collection keeps.
const TITLE: f32 = 140.0;

/// The words in the row that change. They decide how wide it gets.
#[derive(Clone, Copy)]
pub(super) struct Words {
    pub(super) editing: bool,
    pub(super) review: bool,
    /// On the action that goes on with the work, and what is left of them in
    /// a narrow row.
    pub(super) lead: [&'static str; 2],
    pub(super) order: &'static str,
    pub(super) mode: &'static str,
}

/// The words on an action have the same weight and size in the kit.
fn wide(kit: &Kit, word: &str) -> f32 {
    use iced::advanced::text::{Paragraph as _, Shaping, Text, Wrapping};
    let (size, line) = kit.type_size(Type::Body);
    iced::advanced::graphics::text::Paragraph::with_text(Text {
        content: word,
        bounds: Size::INFINITE,
        size: size.into(),
        line_height: iced::widget::text::LineHeight::Absolute(line.into()),
        font: Kit::font(iced::font::Weight::Medium),
        align_x: Default::default(),
        align_y: iced::alignment::Vertical::Top,
        shaping: Shaping::Advanced,
        wrapping: Wrapping::None,
    })
    .min_bounds()
    .width
    .ceil()
}

/// What has room in the row.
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
    /// Whether there is a menu for the rest.
    pub(super) fn more(self, editing: bool) -> bool {
        editing || !self.details || !self.mode || !self.sort || !self.filters
    }

    /// How wide the controls get, with the gap before each of them.
    pub(super) fn width(self, kit: &Kit, words: &Words) -> f32 {
        let sign = kit.px(17.0);
        let only_sign = sign + 2.0 * kit.px(9.0);
        // Only the leading action has a ground, and more room on it.
        let lead = |word| wide(kit, word) + 2.0 * kit.px(16.0);
        let bare = |word| wide(kit, word) + 2.0 * kit.px(10.0);
        let signed = |word| bare(word) + sign + kit.px(space::SMALL);
        let mut widths = Vec::new();
        if self.query_inline {
            widths.push(kit.px(QUERY));
        } else if self.query {
            widths.push(only_sign);
        }
        if self.filters {
            widths.push(signed("Filters"));
        }
        if self.sort {
            widths.push(signed(words.order));
        }
        if self.mode && self.pair {
            let around = sign + kit.px(10.0) + 2.0 * kit.px(space::EDGE) + 1.0;
            let cells = MODES.map(|(_, _, word, _)| wide(kit, word) + around);
            widths.push(cells.iter().sum());
        } else if self.mode {
            widths.push(signed(words.mode));
        }
        if self.more(words.editing) {
            widths.push(match (self.compact, words.editing) {
                (true, _) => only_sign,
                (_, true) => bare("Actions"),
                (_, false) => bare("More"),
            });
        }
        let [long, short] = words.lead;
        widths.extend(match (words.editing, self.compact) {
            (true, true) => vec![only_sign, lead(short)],
            (true, false) => vec![bare("Cancel"), lead(long)],
            (false, true) => vec![only_sign],
            (false, false) => vec![signed(long)],
        });
        if self.details {
            widths.push(signed("Details"));
        }
        if words.review {
            widths.push(only_sign);
        }
        let gaps = widths.len() as f32 * kit.px(space::SMALL);
        widths.iter().sum::<f32>() + gaps
    }
}

/// Takes one control after the other out of the row, until its title has
/// room. The menu at its end has everything that is not in the row.
pub(super) fn fit(kit: &Kit, width: f32, words: &Words) -> Fit {
    let mut fit = Fit {
        query_inline: true,
        query: true,
        pair: true,
        details: true,
        mode: true,
        sort: true,
        filters: true,
        compact: false,
    };
    let steps: [fn(&mut Fit); 7] = [
        |fit| fit.query_inline = false,
        |fit| fit.pair = false,
        |fit| fit.details = false,
        |fit| fit.mode = false,
        |fit| fit.sort = false,
        |fit| fit.filters = false,
        |fit| fit.compact = true,
    ];
    for step in steps {
        if fit.width(kit, words) + kit.px(TITLE) <= width {
            break;
        }
        step(&mut fit);
    }
    fit.query = !(fit.compact && words.editing);
    fit
}

/// Where the keyboard goes when its control left the row.
pub(super) fn toolbar_focus_fallback(
    old: &Id,
    plan: Fit,
    editing: bool,
    mode: ViewMode,
) -> Option<Id> {
    let was = |ids: &[&'static str]| ids.iter().any(|id| old == &Id::new(id));
    let overflow = if editing {
        "collection-toolbar-actions"
    } else if plan.more(false) {
        "collection-toolbar-more"
    } else {
        "collection-toolbar-details"
    };
    let query = ["collection-title-filter", "collection-toolbar-query"];
    let modes = [
        "collection-toolbar-wide",
        "collection-toolbar-posters",
        "collection-toolbar-mode",
    ];
    let target = if was(&query) {
        match (plan.query_inline, plan.query) {
            (true, _) => "collection-title-filter",
            (_, true) => "collection-toolbar-query",
            _ => "collection-toolbar-actions",
        }
    } else if was(&modes) {
        match (plan.mode, plan.pair, mode) {
            (true, false, _) => "collection-toolbar-mode",
            (true, true, ViewMode::Wide) => "collection-toolbar-wide",
            (true, true, ViewMode::Posters) => "collection-toolbar-posters",
            (false, ..) => overflow,
        }
    } else {
        overflow
    };
    Some(Id::new(target))
}
