//! Account reads and explicit self-service actions. The login owner supplies
//! the device-session id and the verified login scope. No clocks or tokens
//! are kept here. A new login or changed grant invalidates every handle.
use crate::{
    ResponseError as Refusal, WINDOW_MAX,
    feature::{
        FeatureGrant, FeatureMethod, FeatureRequest,
        FeatureRequestError as Error, id, present,
    },
    response,
};
use ferrex_api_types::{
    api::{
        routes::v1::{auth::device, roles, users},
        types::playback_defaults::SubtitleMode,
    },
    domain::users::auth::device::{
        AuthDeviceStatus, AuthenticatedDevice, Platform,
    },
};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashSet};
use uuid::Uuid;

pub mod administration;

const MAX_BYTES: usize = 8 * 1024 * 1024;
const SESSIONS: &str = "/api/v1/users/sessions";
/// The name of the role that makes an administrator.
const ADMIN: &str = "admin";

/// A verified account. The server remains authoritative for every action.
#[derive(Debug, Clone)]
pub struct AccountClient {
    grant: FeatureGrant,
    account: Uuid,
    device: Uuid,
    full: bool,
}

/// Information the user may see about their own profile.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProfileInfo {
    /// Login name.
    pub username: String,
    /// Editable display name.
    pub display_name: String,
}

/// What this login may do, by the same rule as the server.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AccountRights {
    /// Role names for the UI.
    pub roles: Vec<String>,
    /// Effective grants, sorted and excluding explicit false overrides.
    pub granted: Vec<String>,
    /// Administrators may do everything, whatever single grants say. Only
    /// the role makes one: no set of grants does.
    pub administrator: bool,
}

impl AccountRights {
    /// Whether this login may do what the server asks this permission for.
    pub fn allows(&self, permission: &str) -> bool {
        self.administrator || self.granted.iter().any(|k| k == permission)
    }
}

/// The user's requested subtitle behavior. The final track remains a
/// server playback decision.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SubtitlePreference {
    /// Server resolves the best match.
    Auto,
    /// Prefer subtitles.
    On,
    /// Prefer no subtitles.
    Off,
}

/// Device management uses the server's device session identity. It must
/// never select a row by display name, position, suffix or fingerprint.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeviceRecord {
    /// Server device session UUID.
    pub id: String,
    /// User-editable name.
    pub name: String,
    /// Reported platform.
    pub platform: String,
    /// Revoked by the owner.
    pub revoked: bool,
    /// PIN is configured on this device.
    pub pin_configured: bool,
    /// Last activity in Unix milliseconds.
    pub activity_ms: i64,
    /// Last seen in Unix milliseconds.
    pub seen_ms: i64,
    /// Membership in the trusted device read.
    pub remembered: bool,
    /// Matched against the login owner's device session.
    pub current: bool,
}

/// A sign-in session, independent of its device registration.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SignInRecord {
    /// Session UUID.
    pub id: String,
    /// Optional device label.
    pub device_name: Option<String>,
    /// Unix milliseconds, normalized from the two server generations.
    pub active_ms: i64,
    /// Server-observed address, when present.
    pub ip_address: Option<String>,
}

/// Changes to a specific account device registration.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeviceAction {
    /// Change the display label.
    Rename,
    /// End access from the device.
    Revoke,
    /// Remove remembered sign-in.
    ForgetTrust,
    /// End access and release this registration's name.
    Remove,
}

// These endpoint-specific response types live in ferrex-server or
// ferrex-core. Keep only the fields required by the clients. Full device
// responses and subtitle values use the API types directly.
#[derive(Deserialize)]
struct Profile {
    id: Uuid,
    username: String,
    display_name: String,
    is_active: bool,
}

#[derive(Deserialize)]
struct Role {
    id: Uuid,
    name: String,
}

#[derive(Deserialize)]
struct Permissions {
    user_id: Uuid,
    roles: Vec<Role>,
    permissions: BTreeMap<String, bool>,
}

#[derive(Deserialize)]
struct Preferences {
    subtitle_mode: Option<SubtitleMode>,
}

#[derive(Deserialize)]
struct Trusted {
    device_id: Uuid,
}

#[derive(Deserialize)]
struct Session {
    id: Uuid,
    user_id: Uuid,
    device_name: Option<String>,
    ip_address: Option<String>,
    last_active: i64,
}

