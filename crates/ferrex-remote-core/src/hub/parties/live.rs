//! Channel admission always verifies the programme and the viewer. Private
//! screens and shared bookmarks use the room clock. Published individual
//! progress keeps a native presenter, outside the seats that follow it.
//! A Music destination joins through the same resolver as a local tune.
//! Neither a copied lineup nor a device prompt grants access to a recording.
use super::*;
use serde::{Deserialize, Serialize};
mod playback;
mod publisher;
mod waiting;
use publisher::presents;
pub(super) use waiting::Probe;

// Cover a slow first frame, including a pending feed with no sample yet.
// Keep one deadline from the original tap across rechecks and title changes.
// The v5 client allows 60s and the database reserves an opening for 45s.
const OPENING_TIMEOUT: u64 = 45 * SECOND;
const TUNE_TIMEOUT: u64 = OPENING_TIMEOUT + ACCESS_TIMEOUT;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChannelCheck {
    Tune {
        alone: bool,
    },
    Follow {
        device: DeviceKey,
        launch: Uuid,
        target: PartyTarget,
    },
    Current {
        occurrence: Uuid,
    },
    Pick {
        occurrence: Uuid,
        entry: Uuid,
    },
    Step {
        occurrence: Uuid,
        step: LiveNavigation,
    },
    Finished {
        occurrence: Uuid,
    },
    // Held locally while the first screen opens or the group changes titles.
    Waiting,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChannelPresenter {
    pub device: DeviceKey,
    pub launch: Uuid,
    pub member: Uuid,
    pub name: Text,
}

/// Who supplies the clock and where the confirmed position belongs.
/// Private playback has shared controls but no published bookmark.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum ChannelAuthority {
    Private { account: Uuid },
    Shared,
    Playlist,
    Presenter(ChannelPresenter),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LiveChannel {
    pub link: ChannelLink,
    pub authority: ChannelAuthority,
    pub title: Text,
    pub occurrence: Uuid,
    pub record_history: bool,
}

impl LiveChannel {
    pub(super) fn presenter(&self) -> Option<&ChannelPresenter> {
        match &self.authority {
            ChannelAuthority::Presenter(p) => Some(p),
            _ => None,
        }
    }

    fn private_account(&self) -> Option<Uuid> {
        match self.authority {
            ChannelAuthority::Private { account } => Some(account),
            _ => None,
        }
    }

    fn same_authority(&self, other: &Self) -> bool {
        match (&self.authority, &other.authority) {
            (
                ChannelAuthority::Private { account: a },
                ChannelAuthority::Private { account: b },
            ) => a == b,
            (
                ChannelAuthority::Presenter(a),
                ChannelAuthority::Presenter(b),
            ) => a.device == b.device,
            (ChannelAuthority::Shared, ChannelAuthority::Shared)
            | (ChannelAuthority::Playlist, ChannelAuthority::Playlist) => true,
            _ => false,
        }
    }
}

/// Only an explicit Local grant may start an account's own channel.
/// An empty shared schedule is still a successful access check.
#[derive(Debug, Clone)]
pub enum ChannelGrant {
    PartialAccess,
    Order(Box<OrderGrant>),
    Busy,
    Local,
    LocalIdle,
    /// A reservation alone is not proof that a remote screen is still playing.
    Occupied {
        launch: Uuid,
        stamp: i64,
    },
    Empty,
    Programme {
        live: Box<LiveChannel>,
        media: PartyMedia,
        position_us: u64,
    },
}

/// The ordinary viewing ledger belongs to each account. Only one confirmed
/// renderer checkpoints the shared bookmark, independently of which viewer
/// last operated transport. A successor assumes that role when it moves.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ChannelParticipation {
    pub channel: Uuid,
    pub private_room: Option<Uuid>,
    pub playlist: bool,
    pub shared: bool,
    pub record_history: bool,
    pub checkpoint: bool,
}

#[derive(Debug)]
struct Feed {
    source: DeviceKey,
    admission: Uuid,
    sample: Option<ChannelOutput>,
    updated: u64,
}

impl Feed {
    fn check(&self) -> ChannelCheck {
        match self.sample {
            None => ChannelCheck::Waiting,
            Some(s) => ChannelCheck::Follow {
                device: self.source,
                launch: s.launch,
                target: s.target,
            },
        }
    }

