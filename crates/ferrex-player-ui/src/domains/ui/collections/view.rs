use super::{
    model::{CollectionLibraryInput, CollectionViewOrder},
    state::CollectionWorkspace,
};

impl CollectionWorkspace {
    /// Local view changes perform no reads, inference or membership mutation.
    pub fn library_input(&self) -> Option<CollectionLibraryInput<'_>> {
        let published = self.published.as_ref()?;
        let (definition, members) = match &self.draft {
            Some(draft) => (&draft.definition, &draft.members),
            None => (&published.detail, &published.members),
        };
        let query = self.view.title_query.trim().to_lowercase();
        let mut rows: Vec<_> = members
            .iter()
            .filter(|member| member.title.to_lowercase().contains(&query))
            .collect();
        match self.view.order {
            CollectionViewOrder::Saved => {}
            CollectionViewOrder::TitleAscending => {
                rows.sort_by_key(|member| member.title.to_lowercase())
            }
            CollectionViewOrder::TitleDescending => {
                rows.sort_by_key(|member| {
                    std::cmp::Reverse(member.title.to_lowercase())
                })
            }
        }
        Some(CollectionLibraryInput {
            definition,
            rows,
            total_members: members.len(),
            complete: published.complete,
            editing: self.is_editing(),
            can_reorder: self.is_editing() && !self.draft_is_stale() && self.view.permits_reorder()
                && definition.summary.kind == ferrex_core::api::types::collections::CollectionKind::Manual,
        })
    }
}