fn request(method: FeatureMethod, path: &str) -> FeatureRequest {
    FeatureRequest::new(method, path, MAX_BYTES)
}

// Some user handlers intentionally return a bare user or array. Never
// accept a success envelope at a bare endpoint or the reverse.
fn raw<T: serde::de::DeserializeOwned>(
    status: u16,
    retry: Option<&str>,
    body: &[u8],
) -> Result<T, Refusal> {
    if !(200..300).contains(&status) {
        return Err(response::classify(status, retry, body));
    }
    if body.len() > MAX_BYTES {
        return Err(Refusal::TooLarge);
    }
    serde_json::from_slice(body).map_err(|_| Refusal::Malformed)
}

fn label(value: &str, limit: usize) -> bool {
    present(value, limit) && !value.chars().any(char::is_control)
}

/// The server reserves room for a collision suffix in available_name.
/// Count Unicode scalars as the repository does, even for a multibyte name.
fn allocated_device_name(proposed: &str, actual: &str) -> bool {
    let base: String = proposed.trim().chars().take(120).collect();
    if actual == base {
        return true;
    }
    actual
        .strip_prefix(&base)
        .and_then(|tail| tail.strip_prefix(" ("))
        .and_then(|tail| tail.strip_suffix(')'))
        .is_some_and(|digits| {
            digits
                .parse::<u32>()
                .is_ok_and(|suffix| suffix >= 2 && digits == suffix.to_string())
        })
}

impl Permissions {
    fn validate(&self, account: &str) -> Result<(), Refusal> {
        if self.user_id.to_string() != account {
            return Err(Refusal::Forbidden);
        }
        if self.roles.len() > WINDOW_MAX
            || self.permissions.len() > WINDOW_MAX
            || self.permissions.keys().any(|k| !label(k, 256))
        {
            return Err(Refusal::Malformed);
        }
        let mut ids = HashSet::new();
        let mut names = HashSet::new();
        for role in &self.roles {
            if role.id.is_nil()
                || !ids.insert(role.id)
                || !label(&role.name, 256)
                || !names.insert(&role.name)
            {
                return Err(Refusal::Malformed);
            }
        }
        Ok(())
    }
}

impl AccountClient {
    /// Use the server's device-session id. A playback-only login has only
    /// overview, preferences and its own effective permission read.
    pub fn new(
        grant: &FeatureGrant,
        device_session: &str,
        full: bool,
    ) -> Result<Self, Error> {
        grant.validate()?;
        Ok(Self {
            grant: grant.clone(),
            account: id(&grant.account_id)?,
            device: id(device_session)?,
            full,
        })
    }

    fn full(&self) -> Result<(), Error> {
        if self.full {
            Ok(())
        } else {
            Err(Error::Unsupported)
        }
    }

    /// Current user. No path can be supplied by a list item.
    pub fn profile(&self) -> FeatureRequest {
        request(FeatureMethod::Get, users::CURRENT)
    }

    fn project(&self, v: Profile) -> Result<ProfileInfo, Refusal> {
        if v.id != self.account || !v.is_active {
            return Err(Refusal::Forbidden);
        }
        if !label(&v.username, 512) || v.display_name.len() > 2048 {
            return Err(Refusal::Malformed);
        }
        Ok(ProfileInfo {
            username: v.username,
            display_name: v.display_name,
        })
    }

    /// Verify the current account even on a 200.
    pub fn decode_profile(
        &self,
        status: u16,
        retry_after: Option<&str>,
        body: &[u8],
    ) -> Result<ProfileInfo, Refusal> {
        self.project(response::decode(status, retry_after, body, MAX_BYTES)?)
    }

    /// Read the effective permission map for this login only.
    pub fn permissions(&self) -> FeatureRequest {
        request(FeatureMethod::Get, roles::MY_PERMISSIONS)
    }

