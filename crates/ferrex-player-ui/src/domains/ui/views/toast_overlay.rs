//! What happened a moment ago, in the corner of the window.

use crate::{
    domains::ui::{
        feedback_ui::{ActiveToast, FeedbackMessage, ToastLevel},
        messages::UiMessage,
    },
    state::State,
};
use ferrex_player_kit::{Kit, height, notice::News, space, toast};
use iced::{
    Alignment, Element, Length, Padding,
    widget::{Column, Space, container},
};

pub fn view_toast_overlay(state: &State) -> Element<'_, UiMessage> {
    let toasts = &state.domains.ui.state.toast_manager.toasts;
    if toasts.is_empty() {
        return Space::new().width(0).height(0).into();
    }
    let kit = &state.domains.ui.state.size_provider.kit();
    let toasts = toasts.iter().map(|toast| one(kit, toast));
    let toasts = Column::with_children(toasts).spacing(kit.px(space::SMALL));
    // The header stays free.
    container(toasts)
        .width(Length::Fill)
        .height(Length::Fill)
        .padding(Padding {
            top: kit.px(height::HEADER + space::WIDE),
            ..Padding::new(kit.px(space::WIDE))
        })
        .align_x(Alignment::End)
        .align_y(Alignment::Start)
        .into()
}

fn one<'a>(kit: &Kit, active: &'a ActiveToast) -> Element<'a, UiMessage> {
    let news = match active.level {
        ToastLevel::Info => News::Plain,
        ToastLevel::Success => News::Good,
        ToastLevel::Warning => News::Attention,
        ToastLevel::Error => News::Failure,
    };
    // Pressing it closes it and sends its action.
    let follow = active.action.is_some();
    toast(kit, news, active.message.as_str())
        .on_press_maybe(
            follow.then(|| FeedbackMessage::ActivateToast(active.id).into()),
        )
        .on_close(FeedbackMessage::DismissToast(active.id).into())
        .into()
}
