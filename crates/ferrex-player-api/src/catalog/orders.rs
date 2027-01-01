//! Recent queues use the account's existing full-session lineage. Only an
//! explicit resume reads pages. A read never transfers an active output.
use super::*;
use ferrex_core::api::types::{
    ApiResponse,
    catalog::{
        CatalogReply, MAX_PAGE_BYTES, MAX_QUEUE_ITEMS, ORDER_WINDOW,
        OrderAction, OrderReply, OrderRequest, OrderWindow, RECENT_QUEUE_LIMIT,
        Scope, WorkingOrder,
    },
};
use std::collections::{HashMap, HashSet};

#[derive(Debug)]
pub struct RecoveredOrder {
    pub order: WorkingOrder,
    /// Refreshed at read time. Store only the order on the server.
    pub titles: HashMap<Uuid, String>,
    pub revision: i64,
}

fn allowed(grant: &FeatureGrant, library: Uuid) -> bool {
    let id = library.to_string();
    grant.permitted_libraries.contains(&id)
}

impl CatalogConnection {
    pub async fn working_order(
        &self,
        grant: &FeatureGrant,
        action: OrderAction,
    ) -> Result<OrderReply, HistoryError> {
        let local = || HistoryError::local(HistoryFailure::InvalidRequest);
        let expected = Scope {
            account_id: self.account,
            server_id: grant.server_id.parse().map_err(|_| local())?,
            policy_revision: grant.policy_revision,
            corpus_revision: grant.corpus_revision,
        };
        if &self.grant()? != grant {
            return Err(HistoryError::local(HistoryFailure::IdentityChanged));
        }
        let mutation = !matches!(
            action,
            OrderAction::Recent
                | OrderAction::Read { .. }
                | OrderAction::Episodes { .. }
                | OrderAction::Cards { .. }
                | OrderAction::SongSlots { .. }
                | OrderAction::Verify { .. }
        );
        if matches!(&action, OrderAction::Verify { source, .. } if !source.valid())
        {
            return Err(local());
        }
        if let OrderAction::Store { order, .. } = &action
            && (!order.valid()
                || order
                    .entries
                    .iter()
                    .any(|e| !allowed(grant, e.target.reference.library.0)))
        {
            return Err(local());
        }
        let request = OrderRequest { expected, action };
        let body = serde_json::to_vec(&request).map_err(|_| local())?;
        if body.len() > 24 * 1024 * 1024 {
            return Err(local());
        }
        let delivery = if mutation {
            Delivery::Uncertain
        } else {
            Delivery::ReadOnly
        };
        let (status, headers, bytes) = self
            .client
            .native_response_with_refresh(
                &self.lineage,
                Method::POST,
                route::WORKING_ORDER,
                &[],
                Some(&body),
                mutation,
                MAX_PAGE_BYTES,
                "application/json",
                &[(VERSION_HEADER, VERSION.to_owned())],
                false,
            )
            .await?;
        let invalid = || HistoryError::new(HistoryFailure::Protocol, delivery);
        if status != reqwest::StatusCode::OK {
            return Err(HistoryError::http(status.as_u16(), mutation, &bytes));
        }
        if !compatible(&headers) {
            return Err(invalid());
        }
        let response: ApiResponse<CatalogReply<OrderReply>> =
            serde_json::from_slice(&bytes).map_err(|_| invalid())?;
        let reply = response.data.ok_or_else(invalid)?;
        if reply.version != VERSION
            || reply.scope != request.expected
            || self.grant().as_ref().ok() != Some(grant)
        {
            return Err(HistoryError::new(
                HistoryFailure::IdentityChanged,
                delivery,
            ));
        }
        let valid = match (&request.action, &reply.value) {
            (
                OrderAction::Episodes {
                    library,
                    origin,
                    offset,
                },
                OrderReply::Episodes(page),
            ) => {
                allowed(grant, library.0)
                    && page.library == *library
                    && page.origin == *origin
                    && page.offset == *offset
                    && page.valid()
            }

            (
                OrderAction::Verify { source, .. },
                OrderReply::Verified { source: checked },
            ) => source == checked,
            (
                OrderAction::Advance { expected, .. }
                | OrderAction::Checkpoint { expected, .. }
                | OrderAction::Store { expected, .. },
                OrderReply::Stored { revision },
            ) => *revision > 0 && expected.checked_add(1) == Some(*revision),
            (
                OrderAction::SongSlots { id, revision },
                OrderReply::SongSlots {
                    id: order,
                    revision: version,
                    total,
                    slots,
                },
            ) => {
                id == order
                    && !id.is_nil()
                    && *revision > 0
                    && revision == version
                    && (1..=MAX_QUEUE_ITEMS).contains(&usize::from(*total))
                    && slots.len() <= usize::from(*total)
                    && slots.last().is_none_or(|slot| slot < total)
                    && slots.windows(2).all(|pair| pair[0] < pair[1])
            }
            (
                OrderAction::Cards {
                    id,
                    revision,
                    slots,
                },
                OrderReply::Cards {
                    id: order,
                    revision: version,
                    entries,
                    collection,
                },
            ) => {
                let mut seen = HashSet::new();
                id == order
                    && !id.is_nil()
                    && *revision > 0
                    && revision == version
                    && slots.len() == entries.len()
                    && collection
                        .as_ref()
                        .is_none_or(|s| s.chars().count() <= 256)
                    && slots.windows(2).all(|pair| pair[0] < pair[1])
                    && !entries.is_empty()
                    && entries.len() <= ORDER_WINDOW
                    && entries.iter().all(|card| {
                        !card.id.is_nil()
                            && seen.insert(card.id)
                            && card.target.is_none_or(|target| {
                                allowed(grant, target.library().0)
                            })
                            && (card.music.is_none()
                                || card.available
                                    && card.target.is_some()
                                    && card.catalog_kind.as_deref()
                                        == Some("music.recording"))
                    })
            }
            (OrderAction::Discard { .. }, OrderReply::Discarded) => true,
            (OrderAction::Recent, OrderReply::Recent(rows)) => {
                let mut seen = HashSet::new();
                rows.len() <= RECENT_QUEUE_LIMIT
                    && rows.iter().all(|row| {
                        !row.id.is_nil()
                            && seen.insert(row.id)
                            && row.revision > 0
                            && usize::from(row.total) <= MAX_QUEUE_ITEMS
                            && row.index < row.total
                            && allowed(grant, row.target.reference.library.0)
                            && !row.target.reference.item.0.is_nil()
                    })
            }
            (
                OrderAction::Read {
                    id,
                    revision,
                    offset,
                },
                OrderReply::Window(w),
            ) => {
                w.id == *id
                    && *revision > 0
                    && w.revision == *revision
                    && w.offset == *offset
                    && valid_window(w)
                    && w.entries
                        .iter()
                        .all(|e| allowed(grant, e.target.reference.library.0))
            }
            _ => false,
        };
        valid.then_some(reply.value).ok_or_else(invalid)
    }