    /// A playback login never inherits management rights from the account.
    pub fn decode_permissions(
        &self,
        status: u16,
        retry_after: Option<&str>,
        body: &[u8],
    ) -> Result<AccountRights, Refusal> {
        let reply: Permissions =
            response::decode(status, retry_after, body, MAX_BYTES)?;
        reply.validate(&self.account.to_string())?;
        let roles = reply.roles.into_iter().map(|r| r.name).collect::<Vec<_>>();
        if !self.full {
            return Ok(AccountRights {
                roles: vec![],
                granted: vec![],
                administrator: false,
            });
        }
        let administrator = roles.iter().any(|s| s == ADMIN);
        let granted = reply
            .permissions
            .into_iter()
            .filter_map(|(k, active)| active.then_some(k))
            .collect();
        Ok(AccountRights {
            roles,
            granted,
            administrator,
        })
    }

    /// Read just the preference projection.
    pub fn preferences(&self) -> FeatureRequest {
        request(FeatureMethod::Get, users::CURRENT_PREFERENCES)
    }

    /// This one preference is also writable in a playback session.
    pub fn set_subtitles(
        &self,
        mode: SubtitlePreference,
    ) -> Result<FeatureRequest, Error> {
        #[derive(Serialize)]
        struct Change {
            subtitle_mode: SubtitleMode,
        }
        request(FeatureMethod::Put, users::CURRENT_PREFERENCES).with_body(
            &Change {
                subtitle_mode: match mode {
                    SubtitlePreference::Auto => SubtitleMode::Auto,
                    SubtitlePreference::On => SubtitleMode::On,
                    SubtitlePreference::Off => SubtitleMode::Off,
                },
            },
        )
    }

    /// Validate both GET and PUT. A missing preference on an older server
    /// is distinct from a successful update.
    pub fn decode_subtitles(
        &self,
        expected: Option<SubtitlePreference>,
        status: u16,
        retry_after: Option<&str>,
        body: &[u8],
    ) -> Result<Option<SubtitlePreference>, Refusal> {
        let value: Preferences =
            response::decode(status, retry_after, body, MAX_BYTES)?;
        let result = value.subtitle_mode.map(|mode| match mode {
            SubtitleMode::Auto => SubtitlePreference::Auto,
            SubtitleMode::On => SubtitlePreference::On,
            SubtitleMode::Off => SubtitlePreference::Off,
        });
        if expected.is_some() && expected != result {
            return Err(Refusal::Malformed);
        }
        Ok(result)
    }

