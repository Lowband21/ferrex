//! Device-local decisions and original operation payloads. Media cards are never
//! restored from disk: the controller reads them from a freshly authorized API.
pub(crate) mod history_source;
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

const VERSION: u32 = 2;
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

impl RefinementDraft {
    pub fn is_follow_up(&self) -> bool {
        matches!(self.target, DiscoveryRefinementTarget::Results)
            && matches!(self.scope, DiscoveryRefinementScope::Remaining)
    }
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

/// A confirmed terminal operation, separate from an unresolved submission.
/// Its original command remains immutable; editing only stages a new prompt.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct FailedAttempt {
    pub command: Command,
    pub proposal_id: Uuid,
    pub run_id: Uuid,
    pub decision_revision: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub edited_prompt: Option<String>,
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
    pub pipeline: DiscoveryPipelineOptions,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub rejected_commands: Vec<RejectedCommand>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub failed_attempt: Option<FailedAttempt>,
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
            pipeline: DiscoveryPipelineOptions::default(),
            rejected_commands: vec![],
            failed_attempt: None,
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
        // Drafts may be invalid while editing. The whole journal has a bounded
        // byte budget; command limits are enforced at submission, not restore.
        if self.keeps.len() > 10000
            || self.failed_attempt.as_ref().is_some_and(|failed| {
                failed.command.id().is_nil()
                    || failed.proposal_id.is_nil()
                    || failed.run_id.is_nil()
                    || failed.decision_revision.strip_prefix("v1:").is_none_or(
                        |digest| {
                            digest.len() != 64
                                || !digest
                                    .bytes()
                                    .all(|v| v.is_ascii_hexdigit())
                        },
                    )
                    || matches!(failed.command, Command::Create(_))
                    || failed.edited_prompt.as_ref().is_some_and(|_| {
                        !matches!(failed.command, Command::Discover(_))
                    })
            })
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
            || self
                .considered_cursor
                .as_ref()
                .is_some_and(|c| c.len() > 4096)
            || self
                .card_offsets
                .values()
                .any(|v| !v.is_finite() || *v < 0.0)
            || self.save.as_ref().is_some_and(|s| {
                s.reviewed.len() > 10000
                    || s.pinned.iter().any(|id| !s.reviewed.contains(id))
            })
        {
            return Err("The saved exploration could not be restored.".into());
        }
        Ok(())
    }
}

/// Historical bytes are data, never a resumable command or model preference.
/// Only identity-bound readback is possible at this compatibility boundary.
#[derive(Clone, Debug)]
pub struct HistoricalJournal {
    bytes: Vec<u8>,
    pub server_url: String,
    pub authority: DiscoveryAuthority,
    pub pending_id: Option<Uuid>,
    pub pending_creation: bool,
    pub rejection_status: Option<u16>,
}
impl HistoricalJournal {
    fn from_bytes(bytes: Vec<u8>) -> Result<Self, String> {
        let value: serde_json::Value = serde_json::from_slice(&bytes)
            .map_err(|_| "The saved exploration could not be decoded.")?;
        let pending = value.get("pending").filter(|v| !v.is_null());
        let pending_id = pending
            .map(|p| {
                serde_json::from_value(
                    p["command"]["request"]["request_id"].clone(),
                )
            })
            .transpose()
            .map_err(|_| "The saved request identity could not be decoded.")?;
        if pending_id.is_some_and(|id: Uuid| id.is_nil()) {
            return Err("The saved request identity is invalid.".into());
        }
        Ok(Self {
            server_url: serde_json::from_value(value["server_url"].clone())
                .map_err(
                    |_| "The saved server identity could not be decoded.",
                )?,
            authority: serde_json::from_value(value["authority"].clone())
                .map_err(
                    |_| "The saved library access could not be decoded.",
                )?,
            pending_id,
            pending_creation: pending
                .is_some_and(|p| p["command"]["kind"] == "create"),
            rejection_status: pending
                .and_then(|p| p["rejection"]["status"].as_u64())
                .filter(|s| matches!(s, 400 | 422))
                .map(|s| s as u16),
            bytes,
        })
    }
    pub fn validate(
        &self,
        server_url: &str,
        authority: &DiscoveryAuthority,
    ) -> Result<(), String> {
        if self.server_url != server_url || self.authority != *authority {
            return Err("Access changed. The saved history cannot be restored under this library access.".into());
        }
        Ok(())
    }
}

