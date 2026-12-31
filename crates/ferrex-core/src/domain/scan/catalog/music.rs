//! Keep the supplied credits, album issue and track position independent.
//! In particular, a MusicBrainz recording ID does not identify a release.
use super::{Candidate, clean, lyrics, path::read_bounded};
use crate::api::types::catalog::{Lyrics, MusicTags};
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, path::PathBuf};
use uuid::Uuid;

pub(super) fn field_key(name: &str) -> String {
    name.chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .map(|c| c.to_ascii_lowercase())
        .collect()
}

fn list(value: Option<&str>) -> Vec<String> {
    value
        .into_iter()
        .flat_map(|text| text.split([';', '\u{0}']))
        .filter_map(|s| clean(s, 512))
        .take(32)
        .collect()
}

fn number(raw: &str) -> Option<u16> {
    raw.trim().parse::<u16>().ok().filter(|v| *v > 0)
}

fn index(raw: Option<&str>) -> (Option<u16>, Option<u16>) {
    let Some(raw) = raw else { return (None, None) };
    let (part, total) = raw.split_once('/').unwrap_or((raw, ""));
    (number(part), number(total))
}

fn scaled(value: Option<&str>, multiplier: f64, limit: f64) -> Option<i32> {
    let text = value?
        .trim()
        .trim_end_matches(['b', 'B'])
        .trim_end_matches(['d', 'D'])
        .trim();
    let parsed = text.parse::<f64>().ok()?;
    (parsed.is_finite() && parsed.abs() <= limit)
        .then_some((parsed * multiplier).round() as i32)
}

/// Only allow-listed, normalized fields are stored from ffprobe.
pub(super) fn tags(
    input: BTreeMap<String, String>,
) -> (MusicTags, Option<Lyrics>) {
    let input = input
        .into_iter()
        .map(|(k, v)| (field_key(&k), v))
        .collect::<BTreeMap<_, _>>();
    let first = |keys: &[&str]| {
        keys.iter().find_map(|k| input.get(*k).map(String::as_str))
    };
    let text = |key| first(&[key]).and_then(|v| clean(v, 512));
    let id = |key| {
        first(&[key])
            .and_then(|v| Uuid::parse_str(v.trim()).ok())
            .filter(|v| !v.is_nil())
    };
    // A malformed entry must never shift an identifier onto another credit.
    let ids = |key| {
        first(&[key])
            .and_then(|raw| {
                raw.split([';', '\0'])
                    .take(32)
                    .map(|v| {
                        Uuid::parse_str(v.trim()).ok().filter(|v| !v.is_nil())
                    })
                    .collect::<Option<Vec<_>>>()
            })
            .unwrap_or_default()
    };
    let year = |keys: &[&str]| {
        first(keys)
            .and_then(|s| s.get(..4))
            .and_then(number)
            .filter(|year| (1000..=9999).contains(year))
    };
    let (disc, discs) = index(first(&["disc", "discnumber"]));
    let (track, tracks) = index(first(&["track", "tracknumber"]));
    let gain = |key| scaled(first(&[key]), 1000., 60.);
    let peak = |key| {
        scaled(first(&[key]), 1_000_000., 64.)
            .filter(|v| *v > 0)
            .map(|v| v as u32)
    };
    let lyrics = first(&["syncedlyrics", "lyrics", "unsyncedlyrics"])
        .and_then(|l| lyrics::parse(l.as_bytes()));
    (
        MusicTags {
            artists: list(first(&["artists", "artist"])),
            album_artists: list(first(&["albumartists", "albumartist"])),
            genres: list(first(&["genre"])),
            composers: list(first(&["composer"])),
            performers: list(first(&["performer"])),
            conductors: list(first(&["conductor"])),
            work: text("work"),
            movement: text("movement"),
            album: text("album"),
            year: year(&["date", "year"]),
            original_year: year(&["originaldate", "originalyear"]),
            disc,
            track,
            total_discs: discs.or_else(|| {
                first(&["disctotal", "totaldiscs"]).and_then(number)
            }),
            total_tracks: tracks.or_else(|| {
                first(&["tracktotal", "totaltracks"]).and_then(number)
            }),
            compilation: first(&["compilation"]).is_some_and(|v| {
                matches!(
                    v.trim().to_ascii_lowercase().as_str(),
                    "1" | "yes" | "true"
                )
            }),
            recording_id: id("musicbrainztrackid")
                .or_else(|| id("musicbrainzrecordingid")),
            release_id: id("musicbrainzalbumid")
                .or_else(|| id("musicbrainzreleaseid")),
            release_group_id: id("musicbrainzreleasegroupid"),
            release_track_id: id("musicbrainzreleasetrackid"),
            artist_ids: ids("musicbrainzartistid"),
            album_artist_ids: ids("musicbrainzalbumartistid"),
            label: text("label").or_else(|| text("publisher")),
            catalog_number: text("catalognumber"),
            country: text("releasecountry"),
            edition: text("albumversion").or_else(|| text("edition")),
            track_gain_mdb: gain("replaygaintrackgain"),
            album_gain_mdb: gain("replaygainalbumgain"),
            track_peak: peak("replaygaintrackpeak"),
            album_peak: peak("replaygainalbumpeak"),
            ..MusicTags::default()
        },
        lyrics,
    )
}

