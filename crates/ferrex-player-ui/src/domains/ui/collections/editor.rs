//! Feature-owned local actions; transport and final Live membership stay separate.
use super::{
    draft_actions::{LocalAction, Overlay},
    model::{CollectionViewState, is_collection_member_visible},
    state::{CollectionDraft, CollectionWorkspace},
};
use ferrex_core::api::types::collections::{
    CollectionDuplicatePolicy, CollectionKind, CollectionMember,
    CollectionMemberKey,
};
use ferrex_player_api::collection_authoring::{
    CollectionAuthoringDefinition as Definition, CollectionEditKey as Key,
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
        let base_order: Vec<_> = self
            .edit_source
            .as_ref()
            .map(|s| {
                s.items
                    .iter()
                    .map(|m| Key::Existing {
                        item_key: m.item_key.clone(),
                    })
                    .collect()
            })
            .unwrap_or_else(|| {
                base.members
                    .iter()
                    .map(|m| Key::Existing {
                        item_key: m.item_key.clone(),
                    })
                    .collect()
            });
        self.draft = Some(CollectionDraft {
            base: base.clone(),
            authoring: self.edit_source.as_ref().map(|s| s.state.clone()),
            observation: self
                .edit_source
                .as_ref()
                .map(|s| s.observation.clone()),
            definition: base.detail.clone(),
            members: base.members.clone(),
            restore_view: self.view.clone(),
            edits: vec![],
            ordered_keys: base_order.clone(),
            base_order,
            order_changed: false,
            generation: uuid::Uuid::new_v4(),
            actions: vec![],
            restricted_count: self.edit_source.as_ref().map_or(0, |s| {
                s.items.len().saturating_sub(base.members.len())
            }),
        });
        self.source_changed();
        Ok(())
    }
    pub fn cancel_edit(&mut self) {
        if let Some(draft) = self.draft.take() {
            self.view = draft.restore_view;
        }
        self.candidates = None;
        self.selected.clear();
        self.toolbar_panel = None;
        self.source_changed();
    }
    pub fn select(
        &mut self,
        key: CollectionMemberKey,
        selected: bool,
    ) -> Result<(), &'static str> {
        if !selected {
            if let Some(c) = &mut self.candidates {
                c.selected.remove(&key);
            } else {
                self.selected.remove(&key);
            }
            self.invalidate_selection();
            return Ok(());
        }
        if !self
            .library_input()
            .is_some_and(|i| i.rows.get_by_key(&key).is_some())
        {
            return Err("Select a currently visible title");
        }
        if let Some(c) = &mut self.candidates {
            c.selected.insert(key);
        } else {
            self.selected.insert(key);
        }
        self.invalidate_selection();
        Ok(())
    }
    pub fn select_visible(&mut self) {
        let keys: Vec<_> = self.library_input().map_or_else(Vec::new, |i| {
            i.rows.iter().map(|m| m.item_key.clone()).collect()
        });
        if let Some(c) = &mut self.candidates {
            c.selected.extend(keys);
        } else {
            self.selected.extend(keys);
        }
        self.invalidate_selection();
    }
    pub fn stage_remove_selected(&mut self) -> Result<(), &'static str> {
        if self.candidates.is_some() {
            return Err("Return to the collection before removing titles");
        }
        let keys: Vec<_> = self.library_input().map_or_else(Vec::new, |i| {
            i.rows
                .iter()
                .filter(|m| self.selected.contains(&m.item_key))
                .map(|m| m.item_key.clone())
                .collect()
        });
        if keys.is_empty() {
            return Err("Select a visible title");
        }
        for key in &keys {
            self.validate_remove(key)?;
        }
        self.push_action(LocalAction::Remove(keys.clone()))?;
        self.selected.retain(|k| !keys.contains(k));
        Ok(())
    }
    pub fn reset_view(&mut self) {
        if let Some(c) = &mut self.candidates {
            c.query.clear();
            c.order = Default::default();
            c.media_type = Default::default();
        } else {
            self.view = CollectionViewState::default();
        }
        self.invalidate_projection();
    }
    pub(crate) fn require_mutable(
        &self,
    ) -> Result<&CollectionDraft, &'static str> {
        if self.write.as_ref().is_some_and(|w| {
            matches!(
                w.phase,
                super::authoring::CollectionWritePhase::Submitting
                    | super::authoring::CollectionWritePhase::Unknown
            )
        }) {
            return Err("Check the original Save before changing this draft");
        }
        if self.draft_is_stale() {
            return Err("Collection changed; cancel and reload before editing");
        }
        self.draft.as_ref().ok_or("Start editing first")
    }
    fn membership_draft(&self) -> Result<&CollectionDraft, &'static str> {
        let draft = self.require_mutable()?;
        let editable=match draft.authoring.as_ref().map(|a|&a.definition){
            Some(Definition::Manual)=>true,
            Some(Definition::Live {policy:ferrex_core::api::types::live_collections::LiveCollectionPolicyState::Configured {..},..})=>true,
            Some(_)=>false,None=>draft.definition.summary.kind==CollectionKind::Manual,
        };
        if !editable {
            return Err(
                "This collection owns membership through its saved rules",
            );
        }
        Ok(draft)
    }
    fn push_action(&mut self, action: LocalAction) -> Result<(), &'static str> {
        let mut draft = self.require_mutable()?.clone();
        if matches!(action, LocalAction::Title(_))
            && matches!(draft.actions.last(), Some(LocalAction::Title(_)))
        {
            draft.actions.pop();
        }
        draft.actions.push(action);
        draft.replay()?;
        self.draft = Some(draft);
        self.source_changed();
        Ok(())
    }
    pub fn undo_last_change(&mut self) -> Result<(), &'static str> {
        let mut draft = self.require_mutable()?.clone();
        if draft.actions.pop().is_none() {
            return Err("No local changes");
        }
        draft.replay()?;
        self.draft = Some(draft);
        self.source_changed();
        let retained: std::collections::HashSet<_> =
            self.library_input().map_or_else(Default::default, |i| {
                i.rows.iter().map(|m| m.item_key.clone()).collect()
            });
        self.selected.retain(|key| retained.contains(key));
        Ok(())
    }
    fn validate_remove(
        &self,
        key: &CollectionMemberKey,
    ) -> Result<(), &'static str> {
        let draft = self.membership_draft()?;
        let member = draft
            .members
            .iter()
            .find(|m| &m.item_key == key && is_collection_member_visible(m))
            .ok_or("Select a visible title")?;
        if draft.is_live() {
            if !draft.base.members.iter().any(|m| &m.item_key == key) {
                return Err("Undo the new Pin to cancel it locally");
            }
            if draft.overlay(member.media_id) == Some(Overlay::Exclude) {
                return Err("Exclusion already staged");
            }
        }
        Ok(())
    }
    pub fn stage_remove(
        &mut self,
        key: &CollectionMemberKey,
    ) -> Result<(), &'static str> {
        self.validate_remove(key)?;
        self.push_action(LocalAction::Remove(vec![key.clone()]))
    }
    pub fn stage_add(
        &mut self,
        member: CollectionMember,
    ) -> Result<(), &'static str> {
        self.stage_add_many(vec![member])
    }
    pub(crate) fn stage_add_many(
        &mut self,
        members: Vec<CollectionMember>,
    ) -> Result<(), &'static str> {
        let draft = self.membership_draft()?;
        let mut keys: std::collections::HashSet<_> =
            draft.members.iter().map(|m| m.item_key.clone()).collect();
        let mut media: std::collections::HashSet<_> =
            draft.members.iter().map(|m| m.media_id).collect();
        for member in &members {
            if member.media_id.as_uuid().is_nil() {
                return Err("Title identity is invalid");
            }
            if !keys.insert(member.item_key.clone()) {
                return Err("Member is already in the draft");
            }
            if draft.is_live() {
                if !matches!(
                    member.media_id,
                    ferrex_model::MediaID::Movie(_)
                        | ferrex_model::MediaID::Series(_)
                ) {
                    return Err("Only movies and series can be pinned");
                }
                if draft.overlay(member.media_id) == Some(Overlay::Pin) {
                    return Err("Title is already pinned");
                }
            } else if !media.insert(member.media_id)
                && draft.definition.summary.duplicate_policy
                    != CollectionDuplicatePolicy::KeepAll
            {
                return Err("Title is already in this collection");
            }
        }
        if members.is_empty() {
            return Err("Select a title");
        }
        self.push_action(LocalAction::Add(members))
    }
    pub(crate) fn move_target(
        &self,
        key: &CollectionMemberKey,
        earlier: bool,
    ) -> Result<Option<CollectionMemberKey>, &'static str> {
        if self.candidates.is_some() {
            return Err("Return to the collection before moving a title");
        }
        if !self.view.permits_reorder() {
            return Err(
                "Choose Saved order and clear all filters before moving a title",
            );
        }
        let draft = self.membership_draft()?;
        if draft.is_live()
            && !draft.edits.is_empty()
            && !self
                .authoring_session
                .as_ref()
                .is_some_and(|s| s.capabilities().live_order_intent_v1)
        {
            return Err(
                "This server cannot combine Live changes with a new order",
            );
        }
        if draft.is_live()
            && self.authoring_session.as_ref().is_some_and(|s| {
                !s.capabilities().live_order_intent_v1
                    && !s.capabilities().live_order_v1
            })
        {
            return Err("This server does not support Live ordering");
        }
        let input = self.library_input().ok_or("Collection has not loaded")?;
        let index = input
            .rows
            .position_by_key(key)
            .ok_or("Select a visible title")?;
        let next = if earlier {
            index.checked_sub(1)
        } else {
            (index + 1 < input.rows.len()).then_some(index + 1)
        };
        Ok(next
            .and_then(|i| input.rows.get(i))
            .map(|m| m.item_key.clone()))
    }

    pub fn stage_move(
        &mut self,
        key: &CollectionMemberKey,
        earlier: bool,
    ) -> Result<(), &'static str> {
        if self.move_target(key, earlier)?.is_none() {
            return Ok(());
        }
        self.push_action(LocalAction::Move {
            key: key.clone(),
            earlier,
        })
    }
    pub fn stage_title(&mut self, title: String) -> Result<(), &'static str> {
        self.push_action(LocalAction::Title(title.chars().take(200).collect()))
    }
    pub fn stage_clear_overlay(
        &mut self,
        media: ferrex_model::MediaID,
    ) -> Result<(), &'static str> {
        let draft = self.membership_draft()?;
        if !draft.is_live() {
            return Err(
                "Only Live collections have pin and exclusion overrides",
            );
        }
        if !draft.base.members.iter().any(|m|m.media_id==media && is_collection_member_visible(m)) && !draft.edits.iter().any(|e|matches!(e,ferrex_player_api::collection_authoring::CollectionEdit::Add {media_id,..} if *media_id==media)){return Err("Choose a disclosed title");}
        if !matches!(
            draft.overlay(media),
            Some(Overlay::Pin | Overlay::Exclude)
        ) {
            return Err("No pin or exclusion to clear");
        }
        self.push_action(LocalAction::Clear(media))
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
        let live = matches!(
            source.definition,
            CollectionAuthoringDefinition::Live { .. }
        );
        let new_order = self
            .authoring_session
            .as_ref()
            .is_some_and(|s| s.capabilities().live_order_intent_v1);
        let old_live = self
            .authoring_session
            .as_ref()
            .is_none_or(|s| s.capabilities().live_order_v1);
        if live && draft.order_changed && !new_order && !draft.edits.is_empty()
        {
            return Err(
                "This server cannot combine Live changes with a new order. Undo the move or the other changes.",
            );
        }
        let use_intent =
            live && new_order && (draft.order_changed || !old_live);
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
            order: (draft.order_changed && !use_intent)
                .then(|| draft.ordered_keys.clone()),
            live_order_intent: use_intent.then(|| {
                LiveOrderIntent::SurvivorsThenAppendV1 {
                    keys: draft.ordered_keys.clone(),
                }
            }),
        })
    }
}
