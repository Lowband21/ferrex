//! Stateless action composition. Callers own stable identity, focus and messages.
use super::{ControlRole, ControlState, ControlStyle};
use crate::infra::design_tokens::SizeProvider;
use iced::{
    Element,
    widget::{button, text},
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
        ControlRole::Quiet => action.quiet(),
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
