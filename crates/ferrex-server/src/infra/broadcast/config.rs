#[path = "admin.rs"]
pub(crate) mod admin;

use super::{
    Problem, Result,
    network::{Document, Endpoint, Network, source_id, valid_key},
};
use serde::Deserialize;
use std::{
    collections::{HashMap, HashSet},
    fmt,
    path::{Path, PathBuf},
};
use uuid::Uuid;

#[derive(Debug, Clone, Copy, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum CaptureMode {
    /// Keep codecs, alternate audio and compatible subtitles intact.
    #[default]
    Copy,
    /// Convert to AVC and AAC for devices that cannot decode the broadcast.
    Compatible,
}

// Keep the private subtree out of discovery even during an offline restore.
pub(super) const FOLDER: &str = ".ferrex-dvr-v1";

/// The root is operator-selected. All paths beneath the managed subdirectory
/// are generated from IDs. An existing library is never a deletion root.
#[derive(Debug, Clone, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct StoragePolicy {
    pub directory: PathBuf,
    pub quota_gib: u32,
    pub reserve_mib: u32,
    pub buffer_minutes: u16,
    pub buffer_mib: u32,
    pub trash_hours: u32,
    pub keep_days: Option<u16>,
    pub keep_latest: Option<u16>,
}
impl Default for StoragePolicy {
    fn default() -> Self {
        Self {
            directory: PathBuf::new(),
            quota_gib: 100,
            reserve_mib: 2048,
            buffer_minutes: 60,
            buffer_mib: 4096,
            trash_hours: 48,
            keep_days: None,
            keep_latest: None,
        }
    }
}

impl StoragePolicy {
    pub fn quota(&self) -> u64 {
        u64::from(self.quota_gib) << 30
    }
    /// An incoming segment can exceed the last few bytes of headroom.
    /// Announce the same threshold the retention pass actually uses.
    pub fn near_quota(&self, used: u64) -> bool {
        let quota = self.quota();
        used >= quota.saturating_sub((quota / 50).min(256 << 20))
    }

