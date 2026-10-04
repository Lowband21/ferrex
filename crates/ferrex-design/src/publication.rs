//! Immutable revision snapshots, switched through a single atomic pointer.
use crate::*;
use std::{
    fs::OpenOptions,
    io::Write,
    path::PathBuf,
    sync::atomic::{AtomicU64, Ordering},
};

static TEMP_ID: AtomicU64 = AtomicU64::new(0);
fn nonce() -> String {
    format!(
        "{}-{}",
        std::process::id(),
        TEMP_ID.fetch_add(1, Ordering::Relaxed)
    )
}
fn json<T: Serialize>(value: &T) -> Result<Vec<u8>> {
    let mut bytes = serde_json::to_vec_pretty(value)?;
    bytes.push(b'\n');
    Ok(bytes)
}
fn write_new(path: &Path, bytes: &[u8]) -> Result<()> {
    let mut file =
        OpenOptions::new().create_new(true).write(true).open(path)?;
    file.write_all(bytes)?;
    file.sync_all()?;
    Ok(())
}

/// Export a validated artifact without exposing a partially written file.
pub fn write_json_atomic<T: Serialize>(
    path: impl AsRef<Path>,
    value: &T,
) -> Result<()> {
    let bytes = json(value)?;
    let path = path.as_ref();
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    fs::create_dir_all(parent)?;
    let temporary = parent.join(format!(".design-export-{}.json", nonce()));
    let result = (|| {
        write_new(&temporary, &bytes)?;
        fs::rename(&temporary, path)?;
        Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_file(&temporary);
    }
    result
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct CurrentDesign {
    pub schema_version: u32,
    pub revision: String,
    pub snapshot: String,
}
impl CurrentDesign {
    pub fn load(preview_dir: impl AsRef<Path>) -> Result<Self> {
        let pointer: Self = read(preview_dir.as_ref().join("current.json"))?;
        schema(pointer.schema_version)?;
        identifier(&pointer.revision, "current revision")?;
        require(
            pointer.snapshot == format!("snapshots/{}", pointer.revision),
            "current.snapshot must match snapshots/<revision>; arbitrary paths are not allowed",
        )?;
        Ok(pointer)
    }
}

#[derive(Debug, Clone)]
pub struct PublishedDesign {
    /// Validated source, including tokens for other platforms and descriptions.
    pub source_bundle: DesignBundle,
    pub bundle: ResolvedDesignBundle,
    pub manifest: DesignManifest,
    pub stories: Vec<StoryContract>,
}
impl PublishedDesign {
    pub fn load(
        preview_dir: impl AsRef<Path>,
        platform: Platform,
    ) -> Result<Self> {
        let pointer = CurrentDesign::load(&preview_dir)?;
        let snapshot = preview_dir.as_ref().join(&pointer.snapshot);
        let source = DesignBundle::load(snapshot.join("bundle.json"))?;
        let manifest = DesignManifest::load(snapshot.join("manifest.json"))?;
        let stories: Vec<StoryContract> = read(snapshot.join("stories.json"))?;
        manifest.validate(&source, &stories)?;
        let bundle = ResolvedDesignBundle::load(
            snapshot.join(format!("{}.json", platform.as_str())),
        )?;
        bundle.expect_revision(&pointer.revision)?;
        require(
            bundle.platform == platform,
            "published bundle platform does not match requested platform",
        )?;
        require(
            bundle == source.resolve(platform)?,
            "resolved snapshot does not match its source bundle; republish the revision",
        )?;
        Ok(Self {
            source_bundle: source,
            bundle,
            manifest,
            stories,
        })
    }
}

struct PublicationLock(PathBuf);
impl Drop for PublicationLock {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

/// Validate the entire package before any publication. Revisions are immutable;
/// retrying identical content is safe, but different content needs a new revision.
/// A rejected package never advances `current.json`.
pub fn publish(
    preview_dir: impl AsRef<Path>,
    bundle: &DesignBundle,
    manifest: &DesignManifest,
    stories: &[StoryContract],
) -> Result<CurrentDesign> {
    bundle.validate()?;
    manifest.validate(bundle, stories)?;
    let mut outputs = BTreeMap::from([
        ("bundle.json".to_owned(), json(bundle)?),
        ("manifest.json".to_owned(), json(manifest)?),
        ("stories.json".to_owned(), json(&stories)?),
    ]);
    for platform in Platform::ALL {
        outputs.insert(
            format!("{}.json", platform.as_str()),
            json(&bundle.resolve(platform)?)?,
        );
    }
    let preview_dir = preview_dir.as_ref();
    fs::create_dir_all(preview_dir.join("snapshots"))?;
    let lock_path = preview_dir.join(".publish.lock");
    write_new(&lock_path, format!("pid={}\n", std::process::id()).as_bytes()).map_err(|e| DesignError(format!("cannot acquire publication lock {}: {e}; another publisher may be active (remove a stale lock only after checking its PID)", lock_path.display())))?;
    let _lock = PublicationLock(lock_path);
    let snapshot_name = format!("snapshots/{}", bundle.revision);
    let destination = preview_dir.join(&snapshot_name);
    if destination.exists() {
        for (name, bytes) in &outputs {
            require(
                fs::read(destination.join(name)).ok().as_ref() == Some(bytes),
                format!(
                    "revision '{}' already contains different data; choose a new revision",
                    bundle.revision
                ),
            )?;
        }
    } else {
        let staging = preview_dir.join(format!(".staging-{}", nonce()));
        fs::create_dir(&staging)?;
        let result: Result<()> = (|| {
            for (name, bytes) in &outputs {
                write_new(&staging.join(name), bytes)?;
            }
            fs::rename(&staging, &destination)?;
            Ok(())
        })();
        if result.is_err() {
            let _ = fs::remove_dir_all(&staging);
        }
        result?;
    }
    let current = CurrentDesign {
        schema_version: SCHEMA_VERSION,
        revision: bundle.revision.clone(),
        snapshot: snapshot_name,
    };
    write_json_atomic(preview_dir.join("current.json"), &current)?;
    Ok(current)
}
