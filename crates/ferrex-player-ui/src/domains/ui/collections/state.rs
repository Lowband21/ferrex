use super::model::{CollectionViewState, PublishedCollection};
use ferrex_core::api::types::collections::{
    CollectionDetail, CollectionMember, CollectionMemberKey,
};
use ferrex_player_api::collection_authoring::{
    CollectionAuthoringSession, CollectionAuthoringState,
    CollectionEditObservation, CollectionEditableSnapshot,
};
use std::collections::HashSet;

pub(crate) const EDIT_SOURCE_CHANGED: &str =
    "Collection changed; reload before editing";

#[derive(Debug, Clone)]
pub struct CollectionDraft {
    pub(crate) base: PublishedCollection,
    pub(crate) authoring: Option<CollectionAuthoringState>,
    pub(crate) observation: Option<CollectionEditObservation>,
    pub(crate) definition: CollectionDetail,
    pub(crate) members: Vec<CollectionMember>,
    pub(crate) restore_view: CollectionViewState,
    pub(crate) edits:
        Vec<ferrex_player_api::collection_authoring::CollectionEdit>,
    pub(crate) ordered_keys:
        Vec<ferrex_player_api::collection_authoring::CollectionEditKey>,
    pub(crate) order_changed: bool,
    pub(crate) generation: uuid::Uuid,
    pub(crate) base_order:
        Vec<ferrex_player_api::collection_authoring::CollectionEditKey>,
    pub(crate) actions: Vec<super::draft_actions::LocalAction>,
    pub(crate) restricted_count: usize,
}

/// Responsive toolbar overlays are presentation state, never authoring state.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CollectionToolbarPanel {
    Query,
    Filters,
    Sort,
    Mode,
    More,
    Actions,
    Rename,
    OriginalSave,
    Changes,
    Overlays,
    Move { earlier: bool },
}
impl CollectionToolbarPanel {
    pub fn trigger(self) -> &'static str {
        match self {
            Self::Query => "collection-toolbar-query",
            Self::Filters => "collection-toolbar-filters",
            Self::Sort => "collection-toolbar-sort",
            Self::Mode => "collection-toolbar-mode",
            Self::More => "collection-toolbar-more",
            Self::Actions
            | Self::Rename
            | Self::Changes
            | Self::Overlays
            | Self::Move { .. } => "collection-toolbar-actions",
            Self::OriginalSave => "collection-toolbar-check",
        }
    }

    /// The controls that lead to it, best first. The row may have become too
    /// narrow for the one it was opened from.
    pub(crate) fn triggers(
        self,
        mode: crate::domains::ui::views::library_surface::ViewMode,
    ) -> Vec<&'static str> {
        use crate::domains::ui::views::library_surface::ViewMode;
        let mut triggers = vec![self.trigger()];
        triggers.extend(match (self, mode) {
            (Self::Mode, ViewMode::Wide) => Some("collection-toolbar-wide"),
            (Self::Mode, ViewMode::Posters) => {
                Some("collection-toolbar-posters")
            }
            (Self::Query, _) => Some("collection-title-filter"),
            _ => None,
        });
        triggers
            .extend(["collection-toolbar-actions", "collection-toolbar-more"]);
        triggers
    }
}
#[derive(Debug, Clone)]
pub enum CollectionToolbarAction {
    Open(CollectionToolbarPanel),
    Close,
    FocusNext(bool),
    CheckOriginal,
}

/// Owned by CollectionsTabState; never by a renderer or navigation route.
#[derive(Debug, Clone, Default)]
pub struct CollectionWorkspace {
    pub(crate) ordered: super::ordered::Editor,
    pub(crate) projection: std::cell::RefCell<Option<std::sync::Arc<super::projection::CollectionProjection>>>,
    pub(crate) selection_projection: std::cell::RefCell<Option<(usize, Option<CollectionMemberKey>)>>,
    pub(crate) retained_draft_stale: bool,
    pub(crate) draft_projection: Option<std::sync::Arc<super::projection::CollectionDraftProjection>>,
    pub(crate) selection_duplicate: std::cell::Cell<Option<bool>>,
    #[cfg(test)]
    pub(crate) projection_rebuilds: std::cell::Cell<u64>,
    #[cfg(test)]
    pub(crate) projection_examined: std::cell::Cell<u64>,
    pub(crate) media_hydration: super::hydration::HydrationState,
    pub toolbar_panel: Option<CollectionToolbarPanel>,
    pub(crate) toolbar_origin: Option<CollectionToolbarPanel>,
    pub(crate) published: Option<PublishedCollection>,
    pub(crate) draft: Option<CollectionDraft>,
    pub(crate) selected: HashSet<CollectionMemberKey>,
    pub view: CollectionViewState,
    pub error: Option<String>,
    pub edit_loading: bool,
    pub(crate) edit_generation: Option<uuid::Uuid>,
    pub(crate) qualified_source: Option<ferrex_player_api::collection_authoring::QualifiedCollectionEditSnapshot>,
    pub(crate) candidates: Option<super::candidates::CandidateState>,
    pub(crate) saved_context: Option<super::readback::SavedContext>,
    pub(crate) write: Option<super::authoring::CollectionWrite>,
    pub(crate) return_action: Option<(CollectionMemberKey, bool)>,
    pub(crate) presentation_return: Option<CollectionPresentationReturn>,
    pub(crate) edit_source: Option<CollectionEditableSnapshot>,
    pub(crate) authoring_session: Option<CollectionAuthoringSession>,
}

