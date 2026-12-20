//! Remote-first channel guide using the same authoring and playback state as desktop.
mod board;
mod controls;
mod directory;
mod follow;
mod supplement;
mod watch;

pub use crate::domains::ui::shell_ui::tenfoot::EditorTarget;
pub use follow::follow_control;
pub use watch::watch_control;

use crate::{
    common::messages::DomainMessage,
    domains::ui::{
        channels::authoring::personal::{
            Message, PresentationContext, model::Route,
        },
        shell_ui::{UiShellMessage, tenfoot},
    },
    state::State,
};
use iced::{
    Element, Length,
    widget::{column, container, scrollable},
};
pub fn view(root: &State) -> Element<'_, DomainMessage> {
    view_with_editor(root, |target| {
        tenfoot::editor_available(root, target).then(|| {
            DomainMessage::Ui(UiShellMessage::OpenDesktopEditor(target).into())
        })
    })
}

/// Composition uses Foundation's one typed editor/return controller. The
/// callback permits root composition without changing the DomainMessage view.
pub fn view_with_editor<'a>(
    root: &'a State,
    editor: impl Fn(EditorTarget) -> Option<DomainMessage> + Copy + 'a,
) -> Element<'a, DomainMessage> {
    let channels = &root.domains.ui.state.channels;
    if channels.personal_finite {
        let target = channels.selected.map(EditorTarget::FiniteChannel);
        return crate::domains::ui::channels::finite_tenfoot_view(
            root,
            target.and_then(editor),
            target.and_then(|target| {
                tenfoot::editor_blocked_reason(root, target)
            }),
        );
    }
    let state = &root.domains.ui.state.channels.personal;
    let c = PresentationContext::new(root);
    match state.presentation.route {
        Route::Directory => directory::view(state, c, editor),
        Route::Picker(_) if crate::domains::ui::channels::authoring::personal::standard::following_picker(state) => follow::picker(state,c),
        Route::Board(id) => board::view(state, c, id, editor),
        Route::WatchRecord(id) => watch::view(root, state, c, id),
        _ => container(scrollable(
            column![
                c.label("Channel editor", 36.0),
                controls::domain_action(
                    c,
                    iced::widget::Id::from("tenfoot-channel-editor"),
                    "Open Desktop editor",
                    editor(EditorTarget::RetainedChannelDraft),
                    false
                ),
                controls::action(c, "Back", Message::Back, true, false),
                controls::errors(state, c),
            ]
            .spacing(c.scale(22.0)),
        ))
        .padding(c.scale(32.0))
        .width(Length::Fill)
        .height(Length::Fill)
        .style(move |_| c.palette.panel(c.palette.background))
        .into(),
    }
}

#[cfg(test)]
mod tests;