    /// Construct only for immediate dispatch. Never persist, log or replay
    /// a password change. Both password values must be supplied together.
    pub fn edit_profile(
        &self,
        display_name: &str,
        current: Option<&str>,
        new: Option<&str>,
    ) -> Result<FeatureRequest, Error> {
        self.full()?;
        if !label(display_name, 100)
            || current.is_some() != new.is_some()
            || current.is_some_and(str::is_empty)
            || new.is_some_and(str::is_empty)
        {
            return Err(Error::Invalid);
        }
        #[derive(Serialize)]
        struct Edit<'a> {
            display_name: &'a str,
            #[serde(skip_serializing_if = "Option::is_none")]
            current_password: Option<&'a str>,
            #[serde(skip_serializing_if = "Option::is_none")]
            new_password: Option<&'a str>,
        }
        request(FeatureMethod::Put, users::CURRENT).with_body(&Edit {
            display_name,
            current_password: current,
            new_password: new,
        })
    }

    /// PUT returns the bare updated user. A password change additionally
    /// requires the host to request a fresh sign-in.
    pub fn edited_profile(
        &self,
        display_name: &str,
        status: u16,
        retry_after: Option<&str>,
        body: &[u8],
    ) -> Result<ProfileInfo, Refusal> {
        if !self.full {
            return Err(Refusal::Forbidden);
        }
        let info = self.project(raw(status, retry_after, body)?)?;
        if info.display_name != display_name {
            return Err(Refusal::Malformed);
        }
        Ok(info)
    }

    /// All device sessions of this user.
    pub fn devices(&self) -> Result<FeatureRequest, Error> {
        self.full()?;
        Ok(request(FeatureMethod::Get, device::LIST))
    }

    /// Remembered devices are a separate server read.
    pub fn trusted(&self) -> Result<FeatureRequest, Error> {
        self.full()?;
        Ok(request(FeatureMethod::Get, device::LIST_TRUSTED))
    }

    /// Ignore the optional current-device hint. The verified login, not
    /// the trust list, identifies this device.
    pub fn decode_trusted(
        &self,
        status: u16,
        retry_after: Option<&str>,
        body: &[u8],
    ) -> Result<Vec<String>, Refusal> {
        if !self.full {
            return Err(Refusal::Forbidden);
        }
        let rows: Vec<Trusted> =
            response::decode(status, retry_after, body, MAX_BYTES)?;
        let mut ids = HashSet::new();
        if rows.len() > WINDOW_MAX {
            return Err(Refusal::Malformed);
        }
        rows.into_iter()
            .map(|r| {
                if !r.device_id.is_nil() && ids.insert(r.device_id) {
                    Ok(r.device_id.to_string())
                } else {
                    Err(Refusal::Malformed)
                }
            })
            .collect()
    }

    /// Merge trust membership only by server device-session UUID. Do not
    /// expose hardware IDs, fingerprints, metadata or device policy counters.
    pub fn decode_devices(
        &self,
        trusted: &[String],
        status: u16,
        retry_after: Option<&str>,
        body: &[u8],
    ) -> Result<Vec<DeviceRecord>, Refusal> {
        if !self.full {
            return Err(Refusal::Forbidden);
        }
        // Only the account list treats a new platform as a display hint.
        // Keep the closed enum for signed device requests and all trust fields.
        let mut data =
            response::decode_json(status, retry_after, body, MAX_BYTES)?
                .ok_or(Refusal::Malformed)?;
        for row in data.as_array_mut().ok_or(Refusal::Malformed)? {
            if let Some(name) = row.get("platform").and_then(|v| v.as_str())
                && name != "unknown"
                && name.parse::<Platform>().is_err()
            {
                row["platform"] = "unknown".into();
            }
        }
        let rows: Vec<AuthenticatedDevice> =
            serde_json::from_value(data).map_err(|_| Refusal::Malformed)?;
        let mut ids = HashSet::new();
        if rows.len() > WINDOW_MAX || trusted.len() > WINDOW_MAX {
            return Err(Refusal::Malformed);
        }
        let trusted = trusted
            .iter()
            .map(|s| id(s).map_err(|_| Refusal::Malformed))
            .collect::<Result<HashSet<_>, _>>()?;
        let devices = rows
            .into_iter()
            .map(|r| {
                if r.user_id != self.account {
                    return Err(Refusal::Forbidden);
                }
                if r.id.is_nil() || !ids.insert(r.id) || !label(&r.name, 2048) {
                    return Err(Refusal::Malformed);
                }
                let platform = r.platform.as_ref();
                let revoked = r.status == AuthDeviceStatus::Revoked;
                Ok(DeviceRecord {
                    id: r.id.to_string(),
                    name: r.name,
                    platform: platform.into(),
                    revoked,
                    pin_configured: r.pin_configured,
                    activity_ms: r.last_activity.timestamp_millis(),
                    seen_ms: r.last_seen_at.timestamp_millis(),
                    remembered: !revoked && trusted.contains(&r.id),
                    current: r.id == self.device,
                })
            })
            .collect::<Result<Vec<_>, _>>()?;
        // The two reads can straddle a device change. Never confirm removal
        // from a list that still names the missing registration as trusted.
        if !trusted.is_subset(&ids) {
            return Err(Refusal::Malformed);
        }
        Ok(devices)
    }

    /// A device identifier is never interpolated into the path.
    pub fn change_device(
        &self,
        action: DeviceAction,
        target: &str,
        name: Option<&str>,
    ) -> Result<FeatureRequest, Error> {
        self.full()?;
        let device_id = id(target)?;
        #[derive(Serialize)]
        struct Change<'a> {
            device_id: Uuid,
            #[serde(skip_serializing_if = "Option::is_none")]
            device_name: Option<&'a str>,
        }
        let device_name = name.map(str::trim);
        let (method, path) = match (action, device_name) {
            (DeviceAction::Rename, Some(s))
                if !s.is_empty()
                    && s.chars().count() <= 128
                    && !s.chars().any(char::is_control) =>
            {
                (FeatureMethod::Patch, device::LIST)
            }
            (DeviceAction::Revoke, None) => {
                (FeatureMethod::Post, device::REVOKE)
            }
            (DeviceAction::ForgetTrust, None) => {
                (FeatureMethod::Post, device::REVOKE_TRUST)
            }
            (DeviceAction::Remove, None) => {
                (FeatureMethod::Post, device::REMOVE)
            }
            _ => return Err(Error::Invalid),
        };
        request(method, path).with_body(&Change {
            device_id,
            device_name,
        })
    }

    /// Return the allocated label for a rename and None for other changes.
    /// Confirm effects with a fresh read of this same registration.
    pub fn changed_device(
        &self,
        action: DeviceAction,
        target: &str,
        name: Option<&str>,
        status: u16,
        retry_after: Option<&str>,
        body: &[u8],
    ) -> Result<Option<String>, Refusal> {
        if !self.full {
            return Err(Refusal::Forbidden);
        }
        self.change_device(action, target, name)
            .map_err(|_| Refusal::Malformed)?;
        if action == DeviceAction::Rename {
            #[derive(Deserialize)]
            struct Renamed {
                device_id: Uuid,
                device_name: String,
            }
            let updated: Renamed =
                response::decode(status, retry_after, body, MAX_BYTES)?;
            if updated.device_id.to_string() != target
                || !allocated_device_name(
                    name.ok_or(Refusal::Malformed)?,
                    &updated.device_name,
                )
            {
                return Err(Refusal::Malformed);
            }
            Ok(Some(updated.device_name))
        } else {
            unit(status, retry_after, body)?;
            Ok(None)
        }
    }

    /// List this account's sign-ins. Do not treat a device-session ID
    /// as an authentication session.
    pub fn sign_ins(&self) -> Result<FeatureRequest, Error> {
        self.full()?;
        Ok(request(FeatureMethod::Get, SESSIONS))
    }

    /// This endpoint returns a bare array.
    pub fn decode_sign_ins(
        &self,
        status: u16,
        retry_after: Option<&str>,
        body: &[u8],
    ) -> Result<Vec<SignInRecord>, Refusal> {
        if !self.full {
            return Err(Refusal::Forbidden);
        }
        sessions(self.account, status, retry_after, body)
    }

    /// Remove this one sign-in only, never the device registration.
    pub fn end_sign_in(&self, session: &str) -> Result<FeatureRequest, Error> {
        self.full()?;
        id(session)?;
        Ok(request(
            FeatureMethod::Delete,
            &format!("{SESSIONS}/{session}"),
        ))
    }

    /// The server responds to a successful session removal with 204 only.
    pub fn ended_sign_in(
        &self,
        status: u16,
        retry_after: Option<&str>,
        body: &[u8],
    ) -> Result<(), Refusal> {
        if !self.full {
            return Err(Refusal::Forbidden);
        }
        no_content(status, retry_after, body)
    }
}

