use super::{model::CollectionViewOrder, state::CollectionWorkspace};
use ferrex_core::api::types::collections::{
    CollectionMediaKind, CollectionMember, CollectionMemberKey,
};

/// Local intents only. The shell gates edit capability before dispatch and
/// retains caller/navigation state. No command here invokes legacy mutations.
#[derive(Debug, Clone)]
pub enum CollectionWorkspaceCommand {
    BeginEdit,
    Undo,
    Title(String),
    ClearOverlay(ferrex_model::MediaID),
    CancelEdit,
    Query(String),
    MediaKind(Option<CollectionMediaKind>),
    CandidateMediaType(super::candidates::CandidateMediaType),
    Order(CollectionViewOrder),
    ResetView,
    Select {
        key: CollectionMemberKey,
        selected: bool,
    },
    SelectVisible,
    ClearSelection,
    RemoveSelected,
    Add(CollectionMember),
    Remove(CollectionMemberKey),
    Move {
        key: CollectionMemberKey,
        earlier: bool,
    },
}

impl CollectionWorkspace {
    pub fn update(
        &mut self,
        command: CollectionWorkspaceCommand,
    ) -> Result<(), &'static str> {
        match command {
            CollectionWorkspaceCommand::Undo => self.undo_last_change(),
            CollectionWorkspaceCommand::Title(title) => self.stage_title(title),
            CollectionWorkspaceCommand::ClearOverlay(media) => {
                self.stage_clear_overlay(media)
            }
            CollectionWorkspaceCommand::Select { key, selected } => {
                self.select(key, selected)
            }
            CollectionWorkspaceCommand::SelectVisible => {
                self.select_visible();
                Ok(())
            }
            CollectionWorkspaceCommand::ClearSelection => {
                if let Some(c) = &mut self.candidates {
                    c.selected.clear();
                } else {
                    self.selected.clear();
                }
                self.invalidate_selection();
                Ok(())
            }
            CollectionWorkspaceCommand::RemoveSelected => {
                self.stage_remove_selected()
            }
            CollectionWorkspaceCommand::BeginEdit => self.begin_edit(),
            CollectionWorkspaceCommand::CancelEdit => {
                self.cancel_edit();
                Ok(())
            }
            CollectionWorkspaceCommand::Query(query) => {
                if let Some(c) = &mut self.candidates {
                    c.query = query;
                    c.rows.clear();
                    c.items.clear();
                    c.selected.clear();
                } else {
                    self.view.title_query = query;
                }
                self.invalidate_projection();
                Ok(())
            }
            CollectionWorkspaceCommand::MediaKind(kind) => {
                if self.candidates.is_none() {
                    self.view.media_kind = kind;
                    self.invalidate_projection();
                }
                Ok(())
            }
            CollectionWorkspaceCommand::Order(order) => {
                if let Some(c) = &mut self.candidates {
                    c.order = order;
                } else {
                    self.view.order = order;
                }
                self.invalidate_projection();
                Ok(())
            }
            CollectionWorkspaceCommand::CandidateMediaType(media_type) => {
                let scope =
                    &self.require_mutable()?.definition.summary.media_scope;
                if !media_type.allowed_in(scope) {
                    return Err(
                        "Choose a media type allowed by this collection",
                    );
                }
                let c =
                    self.candidates.as_mut().ok_or("Open Add titles first")?;
                c.media_type = media_type;
                c.searching = true;
                c.generation = uuid::Uuid::new_v4();
                c.rows.retain(|row| media_type.allows(&row.media_id));
                c.items.retain(|item| media_type.allows(&item.media_id));
                let keys: std::collections::HashSet<_> =
                    c.rows.iter().map(|row| row.item_key.clone()).collect();
                c.selected.retain(|key| keys.contains(key));
                self.invalidate_projection();
                Ok(())
            }
            CollectionWorkspaceCommand::ResetView => {
                self.reset_view();
                Ok(())
            }
            CollectionWorkspaceCommand::Add(member) => self.stage_add(member),
            CollectionWorkspaceCommand::Remove(key) => self.stage_remove(&key),
            CollectionWorkspaceCommand::Move { key, earlier } => {
                self.stage_move(&key, earlier)
            }
        }
    }
}

/// Safe, feature-specific copy; transport diagnostics are never UI instructions.
pub(crate) fn authoring_error_message(
    error: ferrex_player_api::collection_authoring::AuthoringError,
) -> String {
    use ferrex_player_api::history::{Delivery, HistoryFailure};
    if error.delivery == Delivery::Uncertain {
        return "The save result is unknown. Check this operation before trying again.".into();
    }
    match error.failure {
        HistoryFailure::Unsupported => "This server does not support collection editing yet.",
        HistoryFailure::IdentityChanged | HistoryFailure::Reauthentication => "Your session changed. Reopen the collection before editing.",
        HistoryFailure::AccessDenied => "You no longer have access to edit this collection.",
        HistoryFailure::Conflict => "The collection changed. Reload it before editing.",
        HistoryFailure::Missing | HistoryFailure::Gone => "This collection is no longer available.",
        HistoryFailure::InvalidRequest => "These collection changes are not supported.",
        HistoryFailure::Protocol => "The server returned an inconsistent collection. Your changes were kept.",
        _ => "The collection could not be loaded. Try again.",
    }.into()
}
