//! Read only the visible part of a committed queue. The in-memory play
//! cursor keeps moving independently of this optional display projection.
use super::*;
use ferrex_core::api::types::{
    catalog::WorkingOrder,
    collections::{CollectionTarget, OrderedCollectionEntry as Card},
};
use std::time::Duration;

pub(super) const WINDOW: usize = 24;

#[derive(Clone, Copy, PartialEq, Eq)]
struct Scope {
    id: Uuid,
    shape: u64,
    first: usize,
}

impl Scope {
    fn capture(state: &State) -> Option<Self> {
        let orders = &state.orders;
        let q = orders.current.as_ref()?;
        if orders.station.active()
            || orders.leaving()
            || orders.admission.is_some()
            || !player::offered(state)
            || q.writer.failure.is_some()
            || !state.connection.network_actions()
        {
            return None;
        }
        let order = q.order.state();
        let first = match orders.panel {
            Panel::Current if !order.entries.is_empty() => {
                orders.page.min(order.entries.len() - 1)
            }
            Panel::Closed
                if owns(state)
                    && bridge::queue_visible(state)
                    && order.current_index().is_some() =>
            {
                orders.around_current(order)
            }
            _ => return None,
        };
        let first = orders.row_start(order, first);
        Some(Self {
            id: order.id,
            shape: q.shape,
            first,
        })
    }
}

impl Controller {
    pub(super) fn unfolded(&self, block: &PlayBlock) -> bool {
        self.expanded.contains(&block.id)
            != (block.kind == PlayBlockKind::Album)
    }

    /// Each contiguous run counts once until explicitly expanded. A manual
    /// insertion splits the run at its exact position, even across backend pages.
    pub(super) fn row_end(&self, order: &WorkingOrder, first: usize) -> usize {
        let mut end = first + 1;
        if let Some(id) = order.entries[first].block
            && order.blocks.iter().any(|b| b.id == id && !self.unfolded(b))
        {
            while end < order.entries.len()
                && order.entries[end].block == Some(id)
            {
                end += 1;
            }
        }
        end
    }

    /// Show two preceding rows for context, even late in a long season.
    pub(super) fn around_current(&self, order: &WorkingOrder) -> usize {
        let mut first =
            self.row_start(order, order.current_index().unwrap_or(0));
        for _ in 0..2 {
            if first == 0 {
                break;
            }
            first = self.row_start(order, first - 1);
        }
        first
    }

    pub(super) fn row_start(&self, order: &WorkingOrder, at: usize) -> usize {
        let mut at = at.min(order.entries.len().saturating_sub(1));
        if let Some(id) = order.entries.get(at).and_then(|e| e.block)
            && order.blocks.iter().any(|b| b.id == id && !self.unfolded(b))
        {
            while at > 0 && order.entries[at - 1].block == Some(id) {
                at -= 1;
            }
        }
        at
    }

    /// Use the visible neighbour for each arrow. A folded season moves in
    /// one step. Expand it first to target a particular episode.
    pub(super) fn row_moves(
        &self,
        order: &WorkingOrder,
        first: usize,
        end: usize,
    ) -> (Option<Uuid>, Option<Placement>) {
        let tail = order.current_index().map_or(0, |i| i + 1);
        let previous = (first > tail).then(|| {
            let from = self.row_start(order, first - 1).max(tail);
            order.entries[from].occurrence
        });
        let next = (end < order.entries.len()).then(|| {
            let after = self.row_end(order, end);
            order
                .entries
                .get(after)
                .map_or(Placement::Append, |e| Placement::Before(e.occurrence))
        });
        (previous, next)
    }

    pub(super) fn row_edit(
        order: &WorkingOrder,
        first: usize,
        end: usize,
        place: Option<Placement>,
    ) -> Action {
        let id = order.entries[first].occurrence;
        if end - first == 1 {
            return match place {
                Some(Placement::Before(key)) => Action::Move(id, Some(key)),
                Some(Placement::Append) => Action::Move(id, None),
                Some(Placement::Next) => Action::PlayNext(id),
                None => Action::Remove(id),
            };
        }
        let keys = order.entries[first..end]
            .iter()
            .map(|e| e.occurrence)
            .collect::<Vec<_>>();
        Action::EditRun(keys.into(), place)
    }

    pub(super) fn earlier(
        &self,
        order: &WorkingOrder,
        mut first: usize,
    ) -> usize {
        for _ in 0..WINDOW {
            if first == 0 {
                break;
            }
            first = self.row_start(order, first - 1);
        }
        first
    }

