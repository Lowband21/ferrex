//! The workbench: sections on the left, a list, the work, and details of what
//! is selected on the right, with seams between them.
//!
//! What it does with little room follows from the window alone, see [`Room`].

use crate::action::{Action, Setting, action};
use crate::arrange::{ends, keyed};
use crate::bar::ending;
use crate::focus::{Walk, arrows};
use crate::label::{icon, label};
use crate::paint::{Mark, Paint, Side};
use crate::press::press;
use crate::scroll::scroll;
use crate::seam::{Change, Pane, Panes, Seam, split};
use crate::surface::{rule, surface};
use crate::tip::{Place, tip};
use crate::tokens::{Ink, Kit, Type, height, space, tone};
use iced::advanced::text::IntoFragment;
use iced::advanced::widget::Id;
use iced::widget::{Column, Row, Space};
use iced::{Alignment, Element, Length, Padding, Size};
use lucide_icons::Icon;
use std::borrow::Cow;

/// The seam of the section rail. It collapses to its signs.
pub const RAIL: Seam = Seam::units("rail", 196.0)
    .min(160.0)
    .max(300.0)
    .collapses_to(SIGNS_WIDTH);
/// The seam of the strip along the bottom. It starts collapsed to its bar.
pub const STRIP: Seam = Seam::units("strip", 260.0)
    .min(120.0)
    .rest(240.0)
    .collapses_to(height::FOOT)
    .starts_collapsed();

/// The seam between a list and the work below it, in a window too narrow for
/// both side by side.
const STACKED: Seam = Seam::share("stacked.list", 0.36).min(110.0).rest(180.0);

/// The rail in a narrow window, where it cannot be made wider.
const SIGNS: Seam = Seam::units("rail.signs", SIGNS_WIDTH)
    .min(SIGNS_WIDTH)
    .max(SIGNS_WIDTH);

/// The width of the rail while it shows only signs, in units.
const SIGNS_WIDTH: f32 = 56.0;
/// What the work keeps, in units.
const MAIN: f32 = 320.0;
const LIST: f32 = 262.0;
const LIST_MIN: f32 = 200.0;
const INSPECTOR: f32 = 334.0;
const INSPECTOR_MIN: f32 = 260.0;

/// The seam of a page's list. The key names the page, such as
/// `"libraries.list"`.
pub const fn list_seam(key: &'static str) -> Seam {
    Seam::units(key, LIST)
        .min(LIST_MIN)
        .max(480.0)
        .rest(MAIN)
        .collapses_to(0.0)
}

/// The seam of a page's inspector, such as `"libraries.inspector"`. Whoever
/// pushes it shut closes the details.
pub const fn inspector_seam(key: &'static str) -> Seam {
    companion_seam(key).closes()
}

/// The seam of an inspector that always has something to show. It collapses
/// instead, and opens again at its seam.
pub const fn companion_seam(key: &'static str) -> Seam {
    Seam::units(key, INSPECTOR)
        .min(INSPECTOR_MIN)
        .max(620.0)
        .rest(MAIN)
        .collapses_to(0.0)
}

/// What a window has room for. Larger text needs a larger window for the
/// same, so all limits are in units at 100% text scale.
///
/// | Width in units | |
/// | --- | --- |
/// | 1000 and more | everything side by side |
/// | below 1000 | the inspector becomes a sheet over the work |
/// | below 760 | the rail shows only its signs |
/// | below 560 | the list lies above the work |
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Room {
    /// The window in units.
    pub units: Size,
    /// The inspector opens as a sheet over the work.
    pub sheet: bool,
    /// The rail shows only its signs.
    pub signs: bool,
    /// The list lies above the work instead of beside it.
    pub stacked: bool,
}

impl Room {
    /// What a window of a size in logical pixels has room for.
    pub fn new(kit: &Kit, window: Size) -> Self {
        let units =
            Size::new(window.width / kit.scale(), window.height / kit.scale());
        Self {
            units,
            sheet: units.width < 1000.0,
            signs: units.width < 760.0,
            stacked: units.width < 560.0,
        }
    }
}

