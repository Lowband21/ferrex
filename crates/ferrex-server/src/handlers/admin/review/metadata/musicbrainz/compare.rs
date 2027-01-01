//! Verify an entire issue in disc and track order. A recording ID, an
//! album name or a provider search score alone cannot select an edition.
use super::*;
use ferrex_core::database::repositories::catalog::music_lookup::{
    MAX_TRACKS, Member, Work,
};
use music_review::{Album, Candidate, Track};
use serde_json::json;
use std::collections::HashSet;

pub(super) enum Input {
    Release(Uuid),
    Search(String, String),
}

fn artist(tags: &MusicTags) -> String {
    if !tags.album_artists.is_empty() {
        tags.album_artists.join(", ")
    } else if tags.compilation {
        "Various Artists".into()
    } else {
        tags.artists.join(", ")
    }
}

pub(super) fn same(left: &str, right: &str) -> bool {
    left.split_whitespace()
        .map(str::to_lowercase)
        .eq(right.split_whitespace().map(str::to_lowercase))
}

pub(super) fn input(work: &Work) -> std::result::Result<Input, &'static str> {
    let members = &work.members;
    if members.len() > MAX_TRACKS {
        return Err("Too many tracks to verify the full release.");
    }
    if members.iter().any(|m| !m.ready || m.tags.video) {
        return Err(
            "A track is missing, unavailable or has incomplete local evidence.",
        );
    }
    if let Some(id) = members.iter().find_map(|m| m.embedded.release_id) {
        if members
            .iter()
            .all(|m| m.exact && m.embedded.release_id == Some(id))
        {
            return Ok(Input::Release(id));
        }
        return Err(
            "Embedded release IDs are incomplete or disagree. Check the file tags.",
        );
    }
    let first = &members[0].embedded;
    let credit = artist(first);
    let title = first.album.as_deref().unwrap_or_default();
    if credit.is_empty()
        || title.is_empty()
        || members.iter().any(|m| {
            !same(&artist(&m.embedded), &credit)
                || !m.embedded.album.as_ref().is_some_and(|v| same(v, title))
        })
    {
        return Err(
            "A consistent embedded album artist and title are needed to search.",
        );
    }
    Ok(Input::Search(credit, title.into()))
}

fn edition(tags: &MusicTags) -> String {
    [
        tags.year.map(|v| v.to_string()),
        tags.country.clone(),
        tags.label.clone(),
        tags.catalog_number.clone(),
        tags.edition.clone(),
        tags.release_id.map(|v| v.to_string()),
    ]
    .into_iter()
    .flatten()
    .collect::<Vec<_>>()
    .join(" · ")
}

fn local_track(m: &Member) -> Track {
    Track {
        disc: m.tags.disc.unwrap_or(1).into(),
        position: m.tags.track.unwrap_or(0).into(),
        title: m.title.clone(),
        artist: m.tags.artists.join(", "),
        duration_ms: m.tags.duration_ms,
    }
}

pub(super) fn album(work: &Work) -> Album {
    let first = &work.members[0].tags;
    Album {
        album: work.album,
        revision: 0,
        title: first.album.clone().unwrap_or_default(),
        artist: artist(first),
        edition: edition(first),
        tracks: work
            .members
            .iter()
            .take(MAX_TRACKS)
            .map(local_track)
            .collect(),
        reason: String::new(),
        diagnostic: Some(music_review::Diagnostic::new(
            music_review::Stage::Tags,
            music_review::Status::LocalEvidence,
        )),
        cover: None,
        candidates: Vec::new(),
        chosen: None,
        skipped: false,
    }
}

struct Song {
    entry: Uuid,
    recording: Uuid,
    credits: Vec<Uuid>,
    track: Track,
}

fn credit(value: &Value) -> Option<(Vec<Uuid>, String)> {
    let (ids, names): (Vec<_>, Vec<_>) = credits(value)?.into_iter().unzip();
    let names = names.join(", ");
    (names.len() <= 512).then_some((ids, names))
}

