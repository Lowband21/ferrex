//! Re-establish a native channel broadcast after reconnect. Reuse the
//! ordinary follow check to authenticate the current selection. A new
//! first viewer always wins over a disconnected former presenter.
use super::*;

/// What a host needs to be allowed for, to present what it plays.
pub(super) fn presents(
    host: DeviceKey,
    output: &ChannelOutput,
) -> ChannelCheck {
    ChannelCheck::Follow {
        device: host,
        launch: output.launch,
        target: output.target,
    }
}

impl Parties {
    /// A group from before a restart waits for the host of its channel, and
    /// ends without it. If nobody at all has come back after half a minute,
    /// it does not keep others from the channel any longer.
    pub(super) fn host_is_gone(&self, room: &Room, now: Now) -> bool {
        let Some((_, channel)) = room.presenter() else {
            return false;
        };
        let waits = |p: &PendingAccess| {
            matches!(p.admission, Admission::Tune { .. })
                && matches!(
                    *p.check.lookup,
                    PartyLookup::Channel {
                        channel: id,
                        action: ChannelCheck::Waiting,
                        ..
                    } if id == channel
                )
        };
        !self.channels.feeds.contains_key(&channel)
            && room.host_due.is_some_and(|until| {
                now.us >= until
                    || (self.abandoned(room, now)
                        && self.pending.values().any(waits))
            })
    }
}

impl HubCore {
    pub(in super::super) fn resume_publisher(
        &mut self,
        link: LinkId,
        key: DeviceKey,
        request: Uuid,
        output: ChannelOutput,
        now: Now,
    ) {
        let channel = output.channel;
        if self
            .parties
            .channels
            .feeds
            .get(&channel)
            .is_some_and(|feed| feed.source == key)
        {
            self.channel_playback(link, key, Some(output), now);
            if let Some(room) = self.parties.live_room(channel) {
                self.notify_presenter(room.id, now);
            }
            return;
        }
        if channel.is_nil()
            || output.launch.is_nil()
            || output.position_us > MAX_POSITION
            || !self.devices[&key].caps.video
            || self.parties.pending.contains_key(&link)
            || !self.can_restore_presenter(key, channel)
        {
            self.party_send(link, PartyEvent::ChannelDetached { channel }, now);
            return;
        }
        self.request_access(
            link,
            request,
            None,
            Admission::Restore { output, at: now.us },
            now,
        );
    }

    /// The host goes on while the server looks whether it may present that.
    pub(super) fn presenter_moved(
        &mut self,
        link: LinkId,
        key: DeviceKey,
        sample: ChannelOutput,
        now: Now,
    ) {
        let Some(pending) = self.parties.pending.get_mut(&link) else {
            return;
        };
        let Admission::Restore { output, at } = &mut pending.admission else {
            return;
        };
        if output.channel != sample.channel
            || sample.launch.is_nil()
            || sample.position_us > MAX_POSITION
        {
            return;
        }
        let another = presents(key, output) != presents(key, &sample);
        *output = sample;
        *at = now.us;
        if another {
            let action = presents(key, &sample);
            self.recheck_channel(link, sample.channel, action, now);
        }
    }

    /// The server could not look whether this host may present its channel.
    /// That says nothing about the host, so a group that waits for it does
    /// not lose it. Anybody else just plays on without an audience.
    pub(in super::super) fn presenter_unchecked(
        &mut self,
        link: LinkId,
        check: &PartyCheck,
        now: Now,
    ) -> bool {
        let Some(pending) = self
            .parties
            .pending
            .get(&link)
            .filter(|p| p.check == *check)
        else {
            return false;
        };
        let Admission::Restore { output, .. } = pending.admission else {
            return false;
        };
        let due = self
            .parties
            .live_room(output.channel)
            .filter(|r| {
                r.presenter().map(|(host, _)| host) == self.key_for(link)
            })
            .and_then(|r| r.host_due)
            .filter(|until| now.us < *until);
        let Some(until) = due else {
            return false;
        };
        let at = now.us.saturating_add(ACCESS_RETRY);
        let pending = self.parties.pending.get_mut(&link).unwrap();
        pending.probe = Some(Probe::again(output.launch, at));
        pending.deadline = until;
        true
    }

    fn can_restore_presenter(&self, key: DeviceKey, channel: Uuid) -> bool {
        !self.parties.membership.contains_key(&key)
            && self.parties.live_room(channel).is_none_or(|room| {
                room.presenter().is_some_and(|(host, _)| host == key)
            })
            && !self.parties.channels.feeds.contains_key(&channel)
            && !self
                .parties
                .channels
                .feeds
                .values()
                .any(|feed| feed.source == key)
    }

    pub(super) fn restore_presenter(
        &mut self,
        link: LinkId,
        key: DeviceKey,
        request: Uuid,
        (mut output, at): (ChannelOutput, u64),
        grant: Option<PartyGrant>,
        now: Now,
    ) {
        let channel = output.channel;
        if output.playing {
            let since = now.us.saturating_sub(at);
            output.position_us = output.position_us.saturating_add(since);
        }
        if self.can_restore_presenter(key, channel)
            && let Some(ChannelGrant::Programme { live, media, .. }) =
                grant.filter(|g| g.can_host).and_then(|g| g.live)
            && media.target() == output.target
            && live.link.channel == channel
            && live
                .presenter()
                .is_some_and(|p| p.device == key && p.launch == output.launch)
        {
            self.parties.channels.feeds.insert(
                channel,
                Feed {
                    source: key,
                    admission: request,
                    sample: Some(output),
                    updated: now.us,
                },
            );
            // The group of a server before this one follows again.
            if let Some(room) = self.parties.live_room(channel).map(|r| r.id) {
                self.channel_playback(link, key, Some(output), now);
                self.wake_channel(channel, false, now);
                self.notify_presenter(room, now);
            }
        } else {
            self.party_send(link, PartyEvent::ChannelDetached { channel }, now);
        }
    }
}