/// Puts a page together.
///
/// `page` names it, so that another page starts at its top and not where this
/// one was left. `panes` holds the sizes the user chose and `on_change` reports
/// new ones; the app passes them to [`Panes::apply`].
pub fn workbench<'a, Message, F>(
    kit: &Kit,
    room: Room,
    panes: &'a Panes,
    on_change: F,
    page: impl Into<String>,
    main: impl Into<Element<'a, Message>>,
) -> Workbench<'a, Message, F>
where
    Message: Clone + 'static,
    F: Fn(Change) -> Message + Clone + 'a,
{
    Workbench {
        kit: *kit,
        room,
        panes,
        on_change,
        page: page.into(),
        header: None,
        rail: None,
        list: None,
        main: main.into(),
        inspector: None,
        on_escape: None,
        strip: None,
    }
}

/// See [`workbench`].
pub struct Workbench<'a, Message, F> {
    kit: Kit,
    room: Room,
    panes: &'a Panes,
    on_change: F,
    page: String,
    header: Option<Element<'a, Message>>,
    rail: Option<Rail<'a, Message>>,
    list: Option<(Seam, Element<'a, Message>)>,
    main: Element<'a, Message>,
    inspector: Option<Inspector<'a, Message>>,
    on_escape: Option<Message>,
    strip: Option<(Element<'a, Message>, Element<'a, Message>)>,
}

struct Inspector<'a, Message> {
    seam: Seam,
    content: Element<'a, Message>,
    on_close: Message,
}

impl<Message, F> std::fmt::Debug for Workbench<'_, Message, F> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Workbench")
            .field("room", &self.room)
            .finish_non_exhaustive()
    }
}

impl<'a, Message, F> Workbench<'a, Message, F> {
    /// The cells along the top, see [`header`](crate::bar::header).
    #[must_use]
    pub fn header(self, header: impl Into<Element<'a, Message>>) -> Self {
        Self {
            header: Some(header.into()),
            ..self
        }
    }

    /// The sections on the left.
    #[must_use]
    pub fn rail(self, rail: Rail<'a, Message>) -> Self {
        Self {
            rail: Some(rail),
            ..self
        }
    }

    /// The list of the page, with its [`list_seam`].
    #[must_use]
    pub fn list(
        self,
        seam: Seam,
        list: impl Into<Element<'a, Message>>,
    ) -> Self {
        Self {
            list: Some((seam, list.into())),
            ..self
        }
    }

    /// The details of what is selected, with their [`inspector_seam`].
    ///
    /// Leave them out while nothing is selected. `on_close` should clear the
    /// selection: in a narrow window the details lie over the work, and Escape
    /// or a button takes them away. See also [`Self::on_escape`].
    #[must_use]
    pub fn inspector(
        self,
        seam: Seam,
        content: impl Into<Element<'a, Message>>,
        on_close: Message,
    ) -> Self {
        Self {
            inspector: Some(Inspector {
                seam,
                content: content.into(),
                on_close,
            }),
            ..self
        }
    }

    /// What Escape says while the details lie over the work, if that is not
    /// the same as their button. Somebody may be writing there, and a key
    /// must not throw that away.
    #[must_use]
    pub fn on_escape(self, message: Message) -> Self {
        Self {
            on_escape: Some(message),
            ..self
        }
    }

    /// The strip along the bottom: a [`foot`](crate::bar::foot) that is always
    /// there, and what it pulls up. Open and close it with [`Panes::toggle`]
    /// on [`STRIP`].
    #[must_use]
    pub fn strip(
        self,
        foot: impl Into<Element<'a, Message>>,
        content: impl Into<Element<'a, Message>>,
    ) -> Self {
        Self {
            strip: Some((foot.into(), content.into())),
            ..self
        }
    }
}