fn tracks(release: &Value) -> Option<(Vec<Song>, Vec<usize>)> {
    let mut songs = Vec::new();
    let mut counts = Vec::new();
    let mut entries = HashSet::new();
    for medium in release["media"].as_array()? {
        let disc = position(medium)? as usize;
        let rows = medium["tracks"].as_array()?;
        if disc != counts.len() + 1
            || rows.is_empty()
            || rows.len() + songs.len() > MAX_TRACKS
            || medium["track-count"].as_u64() != Some(rows.len() as u64)
            || !medium["pregap"].is_null()
            || medium["data-tracks"]
                .as_array()
                .is_some_and(|a| !a.is_empty())
        {
            return None;
        }
        counts.push(rows.len());
        for (index, row) in rows.iter().enumerate() {
            let entry = uuid(&row["id"])?;
            if !entries.insert(entry) || position(row)? as usize != index + 1 {
                return None;
            }
            let (credits, artist) = credit(&row["artist-credit"])
                .or_else(|| credit(&row["recording"]["artist-credit"]))?;
            songs.push(Song {
                entry,
                recording: uuid(&row["recording"]["id"])?,
                credits,
                track: Track {
                    disc: disc as u32,
                    position: index as u32 + 1,
                    title: label(&row["title"])?,
                    artist,
                    duration_ms: row["length"].as_u64().filter(|n| *n > 0),
                },
            });
        }
    }
    if songs.is_empty()
        || release["track-count"]
            .as_u64()
            .is_some_and(|n| n != songs.len() as u64)
    {
        return None;
    }
    Some((songs, counts))
}

pub(super) fn valid_release(value: &Value) -> bool {
    label(&value["title"]).is_some()
        && credit(&value["artist-credit"]).is_some()
        && tracks(value).is_some()
}

fn differs(local: &Option<String>, remote: &Option<String>) -> bool {
    local
        .as_deref()
        .is_some_and(|v| !remote.as_deref().is_some_and(|r| same(v, r)))
}

fn note(c: &mut Candidate, why: &str) {
    if c.differences.len() < 16 && !c.differences.iter().any(|d| d == why) {
        c.differences.push(why.to_owned())
    }
}

fn block(c: &mut Candidate, why: &str) {
    if c.selectable {
        c.differences.insert(0, why.into());
        c.selectable = false;
    }
}

fn verify_track(c: &mut Candidate, m: &Member, song: &Song) {
    let local = local_track(m);
    let remote = &song.track;
    if (local.disc, local.position) != (remote.disc, remote.position) {
        block(c, "Disc and track positions do not pair one to one.");
    }
    let number = format!("{}.{}", remote.disc, remote.position);
    if !m.titled {
        note(c, &format!("Track {number} has no embedded title."));
    }
    if !same(&local.title, &remote.title) {
        note(c, &format!("Track {number} has a different title."));
    }
    if !same(&local.artist, &remote.artist) {
        note(c, &format!("Track {number} has different credits."));
    }
    match (local.duration_ms, remote.duration_ms) {
        (Some(a), Some(b)) if a.abs_diff(b) <= 2000 && a > 0 => {}
        (Some(a), Some(b)) if a.abs_diff(b) <= 10000 && a > 0 => note(
            c,
            &format!(
                "Track {number} differs by {} seconds.",
                a.abs_diff(b) / 1000
            ),
        ),
        (Some(_), Some(_)) => block(
            c,
            &format!("Track {number} differs by more than ten seconds."),
        ),
        _ => block(
            c,
            &format!(
                "Track {number} needs both durations to verify the pairing."
            ),
        ),
    }
    if m.tags.recording_id.is_some_and(|id| id != song.recording)
        || m.tags.release_track_id.is_some_and(|id| id != song.entry)
        || (!m.tags.artist_ids.is_empty() && m.tags.artist_ids != song.credits)
    {
        block(
            c,
            &format!(
                "Track {number} has conflicting recording, track or artist IDs."
            ),
        );
    }
}

