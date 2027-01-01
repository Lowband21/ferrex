//! Rows with a line between them.

use crate::label::{icon, label};
use crate::paint::{Edges, Mark, Paint, Side};
use crate::press::{Status, press};
use crate::surface::surface;
use crate::tokens::{Ink, Kit, Type, height, space, tone};
use iced::advanced::text::IntoFragment;
use iced::advanced::widget::Id;
use iced::widget::{Column, Row, column};
use iced::{Alignment, Element, Length, Padding};
use lucide_icons::Icon;
use std::borrow::Cow;

/// A row around any content, with a line above it.
///
/// It can be selected, pressed and show its own progress along its lower edge.
/// Text on a selected row should come from [`Kit::lit`].
pub fn ruled<'a, Message: 'a>(
    kit: &Kit,
    content: impl Into<Element<'a, Message>>,
) -> Ruled<'a, Message> {
    Ruled {
        kit: *kit,
        content: content.into(),
        height: height::ROW,
        fills: false,
        measured: false,
        padding: None,
        selected: false,
        line: Some(tone::seam()),
        progress: None,
        track: false,
        on_press: None,
        id: None,
    }
}

/// See [`ruled`].
pub struct Ruled<'a, Message> {
    kit: Kit,
    content: Element<'a, Message>,
    height: f32,
    fills: bool,
    measured: bool,
    padding: Option<Padding>,
    selected: bool,
    line: Option<iced::Color>,
    progress: Option<f32>,
    track: bool,
    on_press: Option<Message>,
    id: Option<Id>,
}

crate::opaque_debug!(Ruled);

impl<Message> Ruled<'_, Message> {
    /// The least height it takes, in units.
    #[must_use]
    pub fn height(self, units: f32) -> Self {
        Self {
            height: units,
            ..self
        }
    }

    /// Shares the height of its panel with the other rows.
    #[must_use]
    pub fn fill(self) -> Self {
        Self {
            fills: true,
            ..self
        }
    }

    /// Keeps its content narrow enough to read, see [`space::MEASURE`]. For
    /// rows that go across a page.
    #[must_use]
    pub fn measured(self) -> Self {
        Self {
            measured: true,
            ..self
        }
    }

    /// The room between its edge and its content, in logical pixels. By
    /// default it is the edge of a panel.
    #[must_use]
    pub fn padding(self, padding: impl Into<Padding>) -> Self {
        Self {
            padding: Some(padding.into()),
            ..self
        }
    }

    /// Marks it as the one that is shown elsewhere.
    #[must_use]
    pub fn selected(self, selected: bool) -> Self {
        Self { selected, ..self }
    }

    /// Leaves the line above it out, for the first row below a bar.
    #[must_use]
    pub fn first(self) -> Self {
        Self { line: None, ..self }
    }

    /// Shows how far it has come, from 0 to 1, along its lower edge.
    #[must_use]
    pub fn progress(self, progress: Option<f32>) -> Self {
        Self { progress, ..self }
    }

    /// Shows the whole length below the progress, for rows that all have one.
    #[must_use]
    pub fn track(self) -> Self {
        Self {
            track: true,
            ..self
        }
    }

    /// Sends a message when it is pressed.
    #[must_use]
    pub fn on_press(self, message: Message) -> Self {
        self.on_press_maybe(Some(message))
    }

    /// Sends a message when it is pressed, if there is one.
    #[must_use]
    pub fn on_press_maybe(self, message: Option<Message>) -> Self {
        Self {
            on_press: message,
            ..self
        }
    }

    /// Names it, so that the keyboard can be sent here.
    #[must_use]
    pub fn id(self, id: impl Into<Id>) -> Self {
        Self {
            id: Some(id.into()),
            ..self
        }
    }
}

