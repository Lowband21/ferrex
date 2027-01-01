//! The playback selector is shared by the desktop and phone remote controls.
//! Roster order, volume, buffering and per-session owner revisions are all
//! independent of an explicit choice. A device can move between sessions.
use super::*;
use std::collections::BTreeMap;

/// Stable through seek, track changes, and changes of screen within a room.
/// Resolve again against the signed-in account before sending any command.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Enum))]
pub enum PlaybackSourceId {
    Session { session: SessionId },
    Group { room: Uuid },
}

#[derive(Clone, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct PlaybackChoice {
    pub id: PlaybackSourceId,
    /// Preferred screen for actions. A member row can override this for Move.
    pub source: DeviceKey,
    /// Only screens belonging to this account.
    pub devices: Vec<DeviceKey>,
    pub name: String,
}

impl Device {
    pub fn playback_source(&self) -> Option<PlaybackSourceId> {
        if self.presence == Presence::Offline {
            return None;
        }
        if let Some(group) = self.group() {
            return Some(PlaybackSourceId::Group { room: group.room });
        }
        let session = self.state.session.as_ref()?;
        (session.role == Role::Leader).then_some(PlaybackSourceId::Session {
            session: session.id,
        })
    }
}

fn name(d: &Device) -> String {
    let display = d.display_name.as_ref().unwrap_or(&d.state.name).as_str();
    let mut parts = display.split_whitespace();
    let Some(first) = parts.next() else {
        return "Device".into();
    };
    let mut name = first.to_owned();
    for part in parts {
        name.push(' ');
        name.push_str(part);
    }
    name
}

/// Resolve every active session exactly once. A room can have multiple
/// independently movable screens. Duplicate leader reports during handoff
/// refer to one session and use only its newest owner.
pub fn playback_choices(
    you: DeviceKey,
    devices: &[Device],
) -> Vec<PlaybackChoice> {
    let mut owners: BTreeMap<PlaybackSourceId, Vec<&Device>> = BTreeMap::new();
    for device in devices
        .iter()
        .filter(|d| d.key.account_id == you.account_id)
    {
        let Some(id) = device.playback_source() else {
            continue;
        };
        owners.entry(id).or_default().push(device);
    }
    let mut choices = Vec::new();
    for (id, mut screens) in owners {
        let single = matches!(id, PlaybackSourceId::Session { .. });
        screens.sort_by_cached_key(|d| {
            let rev =
                single.then(|| d.state.session.as_ref().map(|s| s.owner_rev));
            (
                std::cmp::Reverse(rev),
                d.presence != Presence::Online,
                d.key != you,
                !d.group().is_some_and(|g| g.host),
                name(d).to_lowercase(),
                d.key,
            )
        });
        if single {
            screens.truncate(1);
        }
        let source = screens[0];
        let mut label = name(source);
        if screens.len() == 2 {
            label.push_str(" + ");
            label.push_str(&name(screens[1]));
        } else if screens.len() > 2 {
            label.push_str(&format!(" + {}", screens.len() - 1));
        }
        choices.push(PlaybackChoice {
            id,
            source: source.key,
            devices: screens.iter().map(|d| d.key).collect(),
            name: label,
        });
    }
    // Prefer this output. Otherwise keep the order stable through pause/play.
    choices.sort_by_cached_key(|choice| {
        (
            !choice.devices.contains(&you),
            choice.name.to_lowercase(),
            choice.source,
        )
    });
    // Device names can include their own suffixes (e.g. "TV (2)").
    // Keep those labels intact and never offer two identical choices.
    let reserved = choices
        .iter()
        .map(|v| v.name.to_lowercase())
        .collect::<std::collections::BTreeSet<_>>();
    let mut duplicates = BTreeMap::new();
    for choice in &mut choices {
        let key = choice.name.to_lowercase();
        let number = duplicates.entry(key.clone()).or_insert(0usize);
        *number += 1;
        if *number > 1 {
            while reserved.contains(&format!("{key} ({number})")) {
                *number += 1;
            }
            choice.name.push_str(&format!(" ({number})"));
        }
    }
    choices
}

