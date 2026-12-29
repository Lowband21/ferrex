//! Retained collection ordering; source mutations explicitly invalidate it.
use super::{
    model::{CollectionViewOrder, is_collection_member_visible},
    state::CollectionWorkspace,
};
use ferrex_core::api::types::collections::{
    CollectionMember, CollectionMemberKey,
};
use std::{
    collections::{HashMap, HashSet},
    ops::{Index, Range},
    sync::Arc,
};

#[derive(Debug, Default)]
pub(crate) struct CollectionProjection {
    ordered: Vec<usize>,
    hidden_count: usize,
    by_key: HashMap<CollectionMemberKey, (usize, usize)>,
    #[cfg(test)]
    probes: std::sync::atomic::AtomicU64,
}

#[derive(Debug, Default)]
pub(crate) struct CollectionDraftProjection {
    base_keys: HashSet<CollectionMemberKey>,
    media: HashSet<ferrex_model::MediaID>,
    positions: HashMap<CollectionMemberKey, usize>,
}

#[derive(Debug, Clone)]
pub struct CollectionRows<'a> {
    members: &'a [CollectionMember],
    projection: Arc<CollectionProjection>,
}
impl<'a> CollectionRows<'a> {
    pub fn hidden_count(&self) -> usize {
        self.projection.hidden_count
    }
    pub fn len(&self) -> usize {
        self.projection.ordered.len()
    }
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
    fn probe(&self) {
        #[cfg(test)]
        self.projection
            .probes
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    }
    pub fn get(&self, index: usize) -> Option<&'a CollectionMember> {
        self.probe();
        self.projection
            .ordered
            .get(index)
            .map(|index| &self.members[*index])
    }
    pub fn get_by_key(
        &self,
        key: &CollectionMemberKey,
    ) -> Option<&'a CollectionMember> {
        self.probe();
        self.projection
            .by_key
            .get(key)
            .map(|(index, _)| &self.members[*index])
    }
    pub(crate) fn position_by_key(
        &self,
        key: &CollectionMemberKey,
    ) -> Option<usize> {
        self.probe();
        self.projection
            .by_key
            .get(key)
            .map(|(_, position)| *position)
    }
    pub fn iter(
        &self,
    ) -> impl ExactSizeIterator<Item = &'a CollectionMember> + '_ {
        self.window(0..self.len())
    }
    /// Slices ordered positions before iteration; no prefix scan or row copies.
    pub fn window(
        &self,
        range: Range<usize>,
    ) -> impl ExactSizeIterator<Item = &'a CollectionMember> + '_ {
        let start = range.start.min(self.len());
        let end = range.end.max(start).min(self.len());
        self.projection.ordered[start..end].iter().map(|index| {
            self.probe();
            &self.members[*index]
        })
    }
}
impl Index<usize> for CollectionRows<'_> {
    type Output = CollectionMember;
    fn index(&self, index: usize) -> &Self::Output {
        self.get(index).expect("collection row position")
    }
}
#[derive(Debug)]
pub struct CollectionRowsIntoIter<'a> {
    rows: CollectionRows<'a>,
    next: usize,
}
impl<'a> Iterator for CollectionRowsIntoIter<'a> {
    type Item = &'a CollectionMember;
    fn next(&mut self) -> Option<Self::Item> {
        if self.next >= self.rows.len() {
            return None;
        }
        let item = self.rows.get(self.next);
        self.next += 1;
        item
    }
    fn size_hint(&self) -> (usize, Option<usize>) {
        let left = self.rows.len() - self.next;
        (left, Some(left))
    }
}
impl ExactSizeIterator for CollectionRowsIntoIter<'_> {}
impl<'a> IntoIterator for CollectionRows<'a> {
    type Item = &'a CollectionMember;
    type IntoIter = CollectionRowsIntoIter<'a>;
    fn into_iter(self) -> Self::IntoIter {
        CollectionRowsIntoIter {
            rows: self,
            next: 0,
        }
    }
}

/// Match Browse's alphabetical key. Keep the full title for filtering and
/// strip just one leading “the” when another word follows.
fn alphabetical_key(title: &str) -> String {
    let mut key = title.to_lowercase();
    if let Some(rest) = key.strip_prefix("the")
        && rest.starts_with(char::is_whitespace)
        && !rest.trim_start().is_empty()
    {
        let start = key.len() - rest.trim_start().len();
        key.drain(..start);
    }
    key
}

