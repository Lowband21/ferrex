//! Only the links that own the source and destination can accept their
//! respective admissions. Keep the source until the new screen reports sync.
use super::*;
use crate::devices::{
    DEVICES_VERSION, DeviceGroup, DeviceOperation, DevicePrompt, DeviceRoute,
    DeviceRouting, DeviceSession, DeviceSource, GroupAction, GroupTransport,
    device_controls, group_control,
};

#[derive(Debug, Clone, Copy)]
pub(super) struct PendingRoute {
    intent: IntentKey,
    caller: LinkId,
    from: LinkId,
    to: LinkId,
    route: DeviceRoute,
    admission: Option<Uuid>,
    /// The exact new seat. A reconnect or a later Join cannot complete it.
    loading: Option<Uuid>,
    promote: bool,
    deadline: u64,
}

impl PendingRoute {
    fn hosting(self) -> bool {
        !matches!(self.route.source, DeviceSource::Group { .. })
    }

    fn next(self) -> (DeviceKey, LinkId) {
        if self.hosting() {
            (self.route.from, self.from)
        } else {
            (self.route.to, self.to)
        }
    }

    fn prompt(self, ticket: Uuid) -> PartyEvent {
        let expected = match self.route.source {
            DeviceSource::Playback { expected } => Some(expected),
            DeviceSource::Here => None,
            DeviceSource::Group { .. } => self.route.replacing,
        };
        PartyEvent::PrepareDevice {
            prompt: DevicePrompt {
                ticket,
                local_request: (self.caller == self.next().1)
                    .then_some(self.intent.id),
                hosting: self.hosting(),
                expected,
            },
        }
    }
}

impl Room {
    // Both the roster and the command guard must expose exactly the same
    // rooms. A published channel is never an invitation to route a device.
    fn device_version(&self, account: Uuid) -> Option<u16> {
        if self.order.is_some() {
            Some(self.version)
        } else if self.live.is_none() {
            Some(DEVICES_VERSION)
        } else if self.playlist() {
            Some(LISTENING_VERSION)
        } else if self.private_account() == Some(account) {
            Some(PRIVATE_CHANNEL_VERSION)
        } else {
            None
        }
    }
}

impl HubCore {
    pub(in crate::hub) fn roster_device(
        &self,
        key: DeviceKey,
        device: &LiveDevice,
        version: u16,
        now: Now,
    ) -> Device {
        Device {
            key,
            presence: device.presence(now),
            caps: device.caps,
            state: device.state.clone(),
            display_name: device.display_name.clone(),
            platform: device.platform.clone(),
            last_seen_unix_ms: Some(device.last_seen_unix_ms),
            routing: (version >= DEVICES_VERSION).then(|| {
                let group = self
                    .parties
                    .membership
                    .get(&key)
                    .and_then(|id| self.parties.rooms.get(id))
                    .and_then(|room| {
                        let required_version =
                            room.device_version(key.account_id)?;
                        if version < required_version || room.excluded(key) {
                            return None;
                        }
                        let seat =
                            room.screens.iter().find(|s| s.key == key)?;
                        // Keep a dropped screen reserved during its grace
                        // period without advertising a new item before
                        // the replacement link has been admitted.
                        let admitted = room.order.is_none()
                            || (seat.link.is_some()
                                && seat.link == device.link);
                        let host = key == room.host;
                        let transport = (version >= LISTED_VERSION
                            && (host || room.shared)
                            && seat.link.is_some()
                            && seat.link == device.link
                            && matches!(
                                seat.health,
                                PartyHealth::Ready | PartyHealth::BestEffort
                            )
                            && room.occurrence.is_some()
                            && room.media.is_some()
                            && !room.blocked
                            && !self.parties.advances.contains_key(&room.id)
                            && !self
                                .parties
                                .channels
                                .changes
                                .contains_key(&room.id))
                        .then(|| GroupTransport {
                            revision: room.revision,
                            timeline: room.timeline,
                            duration_us: room
                                .media
                                .as_ref()
                                .and_then(|m| m.duration_us),
                        });
                        Some(DeviceGroup {
                            transport,
                            required_version,
                            room: room.id,
                            member: seat.id,
                            occurrence: room.occurrence.filter(|_| admitted),
                            title: room
                                .media
                                .as_ref()
                                .filter(|_| admitted)
                                .map(|m| m.title.clone()),
                            playing: admitted && room.timeline.rate_ppm > 0,
                            health: seat.health,
                            host,
                            screens: room.screens.len() as u32,
                            removable: room.screens.len() > 1
                                && (!host
                                    || room.screens.iter().any(|s| {
                                        s.key != key
                                            && s.can_host
                                            && room.order_successor(s)
                                            && (room.order.is_none()
                                                || s.key.account_id
                                                    == key.account_id)
                                            && s.link.is_some()
                                            && (!room.playlist()
                                                || (matches!(
                                                s.health,
                                                PartyHealth::Ready
                                                    | PartyHealth::BestEffort
                                            ) && (room.shared
                                                    || s.key.account_id
                                                        == key.account_id)))
                                    })),
                        })
                    });
                DeviceRouting {
                    version: device.party_version,
                    supported: device.party_version >= DEVICES_VERSION,
                    order_add: device.order_add.filter(|expected| {
                        version >= LISTED_VERSION
                            && group.is_none()
                            && device.link.is_some()
                            && device
                                .state
                                .session
                                .as_ref()
                                .map(DeviceSession::from)
                                == Some(*expected)
                    }),
                    group,
                }
            }),
        }
    }