    /// Assemble a single revision. Never splice a new page into a stale order,
    /// even when the two have the same length and current recording.
    pub async fn recover_order(
        &self,
        grant: &FeatureGrant,
        id: Uuid,
        revision: i64,
    ) -> Result<RecoveredOrder, HistoryError> {
        let invalid = || HistoryError::read(HistoryFailure::Protocol);
        let mut pages = Pages::default();
        loop {
            let offset =
                u16::try_from(pages.entries.len()).map_err(|_| invalid())?;
            let request = OrderAction::Read {
                id,
                revision,
                offset,
            };
            let OrderReply::Window(window) =
                self.working_order(grant, request).await?
            else {
                return Err(invalid());
            };
            if pages.push(window).ok_or_else(invalid)? {
                return pages.finish().ok_or_else(invalid);
            }
        }
    }
}

fn valid_window(w: &OrderWindow) -> bool {
    usize::from(w.total) <= MAX_QUEUE_ITEMS
        && w.offset < w.total
        && w.entries.len() == ORDER_WINDOW.min(usize::from(w.total - w.offset))
        && w.entries.len() == w.titles.len()
        && w.blocks.len() <= w.entries.len()
        && (w.original.is_empty() || w.original.len() == w.entries.len())
}

#[derive(Default)]
struct Pages {
    first: Option<OrderWindow>,
    entries: Vec<ferrex_core::api::types::catalog::PlayEntry>,
    original: Vec<Uuid>,
    blocks: HashMap<Uuid, ferrex_core::api::types::catalog::PlayBlock>,
    titles: HashMap<Uuid, String>,
}