/// A release without a provider ID is local to its album directory. Ignore
/// a final disc directory but retain the parent to distinguish reissues.
/// Keep the source and sibling relationship private. No absolute path or
/// file name is copied to the viewer directory.
pub(super) fn folders(candidate: &Candidate) -> Vec<(String, String)> {
    use sha2::{Digest, Sha256};
    let mut path = candidate.root.clone();
    let Some(folder) = candidate.relative.parent() else {
        return Vec::new();
    };
    let key = |path: &std::path::Path| {
        let name = path
            .file_name()
            .and_then(|s| s.to_str())
            .and_then(|s| clean(s, 512))
            .unwrap_or_else(|| "Music".into());
        let mut hash = Sha256::new();
        hash.update(b"music.folder:");
        hash.update(path.as_os_str().as_encoded_bytes());
        (format!("{:x}", hash.finalize()), name)
    };
    let mut result = vec![key(&path)];
    for child in folder.components().take(128) {
        path.push(child.as_os_str());
        result.push(key(&path));
    }
    result
}

// Only a numbered disc can share its parent's cover and release key.
// A year, an edition folder, or a sibling album is never an ancestor hint.
fn disc_number(path: &std::path::Path) -> Option<u16> {
    let name = path.file_name()?.to_str()?.trim().to_ascii_lowercase();
    let name = name.trim_matches(['[', ']', '(', ')']);
    let rest = ["disc", "cd", "disk"]
        .iter()
        .find_map(|prefix| name.strip_prefix(prefix))?
        .trim_start_matches([' ', '.', '_', '-']);
    let digits = rest.bytes().take_while(u8::is_ascii_digit).count();
    if !(1..=3).contains(&digits) {
        return None;
    }
    let disc = number(&rest[..digits])?;
    let suffix = rest[digits..].trim();
    if suffix.is_empty() || suffix.starts_with(['-', ':', '(', '[']) {
        return Some(disc);
    }
    let total = number(suffix.strip_prefix("of")?.trim())?;
    (total >= disc).then_some(disc)
}

pub(super) fn disc_parent(path: &std::path::Path) -> Option<&std::path::Path> {
    disc_album(path.parent()?)
}

pub(super) fn disc_album(folder: &std::path::Path) -> Option<&std::path::Path> {
    disc_number(folder)?;
    folder.parent()
}

