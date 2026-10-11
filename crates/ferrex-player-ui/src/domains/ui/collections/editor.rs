//! Pure staged edits. Save transport is intentionally a separate contract.
use super::{
    model::CollectionViewState,
    state::{CollectionDraft, CollectionWorkspace},
};
use ferrex_core::api::types::collections::{
    CollectionKind, CollectionMember, CollectionMemberKey,
};

impl CollectionWorkspace {
    pub fn begin_edit(&mut self) -> Result<(), &'static str> {
        if self.draft.is_some() {
            return Ok(());
        }
        let base =
            self.published.as_ref().ok_or("Collection has not loaded")?;
        if !base.complete {
            return Err("Load all members before editing");
        }
        self.draft = Some(CollectionDraft {
            base: base.clone(),
            authoring: self
                .edit_source
                .as_ref()
                .map(|source| source.state.clone()),
            observation: self
                .edit_source
                .as_ref()
                .map(|source| source.observation.clone()),
            definition: base.detail.clone(),
            members: base.members.clone(),
            restore_view: self.view.clone(),
        });
        Ok(())
    }

    pub fn cancel_edit(&mut self) {
        if let Some(draft) = self.draft.take() {
            self.view = draft.restore_view;
        }
        self.selected.clear();
    }

    pub fn select(
        &mut self,
        key: CollectionMemberKey,
        selected: bool,
    ) -> Result<(), &'static str> {
        if !selected {
            self.selected.remove(&key);
            return Ok(());
        }
        if !self.library_input().is_some_and(|input| {
            input.rows.iter().any(|member| member.item_key == key)
        }) {
            return Err("Select a currently visible member");
        }
        self.selected.insert(key);
        Ok(())
    }

    pub fn select_visible(&mut self) {
        let keys: Vec<_> =
            self.library_input().map_or_else(Vec::new, |input| {
                input
                    .rows
                    .iter()
                    .map(|member| member.item_key.clone())
                    .collect()
            });
        self.selected.extend(keys);
    }

    /// Only visible selected keys participate; filtering never deletes hidden members.
    pub fn stage_remove_selected(&mut self) -> Result<(), &'static str> {
        let keys: std::collections::HashSet<_> =
            self.library_input().map_or_else(Default::default, |input| {
                input
                    .rows
                    .iter()
                    .filter(|member| self.selected.contains(&member.item_key))
                    .map(|member| member.item_key.clone())
                    .collect()
            });
        self.manual_draft()?
            .members
            .retain(|member| !keys.contains(&member.item_key));
        self.selected.retain(|key| !keys.contains(key));
        Ok(())
    }

    pub fn reset_view(&mut self) {
        self.view = CollectionViewState::default();
    }

    fn manual_draft(&mut self) -> Result<&mut CollectionDraft, &'static str> {
        if self.draft_is_stale() {
            return Err("Collection changed; cancel and reload before editing");
        }
        let draft = self.draft.as_mut().ok_or("Start editing first")?;
        let membership_editable = match draft.authoring.as_ref().map(|state| &state.definition) {
            Some(ferrex_player_api::collection_authoring::CollectionAuthoringDefinition::Manual
                | ferrex_player_api::collection_authoring::CollectionAuthoringDefinition::Live { .. }) => true,
            Some(_) => false,
            None => draft.definition.summary.kind == CollectionKind::Manual,
        };
        if !membership_editable {
            return Err(
                "This collection owns membership through its saved rules",
            );
        }
        Ok(draft)
    }

    /// Exact key intent; never replace membership with the visible subset.
    pub fn stage_remove(
        &mut self,
        key: &CollectionMemberKey,
    ) -> Result<(), &'static str> {
        let draft = self.manual_draft()?;
        let index = draft
            .members
            .iter()
            .position(|member| &member.item_key == key)
            .ok_or("Member is no longer in the draft")?;
        draft.members.remove(index);
        Ok(())
    }

    pub fn stage_add(
        &mut self,
        member: CollectionMember,
    ) -> Result<(), &'static str> {
        let draft = self.manual_draft()?;
        if draft
            .members
            .iter()
            .any(|existing| existing.item_key == member.item_key)
        {
            return Err("Member is already in the draft");
        }
        draft.members.push(member);
        Ok(())
    }

    pub fn stage_move(
        &mut self,
        key: &CollectionMemberKey,
        earlier: bool,
    ) -> Result<(), &'static str> {
        if !self.view.permits_reorder() {
            return Err("Restore unfiltered saved order before moving a title");
        }
        let draft = self.manual_draft()?;
        let index = draft
            .members
            .iter()
            .position(|member| &member.item_key == key)
            .ok_or("Member is no longer in the draft")?;
        let target = if earlier {
            index.checked_sub(1)
        } else {
            index
                .checked_add(1)
                .filter(|next| *next < draft.members.len())
        };
        if let Some(target) = target {
            draft.members.swap(index, target);
        }
        Ok(())
    }
}
