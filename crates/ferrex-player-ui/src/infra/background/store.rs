//! Immutable pixel objects and atomic device-local manifests. Rename is a
//! publication point, not proof of durability; reconciliation uses the exact
//! operation and selection identity before reporting a successful Use.
use super::{Budget, Pair, Source};
use ferrex_design::background::{
    self as kernel, MaterialRecipe, StructureRecipe, TransportedSource,
};
use serde::{Deserialize, Serialize};
use std::{
    collections::HashSet,
    fs::{self, File, OpenOptions},
    io::{Read, Write},
    path::{Path, PathBuf},
    sync::Arc,
};
use uuid::Uuid;

const QUOTA: u64 = 64 * 1024 * 1024;
const JSON_LIMIT: u64 = 65536;
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Selection {
    pub schema: u8,
    pub revision: u64,
    pub operation: Uuid,
    pub structure: StructureRecipe,
    pub transported: String,
    pub material: MaterialRecipe,
    pub normal: String,
    pub reduced: String,
}
#[derive(
    Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq,
)]
#[serde(deny_unknown_fields)]
pub struct Hue {
    pub schema: u8,
    pub revision: u64,
    pub turn: u16,
}
#[derive(Debug)]
pub struct Restored {
    pub selection: Option<Selection>,
    pub source: Option<Arc<Source>>,
    pub pair: Option<Arc<Pair>>,
    pub hue: Hue,
    pub pending: Option<Commit>,
}
#[derive(Debug, Clone)]
pub struct Commit {
    pub operation: Uuid,
    pub expected_revision: u64,
    pub source: Arc<Source>,
    pub pair: Arc<Pair>,
}
impl Commit {
    pub fn selection(&self) -> Selection {
        Selection {
            schema: 1,
            revision: self.expected_revision + 1,
            operation: self.operation,
            structure: self.source.pixels.recipe().clone(),
            transported: self.source.pixels.sha256().into(),
            material: self.pair.material.clone(),
            normal: self.pair.normal_sha256.clone(),
            reduced: self.pair.reduced_sha256.clone(),
        }
    }
}
/// Pixels currently displayed when Use is accepted; only the worker retains
/// this snapshot while durably preparing the attempt, not the controller.
#[derive(Debug, Clone)]
pub struct Preview {
    pub source: Arc<Source>,
    pub pair: Arc<Pair>,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Attempt {
    schema: u8,
    finished: bool,
    previous: Selection,
    candidate: Selection,
}
#[derive(Debug, Clone)]
pub enum Publication {
    Committed(Selection),
    NotPublished(String),
    Uncertain(String),
}
#[derive(Debug)]
pub struct Store {
    root: PathBuf,
    budget: Budget,
    #[cfg(any(test, feature = "iced_tester"))]
    pub fault: Option<Fault>,
}
#[cfg(any(test, feature = "iced_tester"))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Fault {
    BeforeRename,
    AfterRename,
    ReconcileSync,
    CrashBeforeRename,
    CrashAfterRename,
}
impl Store {
    pub fn new(root: PathBuf, budget: Budget) -> Self {
        Self {
            root,
            budget,
            #[cfg(any(test, feature = "iced_tester"))]
            fault: None,
        }
    }
    pub fn root(&self) -> &Path {
        &self.root
    }
    fn lock(&self) -> Result<File, String> {
        let objects = self.root.join("objects");
        let mut missing = Vec::new();
        let mut directory = objects.as_path();
        while !directory.exists() {
            missing.push(directory.to_path_buf());
            directory =
                directory.parent().ok_or("Invalid background directory")?;
        }
        fs::create_dir_all(&objects).map_err(err)?;
        for directory in missing.iter().rev() {
            sync_dir(directory)?;
            if let Some(parent) = directory.parent() {
                sync_dir(parent)?;
            }
        }
        let file = OpenOptions::new()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .open(self.root.join("writer.lock"))
            .map_err(err)?;
        #[cfg(unix)]
        {
            use std::os::fd::AsRawFd;
            // SAFETY: flock operates on this live descriptor; closing it releases the lock.
            if unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX) } != 0 {
                return Err(err(std::io::Error::last_os_error()));
            }
        }
        Ok(file)
    }
    fn selection(&self) -> Result<Option<Selection>, String> {
        let record: Option<Selection> =
            read_json(&self.root.join("selection.json"))?;
        if let Some(record) = &record {
            if record.schema != 1
                || record.revision == 0
                || record.revision == u64::MAX
            {
                return Err("This saved background version is unsupported; its files were preserved.".into());
            }
            for hash in [&record.transported, &record.normal, &record.reduced] {
                validate_hash(hash)?;
            }
        }
        Ok(record)
    }
    fn attempt(&self) -> Result<Option<Attempt>, String> {
        let attempt: Option<Attempt> =
            read_json(&self.root.join("publication.json"))?;
        if let Some(a) = &attempt {
            if a.schema != 1
                || a.previous.schema != 1
                || a.candidate.schema != 1
                || a.candidate.operation.is_nil()
                || a.candidate.revision == 0
                || a.candidate.revision == u64::MAX
                || a.previous.revision.checked_add(1)
                    != Some(a.candidate.revision)
            {
                return Err("This pending background version is unsupported; its files were preserved.".into());
            }
            for record in [&a.previous, &a.candidate] {
                for hash in
                    [&record.transported, &record.normal, &record.reduced]
                {
                    validate_hash(hash)?;
                }
            }
        }
        Ok(attempt)
    }
    fn load(
        &self,
        record: &Selection,
    ) -> Result<(Option<Arc<Source>>, Arc<Pair>), String> {
        let pair_lease = self.budget.reserve(2 * kernel::RGBA_BYTES)?;
        let pair = Pair::from_pixels(
            self.read_object(&record.normal)?,
            self.read_object(&record.reduced)?,
            record.material.clone(),
            pair_lease,
        )?;
        let source = if record.structure.validate().is_ok() {
            let lease = self.budget.reserve(kernel::RGBA_BYTES)?;
            match self.read_object(&record.transported) {
                Ok(bytes) => Some(Arc::new(Source {
                    pixels: TransportedSource::restore(
                        record.structure.clone(),
                        bytes,
                        &record.transported,
                    )
                    .map_err(err)?,
                    _lease: lease,
                })),
                Err(_) => None,
            }
        } else {
            None
        };
        Ok((source, pair))
    }
    pub fn restore(&self) -> Result<Restored, String> {
        let _lock = self.lock()?;
        let selection = self.selection()?;
        let hue: Hue = read_json(&self.root.join("appearance.json"))?
            .unwrap_or(Hue {
                schema: 1,
                ..Hue::default()
            });
        if hue.schema != 1 || hue.revision == u64::MAX {
            return Err("This appearance preference version is unsupported; its files were preserved.".into());
        }
        if let Some(attempt) = self.attempt()?.filter(|a| !a.finished) {
            // Reading is not permission to finalize a previously uncertain Use.
            // Restore the displayed pattern and exact original attempt; only
            // explicit Try again can check/finalize it. Hue is read separately.
            for record in [&attempt.previous, &attempt.candidate] {
                record.structure.validate().map_err(err)?;
                record.material.validate().map_err(err)?;
            }
            let (source, pair) = self.load(&attempt.previous)?;
            let (candidate_source, candidate_pair) =
                self.load(&attempt.candidate)?;
            let candidate_source = candidate_source.ok_or("Pending background source is unavailable; its files were preserved")?;
            if source.is_none() {
                return Err("Previous background source is unavailable; its files were preserved".into());
            }
            return Ok(Restored {
                selection: Some(attempt.previous),
                source,
                pair: Some(pair),
                hue,
                pending: Some(Commit {
                    operation: attempt.candidate.operation,
                    expected_revision: attempt.candidate.revision - 1,
                    source: candidate_source,
                    pair: candidate_pair,
                }),
            });
        }
        let Some(record) = selection else {
            return Ok(Restored {
                selection: None,
                source: None,
                pair: None,
                hue,
                pending: None,
            });
        };
        let (source, pair) = self.load(&record)?;
        Ok(Restored {
            selection: Some(record),
            source,
            pair: Some(pair),
            hue,
            pending: None,
        })
    }
    fn read_object(&self, hash: &str) -> Result<Vec<u8>, String> {
        validate_hash(hash)?;
        let path = self.root.join("objects").join(format!("{hash}.rgba"));
        let metadata = fs::metadata(&path).map_err(err)?;
        if metadata.len() != kernel::RGBA_BYTES as u64 {
            return Err("Background object has invalid length".into());
        }
        let mut file = File::open(path).map_err(err)?;
        let mut bytes = Vec::new();
        bytes.try_reserve_exact(kernel::RGBA_BYTES).map_err(err)?;
        bytes.resize(kernel::RGBA_BYTES, 0);
        file.read_exact(&mut bytes).map_err(err)?;
        if file.read(&mut [0u8; 1]).map_err(err)? != 0 {
            return Err("Background object has invalid length".into());
        }
        if kernel::sha256(&bytes) != hash
            || bytes.chunks_exact(4).any(|p| p[3] != 255)
        {
            return Err("Background object digest mismatch".into());
        }
        Ok(bytes)
    }
    pub fn save_hue(&self, hue: Hue) -> Result<(), String> {
        let _lock = self.lock()?;
        let saved: Option<Hue> = read_json(&self.root.join("appearance.json"))?;
        if let Some(saved) = saved {
            if saved.schema != 1
                || saved.revision > hue.revision
                || (saved.revision == hue.revision && saved.turn != hue.turn)
            {
                return Err("Background color changed in another window. Restart the player.".into());
            }
        }
        self.preflight(65536)?;
        self.publish_json("appearance.json", &hue)
            .map_err(|(_, e)| e)
    }
    #[cfg(test)]
    pub fn commit(&self, intent: &Commit) -> Publication {
        self.commit_preview(
            intent,
            &Preview {
                source: intent.source.clone(),
                pair: intent.pair.clone(),
            },
        )
    }
    fn finish_attempt(&self, operation: Uuid) -> Result<(), String> {
        if let Some(mut attempt) = self.attempt()? {
            if attempt.candidate.operation == operation && !attempt.finished {
                attempt.finished = true;
                self.preflight(JSON_LIMIT)?;
                self.publish_json("publication.json", &attempt)
                    .map_err(|(_, e)| e)?;
            }
        }
        Ok(())
    }
    pub fn commit_preview(
        &self,
        intent: &Commit,
        preview: &Preview,
    ) -> Publication {
        // A failure to read/lock during an already held attempt cannot establish
        // non-publication. A newly generated UUID has no previous delivery.
        let held = match self.attempt() {
            Ok(a) => a.is_some_and(|a| {
                !a.finished && a.candidate.operation == intent.operation
            }),
            Err(_) => true,
        };
        let run = || -> Result<Selection, (bool, String)> {
            let _lock = self.lock().map_err(|e| (held, e))?;
            let attempt = self.attempt().map_err(|e| (held, e))?;
            let desired = intent.selection();
            if let Some(a) = &attempt {
                if !a.finished && a.candidate != desired {
                    return Err((true, "Another saved result needs checking. Restart the player.".into()));
                }
            }
            let current = self.selection().map_err(|e| (held, e))?;
            if let Some(current) = &current {
                if current.operation == desired.operation {
                    if current.revision != desired.revision
                        || current.structure != desired.structure
                        || current.transported != desired.transported
                    {
                        return Err((
                            true,
                            "Saved operation identity mismatch".into(),
                        ));
                    }
                    self.sync_reconcile().map_err(|e| (true, e))?;
                    self.finish_attempt(intent.operation)
                        .map_err(|e| (true, e))?;
                    self.collect(current);
                    return Ok(current.clone());
                }
                if current.structure.validate().is_err()
                    || current.material.validate().is_err()
                {
                    return Err((held, "Saved background version is unsupported; its files were preserved.".into()));
                }
            }
            if current.as_ref().map_or(0, |r| r.revision)
                != intent.expected_revision
            {
                return Err((
                    held,
                    "Background changed in another window. Restart the player."
                        .into(),
                ));
            }
            if attempt.as_ref().is_none_or(|a| a.finished) {
                let previous = Selection {
                    schema: 1,
                    revision: intent.expected_revision,
                    operation: current
                        .as_ref()
                        .map_or(Uuid::nil(), |r| r.operation),
                    structure: preview.source.pixels.recipe().clone(),
                    transported: preview.source.pixels.sha256().into(),
                    material: preview.pair.material.clone(),
                    normal: preview.pair.normal_sha256.clone(),
                    reduced: preview.pair.reduced_sha256.clone(),
                };
                if current.as_ref().is_some_and(|r| {
                    r.structure != previous.structure
                        || r.transported != previous.transported
                }) {
                    return Err((false, "Displayed background no longer matches the saved selection".into()));
                }
                self.preflight_records(&[&previous, &desired], 3 * JSON_LIMIT)
                    .map_err(|e| (false, e))?;
                self.write_record(&previous, &preview.source, &preview.pair)
                    .map_err(|e| (false, e))?;
                self.write_record(&desired, &intent.source, &intent.pair)
                    .map_err(|e| (false, e))?;
                sync_dir(&self.root.join("objects")).map_err(|e| (false, e))?;
                // This durable record precedes the selection publication point.
                self.publish_json(
                    "publication.json",
                    &Attempt {
                        schema: 1,
                        finished: false,
                        previous,
                        candidate: desired.clone(),
                    },
                )
                .map_err(|(_, e)| (false, e))?;
            }
            self.publish_json("selection.json", &desired)
                .map_err(|(published, e)| (published || held, e))?;
            self.finish_attempt(intent.operation)
                .map_err(|e| (true, e))?;
            self.collect(&desired);
            Ok(desired)
        };
        match run() {
            Ok(record) => Publication::Committed(record),
            Err((false, error)) => {
                // Mark a prepared but proven unsubmitted attempt terminal before
                // enabling Cancel, so restart cannot resurrect discarded work.
                let abandoned = (|| match self.attempt()? {
                    Some(a)
                        if !a.finished
                            && a.candidate.operation == intent.operation =>
                    {
                        let _lock = self.lock()?;
                        self.finish_attempt(intent.operation)
                    }
                    _ => Ok(()),
                })();
                if abandoned.is_ok() {
                    Publication::NotPublished(error)
                } else {
                    Publication::Uncertain(error)
                }
            }
            Err((true, error)) => {
                let reconciled = (|| {
                    let _lock = self.lock()?;
                    let record = self
                        .selection()?
                        .ok_or("Saved operation needs checking")?;
                    let desired = intent.selection();
                    if record.operation != desired.operation
                        || record.revision != desired.revision
                        || record.structure != desired.structure
                        || record.transported != desired.transported
                    {
                        return Err(
                            "Saved operation needs checking".to_string()
                        );
                    }
                    self.sync_reconcile()?;
                    self.finish_attempt(intent.operation)?;
                    self.collect(&record);
                    Ok(record)
                })();
                match reconciled {
                    Ok(record) => Publication::Committed(record),
                    Err(_) => Publication::Uncertain(error),
                }
            }
        }
    }
    fn write_record(
        &self,
        record: &Selection,
        source: &Source,
        pair: &Pair,
    ) -> Result<(), String> {
        self.write_object(&record.transported, source.pixels.rgba())?;
        self.write_object(&record.normal, Pair::bytes(&pair.normal)?)?;
        self.write_object(&record.reduced, Pair::bytes(&pair.reduced)?)
    }
    pub fn cache(
        &self,
        revision: u64,
        source: &Source,
        pair: &Pair,
    ) -> Result<(), String> {
        let _lock = self.lock()?;
        let Some(mut current) = self.selection()? else {
            return Ok(());
        };
        if current.revision != revision
            || current.transported != source.pixels.sha256()
        {
            return Ok(());
        }
        if current.structure.validate().is_err()
            || current.material.validate().is_err()
        {
            return Err("Saved background version is unsupported".into());
        }
        current.material = pair.material.clone();
        current.normal = pair.normal_sha256.clone();
        current.reduced = pair.reduced_sha256.clone();
        self.preflight_objects(&current)?;
        self.write_object(&current.normal, Pair::bytes(&pair.normal)?)?;
        self.write_object(&current.reduced, Pair::bytes(&pair.reduced)?)?;
        sync_dir(&self.root.join("objects"))?;
        self.publish_json("selection.json", &current)
            .map_err(|(_, e)| e)?;
        self.collect(&current);
        Ok(())
    }
    fn sync_reconcile(&self) -> Result<(), String> {
        #[cfg(any(test, feature = "iced_tester"))]
        if self.fault == Some(Fault::ReconcileSync) {
            return Err("injected reconciliation sync failure".into());
        }
        sync_dir(&self.root)
    }
    fn publish_json(
        &self,
        name: &str,
        value: &impl Serialize,
    ) -> Result<(), (bool, String)> {
        let temp = self.root.join(format!(".{}.tmp", Uuid::new_v4()));
        let result = (|| {
            let bytes =
                serde_json::to_vec(value).map_err(|e| (false, err(e)))?;
            if bytes.len() > JSON_LIMIT as usize {
                return Err((false, "Background manifest is too large".into()));
            }
            let mut file = OpenOptions::new()
                .create_new(true)
                .write(true)
                .open(&temp)
                .map_err(|e| (false, err(e)))?;
            file.write_all(&bytes)
                .and_then(|_| file.sync_all())
                .map_err(|e| (false, err(e)))?;
            #[cfg(any(test, feature = "iced_tester"))]
            if name == "selection.json"
                && self.fault == Some(Fault::BeforeRename)
            {
                return Err((false, "injected pre-publication failure".into()));
            }
            #[cfg(any(test, feature = "iced_tester"))]
            if name == "selection.json"
                && self.fault == Some(Fault::CrashBeforeRename)
            {
                std::process::exit(85);
            }
            fs::rename(&temp, self.root.join(name))
                .map_err(|e| (false, err(e)))?;
            #[cfg(any(test, feature = "iced_tester"))]
            if name == "selection.json"
                && self.fault == Some(Fault::CrashAfterRename)
            {
                std::process::exit(86);
            }
            #[cfg(any(test, feature = "iced_tester"))]
            if name == "selection.json"
                && matches!(
                    self.fault,
                    Some(Fault::AfterRename | Fault::ReconcileSync)
                )
            {
                return Err((true, "injected directory sync failure".into()));
            }
            sync_dir(&self.root).map_err(|e| (true, e))
        })();
        let _ = fs::remove_file(temp);
        result
    }
    fn write_object(&self, hash: &str, bytes: &[u8]) -> Result<(), String> {
        validate_hash(hash)?;
        if bytes.len() != kernel::RGBA_BYTES || kernel::sha256(bytes) != hash {
            return Err("Invalid object write".into());
        }
        let final_path = self.root.join("objects").join(format!("{hash}.rgba"));
        if final_path.exists() {
            // Stream validation avoids a second full-size allocation.
            use sha2::{Digest, Sha256};
            let mut file = File::open(&final_path).map_err(err)?;
            if file.metadata().map_err(err)?.len() != kernel::RGBA_BYTES as u64
            {
                return Err("Existing background object is corrupt".into());
            }
            let mut digest = Sha256::new();
            let mut buffer = [0u8; 16384];
            loop {
                let count = file.read(&mut buffer).map_err(err)?;
                if count == 0 {
                    break;
                }
                digest.update(&buffer[..count]);
            }
            if format!("{:x}", digest.finalize()) != hash {
                return Err("Existing background object is corrupt".into());
            }
            return Ok(());
        }
        let temp = self
            .root
            .join("objects")
            .join(format!(".{}.tmp", Uuid::new_v4()));
        let result = (|| {
            let mut file = OpenOptions::new()
                .create_new(true)
                .write(true)
                .open(&temp)
                .map_err(err)?;
            file.write_all(bytes)
                .and_then(|_| file.sync_all())
                .map_err(err)?;
            fs::rename(&temp, final_path).map_err(err)
        })();
        let _ = fs::remove_file(temp);
        result
    }
    fn preflight_objects(&self, record: &Selection) -> Result<(), String> {
        self.preflight_records(&[record], JSON_LIMIT)
    }
    fn preflight_records(
        &self,
        records: &[&Selection],
        staging: u64,
    ) -> Result<(), String> {
        let hashes: HashSet<_> = records
            .iter()
            .flat_map(|r| [&r.transported, &r.normal, &r.reduced])
            .collect();
        let missing = hashes
            .iter()
            .filter(|h| {
                !self.root.join("objects").join(format!("{h}.rgba")).exists()
            })
            .count();
        self.preflight(missing as u64 * kernel::RGBA_BYTES as u64 + staging)
    }
    fn preflight(&self, needed: u64) -> Result<(), String> {
        let total = |directory: &Path| -> Result<u64, String> {
            fs::read_dir(directory).map_err(err)?.try_fold(
                0u64,
                |sum, entry| {
                    let metadata =
                        entry.map_err(err)?.metadata().map_err(err)?;
                    Ok(sum.saturating_add(if metadata.is_file() {
                        metadata.len()
                    } else {
                        0
                    }))
                },
            )
        };
        let used = total(&self.root.join("objects"))?
            .saturating_add(total(&self.root)?);
        if used.saturating_add(needed) > QUOTA {
            return Err("Not enough background cache space. The current background was preserved.".into());
        }
        #[cfg(unix)]
        {
            use std::{ffi::CString, os::unix::ffi::OsStrExt};
            let path =
                CString::new(self.root.as_os_str().as_bytes()).map_err(err)?;
            let mut stats = std::mem::MaybeUninit::<libc::statvfs>::uninit();
            // SAFETY: valid path and writable output; inspected only on success.
            if unsafe { libc::statvfs(path.as_ptr(), stats.as_mut_ptr()) } != 0
            {
                return Err(err(std::io::Error::last_os_error()));
            }
            let stats = unsafe { stats.assume_init() };
            if (stats.f_bavail as u64).saturating_mul(stats.f_frsize as u64)
                < needed + 1024 * 1024
            {
                return Err("Not enough disk space. The current background was preserved.".into());
            }
        }
        Ok(())
    }
    fn collect(&self, record: &Selection) {
        let mut keep: HashSet<String> =
            [&record.transported, &record.normal, &record.reduced]
                .into_iter()
                .cloned()
                .collect();
        match self.attempt() {
            Ok(Some(a)) if !a.finished => {
                for r in [&a.previous, &a.candidate] {
                    keep.extend([
                        r.transported.clone(),
                        r.normal.clone(),
                        r.reduced.clone(),
                    ]);
                }
            }
            Err(_) => return, // Preserve dependencies of an unreadable version.
            _ => {}
        }
        let Ok(entries) = fs::read_dir(self.root.join("objects")) else {
            return;
        };
        for entry in entries.flatten() {
            let name = entry.file_name();
            let Some(name) = name.to_str() else {
                continue;
            };
            let Some(hash) = name.strip_suffix(".rgba") else {
                continue;
            };
            if validate_hash(hash).is_ok() && !keep.contains(hash) {
                let _ = fs::remove_file(entry.path());
            }
        }
    }
}
fn validate_hash(hash: &str) -> Result<(), String> {
    if hash.len() != 64
        || !hash
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    {
        Err("Invalid background digest".into())
    } else {
        Ok(())
    }
}
fn read_json<T: for<'de> Deserialize<'de>>(
    path: &Path,
) -> Result<Option<T>, String> {
    let file = match File::open(path) {
        Ok(file) => file,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(err(e)),
    };
    if file.metadata().map_err(err)?.len() > JSON_LIMIT {
        return Err("Background manifest is too large".into());
    }
    serde_json::from_reader(file.take(JSON_LIMIT + 1))
        .map(Some)
        .map_err(err)
}
fn sync_dir(path: &Path) -> Result<(), String> {
    File::open(path).and_then(|f| f.sync_all()).map_err(err)
}
fn err(error: impl std::fmt::Display) -> String {
    error.to_string()
}
