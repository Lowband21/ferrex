use serde::{
    Deserialize, Deserializer, Serialize,
    de::{self, SeqAccess, Visitor},
};
use std::{fmt, ops::Deref};
use uuid::Uuid;

pub const PROTOCOL: u16 = 1;
pub const MAX_HISTORY: usize = 64;
/// Independent transport byte safety budget; this is not a device-count policy.
/// A roster beyond this budget needs protocol paging, never device truncation.
/// Keep the equivalent Kotlin RemoteWire constant in sync.
pub const MAX_MESSAGE_BYTES: usize = 64 * 1024 * 1024;

/// The decoder rejects the first excess element instead of collecting an unbounded array.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(transparent)]
pub struct Limited<T, const N: usize>(Vec<T>);
impl<T, const N: usize> Limited<T, N> {
    pub fn new(items: Vec<T>) -> Result<Self, &'static str> {
        if items.len() > N {
            Err("collection limit")
        } else {
            Ok(Self(items))
        }
    }
}
impl<T, const N: usize> Default for Limited<T, N> {
    fn default() -> Self {
        Self(Vec::new())
    }
}
impl<T, const N: usize> Deref for Limited<T, N> {
    type Target = [T];
    fn deref(&self) -> &[T] {
        &self.0
    }
}
impl<'de, T: Deserialize<'de>, const N: usize> Deserialize<'de>
    for Limited<T, N>
{
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct Bounded<T, const N: usize>(std::marker::PhantomData<T>);
        impl<'de, T: Deserialize<'de>, const N: usize> Visitor<'de> for Bounded<T, N> {
            type Value = Limited<T, N>;
            fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
                write!(f, "at most {N} elements")
            }
            fn visit_seq<A: SeqAccess<'de>>(
                self,
                mut seq: A,
            ) -> Result<Self::Value, A::Error> {
                let mut out = Vec::new();
                while let Some(value) = seq.next_element()? {
                    if out.len() == N {
                        return Err(de::Error::custom("collection limit"));
                    }
                    out.push(value);
                }
                Ok(Limited(out))
            }
        }
        d.deserialize_seq(Bounded::<T, N>(std::marker::PhantomData))
    }
}
/// All user-visible text is bounded to 1024 UTF-8 bytes.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(transparent)]
pub struct Text(String);
impl Text {
    pub fn as_str(&self) -> &str {
        &self.0
    }
    pub fn new(value: impl Into<String>) -> Result<Self, &'static str> {
        let value = value.into();
        if value.len() > 1024 {
            Err("text limit")
        } else {
            Ok(Self(value))
        }
    }
}
impl<'de> Deserialize<'de> for Text {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let s = String::deserialize(d)?;
        Self::new(s).map_err(de::Error::custom)
    }
}
#[derive(
    Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize,
)]
pub struct DeviceKey {
    pub account_id: Uuid,
    pub client_device_id: Uuid,
}
#[derive(
    Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize,
)]
#[serde(transparent)]
pub struct SessionId(pub Uuid);
#[derive(
    Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize,
)]
#[serde(transparent)]
pub struct OwnerRev(pub(crate) u64);
impl OwnerRev {
    pub const LOCAL: Self = Self(1);
    pub fn get(self) -> u64 {
        self.0
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Kind {
    Video,
    Audio,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Item {
    pub id: Uuid,
    pub kind: Kind,
}
#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize,
)]
pub struct Caps {
    pub video: bool,
    pub audio: bool,
}
impl Caps {
    pub fn supports(self, kind: Kind) -> bool {
        match kind {
            Kind::Video => self.video,
            Kind::Audio => self.audio,
        }
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum LinkRole {
    Controller,
    Output,
}
#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize,
)]
pub enum Role {
    #[default]
    Leader,
    Follower,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Output {
    pub device: DeviceKey,
    pub role: Role,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Member {
    pub user: Uuid,
    pub role: Role,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Rendering {
    Loading,
    Playing,
    Paused,
    Buffering,
}
impl Rendering {
    pub fn steady(self) -> bool {
        self != Self::Loading
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlaybackTimeline {
    pub clock_id: Uuid,
    pub anchor_us: u64,
    pub position_us: u64,
    pub rate_ppm: i32,
}
/// Portable human intent; native track identities and output formats stay local.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TrackIntent {
    pub subtitle_mode: SubtitleMode,
    #[serde(default, deserialize_with = "track_language")]
    pub audio_language: Option<String>,
    #[serde(default, deserialize_with = "track_language")]
    pub subtitle_language: Option<String>,
}
fn track_language<'de, D: Deserializer<'de>>(
    d: D,
) -> Result<Option<String>, D::Error> {
    let value = Option::<String>::deserialize(d)?;
    if value.as_ref().is_some_and(|v| {
        v.is_empty()
            || v.len() > 64
            || !v
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
    }) {
        return Err(de::Error::custom("invalid track language"));
    }
    Ok(value)
}
#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize,
)]
#[serde(rename_all = "lowercase")]
pub enum SubtitleMode {
    #[default]
    Auto,
    On,
    Off,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Session {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub track_intent: Option<TrackIntent>,
    pub id: SessionId,
    pub owner_rev: OwnerRev,
    pub item: Item,
    pub rendering: Rendering,
    /// This reporting device's own role; membership is not ownership authority.
    #[serde(default)]
    pub role: Role,
    pub timeline: PlaybackTimeline,
    #[serde(default)]
    pub queue: Limited<Item, 64>,
    #[serde(default)]
    pub outputs: Limited<Output, 2>,
    #[serde(default)]
    pub members: Limited<Member, 1>,
    /// Native media duration when known (remote scrubbers); additive.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub duration_us: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub channel: Option<ChannelSession>,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum ChannelKind {
    Finite,
    Personal,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChannelSession {
    pub channel_id: Uuid,
    pub kind: ChannelKind,
    pub title: Text,
}
#[derive(
    Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize,
)]
pub struct IntentKey {
    pub controller: DeviceKey,
    pub id: Uuid,
}
/// Existing Play-Now session identity. It is independent of hub boot, item and
/// mutable renderer reports, and uses the original authenticated intent key.
/// Keep the Kotlin implementation aligned through play-session-v1.json.
pub fn play_session(key: IntentKey) -> SessionId {
    let namespace =
        Uuid::new_v5(&key.controller.client_device_id, key.id.as_bytes());
    SessionId(Uuid::new_v5(
        &key.controller.account_id,
        namespace.as_bytes(),
    ))
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Remembered {
    pub intent: IntentKey,
    pub outcome: IntentOutcome,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeviceState {
    pub name: Text,
    pub accepts_remote_start: bool,
    pub background: bool,
    pub volume_ppm: u32,
    pub session: Option<Session>,
    #[serde(default)]
    pub last_intents: Limited<Remembered, MAX_HISTORY>,
}
impl DeviceState {
    /// Bounded receipt storage shared by execution and controller-consumption handling.
    /// A controller overwrites a provisional execution receipt only while consuming its
    /// outstanding outbox entry; duplicate terminal callbacks must use its stored receipt.
    pub fn remember(&mut self, receipt: Remembered) {
        self.last_intents
            .0
            .retain(|old| old.intent != receipt.intent);
        if self.last_intents.0.len() == MAX_HISTORY {
            self.last_intents.0.remove(0);
        }
        self.last_intents.0.push(receipt);
    }
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Hello {
    pub protocol: u16,
    pub run: Uuid,
    pub roles: Limited<LinkRole, 2>,
    pub platform: Text,
    pub caps: Caps,
    pub state: DeviceState,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum From {
    Start,
    At { us: u64 },
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Start {
    Playing,
    Paused,
    Prepare,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Mode {
    Now,
    Next,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Action {
    Play,
    Pause,
    Seek { item: Uuid, us: u64 },
    Next { from_item: Uuid },
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Intent {
    Play {
        to: DeviceKey,
        item: Item,
        from: From,
        mode: Mode,
        replace: bool,
    },
    Control {
        session: SessionId,
        action: Action,
    },
    Volume {
        to: DeviceKey,
        ppm: u32,
    },
    Move {
        session: SessionId,
        to: DeviceKey,
        replace: bool,
    },
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum FailedReason {
    DeviceOffline,
    NotAccepting,
    NotCapable,
    SessionGone,
    ItemMismatch,
    LoadFailed { detail: Text },
    Timeout,
    Superseded,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum IntentOutcome {
    Done,
    Failed { reason: FailedReason },
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Status {
    Accepted,
    Confirm { replacing: SessionId },
    Done,
    Failed { reason: FailedReason },
}
impl std::convert::From<IntentOutcome> for Status {
    fn from(outcome: IntentOutcome) -> Self {
        match outcome {
            IntentOutcome::Done => Self::Done,
            IntentOutcome::Failed { reason } => Self::Failed { reason },
        }
    }
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum CommandBody {
    Load {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        track_intent: Option<TrackIntent>,
        session: SessionId,
        owner_rev: OwnerRev,
        item: Item,
        from: From,
        start: Start,
        queue: Limited<Item, 64>,
        #[serde(default)]
        role: Role,
        #[serde(default)]
        leader: Option<DeviceKey>,
        #[serde(default)]
        timeline: Option<PlaybackTimeline>,
    },
    Control {
        session: SessionId,
        action: Action,
    },
    Volume {
        ppm: u32,
    },
    QueueNext {
        session: SessionId,
        item: Item,
    },
    Release {
        session: SessionId,
        below_rev: OwnerRev,
    },
    /// Ownership/role only, preserving current native position/rate/play-pause state.
    Adopt {
        session: SessionId,
        owner_rev: OwnerRev,
        item: Item,
    },
    /// Ok means fresh native alignment observations for this command, with factual
    /// State emitted first on the same ordered link. Ready/seek acknowledgement is insufficient.
    Follow {
        session: SessionId,
        item: Item,
        timeline: PlaybackTimeline,
    },
    /// FIFO ordinary Stop/start cancellation, applicable only to this natural-key Follower.
    /// Never retain or replay this cleanup after replacement Prepare.
    Discard {
        session: SessionId,
        item: Item,
    },
    ExitChannel {
        session: SessionId,
        channel: ChannelSession,
    },
    LoadChannel {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        track_intent: Option<TrackIntent>,
        session: SessionId,
        owner_rev: OwnerRev,
        channel: ChannelSession,
        start: Start,
    },
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Command {
    pub id: Uuid,
    pub intent: Option<IntentKey>,
    pub body: CommandBody,
}
/// Existing per-boot phase identity, shared with native settlement/continuation
/// guards. This derives command UUIDs; it introduces no wire field or ordering fact.
pub fn command_id(boot: Uuid, key: IntentKey, label: &[u8]) -> Uuid {
    let namespace =
        Uuid::new_v5(&key.controller.client_device_id, key.id.as_bytes());
    let namespace =
        Uuid::new_v5(&key.controller.account_id, namespace.as_bytes());
    let namespace = Uuid::new_v5(&boot, namespace.as_bytes());
    Uuid::new_v5(&namespace, label)
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum CommandResult {
    Ok,
    Err { detail: Text },
}
// Unknown variants are decode errors. The shell feeds Event::Invalid to obtain Error + Close.
// Unknown object fields are accepted by serde. No extra client request family is reserved.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum ClientFrame {
    Hello(Hello),
    State(DeviceState),
    Intent {
        id: Uuid,
        intent: Intent,
    },
    Result {
        command: Uuid,
        result: CommandResult,
    },
    Ping {
        c0: u64,
        /// Measured clock-exchange round trip, never an availability or ordering fact.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        rtt_us: Option<u64>,
    },
    Bye,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Presence {
    Online,
    Reconnecting,
    Offline,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Device {
    pub key: DeviceKey,
    pub presence: Presence,
    pub caps: Caps,
    pub state: DeviceState,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub display_name: Option<Text>,
    #[serde(default = "default_platform")]
    pub platform: Text,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_seen_unix_ms: Option<u64>,
}
fn default_platform() -> Text {
    Text::new("desktop").unwrap()
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Roster {
    pub boot_id: Uuid,
    pub rev: u64,
    pub devices: Vec<Device>,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum ErrorCode {
    ProtocolMismatch,
    InvalidData,
    Overflow,
    Replaced,
    Revoked,
    ServerRestarting,
    PingTimeout,
    ClientBye,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum ServerFrame {
    Welcome {
        you: DeviceKey,
        boot_id: Uuid,
        server_us: u64,
    },
    Roster(Roster),
    Command(Command),
    IntentStatus {
        id: Uuid,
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
