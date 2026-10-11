use super::{model::CollectionViewOrder, state::CollectionWorkspace};
use ferrex_core::api::types::collections::{
    CollectionMember, CollectionMemberKey,
};

/// Local intents only. The shell gates edit capability before dispatch and
/// retains caller/navigation state. No command here invokes legacy mutations.
#[derive(Debug, Clone)]
pub enum CollectionWorkspaceCommand {
    BeginEdit,
    CancelEdit,
    Query(String),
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
            CollectionWorkspaceCommand::Select { key, selected } => {
                self.select(key, selected)
            }
            CollectionWorkspaceCommand::SelectVisible => {
                self.select_visible();
                Ok(())
            }
            CollectionWorkspaceCommand::ClearSelection => {
                self.selected.clear();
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
                self.view.title_query = query;
                Ok(())
            }
            CollectionWorkspaceCommand::Order(order) => {
                self.view.order = order;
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
