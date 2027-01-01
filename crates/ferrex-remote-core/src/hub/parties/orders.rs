//! A private working order becomes a temporary programme. Only the hub holds
//! the original selectors. Every transition asks the authenticated resolver
//! for the exact cut and a fresh decision for each account.
use super::*;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct OrderSource {
    /// For native source groups, bind the collection owner and whether
    /// the audience was public. A rename or reorder need not end the run.
    pub programme: Option<ProgrammeKey>,
    pub listed: Option<(Uuid, bool)>,
    pub owner: Uuid,
    pub collection: Option<Uuid>,
    pub revision: Option<i64>,
    pub station: Option<Uuid>,
    pub record_history: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct OrderItem {
    pub library: Uuid,
    pub item: Uuid,
    /// None for a catalog recording or catalog video.
    pub episode: Option<bool>,
    pub version: Option<Uuid>,
    pub position_us: u64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OrderPlan {
    pub programme: Option<ProgrammeBinding>,
    /// Server-only session resolved from an acknowledged private receipt.
    pub prior_session: Option<Uuid>,
    pub source: OrderSource,
    pub items: std::sync::Arc<[OrderItem]>,
    pub index: usize,
    pub repeat_one: bool,
    pub wrap: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OrderCheck {
    List {
        collection: Uuid,
        revision: u64,
    },
    Programme {
        channel: Uuid,
        directive: Uuid,
        prior_credit: Option<Uuid>,
    },
    Start {
        order: Uuid,
        prior_credit: Option<Uuid>,
        revision: i64,
        play: Uuid,
    },
    Current {
        source: OrderSource,
        entry: OrderItem,
        occurrence: Uuid,
        target: PartyTarget,
        waiting: bool,
        queued: Vec<(Uuid, PartyTarget, OrderItem)>,
        preview: Option<std::sync::Arc<[OrderItem]>>,
    },
    Advance {
        source: OrderSource,
        entry: OrderItem,
        viewers: Vec<PartyViewer>,
    },
}

#[derive(Debug, Clone)]
pub struct OrderGrant {
    pub plan: Option<OrderPlan>,
    pub music: Option<PlaylistLink>,
    pub excluded: Vec<Uuid>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub(super) enum Candidate {
    Slot(usize),
    Once(Uuid, OrderItem),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(super) struct Run {
    pub ordinal: Option<u32>,
    // A brief sync correction on the same host, connection and
    // occurrence does not invalidate the reader's Join choice.
    // A link only exists in this hub. A restored host must report again.
    #[serde(skip)]
    pub ready_host: Option<(DeviceKey, LinkId, Uuid)>,
    pub plan: OrderPlan,
    pub music: Option<PlaylistLink>,
    pub waiting: Vec<Uuid>,
    current: OrderItem,
    blocked: Option<Candidate>,
    can_continue: bool,
}

impl Run {
    pub(super) fn for_restart(&self) -> Option<Self> {
        self.plan.programme.as_ref()?;
        let mut snapshot = self.clone();
        snapshot.ready_host = None;
        Some(snapshot)
    }

    pub(super) fn restartable(&self, room: Uuid, owner: Uuid) -> bool {
        let Some(programme) = &self.plan.programme else {
            return false;
        };
        programme.accepts(&self.plan, room, owner)
            && self.ordinal.is_none()
            && self.waiting.is_empty()
            && self.blocked.is_none_or(|blocked| match blocked {
                Candidate::Slot(i) => i < self.plan.items.len(),
                Candidate::Once(id, _) => !id.is_nil(),
            })
    }

    pub(super) fn open(grant: &mut PartyGrant, owner: Uuid) -> Option<Self> {
        let ChannelGrant::Order(answer) = grant.live.take()? else {
            return None;
        };
        let plan = answer.plan?;
        let current = *plan.items.get(plan.index)?;
        if match plan.programme.as_ref() {
            Some(binding) => !binding.accepts(&plan, grant.room, owner),
            None => plan.source.programme.is_some(),
        } || owner != plan.source.owner
            || !answer.excluded.is_empty()
            || grant.media.is_none()
        {
            return None;
        }
        Some(Self {
            ordinal: None,
            ready_host: None,
            plan,
            current,
            music: answer.music,
            waiting: Vec::new(),
            blocked: None,
            can_continue: false,
        })
    }

    fn slot(&self, previous: bool, finished: bool) -> Option<Candidate> {
        // Scheduled progression is forward-only, including during inserts.
        if previous && self.plan.programme.is_some() {
            return None;
        }
        let n = self.plan.items.len();
        let i = self.plan.index;
        let index = if finished && self.plan.repeat_one {
            i
        } else if previous {
            i.checked_sub(1)
                .or_else(|| self.plan.wrap.then_some(n - 1))?
        } else if i + 1 < n {
            i + 1
        } else if self.plan.wrap {
            0
        } else {
            return None;
        };
        Some(Candidate::Slot(index))
    }

    fn item(&self, candidate: Candidate) -> OrderItem {
        match candidate {
            Candidate::Slot(i) => self.plan.items[i],
            Candidate::Once(_, entry) => entry,
        }
    }
}

impl Entry {
    fn order_item(&self) -> OrderItem {
        self.order.unwrap_or(OrderItem {
            library: Uuid::nil(),
            item: self.target.item,
            episode: Some(self.target.episode),
            version: Some(self.target.file),
            position_us: 0,
        })
    }
}

impl Room {
    pub(super) fn scheduled(&self) -> bool {
        self.order
            .as_ref()
            .is_some_and(|r| r.plan.programme.is_some())
    }

    pub(super) fn excluded(&self, key: DeviceKey) -> bool {
        self.order
            .as_ref()
            .is_some_and(|o| o.waiting.contains(&key.account_id))
    }

    pub(super) fn order_link(&self, key: DeviceKey) -> Option<OrderLink> {
        let run = self.order.as_ref()?;
        let waiting = self.excluded(key);
        Some(OrderLink {
            listed: run.plan.source.listed.is_some(),
            record_history: run.plan.source.record_history,
            previous: !waiting && run.slot(true, false).is_some(),
            next: !waiting
                && (!self.queue.is_empty() || run.slot(false, false).is_some()),
            music: if waiting { None } else { run.music },
            waiting_for_access: waiting,
            can_continue: self.host == key && run.can_continue,
        })
    }

    pub(super) fn order_check(
        &self,
        key: DeviceKey,
        preview: bool,
    ) -> Option<OrderCheck> {
        let run = self.order.as_ref()?;
        Some(OrderCheck::Current {
            source: run.plan.source,
            entry: run.current,
            occurrence: self.occurrence?,
            target: self.target()?,
            waiting: self.excluded(key),
            queued: self
                .queue
                .iter()
                .map(|e| (e.id, e.target, e.order_item()))
                .collect(),
            preview: preview.then(|| run.plan.items.clone()),
        })
    }

    pub(super) fn order_successor(&self, seat: &Screen) -> bool {
        self.order.is_none()
            || (!self.excluded(seat.key)
                && (!self.listed()
                    || seat.key.account_id == self.host.account_id)
                && seat.link.is_some()
                && matches!(
                    seat.health,
                    PartyHealth::Ready | PartyHealth::BestEffort
                ))
    }

    fn candidate(&self, previous: bool, finished: bool) -> Option<Candidate> {
        if !previous && let Some(e) = self.queue.first() {
            return Some(Candidate::Once(e.id, e.order_item()));
        }
        self.order.as_ref()?.slot(previous, finished)
    }

    fn consume(&mut self, next: Candidate, skipped: bool) {
        if let Some(binding) =
            self.order.as_mut().and_then(|r| r.plan.programme.as_mut())
        {
            binding.advanced(!skipped && matches!(next, Candidate::Slot(_)));
        }
        match next {
            Candidate::Once(..) => self.take_entry(0),
            Candidate::Slot(i) => self.order.as_mut().unwrap().plan.index = i,
        }
    }
}

impl HubCore {
    pub(super) fn start_order(
        &mut self,
        link: LinkId,
        request: Uuid,
        action: OrderCheck,
        position_us: u64,
        playing: bool,
        now: Now,
    ) {
        let check = self.next_check(PartyLookup::Order(action));
        self.parties.pending.insert(
            link,
            PendingAccess {
                request,
                check: check.clone(),
                probe: None,
                deadline: now.us.saturating_add(ACCESS_TIMEOUT),
                admission: Admission::Create {
                    position_us,
                    shared: false,
                    automatic: false,
                    playing_since: playing.then_some(now.us),
                },
            },
        );
        self.effects.push(Effect::CheckParty { link, check });
    }

    /// A delivery needs the current cut and its source policy only. Never
    /// attach the rest of the order to a request for a single resource.
    pub fn order_admission(
        &self,
        key: DeviceKey,
    ) -> Option<(bool, PartyCheck)> {
        let room =
            self.parties.rooms.get(self.parties.membership.get(&key)?)?;
        let run = room.order.as_ref()?;
        if room.excluded(key) {
            return None;
        }
        let id = room.occurrence?;
        let current = OrderCheck::Current {
            source: run.plan.source,
            entry: run.current,
            occurrence: id,
            target: room.target()?,
            waiting: false,
            queued: Vec::new(),
            preview: None,
        };
        Some((
            room.host == key,
            PartyCheck {
                id,
                lookup: Box::new(PartyLookup::Order(current)),
            },
        ))
    }

    pub fn order_history_session(&self, key: DeviceKey) -> Option<Uuid> {
        let room =
            self.parties.rooms.get(self.parties.membership.get(&key)?)?;
        let plan = &room.order.as_ref()?.plan;
        if plan.source.owner == key.account_id
            && room.occurrence == Some(room.id)
            && plan.source.record_history
        {
            plan.prior_session
        } else {
            None
        }
    }

    pub fn order_delivery(&self, key: DeviceKey) -> Option<PlaylistLink> {
        let room =
            self.parties.rooms.get(self.parties.membership.get(&key)?)?;
        room.order_link(key)?.music
    }

    pub(super) fn order_request(
        &mut self,
        link: LinkId,
        intent: IntentKey,
        id: Uuid,
        request: &PartyRequest,
        now: Now,
    ) -> bool {
        let r = &self.parties.rooms[&id];
        let Some(run) = &r.order else { return false };
        let key = intent.controller;
        let host = key == r.host;
        let reject = |hub: &mut Self| {
            hub.refuse_party(link, intent.id, PartyProblem::Changed, now);
            true
        };
        if r.excluded(key)
            || (r.scheduled() && matches!(request, PartyRequest::Share { .. }))
            || (r.listed()
                && (matches!(request, PartyRequest::Transfer { .. })
                    || self.devices[&key].party_version
                        < SCHEDULED_ROOM_VERSION
                        && matches!(
                            request,
                            PartyRequest::OrderInsert { .. }
                                | PartyRequest::Choose { .. }
                                | PartyRequest::Edit { .. }
                                | PartyRequest::Find { .. }
                        )))
        {
            return reject(self);
        }
        if self.parties.advances.contains_key(&id)
            && matches!(
                request,
                PartyRequest::OrderStep { .. }
                    | PartyRequest::Finished { .. }
                    | PartyRequest::Edit { .. }
                    | PartyRequest::Share { .. }
                    | PartyRequest::Transfer { .. }
                    | PartyRequest::OrderInsert { .. }
                    | PartyRequest::Choose { .. }
            )
        {
            return reject(self);
        }
        let mut proceed = false;
        let next = match *request {
            PartyRequest::OrderInsert {
                room,
                occurrence,
                revision,
                library,
                item,
                version,
                episode,
            } if room == id
                && r.occurrence == Some(occurrence)
                && revision == r.revision
                && !item.is_nil()
                && !library.is_nil()
                && !r.blocked
                && (host || r.shared)
                && r.queue.len() < PARTY_QUEUE_LIMIT
                && !self.parties.retired.contains(&intent) =>
            {
                let lookup = PartyLookup::Order(OrderCheck::Advance {
                    source: run.plan.source,
                    viewers: r.viewers(),
                    entry: OrderItem {
                        library,
                        item,
                        version,
                        episode,
                        position_us: 0,
                    },
                });
                self.check_selection(
                    link,
                    id,
                    (intent.id, now.us),
                    programme::Operation::Insert { revision },
                    lookup,
                    now,
                );
                return true;
            }
            PartyRequest::OrderStep {
                room,
                occurrence,
                revision,
                action,
            } if room == id
                && r.occurrence == Some(occurrence)
                && revision == r.revision =>
            {
                match action {
                    OrderAction::Continue
                        if host && r.blocked && run.can_continue =>
                    {
                        proceed = true;
                        run.blocked
                    }
                    OrderAction::Skip if host && r.blocked => {
                        let Some(blocked) = run.blocked else {
                            return reject(self);
                        };
                        let r = self.parties.rooms.get_mut(&id).unwrap();
                        r.consume(blocked, true);
                        r.order.as_mut().unwrap().blocked = None;
                        r.revision += 1;
                        r.candidate(false, false)
                    }
                    OrderAction::Next | OrderAction::Previous
                        if !r.blocked && (host || r.shared) =>
                    {
                        let Some(next) =
                            r.candidate(action == OrderAction::Previous, false)
                        else {
                            return reject(self);
                        };
                        Some(next)
                    }
                    _ => return reject(self),
                }
            }
            PartyRequest::Finished {
                room,
                occurrence,
                revision,
            } if room == id
                && !r.blocked
                && r.occurrence == Some(occurrence) =>
            {
                if !r.accepts_finish(key, revision, now) {
                    return true;
                }
                r.candidate(false, true)
            }
            PartyRequest::Stop { room, revision }
                if host && room == id && revision == r.revision =>
            {
                self.end_party(id, now);
                return true;
            }
            PartyRequest::Choose {
                choice: PartyChoice::Item { .. },
                play: false,
                room,
                revision,
            } if !r.blocked
                && (host || r.shared)
                && room == id
                && revision == r.revision =>
            {
                return false;
            }
            PartyRequest::Report { .. }
            | PartyRequest::Find { .. }
            | PartyRequest::Share { .. }
            | PartyRequest::Watching { .. }
            | PartyRequest::Transfer { .. }
            | PartyRequest::Control { .. } => return false,
            PartyRequest::Edit { .. } if !r.blocked => return false,
            _ => return reject(self),
        };
        let Some(next) = next else {
            // Natural completion or confirmed Skip of the last scheduled
            // slot. Explicit Stop above keeps the interrupted position.
            if let Some(binding) = self
                .parties
                .rooms
                .get_mut(&id)
                .and_then(|r| r.order.as_mut())
                .and_then(|run| run.plan.programme.as_mut())
            {
                binding.advanced(false);
            }
            self.end_party(id, now);
            return true;
        };
        self.resolve_order(id, link, intent.id, next, proceed, now);
        true
    }

    pub(super) fn resolve_order(
        &mut self,
        id: Uuid,
        link: LinkId,
        request: Uuid,
        next: Candidate,
        proceed: bool,
        now: Now,
    ) {
        let r = self.parties.rooms.get_mut(&id).unwrap();
        let run = r.order.as_ref().unwrap();
        let lookup = PartyLookup::Order(OrderCheck::Advance {
            source: run.plan.source,
            entry: run.item(next),
            viewers: r.viewers(),
        });
        let action = programme::Operation::Order {
            revision: r.revision,
            queue: r.queue_revision,
            next,
            proceed,
        };
        self.check_selection(link, id, (request, now.us), action, lookup, now);
    }

    pub(super) fn apply_order(
        &mut self,
        id: Uuid,
        action: programme::Operation,
        check: PartyCheck,
        grant: Option<PartyGrant>,
        now: Now,
    ) {
        let programme::Operation::Order {
            revision,
            queue,
            next,
            proceed,
        } = action
        else {
            return;
        };
        let PartyLookup::Order(OrderCheck::Advance { viewers, entry, .. }) =
            *check.lookup
        else {
            return;
        };
        let Some(r) = self.parties.rooms.get_mut(&id) else {
            return;
        };
        if r.revision != revision {
            if r.blocked
                && let Some(run) = &mut r.order
                && run.blocked.is_none()
            {
                run.blocked = Some(next);
                run.can_continue = false;
                self.broadcast_party(id, now);
            }
            return;
        }
        let unchanged = r.viewers() == viewers && r.queue_revision == queue;
        if !unchanged && let Some(link) = r.screens.iter().find_map(|s| s.link)
        {
            self.resolve_order(id, link, Uuid::nil(), next, false, now);
            return;
        }
        let result = grant
            .and_then(|g| {
                let ChannelGrant::Order(answer) = g.live? else {
                    return None;
                };
                Some((g.media?, answer))
            })
            .filter(|(_, answer)| {
                unchanged && !answer.excluded.contains(&r.host.account_id)
            });
        let can_continue = result.is_some();
        if let Some((media, answer)) =
            result.filter(|(_, a)| proceed || a.excluded.is_empty())
        {
            r.consume(next, false);
            let run = r.order.as_mut().unwrap();
            run.current = entry;
            run.waiting = answer.excluded;
            run.music = answer.music;
            run.blocked = None;
            run.can_continue = false;
            r.replace(
                now,
                Some(check.id),
                Some(media),
                None,
                entry.position_us,
            );
            r.timeline.rate_ppm = 0;
            r.awaiting_output = true;
            for s in &mut r.screens {
                if r.order
                    .as_ref()
                    .unwrap()
                    .waiting
                    .contains(&s.key.account_id)
                {
                    s.health = PartyHealth::Browsing;
                }
            }
            self.parties.membership_revision += 1;
        } else {
            // No preview of the candidate is stored in the room or sent
            // to guests. A confirmation always repeats the access lookup.
            let run = r.order.as_mut().unwrap();
            run.blocked = Some(next);
            run.can_continue = can_continue;
            r.blocked = true;
            r.awaiting_output = false;
            r.anchor(now, false, None);
        }
        self.broadcast_party(id, now);
    }
}
