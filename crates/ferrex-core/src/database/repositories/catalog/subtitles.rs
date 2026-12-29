//! Text tracks next to an authorized video. All filenames come from the
//! library walk. They never become request parameters or decoder addresses.
use crate::infra::media::catalog_file::{
    Observation, observe, open_checked, safe_relative,
};
use sha2::{Digest, Sha256};
use std::{collections::BTreeSet, path::PathBuf};
use tokio::{fs, io::AsyncReadExt};

const MAX_BYTES: i64 = 4 << 20;
const MAX_CHOICES: usize = 24;
const MAX_ENTRIES: usize = 16_384;

/// Constructed only when the selected edition and physical part were admitted.
pub struct Companions {
    root: PathBuf,
    video: PathBuf,
}

pub struct TextTrack {
    relative: PathBuf,
    owner: PathBuf,
    stamp: Observation,
    pub id: String,
    pub format: &'static str,
    pub qualifiers: String,
    /// High numbers leave the lower half of positive i32 to embedded tracks.
    pub number: u32,
}

impl Companions {
    pub(super) fn new(root: String, video: String) -> Self {
        Self {
            root: root.into(),
            video: video.into(),
        }
    }

    pub async fn tracks(&self) -> Vec<TextTrack> {
        if !safe_relative(&self.video) {
            return vec![];
        }
        let Some(stem) = self
            .video
            .file_stem()
            .and_then(|s| s.to_str())
            .filter(|s| !s.is_empty())
        else {
            return vec![];
        };
        let Some(parent) = self.video.parent() else {
            return vec![];
        };
        let mut dirs = vec![parent.to_owned()];
        let mut candidates = BTreeSet::new();
        let mut others = Vec::new();
        let mut left = MAX_ENTRIES;
        while let Some(dir) = dirs.pop() {
            let path = self.root.join(&dir);
            if fs::canonicalize(&path).await.ok().as_deref()
                != Some(path.as_path())
            {
                continue;
            }
            let Ok(mut entries) = fs::read_dir(&path).await else {
                continue;
            };
            while let Ok(Some(entry)) = entries.next_entry().await {
                if left == 0 {
                    return vec![];
                }
                left -= 1;
                let Ok(name) = entry.file_name().into_string() else {
                    continue;
                };
                if name.starts_with('.') || name.chars().any(char::is_control) {
                    continue;
                }
                let relative = dir.join(&name);
                if !safe_relative(&relative) {
                    continue;
                }
                if dir == parent
                    && matches!(
                        name.to_ascii_lowercase().as_str(),
                        "sub" | "subs" | "subtitles" | "subtitle"
                    )
                {
                    if entry.file_type().await.is_ok_and(|t| t.is_dir()) {
                        dirs.push(relative);
                    }
                    continue;
                }
                let Some((base, ext)) = name.rsplit_once('.') else {
                    continue;
                };
                let Some(suffix) = suffix(base, stem) else {
                    continue;
                };
                let format = match ext.to_ascii_lowercase().as_str() {
                    "ass" => "ass",
                    "ssa" => "ssa",
                    "srt" => "srt",
                    "vtt" | "webvtt" => "vtt",
                    "mkv" | "mp4" | "mov" | "avi" | "m4v" | "webm" | "ogm"
                    | "m2ts" | "ts"
                        if dir == parent && !suffix.is_empty() =>
                    {
                        // Edition.en.mkv owns Edition.en.ass even when there
                        // is also an Edition.mkv in this directory.
                        others.push(base.to_owned());
                        continue;
                    }
                    _ => continue,
                };
                if suffix.len() > 120 {
                    continue;
                }
                candidates.insert((
                    relative,
                    base.to_owned(),
                    format,
                    suffix.to_owned(),
                ));
                if candidates.len() > MAX_CHOICES * 4 {
                    return vec![];
                }
            }
        }
        let mut tracks = Vec::new();
        for (relative, base, format, qualifiers) in candidates {
            if others.iter().any(|other| suffix(&base, other).is_some()) {
                continue;
            }
            let Ok(stamp) = observe(&self.root, &relative).await else {
                continue;
            };
            if !(1..=MAX_BYTES).contains(&stamp.byte_len) {
                continue;
            }
            let mut hash = Sha256::new();
            hash.update(relative.as_os_str().as_encoded_bytes());
            hash.update([0]);
            hash.update(stamp.byte_len.to_le_bytes());
            hash.update(stamp.modified_ns.to_le_bytes());
            if let Some(key) = &stamp.file_key {
                hash.update(key.as_bytes());
            }
            let tag = hash.finalize();
            let number = 0x4000_0000
                | (u32::from_be_bytes([tag[0], tag[1], tag[2], tag[3]])
                    & 0x3fff_ffff);
            tracks.push(TextTrack {
                owner: self.root.join(&self.video),
                relative,
                stamp,
                id: hex::encode(tag),
                format,
                qualifiers,
                number,
            });
            if tracks.len() >= MAX_CHOICES {
                break;
            }
        }
        let mut numbers = BTreeSet::new();
        let mut duplicates = BTreeSet::new();
        for t in &tracks {
            if !numbers.insert(t.number) {
                duplicates.insert(t.number);
            }
        }
        tracks.retain(|t| !duplicates.contains(&t.number));
        tracks
    }