    pub(super) fn device_routing_busy(&self, key: DeviceKey) -> bool {
        self.parties
            .routes
            .values()
            .any(|p| p.route.from == key || p.route.to == key)
    }

    /// An authorization response can race a song change, departure or
    /// destination replacement. Recheck the exact action before admission.
    pub(super) fn routing_into_playlist(
        &self,
        room: Uuid,
        link: LinkId,
        request: Uuid,
        now: Now,
    ) -> bool {
        self.parties.routes.values().any(|p|{
            p.to==link && p.admission==Some(request)
                && matches!(p.route.source, DeviceSource::Group{room:id,..} if room==id)
                && self.route_allowed(p.intent.controller,p.route,now)
        })
    }

    fn route_allowed(
        &self,
        controller: DeviceKey,
        route: DeviceRoute,
        now: Now,
    ) -> bool {
        let account = controller.account_id;
        if route.from.account_id != account || route.to.account_id != account {
            return false;
        }
        let (Some(c), Some(from), Some(to)) = (
            self.devices.get(&controller),
            self.devices.get(&route.from),
            self.devices.get(&route.to),
        ) else {
            return false;
        };
        if [route.from, route.to].iter().any(|k| {
            self.parties
                .membership
                .get(k)
                .and_then(|id| self.parties.rooms.get(id))
                .is_some_and(|r| {
                    r.device_version(account)
                        .is_none_or(|min| c.controller_version < min)
                        || (r.order.is_some()
                            && (r.blocked
                                || r.excluded(*k)
                                || self.parties.advances.contains_key(&r.id)
                                || from.party_version < r.version
                                || to.party_version < r.version))
                        || (r.playlist()
                            && (from.party_version < LISTENING_VERSION
                                || to.party_version < LISTENING_VERSION
                                || self
                                    .parties
                                    .channels
                                    .changes
                                    .contains_key(&r.id)))
                })
        }) {
            return false;
        }
        if c.controller_version < DEVICES_VERSION {
            return false;
        }
        // A reconnect can briefly leave two reports for a handed-off session.
        // Do not turn a superseded player back into an independent host.
        if let DeviceSource::Playback { expected } = route.source
            && self
                .renderer(account, expected.id)
                .is_none_or(|owner| owner.key != route.from)
        {
            return false;
        }
        let from =
            self.roster_device(route.from, from, c.controller_version, now);
        let to = self.roster_device(route.to, to, c.controller_version, now);
        device_controls(
            controller,
            Some(&from),
            &to,
            route.source == DeviceSource::Here,
        )
        .allows(&route)
    }