impl<'a, Message, F> From<Workbench<'a, Message, F>> for Element<'a, Message>
where
    Message: Clone + 'static,
    F: Fn(Change) -> Message + Clone + 'a,
{
    fn from(bench: Workbench<'a, Message, F>) -> Self {
        let Workbench {
            kit,
            room,
            panes,
            on_change,
            page,
            header,
            rail,
            list,
            main,
            inspector,
            on_escape,
            strip,
        } = bench;
        let nothing = || Element::from(Space::new());

        // This split is always there, if only for one pane. Otherwise the work
        // would lose its place when an inspector opens beside it.
        let mut rest = MAIN;
        let with_details = match inspector {
            None => {
                let seam = inspector_seam("");
                split(&kit, seam, panes, main, nothing()).alone(true)
            }
            Some(Inspector {
                seam,
                content,
                on_close,
            }) => {
                let close =
                    room.sheet.then(|| sheet_bar(&kit, on_close.clone()));
                let content = Column::new()
                    .push(close.unwrap_or_else(nothing))
                    .push(content);
                let content =
                    surface(Paint::fill(tone::raised()), content).fill();
                let split = split(&kit, seam, panes, main, content)
                    .second()
                    .raised()
                    .on_change(on_change.clone());
                if room.sheet {
                    let width = sheet_width(&kit, room, seam, panes);
                    split.sheet(width, on_escape.unwrap_or(on_close))
                } else {
                    rest += INSPECTOR_MIN + 7.0;
                    split
                }
            }
        };
        let with_list: Element<'a, Message> = match list {
            None => with_details.into(),
            Some((_, list)) if room.stacked => {
                split(&kit, STACKED, panes, list, with_details)
                    .down()
                    .on_change(on_change.clone())
                    .into()
            }
            Some((seam, list)) => {
                let seam = seam.rest(rest);
                rest += LIST_MIN + 7.0;
                split(&kit, seam, panes, list, with_details)
                    .on_change(on_change.clone())
                    .into()
            }
        };
        let work = keyed(page, with_list);
        let work: Element<'a, Message> = match rail {
            None => work,
            Some(rail) if room.signs => {
                split(&kit, SIGNS, panes, rail.view(true), work)
                    .slim()
                    .into()
            }
            Some(rail) => {
                let signs = panes.is_collapsed(&RAIL);
                let seam = RAIL.rest(rest);
                split(&kit, seam, panes, rail.view(signs), work)
                    .on_change(on_change.clone())
                    .into()
            }
        };
        let work = match strip {
            None => work,
            Some((foot, content)) => {
                let content = surface(
                    Paint::fill(tone::canvas()).edge(Side::Top, tone::seam()),
                    content,
                )
                .fill()
                .padding(Padding::ZERO.top(1.0));
                let strip = Column::new().push(foot).push(content);
                split(&kit, STRIP, panes, work, strip)
                    .down()
                    .second()
                    .slim()
                    .on_change(on_change)
                    .into()
            }
        };
        let page = Column::new().push(header).push(work);
        surface(Paint::fill(tone::canvas()), page).fill().into()
    }
}

/// How wide the inspector lies over the work, in logical pixels. Something of
/// the work stays visible beside it, so that nobody wonders where it went.
///
/// Only a page that puts a [`split`] of its own around its work needs this.
pub fn sheet_width(kit: &Kit, room: Room, seam: Seam, panes: &Panes) -> f32 {
    let open = panes.get(&seam).map(|pane| Pane {
        collapsed: false,
        ..pane
    });
    let (width, _) = seam.fit(open, f32::INFINITY, kit.scale());
    let beside = kit.px(room.units.width - SIGNS_WIDTH - 48.0);
    width.min(beside).max(kit.px(220.0))
}

/// The bar on a sheet, with the way back to the work below it.
fn sheet_bar<'a, Message: Clone + 'static>(
    kit: &Kit,
    on_close: Message,
) -> Element<'a, Message> {
    let title = label(kit, "Details").size(Type::Small).ink(Ink::Dim);
    let lead = surface(Paint::none(), title)
        .padding(Padding::ZERO.left(kit.px(space::EDGE)));
    let close: Action<'a, Message> =
        action(kit, "Close").icon(Icon::X).on_press(on_close);
    let line =
        ends(lead, ending(vec![close], Setting::Bar)).height(Length::Fill);
    surface(Paint::fill(tone::track()), line)
        .width(Length::Fill)
        .height(kit.px(height::CONTROL))
        .padding(Padding::ZERO.bottom(1.0))
        .edge(Side::Bottom, tone::seam_strong())
        .into()
}