/// Only add verified IDs and absent bibliographic facts. A metadata
/// decision never renames, re-groups or reorders an existing recording.
pub(super) fn candidate(
    work: &Work,
    id: Uuid,
    release: &Value,
) -> Option<(Candidate, Value)> {
    if uuid(&release["id"])? != id {
        return None;
    }
    let (songs, counts) = tracks(release)?;
    let (artists, credit) = credit(&release["artist-credit"])?;
    let info = &release["label-info"][0];
    let tags = MusicTags {
        release_id: Some(id),
        release_group_id: uuid(&release["release-group"]["id"]),
        album_artist_ids: artists,
        year: release["date"]
            .as_str()
            .and_then(|v| v.get(..4)?.parse().ok())
            .filter(|y| (1000..=9999).contains(y)),
        country: label(&release["country"]),
        edition: label(&release["disambiguation"]),
        catalog_number: label(&info["catalog-number"]),
        label: label(&info["label"]["name"]),
        ..MusicTags::default()
    };
    let formats = release["media"]
        .as_array()?
        .iter()
        .filter_map(|m| label(&m["format"]))
        .collect::<Vec<_>>();
    let mut c = Candidate {
        id,
        title: label(&release["title"])?,
        artist: credit,
        edition: format!("{} · {}", formats.join(" + "), edition(&tags))
            .trim_start_matches(" · ")
            .into(),
        tracks: Vec::new(),
        differences: Vec::new(),
        selectable: true,
    };
    if release["label-info"]
        .as_array()
        .is_some_and(|labels| labels.len() > 1)
    {
        note(
            &mut c,
            "This release lists multiple labels or catalog numbers.",
        );
    }
    if work.reviewed {
        note(&mut c, "The album changed after a Review decision.");
    }
    if songs.len() != work.members.len() {
        block(
            &mut c,
            &format!(
                "{} local tracks and {} on this release. A complete pairing is required.",
                work.members.len(),
                songs.len()
            ),
        );
    }
    if release["status"].as_str() != Some("Official") {
        note(
            &mut c,
            "This edition is not confirmed as an official release.",
        );
    }
    let mut patches = json!({});
    let mut common = json!({"release_id":id});
    if let Some(group) = tags.release_group_id {
        common["release_group_id"] = json!(group);
    }
    for m in &work.members {
        let local = &m.tags;
        if m.edited {
            note(&mut c, "Existing Review edits will be kept.");
        }
        if !local.album.as_deref().is_some_and(|v| same(v, &c.title)) {
            note(&mut c, "Album title differs.");
        }
        if !same(&artist(local), &c.artist) {
            note(&mut c, "Album credits differ.");
        }
        if m.embedded.release_id.is_some_and(|v| v != id)
            || local.release_id.is_some_and(|v| v != id)
            || local
                .release_group_id
                .is_some_and(|v| Some(v) != tags.release_group_id)
            || (!local.album_artist_ids.is_empty()
                && local.album_artist_ids != tags.album_artist_ids)
        {
            block(
                &mut c,
                "Existing release, release group or album artist IDs conflict.",
            );
        }
        let disc = local.disc.unwrap_or(1) as usize;
        if local
            .total_discs
            .is_some_and(|d| d as usize != counts.len())
            || local.total_tracks.is_some_and(|n| {
                counts.get(disc.saturating_sub(1)) != Some(&(n as usize))
            })
        {
            block(
                &mut c,
                "Tagged disc or track totals do not agree with the complete edition.",
            );
        }
        if local.year.is_some() && local.year != tags.year {
            note(&mut c, "Release year differs.")
        }
        for (name, left, right) in [
            ("Country", &local.country, &tags.country),
            (
                "Catalog number",
                &local.catalog_number,
                &tags.catalog_number,
            ),
            ("Label", &local.label, &tags.label),
            ("Edition", &local.edition, &tags.edition),
        ] {
            if differs(left, right) {
                note(&mut c, &format!("{name} differs or is missing."))
            }
        }
    }
    // Fields already present on any member can also appear on the
    // release summary. Keep them intact there and on individual tracks.
    for (field, value) in [
        ("year", json!(tags.year)),
        ("catalog_number", json!(tags.catalog_number)),
        ("country", json!(tags.country)),
        ("edition", json!(tags.edition)),
        ("label", json!(tags.label)),
    ] {
        if !value.is_null()
            && work.members.iter().all(|m| match field {
                "year" => m.tags.year.is_none(),
                "country" => m.tags.country.is_none(),
                "edition" => m.tags.edition.is_none(),
                "label" => m.tags.label.is_none(),
                _ => m.tags.catalog_number.is_none(),
            })
        {
            common[field] = value;
        }
    }
    if work
        .members
        .iter()
        .all(|m| same(&m.tags.album_artists.join(", "), &c.artist))
    {
        common["album_artist_ids"] = json!(tags.album_artist_ids);
    }
    patches[work.album.to_string()] = common.clone();
    for (member, song) in work.members.iter().zip(&songs) {
        verify_track(&mut c, member, song);
        let mut patch = common.clone();
        patch["release_track_id"] = json!(song.entry);
        patch["recording_id"] = json!(song.recording);
        if same(&member.tags.artists.join(", "), &song.track.artist) {
            patch["artist_ids"] = json!(song.credits);
        }
        patches[member.item.to_string()] = patch;
    }
    c.tracks = songs.into_iter().map(|s| s.track).collect();
    Some((c, patches))
}
