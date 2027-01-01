//! Playback destinations belong to the authenticated account roster. A party
//! snapshot can include other people and must never be a device directory.
use crate::{party::*, wire::*};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

mod choices;
pub use choices::*;

/// Negotiated independently of the room format. V2 guests can still use codes.
pub const DEVICES_VERSION: u16 = 3;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct DeviceRouting {
    pub supported: bool,
    pub group: Option<DeviceGroup>,
    /// Highest device admission contract this destination can open.
    #[serde(default = "original_routing")]
    #[cfg_attr(feature = "uniffi", uniffi(default = 3))]
    pub version: u16,
    /// Explicitly advertised by an owner able to promote this exact play.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "uniffi", uniffi(default = None))]
    pub order_add: Option<DeviceSession>,
}

fn original_routing() -> u16 {
    DEVICES_VERSION
}

/// Sent only in an account's own roster. No join code or guest identity.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct DeviceGroup {
    pub room: Uuid,
    pub member: Uuid,
    pub occurrence: Option<Uuid>,
    pub title: Option<Text>,
    pub playing: bool,
    pub health: PartyHealth,
    pub host: bool,
    pub screens: u32,
    pub removable: bool,
    /// Minimum destination contract for this particular programme.
    #[serde(default = "original_routing")]
    #[cfg_attr(feature = "uniffi", uniffi(default = 3))]
    pub required_version: u16,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "uniffi", uniffi(default = None))]
    pub transport: Option<GroupTransport>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct GroupTransport {
    pub revision: u64,
    pub timeline: PlaybackTimeline,
    pub duration_us: Option<u64>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Enum))]
pub enum GroupAction {
    Play,
    Pause,
    Seek { us: u64 },
}

pub fn group_control(
    device: &Device,
    action: GroupAction,
) -> Option<PartyRequest> {
    let group = device.group()?;
    let transport = group.transport?;
    if device.presence != Presence::Online
        || matches!(action, GroupAction::Seek{us} if transport.duration_us.is_some_and(|d|us>d))
    {
        return None;
    }
    Some(PartyRequest::GroupControl {
        screen: device.key,
        room: group.room,
        member: group.member,
        occurrence: group.occurrence?,
        revision: transport.revision,
        action,
    })
}

/// The exact rendering shown when a destination or a replacement was chosen.
/// Timeline and buffering changes do not invalidate a press.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct DeviceSession {
    pub id: SessionId,
    pub owner_rev: OwnerRev,
    pub item: Uuid,
}
impl std::convert::From<&Session> for DeviceSession {
    fn from(s: &Session) -> Self {
        Self {
            id: s.id,
            owner_rev: s.owner_rev,
            item: s.item.id,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Enum))]
pub enum DeviceSource {
    /// A controller-only player can explicitly share its own private output.
    Here,
    Playback {
        expected: DeviceSession,
    },
    Group {
        room: Uuid,
        member: Uuid,
        occurrence: Option<Uuid>,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Enum))]
