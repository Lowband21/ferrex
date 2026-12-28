//! Stateless action composition. Callers own stable identity, focus and messages.
use super::{ControlRole, ControlState, ControlStyle};
use crate::{
    common::ui_utils::icon_text_with_size,
    infra::{
        design_tokens::{SizeProvider, SurfaceTokens},
        theme::{accent, accent::focus_on_slate},
    },
};
use ferrex_player_kit::{Icon, word};
use iced::{
    Alignment, Element, Length,
    widget::{Space, button, column, container, row, stack, text},
};

/// A labelled desktop command, including its native keyboard target. Keep
/// selection, enablement and stable identity with the screen that owns it.
pub(crate) fn text_action<'a, M: Clone + 'static>(
    sizes: &SizeProvider,
    label: impl text::IntoFragment<'a>,
    id: impl Into<iced::widget::Id>,
    message: Option<M>,
    role: ControlRole,
) -> Element<'a, M> {
    let action = ferrex_player_kit::action(&sizes.kit(), label)
        .id(id)
        .on_press_maybe(message);
    match role {
        ControlRole::Primary => action.lead(),
        ControlRole::Secondary => action,
        ControlRole::Quiet => action.bare(),
    }
    .into()
}

/// A labelled command on television. A page that moves the remote itself says
/// where it is, the others wrap this in a keyboard action.
pub(crate) fn couch_button<'a, M: Clone + 'a>(
    sizes: &SizeProvider,
    label: impl text::IntoFragment<'a>,
    message: Option<M>,
    focused: bool,
) -> button::Button<'a, M> {
    let look = ControlState {
        focused,
        ..Default::default()
    };
    button(text(label).size(sizes.scale_font(24.0)))
        .padding([sizes.scale(12.0), sizes.scale(18.0)])
        .on_press_maybe(message)
        .style(ControlStyle::couch(sizes).button(ControlRole::Secondary, look))
}

/// A command on television that only helps beside what a page shows: a bare
/// word behind its sign. Only the ring around it says where the remote is, so
/// whoever draws it has to give it one. It is exactly as high as the buttons
/// of its row. The middle of a higher one would lie below theirs, and Down
/// would lead to it instead of to the next row.
pub(crate) fn couch_helper<'a, M: Clone + 'a>(
    sizes: &SizeProvider,
    sign: Icon,
    word: impl text::IntoFragment<'a>,
    size: f32,
) -> button::Button<'a, M> {
    let size = sizes.scale_font(size);
    let word = text(word).size(size).font(ControlRole::Quiet.font());
    let look = ControlState::default();
    button(
        row![icon_text_with_size(sign, size), word]
            .spacing(size * 0.4)
            .align_y(Alignment::Center),
    )
    .padding([sizes.scale(12.0), size * 0.6])
    .style(ControlStyle::couch(sizes).button(ControlRole::Quiet, look))
}

/// How wide a list on television is at most. Its middle stays near the
/// commands above it then, and what stands at the end of a row near its words.
pub(crate) const COUCH_LIST: f32 = 1000.0;

/// One entry of a list on television: what it is called, over what else there
/// is to know. The list says what belongs together, so an entry has no ground
/// of its own, except the one that is current. All entries of a list are
/// equally wide, because the remote goes to the nearest middle.
pub(crate) fn couch_entry<'a, M: Clone + 'a>(
    sizes: &SizeProvider,
    title: impl text::IntoFragment<'a>,
    detail: impl text::IntoFragment<'a>,
    message: Option<M>,
    current: bool,
) -> button::Button<'a, M> {
    let surfaces = SurfaceTokens::from_sizes(sizes);
    let soft = surfaces.secondary(word::soft());
    // One that leads nowhere still has something to say.
    let ink = match message {
        Some(_) => surfaces.primary(word::text()),
        None => soft,
    };
    let title = text(title)
        .size(sizes.scale_font(24.0))
        .font(ControlRole::Quiet.font())
        .color(ink);
    // The soft ink is too faint on the ground of the current one.
    let aside = if current { ink } else { soft };
    let detail = text(detail).size(sizes.scale_font(20.0)).color(aside);
    let look = ControlState {
        selected: current,
        ..Default::default()
    };
    button(column![title, detail].spacing(sizes.scale(4.0)))
        .width(Length::Fill)
        .padding([sizes.scale(8.0), sizes.scale(14.0)])
        .on_press_maybe(message)
        .style(ControlStyle::couch(sizes).button(ControlRole::Quiet, look))
}

/// One of several on television, of which one is shown. Under that one is the
/// line in the accent that marks it in a bar and on the side as well.
pub(crate) fn couch_choice<'a, M: 'a>(
    control: impl Into<Element<'a, M>>,
    shown: bool,
    scale: f32,
) -> Element<'a, M> {
    let control = control.into();
    if !shown {
        return control;
    }
    let line = container(Space::new())
        .width(Length::Fill)
        .height(2.0 * scale)
        .style(|_| container::Style {
            background: Some(focus_on_slate(accent()).into()),
            ..Default::default()
        });
    let line = column![Space::new().height(Length::Fill), line];
    stack![control, line].into()
}