    /// Require the same observation on both sides of the bounded read.
    pub async fn bytes(&self, track: &TextTrack) -> Option<Vec<u8>> {
        if track.owner != self.root.join(&self.video) {
            return None;
        }
        let known = &track.stamp;
        if !(1..=MAX_BYTES).contains(&known.byte_len) {
            return None;
        }
        let file = open_checked(&self.root, &track.relative, known)
            .await
            .ok()?;
        let mut data = Vec::with_capacity(known.byte_len as usize);
        file.take(known.byte_len as u64 + 1)
            .read_to_end(&mut data)
            .await
            .ok()?;
        (data.len() == known.byte_len as usize
            && observe(&self.root, &track.relative).await.as_ref().ok()
                == Some(known))
        .then_some(data)
    }
}

fn suffix<'a>(name: &'a str, stem: &str) -> Option<&'a str> {
    if !name.get(..stem.len())?.eq_ignore_ascii_case(stem) {
        return None;
    }
    let tail = &name[stem.len()..];
    if tail.is_empty() {
        Some("")
    } else {
        tail.strip_prefix('.').filter(|s| !s.is_empty())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn catalog_sidecars_require_a_checked_and_unambiguous_edition() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().canonicalize().unwrap();
        for name in [
            "Pilot.mkv",
            "Pilot.en.mkv",
            "Pilot.en.srt",
            "Pilot.en.ja.ass",
            "Pilot.es.forced.ass",
            "Pilot2.ass",
            "Pilot.txt",
            "Pilot.de.vtt",
        ] {
            fs::write(root.join(name), b"content").await.unwrap();
        }
        let large = fs::File::create(root.join("Pilot.fr.srt")).await.unwrap();
        large.set_len((MAX_BYTES + 1) as u64).await.unwrap();
        let set =
            Companions::new(root.to_str().unwrap().into(), "Pilot.mkv".into());
        let list = set.tracks().await;
        assert_eq!(list.len(), 2);
        assert!(
            list.iter()
                .all(|t| t.qualifiers == "de" || t.qualifiers == "es.forced")
        );
        let foreign = Companions::new(
            root.to_str().unwrap().into(),
            "Pilot.en.mkv".into(),
        );
        let tracks = foreign.tracks().await;
        assert_eq!(tracks.len(), 2);
        assert!(set.bytes(&tracks[0]).await.is_none());
        assert!(
            tracks
                .iter()
                .all(|t| t.qualifiers.is_empty() || t.qualifiers == "ja")
        );
        assert_eq!(set.bytes(&list[0]).await.unwrap(), b"content");
        fs::write(root.join(&list[0].relative), b"updated content")
            .await
            .unwrap();
        assert!(set.bytes(&list[0]).await.is_none());
    }
}

impl std::fmt::Debug for Companions {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Companions").finish_non_exhaustive()
    }
}
impl std::fmt::Debug for TextTrack {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TextTrack")
            .field("format", &self.format)
            .finish_non_exhaustive()
    }
}
