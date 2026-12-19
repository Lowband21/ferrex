//! Shared native watch-party lifecycle. The connection owner supplies a fresh
//! run per login, delivers events only from its current remote link, and executes
//! the returned effects on that same player. Room commands are boot-scoped.
use crate::{
    party::*,
    wire::{ClientFrame, Intent},
};
use uuid::Uuid;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct PartyView {
    pub available: bool,
    pub joining: bool,
    pub reconnecting: bool,
    pub current: Option<PartySnapshot>,
    pub rooms: Vec<PartyListing>,
    pub problem: Option<PartyProblem>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Enum))]
pub enum PartyInput {
    Welcome {
        boot: Uuid,
        version: Option<u16>,
    },
    Disconnected,
    Request {
        request: PartyRequest,
    },
    Received {
        event: PartyEvent,
    },
    /// Local stop, replacement or dismissal of a pending launch.
    Withdraw,
    Tick,
}

#[derive(Clone, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Enum))]
pub enum PartyEffect {
    Load {
        media: PartyMedia,
        position_us: u64,
    },
    /// Stop any temporary corrections and wait paused at the current scene.
    Pause,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct PartyStep {
    pub view: PartyView,
    pub outgoing: Vec<ClientFrame>,
    pub effect: Option<PartyEffect>,
}

#[derive(Clone, Debug)]
struct Admission {
    id: Uuid,
    request: PartyRequest,
    until: u64,
}

#[derive(Debug)]
pub struct PartyClient {
    run: Uuid,
    boot: Option<Uuid>,
    next: u64,
    view: PartyView,
    pending: Option<Admission>,
    discovery: Option<Uuid>,
    control: Option<Uuid>,
    /// If the link went away during Leave, retire the seat on reconnect.
    leaving: Option<Uuid>,
    cancelling: Option<Uuid>,
}

impl PartyClient {
    pub fn new(run: Uuid) -> Self {
        Self {
            run,
            boot: None,
            next: 0,
            view: PartyView::default(),
            pending: None,
            discovery: None,
            control: None,
            leaving: None,
            cancelling: None,
        }
    }

    pub fn view(&self) -> &PartyView {
        &self.view
    }

    fn send(&mut self, request: PartyRequest, out: &mut PartyStep) -> Uuid {
        self.next += 1;
        let id = Uuid::new_v5(&self.run, &self.next.to_be_bytes());
        out.outgoing.push(ClientFrame::Intent {
            id,
            intent: Intent::Party { request },
        });
        id
    }

    fn clear(&mut self, problem: Option<PartyProblem>, out: &mut PartyStep) {
        if self.view.current.is_some() {
            out.effect = Some(PartyEffect::Pause);
        }
        self.view.current = None;
        self.view.reconnecting = false;
        self.view.joining = false;
        self.view.rooms.clear();
        self.view.problem = problem;
        self.pending = None;
        self.control = None;
    }

    fn withdraw(&mut self, out: &mut PartyStep, now: u64) {
        if let Some(room) = self.view.current.as_ref().map(|s| s.room) {
            self.request(PartyRequest::Leave { room }, now, out);
        } else if let Some(pending) = self.pending.take() {
            // A queued Cancel may die with the socket. Keep its admission
            // key just like Leave until a later admission supersedes it.
            self.cancelling = Some(pending.id);
            if self.view.available {
                self.send(
                    PartyRequest::Cancel {
                        admission: pending.id,
                    },
                    out,
                );
            }
        }
    }

    fn request(
        &mut self,
        request: PartyRequest,
        now: u64,
        out: &mut PartyStep,
    ) {
        if let PartyRequest::Leave { room } = request {
            if self.view.current.as_ref().is_some_and(|s| s.room == room) {
                self.leaving = Some(room);
                if self.view.available {
                    self.send(request, out);
                }
                self.clear(None, out);
            }
            return;
        }
        if !self.view.available {
            self.view.problem = Some(PartyProblem::Disconnected);
            return;
        }
        if !matches!(request, PartyRequest::Report { .. }) {
            self.view.problem = None;
        }
        match request {
            PartyRequest::Discover => {
                self.discovery = Some(self.send(request, out));
            }
            PartyRequest::Create { .. }
            | PartyRequest::Join { .. }
            | PartyRequest::JoinOwn { .. }
            | PartyRequest::Resume { .. } => {
                if self.pending.is_some()
                    || (self.view.current.is_some()
                        && !matches!(request, PartyRequest::Resume { .. }))
                {
                    return;
                }
                let id = self.send(request.clone(), out);
                self.pending = Some(Admission {
                    id,
                    request,
                    until: now.saturating_add(15_000_000),
                });
                self.view.joining = true;
            }
            PartyRequest::Report { .. } => {
                self.send(request, out);
            }
            _ => {
                self.control = Some(self.send(request, out));
            }
        }
    }

