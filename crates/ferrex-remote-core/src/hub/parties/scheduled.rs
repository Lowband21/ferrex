//! A renderer's private channel lends its scheduled slots to the group.
//! Only the resolver of that account's installed channel can supply this
//! binding. A one-off can have the same file as the next scheduled slot.
use super::*;
use std::sync::Arc;

#[derive(
    Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize,
)]
pub struct ProgrammeKey {
    pub room: Uuid,
    pub channel: Uuid,
    pub session: Uuid,
}

#[derive(Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ProgrammeBinding {
    pub owner: Uuid,
    pub channel: Uuid,
    pub session: Uuid,
    slots: Arc<[Uuid]>,
    // Once the current scheduled slot has been consumed, its successor
    // is the resume point. No clock is due until that slot takes over.
    #[serde(default)]
    between: bool,
}

impl std::fmt::Debug for ProgrammeBinding {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ProgrammeBinding")
            .field("slots", &self.slots.len())
            .field("between", &self.between)
            .finish_non_exhaustive()
    }
}

impl ProgrammeBinding {
    pub fn new(
        owner: Uuid,
        channel: Uuid,
        session: Uuid,
        slots: Vec<Uuid>,
    ) -> Option<Self> {
        let result = Self {
            owner,
            channel,
            session,
            slots: slots.into(),
            between: false,
        };
        result.valid(owner, result.slots.len()).then_some(result)
    }

    pub(super) fn valid(&self, owner: Uuid, len: usize) -> bool {
        self.owner == owner
            && !owner.is_nil()
            && !self.channel.is_nil()
            && !self.session.is_nil()
            && len > 0
            && self.slots.len() == len
            && self.slots.iter().all(|id| !id.is_nil())
            && self
                .slots
                .iter()
                .collect::<std::collections::BTreeSet<_>>()
                .len()
                == len
    }

    pub(super) fn accepts(
        &self,
        plan: &OrderPlan,
        room: Uuid,
        owner: Uuid,
    ) -> bool {
        self.valid(owner, plan.items.len())
            && plan.index < self.slots.len()
            && plan.source.owner == owner
            && !room.is_nil()
            && plan.source.programme
                == Some(ProgrammeKey {
                    room,
                    channel: self.channel,
                    session: self.session,
                })
            && plan.source.listed.is_none()
            && plan.source.station.is_none()
            && plan.source.collection.is_none()
            && plan.source.revision.is_none()
            && !plan.repeat_one
            && !plan.wrap
    }

    fn current(&self, index: usize) -> Option<Uuid> {
        self.slots
            .get(index.checked_add(usize::from(self.between))?)
            .copied()
    }

    // Use the decision that consumed the slot. Target equality cannot
    // distinguish a scheduled repeat from a one-time request.
    pub(super) fn advanced(&mut self, scheduled: bool) {
        self.between = !scheduled;
    }
}

impl Room {
    pub(in crate::hub::parties) fn programme_cursor(
        &self,
    ) -> Option<(&ProgrammeBinding, Option<Uuid>, bool)> {
        let plan = &self.order.as_ref()?.plan;
        let bound = plan.programme.as_ref()?;
        (plan.index < bound.slots.len())
            .then(|| (bound, bound.current(plan.index), bound.between))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn programme_marks_the_next_turn_during_a_request_and_never_borrows_its_time()
     {
        let id = Uuid::from_u128;
        let make = |slots| ProgrammeBinding::new(id(1), id(2), id(3), slots);
        assert!(make(vec![]).is_none());
        assert!(make(vec![id(4), id(4)]).is_none());
        assert!(make(vec![Uuid::nil()]).is_none());
        let mut slots = make(vec![id(4), id(5)]).unwrap();
        assert!(!slots.valid(id(9), 2));
        assert!(!slots.valid(id(1), 1));
        assert_eq!(slots.current(0), Some(id(4)));
        slots.advanced(false);
        assert_eq!(slots.current(0), Some(id(5)));
        slots.advanced(false);
        assert_eq!(slots.current(0), Some(id(5)));
        let restored: ProgrammeBinding =
            serde_json::from_slice(&serde_json::to_vec(&slots).unwrap())
                .unwrap();
        assert!(restored.between);
        assert_eq!(restored.current(0), Some(id(5)));
        slots.advanced(true);
        assert_eq!(slots.current(1), Some(id(5)));
        slots.advanced(false);
        assert_eq!(slots.current(1), None);
    }
}