impl Pages {
    fn push(&mut self, mut page: OrderWindow) -> Option<bool> {
        if !valid_window(&page)
            || usize::from(page.offset) != self.entries.len()
        {
            return None;
        }
        if let Some(first) = &self.first
            && (first.id != page.id
                || first.revision != page.revision
                || first.repeat != page.repeat
                || first.cursor != page.cursor
                || first.source != page.source
                || first.total != page.total
                || self.original.is_empty() != page.original.is_empty())
        {
            return None;
        }
        for block in page.blocks.drain(..) {
            if self
                .blocks
                .insert(block.id, block)
                .is_some_and(|old| old != block)
            {
                return None;
            }
        }
        for (entry, title) in page.entries.drain(..).zip(page.titles.drain(..))
        {
            if self.titles.insert(entry.occurrence, title).is_some() {
                return None;
            }
            self.entries.push(entry);
        }
        self.original.append(&mut page.original);
        let done = self.entries.len() == usize::from(page.total);
        self.first.get_or_insert(page);
        Some(done)
    }

    fn finish(self) -> Option<RecoveredOrder> {
        let header = self.first?;
        let order = WorkingOrder {
            id: header.id,
            source: header.source,
            cursor: header.cursor,
            repeat: header.repeat,
            entries: self.entries,
            original: self.original,
            blocks: self.blocks.into_values().collect(),
        };
        (order.entries.len() == usize::from(header.total) && order.valid())
            .then_some(RecoveredOrder {
                order,
                titles: self.titles,
                revision: header.revision,
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ferrex_core::api::types::catalog::{
        EntryStart, ItemId, ItemRef, LibraryId, PlayEntry, PlayTarget,
        QueueRepeat,
    };

    fn window(offset: u16) -> OrderWindow {
        let target = PlayTarget::catalog(ItemRef {
            library: LibraryId(Uuid::from_u128(10)),
            item: ItemId(Uuid::from_u128(11)),
        });
        let total = (ORDER_WINDOW + 1) as u16;
        let entries = (offset..total)
            .take(ORDER_WINDOW)
            .map(|index| PlayEntry {
                occurrence: Uuid::from_u128(u128::from(index) + 1),
                target,
                start: EntryStart::Beginning,
                block: None,
                source_entry: None,
                priority: false,
            })
            .collect::<Vec<_>>();
        OrderWindow {
            id: Uuid::from_u128(9),
            revision: 2,
            source: None,
            offset,
            total,
            blocks: vec![],
            original: entries.iter().map(|e| e.occurrence).collect(),
            repeat: QueueRepeat::Off,
            cursor: None,
            titles: vec!["Repeated title".into(); entries.len()],
            entries,
        }
    }

    #[test]
    fn recovery_requires_one_revision_and_exactly_one_row_per_occurrence() {
        let mut pages = Pages::default();
        assert_eq!(pages.push(window(0)), Some(false));
        assert_eq!(pages.push(window(0)), None);
        let mut stale = window(ORDER_WINDOW as u16);
        stale.revision += 1;
        assert_eq!(pages.push(stale), None);
        assert_eq!(pages.push(window(ORDER_WINDOW as u16)), Some(true));
        let loaded = pages.finish().unwrap();
        assert_eq!(loaded.order.entries.len(), ORDER_WINDOW + 1);
        assert_eq!(loaded.titles.len(), ORDER_WINDOW + 1);
        assert_eq!(loaded.revision, 2);
        let mut truncated = Pages::default();
        assert_eq!(truncated.push(window(0)), Some(false));
        assert!(truncated.finish().is_none());
    }
}
