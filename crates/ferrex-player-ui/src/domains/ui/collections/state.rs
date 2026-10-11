use super::model::{CollectionViewState, PublishedCollection};
use ferrex_core::api::types::collections::{
    CollectionDetail, CollectionMember, CollectionMemberKey,
};
use std::collections::HashSet;

#[derive(Debug, Clone)]
pub struct CollectionDraft {
    pub(crate) base: PublishedCollection,
    pub(crate) definition: CollectionDetail,
    pub(crate) members: Vec<CollectionMember>,
    pub(crate) restore_view: CollectionViewState,
}

/// Owned by CollectionsTabState; never by a renderer or navigation route.
#[derive(Debug, Clone, Default)]
pub struct CollectionWorkspace {
    pub(crate) published: Option<PublishedCollection>,
    pub(crate) draft: Option<CollectionDraft>,
    pub(crate) selected: HashSet<CollectionMemberKey>,
    pub view: CollectionViewState,
}

impl CollectionWorkspace {
    pub fn is_selected(&self, key: &CollectionMemberKey) -> bool {
        self.selected.contains(key)
    }

    pub fn selected_visible_count(&self) -> usize {
        self.library_input().map_or(0, |input| {
            input
                .rows
                .iter()
                .filter(|member| self.selected.contains(&member.item_key))
                .count()
        })
    }

    pub fn published(&self) -> Option<&PublishedCollection> {
        self.published.as_ref()
    }

    pub fn is_editing(&self) -> bool {
        self.draft.is_some()
    }

    pub fn draft_is_stale(&self) -> bool {
        self.draft
            .as_ref()
            .is_some_and(|draft| self.published.as_ref() != Some(&draft.base))
    }

    /// A newer read cannot silently rebase an in-progress draft.
    pub fn observe(
        &mut self,
        published: PublishedCollection,
    ) -> Result<(), &'static str> {
        if self.published.as_ref().is_some_and(|current| {
            current.detail.summary.identity.id
                != published.detail.summary.identity.id
        }) {
            return Err("A collection workspace cannot change identity");
        }
        self.published = Some(published);
        Ok(())
    }
}
