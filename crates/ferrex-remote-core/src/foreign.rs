//! Typed native boundary. Rust owns wire decoding and behavioral decisions;
//! native adapters own transport, durable storage, clocks and player effects.
use crate::{
    client::{
        FollowContext, FollowDriver, FollowStep, RemoteContext, RosterPage,
        RosterStore,
    },
    controller::IntentWait,
    follow::{Lead, Sample},
    wire::*,
};
use std::sync::Mutex;

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Error)]
pub enum RemoteContractError {
    MessageTooLarge,
    InvalidFrame,
    ProtocolMismatch,
}
impl std::fmt::Display for RemoteContractError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{self:?}")
    }
}
impl std::error::Error for RemoteContractError {}

/// Decode with the server's own enums/defaults/bounds. Error strings never
/// include the incoming frame (which can contain private media metadata).
pub fn decode_remote_server(
    bytes: Vec<u8>,
) -> Result<ServerFrame, RemoteContractError> {
    if bytes.len() > MAX_MESSAGE_BYTES {
        return Err(RemoteContractError::MessageTooLarge);
    }
    serde_json::from_slice(&bytes)
        .map_err(|_| RemoteContractError::InvalidFrame)
}

#[uniffi::export]
pub fn decode_remote_client(
    bytes: Vec<u8>,
) -> Result<ClientFrame, RemoteContractError> {
    if bytes.len() > MAX_MESSAGE_BYTES {
        return Err(RemoteContractError::MessageTooLarge);
    }
    let frame: ClientFrame = serde_json::from_slice(&bytes)
        .map_err(|_| RemoteContractError::InvalidFrame)?;
    if matches!(&frame, ClientFrame::Hello(hello) if hello.protocol != PROTOCOL)
    {
        return Err(RemoteContractError::ProtocolMismatch);
    }
    Ok(frame)
}

#[uniffi::export]
pub fn encode_remote_client(
    frame: ClientFrame,
) -> Result<Vec<u8>, RemoteContractError> {
    let bytes = serde_json::to_vec(&frame)
        .map_err(|_| RemoteContractError::InvalidFrame)?;
    // Revalidate host-constructed values, including validated language tags.
    decode_remote_client(bytes.clone())?;
    Ok(bytes)
}

/// Native clients project a revision-bound roster page at a time.
#[uniffi::export]
pub fn playback_device_controls(
    you: DeviceKey,
    source: Option<Device>,
    devices: Vec<Device>,
    private_playback: bool,
) -> Vec<crate::devices::DeviceControls> {
    devices
        .iter()
        .map(|d| {
            crate::devices::device_controls(
                you,
                source.as_ref(),
                d,
                private_playback,
            )
        })
        .collect()
}

#[uniffi::export]
pub fn playback_group_control(
    device: Device,
    action: crate::devices::GroupAction,
) -> Option<crate::party::PartyRequest> {
    crate::devices::group_control(&device, action)
}

#[uniffi::export]
pub fn remote_protocol() -> u16 {
    PROTOCOL
}

#[uniffi::export]
pub fn remote_message_limit() -> u64 {
    MAX_MESSAGE_BYTES as u64
}

/// Acquisition effects and callbacks are fenced by authority and command.
#[derive(Debug, uniffi::Object)]
pub struct FollowHandle(Mutex<FollowDriver>);
#[uniffi::export]
impl FollowHandle {
    #[uniffi::constructor]
    pub fn new(
        context: FollowContext,
        leader: PlaybackTimeline,
        now_us: u64,
        lead: Lead,
    ) -> Self {
        Self(Mutex::new(FollowDriver::new(context, leader, now_us, lead)))
    }
    pub fn retarget(
        &self,
        context: FollowContext,
        leader: PlaybackTimeline,
        now_us: u64,
    ) -> bool {
        self.0
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .retarget(&context, leader, now_us)
    }
    pub fn cancel(&self) {
        self.0.lock().unwrap_or_else(|p| p.into_inner()).cancel();
    }
    pub fn step(
        &self,
        context: FollowContext,
        now_us: u64,
        sample: Option<Sample>,
    ) -> Option<FollowStep> {
        self.0
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .step(&context, now_us, sample)
    }
    /// `step` fenced by the context this handle was created with, so a host
    /// stepping every few milliseconds does not cross that context each time.
    pub fn advance(
        &self,
        now_us: u64,
        sample: Option<Sample>,
    ) -> Option<FollowStep> {
        self.0
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .advance(now_us, sample)
    }
}

