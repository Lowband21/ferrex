//! Private, bounded commands. Durable claims never replay a mutating command.
use super::{Binding, Command};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File, OpenOptions},
    io::{Read, Write},
    os::{
        fd::AsRawFd,
        unix::fs::{MetadataExt, OpenOptionsExt},
    },
    path::{Component, Path, PathBuf},
};
use uuid::Uuid;

pub(super) const MAX_BYTES: u64 = 4 * 1024 * 1024;
pub(super) fn digest(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Admission {
    pub version: u32,
    pub command_id: Uuid,
    pub scenario: String,
    pub stage: String,
    pub request_id: Uuid,
    pub effective_request_sha256: String,
    pub expected_authority: Binding,
    pub pipeline:
        ferrex_core::api::types::semantic_discovery::DiscoveryPipelineOptions,
    pub capabilities_sha256: String,
    pub expires_at: chrono::DateTime<chrono::Utc>,
}

#[derive(Debug)]
pub(super) struct Inbox {
    root: PathBuf,
    _lock: File,
}

fn private(path: &Path, directory: bool) -> Result<(), String> {
    let meta = fs::symlink_metadata(path)
        .map_err(|_| "Private capture path is unavailable")?;
    // SAFETY: geteuid has no preconditions and returns only this process's uid.
    if meta.uid() != unsafe { libc::geteuid() }
        || meta.file_type().is_symlink()
        || if directory {
            !meta.is_dir() || meta.mode() & 0o777 != 0o700
        } else {
            !meta.is_file() || meta.mode() & 0o777 != 0o600 || meta.nlink() != 1
        }
    {
        return Err(
            "Capture paths must be owned, private regular files/directories"
                .into(),
        );
    }
    Ok(())
}

impl Inbox {
    pub fn open(root: PathBuf) -> Result<Self, String> {
        if !root.is_absolute() {
            return Err("Capture inbox must be absolute".into());
        }
        let mut prefix = PathBuf::new();
        for part in root.components() {
            if matches!(part, Component::ParentDir | Component::CurDir) {
                return Err("Invalid inbox path".into());
            }
            prefix.push(part);
            if fs::symlink_metadata(&prefix)
                .map_err(|_| "Inbox parent missing")?
                .file_type()
                .is_symlink()
            {
                return Err("Capture inbox must not traverse symlinks".into());
            }
        }
        private(&root, true)?;
        for name in ["ready", "claims", "requests", "admissions", "receipts"] {
            let directory = root.join(name);
            if !directory.exists() {
                use std::os::unix::fs::DirBuilderExt;
                fs::DirBuilder::new()
                    .mode(0o700)
                    .create(&directory)
                    .map_err(|_| "Cannot create capture directory")?;
            }
            private(&directory, true)?;
        }
        let lock = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
            .open(root.join("driver.lock"))
            .map_err(|_| "Cannot open capture lock")?;
        private(&root.join("driver.lock"), false)?;
        // SAFETY: the descriptor remains live for the entire lifetime of Inbox.
        if unsafe {
            libc::flock(lock.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB)
        } != 0
        {
            return Err("Capture inbox already has a driver".into());
        }
        Ok(Self { root, _lock: lock })
    }

    fn path(&self, directory: &str, name: &str) -> Result<PathBuf, String> {
        if name.is_empty()
            || name.contains(['/', '\\'])
            || name == "."
            || name == ".."
        {
            return Err("Invalid capture filename".into());
        }
        private(&self.root, true)?;
        let parent = self.root.join(directory);
        private(&parent, true)?;
        Ok(parent.join(name))
    }

    fn read(&self, directory: &str, name: &str) -> Result<Vec<u8>, String> {
        let path = self.path(directory, name)?;
        private(&path, false)?;
        let file = OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
            .open(path)
            .map_err(|_| "Cannot read capture file")?;
        let mut bytes = Vec::new();
        file.take(MAX_BYTES + 1)
            .read_to_end(&mut bytes)
            .map_err(|_| "Cannot read capture file")?;
        if bytes.len() as u64 > MAX_BYTES {
            return Err("Capture input exceeds its limit".into());
        }
        Ok(bytes)
    }

    pub fn write_new(
        &self,
        directory: &str,
        name: &str,
        value: &impl Serialize,
    ) -> Result<(), String> {
        let path = self.path(directory, name)?;
        let bytes = serde_json::to_vec_pretty(value)
            .map_err(|_| "Cannot encode capture file")?;
        if bytes.len() as u64 > MAX_BYTES {
            return Err("Capture output exceeds its limit".into());
        }
        let temp = self.path(directory, &format!(".{}.tmp", Uuid::new_v4()))?;
        let result = (|| {
            let mut file = OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(0o600)
                .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
                .open(&temp)
                .map_err(|_| "Cannot create capture file")?;
            file.write_all(&bytes)
                .and_then(|_| file.sync_all())
                .map_err(|_| "Cannot persist capture file")?;
            // link fails if destination exists: no claim or receipt can be overwritten.
            fs::hard_link(&temp, &path).map_err(
                |_| "Capture identity already claimed or unavailable",
            )?;
            fs::remove_file(&temp).map_err(|_| "Cannot finish capture file")?;
            File::open(path.parent().unwrap())
                .and_then(|f| f.sync_all())
                .map_err(|_| "Cannot persist capture directory")?;
            Ok(())
        })();
        let _ = fs::remove_file(temp);
        result.map_err(str::to_owned)
    }

    pub fn status(&self, value: &impl Serialize) -> Result<(), String> {
        let name = format!(".status-{}.json", Uuid::new_v4());
        self.write_new("receipts", &name, value)?;
        let destination = self.root.join("status.json");
        if destination.exists() {
            private(&destination, false)?;
        }
        fs::rename(self.path("receipts", &name)?, destination)
            .map_err(|_| "Cannot publish diagnostic status".to_owned())
    }

    pub fn next(&self) -> Result<Option<(Command, String)>, String> {
        private(&self.root.join("ready"), true)?;
        let mut files = fs::read_dir(self.root.join("ready"))
            .map_err(|_| "Cannot read inbox")?
            .take(128)
            .filter_map(Result::ok)
            .map(|e| e.file_name())
            .collect::<Vec<_>>();
        files.sort();
        for name in files {
            let Some(name) = name.to_str() else {
                continue;
            };
            let Some(id) = name
                .strip_suffix(".json")
                .and_then(|s| Uuid::parse_str(s).ok())
            else {
                continue;
            };
            if self.path("claims", name)?.exists() {
                continue;
            }
            let parsed: Result<(Command, Vec<u8>), String> = (|| {
                let bytes = self.read("ready", name)?;
                let command: Command = serde_json::from_slice(&bytes)
                    .map_err(|_| "Invalid capture command".to_owned())?;
                if command.command_id != id {
                    return Err(
                        "Command filename does not match identity".into()
                    );
                }
                command.validate()?;
                Ok((command, bytes))
            })();
            let (command, bytes) = match parsed {
                Ok(parsed) => parsed,
                Err(reason) => {
                    let rejected = serde_json::json!({"version":2,"command_id":id,"status":"rejected","reason":reason});
                    self.write_new("claims", name, &rejected)?;
                    self.write_new("receipts", name, &rejected)?;
                    continue;
                }
            };
            self.write_new("claims", name, &command)?;
            // A crash after the durable claim is uncertain; never dispatch it again.
            fs::remove_file(self.path("ready", name)?)
                .map_err(|_| "Cannot claim command")?;
            return Ok(Some((command, digest(&bytes))));
        }
        Ok(None)
    }

    pub fn admission(
        &self,
        command: &Command,
        binding: &Binding,
        hash: &str,
    ) -> Result<Admission, String> {
        let bytes =
            self.read("admissions", &format!("{}.json", command.command_id))?;
        let a: Admission = serde_json::from_slice(&bytes)
            .map_err(|_| "Invalid inference admission")?;
        if a.version != 2
            || a.command_id != command.command_id
            || a.scenario != command.scenario
            || a.stage != command.stage
            || Some(a.request_id) != command.action.request_id()
            || a.effective_request_sha256 != hash
            || a.expected_authority != *binding
            || a.capabilities_sha256.len() != 64
            || a.expires_at > chrono::Utc::now() + chrono::Duration::hours(1)
            || a.expires_at <= chrono::Utc::now()
            || a.expires_at < command.expires_at
        {
            return Err("Inference command does not match its admission".into());
        }
        Ok(a)
    }

    pub fn claim_request(
        &self,
        command: &Command,
        hash: &str,
    ) -> Result<(), String> {
        let id = command
            .action
            .request_id()
            .ok_or("Missing inference identity")?;
        self.write_new("requests", &format!("{id}.json"), &serde_json::json!({
            "command_id": command.command_id, "request_id": id, "effective_request_sha256": hash,
            "status": "claimed_before_dispatch; recover by read_operation only"
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;
    fn root() -> tempfile::TempDir {
        let temp = tempfile::tempdir().unwrap();
        fs::set_permissions(temp.path(), fs::Permissions::from_mode(0o700))
            .unwrap();
        temp
    }
    #[test]
    fn claims_survive_restart_and_private_files_reject_links() {
        let root = root();
        let inbox = Inbox::open(root.path().into()).unwrap();
        let command = super::super::tests::command();
        let name = format!("{}.json", command.command_id);
        inbox.write_new("ready", &name, &command).unwrap();
        assert!(inbox.next().unwrap().is_some());
        assert!(inbox.next().unwrap().is_none());
        assert!(Inbox::open(root.path().into()).is_err());
        drop(inbox);
        let inbox = Inbox::open(root.path().into()).unwrap();
        inbox.write_new("ready", &name, &command).unwrap();
        assert!(inbox.next().unwrap().is_none());
        let link = root.path().join("admissions/link.json");
        std::os::unix::fs::symlink(
            root.path().join("claims").join(name),
            &link,
        )
        .unwrap();
        assert!(inbox.read("admissions", "link.json").is_err());
        assert!(inbox.read("admissions", "../driver.lock").is_err());
    }
    #[test]
    fn luna_admission_binds_authority_request_and_capabilities_without_replay()
    {
        use ferrex_core::api::types::semantic_discovery::*;
        let root = root();
        let inbox = Inbox::open(root.path().into()).unwrap();
        let binding = Binding {
            server_url: "http://fixture".into(),
            authority: DiscoveryAuthority {
                owner_id: Uuid::new_v4(),
                server_id: Uuid::new_v4(),
                policy_revision: 1,
                corpus_revision: 2,
            },
            permitted_library_ids: vec![],
        };
        let request = DiscoveryRequest {
            request_id: Uuid::new_v4(),
            prompt: "Dramatic performances in comedy".into(),
            target_count: 12,
            pipeline: DiscoveryPipelineOptions {
                planner_profile: DiscoveryPipelineProfile::Hosted,
                selector_profile: DiscoveryPipelineProfile::Hosted,
                ..Default::default()
            },
            library_ids: vec![],
            filters: Default::default(),
            reference_media_ids: vec![],
            pinned_media_ids: vec![],
            use_watch_history: false,
            language: None,
        };
        let hash = super::super::diagnostics::digest(&request);
        let mut command = super::super::tests::command();
        command.expected_authority = Some(binding.clone());
        command.action = super::super::Action::DispatchPrepared {
            request_id: request.request_id,
            effective_request_sha256: hash.clone(),
        };
        let caps = DiscoveryPipelineCapabilities {
            plan_edit_v1: false,
            version: 2,
            enabled: true,
            profiles: vec![DiscoveryPipelineProfile::Hosted],
            classifier_available: true,
            max_evaluated_candidates: 4096,
            max_requested_count: 10000,
        };
        let admission = Admission {
            version: 2,
            command_id: command.command_id,
            scenario: command.scenario.clone(),
            stage: command.stage.clone(),
            request_id: request.request_id,
            effective_request_sha256: hash.clone(),
            expected_authority: binding.clone(),
            pipeline: request.pipeline,
            capabilities_sha256: super::super::diagnostics::digest(&Some(caps)),
            expires_at: command.expires_at,
        };
        inbox
            .write_new(
                "admissions",
                &format!("{}.json", command.command_id),
                &admission,
            )
            .unwrap();
        assert!(inbox.admission(&command, &binding, &hash).is_ok());
        let mut revoked = binding.clone();
        revoked.authority.policy_revision += 1;
        assert!(inbox.admission(&command, &revoked, &hash).is_err());
        assert!(
            inbox
                .admission(&command, &binding, "changed-input")
                .is_err()
        );
        assert_eq!(
            fs::read_dir(root.path().join("requests")).unwrap().count(),
            0
        );
        inbox.claim_request(&command, &hash).unwrap();
        drop(inbox);
        let inbox = Inbox::open(root.path().into()).unwrap();
        assert!(inbox.claim_request(&command, &hash).is_err());
        command.command_id = Uuid::new_v4();
        assert!(
            inbox.claim_request(&command, &hash).is_err(),
            "a new command UUID cannot reclaim an old request"
        );
    }
}