    pub(super) fn group_control(
        &mut self,
        link: LinkId,
        intent: IntentKey,
        command: PartyRequest,
        now: Now,
    ) {
        let PartyRequest::GroupControl {
            screen,
            room,
            action,
            ..
        } = command
        else {
            return;
        };
        let caller = intent.controller;
        let version = self.devices[&caller].controller_version;
        // Re-project permissions and match the entire tuple, including the
        // selected member, occurrence and transport revision. In particular
        // the private opaque item of a Music renderer is never a seek token.
        let current = self
            .devices
            .get(&screen)
            .filter(|_| {
                screen.account_id == caller.account_id
                    && version >= LISTED_VERSION
            })
            .map(|d| self.roster_device(screen, d, version, now));
        if !self.parties.retired.contains(&intent)
            && current.as_ref().and_then(|d| group_control(d, action))
                == Some(command)
            && let Some(active) = self.parties.rooms.get_mut(&room)
            && let Some(media) = &active.media
        {
            let control = match action {
                GroupAction::Play => Action::Play,
                GroupAction::Pause => Action::Pause,
                GroupAction::Seek { us } => Action::Seek {
                    item: media.item,
                    us,
                },
            };
            if active.control(screen, control, now).is_ok() {
                self.parties.retire(caller, intent.id);
                self.broadcast_party(room, now);
                self.party_send(
                    link,
                    PartyEvent::Routed {
                        request: intent.id,
                        room: Some(room),
                    },
                    now,
                );
                return;
            }
        }
        self.refuse_party(link, intent.id, PartyProblem::Changed, now);
    }

    pub(super) fn route_devices(
        &mut self,
        link: LinkId,
        intent: IntentKey,
        route: DeviceRoute,
        now: Now,
    ) {
        let ticket = command_id(self.boot_id, intent, b"devices");
        if self.parties.routes.contains_key(&ticket) {
            return;
        }
        if self.parties.retired.contains(&intent)
            || !self.route_allowed(intent.controller, route, now)
        {
            self.refuse_party(link, intent.id, PartyProblem::Changed, now);
            return;
        }
        if self.parties.routes.len() >= MAX_PENDING
            || [route.from, route.to].into_iter().any(|key| {
                self.device_routing_busy(key)
                    || self.pending.values().any(|p| {
                        p.target == key
                            || p.source.as_ref().is_some_and(|s| s.key == key)
                    })
            })
        {
            self.refuse_party(link, intent.id, PartyProblem::Busy, now);
            return;
        }
        // Charge one admission for both screens. A remove never needs a
        // library lookup and must remain possible after the limit.
        if route.action != DeviceOperation::Remove
            && !self
                .parties
                .allow_attempt(intent.controller.account_id, now)
        {
            self.refuse_party(
                link,
                intent.id,
                PartyProblem::TooManyAttempts,
                now,
            );
            return;
        }
        self.parties.retire(intent.controller, intent.id);
        if route.action == DeviceOperation::Remove {
            self.leave_screen(route.to, None, Some(true), now);
            self.party_send(
                link,
                PartyEvent::Routed {
                    request: intent.id,
                    room: None,
                },
                now,
            );
            return;
        }
        let promote = matches!(route.source,DeviceSource::Playback{expected} if self.devices[&route.from].order_add==Some(expected));
        let pending = PendingRoute {
            promote,
            intent,
            caller: link,
            route,
            from: self.devices[&route.from].link.unwrap(),
            to: self.devices[&route.to].link.unwrap(),
            admission: None,
            loading: None,
            // A private catalog receiver needs local confirmation first.
            deadline: now.us.saturating_add(
                if promote
                    || route.replacing.is_some()
                        && self.devices[&route.to]
                            .state
                            .session
                            .as_ref()
                            .is_some_and(|s| s.control_only)
                {
                    30 * SECOND
                } else {
                    ACCESS_TIMEOUT
                },
            ),
        };
        self.parties.routes.insert(ticket, pending);
        self.party_send(pending.next().1, pending.prompt(ticket), now);
    }

    pub(super) fn decline_device(
        &mut self,
        link: LinkId,
        ticket: Uuid,
        now: Now,
    ) {
        if self
            .parties
            .routes
            .get(&ticket)
            .is_some_and(|p| p.next().1 == link && p.admission.is_none())
        {
            self.fail_route(ticket, PartyProblem::Busy, now);
        }
    }