/// An entry of a menu on the left, such as the [`rail`]: a sign and a name,
/// and beside them how much is going on there or that something needs
/// attention.
#[derive(Debug, Clone)]
pub struct Section<'a, Message> {
    icon: Icon,
    name: Cow<'a, str>,
    count: Option<u64>,
    attention: bool,
    selected: bool,
    id: Option<Id>,
    on_press: Message,
}

/// A section with a sign, a name and the message that leads there.
///
/// Hand it to [`Rail::group`], or draw it alone with [`Section::view`].
pub fn section<'a, Message>(
    icon: Icon,
    name: impl IntoFragment<'a>,
    on_press: Message,
) -> Section<'a, Message> {
    Section {
        icon,
        name: name.into_fragment(),
        count: None,
        attention: false,
        selected: false,
        id: None,
        on_press,
    }
}

impl<Message> Section<'_, Message> {
    /// Marks it as the one that is open.
    #[must_use]
    pub fn selected(self, selected: bool) -> Self {
        Self { selected, ..self }
    }

    /// Shows how much is going on there.
    #[must_use]
    pub fn count(self, count: u64) -> Self {
        Self {
            count: Some(count),
            ..self
        }
    }

    /// Shows whether something there needs attention. With a count, the sign
    /// stands before it.
    #[must_use]
    pub fn attention(self, needed: bool) -> Self {
        Self {
            attention: needed,
            ..self
        }
    }

    /// Names it, so that the keyboard can be sent here. Without it the name
    /// is `section:` and the word on it.
    #[must_use]
    pub fn id(self, id: impl Into<Id>) -> Self {
        Self {
            id: Some(id.into()),
            ..self
        }
    }
}

/// The sections of the console in named groups. The arrow keys walk through
/// it.
pub fn rail<'a, Message>(kit: &Kit) -> Rail<'a, Message> {
    Rail {
        kit: *kit,
        groups: Vec::new(),
    }
}

/// See [`rail`].
pub struct Rail<'a, Message> {
    kit: Kit,
    groups: Vec<(Cow<'a, str>, Vec<Section<'a, Message>>)>,
}

crate::opaque_debug!(Rail);

impl<'a, Message> Rail<'a, Message> {
    /// Adds a group of sections.
    #[must_use]
    pub fn group(
        mut self,
        name: impl IntoFragment<'a>,
        sections: impl IntoIterator<Item = Section<'a, Message>>,
    ) -> Self {
        let sections = sections.into_iter().collect();
        self.groups.push((name.into_fragment(), sections));
        self
    }
}

impl<'a, Message: Clone + 'static> Rail<'a, Message> {
    /// The rail with names, or only with its signs.
    pub fn view(self, signs: bool) -> Element<'a, Message> {
        let kit = self.kit;
        let mut sections = Column::new().width(Length::Fill);
        for (index, (name, group)) in self.groups.into_iter().enumerate() {
            if signs {
                if index > 0 {
                    let line = surface(Paint::none(), rule(tone::seam()))
                        .padding(kit.pad(9.0, 14.0));
                    sections = sections.push(line);
                }
            } else {
                let name =
                    label(&kit, name).size(Type::Label).ink(Ink::Dim).strong();
                let padding = Padding {
                    top: kit.px(12.0),
                    right: kit.px(space::EDGE),
                    bottom: kit.px(6.0),
                    left: kit.px(space::EDGE),
                };
                sections = sections
                    .push(surface(Paint::none(), name).padding(padding));
            }
            for section in group {
                sections = sections.push(section.view(&kit, signs));
            }
        }
        let content = surface(Paint::none(), arrows(Walk::Down, sections))
            .width(Length::Fill)
            .padding(kit.pad(10.0, 0.0));
        // The marked section reaches to the edge, so the bar lies beside it.
        let sections = scroll(&kit, content).beside();
        surface(Paint::fill(tone::track()), sections).fill().into()
    }
}

