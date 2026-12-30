//! Open only regular files below a previously canonicalized library root.
//! Consumers use the opened descriptor. An asset row alone cannot serve a
//! replacement at an old pathname.
use std::{
    io,
    path::{Component, Path},
    time::UNIX_EPOCH,
};
use tokio::fs::{self, File};

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Observation {
    pub byte_len: i64,
    pub modified_ns: i64,
    pub file_key: Option<String>,
}

impl Observation {
    fn from_meta(meta: &std::fs::Metadata) -> io::Result<Self> {
        if !meta.is_file() {
            return Err(unsafe_path());
        }
        #[cfg(unix)]
        let file_key = {
            use std::os::unix::fs::MetadataExt;
            (meta.ino() != 0).then(|| format!("{}:{}", meta.dev(), meta.ino()))
        };
        #[cfg(not(unix))]
        let file_key = None;
        let signed = match meta.modified()?.duration_since(UNIX_EPOCH) {
            Ok(duration) => duration.as_nanos() as i128,
            Err(error) => -(error.duration().as_nanos() as i128),
        };
        Ok(Self {
            byte_len: i64::try_from(meta.len()).map_err(|_| unsafe_path())?,
            modified_ns: i64::try_from(signed).map_err(|_| unsafe_path())?,
            file_key,
        })
    }
}

fn unsafe_path() -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidData,
        "invalid catalog path or changed file",
    )
}

pub fn safe_relative(path: &Path) -> bool {
    path.to_str().is_some_and(|s| {
        !s.is_empty()
            && !s.contains(['\\', '\0'])
            && s.split('/')
                .all(|segment| !matches!(segment, "" | "." | ".."))
    }) && path
        .components()
        .all(|part| matches!(part, Component::Normal(_)))
}

pub async fn observe(root: &Path, relative: &Path) -> io::Result<Observation> {
    if !root.is_absolute() || !safe_relative(relative) {
        return Err(unsafe_path());
    }
    let path = root.join(relative);
    let meta = fs::symlink_metadata(&path).await?;
    if fs::canonicalize(&path).await? != path {
        return Err(unsafe_path());
    }
    Observation::from_meta(&meta)
}

pub async fn open_checked(
    root: &Path,
    relative: &Path,
    expected: &Observation,
) -> io::Result<File> {
    if &observe(root, relative).await? != expected {
        return Err(unsafe_path());
    }
    let file = File::open(root.join(relative)).await?;
    if &Observation::from_meta(&file.metadata().await?)? != expected
        || &observe(root, relative).await? != expected
    {
        return Err(unsafe_path());
    }
    Ok(file)
}

#[cfg(feature = "scan-runtime")]
pub(crate) async fn read_bounded(
    root: &Path,
    relative: &Path,
    cap: usize,
) -> io::Result<Option<Vec<u8>>> {
    use tokio::io::AsyncReadExt;
    let stamp = match observe(root, relative).await {
        Ok(stamp) => stamp,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            return Ok(None);
        }
        Err(error) => return Err(error),
    };
    let size = usize::try_from(stamp.byte_len).map_err(|_| unsafe_path())?;
    if size > cap {
        return Err(unsafe_path());
    }
    let mut file = open_checked(root, relative, &stamp)
        .await?
        .take(cap as u64 + 1);
    let mut bytes = Vec::with_capacity(size);
    file.read_to_end(&mut bytes).await?;
    if bytes.len() != size || observe(root, relative).await? != stamp {
        return Err(unsafe_path());
    }
    Ok(Some(bytes))
}

/// Normalize a configured library address before checking for an overlapping
/// audience. Keep absent mount points usable by resolving the closest
/// existing ancestor. A dangling link or ambiguous parent traversal fails.
pub async fn resolve_configured_root(
    path: &Path,
) -> io::Result<std::path::PathBuf> {
    if path.as_os_str().is_empty()
        || path.components().any(|c| matches!(c, Component::ParentDir))
    {
        return Err(unsafe_path());
    }
    let absolute = std::path::absolute(path)?;
    for ancestor in absolute.ancestors() {
        match fs::symlink_metadata(ancestor).await {
            Ok(_) => {
                let resolved = fs::canonicalize(ancestor).await?;
                if !fs::metadata(&resolved).await?.is_dir() {
                    return Err(unsafe_path());
                }
                let suffix = absolute
                    .strip_prefix(ancestor)
                    .map_err(|_| unsafe_path())?;
                return if suffix.as_os_str().is_empty() {
                    Ok(resolved)
                } else {
                    Ok(resolved.join(suffix))
                };
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
            Err(e) => return Err(e),
        }
    }
    Err(unsafe_path())
}
