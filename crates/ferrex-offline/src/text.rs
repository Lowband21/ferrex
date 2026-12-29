//! A companion file is scoped to the same permit and exact video as its
//! blocks. Keep text encrypted with the existing disk record format. The
//! plain data and language labels never enter directory or file names.
use super::*;

const MAX_TRACKS: usize = 24;
const MAX_TEXT: usize = 4 << 20;
const MAX_SET: usize = 12 << 20;

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CatalogSavedSubtitle {
    pub id: String,
    pub format: String,
    pub language: Option<String>,
    pub title: Option<String>,
    pub preferred: bool,
    pub forced: bool,
    pub commentary: bool,
    pub sdh: bool,
    pub contents: String,
}

impl std::fmt::Debug for CatalogSavedSubtitle {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CatalogSavedSubtitle")
            .finish_non_exhaustive()
    }
}

#[derive(Serialize, Deserialize)]
struct Package {
    permit: String,
    files: Vec<CatalogSavedSubtitle>,
}

fn valid(files: &[CatalogSavedSubtitle]) -> bool {
    if files.len() > MAX_TRACKS {
        return false;
    }
    let mut keys = std::collections::HashSet::new();
    let mut remaining = MAX_SET;
    for file in files {
        if file.id.len() != 64
            || !file
                .id
                .bytes()
                .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
            || !keys.insert(file.id.as_str())
            || !matches!(file.format.as_str(), "ass" | "ssa" | "srt" | "vtt")
            || file.language.as_deref().is_some_and(|s| {
                s.len() > 32
                    || !s
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b == b'-')
            })
            || file.title.as_deref().is_some_and(|s| {
                s.len() > 180 || s.chars().any(char::is_control)
            })
            || file.contents.is_empty()
            || file.contents.contains('\0')
            || file.contents.len() > MAX_TEXT
        {
            return false;
        }
        let Some(rest) = remaining.checked_sub(file.contents.len()) else {
            return false;
        };
        remaining = rest;
    }
    true
}

pub(super) fn pack(
    copy: &CatalogDownload,
    files: Vec<CatalogSavedSubtitle>,
) -> Result<Option<Vec<u8>>> {
    if files.is_empty() {
        return Ok(None);
    }
    if !copy.playback.video
        || copy.playback.audio_kbps.is_some()
        || !valid(&files)
    {
        return Err(Error::Invalid);
    }
    let encoded = serde_json::to_vec(&Package {
        permit: copy.permit.clone(),
        files,
    })?;
    if encoded.len() > 16 << 20 {
        return Err(Error::Quota);
    }
    Ok(Some(encoded))
}

impl Shelf {
    /// The same guards apply as for decoded video. No incomplete download
    /// or replaced permit may read a sidecar, even if cached on this device.
    pub fn subtitles(
        &self,
        key: &str,
        permit: &str,
    ) -> Result<Vec<CatalogSavedSubtitle>> {
        let pin = self.pin(key)?;
        let rights = self.playback_rights();
        if pin.permit != permit || !rights.valid(key, permit) {
            return Err(Error::Denied);
        }
        if !pin.has_subtitles {
            return Ok(vec![]);
        }
        if !pin.summary.video {
            return Err(Error::Invalid);
        }
        let raw = self
            .disk
            .load(&format!("{key}.words"))?
            .ok_or(Error::Damaged)?;
        let package: Package =
            serde_json::from_slice(&raw).map_err(|_| Error::Damaged)?;
        if package.permit != pin.permit || !valid(&package.files) {
            return Err(Error::Damaged);
        }
        if !rights.valid(key, permit) {
            return Err(Error::Expired);
        }
        Ok(package.files)
    }
}