    fn valid(&self, snapshot: &PartySnapshot) -> bool {
        Some(snapshot.timeline.clock_id) == self.boot
            && matches!(snapshot.timeline.rate_ppm, 0 | 1_000_000)
            && snapshot.members.len() <= MAX_SCREENS
            && snapshot.members.iter().filter(|s| s.host).count() == 1
            && snapshot.members.iter().filter(|s| s.yours).count() == 1
            && snapshot.host()
                == snapshot.members.iter().any(|s| s.host && s.yours)
    }

    fn receive(&mut self, event: PartyEvent, out: &mut PartyStep) {
        if !self.view.available {
            return;
        }
        match event {
            PartyEvent::Rooms { request, rooms }
                if self.discovery == Some(request) =>
            {
                self.view.rooms = rooms;
                self.discovery = None;
            }
            PartyEvent::Joined { request, snapshot }
                if self.valid(&snapshot) =>
            {
                let Some(pending) =
                    self.pending.as_ref().filter(|p| p.id == request)
                else {
                    // Cancellation and a delayed admission may cross. Release
                    // only the unclaimed seat, never a newer active one.
                    if self.view.current.is_none() && self.pending.is_none() {
                        self.send(
                            PartyRequest::Leave {
                                room: snapshot.room,
                            },
                            out,
                        );
                    }
                    return;
                };
                match &pending.request {
                    PartyRequest::Join { .. }
                    | PartyRequest::JoinOwn { .. } => {
                        out.effect = Some(PartyEffect::Load {
                            media: snapshot.media.clone(),
                            position_us: snapshot.timeline.position_us,
                        });
                    }
                    PartyRequest::Create { target, .. }
                        if *target == snapshot.media.target() => {}
                    PartyRequest::Resume { room }
                        if *room == snapshot.room
                            && self.view.current.as_ref().is_some_and(
                                |old| old.media == snapshot.media,
                            ) => {}
                    _ => return,
                }
                self.view.joining = false;
                self.view.reconnecting = false;
                self.view.problem = None;
                self.view.rooms.clear();
                self.view.current = Some(snapshot);
                self.pending = None;
                self.discovery = None;
                self.leaving = None;
                self.cancelling = None;
            }
            PartyEvent::Changed { snapshot }
                if !self.view.reconnecting && self.valid(&snapshot) =>
            {
                if self.view.current.as_ref().is_some_and(|old| {
                    old.room == snapshot.room
                        && old.media == snapshot.media
                        && old.sequence < snapshot.sequence
                        && old.revision <= snapshot.revision
                }) {
                    self.view.current = Some(snapshot);
                }
            }
            PartyEvent::Left { room, reason } => {
                if self.leaving == Some(room) {
                    self.leaving = None;
                }
                if self.view.current.as_ref().is_some_and(|r| r.room == room) {
                    self.clear(reason, out);
                }
            }
            PartyEvent::Refused { request, problem } => {
                if self.pending.as_ref().is_some_and(|p| p.id == request) {
                    self.clear(Some(problem), out);
                } else if self.control == Some(request)
                    || self.discovery == Some(request)
                {
                    self.view.problem = Some(problem);
                }
            }
            _ => {}
        }
    }

    pub fn step(&mut self, input: PartyInput, now: u64) -> PartyStep {
        let mut out = PartyStep::default();
        if self.pending.as_ref().is_some_and(|p| now >= p.until) {
            self.withdraw(&mut out, now);
            self.clear(Some(PartyProblem::Disconnected), &mut out);
        }
        match input {
            PartyInput::Welcome { boot, version } => {
                self.view.available = version == Some(PARTY_VERSION);
                if self.boot.is_some_and(|old| old != boot)
                    || !self.view.available
                {
                    self.leaving = None;
                    self.cancelling = None;
                    if self.view.current.is_some() || self.pending.is_some() {
                        self.clear(Some(PartyProblem::Ended), &mut out);
                    }
                }
                self.boot = Some(boot);
                if self.view.available {
                    if let Some(admission) = self.cancelling {
                        self.send(PartyRequest::Cancel { admission }, &mut out);
                    }
                    if let Some(room) = self.leaving {
                        self.send(PartyRequest::Leave { room }, &mut out);
                    }
                    if let Some(p) = &self.pending {
                        out.outgoing.push(ClientFrame::Intent {
                            id: p.id,
                            intent: Intent::Party {
                                request: p.request.clone(),
                            },
                        });
                    } else if let Some(snapshot) = &self.view.current {
                        self.request(
                            PartyRequest::Resume {
                                room: snapshot.room,
                            },
                            now,
                            &mut out,
                        );
                    }
                }
            }
            PartyInput::Disconnected => {
                self.view.available = false;
                self.view.rooms.clear();
                self.discovery = None;
                if self.view.current.is_some() {
                    self.view.reconnecting = true;
                    out.effect = Some(PartyEffect::Pause);
                }
            }
            PartyInput::Request { request } => {
                self.request(request, now, &mut out)
            }
            PartyInput::Received { event } => self.receive(event, &mut out),
            PartyInput::Withdraw => {
                self.withdraw(&mut out, now);
                self.clear(None, &mut out);
                out.effect = None;
            }
            PartyInput::Tick => {}
        }
        out.view = self.view.clone();
        out
    }
}
