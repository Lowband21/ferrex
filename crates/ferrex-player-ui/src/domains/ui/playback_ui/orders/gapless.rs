//! Preflight one adjacent recording without changing the queue's play or
//! writing a position. Only the matching native decoder boundary commits it.
use super::*;

#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Transition {
    start: Start,
    source: Option<OrderSource>,
    shape: u64,
}

fn active(state: &State) -> Option<&Queue> {
    let player = &state.domains.player.state;
    // A channel advances on a server directive. A lookahead alone has no authority.
    if state.orders.station.active()
        || !owns(state)
        || !offered(state)
        || state.orders.leaving()
        || state.orders.opening.is_some()
        || bridge::sleep_after(state)
        || player.dragging
        || player.seeking
    {
        return None;
    }
    state
        .orders
        .current
        .as_ref()
        .filter(|q| q.writer.failure.is_none())
}

impl Transition {
    pub(crate) fn candidate(state: &State) -> Option<Self> {
        let q = active(state)?;
        let now = bridge::playing(state)?;
        let proposal = Self::following(q, now)?;
        proposal.fits_queue(q).then_some(proposal)
    }

    fn following(q: &Queue, now: ItemRef) -> Option<Self> {
        let order = q.order.state();
        let start = q.order.successor(true)?;
        let next = start.entry.target;
        if next.kind != QueueMedia::Catalog
            || next.reference.library != now.library
            || next.reference == now
            || start.cursor.position_ms != 0
            || order.current()?.target.reference != now
            || start.entry.block.is_some_and(|id| {
                order.blocks.iter().any(|b| {
                    b.id == id
                        && matches!(
                            b.kind,
                            PlayBlockKind::Season | PlayBlockKind::Story
                        )
                })
            })
        {
            return None;
        }
        Some(Self {
            start,
            source: order.source,
            shape: q.shape,
        })
    }

    fn fits_queue(&self, q: &Queue) -> bool {
        let order = q.order.state();
        q.managed
            && q.shape == self.shape
            && order.id == self.start.order
            && order.source == self.source
            && order.cursor.is_some_and(|c| {
                !c.finished
                    && Some(c.play) == self.start.previous
                    && q.running.is_some_and(|r| r.play == c.play)
            })
    }

    pub(crate) fn fits(&self, state: &State) -> bool {
        active(state).is_some_and(|q| self.fits_queue(q))
    }

    pub(crate) fn target(self) -> ItemRef {
        self.start.entry.target.reference
    }

    pub(crate) async fn authorize(
        self,
        connection: CatalogConnection,
        grant: FeatureGrant,
    ) -> Option<(Start, Option<OrderSource>)> {
        if let Some(source) = self.source {
            switch::verify(connection, grant, source, false)
                .await
                .ok()?;
        }
        Some((self.start, self.source))
    }

    fn commit(self, q: &mut Queue, version: Uuid) -> bool {
        if !self.fits_queue(q)
            || q.order
                .successor(true)
                .is_none_or(|s| s.entry != self.start.entry)
            || !q.order.acknowledge_selected(self.start, version)
        {
            return false;
        }
        q.running.as_mut().unwrap().play = self.start.cursor.play;
        q.advanced();
        true
    }

    // Report the binding's history choice only after the native transition.
    pub(crate) fn advance(
        self,
        state: &mut State,
        version: Uuid,
    ) -> Option<bool> {
        if !self.fits(state)
            || !self.commit(state.orders.current.as_mut()?, version)
        {
            return None;
        }
        Some(self.source.is_some_and(|s| !s.record_history))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ferrex_core::api::types::catalog::ItemId;

    fn add(q: &mut Queue, library: u128, item: u128, place: Place) {
        let target = PlayTarget::catalog(ItemRef {
            library: LibraryId(Uuid::from_u128(library)),
            item: ItemId(Uuid::from_u128(item)),
        });
        assert!(q.append(
            Selection::single(target, format!("Recording {item}")),
            place
        ));
    }

    #[test]
    fn native_boundary_owns_one_play_and_a_late_answer_cannot_skip_a_new_insert()
     {
        let mut q = Queue::default();
        for n in 1..=3 {
            add(&mut q, 4, n, Place::Append);
        }
        let first = q.order.resume().unwrap();
        assert!(q.order.acknowledge(first));
        q.running = Some(Running {
            attempt: 123,
            play: first.cursor.play,
        });
        let now = first.entry.target.reference;
        let stale = Transition::following(&q, now).unwrap();
        assert!(q.order.checkpoint(first.cursor.play, 1467));
        assert!(stale.fits_queue(&q));
        add(&mut q, 4, 7, Place::Next);
        let version = Uuid::new_v4();
        assert!(!stale.commit(&mut q, version));
        assert_eq!(q.order.state().cursor.unwrap().play, first.cursor.play);
        let correct = Transition::following(&q, now).unwrap();
        assert_eq!(correct.target().item.0, Uuid::from_u128(7));
        assert!(correct.commit(&mut q, version));
        assert!(!correct.commit(&mut q, version));
        assert_eq!(
            q.order.state().current().unwrap().target.version,
            Some(version)
        );
        assert_eq!(q.running.unwrap().attempt, 123);
        assert_eq!(q.running.unwrap().play, correct.start.cursor.play);
        assert_eq!(q.order.state().cursor, Some(correct.start.cursor));
        assert_eq!(q.order.successor(true).unwrap().entry, stale.start.entry);
        assert!(q.order.ended(first.cursor.play, true).is_none());
    }

    #[test]
    fn repeat_and_cross_library_targets_take_the_normal_acknowledged_open_path()
    {
        let mut q = Queue::default();
        add(&mut q, 4, 1, Place::Append);
        add(&mut q, 5, 2, Place::Append);
        let first = q.order.resume().unwrap();
        assert!(q.order.acknowledge(first));
        let now = first.entry.target.reference;
        assert!(Transition::following(&q, now).is_none());
        add(&mut q, 4, 1, Place::Next);
        assert!(Transition::following(&q, now).is_none());
    }
}
