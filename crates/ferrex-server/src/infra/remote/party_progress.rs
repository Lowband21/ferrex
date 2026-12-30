//! Process-local association between an admitted screen and its ordinary
//! delivery. The ledger still verifies every request, including old receipts.
//! The hub never writes progress and never decides whether playback finished.
use ferrex_core::{
    database::repositories::catalog::PlaylistSeat,
    database::repositories::channels::{
        ChannelScreen, PostgresChannelRepository,
    },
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
    listening: BTreeMap<DeviceKey, (PlaylistSeat, Option<Uuid>)>,
    last_listen: BTreeMap<(Uuid, Uuid), (PlaylistSeat, Instant)>,
    active: BTreeMap<DeviceKey, Participation>,
    // Native EOF and Leave travel on different connections. Only an
    // already-issued delivery can finish after its screen has gone away.
    departed: BTreeMap<(DeviceKey, Delivery), (Participation, Instant)>,
    closing: BTreeMap<(Uuid, Uuid), Instant>,
}

#[derive(Default, Debug, Clone)]
pub(crate) struct PartyProgress {
    groups: Arc<Mutex<Groups>>,
    channels: Option<PostgresChannelRepository>,
}

const DRAIN: Duration = Duration::from_secs(30);

impl PartyProgress {
    pub(super) fn with_channels(
        channels: Option<PostgresChannelRepository>,
    ) -> Self {
        Self {
            channels,
            ..Self::default()
        }
    }

    pub(super) fn private_room(&self, account: Uuid) -> Option<Uuid> {
        self.groups
            .lock()
            .unwrap()
            .active
            .iter()
            .find_map(|(key, seat)| {
                if key.account_id == account {
                    seat.channel?.private_room
                } else {
                    None
                }
            })
    }

    pub(super) fn expire(&self, now: Instant) {
        let mut groups = self.groups.lock().unwrap();
        groups.departed.retain(|_, (_, until)| *until > now);
        groups.last_listen.retain(|_, (_, until)| *until > now);
        let mut due = Vec::new();
        groups.closing.retain(|key, until| {
            if *until <= now {
                due.push(*key);
            }
            *until > now
        });
        drop(groups);
        if !due.is_empty()
            && let Some(repo) = self.channels.clone()
        {
            // No database work on the hub event loop or while holding its lock.
            tokio::spawn(async move {
                for (owner, room) in due {
                    if let Err(error) =
                        repo.release_private_channel(owner, room).await
                    {
                        tracing::warn!(%error, "Could not release a retired private channel");
                    }
                }
            });
        }
    }

    pub(super) fn sync(
        &self,
        hub: &HubCore,
        now: Instant,
        opening: Option<(Uuid, Delivery)>,
    ) {
        let mut groups = self.groups.lock().unwrap();
        let mut old = std::mem::take(&mut groups.active);
        let mut listening = std::mem::take(&mut groups.listening);
        for (key, occurrence, target) in hub.party_memberships() {
            if let Some(seat) = hub.channel_screen(key).filter(|s| s.playlist) {
                let lease = if listening
                    .get(&key)
                    .is_some_and(|(s, _)| s.occurrence == occurrence)
                {
                    listening.remove(&key).and_then(|(_, lease)| lease)
                } else {
                    None
                };
                groups.listening.insert(
                    key,
                    (
                        PlaylistSeat {
                            login: Uuid::nil(),
                            station: seat.channel,
                            occurrence,
                            checkpoint: seat.checkpoint,
                        },
                        lease,
                    ),
                );
                continue;
            }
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
                        private_room: s.private_room,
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
        for (key, (seat, lease)) in listening {
            if let Some(id) = lease {
                groups
                    .last_listen
                    .insert((key.account_id, id), (seat, now + DRAIN));
            }
        }
        let Groups {
            listening,
            last_listen,
            ..
        } = &mut *groups;
        for (old, _) in last_listen.values_mut() {
            if listening
                .values()
                .any(|(seat, _)| seat.occurrence == old.occurrence)
            {
                old.checkpoint = false;
            }
        }
        for (key, group) in old {
            if let Some(room) = group.channel.and_then(|s| s.private_room) {
                groups
                    .closing
                    .entry((key.account_id, room))
                    .or_insert(now + DRAIN);
            }
            if let Some(ids) = group.delivery {
                groups.departed.insert((key, ids), (group, now + DRAIN));
            }
        }
        // A late Stop from a former owner must not rewind the succeeding
        // renderer, including when the same occurrence resumes in a new room.
        let Groups {
            active,
            departed,
            closing,
            ..
        } = &mut *groups;
        for (key, group) in active.iter() {
            if let Some(room) = group.channel.and_then(|s| s.private_room) {
                closing.remove(&(key.account_id, room));
            }
        }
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

    pub(crate) fn listener(
        &self,
        account: Uuid,
        device: Uuid,
        login: Uuid,
    ) -> Option<PlaylistSeat> {
        let key = DeviceKey {
            account_id: account,
            client_device_id: device,
        };
        self.groups
            .lock()
            .unwrap()
            .listening
            .get(&key)
            .map(|(s, _)| PlaylistSeat { login, ..*s })
    }

    pub(crate) fn listening_lease(
        &self,
        account: Uuid,
        device: Uuid,
        occurrence: Uuid,
        id: Uuid,
    ) -> bool {
        let key = DeviceKey {
            account_id: account,
            client_device_id: device,
        };
        let mut groups = self.groups.lock().unwrap();
        let Some((seat, lease)) = groups.listening.get_mut(&key) else {
            return false;
        };
        if seat.occurrence != occurrence {
            return false;
        }
        *lease = Some(id);
        true
    }

    pub(crate) fn playlist_seat(
        &self,
        account: Uuid,
        id: Uuid,
        login: Uuid,
    ) -> Option<PlaylistSeat> {
        let groups = self.groups.lock().unwrap();
        groups
            .listening
            .iter()
            .find_map(|(key, (seat, lease))| {
                (key.account_id == account && *lease == Some(id))
                    .then_some(*seat)
            })
            .or_else(|| {
                groups
                    .last_listen
                    .get(&(account, id))
                    .filter(|(_, until)| *until > Instant::now())
                    .map(|(seat, _)| *seat)
            })
            .map(|seat| PlaylistSeat { login, ..seat })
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
        let groups = self.groups.lock().unwrap();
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
        let mut groups = self.groups.lock().unwrap();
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
        let groups = self.groups.lock().unwrap();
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
