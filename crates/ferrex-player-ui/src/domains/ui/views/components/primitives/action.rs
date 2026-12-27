//! Stateless action composition. Callers own stable identity, focus and messages.
use super::{ControlRole, ControlState, ControlStyle};
use crate::{
    common::ui_utils::icon_text_with_size, infra::design_tokens::SizeProvider,
};
use ferrex_player_kit::Icon;
use iced::{
    Alignment, Element,
    widget::{button, row, text},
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
