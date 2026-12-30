//! Follow a native publisher without ever treating a guest's clock or EOF
//! as authoritative. For shared bookmarks the room serializes changes and
//! every admitted participant can operate transport and navigation.
use super::*;

const STALE_AFTER: u64 = 18 * SECOND;

impl HubCore {
    pub(in super::super) fn cancel_presentation(
        &mut self,
        key: DeviceKey,
        admission: Uuid,
        now: Now,
    ) {
        if self
            .parties
            .channels
            .feeds
            .values()
            .any(|f| f.source == key && f.admission == admission)
        {
            self.stop_presenting(key, now);
            self.parties.retire(key, admission);
        }
    }

    /// Replacing a publication never converts a participant to the other
    /// progress policy in place. Cancel obsolete checks and immediately
    /// retire removed screens. Remaining viewers retain their exact delivery.
    pub(in crate::hub) fn channel_changed(
        &mut self,
        channel: Uuid,
        shared: bool,
        audience: Option<&[Uuid]>,
        now: Now,
    ) {
        let removed = |key: DeviceKey| {
            audience.is_some_and(|ids| !ids.contains(&key.account_id))
        };
        for link in self.parties.pending_channel_links(channel, |_| true) {
            let Some(p) = self.parties.pending.remove(&link) else {
                continue;
            };
            if matches!(p.admission, Admission::Restore(_)) {
                self.party_send(
                    link,
                    PartyEvent::ChannelDetached { channel },
                    now,
                );
            } else if !p.request.is_nil() {
                self.refuse_party(link, p.request, PartyProblem::Changed, now);
            }
        }
        if let Some(feed) = self.parties.channels.feeds.get(&channel)
            && (shared || removed(feed.source))
        {
            self.stop_presenting(feed.source, now);
        }
        let Some(room) = self.parties.live_room(channel) else {
            return;
        };
        if room.shared != shared || room.private_account().is_some() {
            self.end_party(room.id, now);
            return;
        }
        let departed: Vec<_> = room
            .screens
            .iter()
            .map(|s| s.key)
            .filter(|k| removed(*k))
            .collect();
        for key in departed {
            self.drop_member(key, Some(PartyProblem::Unavailable), now);
        }
    }

    pub(in super::super) fn notify_presenter(&mut self, id: Uuid, now: Now) {
        if let Some((key, channel)) =
            self.parties.rooms.get(&id).and_then(Room::presenter)
        {
            self.notify_audience(key, channel, id, now);
        }
    }

    pub(in super::super) fn notify_audience(
        &mut self,
        key: DeviceKey,
        channel: Uuid,
        id: Uuid,
        now: Now,
    ) {
        if let Some(link) = self.devices.get(&key).and_then(|d| d.link) {
            let viewers = self
                .parties
                .rooms
                .get(&id)
                .map_or(0, |r| r.screens.len() as u32);
            self.party_send(
                link,
                PartyEvent::ChannelAudience { channel, viewers },
                now,
            );
        }
    }

    pub(in crate::hub) fn stop_presenting(&mut self, key: DeviceKey, now: Now) {
        let Some(channel) = self
            .parties
            .channels
            .feeds
            .iter()
            .find_map(|(id, f)| (f.source == key).then_some(*id))
        else {
            return;
        };
        let opening = self
            .parties
            .channels
            .feeds
            .remove(&channel)
            .is_some_and(|feed| feed.sample.is_none());
        if let Some(link) = self.devices.get(&key).and_then(|d| d.link) {
            self.party_send(link, PartyEvent::ChannelDetached { channel }, now);
        }
        let rooms: Vec<_> = self
            .parties
            .rooms
            .values()
            .filter(|r| r.presenter().is_some_and(|(k, _)| k == key))
            .map(|r| r.id)
            .collect();
        for id in rooms {
            self.end_party(id, now);
        }
        // A cancelled reservation with no output was never a live host.
        if opening {
            self.wake_channel(channel, true, now);
        }
    }