impl<'a, Message: Clone + 'static> Section<'a, Message> {
    /// The entry with its name, or with only its sign and the name as a hint.
    pub fn view(self, kit: &Kit, signs: bool) -> Element<'a, Message> {
        let kit = kit.lit(self.selected);
        let selected = self.selected;
        let sign = icon(&kit, self.icon);
        let content: Element<'a, Message> = if signs {
            const SMALL: f32 = 11.0;
            let warning = self.attention.then(|| {
                icon(&kit, Icon::TriangleAlert)
                    .size(SMALL)
                    .ink(Ink::Attention)
            });
            // As much room at the left keeps all signs below each other.
            let balance = warning.map(|_| Space::new().width(kit.px(SMALL)));
            Row::new()
                .push(balance)
                .push(sign)
                .push(warning)
                .spacing(kit.px(2.0))
                .into()
        } else {
            let name = label(&kit, self.name.clone()).fill();
            let name = if selected { name.strong() } else { name };
            let warning = self
                .attention
                .then(|| icon(&kit, Icon::TriangleAlert).ink(Ink::Attention));
            let ink = if self.attention {
                Ink::Attention
            } else {
                Ink::Dim
            };
            let count = self
                .count
                .map(|count| label(&kit, count).size(Type::Fine).ink(ink));
            let news = (self.attention || count.is_some()).then(|| {
                Row::new()
                    .push(warning)
                    .push(count)
                    .spacing(kit.px(space::TINY))
                    .align_y(Alignment::Center)
            });
            Row::new()
                .push(sign)
                .push(name)
                .push(news)
                .spacing(kit.px(space::GAP))
                .align_y(Alignment::Center)
                .into()
        };
        let id = self
            .id
            .unwrap_or_else(|| Id::from(format!("section:{}", self.name)));
        let control = press(&kit, content, move |status| {
            let fill = if status.pressed {
                Some(tone::pressed())
            } else if selected {
                Some(tone::selected())
            } else if status.hovered {
                Some(tone::hover())
            } else {
                None
            };
            let ink = if selected || status.hovered {
                Ink::Text
            } else {
                Ink::Soft
            };
            Paint {
                fill,
                mark: selected
                    .then(|| Mark::new(Side::Left, kit.px(3.0), kit.mark())),
                text: Some(kit.ink(ink)),
                ..Paint::default()
            }
        })
        .width(Length::Fill)
        .height(kit.px(height::SECTION))
        .padding(kit.pad(0.0, if signs { 0.0 } else { space::EDGE }))
        .align_x(if signs {
            Alignment::Center
        } else {
            Alignment::Start
        })
        .named(self.name.clone())
        .id(id)
        .on_press(self.on_press);
        if signs {
            tip(&kit, control, self.name).place(Place::Right).into()
        } else {
            control.into()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn little_room_changes_the_page_step_by_step() {
        let room = |width: f32, scale: f32| {
            let window = Size::new(width, 760.0);
            let room = Room::new(&Kit::new(scale), window);
            (room.sheet, room.signs, room.stacked)
        };
        assert_eq!(room(1440.0, 1.0), (false, false, false));
        assert_eq!(room(1000.0, 1.0), (false, false, false));
        assert_eq!(room(999.0, 1.0), (true, false, false));
        assert_eq!(room(759.0, 1.0), (true, true, false));
        assert_eq!(room(540.0, 1.0), (true, true, true));
        // At 150% a window of 1440 has the room of one with 960.
        assert_eq!(room(1440.0, 1.5), (true, false, false));
        assert_eq!(room(1180.0, 2.0), (true, true, false));
    }

    #[test]
    fn all_panes_keep_their_minimum_in_the_narrowest_full_window() {
        // The narrowest window with everything side by side.
        let seams = 7.0;
        let rest = MAIN + INSPECTOR_MIN + seams + LIST_MIN + seams;
        let (rail, _) = RAIL.rest(rest).fit(None, 1000.0 - seams, 1.0);
        let left = 1000.0 - seams - rail;
        let list = list_seam("list").rest(MAIN + INSPECTOR_MIN + seams);
        let (list, _) = list.fit(None, left - seams, 1.0);
        let left = left - seams - list;
        let inspector = inspector_seam("inspector");
        let (inspector, _) = inspector.fit(None, left - seams, 1.0);
        let main = left - seams - inspector;
        assert!(rail >= 160.0 && list >= LIST_MIN);
        assert!(inspector >= INSPECTOR_MIN && main >= MAIN, "{main}");
    }
}