impl CollectionWorkspace {
    pub(crate) fn active_query(&self) -> &str {
        self.candidates
            .as_ref()
            .map_or(self.view.title_query.as_str(), |c| c.query.as_str())
    }
    pub(crate) fn active_order(&self) -> super::model::CollectionViewOrder {
        self.candidates
            .as_ref()
            .map_or(self.view.order, |c| c.order)
    }
    pub(crate) fn selected_member(&self) -> Option<&CollectionMember> {
        let (_, key) = self.selection_summary();
        self.library_input()?.rows.get_by_key(&key?)
    }
    pub fn is_selected(&self, key: &CollectionMemberKey) -> bool {
        self.candidates.as_ref().map_or_else(
            || self.selected.contains(key),
            |c| c.selected.contains(key),
        )
    }

    pub fn selected_visible_count(&self) -> usize {
        self.selection_summary().0
    }

    pub fn install_edit_snapshot(
        &mut self,
        snapshot: CollectionEditableSnapshot,
        session: CollectionAuthoringSession,
    ) -> Result<(), &'static str> {
        let published = self
            .published
            .as_mut()
            .ok_or("Load the collection before editing")?;
        if !snapshot.complete
            || snapshot.state.collection_id
                != published.detail.summary.identity.id
            || snapshot.state.definition_revision
                != published.detail.summary.version.revision
            || snapshot.state.title != published.detail.summary.title
        {
            return Err(EDIT_SOURCE_CHANGED);
        }
        if matches!(snapshot.state.definition, ferrex_player_api::collection_authoring::CollectionAuthoringDefinition::ReadOnly { .. }) {
            return Err("This collection is read-only");
        }
        let members: Vec<_> = snapshot.items.iter().filter_map(|member| {
            let mut row = CollectionMember::new(member.media_id?, member.title.clone()?, member.position);
            row.item_key = member.item_key.clone();
            row.availability.status = if member.availability == ferrex_player_api::collection_authoring::CollectionEditableAvailability::Available {
                ferrex_core::api::types::collections::CollectionMemberAvailabilityStatus::Available
            } else { ferrex_core::api::types::collections::CollectionMemberAvailabilityStatus::Unavailable };
            Some(row)
        }).collect();
        // Restricted keys remain in the complete raw edit base. They are never
        // decoded into media identities or substituted with a fabricated ID.
        published.members = members;
        published.complete = true;
        self.qualified_source = None;
        self.edit_source = Some(snapshot);
        self.authoring_session = Some(session);
        self.source_changed();
        Ok(())
    }

    pub fn published(&self) -> Option<&PublishedCollection> {
        self.published.as_ref()
    }

    /// Retained immutable original operation, separate from a reopened draft.
    pub fn original_save(
        &self,
    ) -> Option<&ferrex_player_api::collection_authoring::StoredAuthoringWrite>
    {
        self.write.as_ref().map(|write| &write.intent)
    }

    pub fn is_editing(&self) -> bool {
        self.draft.is_some()
    }

    pub fn draft_is_stale(&self) -> bool {
        self.draft.is_some() && self.retained_draft_stale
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
        let newer_definition = self.published.as_ref().is_some_and(|current| {
            published.detail.summary.version.revision
                > current.detail.summary.version.revision
        });
        if newer_definition
            && self.draft.is_none()
            && self.error.as_deref() == Some(EDIT_SOURCE_CHANGED)
        {
            self.error = None;
        }
        if let Some(saved) = &mut self.saved_context {
            if saved.status != super::readback::ReadbackStatus::Unavailable {
                saved.status = super::readback::ReadbackStatus::Updating;
            }
        }
        self.edit_source = None;
        self.qualified_source = None;
        self.authoring_session = None;
        self.published = Some(published);
        self.source_changed();
        Ok(())
    }
}

/// Feature-owned minimal name/preview state; the shell retains the exact Browse caller.
#[derive(Debug, Clone)]
pub struct BrowseSaveDraft {
    pub visible: bool,
    pub(crate) authority: crate::common::messages::ContentTaskAuthority,
    pub(crate) origin: crate::domains::ui::collection_save::OriginContext,
    pub generation: uuid::Uuid,
    pub input: ferrex_player_api::collection_authoring::BrowseCollectionInput,
    pub title: String,
    pub error: Option<String>,
    pub phase: BrowseSavePhase,
    /// A deliberate receipt check completed before exposing original retry.
    pub result_checked: bool,
    pub(crate) checking_result: bool,
}
#[derive(Debug, Clone)]
pub enum BrowseSavePhase {
    Loading,
    Ready {
        session: CollectionAuthoringSession,
        preview:
            ferrex_player_api::collection_authoring::BrowseCollectionPreview,
    },
    Submitting {
        preview: Option<
            ferrex_player_api::collection_authoring::BrowseCollectionPreview,
        >,
        session: CollectionAuthoringSession,
        operation_id: uuid::Uuid,
        intent: ferrex_player_api::collection_authoring::StoredAuthoringWrite,
    },
    Unknown {
        session: CollectionAuthoringSession,
        operation_id: uuid::Uuid,
        intent: ferrex_player_api::collection_authoring::StoredAuthoringWrite,
    },
    Saved(ferrex_player_api::collection_authoring::CollectionAuthoringReceipt),
    Failed(String),
}

#[derive(Debug, Clone)]
pub(crate) struct CollectionPresentationReturn {
    pub scroll_y: f32,
    pub anchor: Option<String>,
    pub focused: Option<String>,
}