    pub(in super::super) fn expire_channels(&mut self, now: Now) {
        let timed_out: Vec<_> = self
            .parties
            .channels
            .feeds
            .values()
            .filter(|feed| {
                let opening = feed.sample.is_none()
                    && self.devices.get(&feed.source).is_some_and(|device| {
                        device.party_version >= PRESENCE_VERSION
                    });
                let limit = if opening {
                    OPENING_TIMEOUT
                } else {
                    STALE_AFTER
                };
                now.us.saturating_sub(feed.updated) >= limit
            })
            .map(|f| f.source)
            .collect();
        for key in timed_out {
            self.stop_presenting(key, now);
        }
        let expired: Vec<_> = self
            .parties
            .channels
            .changes
            .iter()
            .filter_map(|(r, c)| (now.us >= c.deadline).then_some(*r))
            .collect();
        for room in expired {
            self.end_party(room, now);
        }
    }

    pub(in super::super) fn channel_playback(
        &mut self,
        link: LinkId,
        key: DeviceKey,
        output: Option<ChannelOutput>,
        now: Now,
    ) {
        let Some(sample) = output else {
            if self
                .parties
                .pending
                .get(&link)
                .is_some_and(|p| matches!(p.admission, Admission::Restore(_)))
            {
                self.parties.pending.remove(&link);
            }
            self.stop_presenting(key, now);
            return;
        };
        let channel = sample.channel;
        let Some(feed) = self
            .parties
            .channels
            .feeds
            .get_mut(&channel)
            .filter(|f| f.source == key)
        else {
            return;
        };
        if sample.launch.is_nil() || sample.position_us > MAX_POSITION {
            return;
        }
        let waiting = feed.sample.is_none();
        feed.sample = Some(sample);
        feed.updated = now.us;
        let action = feed.check();
        if waiting {
            self.wake_channel(channel, false, now);
        }
        let Some(room) = self.parties.live_room(channel) else {
            return;
        };
        let id = room.id;
        let Some(publisher) =
            room.live.as_ref().and_then(LiveChannel::presenter)
        else {
            return;
        };
        if publisher.device != key {
            return;
        }
        if publisher.launch != sample.launch
            || room.target() != Some(sample.target)
        {
            if !self.parties.channels.changes.contains_key(&id) {
                self.change_channel(link, Uuid::nil(), id, action, now);
            }
            return;
        }
        let drift = room
            .timeline
            .position_at(now.us)
            .abs_diff(sample.position_us);
        if (room.timeline.rate_ppm > 0) != sample.playing || drift >= 200_000 {
            self.parties.rooms.get_mut(&id).unwrap().anchor(
                now,
                sample.playing,
                Some(sample.position_us),
            );
            self.broadcast_party(id, now);
        }
    }

