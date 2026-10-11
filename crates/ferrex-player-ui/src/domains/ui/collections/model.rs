//! Feature-owned collection input to the shared library surface.
//!
//! Navigation, layout preference, artwork and playback remain shell-owned.
//! No projection of visible rows is a replacement membership definition.
use ferrex_core::api::types::collections::{
    CollectionDetail, CollectionMember,
};

#[derive(Debug, Clone, PartialEq)]
pub struct PublishedCollection {
    /// Keep the entire server definition, including unexposed rule fields.
    pub detail: CollectionDetail,
    /// Server-published order, including unavailable/hidden members.
    pub members: Vec<CollectionMember>,
    /// False for a preview or paginated prefix. Editing needs a complete base.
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
    pub order: CollectionViewOrder,
}

impl CollectionViewState {
    pub fn permits_reorder(&self) -> bool {
        self.title_query.trim().is_empty()
            && self.order == CollectionViewOrder::Saved
    }
}

/// Immutable, borrowed input for foundation's existing card/poster renderer.
/// Rows retain exact member keys; actions must return those keys, not indices.
#[derive(Debug)]
pub struct CollectionLibraryInput<'a> {
    pub definition: &'a CollectionDetail,
    pub rows: Vec<&'a CollectionMember>,
    pub total_members: usize,
    pub complete: bool,
    pub editing: bool,
    pub can_reorder: bool,
}