#[cfg(feature = "uniffi")]
#[uniffi::export]
pub fn playback_sources(
    you: DeviceKey,
    devices: Vec<Device>,
) -> Vec<PlaybackChoice> {
    playback_choices(you, &devices)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn screen(number: u128, name: &str, session: u128) -> Device {
        let account_id = Uuid::from_u128(1);
        let key = DeviceKey {
            account_id,
            client_device_id: Uuid::from_u128(number),
        };
        Device {
            key,
            presence: Presence::Online,
            caps: Caps {
                video: true,
                audio: true,
            },
            state: DeviceState {
                name: Text::new(name).unwrap(),
                accepts_remote_start: true,
                background: false,
                volume_ppm: 500_000,
                last_intents: Default::default(),
                session: Some(Session {
                    control_only: false,
                    track_intent: None,
                    id: SessionId(Uuid::from_u128(session)),
                    owner_rev: OwnerRev::LOCAL,
                    item: Item {
                        id: Uuid::from_u128(701),
                        kind: Kind::Video,
                    },
                    rendering: Rendering::Paused,
                    role: Role::Leader,
                    timeline: PlaybackTimeline {
                        clock_id: Uuid::from_u128(800),
                        anchor_us: 0,
                        position_us: 1,
                        rate_ppm: 0,
                    },
                    queue: Default::default(),
                    outputs: Default::default(),
                    members: Default::default(),
                    duration_us: None,
                    channel: None,
                }),
            },
            display_name: None,
            platform: Text::new("desktop").unwrap(),
            last_seen_unix_ms: None,
            routing: Some(DeviceRouting {
                supported: true,
                group: None,
                version: crate::party::LISTED_VERSION,
                order_add: None,
            }),
        }
    }
    fn group(d: &mut Device, room: u128, host: bool) {
        d.routing.as_mut().unwrap().group = Some(DeviceGroup {
            room: Uuid::from_u128(room),
            member: d.key.client_device_id,
            occurrence: Some(Uuid::from_u128(960)),
            title: Some(Text::new("Playback").unwrap()),
            playing: true,
            health: PartyHealth::Ready,
            host,
            screens: 2,
            removable: true,
            required_version: DEVICES_VERSION,
            transport: None,
        });
    }

    #[test]
    fn playback_choices_follow_identity_across_a_handoff_and_exclude_other_accounts()
     {
        let here = screen(11, "Office", 31);
        let mut other = screen(12, "Desk", 32);
        let moved = screen(13, "Bedroom", 32);
        other.state.session.as_mut().unwrap().owner_rev = OwnerRev(22);
        other.state.session.as_mut().unwrap().control_only = true;
        let mut outside = screen(14, "Private room", 33);
        outside.key.account_id = Uuid::from_u128(2);
        let mut offline = screen(15, "Idle", 34);
        offline.presence = Presence::Offline;
        let mut follower = screen(16, "Satellite", 35);
        follower.state.session.as_mut().unwrap().role = Role::Follower;
        let mut report = vec![
            outside,
            other.clone(),
            offline,
            here.clone(),
            moved.clone(),
            follower,
        ];
        let current = playback_choices(here.key, &report);
        assert_eq!(current.len(), 2);
        assert_eq!(current[0].source, here.key);
        assert_eq!(current[1].devices, [other.key]);
        report[4].state.session.as_mut().unwrap().owner_rev = OwnerRev(23);
        report.reverse();
        let after = playback_choices(here.key, &report);
        assert_eq!(after[1].id, current[1].id);
        assert_eq!(after[1].source, moved.key);
        assert_eq!(after[1].name, "Bedroom");
    }
    #[test]
    fn playback_choices_distinguish_existing_numbered_tv_names() {
        let here = screen(11, "TV", 21);
        let screens = [
            here.clone(),
            screen(12, "tv", 22),
            screen(13, "TV (2)", 23),
            screen(14, "TV", 24),
        ];
        let options = playback_choices(here.key, &screens);
        let labels =
            options.iter().map(|e| e.name.as_str()).collect::<Vec<_>>();
        assert_eq!(labels, ["TV", "tv (3)", "TV (4)", "TV (2)"]);
    }

    #[test]
    fn playback_choices_group_by_room_and_keep_member_routes_distinct() {
        let mut one = screen(11, "Study", 31);
        let mut two = screen(12, "Kitchen", 32);
        let mut three = screen(13, "Kitchen", 33);
        let mut four = screen(14, "Kitchen", 34);
        let mut idle = screen(15, "Bedroom", 35);
        idle.state.session = None;
        group(&mut one, 31, false);
        group(&mut two, 31, true);
        group(&mut three, 34, true);
        group(&mut four, 35, true);
        // The account can select the other group without becoming a
        // participant. A screen in another room is never a destination.
        let mut report =
            vec![four, three.clone(), two.clone(), one.clone(), idle.clone()];
        let initial = playback_choices(one.key, &report);
        report.reverse();
        assert_eq!(playback_choices(one.key, &report), initial);
        assert_eq!(initial.len(), 3);
        assert_eq!(initial[0].devices, [one.key, two.key]);
        assert_eq!(initial[0].name, "Study + Kitchen");
        assert_ne!(initial[1].name, initial[2].name);
        let selected = initial.iter().find(|x| x.source == three.key).unwrap();
        let add = device_controls(one.key, Some(&three), &idle, false)
            .add
            .unwrap();
        assert_eq!(add.from, selected.source);
        assert_eq!(add.to, idle.key);
        assert!(
            device_controls(one.key, Some(&three), &one, false)
                .add
                .is_none()
        );
        assert!(
            device_controls(one.key, Some(&three), &two, false)
                .remove
                .is_none()
        );
        let remove = device_controls(one.key, Some(&one), &two, false)
            .remove
            .unwrap();
        assert_eq!(remove.from, two.key);
        assert_eq!(remove.to, two.key);
        // A room ending and a new one starting on the same screen is a
        // different choice even if the item and the title are unchanged.
        group(&mut three, 36, true);
        assert_ne!(three.playback_source(), Some(selected.id));
        assert!(
            !device_controls(one.key, Some(&three), &idle, false).allows(&add)
        );
    }
}