impl<'a, Message: Clone + 'static> From<Ruled<'a, Message>>
    for Element<'a, Message>
{
    fn from(row: Ruled<'a, Message>) -> Self {
        let kit = row.kit;
        let (selected, line) = (row.selected, row.line);
        let progress = row.progress.map(|share| {
            let mark = Mark::new(Side::Bottom, kit.px(2.0), kit.mark());
            let mark = if row.track {
                mark.track(tone::hover())
            } else {
                mark
            };
            mark.share(share)
        });
        let paint = move |status: Status| Paint {
            fill: if status.pressed {
                Some(tone::pressed())
            } else if selected {
                Some(tone::selected())
            } else if status.hovered {
                Some(tone::hover())
            } else {
                None
            },
            edges: line.map_or(Edges::NONE, |line| Edges::on(Side::Top, line)),
            mark: selected
                .then(|| Mark::new(Side::Left, kit.px(3.0), kit.mark())),
            progress,
            text: Some(kit.ink(Ink::Text)),
            ..Paint::default()
        };
        let padding = row.padding.unwrap_or_else(|| kit.pad(0.0, space::EDGE));
        let least = kit.px(row.height);
        let height = if row.fills {
            Length::Fill
        } else {
            Length::Shrink
        };
        let Some(message) = row.on_press else {
            let surface = surface(paint(Status::default()), row.content)
                .padding(padding)
                .width(Length::Fill)
                .height(height)
                .at_least(least)
                .align_y(Alignment::Center);
            return if row.measured {
                surface.measured(&kit).into()
            } else {
                surface.into()
            };
        };
        let press = press(&kit, row.content, paint)
            .padding(padding)
            .width(Length::Fill)
            .height(height)
            .at_least(least)
            .on_press(message);
        let press = if row.measured {
            press.measured()
        } else {
            press
        };
        match row.id {
            Some(id) => press.id(id).into(),
            None => press.into(),
        }
    }
}

/// A row for one thing in a list: a sign or a picture, its name, a detail
/// below, and up to two short words at the right.
pub fn entry<'a, Message: 'a>(
    kit: &Kit,
    name: impl IntoFragment<'a>,
) -> Entry<'a, Message> {
    Entry {
        kit: *kit,
        name: name.into_fragment(),
        lead: None,
        icon: None,
        detail: None,
        aside: None,
        counts: false,
        whole: false,
        selected: false,
        first: false,
        progress: None,
        height: height::ENTRY,
        on_press: None,
        id: None,
    }
}

/// See [`entry`].
pub struct Entry<'a, Message> {
    kit: Kit,
    name: Cow<'a, str>,
    lead: Option<Element<'a, Message>>,
    icon: Option<Icon>,
    detail: Option<(Cow<'a, str>, Ink)>,
    aside: Option<(Cow<'a, str>, Cow<'a, str>)>,
    counts: bool,
    whole: bool,
    selected: bool,
    first: bool,
    progress: Option<f32>,
    height: f32,
    on_press: Option<Message>,
    id: Option<Id>,
}

crate::opaque_debug!(Entry);

impl<'a, Message> Entry<'a, Message> {
    /// Puts a sign before the name.
    #[must_use]
    pub fn icon(self, icon: Icon) -> Self {
        Self {
            icon: Some(icon),
            ..self
        }
    }

    /// Puts something else before the name, such as a poster.
    #[must_use]
    pub fn lead(self, lead: impl Into<Element<'a, Message>>) -> Self {
        Self {
            lead: Some(lead.into()),
            ..self
        }
    }

    /// Adds a line below the name.
    #[must_use]
    pub fn detail(self, detail: impl IntoFragment<'a>, ink: Ink) -> Self {
        Self {
            detail: Some((detail.into_fragment(), ink)),
            ..self
        }
    }

    /// Adds a number and its unit at the right, one above the other.
    /// With no unit, the value is centered against the whole entry.
    #[must_use]
    pub fn aside(
        self,
        above: impl IntoFragment<'a>,
        below: impl IntoFragment<'a>,
    ) -> Self {
        Self {
            aside: Some((above.into_fragment(), below.into_fragment())),
            ..self
        }
    }

    /// The same for a number that matters as much as the name.
    #[must_use]
    pub fn counted(
        self,
        above: impl IntoFragment<'a>,
        below: impl IntoFragment<'a>,
    ) -> Self {
        Self {
            counts: true,
            ..self.aside(above, below)
        }
    }

