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

/// One in-flight access read, or one scheduled retry, per link. The original
/// request stays cancellable and bounded even if a new player keeps appearing.
#[derive(Debug)]
pub(in super::super) struct Probe {
    launch: Uuid,
    stamp: i64,
    retry: Option<u64>,
}

impl Probe {
    /// Looks again at that time, whatever the last look found.
    pub(super) fn again(launch: Uuid, at: u64) -> Self {
        Self {
            launch,
            stamp: 0,
            retry: Some(at),
        }
    }
}

impl HubCore {
    pub(super) fn probe_renderer(
        &mut self,
        link: LinkId,
        launch: Uuid,
        stamp: i64,
        now: Now,
    ) -> bool {
        let pending = self
            .parties
            .pending
            .get_mut(&link)
            .expect("current admission");
        if let Some(previous) = &pending.probe
            && previous.launch == launch
            && previous.stamp != stamp
        {
            return false;
        }
        pending.probe = Some(Probe {
            launch,
            stamp,
            retry: Some(now.us.saturating_add(SECOND)),
        });
        true
    }

    pub(in super::super) fn recheck_renderers(&mut self, now: Now) {
        let ready: Vec<_> = self
            .parties
            .pending
            .iter_mut()
            .filter_map(|(link, pending)| {
                let probe = pending.probe.as_mut()?;
                if now.us < probe.retry? {
                    return None;
                }
                probe.retry = None;
                Some(*link)
            })
            .collect();
        for link in ready {
            let Some(key) = self.key_for(link) else {
                continue;
            };
            let (channel, action) = match self.parties.pending[&link].admission
            {
                Admission::Tune { channel, alone, .. } => {
                    (channel, self.parties.channel_check(key, channel, alone))
                }
                Admission::Restore { output, .. } => {
                    (output.channel, presents(key, &output))
                }
                _ => continue,
            };
            self.recheck_channel(link, channel, action, now);
        }
    }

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
        let Some(key) = self.key_for(link) else {
            return false;
        };
        let admission = &self.parties.pending[&link].admission;
        let lookup = self.channel_lookup(key, channel, action, admission);
        let check = self.next_check(lookup);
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