/// Roster contents stay in Rust. Even an arbitrarily large valid roster
/// crosses as metadata followed by revision-bound windows, never one huge list.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum RemoteUpdate {
    Welcome {
        you: DeviceKey,
        boot_id: uuid::Uuid,
        server_us: u64,
        party_version: Option<u16>,
    },
    Party {
        event: crate::party::PartyEvent,
    },
    RosterChanged {
        boot_id: uuid::Uuid,
        revision: u64,
        total: u64,
    },
    Command {
        command: Command,
    },
    IntentStatus {
        id: uuid::Uuid,
        status: Status,
    },
    Pong {
        c0: u64,
        s1: u64,
        s2: u64,
    },
    Error {
        code: ErrorCode,
    },
}

#[derive(Debug, uniffi::Object)]
pub struct RemoteClientHandle(Mutex<RosterStore>);
#[uniffi::export]
impl RemoteClientHandle {
    #[uniffi::constructor]
    pub fn new(context: RemoteContext, device: DeviceKey) -> Self {
        Self(Mutex::new(RosterStore::new(context, device)))
    }
    pub fn receive(
        &self,
        context: RemoteContext,
        bytes: Vec<u8>,
    ) -> Result<Option<RemoteUpdate>, RemoteContractError> {
        let mut state = self.0.lock().unwrap_or_else(|p| p.into_inner());
        if !state.matches_context(&context) {
            return Ok(None);
        }
        let frame = match decode_remote_server(bytes) {
            Ok(frame) => frame,
            Err(error) => {
                state.close();
                return Err(error);
            }
        };
        let update = match frame {
            ServerFrame::Welcome {
                you,
                boot_id,
                server_us,
                party_version,
            } => {
                if !state.welcome(&context, you, boot_id) {
                    state.close();
                    return Err(RemoteContractError::InvalidFrame);
                }
                RemoteUpdate::Welcome {
                    you,
                    boot_id,
                    server_us,
                    party_version,
                }
            }
            ServerFrame::Error { code } => {
                state.close();
                RemoteUpdate::Error { code }
            }
            _ if !state.welcomed() => {
                state.close();
                return Err(RemoteContractError::InvalidFrame);
            }
            ServerFrame::Roster(roster) => {
                let update = RemoteUpdate::RosterChanged {
                    boot_id: roster.boot_id,
                    revision: roster.rev,
                    total: roster.devices.len() as u64,
                };
                if !state.apply(&context, roster) {
                    return Ok(None);
                }
                update
            }
            ServerFrame::Party(event) => RemoteUpdate::Party { event },
            ServerFrame::Command(command) => RemoteUpdate::Command { command },
            ServerFrame::IntentStatus { id, status } => {
                RemoteUpdate::IntentStatus { id, status }
            }
            ServerFrame::Pong { c0, s1, s2 } => {
                RemoteUpdate::Pong { c0, s1, s2 }
            }
        };
        Ok(Some(update))
    }
    pub fn invalidate(&self) {
        self.0.lock().unwrap_or_else(|p| p.into_inner()).close();
    }
    pub fn page(
        &self,
        context: RemoteContext,
        boot: uuid::Uuid,
        revision: u64,
        offset: u64,
    ) -> Option<RosterPage> {
        let state = self.0.lock().unwrap_or_else(|p| p.into_inner());
        if !state.matches_context(&context) {
            return None;
        }
        state.page(boot, revision, offset)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct IntentConsumption {
    pub state: DeviceState,
    pub outcome: Option<IntentOutcome>,
}

/// Original key and deadline live together; Accepted and retries never reset
/// either. A host durably keeps the original key/payload before its first send.
#[derive(Debug, uniffi::Object)]
pub struct IntentWaitHandle {
    key: IntentKey,
    intent: Intent,
    state: Mutex<(IntentWait, bool, RemoteContext)>,
}
#[uniffi::export]
impl IntentWaitHandle {
    #[uniffi::constructor]
    pub fn new(
        context: RemoteContext,
        key: IntentKey,
        intent: Intent,
        submitted_us: u64,
    ) -> Self {
        Self {
            key,
            state: Mutex::new((
                IntentWait::new(&intent, submitted_us),
                false,
                context,
            )),
            intent,
        }
    }
    /// Persist this exact payload before the first send. Retries/reconnects
    /// retrieve it again rather than minting an operation or rebuilding intent.
    pub fn frame(&self, context: RemoteContext) -> Option<ClientFrame> {
        let state = self.state.lock().unwrap_or_else(|p| p.into_inner());
        if state.1
            || context != state.2
            || self.key.controller.account_id != context.account
        {
            return None;
        }
        Some(ClientFrame::Intent {
            id: self.key.id,
            intent: self.intent.clone(),
        })
    }
    /// A new socket within the same authority retains the original operation
    /// and deadline. Lower/equal generations cannot reopen a replaced socket.
    pub fn reconnect(&self, context: RemoteContext) -> bool {
        let mut state = self.state.lock().unwrap_or_else(|p| p.into_inner());
        let old = &state.2;
        if state.1
            || context.server != old.server
            || context.account != old.account
            || context.epoch != old.epoch
            || context.connection <= old.connection
        {
            return false;
        }
        state.2 = context;
        true
    }
    /// The local deadline `consume` enforces (moved once by a matching Loading
    /// report), so a host arms one timer instead of polling `consume`. None
    /// once consumed or for another context.
    pub fn deadline_us(&self, context: RemoteContext) -> Option<u64> {
        let state = self.state.lock().unwrap_or_else(|p| p.into_inner());
        if state.1
            || context != state.2
            || self.key.controller.account_id != context.account
        {
            return None;
        }
        Some(state.0.deadline_us())
    }
    pub fn loading(&self, context: RemoteContext, key: IntentKey, now_us: u64) {
        let mut state = self.state.lock().unwrap_or_else(|p| p.into_inner());
        if context != state.2
            || key != self.key
            || key.controller.account_id != context.account
        {
            return;
        }
        if !state.1 {
            state.0.loading(now_us);
        }
    }
    pub fn consume(
        &self,
        context: RemoteContext,
        key: IntentKey,
        mut device: DeviceState,
        now_us: u64,
        status: Option<Status>,
    ) -> IntentConsumption {
        let mut state = self.state.lock().unwrap_or_else(|p| p.into_inner());
        if context != state.2
            || key != self.key
            || key.controller.account_id != context.account
        {
            return IntentConsumption {
                state: device,
                outcome: None,
            };
        }
        let outcome = if state.1 {
            None
        } else {
            state
                .0
                .consume(&mut device, self.key, now_us, status.as_ref())
        };
        if outcome.is_some() {
            state.1 = true;
        }
        IntentConsumption {
            state: device,
            outcome,
        }
    }
}

#[uniffi::export]
pub fn remember_remote_execution(
    mut state: DeviceState,
    command: Command,
    result: CommandResult,
) -> DeviceState {
    crate::controller::remember_execution(&mut state, &command, &result);
    state
}

#[uniffi::export]
pub fn remote_play_session(key: IntentKey) -> SessionId {
    play_session(key)
}

/// The existing per-boot phase command identity (`wire::command_id`), so
/// adapters match channel phases without re-deriving the UUIDv5 chain.
#[uniffi::export]
pub fn remote_command_id(
    boot: uuid::Uuid,
    key: IntentKey,
    label: String,
) -> uuid::Uuid {
    command_id(boot, key, label.as_bytes())
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct RemoteClockEstimate {
    pub server_us: u64,
    pub uncertainty_us: u64,
}

/// One native sample's instants under one estimate, and whether the timeline
/// it implies must be published (`RemoteClockHandle::sample`).
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct RemoteSampleEstimate {
    /// When the sample observed its position.
    pub observed_us: u64,
    /// The present.
    pub now_us: u64,
    /// When the sample was requested.
    pub requested_us: u64,
    pub uncertainty_us: u64,
    /// The sampled timeline, anchored at `observed_us`, has left the published
    /// one (`timeline::timeline_needs_state` judged at `observed_us`).
    pub needs_state: bool,
}

/// The same bounded four-timestamp clock mapping as the desktop. A stale pong
/// cannot reset the boot or connection; create a new handle after reconnect.
#[derive(Debug, uniffi::Object)]
pub struct RemoteClockHandle {
    context: RemoteContext,
    boot: uuid::Uuid,
    clock: Mutex<Option<crate::timeline::ClockSync>>,
}
#[uniffi::export]
impl RemoteClockHandle {
    #[uniffi::constructor]
    pub fn new(context: RemoteContext, boot: uuid::Uuid) -> Self {
        let mut clock = crate::timeline::ClockSync::default();
        clock.reset(boot);
        Self {
            context,
            boot,
            clock: Mutex::new(Some(clock)),
        }
    }
    pub fn invalidate(&self) {
        *self.clock.lock().unwrap_or_else(|p| p.into_inner()) = None;
    }
    pub fn observe(
        &self,
        context: RemoteContext,
        boot: uuid::Uuid,
        c0: u64,
        s1: u64,
        s2: u64,
        c3: u64,
    ) -> bool {
        if context != self.context || boot != self.boot {
            return false;
        }
        self.clock
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .as_mut()
            .is_some_and(|clock| clock.observe(boot, c0, s1, s2, c3))
    }
    pub fn estimate(
        &self,
        context: RemoteContext,
        client_us: u64,
    ) -> Option<RemoteClockEstimate> {
        if context != self.context {
            return None;
        }
        let clock = self.clock.lock().unwrap_or_else(|p| p.into_inner());
        let clock = clock.as_ref()?;
        Some(RemoteClockEstimate {
            server_us: clock.server_us(client_us)?,
            uncertainty_us: clock.uncertainty_us()?,
        })
    }
    /// A native sample's clock and publication work in one crossing that
    /// takes and returns only primitives, for adapters that sample on their
    /// UI thread up to every 10 ms. Maps the sample's observation, the present
    /// and its request as `estimate` maps each, and judges the sampled
    /// timeline (this boot, `observed_us`, `position_us`, `rate_ppm`) against
    /// the published one (this boot, `published_*`) with the session rules'
    /// timeline part at `observed_us`. Both timelines name this boot: a host
    /// whose published timeline names another clock must publish without
    /// asking. Fenced by this handle's own connection, like every handle
    /// method: a replaced connection or boot gets a new handle, and
    /// `invalidate` ends this one. None before the first Pong.
    pub fn sample(
        &self,
        sampled_us: u64,
        now_us: u64,
        requested_us: u64,
        position_us: u64,
        rate_ppm: i32,
        published_anchor_us: u64,
        published_position_us: u64,
        published_rate_ppm: i32,
        shared: bool,
    ) -> Option<RemoteSampleEstimate> {
        let clock = self.clock.lock().unwrap_or_else(|p| p.into_inner());
        let clock = clock.as_ref()?;
        let observed_us = clock.server_us(sampled_us)?;
        let timeline = |anchor_us, position_us, rate_ppm| PlaybackTimeline {
            clock_id: self.boot,
            anchor_us,
            position_us,
            rate_ppm,
        };
        Some(RemoteSampleEstimate {
            observed_us,
            now_us: clock.server_us(now_us)?,
            requested_us: clock.server_us(requested_us)?,
            uncertainty_us: clock.uncertainty_us()?,
            needs_state: crate::timeline::timeline_needs_state(
                timeline(
                    published_anchor_us,
                    published_position_us,
                    published_rate_ppm,
                ),
                timeline(observed_us, position_us, rate_ppm),
                observed_us,
                shared,
            ),
        })
    }
    pub fn future(
        &self,
        context: RemoteContext,
        timeline: PlaybackTimeline,
        client_us: u64,
    ) -> Option<PlaybackTimeline> {
        if context != self.context {
            return None;
        }
        self.clock
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .as_ref()?
            .future(timeline, client_us)
    }
}

#[uniffi::export]
pub fn remote_timeline_position(
    timeline: PlaybackTimeline,
    server_us: u64,
) -> u64 {
    timeline.position_at(server_us)
}

#[uniffi::export]
pub fn remote_state_changed(
    previous: DeviceState,
    current: DeviceState,
    now_us: u64,
) -> bool {
    crate::timeline::state_changed(&previous, &current, now_us)
}

#[uniffi::export]
pub fn shared_remote_needs_state(
    previous: Session,
    current: Session,
    now_us: u64,
    discontinuity: bool,
) -> bool {
    crate::timeline::shared_needs_state(
        &previous,
        &current,
        now_us,
        discontinuity,
    )
}

#[derive(Debug, uniffi::Object)]
pub struct PartyClientHandle(Mutex<crate::party_client::PartyClient>);

#[uniffi::export]
impl PartyClientHandle {
    #[uniffi::constructor]
    pub fn new(run: uuid::Uuid) -> Self {
        Self(Mutex::new(crate::party_client::PartyClient::new(run)))
    }

    pub fn step(
        &self,
        input: crate::party_client::PartyInput,
        now_us: u64,
    ) -> crate::party_client::PartyStep {
        self.0
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .step(input, now_us)
    }
}

#[derive(Debug, uniffi::Object)]
pub struct PartyFollowerHandle(Mutex<crate::follow::PartyFollower>);

#[uniffi::export]
impl PartyFollowerHandle {
    #[uniffi::constructor]
    pub fn new(target: PlaybackTimeline, lead: Lead, fine: bool) -> Self {
        Self(Mutex::new(crate::follow::PartyFollower::new(
            target, lead, fine,
        )))
    }
    pub fn retarget(&self, target: PlaybackTimeline) {
        self.0
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .retarget(target)
    }
    pub fn resync(&self) {
        self.0.lock().unwrap_or_else(|p| p.into_inner()).resync()
    }
    /// `PartySnapshot::near`, whenever it changes.
    pub fn near(&self, near: bool) {
        self.0.lock().unwrap_or_else(|p| p.into_inner()).near(near)
    }
    pub fn buffering(
        &self,
        now_us: u64,
        requested_us: u64,
    ) -> crate::follow::PartySyncStep {
        self.0
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .buffering(now_us, requested_us)
    }
    pub fn advance(
        &self,
        now_us: u64,
        sample: Option<Sample>,
        buffered_us: Option<u64>,
    ) -> crate::follow::PartySyncStep {
        self.0
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .advance_with_buffer(now_us, sample, buffered_us)
    }
}