fn sessions(
    account: Uuid,
    status: u16,
    retry: Option<&str>,
    body: &[u8],
) -> Result<Vec<SignInRecord>, Refusal> {
    project_sessions(account, raw(status, retry, body)?)
}

fn project_sessions(
    account: Uuid,
    rows: Vec<Session>,
) -> Result<Vec<SignInRecord>, Refusal> {
    if rows.len() > WINDOW_MAX {
        return Err(Refusal::Malformed);
    }
    let mut ids = HashSet::new();
    rows.into_iter()
        .map(|row| {
            if row.user_id != account {
                return Err(Refusal::Forbidden);
            }
            if row.id.is_nil() || !ids.insert(row.id) || row.last_active < 0 {
                return Err(Refusal::Malformed);
            }
            let active_ms = if row.last_active < 100_000_000_000 {
                row.last_active * 1000
            } else {
                row.last_active
            };
            Ok(SignInRecord {
                id: row.id.to_string(),
                device_name: row.device_name,
                active_ms,
                ip_address: row.ip_address,
            })
        })
        .collect()
}

fn unit(status: u16, retry: Option<&str>, body: &[u8]) -> Result<(), Refusal> {
    let envelope: serde_json::Value = raw(status, retry, body)?;
    if envelope["status"] != "success"
        || !envelope["error"].is_null()
        || envelope.get("data") != Some(&serde_json::Value::Null)
    {
        return Err(Refusal::Malformed);
    }
    Ok(())
}

fn no_content(
    status: u16,
    retry: Option<&str>,
    body: &[u8],
) -> Result<(), Refusal> {
    if !(200..300).contains(&status) {
        return Err(response::classify(status, retry, body));
    }
    if status == 204 && body.is_empty() {
        Ok(())
    } else {
        Err(Refusal::Malformed)
    }
}
