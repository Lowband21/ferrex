//! Remote-first channel guide using the same authoring and playback state as desktop.
mod board;
pub(in crate::domains::ui) mod controls;
mod directory;
mod follow;
pub(in crate::domains::ui) mod input;
mod supplement;
mod watch;

pub use crate::domains::ui::shell_ui::tenfoot::EditorTarget;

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
use iced::Element;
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
    if let Some(editor) = crate::domains::ui::artwork::remote::view(root) {
        return editor;
    }
    let channels = &root.domains.ui.state.channels;
    if channels.broadcast.open {
        return crate::domains::ui::channels::broadcast::view(root)
            .map(DomainMessage::Ui);
    }
    if channels.personal_finite {
        if channels.lineup_form_open() && channels.upcoming.is_none() {
            use crate::domains::ui::channels::{ChannelsMessage, lineup::tv};
            if let Some(entry) = channels.lineup_input() {
                return input::view(
                    PresentationContext::new(root),
                    entry,
                    |id, key| {
                        DomainMessage::Ui(
                            ChannelsMessage::LineupEditor(tv::Message::Enter(
                                id, key,
                            ))
                            .into(),
                        )
                    },
                );
            }
            return tv::view(root).map(DomainMessage::Ui);
        }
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
    if let Some(entry) = state.keypad() {
        return input::view(c, entry, |token, key| {
            controls::message(Message::Enter(token, key))
        });
    }
    match state.presentation.route {
        Route::Directory | Route::Builder => directory::view(state, c, editor),
        Route::Picker(_) if crate::domains::ui::channels::authoring::personal::standard::following_picker(state) => follow::picker(state,c),
        Route::Board(id) => board::view(state, c, id, editor),
        Route::WatchRecord(id) => watch::view(root, state, c, id),
        Route::Sources(_) | Route::SourceSettings(..) | Route::TurnSettings(_) | Route::Picker(_) => {
            crate::domains::ui::channels::authoring::personal::view(state,root).map(move |message|{
                if matches!(message,Message::OpenDesktopEditor) {
                    return editor(EditorTarget::RetainedChannelDraft).unwrap_or_else(|| controls::message(Message::Noop))
                }
                controls::message(message)
            })
        }
    }
}

#[cfg(test)]
pub(crate) mod tests;