    pub(in super::super) fn live_request(
        &mut self,
        link: LinkId,
        intent: IntentKey,
        id: Uuid,
        request: &PartyRequest,
        now: Now,
    ) -> bool {
        let room = &self.parties.rooms[&id];
        let pending = self.parties.channels.changes.contains_key(&id);
        match *request {
            PartyRequest::Report { .. }
            | PartyRequest::Watching { watching: true, .. } => return false,
            PartyRequest::Watching {
                room: target,
                occurrence,
                watching: false,
            } if target == id && room.occurrence == Some(occurrence) => {
                self.drop_member(intent.controller, None, now);
            }
            PartyRequest::Control { .. } if !pending => return false,
            PartyRequest::Stop {
                room: target,
                revision,
            } if room.may_step(intent.controller)
                && !pending
                && target == id
                && revision == room.revision =>
            {
                self.close_party(id, None, now);
            }
            PartyRequest::Finished {
                room: target,
                occurrence,
                revision,
            } if target == id && room.occurrence == Some(occurrence) => {
                if room.may_step(intent.controller)
                    && !pending
                    && room.accepts_finish(intent.controller, revision, now)
                {
                    self.change_channel(
                        link,
                        intent.id,
                        id,
                        ChannelCheck::Finished { occurrence },
                        now,
                    );
                }
            }
            PartyRequest::Find {
                room: target,
                catalog:
                    PartyCatalog::Playlist {
                        channel,
                        occurrence,
                    },
                ..
            } if target == id
                && room.playlist()
                && room.occurrence == Some(occurrence)
                && room
                    .live
                    .as_ref()
                    .is_some_and(|v| v.link.channel == channel) =>
            {
                return false;
            }
            PartyRequest::PlaylistPick {
                room: target,
                occurrence,
                revision,
                entry,
            } if room.playlist()
                && room.may_step(intent.controller)
                && target == id
                && !pending
                && !entry.is_nil()
                && room.occurrence == Some(occurrence)
                && room.revision == revision
                && room
                    .live
                    .as_ref()
                    .and_then(|v| v.link.playlist)
                    .is_some_and(|v| v.entry != entry) =>
            {
                self.change_channel(
                    link,
                    intent.id,
                    id,
                    ChannelCheck::Pick { occurrence, entry },
                    now,
                );
            }
            PartyRequest::ChannelStep { .. }
            | PartyRequest::NextTurn { .. }
                if room.may_step(intent.controller) && !pending =>
            {
                let step = match *request {
                    PartyRequest::ChannelStep { previous: true, .. } => {
                        LiveNavigation::Previous
                    }
                    PartyRequest::ChannelStep { .. } => LiveNavigation::Next,
                    _ => LiveNavigation::NextTurn,
                };
                let allowed = step != LiveNavigation::NextTurn
                    || (room.private_account()
                        == Some(intent.controller.account_id)
                        && self.devices[&intent.controller].party_version
                            >= PRIVATE_CHANNEL_VERSION);
                if allowed
                    && let Some(occurrence) = room.occurrence
                    && room
                        .live
                        .as_ref()
                        .and_then(|l| {
                            l.link.command(id, occurrence, room.revision, step)
                        })
                        .as_ref()
                        == Some(request)
                {
                    self.change_channel(
                        link,
                        intent.id,
                        id,
                        ChannelCheck::Step { occurrence, step },
                        now,
                    );
                } else {
                    self.refuse_party(
                        link,
                        intent.id,
                        PartyProblem::Changed,
                        now,
                    );
                }
            }
            _ => self.refuse_party(
                link,
                intent.id,
                if room.shared {
                    PartyProblem::Changed
                } else {
                    PartyProblem::HostOnly
                },
                now,
            ),
        }
        true
    }

    // A programme transition borrows the authenticated link of its caller.
    // If that link goes away, one remaining screen on the same account can
    // finish it. Replace the check before accepting any late result.
    pub(in super::super) fn reassign_private_change(
        &mut self,
        room: Uuid,
        link: LinkId,
        now: Now,
    ) {
        let Some(pending) = self.parties.channels.changes.get(&room) else {
            return;
        };
        if pending.link != link {
            return;
        }
        let PartyLookup::Channel {
            private_run: Some(run),
            action,
            ..
        } = *pending.check.lookup
        else {
            return;
        };
        let Some(active) = self.parties.rooms.get(&room) else {
            return;
        };
        if run == room
            && active.private_account().is_some()
            && let Some(next) = active
                .screens
                .iter()
                .find_map(|s| s.link.filter(|l| *l != link))
        {
            self.change_channel(next, Uuid::nil(), room, action, now);
        }
    }

    fn change_channel(
        &mut self,
        link: LinkId,
        request: Uuid,
        id: Uuid,
        action: ChannelCheck,
        now: Now,
    ) {
        let room = &self.parties.rooms[&id];
        let Some(live) = &room.live else { return };
        let check = self.next_check(PartyLookup::Channel {
            channel: live.link.channel,
            action,
            private_run: room.private_account().map(|_| id),
            listening: room.playlist(),
            viewers: room.viewers(),
        });
        self.parties.channels.changes.insert(
            id,
            PendingChange {
                link,
                request,
                check: check.clone(),
                deadline: now.us.saturating_add(ACCESS_TIMEOUT),
            },
        );
        self.effects.push(Effect::CheckParty { link, check });
    }