pub(super) fn album_key(
    candidate: &Candidate,
    tags: &MusicTags,
) -> Option<String> {
    let album = tags.album.as_deref()?;
    if let Some(id) = tags.release_id {
        return Some(format!("mb:release:{id}"));
    }
    let folder = disc_parent(&candidate.relative)
        .or_else(|| candidate.relative.parent())?;
    let artist = if tags.compilation {
        Vec::new()
    } else {
        tags.album_artists.clone()
    };
    serde_json::to_string(&(
        candidate.root.as_path(),
        folder,
        album.to_lowercase(),
        artist,
        &tags.edition,
        &tags.catalog_number,
    ))
    .ok()
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct VideoLink {
    /// Explicit, library-local work identifier. Two matching file names
    /// or similar durations alone never assert timeline equivalence.
    pub recording: String,
    pub same_timeline: bool,
}

pub(super) async fn sidecars(
    candidate: &Candidate,
    music: &mut MusicTags,
    sheet: &mut Option<Lyrics>,
    paths: &mut Vec<PathBuf>,
) -> Result<Option<VideoLink>, ()> {
    let file = &candidate.relative;
    let mut found = false;
    for extension in ["lrc", "txt"] {
        let path = file.with_extension(extension);
        paths.push(path.clone());
        if !found
            && let Some(bytes) =
                read_bounded(&candidate.root, &path, lyrics::LIMIT)
                    .await
                    .map_err(|_| ())?
        {
            *sheet = Some(lyrics::parse(&bytes).ok_or(())?);
            found = true;
        }
    }
    if music.disc.is_none() {
        music.disc = file.parent().and_then(disc_number);
    }
    if music.track.is_none() {
        let stem = file
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or_default();
        let digits = stem.bytes().take_while(u8::is_ascii_digit).count();
        if (1..=3).contains(&digits)
            && stem[digits..].starts_with([' ', '-', '.', '_'])
        {
            music.track = number(&stem[..digits]);
        }
    }
    let Some(name) = file.file_name().and_then(|name| name.to_str()) else {
        return Err(());
    };
    let path = file.with_file_name(format!("{name}.ferrex.json"));
    paths.push(path.clone());
    let Some(bytes) = read_bounded(&candidate.root, &path, 4096)
        .await
        .map_err(|_| ())?
    else {
        return Ok(None);
    };
    let mut link =
        serde_json::from_slice::<VideoLink>(&bytes).map_err(|_| ())?;
    link.recording = clean(&link.recording, 128).ok_or(())?;
    Ok(Some(link))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn invalid_artist_ids_do_not_slide_across_a_credit() {
        let (music, _) = tags(BTreeMap::from([
            ("ARTISTS".to_owned(), "A; B".to_owned()),
            ("MusicBrainz Artist Id".to_owned(),
                "bad;00000000-0000-4000-8000-000000000002;00000000-0000-4000-8000-000000000003".to_owned()),
        ]));
        assert!(music.artist_ids.is_empty());
    }

    #[test]
    fn tags_distinguish_track_release_and_artist_credits() {
        let raw = [
            ("ARTISTS", "A; B / C"),
            ("album_artist", "D"),
            ("track", "003/12"),
            ("DISCNUMBER", "2/2"),
            ("DATE", "2019-06-05"),
            ("ORIGINALDATE", "2004"),
            (
                "MUSICBRAINZ_TRACKID",
                "00000000-0000-4000-8000-000000000001",
            ),
            (
                "MusicBrainz Album Id",
                "00000000-0000-4000-8000-000000000002",
            ),
            ("REPLAYGAIN_TRACK_GAIN", "-3.55 dB"),
            ("REPLAYGAIN_ALBUM_PEAK", "1.012"),
            ("REPLAYGAIN_ALBUM_GAIN", "NaN"),
        ]
        .into_iter()
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect();
        let (music, _) = tags(raw);
        assert_eq!(music.artists, ["A", "B / C"]);
        assert_eq!(music.album_artists, ["D"]);
        assert_eq!(
            (music.disc, music.track, music.total_tracks),
            (Some(2), Some(3), Some(12))
        );
        assert_eq!((music.year, music.original_year), (Some(2019), Some(2004)));
        assert_ne!(music.recording_id.unwrap(), music.release_id.unwrap());
        assert_eq!(music.track_gain_mdb, Some(-3550));
        assert_eq!(music.album_peak, Some(1_012_000));
        assert_eq!(music.album_gain_mdb, None);
    }
}