    fn slots(&self, order: &WorkingOrder, mut at: usize) -> Vec<u16> {
        let mut slots = Vec::new();
        while at < order.entries.len() && slots.len() < WINDOW {
            slots.push(at as u16);
            at = self.row_end(order, at);
        }
        slots
    }
}

struct Request {
    scope: Scope,
    nonce: Uuid,
    revision: i64,
    slots: Vec<u16>,
    page: Option<Arc<Page>>,
    retry_at: Option<Instant>,
}

pub struct Page {
    rows: Vec<Card>,
    source: Option<String>,
}

#[derive(Default)]
pub(super) struct Cards(Option<Request>);

fn matches_row(e: &PlayEntry, row: &Card) -> bool {
    if e.occurrence != row.id {
        return false;
    }
    let target = e.target;
    let expected = match target.video_id() {
        Some(media_id) => CollectionTarget::Video {
            library: target.reference.library,
            media_id,
        },
        None => CollectionTarget::Catalog {
            target: target.reference,
        },
    };
    row.target == Some(expected)
        || (row.target.is_none() && !row.available && row.music.is_none())
}

impl Controller {
    pub(super) fn queue_source(&self, state: &State) -> Option<String> {
        self.visible_cards(state)?;
        self.cards
            .0
            .as_ref()?
            .page
            .as_ref()?
            .source
            .as_ref()
            .map(|s| format!("From {s}"))
    }

    /// The foreground lineup and the working queue use one scoped art cache.
    pub(crate) fn cover_cards<'a>(
        &'a self,
        state: &'a State,
    ) -> Option<(Uuid, Uuid, &'a [Card])> {
        programme::cover_cards(state).or_else(|| self.visible_cards(state))
    }
    /// The active account, order, page and edit generation must all agree.
    /// This also gates the artwork request and each completed image.
    pub(crate) fn visible_cards(
        &self,
        state: &State,
    ) -> Option<(Uuid, Uuid, &[Card])> {
        let request = self.cards.0.as_ref()?;
        if Some(request.scope) != Scope::capture(state) {
            return None;
        }
        Some((
            request.scope.id,
            request.nonce,
            &request.page.as_ref()?.rows,
        ))
    }
}

pub(super) fn synchronize(state: &mut State) -> Task<DomainMessage> {
    let Some(scope) = Scope::capture(state) else {
        state.orders.cards.0 = None;
        return Task::none();
    };
    let Some(queue) = state.orders.current.as_ref() else {
        return Task::none();
    };
    let revision = queue.writer.revision;
    if let Some(request) =
        state.orders.cards.0.as_ref().filter(|r| r.scope == scope)
    {
        // Checkpoints change the server revision without changing the rows.
        if request.retry_at.is_none_or(|when| when > Instant::now()) {
            return Task::none();
        }
    }
    if !queue.readable() {
        return Task::none();
    }
    let Some((connection, grant)) = connection(state) else {
        return Task::none();
    };
    let nonce = Uuid::new_v4();
    let slots = state.orders.slots(queue.order.state(), scope.first);
    let action = OrderAction::Cards {
        id: scope.id,
        revision,
        slots: slots.clone(),
    };
    state.orders.cards.0 = Some(Request {
        scope,
        nonce,
        revision,
        slots,
        page: None,
        retry_at: None,
    });
    Task::perform(
        async move {
            let reply = connection
                .working_order(&grant, action)
                .await
                .map_err(Failure::from)?;
            let OrderReply::Cards {
                collection,
                entries,
                ..
            } = reply
            else {
                return Err(Failure::Retry);
            };
            Ok(Arc::new(Page {
                rows: entries,
                source: collection,
            }))
        },
        move |result| msg(Action::Cards(nonce, result)),
    )
}

