//! Device-local decisions and original operation payloads. Media cards are never
//! restored from disk: the controller reads them from a freshly authorized API.
use ferrex_core::api::types::{live_collections::*, semantic_discovery::*};
use ferrex_model::MediaID;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::HashMap,
    fs::{self, File, OpenOptions},
    io::{Read, Write},
    path::PathBuf,
    sync::{
        Arc, Mutex, OnceLock, Weak,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
};
use uuid::Uuid;

const VERSION: u32 = 1;
const MAX_BYTES: u64 = 1024 * 1024;

fn default_requested_count() -> String {
    "12".into()
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct RefinementDraft {
    pub target: DiscoveryRefinementTarget,
    pub scope: DiscoveryRefinementScope,
    pub instruction: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SaveDraft {
    pub title: String,
    pub reviewed: Vec<MediaID>,
    #[serde(default)]
    pub pinned: Vec<MediaID>,
    pub automatic: bool,
    pub interval_minutes: u32,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "kind", content = "request", rename_all = "snake_case")]
pub enum Command {
    Discover(DiscoveryRequest),
    Refine(DiscoveryRefinementRequest),
    Compare(DiscoveryComparisonRequest),
    Create(CreateLiveCollectionFromProposalRequest),
}
impl Command {
    pub fn id(&self) -> Uuid {
        match self {
            Self::Discover(r) => r.request_id,
            Self::Refine(r) => r.request_id,
            Self::Compare(r) => r.request_id,
            Self::Create(r) => r.request_id,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Pending {
    pub command: Command,
    pub cancel_requested: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rejection: Option<RejectionWitness>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct RejectionWitness {
    pub status: Option<u16>,
    pub reason: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct RejectedCommand {
    pub pending: Pending,
    pub reason: String,
    pub http_status: Option<u16>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Journal {
    pub version: u32,
    pub server_url: String,
    pub authority: DiscoveryAuthority,
    pub current_request: Option<Uuid>,
    pub preview_request: Option<Uuid>,
    pub created_request: Option<Uuid>,
    pub keeps: Vec<MediaID>,
    pub excluded: Vec<MediaID>,
    pub draft: Option<RefinementDraft>,
    pub save: Option<SaveDraft>,
    pub pending: Option<Pending>,
    pub selected: Option<MediaID>,
    pub scroll_y: f32,
    #[serde(default)]
    pub series_tab: bool,
    #[serde(default)]
    pub tab_offsets: [f32; 2],
    #[serde(default)]
    pub card_offsets: HashMap<String, f32>,
    #[serde(default)]
    pub pipeline: Option<DiscoveryPipelineOptions>,
    // Old journals already contain a deliberate preference; only new journals
    // await a capability-backed default or an explicit Legacy choice.
    #[serde(default = "already_selected")]
    pub pipeline_selected: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub rejected_commands: Vec<RejectedCommand>,
    #[serde(default = "default_requested_count")]
    pub requested_count: String,
    /// Explicit additions are transient reviewed membership, separate from Keeps
    /// and collection pins. Cards always come from fresh authorized readback.
    #[serde(default)]
    pub additions: Vec<MediaID>,
    #[serde(default)]
    pub considered_cursor: Option<String>,
    #[serde(default)]
    pub considered_open: bool,
    #[serde(default)]
    pub considered_sort: DiscoveryConsideredSort,
}

fn already_selected() -> bool {
    true
}

impl Journal {
    pub fn new(server_url: String, authority: DiscoveryAuthority) -> Self {
        Self {
            version: VERSION,
            server_url,
            authority,
            current_request: None,
            preview_request: None,
            created_request: None,
            keeps: vec![],
            excluded: vec![],
            draft: None,
            save: None,
            pending: None,
            selected: None,
            scroll_y: 0.0,
            series_tab: false,
            tab_offsets: [0.0; 2],
            card_offsets: HashMap::new(),
            pipeline: None,
            pipeline_selected: false,
            rejected_commands: vec![],
            requested_count: default_requested_count(),
            additions: vec![],
            considered_cursor: None,
            considered_open: false,
            considered_sort: Default::default(),
        }
    }
    pub fn validate(
        &self,
        server_url: &str,
        authority: &DiscoveryAuthority,
    ) -> Result<(), String> {
        if self.version != VERSION {
            return Err(
                "This saved exploration needs a different Ferrex version."
                    .into(),
            );
        }
        if self.server_url != server_url || self.authority != *authority {
            return Err("Access changed. Start a new exploration with the current library.".into());
        }
        if self.keeps.len() > 10000
            || self
                .pending
                .as_ref()
                .and_then(|pending| pending.rejection.as_ref())
                .is_some_and(|witness| {
                    witness.reason.len() > 2048
                        || !matches!(witness.status, None | Some(400 | 422))
                })
            || self.rejected_commands.len() > 8
            || self.rejected_commands.iter().any(|entry| {
                entry.pending.command.id().is_nil() || entry.reason.len() > 2048
            })
            || self.excluded.len() > 256
            || self.keeps.iter().any(|id| self.excluded.contains(id))
            || self
                .pending
                .as_ref()
                .is_some_and(|p| p.command.id().is_nil())
            || !self.scroll_y.is_finite()
            || self.scroll_y < 0.0
            || self.tab_offsets.iter().any(|v| !v.is_finite() || *v < 0.0)
            || self.card_offsets.len() > 256
            || self.additions.len() > 10000
            || self.requested_count.len() > 5
            || self
                .considered_cursor
                .as_ref()
                .is_some_and(|c| c.len() > 4096)
            || self
                .card_offsets
                .values()
                .any(|v| !v.is_finite() || *v < 0.0)
            || self
                .draft
                .as_ref()
                .is_some_and(|d| d.instruction.len() > 512)
            || self.save.as_ref().is_some_and(|s| {
                s.title.len() > 512
                    || s.reviewed.len() > 10000
                    || s.pinned.iter().any(|id| !s.reviewed.contains(id))
            })
        {
            return Err("The saved exploration could not be restored.".into());
        }
        Ok(())
    }
}

#[derive(Debug)]
struct WriteClock {
    epoch: Uuid,
}
type Clocks = HashMap<PathBuf, Weak<Mutex<WriteClock>>>;
static CLOCKS: OnceLock<Mutex<Clocks>> = OnceLock::new();

#[derive(Clone, Debug)]
pub struct Store {
    path: PathBuf,
    epoch: Uuid,
    clock: Arc<Mutex<WriteClock>>,
    latest: Arc<AtomicU64>,
    active: Arc<AtomicBool>,
}

impl Store {
    pub fn for_account(
        server_url: &str,
        authority: &DiscoveryAuthority,
    ) -> Result<Self, String> {
        let dirs =
            directories::ProjectDirs::from("", "ferrex", "ferrex-player")
                .ok_or("Could not locate device storage.")?;
        let endpoint = format!("{:x}", Sha256::digest(server_url.as_bytes()));
        let name = format!(
            "{}-{}-{}.json",
            &endpoint[..16],
            authority.server_id,
            authority.owner_id
        );
        Ok(Self::at(
            dirs.state_dir()
                .unwrap_or(dirs.data_local_dir())
                .join("explorations")
                .join(name),
        ))
    }
    pub(super) fn at(path: PathBuf) -> Self {
        let epoch = Uuid::new_v4();
        let clock = {
            let mut clocks =
                CLOCKS.get_or_init(Default::default).lock().unwrap();
            clocks.retain(|_, value| value.strong_count() > 0);
            let clock = clocks
                .get(&path)
                .and_then(Weak::upgrade)
                .unwrap_or_else(|| Arc::new(Mutex::new(WriteClock { epoch })));
            clocks.insert(path.clone(), Arc::downgrade(&clock));
            clock.lock().unwrap().epoch = epoch;
            clock
        };
        Self {
            path,
            epoch,
            clock,
            latest: Arc::new(AtomicU64::new(0)),
            active: Arc::new(AtomicBool::new(true)),
        }
    }
    pub fn invalidate(&self) {
        self.active.store(false, Ordering::Release);
    }
    pub fn ticket(&self) -> u64 {
        self.latest.fetch_add(1, Ordering::AcqRel) + 1
    }
    pub fn is_current(&self, ticket: u64) -> bool {
        self.active.load(Ordering::Acquire)
            && self.latest.load(Ordering::Acquire) == ticket
    }
    pub async fn read(&self) -> Result<Option<Journal>, String> {
        let this = self.clone();
        tokio::task::spawn_blocking(move || this.read_blocking())
            .await
            .map_err(|_| "Device storage is unavailable.".to_string())?
    }
    fn read_blocking(&self) -> Result<Option<Journal>, String> {
        let mut options = OpenOptions::new();
        options.read(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
        }
        let file = match options.open(&self.path) {
            Ok(file) => file,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                return Ok(None);
            }
            Err(_) => {
                return Err("Could not read the saved exploration.".into());
            }
        };
        let metadata = file
            .metadata()
            .map_err(|_| "Could not inspect device storage.")?;
        if !metadata.is_file() {
            return Err("The saved exploration is not a regular file.".into());
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            if metadata.uid() != unsafe { libc::geteuid() }
                || metadata.mode() & 0o077 != 0
                || metadata.nlink() != 1
            {
                return Err(
                    "The saved exploration needs private device storage."
                        .into(),
                );
            }
        }
        let mut bytes = Vec::new();
        file.take(MAX_BYTES + 1)
            .read_to_end(&mut bytes)
            .map_err(|_| "Could not read the saved exploration.")?;
        if bytes.len() as u64 > MAX_BYTES {
            return Err(
                "The saved exploration exceeds its storage limit.".into()
            );
        }
        serde_json::from_slice(&bytes)
            .map(Some)
            .map_err(|_| "The saved exploration could not be decoded.".into())
    }
    pub async fn write(
        &self,
        ticket: u64,
        journal: Journal,
    ) -> Result<bool, String> {
        let this = self.clone();
        tokio::task::spawn_blocking(move || {
            this.write_blocking(ticket, &journal)
        })
        .await
        .map_err(|_| "Device storage is unavailable.".to_string())?
    }
    fn write_blocking(
        &self,
        ticket: u64,
        journal: &Journal,
    ) -> Result<bool, String> {
        let clock = self
            .clock
            .lock()
            .map_err(|_| "Device storage is unavailable.")?;
        if clock.epoch != self.epoch || !self.is_current(ticket) {
            return Ok(false);
        }
        let bytes = serde_json::to_vec(journal)
            .map_err(|_| "Could not save the exploration.")?;
        if bytes.len() as u64 > MAX_BYTES {
            return Err("This exploration exceeds its storage limit.".into());
        }
        let directory = self
            .path
            .parent()
            .ok_or("Could not locate device storage.")?;
        fs::create_dir_all(directory)
            .map_err(|_| "Could not create device storage.")?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(directory, fs::Permissions::from_mode(0o700))
                .map_err(|_| "Could not protect device storage.")?;
        }
        let temporary = directory.join(format!(".{}.tmp", Uuid::new_v4()));
        let mut options = OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let result = (|| {
            let mut file = options
                .open(&temporary)
                .map_err(|_| "Could not save the exploration.")?;
            file.write_all(&bytes)
                .and_then(|_| file.sync_all())
                .map_err(|_| "Could not save the exploration.")?;
            if !self.is_current(ticket) {
                return Ok(false);
            }
            fs::rename(&temporary, &self.path)
                .map_err(|_| "Could not finish saving the exploration.")?;
            File::open(directory)
                .and_then(|dir| dir.sync_all())
                .map_err(|_| "Could not finish saving the exploration.")?;
            Ok(true)
        })();
        let _ = fs::remove_file(&temporary);
        result.map_err(str::to_owned)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn journal() -> Journal {
        Journal::new(
            "http://localhost:3000".into(),
            DiscoveryAuthority {
                owner_id: Uuid::new_v4(),
                server_id: Uuid::new_v4(),
                policy_revision: 1,
                corpus_revision: 1,
            },
        )
    }
    #[test]
    fn restart_preserves_original_uuid_and_payload_and_rejects_changed_authority()
     {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("session.json");
        let mut journal = journal();
        journal.pending = Some(Pending {
            cancel_requested: false,
            rejection: None,
            command: Command::Discover(DiscoveryRequest {
                pipeline: None,
                request_id: Uuid::new_v4(),
                prompt: "A thoughtful evening".into(),
                library_ids: vec![],
                filters: Default::default(),
                reference_media_ids: vec![],
                pinned_media_ids: vec![],
                target_count: 8,
                use_watch_history: false,
                language: None,
            }),
        });
        let store = Store::at(path.clone());
        assert!(store.write_blocking(store.ticket(), &journal).unwrap());
        let restored = Store::at(path).read_blocking().unwrap().unwrap();
        assert_eq!(
            serde_json::to_value(restored.pending.as_ref()).unwrap(),
            serde_json::to_value(journal.pending.as_ref()).unwrap()
        );
        restored
            .validate(&journal.server_url, &journal.authority)
            .unwrap();
        let mut revoked = journal.authority.clone();
        revoked.policy_revision += 1;
        assert!(restored.validate(&journal.server_url, &revoked).is_err());
        assert!(
            restored
                .validate("http://another-server:3000", &journal.authority)
                .is_err()
        );
    }
    #[test]
    fn late_writes_cannot_replace_newer_decisions_or_a_new_session() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("session.json");
        let mut journal = journal();
        let old = Store::at(path.clone());
        let stale = old.ticket();
        let latest = old.ticket();
        journal.scroll_y = 400.0;
        assert!(old.write_blocking(latest, &journal).unwrap());
        journal.scroll_y = 0.0;
        assert!(!old.write_blocking(stale, &journal).unwrap());
        let new = Store::at(path);
        assert!(!old.write_blocking(old.ticket(), &journal).unwrap());
        assert_eq!(new.read_blocking().unwrap().unwrap().scroll_y, 400.0);
        new.invalidate();
        assert!(!new.write_blocking(new.ticket(), &journal).unwrap());
    }
}
