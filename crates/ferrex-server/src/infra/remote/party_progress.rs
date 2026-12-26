//! Process-local association between an admitted screen and its ordinary
//! delivery. The ledger still verifies every request, including old receipts.
//! The hub never writes progress and never decides whether playback finished.
use ferrex_core::{
    database::repositories::channels::ChannelScreen,
    domain::watch::{OrdinaryViewingBinding, OrdinaryViewingTerminal},
    types::{EpisodeID, MediaID, MovieID},
};
use ferrex_remote_core::{HubCore, wire::DeviceKey};
use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
use uuid::Uuid;

type Delivery = (Uuid, Uuid);

#[derive(Clone, Copy, Debug)]
struct Participation {
    channel: Option<ChannelScreen>,
    checkpoint: bool,
    // Identifies one play of the exact cut, including repeat plays.
    occurrence: Uuid,
    media: MediaID,
    delivery: Option<Delivery>,
}

#[derive(Default, Debug)]
struct Groups {
    active: BTreeMap<DeviceKey, Participation>,
    // Native EOF and Leave travel on different connections. Only an
    // already-issued delivery can finish after its screen has gone away.
    departed: BTreeMap<(DeviceKey, Delivery), (Participation, Instant)>,
}

#[derive(Default, Debug, Clone)]
pub(crate) struct PartyProgress(Arc<Mutex<Groups>>);

const DRAIN: Duration = Duration::from_secs(30);

impl PartyProgress {
    pub(super) fn expire(&self, now: Instant) {
        self.0
            .lock()
            .unwrap()
            .departed
            .retain(|_, (_, until)| *until > now);
    }

    pub(super) fn sync(
        &self,
        hub: &HubCore,
        now: Instant,
        opening: Option<(Uuid, Delivery)>,
    ) {
        let mut groups = self.0.lock().unwrap();
        let mut old = std::mem::take(&mut groups.active);
        for (key, occurrence, target) in hub.party_memberships() {
            let media = if target.episode {
                MediaID::Episode(EpisodeID(target.item))
            } else {
                MediaID::Movie(MovieID(target.item))
            };
            let delivery =
                if old.get(&key).is_some_and(|g| g.occurrence == occurrence) {
                    old.remove(&key).and_then(|g| g.delivery)
                } else {
                    // Only the creator's already-playing initial occurrence
                    // adopts an existing delivery. Every new play needs a Begin.
                    opening
                        .filter(|(id, _)| *id == occurrence)
                        .map(|(_, ids)| ids)
                };
            let channel = hub.channel_screen(key);
            groups.active.insert(
                key,
                Participation {
                    checkpoint: channel.is_some_and(|s| s.checkpoint),
                    channel: channel.map(|s| ChannelScreen {
                        channel: s.channel,
                        shared: s.shared,
                        record_history: s.record_history,
                        occurrence,
                    }),
                    occurrence,
                    media,
                    delivery,
                },
            );
        }
        for (key, group) in old {
            if let Some(ids) = group.delivery {
                groups.departed.insert((key, ids), (group, now + DRAIN));
            }
        }
        // A late Stop from a former owner must not rewind the succeeding
        // renderer, including when the same occurrence resumes in a new room.
        let Groups { active, departed } = &mut *groups;
        for (old, _) in departed.values_mut() {
            if old.checkpoint
                && active
                    .values()
                    .any(|seat| seat.occurrence == old.occurrence)
            {
                old.checkpoint = false;
            }
        }
    }

    /// Capture the play before the database transaction. A repeated title
    /// can already have a different occurrence when Begin returns.
    pub(crate) fn starting(
        &self,
        account: Uuid,
        device: Uuid,
        media: MediaID,
    ) -> Option<(Uuid, Option<ChannelScreen>)> {
        let key = DeviceKey {
            account_id: account,
            client_device_id: device,
        };
        let groups = self.0.lock().unwrap();
        groups
            .active
            .get(&key)
            .filter(|g| g.media == media)
            .map(|g| (g.occurrence, g.channel))
    }

    /// Only a committed Begin for the same play may bind a joining screen.
    pub(crate) fn issued(
        &self,
        account: Uuid,
        binding: &OrdinaryViewingBinding,
        occurrence: Uuid,
    ) {
        let key = DeviceKey {
            account_id: account,
            client_device_id: binding.device_id,
        };
        let mut groups = self.0.lock().unwrap();
        let delivery = (binding.viewing_id, binding.delivery_id);
        // A retry can return the old Begin receipt after an item switch.
        // Its final observation still belongs to the departed play.
        if !groups.departed.contains_key(&(key, delivery))
            && let Some(group) = groups.active.get_mut(&key)
            && group.occurrence == occurrence
            && group.media == binding.media_id
        {
            group.delivery = Some(delivery);
        }
    }

    pub(crate) fn occurrence(
        &self,
        account: Uuid,
        device: Uuid,
        binding: &OrdinaryViewingBinding,
        terminal: OrdinaryViewingTerminal,
    ) -> Option<Uuid> {
        if device != binding.device_id {
            return None;
        }
        let key = DeviceKey {
            account_id: account,
            client_device_id: device,
        };
        let ids = (binding.viewing_id, binding.delivery_id);
        let groups = self.0.lock().unwrap();
        let active = groups
            .active
            .get(&key)
            .filter(|g| g.media == binding.media_id);
        if let Some(current) = active.filter(|g| g.delivery == Some(ids)) {
            return current.registration();
        }
        if let Some((old, until)) = groups.departed.get(&(key, ids))
            && *until > Instant::now()
            && old.media == binding.media_id
        {
            return (terminal != OrdinaryViewingTerminal::Heartbeat)
                .then(|| old.registration())
                .flatten();
        }
        None
    }
}

impl Participation {
    fn registration(&self) -> Option<Uuid> {
        // Channel deliveries already have their occurrence and history
        // policy durably bound at Begin. Supplying the active group token
        // additionally authorizes a shared bookmark write. Invitation
        // parties continue to use it for completion deduplication.
        (self.channel.is_none() || self.checkpoint).then_some(self.occurrence)
    }
}