pub(super) fn received(
    state: &mut State,
    nonce: Uuid,
    result: Result<Arc<Page>, Failure>,
) {
    let Some(scope) = Scope::capture(state) else {
        return;
    };
    let Some(queue) = state.orders.current.as_ref() else {
        return;
    };
    let Some(request) = state
        .orders
        .cards
        .0
        .as_mut()
        .filter(|r| r.scope == scope && r.nonce == nonce)
    else {
        return;
    };
    let order = queue.order.state();
    match result {
        Ok(page)
            if page.rows.len() == request.slots.len()
                && request.slots.iter().zip(page.rows.iter()).all(
                    |(slot, card)| {
                        order
                            .entries
                            .get(usize::from(*slot))
                            .is_some_and(|entry| matches_row(entry, card))
                    },
                ) =>
        {
            request.page = Some(page);
        }
        Err(Failure::Changed)
            if request.revision < queue.writer.revision || queue.pending() =>
        {
            // A newer position won the read. Request from the next settled
            // checkpoint once, without replaying any write.
            state.orders.cards.0 = None;
        }
        Err(Failure::Unavailable) => {}
        _ => request.retry_at = Some(Instant::now() + Duration::from_secs(45)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn cards_follow_repeats_and_check_library_and_target() {
        let target = ItemRef {
            library: LibraryId(Uuid::new_v4()),
            item: ferrex_core::api::types::catalog::ItemId::generate(),
        };
        let entry = play_order::entry(
            PlayTarget::catalog(target),
            EntryStart::Beginning,
        );
        let repeat = play_order::entry(entry.target, EntryStart::Beginning);
        let mut row = Card {
            id: entry.occurrence,
            target: Some(CollectionTarget::Catalog { target }),
            title: "Once".to_owned(),
            available: true,
            catalog_kind: Some("music.recording".into()),
            music: None,
        };
        assert!(matches_row(&entry, &row));
        assert!(!matches_row(&repeat, &row));
        row.id = repeat.occurrence;
        row.target = Some(CollectionTarget::Catalog {
            target: ItemRef {
                library: LibraryId(Uuid::new_v4()),
                ..target
            },
        });
        assert!(!matches_row(&repeat, &row));
        row.target = None;
        assert!(!matches_row(&repeat, &row));
        row.available = false;
        assert!(matches_row(&repeat, &row));
    }

    #[test]
    fn a_collapsed_season_does_not_hide_the_movie_or_a_deliberate_insertion() {
        let lib = LibraryId(Uuid::new_v4());
        let target = || ItemRef {
            library: lib,
            item: ferrex_core::api::types::catalog::ItemId::generate(),
        };
        let season = PlayBlock {
            id: Uuid::new_v4(),
            kind: PlayBlockKind::Story,
            parent: target(),
            following: None,
            stop: None,
        };
        let mut entries = (0..100)
            .map(|_| PlayEntry {
                block: Some(season.id),
                ..play_order::entry(
                    PlayTarget::catalog(target()),
                    EntryStart::Beginning,
                )
            })
            .collect::<Vec<_>>();
        entries.push(play_order::entry(
            PlayTarget::catalog(target()),
            EntryStart::Beginning,
        ));
        let mut order = WorkingOrder {
            id: Uuid::new_v4(),
            source: None,
            entries,
            blocks: vec![season],
            original: Vec::new(),
            repeat: QueueRepeat::Off,
            cursor: None,
        };
        let mut ui = Controller::default();
        assert_eq!(ui.slots(&order, 0), vec![0, 100]);
        assert_eq!(ui.row_start(&order, 89), 0);
        assert_eq!(
            ui.row_moves(&order, 100, 101),
            (Some(order.entries[0].occurrence), None)
        );
        let Action::EditRun(keys, Some(Placement::Append)) =
            Controller::row_edit(&order, 0, 100, Some(Placement::Append))
        else {
            panic!()
        };
        assert_eq!(keys.len(), 100);
        assert_eq!(keys[99], order.entries[99].occurrence);
        order.entries.insert(
            12,
            play_order::entry(
                PlayTarget::catalog(target()),
                EntryStart::Beginning,
            ),
        );
        assert_eq!(ui.slots(&order, 0), vec![0, 12, 13, 101]);
        assert_eq!(ui.earlier(&order, 101), 0);
        assert_eq!(ui.row_start(&order, 89), 13);
        assert_eq!(
            ui.row_moves(&order, 12, 13),
            (
                Some(order.entries[0].occurrence),
                Some(Placement::Before(order.entries[101].occurrence))
            )
        );
        ui.expanded.insert(season.id);
        assert_eq!(ui.slots(&order, 0), (0..WINDOW as u16).collect::<Vec<_>>());
        assert_eq!(ui.earlier(&order, 50), 50 - WINDOW);
        assert_eq!(ui.row_start(&order, 89), 89);
        assert_eq!(
            ui.row_moves(&order, 12, 13),
            (
                Some(order.entries[11].occurrence),
                Some(Placement::Before(order.entries[14].occurrence))
            )
        );
    }
}