    pub(super) fn promote_order(
        &mut self,
        link: LinkId,
        intent: IntentKey,
        ticket: Uuid,
        now: Now,
    ) -> bool {
        let Some(p) = self.parties.routes.get(&ticket).copied() else {
            return false;
        };
        if !p.promote
            || !matches!(p.route.source,DeviceSource::Playback{expected} if self.devices[&p.route.from].order_add==Some(expected))
            || !p.hosting()
            || p.next() != (intent.controller, link)
            || p.admission.is_some()
            || now.us >= p.deadline
            || self.parties.pending.contains_key(&link)
            || self.parties.membership.contains_key(&intent.controller)
            || self.parties.retired.contains(&intent)
            || !self.route_allowed(p.intent.controller, p.route, now)
        {
            return false;
        }
        let pending = self.parties.routes.get_mut(&ticket).unwrap();
        pending.admission = Some(intent.id);
        pending.deadline = now.us.saturating_add(ACCESS_TIMEOUT);
        true
    }

    pub(super) fn accept_device(
        &mut self,
        link: LinkId,
        intent: IntentKey,
        ticket: Uuid,
        host: Option<DeviceStart>,
        now: Now,
    ) {
        let Some(p) = self.parties.routes.get(&ticket).copied().filter(|p| {
            p.next() == (intent.controller, link)
                && p.admission.is_none()
                && !(p.hosting() && p.promote)
                && p.hosting() == host.is_some()
        }) else {
            self.refuse_party(link, intent.id, PartyProblem::Changed, now);
            return;
        };
        if self.parties.pending.contains_key(&link)
            || self.parties.membership.contains_key(&intent.controller)
            || self.parties.retired.contains(&intent)
            || !self.route_allowed(p.intent.controller, p.route, now)
        {
            self.refuse_party(link, intent.id, PartyProblem::Busy, now);
            self.fail_route(ticket, PartyProblem::Busy, now);
            return;
        }
        let (target, admission) = if let Some(start) = host {
            if start.position_us > MAX_POSITION
                || matches!(p.route.source, DeviceSource::Playback { expected } if start.target.item != expected.item)
            {
                self.refuse_party(link, intent.id, PartyProblem::Changed, now);
                self.fail_route(ticket, PartyProblem::Changed, now);
                return;
            }
            (
                Some(start.target),
                Admission::Create {
                    position_us: start.position_us,
                    shared: true,
                    automatic: true,
                    playing_since: start.playing.then_some(now.us),
                },
            )
        } else {
            let DeviceSource::Group { room, .. } = p.route.source else {
                unreachable!()
            };
            (
                self.parties.rooms[&room].target(),
                Admission::Join {
                    room,
                    via: Via::OwnScreen,
                },
            )
        };
        let pending = self.parties.routes.get_mut(&ticket).unwrap();
        pending.admission = Some(intent.id);
        pending.deadline = now.us.saturating_add(ACCESS_TIMEOUT);
        self.request_access(link, intent.id, target, admission, now);
    }

    pub(in crate::hub) fn expire_device_routes(&mut self, now: Now) {
        let expired: Vec<_> = self
            .parties
            .routes
            .iter()
            .filter_map(|(&ticket, p)| (now.us >= p.deadline).then_some(ticket))
            .collect();
        for ticket in expired {
            self.fail_route(ticket, PartyProblem::Disconnected, now);
        }
    }

    fn fail_route(&mut self, ticket: Uuid, problem: PartyProblem, now: Now) {
        let Some(p) = self.parties.routes.remove(&ticket) else {
            return;
        };
        let (_, link) = p.next();
        if let Some(request) = p.admission
            && self
                .parties
                .pending
                .get(&link)
                .is_some_and(|a| a.request == request)
        {
            self.parties.pending.remove(&link);
            self.refuse_party(link, request, problem, now);
        }
        if let DeviceSource::Group { room, .. } = p.route.source
            && let Some(member) = p.loading
            && self.parties.rooms.get(&room).is_some_and(|r| {
                r.screens.iter().any(|s| {
                    s.key == p.route.to
                        && s.id == member
                        && Some(s.joined_by) == p.admission
                })
            })
        {
            self.leave_screen(p.route.to, None, Some(true), now);
        }
        if self.key_for(p.caller) == Some(p.intent.controller) {
            self.refuse_party(p.caller, p.intent.id, problem, now);
        }
    }