    pub fn reserve(&self) -> u64 {
        u64::from(self.reserve_mib) << 20
    }
    pub fn buffer_limit(&self) -> u64 {
        u64::from(self.buffer_mib) << 20
    }
    pub fn root(&self) -> PathBuf {
        self.directory.join(FOLDER)
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct File {
    storage: StoragePolicy,
    #[serde(default)]
    sources: Vec<Definition>,
}

#[derive(Deserialize, Clone, Copy)]
#[serde(rename_all = "snake_case")]
enum Kind {
    M3u,
    Hdhomerun,
    Xtream,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Definition {
    kind: Kind,
    id: String,
    name: String,
    location: Option<String>,
    guide: Option<String>,
    #[serde(default)]
    origins: Vec<String>,
    #[serde(default)]
    all_users: bool,
    #[serde(default)]
    users: Vec<Uuid>,
    recorders: Option<Vec<Uuid>>,
    #[serde(default)]
    file_into: Vec<Uuid>,
    streams: Option<u16>,
    #[serde(default)]
    mode: CaptureMode,
    refresh_minutes: Option<u32>,
    share: Option<bool>,
    #[serde(default)]
    recordings_only: bool,
    #[serde(default)]
    channels: HashMap<String, Override>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub(super) struct Override {
    pub name: Option<String>,
    pub guide_id: Option<String>,
    pub number: Option<String>,
    pub order: Option<i32>,
    pub hidden: bool,
}

#[derive(Debug, Clone)]
pub(super) enum Input {
    Playlist(Document),
    Tuner(Endpoint),
    Account(Uuid),
}

#[derive(Clone)]
pub struct Source {
    pub id: Uuid,
    pub name: String,
    pub mode: CaptureMode,
    pub share: bool,
    pub recordings_only: bool,
    pub refresh_seconds: i64,
    pub all_users: bool,
    pub users: Vec<Uuid>,
    pub recorders: Option<Vec<Uuid>>,
    file_into: Vec<Uuid>,
    pub(super) input: Input,
    pub(super) guide: Option<Document>,
    pub(super) limits: Option<u16>,
    pub(super) net: Network,
    pub(super) changes: HashMap<String, Override>,
}

impl fmt::Debug for Source {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Source")
            .field("id", &self.id)
            .field("mode", &self.mode)
            .field("share", &self.share)
            .finish_non_exhaustive()
    }
}

impl Source {
    pub fn allows(&self, user: Uuid) -> bool {
        self.all_users || self.users.contains(&user)
    }
    pub fn can_record(&self, user: Uuid) -> bool {
        self.allows(user)
            && self.recorders.as_ref().is_none_or(|r| r.contains(&user))
    }
    pub fn may_file(
        &self,
        user: Uuid,
        library: Uuid,
        may_update: bool,
    ) -> bool {
        self.can_record(user)
            && (may_update || self.file_into.contains(&library))
    }
    pub fn origin(&self) -> Option<Uuid> {
        if let Input::Account(origin) = self.input {
            Some(origin)
        } else {
            None
        }
    }

    fn build(input: Definition) -> Result<Self> {
        let mut net = Network::new()?;
        if !valid_key(&input.id)
            || input.name.trim().is_empty()
            || input.name.len() > 160
            || input.all_users != input.users.is_empty()
            || input.streams.is_some_and(|s| !(1..=256).contains(&s))
            || input
                .refresh_minutes
                .is_some_and(|s| !(1..=10080).contains(&s))
            || input.channels.len() > 20000
        {
            return Err(Problem::Config);
        }
        for origin in input.origins {
            let endpoint = Endpoint::parse(&origin).ok_or(Problem::Address)?;
            if endpoint.0.path() != "/" || endpoint.0.query().is_some() {
                return Err(Problem::Address);
            }
            net.allow(&endpoint);
        }
        let guide = input
            .guide
            .as_deref()
            .map(Document::from_location)
            .transpose()?;
        if let Some(url) = guide.as_ref().and_then(Document::base) {
            net.allow(url);
        }
        let (id, source) = match input.kind {
            Kind::M3u => {
                let file = Document::from_location(
                    input.location.as_deref().ok_or(Problem::Config)?,
                )?;
                if let Some(url) = file.base() {
                    net.allow(url);
                }
                (source_id(&input.id), Input::Playlist(file))
            }
            Kind::Hdhomerun => {
                let mut base = input
                    .location
                    .as_deref()
                    .and_then(Endpoint::parse)
                    .ok_or(Problem::Address)?;
                if base.0.query().is_some() {
                    return Err(Problem::Address);
                }
                base.0
                    .path_segments_mut()
                    .map_err(|_| Problem::Address)?
                    .pop_if_empty()
                    .push("");
                net.allow(&base);
                // SiliconDust discovery and MPEG-TS live on different ports.
                let mut stream = base.clone();
                stream
                    .0
                    .set_port(Some(5004))
                    .map_err(|_| Problem::Address)?;
                net.allow(&stream);
                (source_id(&input.id), Input::Tuner(base))
            }
            Kind::Xtream => {
                if input.location.is_some() || input.streams.is_some() {
                    return Err(Problem::Config);
                }
                let origin =
                    Uuid::parse_str(&input.id).map_err(|_| Problem::Config)?;
                (origin, Input::Account(origin))
            }
        };
        Ok(Self {
            id,
            name: input.name,
            mode: input.mode,
            share: input.share.unwrap_or(true),
            recordings_only: input.recordings_only,
            refresh_seconds: i64::from(input.refresh_minutes.unwrap_or(360))
                * 60,
            all_users: input.all_users,
            users: input.users,
            recorders: input.recorders,
            file_into: input.file_into,
            input: source,
            guide,
            limits: input.streams,
            net,
            changes: input.channels,
        })
    }
}

#[derive(Debug, Clone)]
pub struct Settings {
    pub(super) revision: String,
    pub storage: StoragePolicy,
    pub sources: Vec<Source>,
}

impl Settings {
    pub fn load(home: &Path) -> Result<Option<Self>> {
        match std::fs::read_to_string(home.join("live-tv.toml")) {
            Ok(body) => Self::parse(&body).map(Some),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(_) => Err(Problem::Config),
        }
    }

    pub fn parse(body: &str) -> Result<Self> {
        let file: File = toml::from_str(body).map_err(|_| Problem::Config)?;
        let storage = file.storage;
        if !storage.directory.is_absolute()
            || storage.directory.parent().is_none()
            || storage.quota_gib == 0
            || !(16..=u32::MAX).contains(&storage.reserve_mib)
            || !(1..=1440).contains(&storage.buffer_minutes)
            || storage.buffer_mib < 16
            || storage.keep_days == Some(0)
            || storage.keep_latest == Some(0)
            || !(1..=8760).contains(&storage.trash_hours)
            || file.sources.len() > 128
        {
            return Err(Problem::Config);
        }
        let mut ids = HashSet::new();
        let mut sources = Vec::new();
        for def in file.sources {
            let source = Source::build(def)?;
            if !ids.insert(source.id) {
                return Err(Problem::Config);
            }
            sources.push(source);
        }
        Ok(Self {
            storage,
            sources,
            revision: admin::revision(body),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn opt_in_and_single_source_of_account_authority() {
        let config = r#"[storage]
directory="/recordings"
[[sources]]
id="62d4bae9-a1e6-4a9f-a45d-33daf685830a"
name="Cable"
kind="xtream"
all_users=true
"#;
        let parsed = Settings::parse(config).unwrap();
        assert_eq!(parsed.sources[0].origin(), Some(parsed.sources[0].id));
        assert!(Settings::parse(&format!("{config}streams=2")).is_err());
        assert!(
            Settings::parse(&format!("{config}password='not allowed'"))
                .is_err()
        );
        assert!(Settings::parse(&config.replace("true", "false")).is_err());
        assert!(
            Settings::parse(&config.replace("/recordings", "../bad")).is_err()
        );
        let missing = tempfile::tempdir().unwrap();
        assert!(Settings::load(missing.path()).unwrap().is_none());
    }
}