pub enum StoredJournal {
    Typed {
        journal: Journal,
        source: HistoricalJournal,
        upgrade: bool,
    },
    Historical(HistoricalJournal),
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
    history_source:
        Arc<crate::domains::ui::search_sessions::history::source::LeaseState>,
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
    pub fn for_session(
        server_url: &str,
        authority: &DiscoveryAuthority,
        id: Uuid,
    ) -> Result<Self, String> {
        let dirs =
            directories::ProjectDirs::from("", "ferrex", "ferrex-player")
                .ok_or("Could not locate device storage.")?;
        let endpoint = format!("{:x}", Sha256::digest(server_url.as_bytes()));
        Ok(Self::at(
            dirs.state_dir()
                .unwrap_or(dirs.data_local_dir())
                .join("explorations")
                .join(format!(
                    "{}-{}-{}-{id}.json",
                    &endpoint[..16],
                    authority.server_id,
                    authority.owner_id
                )),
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
            history_source: history_source::source(&path),
            path,
            epoch,
            clock,
            latest: Arc::new(AtomicU64::new(0)),
            active: Arc::new(AtomicBool::new(true)),
        }
    }
    pub fn invalidate(&self) {
        self.history_source.invalidate(u64::MAX);
        self.active.store(false, Ordering::Release);
    }
    pub fn ticket(&self) -> u64 {
        let ticket = self.latest.fetch_add(1, Ordering::AcqRel) + 1;
        self.history_source.invalidate(ticket);
        ticket
    }
    pub fn is_current(&self, ticket: u64) -> bool {
        self.active.load(Ordering::Acquire)
            && self.latest.load(Ordering::Acquire) == ticket
    }
    pub async fn load(&self) -> Result<Option<StoredJournal>, String> {
        let this = self.clone();
        tokio::task::spawn_blocking(move || this.load_blocking())
            .await
            .map_err(|_| "Device storage is unavailable.".to_string())?
    }
    fn load_blocking(&self) -> Result<Option<StoredJournal>, String> {
        let Some(bytes) = self.read_bytes_blocking()? else {
            return Ok(None);
        };
        let value: serde_json::Value = serde_json::from_slice(&bytes)
            .map_err(|_| "The saved exploration could not be decoded.")?;
        let version = value["version"]
            .as_u64()
            .ok_or("The saved exploration has no supported version.")?;
        if !matches!(version, 1 | 2) {
            return Err(
                "This saved exploration needs a different Ferrex version."
                    .into(),
            );
        }
        let source = HistoricalJournal::from_bytes(bytes)?;
        // No default is injected into an old command. Null/missing pipelines
        // remain untyped history, including inside pending/rejected payloads.
        let concrete = value.get("pipeline").is_some_and(|p| p.is_object());
        let mut journal = if concrete {
            serde_json::from_value::<Journal>(value).ok()
        } else {
            None
        };
        if let Some(journal) = journal.as_mut() {
            let upgrade = version == 1;
            journal.version = VERSION;
            return Ok(Some(StoredJournal::Typed {
                journal: journal.clone(),
                source,
                upgrade,
            }));
        }
        if version == u64::from(VERSION) {
            return Err("The saved exploration violates its required pipeline contract.".into());
        }
        Ok(Some(StoredJournal::Historical(source)))
    }
    #[cfg(test)]
    fn read_blocking(&self) -> Result<Option<Journal>, String> {
        match self.load_blocking()? {
            None => Ok(None),
            Some(StoredJournal::Typed { journal, .. }) => Ok(Some(journal)),
            Some(StoredJournal::Historical(_)) => {
                Err("The saved history is not an executable exploration."
                    .into())
            }
        }
    }
    fn read_bytes_blocking(&self) -> Result<Option<Vec<u8>>, String> {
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
        Ok(Some(bytes))
    }
    /// Archive exact bytes before replacing them. The clock and expected bytes
    /// prevent a late recovery from retiring newer decisions or a new session.
    pub async fn archive_and_write(
        &self,
        ticket: u64,
        source: HistoricalJournal,
        journal: Journal,
    ) -> Result<bool, String> {
        let this = self.clone();
        tokio::task::spawn_blocking(move || {
            let clock = this.clock.lock().map_err(|_| "Device storage is unavailable.")?;
            if clock.epoch != this.epoch || !this.is_current(ticket) { return Ok(false); }
            if this.read_bytes_blocking()?.as_ref() != Some(&source.bytes) {
                return Err("Saved history changed. Restore it again before replacing it.".into());
            }
            let directory = this.path.parent().ok_or("Could not locate device storage.")?;
            let hash = format!("{:x}", Sha256::digest(&source.bytes));
            let name = this.path.file_name().and_then(|n| n.to_str()).ok_or("Could not locate saved history.")?;
            let archive = directory.join(format!("{name}.archive-{hash}"));
            if archive.exists() {
                let archived = Store::at_archive(archive.clone()).read_bytes_blocking()?;
                if archived.as_ref() != Some(&source.bytes) { return Err("Archived history does not match the saved bytes.".into()); }
            } else {
                let prefix = format!("{name}.archive-");
                let count = fs::read_dir(directory).map_err(|_| "Could not inspect saved history.")?
                    .filter_map(Result::ok).filter(|entry| entry.file_name().to_str().is_some_and(|n| n.starts_with(&prefix))).count();
                if count >= 8 { return Err("Saved history reached its archive limit. Existing history was preserved.".into()); }
                let mut options = OpenOptions::new();
                options.write(true).create_new(true);
                #[cfg(unix)] { use std::os::unix::fs::OpenOptionsExt; options.mode(0o600); }
                let mut file = options.open(&archive).map_err(|_| "Could not preserve saved history.")?;
                if file.write_all(&source.bytes).and_then(|_| file.sync_all()).is_err() {
                    let _ = fs::remove_file(&archive);
                    return Err("Could not preserve saved history.".into());
                }
                File::open(directory).and_then(|dir| dir.sync_all()).map_err(|_| "Could not finish preserving saved history.")?;
            }
            // Keep the same lock through replacement; write_locked never
            // reacquires it. An archive alone never authorizes UI state change.
            this.write_locked(ticket, &journal)
        }).await.map_err(|_| "Device storage is unavailable.".to_string())?
    }
    fn at_archive(path: PathBuf) -> Self {
        // Reading an archive must not register a new write epoch.
        Self {
            history_source: history_source::source(&path),
            path,
            epoch: Uuid::nil(),
            clock: Arc::new(Mutex::new(WriteClock { epoch: Uuid::nil() })),
            latest: Arc::new(AtomicU64::new(0)),
            active: Arc::new(AtomicBool::new(false)),
        }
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
        self.write_locked(ticket, journal)
    }
    fn write_locked(
        &self,
        ticket: u64,
        journal: &Journal,
    ) -> Result<bool, String> {
        self.history_source.invalidate(ticket);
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
        if matches!(result, Ok(true)) {
            self.history_source.publish(ticket, ticket);
        }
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
                pipeline: Default::default(),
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

    #[tokio::test]
    async fn archival_requires_exact_source_and_current_writer_and_never_replaces_history_on_failure()
     {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("session.json");
        let store = Store::at(path.clone());
        let mut journal = journal();
        assert!(store.write_blocking(store.ticket(), &journal).unwrap());
        let Some(StoredJournal::Typed { source, .. }) =
            store.load().await.unwrap()
        else {
            panic!()
        };
        let stale = store.ticket();
        let current = store.ticket();
        assert!(
            !store
                .archive_and_write(stale, source.clone(), journal.clone())
                .await
                .unwrap()
        );
        journal.scroll_y = 80.0;
        assert!(store.write_blocking(current, &journal).unwrap());
        let exact_newer = fs::read(&path).unwrap();
        assert!(
            store
                .archive_and_write(store.ticket(), source, journal.clone())
                .await
                .is_err()
        );
        assert_eq!(fs::read(&path).unwrap(), exact_newer);
        assert_eq!(
            fs::read_dir(temp.path()).unwrap().count(),
            1,
            "stale archival cannot create or replace history"
        );
        let Some(StoredJournal::Typed { source, .. }) =
            store.load().await.unwrap()
        else {
            panic!()
        };
        let retired = Store::at(path.clone());
        assert!(
            !store
                .archive_and_write(
                    store.ticket(),
                    source.clone(),
                    journal.clone()
                )
                .await
                .unwrap()
        );
        assert_eq!(fs::read(&path).unwrap(), exact_newer);
        let fresh =
            Journal::new(journal.server_url.clone(), journal.authority.clone());
        assert!(
            retired
                .archive_and_write(retired.ticket(), source, fresh)
                .await
                .unwrap()
        );
        let archive = fs::read_dir(temp.path())
            .unwrap()
            .filter_map(Result::ok)
            .find(|e| {
                e.file_name()
                    .to_str()
                    .is_some_and(|n| n.contains(".archive-"))
            })
            .unwrap()
            .path();
        assert_eq!(fs::read(&archive).unwrap(), exact_newer);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                fs::metadata(archive).unwrap().permissions().mode() & 0o777,
                0o600
            );
        }
    }
}