    /// Shows all of its detail, on a second line if it needs one. For one that
    /// somebody has to read.
    #[must_use]
    pub fn whole(self) -> Self {
        Self {
            whole: true,
            ..self
        }
    }

    /// Marks it as the one that is shown elsewhere.
    #[must_use]
    pub fn selected(self, selected: bool) -> Self {
        Self { selected, ..self }
    }

    /// Leaves the line above it out, for the first row below a bar.
    #[must_use]
    pub fn first(self) -> Self {
        Self {
            first: true,
            ..self
        }
    }

    /// Shows how far it has come, from 0 to 1, along its lower edge.
    #[must_use]
    pub fn progress(self, progress: Option<f32>) -> Self {
        Self { progress, ..self }
    }

    /// The least height it takes, in units.
    #[must_use]
    pub fn height(self, units: f32) -> Self {
        Self {
            height: units,
            ..self
        }
    }

    /// Sends a message when it is pressed.
    #[must_use]
    pub fn on_press(self, message: Message) -> Self {
        Self {
            on_press: Some(message),
            ..self
        }
    }

    /// Names it, so that the keyboard can be sent here.
    #[must_use]
    pub fn id(self, id: impl Into<Id>) -> Self {
        Self {
            id: Some(id.into()),
            ..self
        }
    }
}

impl<'a, Message: Clone + 'static> From<Entry<'a, Message>>
    for Element<'a, Message>
{
    fn from(entry: Entry<'a, Message>) -> Self {
        let kit = entry.kit.lit(entry.selected);
        let lines = if entry.whole { 2 } else { 1 };
        let detail = entry.detail.map(|(detail, ink)| {
            let detail = label(&kit, detail).size(Type::Small).ink(ink);
            detail.lines(lines).fill()
        });
        let words = Column::new()
            .push(label(&kit, entry.name).strong().fill())
            .push(detail)
            .width(Length::Fill);
        // However many lines it takes, they keep off the lines around it.
        let air = if entry.whole { space::SMALL } else { 0.0 };
        let words = words.padding(kit.pad(air, 0.0));
        let aside = entry.aside.map(|(above, below)| {
            let above = label(&kit, above).size(Type::Small);
            let above = if entry.counts {
                above.strong().ink(Ink::Text)
            } else {
                above.ink(Ink::Dim)
            };
            let unit = (!below.is_empty())
                .then(|| label(&kit, below).size(Type::Small).ink(Ink::Dim));
            column![above].push(unit).align_x(Alignment::End)
        });
        let sign = entry.icon.map(|sign| icon(&kit, sign).ink(Ink::Dim));
        let content = Row::new()
            .push(entry.lead)
            .push(sign)
            .push(words)
            .push(aside)
            .spacing(kit.px(14.0))
            .align_y(Alignment::Center);
        let row = ruled(&kit, content)
            .measured()
            .height(entry.height)
            .selected(entry.selected)
            .progress(entry.progress)
            .on_press_maybe(entry.on_press);
        let row = if entry.first { row.first() } else { row };
        match entry.id {
            Some(id) => row.id(id).into(),
            None => row.into(),
        }
    }
}

/// Names and values below each other, for the details of one thing. A long
/// value, such as a command, goes on below its beginning.
pub fn facts<'a, Message: 'a>(
    kit: &Kit,
    facts: impl IntoIterator<Item = (&'a str, Cow<'a, str>)>,
) -> Element<'a, Message> {
    let rows = facts.into_iter().map(|(name, value)| {
        let value = label(kit, value).size(Type::Small).ink(Ink::Soft);
        Row::new()
            .push(
                label(kit, name)
                    .size(Type::Small)
                    .ink(Ink::Dim)
                    .width(kit.px(84.0)),
            )
            .push(value.lines(3).fill())
            .spacing(kit.px(space::GAP))
            .into()
    });
    Column::with_children(rows).spacing(kit.px(5.0)).into()
}
