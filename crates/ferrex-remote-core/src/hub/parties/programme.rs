//! The room owns the sequence. Database lookups run on an authenticated
//! link, never in the hub. Check the audience and the command's preconditions
//! again when an answer arrives. No play or queue operation is retried by a
//! reconnecting client.
use super::*;
use serde::{Deserialize, Serialize};

/// A party between two titles has nothing to show meanwhile, so it does not
/// wait for the server for long.
pub(super) const ADVANCE_LIMIT: u64 = 30 * SECOND;
pub(super) const ADVANCE_RETRY: u64 = SECOND;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChannelRef {
    pub owner: Uuid,
    pub id: Uuid,
    pub revision: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChannelItem {
    pub item: Uuid,
    pub episode: bool,
    pub position_us: u64,
}

/// A private, read-only copy of a lineup, with no solo tickets or cursors.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PartyChannel {
    pub source: ChannelRef,
    pub title: Text,
    pub remaining: VecDeque<ChannelItem>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum PartySource {
    Item(PartyTarget),
    Tune(ChannelRef),
    Next(ChannelRef, ChannelItem),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PartyViewer {
    pub account: Uuid,
    pub hosting: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PartyLookup {
    Order(OrderCheck),
    Channel {
        channel: Uuid,
        action: ChannelCheck,
        /// Server-selected room identity. Never accepted from the peer.
        private_run: Option<Uuid>,
        /// Only try the Music resolver when the initiating player can
        /// authenticate a recording. An old tune must never start a run.
        listening: bool,
        /// The title already plays there, and belongs to this group.
        adopting: bool,
        viewers: Vec<PartyViewer>,
    },
    Admission {
        target: Option<PartyTarget>,
        /// The title already plays there, and belongs to this room.
        adopting: bool,
        queued: Vec<(Uuid, PartyTarget)>,
    },
    Catalog {
        catalog: PartyCatalog,
        offset: u32,
    },
    Selection {
        source: PartySource,
        viewers: Vec<PartyViewer>,
    },
}

impl PartyLookup {
    /// Whether the answer also takes a channel to another programme. If that
    /// is cut off, nobody knows whether the step was taken.
    pub fn takes_step(&self) -> bool {
        matches!(
            self,
            Self::Channel {
                action: ChannelCheck::Step { .. }
                    | ChannelCheck::Finished { .. }
                    | ChannelCheck::Pick { .. },
                ..
            }
        )
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Entry {
    #[serde(skip)]
    pub(super) order: Option<OrderItem>,
    pub(super) id: Uuid,
    title: Text,
    source: PartySource,
    pub(super) target: PartyTarget,
}

#[derive(Debug, Clone, Copy)]
pub(super) enum Operation {
    Insert {
        revision: u64,
    },
    Order {
        revision: u64,
        queue: u64,
        next: orders::Candidate,
        proceed: bool,
    },
    Find,
    Append,
    Play {
        revision: u64,
        entry: Option<Uuid>,
    },
    Advance {
        occurrence: Uuid,
        entry: Option<Uuid>,
    },
}

#[derive(Debug)]
pub(super) struct PendingSelection {
    link: LinkId,
    room: Uuid,
    check: PartyCheck,
    request: Uuid,
    action: Operation,
    deadline: u64,
    /// When the request, or the end of the title before, arrived.
    since: u64,
    /// The server could not look. The room's next title is tried again then.
    retry: Option<u64>,
}

impl Room {
    pub(super) fn target(&self) -> Option<PartyTarget> {
        self.media.as_ref().map(PartyMedia::target)
    }

    pub(super) fn programme(&self, key: DeviceKey) -> Option<PartyProgramme> {
        if self.version < 2 {
            return None;
        }
        let seat = self.screens.iter().find(|s| s.key == key)?;
        Some(PartyProgramme {
            order: self.order_link(key),
            occurrence: self.occurrence.filter(|_| !self.excluded(key)),
            live: self.live.as_ref().map(|c| c.link),
            channel: self
                .live
                .as_ref()
                .map(|c| c.title.clone())
                .or_else(|| self.channel.as_ref().map(|c| c.title.clone())),
            queue_revision: self.queue_revision,
            queue: self
                .queue
                .iter()
                .filter(|e| {
                    !self.excluded(key)
                        && (self.order.is_none()
                            || seat.visible.contains(&e.id))
                })
                .map(|e| {
                    let channel = matches!(e.source, PartySource::Tune(_));
                    PartyEntry {
                        id: e.id,
                        title: seat
                            .visible
                            .contains(&e.id)
                            .then(|| e.title.clone()),
                        channel,
                    }
                })
                .collect(),
            blocked: self.blocked,
        })
    }

    pub(super) fn viewers(&self) -> Vec<PartyViewer> {
        let mut viewers = Vec::with_capacity(self.screens.len());
        for s in &self.screens {
            let viewer = PartyViewer {
                account: s.key.account_id,
                hosting: s.key == self.host,
            };
            if !viewers.contains(&viewer) {
                viewers.push(viewer);
            }
        }
        viewers
    }

    pub(super) fn replace(
        &mut self,
        now: Now,
        occurrence: Option<Uuid>,
        media: Option<PartyMedia>,
        channel: Option<PartyChannel>,
        position_us: u64,
    ) {
        self.occurrence = occurrence;
        self.channel = channel;
        self.media = media;
        self.blocked = false;
        self.awaiting_output = false;
        self.adrift = None;
        self.anchor(now, self.media.is_some(), Some(position_us));
        for s in &mut self.screens {
            s.health = if s.link.is_none() {
                PartyHealth::Reconnecting
            } else if self.media.is_some() {
                PartyHealth::Loading
            } else {
                PartyHealth::Browsing
            };
        }
    }

    pub(super) fn take_entry(&mut self, index: usize) {
        let entry = self.queue.remove(index);
        for screen in &mut self.screens {
            screen.visible.retain(|id| *id != entry.id);
        }
        self.queue_revision += 1;
    }

    fn edit(
        &mut self,
        entry: Uuid,
        change: PartyEdit,
    ) -> Result<(), PartyProblem> {
        let index = self
            .queue
            .iter()
            .position(|e| e.id == entry)
            .ok_or(PartyProblem::Changed)?;
        match change {
            PartyEdit::Earlier if index > 0 => {
                self.queue.swap(index, index - 1)
            }
            PartyEdit::Later if index + 1 < self.queue.len() => {
                self.queue.swap(index, index + 1)
            }
            PartyEdit::Remove => {
                self.take_entry(index);
                return Ok(());
            }
            _ => return Err(PartyProblem::Changed),
        }
        self.queue_revision += 1;
        Ok(())
    }

    pub(super) fn watching(&mut self, key: DeviceKey, watching: bool) -> bool {
        let Some(s) = self.screens.iter_mut().find(|s| s.key == key) else {
            return false;
        };
        if (s.health == PartyHealth::Browsing) != watching {
            return false;
        }
        s.health = if watching {
            PartyHealth::Loading
        } else {
            PartyHealth::Browsing
        };
        true
    }

    fn next_source(&self) -> Option<(PartySource, Option<Uuid>)> {
        if let Some(channel) = &self.channel
            && let Some(&item) = channel.remaining.front()
        {
            return Some((PartySource::Next(channel.source, item), None));
        }
        self.queue.first().map(|e| (e.source, Some(e.id)))
    }

    /// An output reports actual EOF, never a watch-history threshold. A
    /// restricted viewer cannot skip a playing host. If the host has closed
    /// the renderer the remaining screens can carry the programme forward.
    ///
    /// A title can also end on a screen whose connection is away. If somebody
    /// paused or went back since, it has to be over by the clock as well.
    pub(super) fn accepts_finish(
        &self,
        key: DeviceKey,
        revision: u64,
        now: Now,
    ) -> bool {
        if !self
            .screens
            .iter()
            .any(|s| s.key == key && s.health != PartyHealth::Browsing)
        {
            return false;
        }
        let current = revision >= self.acted;
        if current && key == self.host {
            return true;
        }
        let position = match self.adrift {
            Some(seen) if current => seen.furthest(now),
            _ => self.timeline.position_at(now.us),
        };
        let near_end = self
            .media
            .as_ref()
            .and_then(|m| m.duration_us)
            .is_some_and(|end| position.saturating_add(1_000_000) >= end);
        // Durations can be missing or longer than the actual decode. The last
        // remaining output may finish the item without a metadata estimate.
        let last_output = current
            && self.screens.iter().all(|s| {
                s.key == key
                    || s.link.is_none()
                    || s.health == PartyHealth::Browsing
            });
        self.playing() && (near_end || last_output)
    }
}

impl HubCore {
    pub(super) fn next_check(&mut self, lookup: PartyLookup) -> PartyCheck {
        self.parties.checks += 1;
        PartyCheck {
            id: Uuid::new_v5(&self.boot_id, &self.parties.checks.to_be_bytes()),
            lookup: Box::new(lookup),
        }
    }

    pub(super) fn programme_request(
        &mut self,
        link: LinkId,
        intent: IntentKey,
        room: Uuid,
        request: &PartyRequest,
        now: Now,
    ) -> bool {
        let key = intent.controller;
        let id = intent.id;
        let r = self.parties.rooms.get_mut(&room).unwrap();
        let host = r.host == key;
        let result = match *request {
            PartyRequest::Watching {
                room: target,
                occurrence,
                watching,
            } if target == room && Some(occurrence) == r.occurrence => {
                if r.watching(key, watching) {
                    // Only a local dismissal can park an unwatched timeline.
                    // EOF below has its own authority to advance the queue.
                    if !watching && !self.parties.advances.contains_key(&room) {
                        r.pause_if_browsing(now);
                    }
                    self.parties.membership_revision += 1;
                    self.broadcast_party(room, now);
                }
                if watching {
                    // The actor binds membership to the occurrence before
                    // delivering this acknowledgment to the returning player.
                    self.party_send(
                        link,
                        PartyEvent::Watching { request: id },
                        now,
                    );
                }
                return true;
            }
            PartyRequest::Finished {
                room: target,
                occurrence,
                revision,
            } if target == room && Some(occurrence) == r.occurrence => {
                let advance = r.accepts_finish(key, revision, now);
                if r.watching(key, false) {
                    if !advance && !self.parties.advances.contains_key(&room) {
                        r.pause_if_browsing(now);
                    }
                    self.parties.membership_revision += 1;
                    self.broadcast_party(room, now);
                }
                if advance && !self.parties.advances.contains_key(&room) {
                    self.advance_programme(room, link, now.us, now);
                }
                return true;
            }
            PartyRequest::Stop {
                room: target,
                revision,
            } if target == room && revision == r.revision => {
                if !host {
                    Err(PartyProblem::HostOnly)
                } else {
                    self.parties.advances.remove(&room);
                    r.replace(now, None, None, None, 0);
                    self.parties.membership_revision += 1;
                    Ok(())
                }
            }
            PartyRequest::Edit {
                room: target,
                queue_revision,
                entry,
                change,
            } if target == room && queue_revision == r.queue_revision => {
                if !host {
                    Err(PartyProblem::HostOnly)
                } else {
                    r.edit(entry, change)
                }
            }
            PartyRequest::Find {
                room: target,
                ref catalog,
                offset,
            } if target == room
                && match catalog {
                    PartyCatalog::Playlist {
                        channel,
                        occurrence,
                    } => {
                        r.playlist()
                            && r.occurrence == Some(*occurrence)
                            && r.live
                                .as_ref()
                                .is_some_and(|v| v.link.channel == *channel)
                    }
                    _ => offset <= 100_000 && !r.playlist(),
                } =>
            {
                let lookup = PartyLookup::Catalog {
                    catalog: catalog.clone(),
                    offset,
                };
                self.check_selection(
                    link,
                    room,
                    (id, now.us),
                    Operation::Find,
                    lookup,
                    now,
                );
                return true;
            }
            PartyRequest::Choose {
                room: target,
                revision,
                ref choice,
                play,
            } if target == room => {
                if play && !host {
                    Err(PartyProblem::HostOnly)
                } else if play && revision != r.revision {
                    Err(PartyProblem::Changed)
                } else if !play && r.queue.len() >= PARTY_QUEUE_LIMIT {
                    Err(PartyProblem::QueueFull)
                } else if self.parties.retired.contains(&intent) {
                    Err(PartyProblem::Changed)
                } else {
                    let (source, entry) = match *choice {
                        PartyChoice::Item { target } => {
                            (PartySource::Item(target), None)
                        }
                        PartyChoice::Channel { channel, revision } => (
                            PartySource::Tune(ChannelRef {
                                owner: key.account_id,
                                id: channel,
                                revision,
                            }),
                            None,
                        ),
                        PartyChoice::Queued { entry } if play => {
                            let Some(found) =
                                r.queue.iter().find(|e| e.id == entry)
                            else {
                                self.refuse_party(
                                    link,
                                    id,
                                    PartyProblem::Changed,
                                    now,
                                );
                                return true;
                            };
                            (found.source, Some(entry))
                        }
                        _ => {
                            self.refuse_party(
                                link,
                                id,
                                PartyProblem::Changed,
                                now,
                            );
                            return true;
                        }
                    };
                    let lookup = PartyLookup::Selection {
                        source,
                        viewers: r.viewers(),
                    };
                    let operation = if play {
                        Operation::Play { revision, entry }
                    } else {
                        Operation::Append
                    };
                    self.check_selection(
                        link,
                        room,
                        (id, now.us),
                        operation,
                        lookup,
                        now,
                    );
                    return true;
                }
            }
            _ => return false,
        };
        match result {
            Ok(()) => self.broadcast_party(room, now),
            Err(problem) => self.refuse_party(link, id, problem, now),
        }
        true
    }

    pub(super) fn check_selection(
        &mut self,
        link: LinkId,
        room: Uuid,
        (request, since): (Uuid, u64),
        action: Operation,
        lookup: PartyLookup,
        now: Now,
    ) {
        let advance = matches!(
            action,
            Operation::Advance { .. } | Operation::Order { .. }
        );
        if !advance && let Some(p) = self.parties.selections.get(&link) {
            if p.request != request {
                self.refuse_party(link, request, PartyProblem::Busy, now);
            }
            return;
        }
        let check = self.next_check(lookup);
        let pending = PendingSelection {
            link,
            room,
            request,
            check: check.clone(),
            action,
            deadline: now.us.saturating_add(ACCESS_TIMEOUT),
            since,
            retry: None,
        };
        if advance {
            self.parties.advances.insert(room, pending);
        } else {
            self.parties.selections.insert(link, pending);
        }
        self.effects.push(Effect::CheckParty { link, check });
    }

    fn stop_at_end(&mut self, room: Uuid, blocked: bool, now: Now) {
        if let Some(r) = self.parties.rooms.get_mut(&room) {
            r.replace(now, None, None, None, 0);
            r.blocked = blocked;
            self.parties.membership_revision += 1;
            self.broadcast_party(room, now);
        }
    }

    fn advance_programme(
        &mut self,
        room: Uuid,
        link: LinkId,
        since: u64,
        now: Now,
    ) {
        let r = &self.parties.rooms[&room];
        let Some(occurrence) = r.occurrence else {
            return;
        };
        let Some((source, entry)) = r.next_source() else {
            self.stop_at_end(room, false, now);
            return;
        };
        let lookup = PartyLookup::Selection {
            source,
            viewers: r.viewers(),
        };
        self.check_selection(
            link,
            room,
            (Uuid::nil(), since),
            Operation::Advance { occurrence, entry },
            lookup,
            now,
        );
    }

    /// The EOF reporter was only lending its authenticated link for the
    /// read. If it leaves, keep the advance with a remaining seat. The old
    /// result is fenced by check ID, even if the same device reconnects.
    pub(super) fn advance_link_lost(
        &mut self,
        room: Uuid,
        link: LinkId,
        now: Now,
    ) {
        self.reassign_private_change(room, link, now);
        if let Some(pending) = self.parties.advances.get_mut(&room)
            && pending.link == link
            && pending.retry.is_none()
        {
            pending.retry = Some(now.us);
            self.retry_advance(room, now);
        }
    }

    /// Every screen may be away for a moment, and the server too. The next
    /// title waits for whichever comes back first.
    fn retry_advance(&mut self, room: Uuid, now: Now) {
        let Some(pending) = self.parties.advances.get(&room) else {
            return;
        };
        if matches!(pending.action, Operation::Order { .. }) {
            let pending = self.parties.advances.remove(&room).unwrap();
            self.apply_order(room, pending.action, pending.check, None, now);
            return;
        }
        let since = pending.since;
        let Operation::Advance { occurrence, .. } = pending.action else {
            return;
        };
        let Some(r) = self
            .parties
            .rooms
            .get(&room)
            .filter(|r| r.occurrence == Some(occurrence))
        else {
            self.parties.advances.remove(&room);
            return;
        };
        if let Some(link) = r.screens.iter().find_map(|s| s.link) {
            self.parties.advances.remove(&room);
            self.advance_programme(room, link, since, now);
        } else if now.us.saturating_sub(since) >= ADVANCE_LIMIT {
            self.parties.advances.remove(&room);
            self.stop_at_end(room, true, now);
        }
    }

    /// Whether the check was for a choice or for a next title.
    pub(super) fn selection_unchecked(
        &mut self,
        link: LinkId,
        check: &PartyCheck,
        now: Now,
    ) -> bool {
        if let Some((&room, pending)) = self
            .parties
            .advances
            .iter_mut()
            .find(|(_, p)| p.link == link && p.check == *check)
        {
            if now.us.saturating_sub(pending.since) < ADVANCE_LIMIT {
                pending.retry = Some(now.us.saturating_add(ADVANCE_RETRY));
            } else {
                self.parties.advances.remove(&room);
                self.stop_at_end(room, true, now);
            }
            return true;
        }
        if self
            .parties
            .selections
            .get(&link)
            .is_none_or(|p| p.check != *check)
        {
            return false;
        }
        let pending = self.parties.selections.remove(&link).unwrap();
        let problem = PartyProblem::Disconnected;
        self.refuse_party(link, pending.request, problem, now);
        true
    }

    pub(super) fn selection_access(
        &mut self,
        link: LinkId,
        check: PartyCheck,
        grant: Option<PartyGrant>,
        now: Now,
    ) {
        let automatic = self.parties.advances.iter().find_map(|(room, p)| {
            (p.link == link && p.check == check).then_some(*room)
        });
        let mut pending = if let Some(room) = automatic {
            self.parties.advances.remove(&room).unwrap()
        } else if self
            .parties
            .selections
            .get(&link)
            .is_some_and(|p| p.check == check)
        {
            self.parties.selections.remove(&link).unwrap()
        } else {
            return;
        };
        let room = pending.room;
        let request = pending.request;
        let Some(r) = self.parties.rooms.get(&room) else {
            return;
        };
        if matches!(pending.action, Operation::Order { .. }) {
            self.apply_order(room, pending.action, check, grant, now);
            return;
        }
        let Some(key) = self
            .key_for(link)
            .filter(|k| self.active_party(*k, link, room))
        else {
            // The screen that asked is away, and with it the right to use
            // the answer.
            if automatic.is_some() {
                pending.retry = Some(now.us);
                self.parties.advances.insert(room, pending);
                self.retry_advance(room, now);
            }
            return;
        };
        if let Operation::Find = pending.action {
            if let Some(page) =
                grant.and_then(|g| g.page).filter(|p| match p.catalog {
                    PartyCatalog::Playlist {
                        channel,
                        occurrence,
                    } => {
                        r.playlist()
                            && r.occurrence == Some(occurrence)
                            && r.live
                                .as_ref()
                                .is_some_and(|v| v.link.channel == channel)
                    }
                    _ => !r.playlist(),
                })
            {
                self.party_send(
                    link,
                    PartyEvent::Results { request, page },
                    now,
                );
            } else {
                self.refuse_party(
                    link,
                    request,
                    PartyProblem::Unavailable,
                    now,
                );
            }
            return;
        }
        if r.order.is_some() && self.parties.advances.contains_key(&room) {
            self.refuse_party(link, request, PartyProblem::Changed, now);
            return;
        }
        if let Operation::Insert { revision } = pending.action {
            let PartyLookup::Order(OrderCheck::Advance {
                viewers, entry, ..
            }) = *check.lookup
            else {
                return;
            };
            let Some(media) = grant
                .and_then(|g| {
                    let ChannelGrant::Order(answer) = g.live? else {
                        return None;
                    };
                    if answer.excluded.is_empty() {
                        g.media
                    } else {
                        None
                    }
                })
                .filter(|_| {
                    r.viewers() == viewers
                        && r.revision == revision
                        && !r.blocked
                        && !r.excluded(key)
                        && (key == r.host || r.shared)
                        && r.queue.len() < PARTY_QUEUE_LIMIT
                })
            else {
                self.refuse_party(
                    link,
                    request,
                    PartyProblem::CannotShare,
                    now,
                );
                return;
            };
            let r = self.parties.rooms.get_mut(&room).unwrap();
            let target = media.target();
            r.queue.push(Entry {
                id: check.id,
                order: Some(entry),
                title: media.title,
                source: PartySource::Item(target),
                target,
            });
            r.queue_revision += 1;
            for seat in &mut r.screens {
                seat.visible.push(check.id);
            }
            self.parties.retire(key, request);
            self.party_send(link, PartyEvent::Selected { request }, now);
            self.broadcast_party(room, now);
            return;
        }
        let PartyLookup::Selection { source, viewers } = *check.lookup else {
            return;
        };
        if let Operation::Advance { occurrence, entry } = pending.action {
            if r.occurrence != Some(occurrence) {
                return;
            }
            if r.viewers() != viewers
                || r.next_source() != Some((source, entry))
            {
                // A new viewer or a changed queue needs a new permission check.
                self.advance_programme(room, link, pending.since, now);
                return;
            }
        }
        let r = self.parties.rooms.get_mut(&room).unwrap();
        let result = if r.viewers() != viewers {
            Err(PartyProblem::Changed)
        } else if let Some(grant) = grant {
            r.apply_selection(key, pending.action, check.id, source, grant, now)
        } else {
            Err(PartyProblem::CannotShare)
        };
        match result {
            Ok(()) => {
                if !matches!(pending.action, Operation::Append) {
                    self.parties.membership_revision += 1;
                    self.parties.advances.remove(&room);
                }
                if automatic.is_none() {
                    self.parties.retire(key, request);
                    self.party_send(
                        link,
                        PartyEvent::Selected { request },
                        now,
                    );
                }
                self.broadcast_party(room, now);
            }
            Err(_) if automatic.is_some() => self.stop_at_end(room, true, now),
            Err(problem) => self.refuse_party(link, request, problem, now),
        }
    }

    pub(super) fn expire_selections(&mut self, now: Now) {
        let due: Vec<_> = self
            .parties
            .advances
            .iter()
            .filter_map(|(room, p)| (now.us >= p.retry?).then_some(*room))
            .collect();
        for room in due {
            self.retry_advance(room, now);
        }
        let expired = self
            .parties
            .selections
            .values()
            .chain(self.parties.advances.values())
            .filter(|p| p.retry.is_none() && now.us >= p.deadline)
            .map(|p| (p.link, p.check.clone()))
            .collect::<Vec<_>>();
        for (link, check) in expired {
            self.selection_unchecked(link, &check, now);
        }
    }
}

impl Room {
    fn apply_selection(
        &mut self,
        key: DeviceKey,
        action: Operation,
        id: Uuid,
        source: PartySource,
        grant: PartyGrant,
        now: Now,
    ) -> Result<(), PartyProblem> {
        let media = grant.media.ok_or(PartyProblem::CannotShare)?;
        let channel = match source {
            PartySource::Item(target) if media.target() == target => None,
            PartySource::Tune(reference)
                if grant
                    .channel
                    .as_ref()
                    .is_some_and(|c| c.source == reference)
                    && self
                        .screens
                        .iter()
                        .any(|s| s.key.account_id == reference.owner) =>
            {
                grant.channel
            }
            PartySource::Next(reference, item)
                if matches!(action, Operation::Advance { .. })
                    && item.item == media.item
                    && item.episode == media.episode
                    && self.channel.as_ref().is_some_and(|c| {
                        c.source == reference
                            && c.remaining.front() == Some(&item)
                    }) =>
            {
                let mut current = self.channel.take().unwrap();
                current.remaining.pop_front();
                Some(current)
            }
            _ => return Err(PartyProblem::CannotShare),
        };
        let entry = match action {
            Operation::Append => {
                if self.order.is_some()
                    && (self.blocked
                        || (key != self.host && !self.shared)
                        || self.excluded(key))
                {
                    return Err(PartyProblem::Changed);
                }
                if self.queue.len() >= PARTY_QUEUE_LIMIT {
                    return Err(PartyProblem::QueueFull);
                }
                for screen in &mut self.screens {
                    screen.visible.push(id);
                }
                let target = media.target();
                let title = channel.map_or(media.title, |c| c.title);
                self.queue.push(Entry {
                    order: None,
                    id,
                    title,
                    source,
                    target,
                });
                self.queue_revision += 1;
                return Ok(());
            }
            Operation::Play { revision, entry }
                if revision == self.revision && self.host == key =>
            {
                entry
            }
            Operation::Advance { entry, .. }
                if entry.is_none()
                    || self.queue.first().map(|e| e.id) == entry =>
            {
                entry
            }
            _ => return Err(PartyProblem::Changed),
        };
        if let Some(id) = entry {
            let index = self
                .queue
                .iter()
                .position(|e| e.id == id && e.source == source)
                .ok_or(PartyProblem::Changed)?;
            self.take_entry(index);
        }
        self.replace(now, Some(id), Some(media), channel, grant.position_us);
        Ok(())
    }
}
