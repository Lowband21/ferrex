//! Re-establish a native channel broadcast after reconnect. Reuse the
//! ordinary follow check to authenticate the current selection. A new
//! first viewer always wins over a disconnected former presenter.
use super::*;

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
            Admission::Restore(output),
            now,
        );
    }

    fn can_restore_presenter(&self, key: DeviceKey, channel: Uuid) -> bool {
        !self.parties.membership.contains_key(&key)
            && self.parties.live_room(channel).is_none()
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
        output: ChannelOutput,
        grant: Option<PartyGrant>,
        now: Now,
    ) {
        let channel = output.channel;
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
        } else {
            self.party_send(link, PartyEvent::ChannelDetached { channel }, now);
        }
    }
}
