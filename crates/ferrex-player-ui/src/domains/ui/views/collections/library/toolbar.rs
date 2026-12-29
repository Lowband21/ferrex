//! The row above the titles of a collection, and what opens from it.
mod controls;
mod editing;
mod layout;
mod popup;

use crate::{
    domains::ui::{
        collections::{
            CollectionsMessage,
            authoring::CollectionWritePhase,
            commands::CollectionWorkspaceCommand as C,
            state::{CollectionToolbarAction as A, CollectionWorkspace},
        },
        messages::UiMessage,
    },
    state::State,
};
use ferrex_core::api::types::collections::{CollectionDetail, CollectionId};
use iced::Element;

fn toolbar(id: CollectionId, action: A) -> UiMessage {
    CollectionsMessage::Toolbar {
        collection_id: id,
        action,
    }
    .into()
}
pub(super) fn intent(id: CollectionId, command: C) -> UiMessage {
    CollectionsMessage::Workspace {
        collection_id: id,
        command,
    }
    .into()
}
fn busy(workspace: Option<&CollectionWorkspace>) -> bool {
    workspace.and_then(|w| w.write.as_ref()).is_some_and(|w| {
        matches!(
            w.phase,
            CollectionWritePhase::Submitting | CollectionWritePhase::Unknown
        )
    })
}
/// Whether nobody knows if the last save reached the collection.
pub(super) fn unknown(workspace: Option<&CollectionWorkspace>) -> bool {
    workspace
        .and_then(|w| w.write.as_ref())
        .is_some_and(|w| matches!(w.phase, CollectionWritePhase::Unknown))
}

/// The row in the room there is for it, and the panel that is open below it.
pub(super) fn view<'a>(
    state: &'a State,
    detail: &'a CollectionDetail,
    workspace: Option<&'a CollectionWorkspace>,
    width: f32,
    separate_title: bool,
) -> Element<'a, UiMessage> {
    let bar = controls::bar(state, detail, workspace, width, separate_title);
    popup::with_panel(bar, state, detail, workspace)
}
