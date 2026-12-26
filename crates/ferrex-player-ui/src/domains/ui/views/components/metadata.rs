//! Read-only desktop details shared by scheduling and collection review.
//! An icon travels with its text when a narrow panel wraps. No labels are
//! elided and none of these rows creates a new keyboard or pointer target.
use ferrex_player_kit::{
    Icon, Ink, Kit, Type, icon,
    paint::{Mark, Paint, Side},
    prose, surface,
};
use iced::{
    Element, Length, Padding,
    font::Weight,
    widget::{Row, container, row, text::IntoFragment},
};

pub(crate) fn media_icon(media: ferrex_model::MediaID) -> Icon {
    use ferrex_model::MediaID;
    match media {
        MediaID::Movie(_) => Icon::Film,
        MediaID::Series(_) | MediaID::Episode(_) => Icon::Tv,
        MediaID::Season(_) => Icon::Layers,
    }
}

pub(crate) struct Fact {
    sign: Icon,
    text: String,
    ink: Ink,
}

pub(crate) fn fact(sign: Icon, value: impl Into<String>) -> Fact {
    Fact {
        sign,
        text: value.into(),
        ink: Ink::Soft,
    }
}

impl Fact {
    /// Give the defining fact of a group more weight.
    pub(crate) fn primary(self) -> Self {
        Self {
            ink: Ink::Text,
            ..self
        }
    }

    /// The selected channel, active turn or current progress.
    pub(crate) fn active(self) -> Self {
        Self {
            ink: Ink::Live,
            ..self
        }
    }
}

pub(crate) fn plain(values: impl IntoIterator<Item = Fact>) -> String {
    values
        .into_iter()
        .map(|v| v.text)
        .collect::<Vec<_>>()
        .join("  ·  ")
}

pub(crate) fn facts<'a, M: 'a>(
    kit: &Kit,
    values: impl IntoIterator<Item = Fact>,
) -> Element<'a, M> {
    let entries = values.into_iter().filter(|v| !v.text.is_empty()).map(|v| {
        let (sign, weight) = match v.ink {
            Ink::Live => (Ink::Live, Weight::Medium),
            Ink::Text => (Ink::Live, Weight::Semibold),
            _ => (Ink::Dim, Weight::Normal),
        };
        let symbol = container(icon(kit, v.sign).size(14.).ink(sign))
            .center_y(kit.type_size(Type::Body).1);
        row![
            symbol,
            prose(kit, v.text, Type::Body, v.ink).font(Kit::font(weight)),
        ]
        .spacing(kit.px(6.))
        .into()
    });
    Row::with_children(entries)
        .spacing(kit.px(17.))
        .wrap()
        .vertical_spacing(kit.px(4.))
        .into()
}

/// Keep explanations distinct from controls and warnings. Let the mark
/// follow the text's actual height, including when it wraps at larger scales.
pub(crate) fn explanation<'a, M: 'a>(
    kit: &Kit,
    words: impl IntoFragment<'a>,
) -> Element<'a, M> {
    let line = Mark::new(Side::Left, kit.px(2.).max(1.), kit.mark());
    surface(
        Paint::none().mark(Some(line)),
        prose(kit, words, Type::Body, Ink::Soft),
    )
    .padding(Padding::ZERO.left(kit.px(12.)))
    .width(Length::Fill)
    .into()
}
