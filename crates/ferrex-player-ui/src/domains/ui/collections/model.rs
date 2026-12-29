//! Feature-owned collection input to the shared library surface.
//!
//! Navigation, layout preference, artwork and playback remain shell-owned.
//! No projection of visible rows is a replacement membership definition.
use ferrex_core::api::types::collections::{
    CollectionDetail, CollectionMediaKind, CollectionMember,
    CollectionMemberAvailabilityStatus,
};

/// Availability projection shared by rendering and visible-member actions.
/// Hidden members still belong to the complete published/edit membership.
pub(crate) fn is_collection_member_visible(item: &CollectionMember) -> bool {
    !matches!(
        item.availability.status,
        CollectionMemberAvailabilityStatus::Missing
            | CollectionMemberAvailabilityStatus::Unavailable
            | CollectionMemberAvailabilityStatus::Tombstoned
            | CollectionMemberAvailabilityStatus::Archived
    )
}

#[derive(Debug, Clone, PartialEq)]
pub struct PublishedCollection {
    /// Keep the entire server definition, including unexposed rule fields.
    pub detail: CollectionDetail,
    /// Disclosed server members in published order. Opaque restricted keys stay
    /// in the workspace complete edit snapshot, never in fabricated media rows.
    pub members: Vec<CollectionMember>,
    /// A complete source is retained by the workspace; never true for a prefix.
    pub complete: bool,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum CollectionViewOrder {
    #[default]
    Saved,
    TitleAscending,
    TitleDescending,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CollectionViewState {
    pub title_query: String,
    pub media_kind: Option<CollectionMediaKind>,
    pub order: CollectionViewOrder,
}

impl CollectionViewState {
    pub fn filtered(&self) -> bool {
        self.media_kind.is_some() || !self.title_query.trim().is_empty()
    }
    pub fn permits_reorder(&self) -> bool {
        !self.filtered() && self.order == CollectionViewOrder::Saved
    }
}

/// Immutable, borrowed input for foundation's existing card/poster renderer.
/// Rows retain exact member keys; actions must return those keys, not indices.
#[derive(Debug)]
pub struct CollectionLibraryInput<'a> {
    pub definition: &'a CollectionDetail,
    pub rows: super::projection::CollectionRows<'a>,
    pub total_members: usize,
    pub complete: bool,
    pub editing: bool,
    pub can_reorder: bool,
}
