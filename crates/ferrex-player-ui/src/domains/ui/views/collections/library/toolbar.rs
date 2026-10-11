//! Approved026 toolbar facade; presentation stays private to this feature.
mod controls;
mod editing;
mod layout;
mod overlay;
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
use iced::{Element, Size};

fn action(id: CollectionId, action: A) -> UiMessage {
    CollectionsMessage::Toolbar {
        collection_id: id,
        action,
    }
    .into()
}
fn intent(id: CollectionId, command: C) -> UiMessage {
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
fn unknown(workspace: Option<&CollectionWorkspace>) -> bool {
    workspace
        .and_then(|w| w.write.as_ref())
        .is_some_and(|w| matches!(w.phase, CollectionWritePhase::Unknown))
}

pub(super) fn bar<'a>(
    state: &'a State,
    detail: &'a CollectionDetail,
    workspace: Option<&'a CollectionWorkspace>,
    bounds: Size,
) -> Element<'a, UiMessage> {
    controls::bar(state, detail, workspace, bounds)
}

pub(super) fn with_panel<'a>(
    background: Element<'a, UiMessage>,
    state: &'a State,
    detail: &'a CollectionDetail,
    workspace: Option<&'a CollectionWorkspace>,
    bounds: Size,
) -> Element<'a, UiMessage> {
    popup::with_panel(background, state, detail, workspace, bounds)
}