    fn position(&self, now: Now) -> Option<(bool, u64)> {
        let s = self.sample?;
        let elapsed = if s.playing {
            now.us.saturating_sub(self.updated)
        } else {
            0
        };
        Some((s.playing, s.position_us.saturating_add(elapsed)))
    }
}

/// A group on its way to another programme.
#[derive(Debug)]
pub(super) struct PendingChange {
    link: LinkId,
    request: Uuid,
    check: PartyCheck,
    /// It has nothing to show meanwhile, so it ends then.
    deadline: u64,
    /// The server could not look. The same step is asked for again then.
    retry: Option<u64>,
}

#[derive(Debug, Default)]
pub(super) struct Channels {
    feeds: BTreeMap<Uuid, Feed>,
    pub(super) changes: BTreeMap<Uuid, PendingChange>,
}

impl LiveChannel {
    fn shared_controls(&self) -> bool {
        self.presenter().is_none()
            && self.link.playlist.is_none_or(|p| !p.individual)
    }
}

impl Room {
    pub(super) fn private_account(&self) -> Option<Uuid> {
        self.live.as_ref()?.private_account()
    }

    pub(super) fn playlist(&self) -> bool {
        self.live
            .as_ref()
            .is_some_and(|live| live.link.playlist.is_some())
    }

    fn may_step(&self, key: DeviceKey) -> bool {
        self.shared || (self.playlist() && key == self.host)
    }

    /// The host retains its seat during reconnect, but its player may be
    /// paused or offline. Let one connected screen save the group's place
    /// until the host has authenticated and rejoined.
    fn bookmark_writer(&self) -> DeviceKey {
        self.screens
            .iter()
            .filter(|s| s.link.is_some() && s.health != PartyHealth::Browsing)
            .min_by_key(|screen| screen.key != self.host)
            .map_or(self.host, |screen| screen.key)
    }

    /// Whether a screen whose end did not count no longer watches for the
    /// group. Usually the end of the host follows. If the host has none to
    /// tell any more, the last screen that still watches decides.
    fn sits_out(&self, key: DeviceKey, revision: u64) -> bool {
        let done = |s: &Screen| s.health == PartyHealth::Browsing;
        let host = self.screens.iter().find(|s| s.key == self.host);
        (revision < self.acted || host.is_some_and(done))
            && self.screens.iter().any(|s| s.key != key && !done(s))
    }

    pub(super) fn presenter(&self) -> Option<(DeviceKey, Uuid)> {
        let live = self.live.as_ref()?;
        Some((live.presenter()?.device, live.link.channel))
    }

    pub(super) fn presenter_member(&self) -> Option<PartyMember> {
        let p = self.live.as_ref()?.presenter()?;
        Some(PartyMember {
            id: p.member,
            name: p.name.clone(),
            platform: Text::new("Channel").unwrap(),
            health: PartyHealth::Ready,
            host: true,
            can_host: false,
            yours: false,
        })
    }
}

impl Parties {
    pub(super) fn live_room(&self, channel: Uuid) -> Option<&Room> {
        self.rooms.values().find(|r| {
            r.live.as_ref().is_some_and(|c| c.link.channel == channel)
        })
    }

    fn channel_check(
        &self,
        key: DeviceKey,
        channel: Uuid,
        alone: bool,
    ) -> ChannelCheck {
        if !alone {
            if self
                .live_room(channel)
                .is_some_and(|r| self.channels.changes.contains_key(&r.id))
            {
                return ChannelCheck::Waiting;
            }
            if let Some(feed) = self.channels.feeds.get(&channel) {
                if feed.source != key {
                    return feed.check();
                }
            } else if let Some(room) = self.live_room(channel) {
                match (room.presenter(), room.occurrence) {
                    (Some((host, _)), _) if host != key => {
                        return ChannelCheck::Waiting;
                    }
                    (None, Some(occurrence)) => {
                        return ChannelCheck::Current { occurrence };
                    }
                    _ => {}
                }
            }
        }
        ChannelCheck::Tune { alone }
    }
}

