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
            edits: vec![],
            ordered_keys: self.edit_source.as_ref().map(|source|source.items.iter().map(|m|ferrex_player_api::collection_authoring::CollectionEditKey::Existing {item_key:m.item_key.clone()}).collect()).unwrap_or_else(||base.members.iter().map(|m|ferrex_player_api::collection_authoring::CollectionEditKey::Existing {item_key:m.item_key.clone()}).collect()),
            order_changed: false,
            restricted_count: self.edit_source.as_ref().map_or(0,|source|source.items.len().saturating_sub(base.members.len())),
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
        for key in &keys {
            self.stage_remove(key)?;
        }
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
        use ferrex_player_api::collection_authoring::{
            CollectionEdit, CollectionEditKey,
        };
        if let Some(added)=draft.edits.iter().position(|edit|matches!(edit,CollectionEdit::Add {client_key,..} if client_key==key.as_str())) {
            draft.edits.remove(added);
            draft.ordered_keys.retain(|entry|!matches!(entry,CollectionEditKey::Added{client_key} if client_key==key.as_str()));
        } else {
            draft.edits.push(CollectionEdit::Remove{item_key:key.clone()});
            draft.ordered_keys.retain(|entry|!matches!(entry,CollectionEditKey::Existing{item_key} if item_key==key));
        }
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
        use ferrex_player_api::collection_authoring::{
            CollectionEdit, CollectionEditKey,
        };
        let live = matches!(
            draft.authoring.as_ref().map(|source| &source.definition),
            Some(ferrex_player_api::collection_authoring::CollectionAuthoringDefinition::Live { .. })
        );
        // Pin changes the overlay of an existing live member, not its identity.
        let existing_live_member = live
            && draft
                .members
                .iter()
                .any(|existing| existing.media_id == member.media_id);
        draft.edits.push(CollectionEdit::Add {
            client_key: member.item_key.as_str().into(),
            media_id: member.media_id,
            title_override: (!live).then(|| member.title.clone()),
        });
        if !existing_live_member {
            draft.ordered_keys.push(CollectionEditKey::Added {
                client_key: member.item_key.as_str().into(),
            });
            draft.members.push(member);
        }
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
        if draft.restricted_count > 0 {
            return Err(
                "Reordering is unavailable while this collection contains restricted titles",
            );
        }
        if let Some(target) = target {
            draft.members.swap(index, target);
            draft.ordered_keys.swap(index, target);
            draft.order_changed = true;
        }
        Ok(())
    }
    pub fn stage_title(&mut self, title: String) -> Result<(), &'static str> {
        let draft = self.draft.as_mut().ok_or("Start editing first")?;
        draft.definition.summary.title = title.chars().take(200).collect();
        Ok(())
    }
    pub fn stage_clear_overlay(
        &mut self,
        media_id: ferrex_model::MediaID,
    ) -> Result<(), &'static str> {
        let draft = self.manual_draft()?;
        if !matches!(draft.authoring.as_ref().map(|s|&s.definition),Some(ferrex_player_api::collection_authoring::CollectionAuthoringDefinition::Live{..})) {return Err("Only live collections have pin and exclusion overrides");}
        draft.edits.push(ferrex_player_api::collection_authoring::CollectionEdit::ClearOverlay {media_id});
        Ok(())
    }
    pub fn edit_request(
        &self,
        operation_id: uuid::Uuid,
    ) -> Result<
        ferrex_player_api::collection_authoring::SaveCollectionEditsRequest,
        &'static str,
    > {
        use ferrex_player_api::collection_authoring::*;
        if self.draft_is_stale() {
            return Err(
                "The collection changed. Cancel and reload before saving.",
            );
        }
        let draft = self.draft.as_ref().ok_or("Start editing first")?;
        let source = draft
            .authoring
            .as_ref()
            .ok_or("A complete edit snapshot is required")?;
        let expected = match &source.definition {
            CollectionAuthoringDefinition::Manual => {
                CollectionEditVersion::Manual {
                    definition_revision: source.definition_revision,
                }
            }
            CollectionAuthoringDefinition::Live { version, .. } => {
                CollectionEditVersion::Live {
                    definition_revision: source.definition_revision,
                    version: version.clone(),
                }
            }
            _ => {
                return Err(
                    "This collection's saved rules cannot be changed through membership edits",
                );
            }
        };
        if draft.definition.summary.title.trim().is_empty() {
            return Err("Enter a collection name");
        }
        Ok(SaveCollectionEditsRequest {
            schema_version: COLLECTION_AUTHORING_VERSION,
            operation_id,
            expected,
            expected_observation: draft
                .observation
                .clone()
                .ok_or("A complete edit snapshot is required")?,
            title: (source.title != draft.definition.summary.title)
                .then(|| draft.definition.summary.title.trim().into()),
            duplicate_policy: None,
            edits: draft.edits.clone(),
            order: draft.order_changed.then(|| draft.ordered_keys.clone()),
            live_order_intent: None,
        })
    }
}