    pub(in crate::hub) fn progress_devices(&mut self, now: Now) {
        let tickets: Vec<_> = self.parties.routes.keys().copied().collect();
        for ticket in tickets {
            let Some(p) = self.parties.routes.get(&ticket).copied() else {
                continue;
            };
            if let Err(problem) = self.progress_route(ticket, p, now) {
                self.fail_route(ticket, problem, now);
            }
        }
        // Only a group created by Add/Move may disappear automatically. A
        // normal party, an invitation or a programme must survive a departure.
        let solo: Vec<_> = self
            .parties
            .rooms
            .values()
            .filter_map(|r| {
                if !r.automatic
                    || r.screens.len() != 1
                    || !r.queue.is_empty()
                    || r.channel.is_some()
                    || r.occurrence != Some(r.id)
                    || r.screens[0].link.is_none()
                    || self.device_routing_busy(r.host)
                    || self.devices[&r.host].party_version < DEVICES_VERSION
                {
                    return None;
                }
                Some(r.host)
            })
            .collect();
        for key in solo {
            self.leave_screen(key, None, Some(false), now);
        }
    }

    fn progress_route(
        &mut self,
        ticket: Uuid,
        p: PendingRoute,
        now: Now,
    ) -> Result<(), PartyProblem> {
        let changed = PartyProblem::Changed;
        let route = p.route;
        if self.key_for(p.caller) != Some(p.intent.controller)
            || self.key_for(p.from) != Some(route.from)
            || self.key_for(p.to) != Some(route.to)
        {
            return Err(PartyProblem::Disconnected);
        }
        if p.promote
            && matches!(route.source,DeviceSource::Playback{expected} if self.devices[&route.from].order_add!=Some(expected))
        {
            return Err(changed);
        }
        let (next, link) = p.next();
        if p.admission.is_none()
            || self
                .parties
                .pending
                .get(&link)
                .is_some_and(|a| Some(a.request) == p.admission)
        {
            return self
                .route_allowed(p.intent.controller, route, now)
                .then_some(())
                .ok_or(changed);
        }
        let id = *self
            .parties
            .membership
            .get(&next)
            .ok_or(PartyProblem::Unavailable)?;
        let r = &self.parties.rooms[&id];
        let seat = r
            .screens
            .iter()
            .find(|s| s.key == next && Some(s.joined_by) == p.admission)
            .ok_or(changed)?;
        if p.hosting() {
            let pending = self.parties.routes.get_mut(&ticket).unwrap();
            pending.route.source = DeviceSource::Group {
                room: id,
                member: seat.id,
                occurrence: r.occurrence,
            };
            pending.admission = None;
            pending.deadline =
                now.us.saturating_add(if route.replacing.is_some() {
                    30 * SECOND
                } else {
                    ACCESS_TIMEOUT
                });
            let prompt = pending.prompt(ticket);
            self.party_send(p.to, prompt, now);
            return Ok(());
        }
        let DeviceSource::Group {
            room,
            member,
            occurrence,
        } = route.source
        else {
            unreachable!()
        };
        if p.loading.is_none() {
            let pending = self.parties.routes.get_mut(&ticket).unwrap();
            pending.loading = Some(seat.id);
            pending.deadline = now.us.saturating_add(45 * SECOND);
        }
        if room != id
            || (r.order.is_some()
                && (r.blocked
                    || r.excluded(route.to)
                    || self.parties.advances.contains_key(&id)))
            || (r.playlist() && self.parties.channels.changes.contains_key(&id))
            || occurrence != r.occurrence
            || !r.screens.iter().any(|s| {
                s.key == route.from && s.id == member && s.link == Some(p.from)
            })
        {
            return Err(changed);
        }
        if r.media.is_some() {
            match seat.health {
                PartyHealth::Ready | PartyHealth::BestEffort => {}
                PartyHealth::Browsing | PartyHealth::Reconnecting => {
                    return Err(PartyProblem::Unavailable);
                }
                _ => return Ok(()),
            }
        }
        if route.action == DeviceOperation::Move {
            if r.host == route.from {
                if !seat.can_host {
                    return Err(PartyProblem::HostOnly);
                }
                let r = self.parties.rooms.get_mut(&id).unwrap();
                r.host = route.to;
                r.revision += 1;
            }
            self.leave_screen(route.from, None, Some(true), now);
        }
        self.parties.routes.remove(&ticket);
        self.party_send(
            p.caller,
            PartyEvent::Routed {
                request: p.intent.id,
                room: Some(id),
            },
            now,
        );
        Ok(())
    }
}