impl HubCore {
    /// Server-side binding, never accepted from the viewing request.
    pub fn channel_screen(
        &self,
        key: DeviceKey,
    ) -> Option<ChannelParticipation> {
        let room =
            self.parties.rooms.get(self.parties.membership.get(&key)?)?;
        if room.excluded(key) {
            return None;
        }
        if let Some(order) = &room.order {
            return Some(ChannelParticipation {
                channel: room.id,
                private_room: None,
                playlist: order.music.is_some(),
                shared: false,
                record_history: order.plan.source.record_history,
                checkpoint: false,
            });
        }
        let live = room.live.as_ref()?;
        let (shared, record_history) = match &live.authority {
            // The channel ledger applies the source policy once. Individual
            // screen deliveries only verify the engine observations.
            ChannelAuthority::Private { .. } => (false, false),
            ChannelAuthority::Shared => (true, live.record_history),
            ChannelAuthority::Playlist => (room.shared, live.record_history),
            ChannelAuthority::Presenter(p) => (
                false,
                live.record_history && p.device.account_id != key.account_id,
            ),
        };
        Some(ChannelParticipation {
            channel: live.link.channel,
            private_room: live.private_account().map(|_| room.id),
            shared,
            record_history,
            checkpoint: if room.playlist() && !room.shared {
                room.host == key
            } else {
                live.presenter().is_none() && room.bookmark_writer() == key
            },
            playlist: room.playlist(),
        })
    }

    pub(super) fn channel_admission(
        &self,
        admission: &Admission,
    ) -> Option<(Uuid, bool)> {
        match admission {
            Admission::Tune { channel, alone, .. } => Some((*channel, *alone)),
            Admission::Restore { output, .. } => Some((output.channel, false)),
            Admission::Refresh { room } | Admission::Join { room, .. } => {
                let live = self.parties.rooms.get(room)?.live.as_ref()?;
                Some((live.link.channel, false))
            }
            Admission::Create { .. } => None,
        }
    }

    // One account has a single active private channel. Overlapping starts
    // share a reservation even before we know each channel's audience. The
    // repository binds it to the first private channel that commits. Public
    // and shared grants ignore it. Other checks use the existing room.
    fn channel_lookup(
        &self,
        key: DeviceKey,
        channel: Uuid,
        action: ChannelCheck,
        admission: &Admission,
    ) -> PartyLookup {
        let private_run = match action {
            ChannelCheck::Tune { alone: false }
                if self.devices[&key].party_version
                    >= PRIVATE_CHANNEL_VERSION =>
            {
                let opening =
                    self.parties.pending.iter().find_map(|(link, p)| {
                        let PartyLookup::Channel {
                            action: ChannelCheck::Tune { alone: false },
                            private_run: Some(run),
                            ..
                        } = *p.check.lookup
                        else {
                            return None;
                        };
                        (self.key_for(*link)?.account_id == key.account_id)
                            .then_some(run)
                    });
                Some(opening.unwrap_or_else(|| {
                    let scope =
                        Uuid::new_v5(&self.boot_id, b"private channel room");
                    Uuid::new_v5(&scope, &self.parties.checks.to_be_bytes())
                }))
            }
            ChannelCheck::Current { .. } => self
                .parties
                .live_room(channel)
                .filter(|r| r.private_account() == Some(key.account_id))
                .map(|r| r.id),
            _ => None,
        };
        PartyLookup::Channel {
            channel,
            action,
            private_run,
            listening: self.devices[&key].party_version >= LISTENING_VERSION,
            adopting: admission.returns(),
            viewers: Vec::new(),
        }
    }

    pub(super) fn request_channel(
        &mut self,
        link: LinkId,
        request: Uuid,
        (channel, alone): (Uuid, bool),
        admission: Admission,
        now: Now,
    ) {
        let Some(key) = self.key_for(link) else {
            return;
        };
        if self.devices[&key].party_version < CHANNEL_VERSION {
            self.refuse_party(link, request, PartyProblem::Unavailable, now);
            return;
        }
        let action = match &admission {
            Admission::Restore { output, .. } => presents(key, output),
            _ => self.parties.channel_check(key, channel, alone),
        };
        let lookup = self.channel_lookup(key, channel, action, &admission);
        let check = self.next_check(lookup);
        let timeout = if self.devices[&key].party_version >= PRESENCE_VERSION
            && matches!(admission, Admission::Tune { .. })
        {
            TUNE_TIMEOUT
        } else {
            ACCESS_TIMEOUT
        };
        self.parties.pending.insert(
            link,
            PendingAccess {
                check: check.clone(),
                request,
                admission,
                probe: None,
                deadline: now.us.saturating_add(timeout),
            },
        );
        if action != ChannelCheck::Waiting {
            self.effects.push(Effect::CheckParty { link, check });
        }
    }

