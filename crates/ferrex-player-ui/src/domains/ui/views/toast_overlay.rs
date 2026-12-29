//! What happened a moment ago, in the corner of the window.

use crate::{
    common::messages::DomainMessage,
    domains::ui::feedback_ui::{ActiveToast, FeedbackMessage, ToastLevel},
};
use ferrex_player_kit::{Kit, notice::News, toast};
use iced::Element;

pub(crate) fn one<'a>(
    kit: &Kit,
    active: &'a ActiveToast,
    playback: bool,
) -> Element<'a, DomainMessage> {
    let send = |m: FeedbackMessage| DomainMessage::Ui(m.into());
    let news = match active.level {
        ToastLevel::Info if playback => News::Attention,
        ToastLevel::Info => News::Plain,
        ToastLevel::Success => News::Good,
        ToastLevel::Warning => News::Attention,
        ToastLevel::Error => News::Failure,
    };
    // Pressing it closes it and sends its action.
    let follow = active.action.is_some();
    let item = toast(kit, news, active.message.as_str())
        .id(format!("toast-action:{:?}", active.id))
        .close_id(format!("toast-close:{:?}", active.id))
        .on_press_maybe(
            follow.then(|| send(FeedbackMessage::ActivateToast(active.id))),
        )
        .on_close(send(FeedbackMessage::DismissToast(active.id)));
    if playback {
        item.id("ordinary-playback-again").into()
    } else {
        item.into()
    }
}
