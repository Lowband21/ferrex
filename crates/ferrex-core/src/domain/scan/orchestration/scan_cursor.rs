//! Scan cursor tracking for incremental filesystem scanning.
//!
//! Scan cursors enable efficient incremental scanning by storing a hash of the
//! directory listing and metadata. When re-scanning, we can quickly determine
//! if a folder has changed by comparing hashes.

use std::collections::HashSet;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::path::Path;
use std::path::PathBuf;

use chrono::{DateTime, Utc};
use normpath::PathExt;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use sqlx::PgConnection;
use unicode_normalization::UnicodeNormalization;

use crate::error::Result;
use crate::types::ids::LibraryId;

/// Unique identifier for a scan cursor.
#[derive(
    Clone, Debug, Hash, Eq, PartialEq, PartialOrd, Ord, Serialize, Deserialize,
)]
pub struct ScanCursorId {
    pub library_id: LibraryId,
    pub path_hash: u64,
}

impl ScanCursorId {
    pub fn new(library_id: LibraryId, paths: &Vec<PathBuf>) -> Self {
        let mut hasher = DefaultHasher::new();
        paths.hash(&mut hasher);
        Self {
            library_id,
            path_hash: hasher.finish(),
        }
    }
}

/// Persistent scan cursor that tracks folder state.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ScanCursor {
    pub id: ScanCursorId,
    pub folder_path_norm: String,
    pub listing_hash: String,
    pub entry_count: usize,
    pub last_scan_at: DateTime<Utc>,
    pub last_modified_at: Option<DateTime<Utc>>,
    pub device_id: Option<String>,
}

/// Entry in a directory listing for hash computation.
#[derive(Clone, Debug, Eq, PartialEq, Ord, PartialOrd)]
pub struct ListingEntry {
    pub name: String,
    pub is_dir: bool,
    pub size: u64,
    pub modified_ms: i64,
}

impl ListingEntry {
    pub fn hash_input(&self) -> String {
        format!(
            "{}:{}:{}:{}",
            self.name,
            if self.is_dir { "d" } else { "f" },
            self.size,
            self.modified_ms
        )
    }
}

/// Compute a deterministic hash of a directory listing.
pub fn compute_listing_hash(entries: &[ListingEntry]) -> String {
    let mut sorted = entries.to_vec();
    sorted.sort();

    let mut hasher = Sha256::new();
    for entry in &sorted {
        hasher.update(entry.hash_input().as_bytes());
        hasher.update(b"\n");
    }

    format!("{:x}", hasher.finalize())
}

/// Result of comparing a new listing against a stored cursor.
#[derive(Debug)]
pub enum CursorDiff {
    /// No cursor exists, this is the first scan
    NoCursor,
    /// Cursor exists and listing hasn't changed
    Unchanged,
    /// Cursor exists but listing has changed
    Changed {
        old_hash: String,
        new_hash: String,
        added_count: usize,
        removed_count: usize,
    },
}

impl CursorDiff {
    pub fn requires_scan(&self) -> bool {
        !matches!(self, CursorDiff::Unchanged)
    }
}

/// Compare new listing against stored cursor.
pub fn diff_cursor(
    cursor: Option<&ScanCursor>,
    entries: &[ListingEntry],
) -> CursorDiff {
    let new_hash = compute_listing_hash(entries);

    match cursor {
        None => CursorDiff::NoCursor,
        Some(cursor) if cursor.listing_hash == new_hash => {
            CursorDiff::Unchanged
        }
        Some(cursor) => {
            // Simple count-based diff for now
            let old_count = cursor.entry_count;
            let new_count = entries.len();

            CursorDiff::Changed {
                old_hash: cursor.listing_hash.clone(),
                new_hash,
                added_count: new_count.saturating_sub(old_count),
                removed_count: old_count.saturating_sub(new_count),
            }
        }
    }
}

/// Normalize path for consistent cursor keys.
pub fn normalize_path(path: &Path) -> Result<String> {
    match path.normalize() {
        Ok(normalized) => {
            Ok(normalized.as_path().to_string_lossy().to_string())
        }
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            Ok(normalize_path_lexically(path).to_string_lossy().to_string())
        }
        Err(err) => Err(err.into()),
    }
}