pub enum DeviceOperation {
    Add,
    Move,
    Remove,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct DeviceRoute {
    pub action: DeviceOperation,
    pub from: DeviceKey,
    pub source: DeviceSource,
    pub to: DeviceKey,
    pub replacing: Option<DeviceSession>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct DeviceStart {
    pub target: PartyTarget,
    pub position_us: u64,
    pub playing: bool,
}

/// The adapter rechecks its live player before responding. Only the initiator
/// can opt in to using a controller-only player.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct DevicePrompt {
    pub ticket: Uuid,
    /// The originating action, disclosed only to its own connection.
    pub local_request: Option<Uuid>,
    pub hosting: bool,
    pub expected: Option<DeviceSession>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct DeviceControls {
    pub active: bool,
    pub add: Option<DeviceRoute>,
    pub remove: Option<DeviceRoute>,
    pub move_group: Option<DeviceRoute>,
    /// Ordinary sessions retain native handoff, including its replacement
    /// confirmation, channel continuation, track preferences and recovery.
    pub transfer: Option<SessionId>,
}

impl Device {
    pub fn group(&self) -> Option<&DeviceGroup> {
        self.routing.as_ref()?.group.as_ref()
    }
    fn supports_groups(&self) -> bool {
        self.routing.as_ref().is_some_and(|r| r.supported)
    }
    fn available(&self) -> bool {
        self.presence == Presence::Online && self.caps.video
    }
}

impl DeviceGroup {
    fn source(&self) -> DeviceSource {
        DeviceSource::Group {
            room: self.room,
            member: self.member,
            occurrence: self.occurrence,
        }
    }
}

/// Both the UI and hub validate the same choices. A device can be active in
/// the selected group even when its native player is between titles.
pub fn device_controls(
    you: DeviceKey,
    source: Option<&Device>,
    device: &Device,
    private_playback: bool,
) -> DeviceControls {
    let mut result = DeviceControls::default();
    let Some(from) = source.filter(|s| {
        s.key.account_id == you.account_id
            && device.key.account_id == you.account_id
    }) else {
        return result;
    };
    let group = from.group();
    let session = from.state.session.as_ref();
    let other = device.state.session.as_ref();
    let same_group =
        group.is_some_and(|g| device.group().is_some_and(|d| d.room == g.room));
    let same_session = group.is_none()
        && session.is_some_and(|s| other.is_some_and(|d| d.id == s.id));
    result.active = same_group
        || same_session
        || (private_playback && from.key == you && device.key == you);
    if same_group
        && let Some(screen) = device.group()
        && screen.removable
        && device.available()
        && device.supports_groups()
        && screen.health != PartyHealth::Reconnecting
    {
        result.remove = Some(DeviceRoute {
            action: DeviceOperation::Remove,
            from: device.key,
            to: device.key,
            source: screen.source(),
            replacing: None,
        });
    }
    let promote = group.is_none()
        && session.is_some_and(|s| {
            from.routing.as_ref().is_some_and(|r| {
                r.version >= LISTED_VERSION && r.order_add == Some(s.into())
            })
        });
    let checkpoint = other.is_some_and(|s| {
        device.routing.as_ref().is_some_and(|r| {
            r.version >= LISTED_VERSION && r.order_add == Some(s.into())
        })
    });
    let replace_order =
        promote || group.is_some_and(|g| g.required_version >= ORDER_VERSION);
    if result.active
        || from.key == device.key
        || device.presence != Presence::Online
        || from.presence != Presence::Online
        || device.group().is_some()
        || (device.key == you
            && private_playback
            && !(checkpoint && replace_order))
        || other.is_some_and(|s| {
            s.role != Role::Leader
                || !s.rendering.steady()
                || (s.control_only
                    && (!replace_order
                        || (!checkpoint
                            && device
                                .routing
                                .as_ref()
                                .is_none_or(|r| r.version != ORDER_VERSION))))
        })
    {
        return result;
    }
    let route_source = if let Some(g) = group {
        if g.health == PartyHealth::Reconnecting
            || g.screens >= MAX_SCREENS as u32
            || device
                .routing
                .as_ref()
                .is_none_or(|r| r.version < g.required_version)
        {
            return result;
        }
        g.source()
    } else if let Some(s) = session.filter(|_| promote) {
        if s.role != Role::Leader
            || !s.rendering.steady()
            || (from.key != you
                && !from.state.accepts_remote_start
                && !s.control_only)
            || device
                .routing
                .as_ref()
                .is_none_or(|r| r.version < ORDER_VERSION)
        {
            return result;
        }
        if !s.control_only
            && device.state.accepts_remote_start
            && device.caps.supports(s.item.kind)
        {
            result.transfer = Some(s.id);
        }
        DeviceSource::Playback { expected: s.into() }
    } else if let Some(s) = session {
        if s.role != Role::Leader
            || s.control_only
            || !s.rendering.steady()
            || !device.caps.supports(s.item.kind)
        {
            return result;
        }
        if device.state.accepts_remote_start {
            result.transfer = Some(s.id);
        }
        // Only a standalone delivery reaches this branch. Turning a solo
        // channel into a video room would discard the schedule and ticket.
        // A routable channel already supplies a DeviceGroup above.
        if s.channel.is_some()
            || s.item.kind != Kind::Video
            || !matches!(s.rendering, Rendering::Playing | Rendering::Paused)
            || (from.key != you && !from.state.accepts_remote_start)
        {
            return result;
        }
        DeviceSource::Playback { expected: s.into() }
    } else if from.key == you && private_playback {
        DeviceSource::Here
    } else {
        return result;
    };
    // A private Music renderer rejects unattended starts. Its exact
    // checkpoint and a foreground decision can authorize Add alone.
    let consented_add =
        checkpoint && replace_order && other.is_some_and(|s| s.control_only);
    let remote_start = device.state.accepts_remote_start || device.key == you;
    if !device.caps.video
        || !from.caps.video
        || !device.supports_groups()
        || !from.supports_groups()
        || (!remote_start && !consented_add)
    {
        return result;
    }
    let route = DeviceRoute {
        action: DeviceOperation::Add,
        from: from.key,
        to: device.key,
        source: route_source,
        replacing: other.map(Into::into),
    };
    result.add = Some(route);
    if result.transfer.is_none() && !promote && remote_start {
        result.move_group = Some(DeviceRoute {
            action: DeviceOperation::Move,
            ..route
        });
    }
    result
}

impl DeviceControls {
    pub fn allows(&self, route: &DeviceRoute) -> bool {
        [self.add, self.remove, self.move_group]
            .into_iter()
            .flatten()
            .any(|r| r == *route)
    }
}
