//! Replay complete local actions without predicting Live admission or capacity.
use super::{model::is_collection_member_visible, state::CollectionDraft};
use ferrex_core::api::types::collections::{
    CollectionMember, CollectionMemberKey,
};
use ferrex_model::MediaID;
use ferrex_player_api::collection_authoring::{
    CollectionAuthoringDefinition as Definition, CollectionEdit as Edit,
    CollectionEditKey as Key,
};

#[derive(Debug, Clone)]
pub(crate) enum LocalAction {
    Title(String),
    Add(Vec<CollectionMember>),
    Remove(Vec<CollectionMemberKey>),
    Clear(MediaID),
    Move {
        key: CollectionMemberKey,
        earlier: bool,
    },
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Overlay {
    Pin,
    Exclude,
    Clear,
}

impl CollectionDraft {
    pub(crate) fn is_live(&self) -> bool {
        matches!(
            self.authoring.as_ref().map(|a| &a.definition),
            Some(Definition::Live { .. })
        )
    }
    pub(crate) fn overlay(&self, media: MediaID) -> Option<Overlay> {
        let mut value = match self.authoring.as_ref().map(|a| &a.definition) {
            Some(Definition::Live { pinned, .. })
                if pinned.contains(&media) =>
            {
                Some(Overlay::Pin)
            }
            Some(Definition::Live { excluded, .. })
                if excluded.contains(&media) =>
            {
                Some(Overlay::Exclude)
            }
            _ => None,
        };
        for edit in &self.edits {
            match edit {
                Edit::Add { media_id, .. } if *media_id == media => {
                    value = Some(Overlay::Pin)
                }
                Edit::ClearOverlay { media_id } if *media_id == media => {
                    value = Some(Overlay::Clear)
                }
                Edit::Remove { item_key }
                    if self.base.members.iter().any(|m| {
                        &m.item_key == item_key && m.media_id == media
                    }) =>
                {
                    value = Some(Overlay::Exclude)
                }
                _ => {}
            }
        }
        value
    }
    pub(crate) fn key_for_member(&self, member: &CollectionMember) -> Key {
        if self
            .base
            .members
            .iter()
            .any(|m| m.item_key == member.item_key)
        {
            Key::Existing {
                item_key: member.item_key.clone(),
            }
        } else {
            Key::Added {
                client_key: member.item_key.to_string(),
            }
        }
    }
    pub(crate) fn replay(&mut self) -> Result<(), &'static str> {
        self.definition = self.base.detail.clone();
        self.members = self.base.members.clone();
        self.ordered_keys = self.base_order.clone();
        self.edits.clear();
        self.order_changed = false;
        for action in self.actions.clone() {
            match action {
                LocalAction::Title(title) => {
                    self.definition.summary.title = title
                }
                LocalAction::Add(members) => {
                    for member in members {
                        let live = self.is_live();
                        self.edits.push(Edit::Add {
                            client_key: member.item_key.to_string(),
                            media_id: member.media_id,
                            title_override: (!live)
                                .then(|| member.title.clone()),
                        });
                        let known = self.base.members.iter().any(|m| m.media_id == member.media_id)
                        || self.edits[..self.edits.len()-1].iter().any(|e|matches!(e, Edit::Add {media_id,..} if *media_id==member.media_id));
                        if !live || !known {
                            self.ordered_keys.push(Key::Added {
                                client_key: member.item_key.to_string(),
                            });
                        }
                        if !live {
                            self.members.push(member);
                        }
                    }
                }
                LocalAction::Remove(keys) => {
                    for key in keys {
                        if self.is_live() {
                            // Original rows/ranking remain context, including an excluded title.
                            self.edits.push(Edit::Remove { item_key: key });
                        } else {
                            self.members.retain(|m| m.item_key != key);
                            if let Some(index)=self.edits.iter().position(|e|matches!(e,Edit::Add {client_key,..} if client_key==key.as_str())) {
                            self.edits.remove(index);
                            self.ordered_keys.retain(|k|!matches!(k,Key::Added {client_key} if client_key==key.as_str()));
                        } else {
                            self.edits.push(Edit::Remove {item_key:key.clone()});
                            self.ordered_keys.retain(|k|!matches!(k,Key::Existing {item_key} if item_key==&key));
                        }
                        }
                    }
                }
                LocalAction::Clear(media_id) => {
                    self.edits.push(Edit::ClearOverlay { media_id })
                }
                LocalAction::Move { key, earlier } => {
                    let visible: Vec<_> = self
                        .members
                        .iter()
                        .filter(|m| is_collection_member_visible(m))
                        .map(|m| self.key_for_member(m))
                        .collect();
                    let target_key = self
                        .members
                        .iter()
                        .find(|m| m.item_key == key)
                        .map(|m| self.key_for_member(m))
                        .ok_or("Title is no longer in the draft")?;
                    let index = visible
                        .iter()
                        .position(|k| k == &target_key)
                        .ok_or("Select a visible title")?;
                    let target = if earlier {
                        index.checked_sub(1)
                    } else {
                        (index + 1 < visible.len()).then_some(index + 1)
                    };
                    if let Some(target) = target {
                        let a = self
                            .ordered_keys
                            .iter()
                            .position(|k| k == &target_key)
                            .ok_or("Missing original rank")?;
                        let b = self
                            .ordered_keys
                            .iter()
                            .position(|k| k == &visible[target])
                            .ok_or("Missing original rank")?;
                        self.ordered_keys.swap(a, b);
                        self.order_changed = true;
                    }
                }
            }
            // Only known displayed rows move. Opaque and unavailable slots never move.
            let positions: std::collections::HashMap<_, _> = self
                .ordered_keys
                .iter()
                .enumerate()
                .map(|(i, k)| (k.clone(), i))
                .collect();
            let originals: std::collections::HashSet<_> = self
                .base
                .members
                .iter()
                .map(|m| m.item_key.clone())
                .collect();
            self.members.sort_by_key(|m| {
                positions
                    .get(&if originals.contains(&m.item_key) {
                        Key::Existing {
                            item_key: m.item_key.clone(),
                        }
                    } else {
                        Key::Added {
                            client_key: m.item_key.to_string(),
                        }
                    })
                    .copied()
                    .unwrap_or(usize::MAX)
            });
        }
        Ok(())
    }
    pub(crate) fn action_label(&self, action: &LocalAction) -> String {
        let title = |key: &CollectionMemberKey| {
            self.base
                .members
                .iter()
                .chain(self.members.iter())
                .find(|m| &m.item_key == key)
                .map_or("Title", |m| m.title.as_str())
        };
        match action {
            LocalAction::Title(value) => format!("Rename · {value}"),
            LocalAction::Add(rows) => format!(
                "{} {}",
                if self.is_live() { "Pin" } else { "Add" },
                rows.iter()
                    .map(|m| m.title.as_str())
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
            LocalAction::Remove(keys) => format!(
                "{} {}",
                if self.is_live() { "Exclude" } else { "Remove" },
                keys.iter().map(title).collect::<Vec<_>>().join(", ")
            ),
            LocalAction::Clear(id) => format!(
                "Clear override · {}",
                self.base
                    .members
                    .iter()
                    .find(|m| m.media_id == *id)
                    .map_or("Title", |m| m.title.as_str())
            ),
            LocalAction::Move { key, earlier } => format!(
                "Move {} {}",
                title(key),
                if *earlier { "earlier" } else { "later" }
            ),
        }
    }
}