/// Writes `path`, which lies below `folder`, as it is on the disk. A name with
/// an accent can be written in two ways that look the same, and some machines
/// write the other one.
pub fn as_it_lies(folder: &Path, path: &Path) -> PathBuf {
    if path.to_string_lossy().is_ascii() || folder.join(path).exists() {
        return path.to_path_buf();
    }
    let mut found = PathBuf::new();
    for name in path {
        let text = name.to_string_lossy();
        let ways = [text.nfc().collect::<String>(), text.nfd().collect()];
        let around = folder.join(&found);
        let mut there = ways.iter().filter(|way| around.join(way).exists());
        match there.next() {
            Some(way) => found.push(way),
            None => found.push(name),
        }
    }
    found
}

pub(in crate::domain::scan) fn normalize_path_lexically(
    path: &Path,
) -> std::path::PathBuf {
    use std::path::{Component, PathBuf};

    let mut out = PathBuf::new();
    let mut anchored = false;

    for component in path.components() {
        match component {
            Component::Prefix(_) | Component::RootDir => {
                anchored = true;
                out.push(component.as_os_str());
            }
            Component::CurDir => {}
            Component::ParentDir => {
                if !out.pop() && !anchored {
                    out.push(component.as_os_str());
                }
            }
            Component::Normal(_) => out.push(component.as_os_str()),
        }
    }

    out
}

/// Repository trait for persisting scan cursors.
#[async_trait::async_trait]
pub trait ScanCursorRepository: Send + Sync {
    /// Get cursor for a specific folder.
    async fn get(&self, id: &ScanCursorId) -> Result<Option<ScanCursor>>;

    /// Get all cursors for a library.
    async fn list_by_library(
        &self,
        library_id: LibraryId,
    ) -> Result<Vec<ScanCursor>>;

    /// Store or update a cursor.
    async fn upsert(&self, cursor: ScanCursor) -> Result<()>;

    /// Delete cursors for a library.
    async fn delete_by_library(&self, library_id: LibraryId) -> Result<usize>;

    /// Delete cursors whose folder path is the prefix itself or beneath it.
    async fn delete_by_path_prefixes(
        &self,
        _library_id: LibraryId,
        _prefixes: Vec<String>,
    ) -> Result<usize> {
        Ok(0)
    }

    /// Get cursors that haven't been scanned recently.
    async fn list_stale(
        &self,
        library_id: LibraryId,
        older_than: DateTime<Utc>,
    ) -> Result<Vec<ScanCursor>>;
}

/// Has the next scan read these folders again, even if they are as it
/// remembers them. Whoever also changes files does that first, so that no two
/// transactions wait for each other.
pub(crate) async fn list_again<'a>(
    connection: &mut PgConnection,
    library_id: LibraryId,
    folders: impl IntoIterator<Item = &'a Path>,
) -> Result<()> {
    let folders: HashSet<i64> = folders
        .into_iter()
        .map(|folder| ScanCursorId::new(library_id, &vec![folder.into()]))
        .map(|cursor| cursor.path_hash as i64)
        .collect();
    if !folders.is_empty() {
        let folders: Vec<i64> = folders.into_iter().collect();
        sqlx::query!(
            r#"
            WITH folders AS (
                SELECT path_hash
                FROM scan_cursors
                WHERE library_id = $1
                  AND path_hash = ANY($2)
                  AND listing_hash <> ''
                ORDER BY path_hash
                FOR UPDATE
            )
            UPDATE scan_cursors AS cursor
            SET listing_hash = ''
            FROM folders
            WHERE cursor.library_id = $1
              AND cursor.path_hash = folders.path_hash
            "#,
            library_id.to_uuid(),
            &folders,
        )
        .execute(connection)
        .await?;
    }
    Ok(())
}

// A Mac finds a name in either spelling by itself.
#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;

    #[test]
    fn a_name_is_found_in_the_other_spelling() {
        let folder = tempfile::tempdir().unwrap();
        let folder = folder.path();
        let (one_letter, two) = ("Am\u{e9}lie", "Ame\u{301}lie");
        std::fs::create_dir(folder.join(two)).unwrap();

        for name in [one_letter, two] {
            let found = as_it_lies(folder, &Path::new(name).join("new.mkv"));
            assert_eq!(found, Path::new(two).join("new.mkv"));
        }
        // What is not there stays as it is.
        let new = Path::new("Caf\u{e9}");
        assert_eq!(as_it_lies(folder, new), new);
    }
}