impl CollectionWorkspace {
    pub(crate) fn invalidate_projection(&mut self) {
        *self.projection.get_mut() = None;
        self.invalidate_selection();
    }
    pub(crate) fn invalidate_selection(&mut self) {
        *self.selection_projection.get_mut() = None;
        self.selection_duplicate.set(None);
    }
    /// Deep stale comparison occurs at source mutation, never during a redraw.
    pub(crate) fn source_changed(&mut self) {
        self.invalidate_projection();
        self.draft_projection = self.draft.as_ref().map(|draft| Arc::new(CollectionDraftProjection {
            base_keys: draft.base.members.iter().map(|m| m.item_key.clone()).collect(),
            media: draft.members.iter().map(|m| m.media_id).collect(),
            positions: draft.ordered_keys.iter().enumerate().map(|(i, key)| {
                use ferrex_player_api::collection_authoring::CollectionEditKey;
                let key = match key { CollectionEditKey::Existing { item_key } => item_key.clone(), CollectionEditKey::Added { client_key } => client_key.clone().into() };
                (key, i)
            }).collect(),
        }));
        self.retained_draft_stale = self.draft.as_ref().is_some_and(|draft| {
            self.published.as_ref() != Some(&draft.base)
                || self.edit_source.as_ref().map(|source| &source.observation)
                    != draft.observation.as_ref()
        });
    }
    pub(crate) fn projected_rows<'a>(
        &self,
        members: &'a [CollectionMember],
        query: &str,
        order: CollectionViewOrder,
    ) -> CollectionRows<'a> {
        let mut retained = self.projection.borrow_mut();
        let projection = retained
            .get_or_insert_with(|| {
                let query = query.trim().to_lowercase();
                let mut hidden_count = 0;
                let mut ordered = Vec::with_capacity(members.len());
                for (index, member) in members.iter().enumerate() {
                    if !is_collection_member_visible(member) {
                        hidden_count += 1;
                    } else if (self.candidates.is_some()
                        || self
                            .view
                            .media_kind
                            .is_none_or(|kind| member.media_type == kind))
                        && (query.is_empty()
                            || member.title.to_lowercase().contains(&query))
                    {
                        ordered.push(index);
                    }
                }
                match order {
                    CollectionViewOrder::Saved => {}
                    CollectionViewOrder::TitleAscending => ordered
                        .sort_by_cached_key(|index| {
                            alphabetical_key(&members[*index].title)
                        }),
                    CollectionViewOrder::TitleDescending => ordered
                        .sort_by_cached_key(|index| {
                            std::cmp::Reverse(alphabetical_key(
                                &members[*index].title,
                            ))
                        }),
                }
                let mut by_key = HashMap::with_capacity(ordered.len());
                for (position, index) in ordered.iter().enumerate() {
                    by_key
                        .entry(members[*index].item_key.clone())
                        .or_insert((*index, position));
                }
                #[cfg(test)]
                {
                    self.projection_rebuilds
                        .set(self.projection_rebuilds.get() + 1);
                    self.projection_examined.set(
                        self.projection_examined.get() + members.len() as u64,
                    );
                }
                Arc::new(CollectionProjection {
                    ordered,
                    hidden_count,
                    by_key,
                    #[cfg(test)]
                    probes: Default::default(),
                })
            })
            .clone();
        CollectionRows {
            members,
            projection,
        }
    }
    pub(crate) fn selection_summary(
        &self,
    ) -> (usize, Option<CollectionMemberKey>) {
        if let Some(summary) = self.selection_projection.borrow().as_ref() {
            return summary.clone();
        }
        let summary = self.library_input().map_or((0, None), |input| {
            let keys = self
                .candidates
                .as_ref()
                .map_or(&self.selected, |c| &c.selected);
            let mut count = 0;
            let mut single = None;
            for key in keys {
                if input.rows.get_by_key(key).is_some() {
                    count += 1;
                    single = Some(key.clone());
                }
            }
            (count, if count == 1 { single } else { None })
        });
        *self.selection_projection.borrow_mut() = Some(summary.clone());
        summary
    }
    pub(crate) fn base_contains(&self, key: &CollectionMemberKey) -> bool {
        self.draft_projection
            .as_ref()
            .is_some_and(|p| p.base_keys.contains(key))
    }
    pub(crate) fn move_description(
        &self,
        key: &CollectionMemberKey,
        earlier: bool,
    ) -> Option<(bool, String)> {
        let target = self.move_target(key, earlier).ok()??;
        let input = self.library_input()?;
        let neighbor = input.rows.get_by_key(&target)?;
        let positions = &self.draft_projection.as_ref()?.positions;
        Some((
            positions.get(key)?.abs_diff(*positions.get(&target)?) > 1,
            neighbor.title.clone(),
        ))
    }
    pub(crate) fn candidate_selection_has_duplicate(&self) -> bool {
        if let Some(value) = self.selection_duplicate.get() {
            return value;
        }
        let value = self.candidates.as_ref().zip(self.draft.as_ref()).zip(self.draft_projection.as_ref())
            .is_some_and(|((c, d), projection)| self.library_input().is_some_and(|input| {
                c.selected.iter().filter_map(|key| input.rows.get_by_key(key)).any(|m| {
                    if d.is_live() { d.overlay(m.media_id) == Some(super::draft_actions::Overlay::Pin) }
                    else { d.definition.summary.duplicate_policy != ferrex_core::api::types::collections::CollectionDuplicatePolicy::KeepAll && projection.media.contains(&m.media_id) }
                })
            }));
        self.selection_duplicate.set(Some(value));
        value
    }
    #[cfg(test)]
    pub(crate) fn projection_work(&self) -> (u64, u64, u64) {
        (
            self.projection_rebuilds.get(),
            self.projection_examined.get(),
            self.projection.borrow().as_ref().map_or(0, |p| {
                p.probes.load(std::sync::atomic::Ordering::Relaxed)
            }),
        )
    }
}