    pub(super) fn channel_access(
        &mut self,
        link: LinkId,
        check: PartyCheck,
        grant: Option<PartyGrant>,
        now: Now,
    ) {
        let PartyLookup::Channel {
            channel,
            action,
            private_run,
            ..
        } = *check.lookup
        else {
            return;
        };
        if self
            .parties
            .pending
            .get(&link)
            .is_none_or(|p| p.check != check)
        {
            self.change_result(link, check, grant, now);
            return;
        }
        let Some(key) = self.key_for(link) else {
            return;
        };
        if self.seat_is_gone(key, link, now) {
            return;
        }
        // A simultaneous first play or title change can supersede even
        // a negative result. Recheck only against another live selection.
        // Losing a host cannot turn a guest into a local playback owner.
        if !self
            .parties
            .pending
            .get(&link)
            .is_some_and(|p| matches!(p.admission, Admission::Restore { .. }))
            && !matches!(action, ChannelCheck::Tune { alone: true })
        {
            let actual = self.parties.channel_check(key, channel, false);
            if actual != action
                && !matches!(actual, ChannelCheck::Tune { .. })
                && self.recheck_channel(link, channel, actual, now)
            {
                return;
            }
        }
        // Never interrupt a reconnecting or recently closed solo screen
        // based on one stale reading. The normal join check still wins above.
        if let Some(ChannelGrant::Occupied { launch, stamp }) =
            grant.as_ref().and_then(|grant| grant.live.as_ref())
            && matches!(action, ChannelCheck::Tune { .. })
            && self.devices[&key].party_version >= PRESENCE_VERSION
            && self
                .parties
                .pending
                .get(&link)
                .is_some_and(|p| matches!(p.admission, Admission::Tune { .. }))
            && self.probe_renderer(link, *launch, *stamp, now)
        {
            return;
        }
        let pending = self.parties.pending.remove(&link).unwrap();
        let request = pending.request;
        if let Admission::Restore { output, at } = pending.admission {
            let told = (output, at);
            self.restore_presenter(link, key, request, told, grant, now);
            return;
        }
        let Some(grant) = grant else {
            if !matches!(pending.admission, Admission::Tune { .. }) {
                self.drop_member(key, Some(PartyProblem::Unavailable), now);
            }
            if !request.is_nil() {
                self.refuse_party(
                    link,
                    request,
                    PartyProblem::Unavailable,
                    now,
                );
            }
            return;
        };
        let queued = match pending.admission {
            Admission::Tune { queued, .. } => queued,
            _ => None,
        };
        if queued.is_some()
            && !matches!(grant.live.as_ref(),Some(ChannelGrant::Programme{live,..})
            if live.link.playlist.is_some_and(|p|p.personal_queue))
        {
            self.refuse_party(link, request, PartyProblem::Unavailable, now);
            return;
        }
        let alone = matches!(action, ChannelCheck::Tune { alone: true });
        let actual = self.parties.channel_check(key, channel, alone);
        if actual != action {
            if !request.is_nil() {
                self.refuse_party(link, request, PartyProblem::Changed, now);
            }
            return;
        }
        if matches!(action, ChannelCheck::Tune { .. })
            && matches!(
                grant.live,
                Some(
                    ChannelGrant::Local
                        | ChannelGrant::LocalIdle
                        | ChannelGrant::Occupied { .. }
                )
            )
        {
            if !matches!(pending.admission, Admission::Tune { .. }) {
                return;
            }
            let publish = !alone && grant.can_host;
            // A group from before a restart can wait for this very host.
            let awaited = publish
                && self.parties.live_room(channel).is_some_and(|r| {
                    r.presenter().is_some_and(|(host, _)| host == key)
                });
            if publish
                && let Some(feed) = self
                    .parties
                    .channels
                    .feeds
                    .get_mut(&channel)
                    .filter(|f| f.source == key)
            {
                feed.admission = request;
            } else {
                if !awaited {
                    self.stop_presenting(key, now);
                }
                if publish {
                    self.parties.channels.feeds.insert(
                        channel,
                        Feed {
                            source: key,
                            admission: request,
                            sample: None,
                            updated: now.us,
                        },
                    );
                }
            }
            self.party_send(
                link,
                PartyEvent::ChannelReady {
                    request,
                    channel,
                    publish,
                    idle: self.devices[&key].party_version >= PRESENCE_VERSION
                        && matches!(grant.live, Some(ChannelGrant::LocalIdle)),
                },
                now,
            );
            return;
        }
        let (live, media, position_us) = match grant.live.as_ref() {
            Some(ChannelGrant::Programme {
                live,
                media,
                position_us,
            }) if live.link.channel == channel
                && matches!(live.authority, ChannelAuthority::Playlist)
                    == live.link.playlist.is_some()
                && (live.link.playlist.is_none()
                    || self.devices[&key].party_version
                        >= LISTENING_VERSION)
                && !alone
                && !live.occurrence.is_nil() =>
            {
                (live.as_ref(), media, *position_us)
            }
            Some(ChannelGrant::Busy)
                if matches!(action, ChannelCheck::Tune { .. }) =>
            {
                // An account has one such channel at a time. After a restart
                // that can be one that its screens are still on the way to.
                let before = self
                    .parties
                    .rooms
                    .values()
                    .find(|r| {
                        r.deserted.is_some()
                            && r.private_account() == Some(key.account_id)
                    })
                    .map(|r| (r.id, self.parties.abandoned(r, now)));
                match before {
                    Some((room, true)) => {
                        self.end_party(room, now);
                        self.request_access(
                            link,
                            request,
                            None,
                            pending.admission,
                            now,
                        );
                    }
                    Some((_, false)) => {
                        let at = now.us.saturating_add(SECOND);
                        let probe = Some(Probe::again(Uuid::nil(), at));
                        let waiting = PendingAccess { probe, ..pending };
                        self.parties.pending.insert(link, waiting);
                    }
                    None => {
                        let problem = PartyProblem::Busy;
                        self.refuse_party(link, request, problem, now);
                    }
                }
                return;
            }
            Some(ChannelGrant::Empty)
                if matches!(action, ChannelCheck::Tune { alone: false }) =>
            {
                self.refuse_party(
                    link,
                    request,
                    PartyProblem::NoProgramme,
                    now,
                );
                return;
            }
            _ => {
                self.refuse_party(
                    link,
                    request,
                    PartyProblem::Unavailable,
                    now,
                );
                return;
            }
        };
        if let Some(account) = live.private_account()
            && (account != key.account_id || private_run.is_none())
        {
            self.refuse_party(link, request, PartyProblem::Unavailable, now);
            return;
        }
        let authorized = match action {
            ChannelCheck::Follow {
                device,
                launch,
                target,
            } => {
                // The host can be away for a moment. That says nothing about
                // those who follow it, and the group ends if it stays away.
                let host = self.devices.get(&device);
                grant.can_join
                    && target == media.target()
                    && live.presenter().is_some_and(|p| {
                        p.device == device && p.launch == launch
                    })
                    && (pending.admission.has_seat()
                        || host.is_some_and(|d| d.link.is_some()))
            }
            ChannelCheck::Tune { alone: false } => {
                grant.can_host
                    && live.presenter().is_none()
                    && queued.is_some()
                        == live.link.playlist.is_some_and(|p| p.personal_queue)
                    && queued.is_none_or(|(us, _)| {
                        media.duration_us.is_none_or(|end| us < end)
                    })
            }
            ChannelCheck::Current { occurrence } => {
                live.presenter().is_none()
                    && occurrence == live.occurrence
                    && self.parties.live_room(channel).is_some_and(|r| {
                        if key == r.host {
                            grant.can_host
                        } else {
                            grant.can_join
                        }
                    })
            }
            _ => false,
        };
        if !authorized {
            if !matches!(pending.admission, Admission::Tune { .. }) {
                self.drop_member(key, Some(PartyProblem::Unavailable), now);
            }
            if !request.is_nil() {
                self.refuse_party(
                    link,
                    request,
                    PartyProblem::Unavailable,
                    now,
                );
            }
            return;
        }
        let id = if let Some(room) = self.parties.live_room(channel) {
            if room.target() != Some(media.target())
                || room.occurrence != Some(live.occurrence)
                || !room
                    .live
                    .as_ref()
                    .is_some_and(|current| current.same_authority(live))
                || (room.private_account().is_some()
                    && private_run != Some(room.id))
                || room.shared != live.shared_controls()
                || room.live.as_ref().and_then(|v| v.link.playlist)
                    != live.link.playlist
                || self.parties.channels.changes.contains_key(&room.id)
            {
                if !request.is_nil() {
                    self.refuse_party(
                        link,
                        request,
                        PartyProblem::Changed,
                        now,
                    );
                }
                return;
            }
            match pending.admission {
                Admission::Refresh { room: id } if id == room.id => {
                    if let Some(screen) =
                        self.parties.rooms.get_mut(&id).and_then(|r| {
                            r.screens
                                .iter_mut()
                                .find(|s| s.key == key && s.link == Some(link))
                        })
                    {
                        screen.unchecked = None;
                        screen.refresh_at =
                            now.us.saturating_add(ACCESS_INTERVAL);
                        screen.can_host = grant.can_host;
                    }
                    return;
                }
                Admission::Join { room: id, via }
                    if via.has_seat()
                        && id == room.id
                        && self.parties.membership.get(&key) == Some(&id) => {}
                Admission::Join {
                    room: id,
                    via: Via::OwnScreen,
                } if id == room.id
                    && (room.private_account() == Some(key.account_id)
                        || (room.playlist()
                            && self.routing_into_playlist(
                                id, link, request, now,
                            )))
                    && room.screens.len() < MAX_SCREENS
                    && !self.parties.membership.contains_key(&key) => {}
                Admission::Tune { .. }
                    if !self.parties.membership.contains_key(&key) =>
                {
                    if room.screens.len()
                        + usize::from(room.presenter().is_some())
                        >= MAX_SCREENS
                    {
                        self.refuse_party(
                            link,
                            request,
                            PartyProblem::Full,
                            now,
                        );
                        return;
                    }
                }
                _ => return,
            }
            let id = room.id;
            if let Admission::Join {
                via: Via::Return(start),
                ..
            } = pending.admission
            {
                let room = self.parties.rooms.get_mut(&id).unwrap();
                room.find_place(start, now);
            }
            id
        } else {
            let id = if live.private_account().is_some() {
                private_run.expect("private room checked above")
            } else {
                grant.room
            };
            if !matches!(pending.admission, Admission::Tune { .. })
                || self.parties.membership.contains_key(&key)
                || self.parties.rooms.contains_key(&id)
            {
                return;
            }
            let (playing, position_us) = self
                .parties
                .channels
                .feeds
                .get(&channel)
                .and_then(|f| f.position(now))
                .unwrap_or((false, position_us));
            // Start a promoted queue only after the renderer is ready.
            // A paused queue stays paused even on the first Ready.
            let position_us =
                queued.map_or(position_us, |(position, _)| position);
            let host = live.presenter().map_or(key, |p| p.device);
            self.parties.rooms.insert(
                id,
                Room {
                    adrift: None,
                    host_due: None,
                    deserted: None,
                    stored_at: now.us,
                    order: None,
                    awaiting_output: live.presenter().is_none()
                        && queued.is_none_or(|(_, playing)| playing),
                    id,
                    live: Some(live.clone()),
                    host,
                    code: grant.code.clone(),
                    shared: live.shared_controls(),
                    version: if live.link.playlist.is_some() {
                        LISTENING_VERSION
                    } else {
                        CHANNEL_VERSION
                    },
                    automatic: false,
                    occurrence: Some(live.occurrence),
                    channel: None,
                    queue: Vec::new(),
                    queue_revision: 1,
                    blocked: false,
                    media: Some(media.clone()),
                    expires: now.us.saturating_add(ROOM_LIFETIME),
                    used_at: now.us,
                    screens: Vec::new(),
                    timeline: PlaybackTimeline {
                        clock_id: self.boot_id,
                        anchor_us: now.us,
                        position_us: position_us
                            .min(media.duration_us.unwrap_or(MAX_POSITION)),
                        rate_ppm: if playing { 1_000_000 } else { 0 },
                    },
                    revision: 1,
                    acted: 1,
                    sequence: 0,
                },
            );
            id
        };
        self.admit_screen((key, link), id, request, grant, &[], now);
    }
}