    pub(super) fn change_result(
        &mut self,
        link: LinkId,
        check: PartyCheck,
        grant: Option<PartyGrant>,
        now: Now,
    ) {
        let Some(id) =
            self.parties.channels.changes.iter().find_map(|(id, c)| {
                (c.link == link && c.check == check).then_some(*id)
            })
        else {
            return;
        };
        let pending = self.parties.channels.changes.remove(&id).unwrap();
        let PartyLookup::Channel {
            channel,
            action,
            viewers,
            ..
        } = *check.lookup
        else {
            return;
        };
        let Some(room) = self.parties.rooms.get(&id) else {
            return;
        };
        if room.live.as_ref().is_none_or(|l| l.link.channel != channel)
            || room.viewers().iter().any(|v| {
                !viewers.iter().any(|checked| checked.account == v.account)
            })
        {
            self.end_party(id, now);
            return;
        }
        let Some(grant) = grant else {
            if !pending.request.is_nil() {
                self.refuse_party(
                    link,
                    pending.request,
                    PartyProblem::Unavailable,
                    now,
                );
            }
            self.end_party(id, now);
            return;
        };
        let (mut live, media, position_us) = match grant.live {
            Some(ChannelGrant::Programme {
                live,
                media,
                position_us,
            }) => (*live, media, position_us),
            Some(ChannelGrant::Empty)
                if room.playlist()
                    && matches!(
                        action,
                        ChannelCheck::Pick { .. }
                            | ChannelCheck::Step {
                                step: LiveNavigation::Previous,
                                ..
                            }
                    ) =>
            {
                self.refuse_party(
                    link,
                    pending.request,
                    PartyProblem::Unavailable,
                    now,
                );
                return;
            }
            Some(ChannelGrant::Empty)
                if (room.shared || room.playlist())
                    && matches!(
                        action,
                        ChannelCheck::Finished { .. }
                            | ChannelCheck::Step {
                                step: LiveNavigation::Next
                                    | LiveNavigation::NextTurn,
                                ..
                            }
                    ) =>
            {
                self.close_party(id, None, now);
                return;
            }
            _ => {
                self.end_party(id, now);
                return;
            }
        };
        let (playing, position) = match action {
            ChannelCheck::Step { occurrence, .. }
            | ChannelCheck::Finished { occurrence }
            | ChannelCheck::Pick { occurrence, .. }
                if (room.shared || room.playlist())
                    && room.occurrence == Some(occurrence)
                    && room.shared == live.shared_controls()
                    && room.playlist() == live.link.playlist.is_some()
                    && live.presenter().is_none() =>
            {
                (false, position_us)
            }
            ChannelCheck::Follow {
                device,
                launch,
                target,
            } if !room.shared
                && media.target() == target
                && live.presenter().is_some_and(|p| {
                    p.device == device && p.launch == launch
                }) =>
            {
                let Some(feed) = self.parties.channels.feeds.get(&channel)
                else {
                    return;
                };
                if feed.check() != action {
                    let current = feed.check();
                    self.change_channel(link, Uuid::nil(), id, current, now);
                    return;
                }
                let Some(position) = feed.position(now) else {
                    return;
                };
                position
            }
            _ => return,
        };
        if live.link.channel != channel
            || live.occurrence.is_nil()
            || !room
                .live
                .as_ref()
                .is_some_and(|old| old.same_authority(&live))
        {
            self.end_party(id, now);
            return;
        }
        let room = self.parties.rooms.get_mut(&id).unwrap();
        // A retained resume can issue a new native directive for the same
        // play. Keep the guests' deliveries, playback state and history.
        if let (Some(old), ChannelAuthority::Presenter(new)) = (
            room.live.as_ref().and_then(LiveChannel::presenter),
            &mut live.authority,
        ) {
            new.member = old.member;
        }
        if live.presenter().is_some()
            && room.occurrence == Some(live.occurrence)
            && room.target() == Some(media.target())
        {
            room.anchor(now, playing, Some(position));
        } else {
            room.replace(
                now,
                Some(live.occurrence),
                Some(media),
                None,
                position,
            );
            room.awaiting_output = live.presenter().is_none();
            if !playing {
                room.timeline.rate_ppm = 0;
            }
            self.parties.membership_revision += 1;
        }
        room.live = Some(live);
        self.broadcast_party(id, now);
        self.wake_channel(channel, false, now);
    }
}
