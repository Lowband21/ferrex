//! A join pressed during startup or a title switch belongs to the first
//! stable programme. Preserve the original request and timeout while
//! discarding file checks for the previous occurrence.
use super::*;

impl Parties {
    /// Snapshot the affected links before rechecking or withdrawing an
    /// admission. Either operation can replace the pending entry.
    pub(super) fn pending_channel_links(
        &self,
        channel: Uuid,
        include: impl Fn(ChannelCheck) -> bool,
    ) -> Vec<LinkId> {
        self.pending
            .iter()
            .filter_map(|(link, pending)| {
                let PartyLookup::Channel {
                    channel: id,
                    action,
                    ..
                } = *pending.check.lookup
                else {
                    return None;
                };
                (id == channel && include(action)).then_some(*link)
            })
            .collect()
    }
}

impl HubCore {
    pub(super) fn recheck_channel(
        &mut self,
        link: LinkId,
        channel: Uuid,
        action: ChannelCheck,
        now: Now,
    ) -> bool {
        if self
            .parties
            .pending
            .get(&link)
            .is_none_or(|p| now.us >= p.deadline)
        {
            return false;
        }
        let check = self.next_check(PartyLookup::Channel {
            channel,
            action,
            viewers: Vec::new(),
        });
        self.parties.pending.get_mut(&link).unwrap().check = check.clone();
        if action != ChannelCheck::Waiting {
            self.effects.push(Effect::CheckParty { link, check });
        }
        true
    }

    pub(in super::super) fn wake_channel(
        &mut self,
        channel: Uuid,
        allow_start: bool,
        now: Now,
    ) {
        let links = self.parties.pending_channel_links(channel, |action| {
            action == ChannelCheck::Waiting
        });
        for link in links {
            if let Some(key) = self.key_for(link) {
                let action = self.parties.channel_check(key, channel, false);
                if (allow_start || !matches!(action, ChannelCheck::Tune { .. }))
                    && self.recheck_channel(link, channel, action, now)
                {
                    continue;
                }
            }
            if let Some(p) = self.parties.pending.remove(&link)
                && !p.request.is_nil()
            {
                self.refuse_party(link, p.request, PartyProblem::Changed, now);
            }
        }
    }
}
