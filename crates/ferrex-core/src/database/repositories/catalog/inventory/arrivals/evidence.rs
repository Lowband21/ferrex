//! Distinguish the same master pressed on different records. Only use
//! evidence from the scan, before any local changes to the public display.
use super::*;
use crate::domain::scan::catalog::LocalFields;

fn norm(name: &str) -> String {
    name.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase()
}

fn value(name: Option<&str>) -> Option<String> {
    name.map(norm).filter(|s| !s.is_empty())
}

fn credits(names: &[String]) -> Vec<String> {
    names
        .iter()
        .map(|s| norm(s))
        .filter(|s| !s.is_empty())
        .collect()
}

fn album_artists(tags: &MusicTags) -> Vec<String> {
    if tags.album_artists.is_empty() && !tags.compilation {
        credits(&tags.artists)
    } else {
        credits(&tags.album_artists)
    }
}

fn clash<T: PartialEq>(a: Option<T>, b: Option<T>) -> bool {
    a.zip(b).is_some_and(|(a, b)| a != b)
}

fn position(tags: &MusicTags) -> Option<(u16, u16)> {
    let disc = tags
        .disc
        .or_else(|| (tags.total_discs.unwrap_or(1) == 1).then_some(1))?;
    let track = tags.track?;
    (disc > 0
        && track > 0
        && tags.total_discs.is_none_or(|n| disc <= n)
        && tags.total_tracks.is_none_or(|n| track <= n))
    .then_some((disc, track))
}

fn same_track(
    a: &MusicTags,
    b: &MusicTags,
    first: Option<&str>,
    next: Option<&str>,
) -> bool {
    if a.video
        || b.video
        || a.compilation != b.compilation
        || a.release_id != b.release_id
        || a.release_track_id != b.release_track_id
        || clash(a.recording_id, b.recording_id)
        || clash(a.release_group_id, b.release_group_id)
        || clash(a.disc, b.disc)
        || clash(a.track, b.track)
        || clash(a.total_tracks, b.total_tracks)
        || clash(a.total_discs, b.total_discs)
        || clash(a.year, b.year)
        || a.cue_tracks != b.cue_tracks
        || [
            a.release_id,
            a.release_track_id,
            a.recording_id,
            b.recording_id,
        ]
        .into_iter()
        .flatten()
        .any(|id| id.is_nil())
        || (!a.album_artist_ids.is_empty()
            && !b.album_artist_ids.is_empty()
            && a.album_artist_ids != b.album_artist_ids)
        || (!a.artist_ids.is_empty()
            && !b.artist_ids.is_empty()
            && a.artist_ids != b.artist_ids)
    {
        return false;
    }
    let release_a = album_artists(a);
    let release_b = album_artists(b);
    let artist_a = credits(&a.artists);
    let artist_b = credits(&b.artists);
    let album_a = value(a.album.as_deref());
    let album_b = value(b.album.as_deref());
    let (title_a, title_b) = (value(first), value(next));
    if clash(album_a.as_ref(), album_b.as_ref())
        || clash(title_a.as_ref(), title_b.as_ref())
        || (!release_a.is_empty()
            && !release_b.is_empty()
            && release_a != release_b)
        || (!artist_a.is_empty()
            && !artist_b.is_empty()
            && artist_a != artist_b)
        || [
            (&a.edition, &b.edition),
            (&a.catalog_number, &b.catalog_number),
            (&a.label, &b.label),
            (&a.country, &b.country),
        ]
        .into_iter()
        .any(|(a, b)| value(a.as_deref()) != value(b.as_deref()))
    {
        return false;
    }
    let release = a.release_id.is_some()
        || (album_a.is_some()
            && album_a == album_b
            && !release_a.is_empty()
            && release_a == release_b
            && a.year == b.year);
    let track = a.release_track_id.is_some()
        || (!a.cue_tracks.is_empty() && a.valid_cues() && b.valid_cues())
        || (position(a).is_some()
            && position(a) == position(b)
            && (a.release_id.is_some()
                || (title_a.is_some()
                    && title_a == title_b
                    && !artist_a.is_empty()
                    && artist_a == artist_b)));
    release && track
}

fn tags(fields: &LocalFields) -> Option<&MusicTags> {
    fields.notes.as_ref()?.music.as_ref()
}

pub(super) fn agrees(
    before: &LocalFields,
    old: &StreamFacts,
    after: &LocalFields,
    new: &StreamFacts,
) -> bool {
    let Some((a, b)) = tags(before).zip(tags(after)) else {
        return false;
    };
    // A filename fallback cannot establish a track title. A sidecar link
    // may express a different recording even when the embedded tags agree.
    before.video_link == after.video_link
        && old.same_recording(new)
        && a.aac_frames == b.aac_frames
        && same_track(a, b, old.title.as_deref(), new.title.as_deref())
}

pub(super) fn label(
    path: &Path,
    root: Option<usize>,
    fields: Option<&LocalFields>,
    facts: &StreamFacts,
) -> String {
    let mut parts = vec![
        match root {
            None => "Previous folder".to_owned(),
            Some(index) => format!("Folder {}", index + 1),
        },
        path.to_string_lossy()
            .chars()
            .filter(|c| !c.is_control())
            .take(768)
            .collect(),
    ];
    let tags = fields.and_then(tags).unwrap_or(&facts.notes.music);
    if let Some(artist) = facts.artist.as_deref() {
        parts.push(artist.to_owned());
    }
    if let Some(title) = facts.title.as_deref() {
        parts.push(title.to_owned());
    }
    if let Some(album) = &tags.album {
        parts.push(album.clone());
    }
    if let Some(year) = tags.year {
        parts.push(year.to_string());
    }
    if let Some(edition) = &tags.edition {
        parts.push(edition.clone());
    }
    if let Some(key) = &tags.catalog_number {
        parts.push(key.clone());
    }
    if let Some(number) = tags.disc {
        parts.push(format!("Disc {number}"));
    }
    if let Some(number) = tags.track {
        parts.push(format!("Track {number}"));
    }
    if !tags.cue_tracks.is_empty() {
        parts.push(format!("{} cue tracks", tags.cue_tracks.len()));
    }
    if let Some(id) = tags.release_id {
        parts.push(format!("Release {id}"));
    }
    if let Some(id) = tags.release_track_id {
        parts.push(format!("Release track {id}"));
    }
    if let Some(id) = tags.recording_id {
        parts.push(format!("Recording {id}"));
    }
    parts
        .join(" · ")
        .chars()
        .filter(|c| !c.is_control())
        .take(2048)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn catalog_audio_moves_require_both_release_and_track() {
        let first = MusicTags {
            album: Some("  Summer   Light ".into()),
            artists: vec!["Nova".into()],
            year: Some(2001),
            track: Some(3),
            ..Default::default()
        };
        let agrees =
            |b: &MusicTags| same_track(&first, b, Some("A"), Some("a"));
        let mut next = first.clone();
        next.album = Some("summer light".into());
        assert!(agrees(&next));
        for other in [
            MusicTags {
                track: None,
                ..next.clone()
            },
            MusicTags {
                disc: Some(2),
                ..next.clone()
            },
            MusicTags {
                year: Some(2002),
                ..next.clone()
            },
            MusicTags {
                artists: vec![],
                ..next.clone()
            },
            MusicTags {
                edition: Some("deluxe".into()),
                ..next.clone()
            },
            MusicTags {
                track: Some(4),
                ..next.clone()
            },
            MusicTags {
                compilation: true,
                ..next.clone()
            },
            MusicTags {
                release_id: Some(Uuid::from_u128(7)),
                ..next.clone()
            },
        ] {
            assert!(!agrees(&other));
        }
        assert!(!same_track(&first, &next, None, None));
        assert!(!same_track(&first, &next, Some("Intro"), Some("Outro")));
        let mut ids = MusicTags {
            recording_id: Some(Uuid::from_u128(7)),
            ..Default::default()
        };
        assert!(!same_track(&ids, &ids, None, None));
        ids.release_id = Some(Uuid::from_u128(1));
        assert!(!same_track(&ids, &ids, None, None));
        ids.release_track_id = Some(Uuid::from_u128(2));
        assert!(same_track(&ids, &ids, None, None));
        for other in [
            MusicTags {
                recording_id: Some(Uuid::from_u128(9)),
                ..ids.clone()
            },
            MusicTags {
                release_id: Some(Uuid::from_u128(8)),
                ..ids.clone()
            },
            MusicTags {
                release_track_id: Some(Uuid::from_u128(3)),
                ..ids.clone()
            },
        ] {
            assert!(!same_track(&ids, &other, None, None));
        }
    }
}

#[cfg(test)]
#[test]
fn catalog_audio_moves_distinguish_editions_and_credits() {
    // Deterministic adversarial pairs. The master, duration and fingerprint
    // are deliberately identical for every pair within one set.
    let mut kept = 0;
    let mut held = 0;
    for n in 1..=100_u128 {
        let id = |salt: u128| Uuid::from_u128(1000 * n + salt);
        let r = MusicTags {
            artists: vec![format!("Part {}", n % 5), "Second / Third".into()],
            artist_ids: vec![id(1), id(2)],
            compilation: n % 3 == 0,
            album_artists: vec!["Various".into()],
            album_artist_ids: vec![id(3)],
            album: Some(format!("Number {}", n % 7)),
            year: Some(2000 + (n % 10) as u16),
            total_discs: Some(4),
            total_tracks: Some(24),
            disc: Some((n % 4 + 1) as u16),
            track: Some((n % 23 + 1) as u16),
            edition: Some("First".into()),
            catalog_number: Some(format!("R{n}")),
            country: Some("AU".into()),
            release_id: Some(id(4)),
            release_group_id: Some(id(5)),
            release_track_id: Some(id(6)),
            recording_id: Some(id(7)),
            ..Default::default()
        };
        let no_ids = MusicTags {
            release_id: None,
            release_group_id: None,
            recording_id: None,
            release_track_id: None,
            ..r.clone()
        };
        let plain = MusicTags {
            release_track_id: None,
            ..r.clone()
        };
        let case = |a: &MusicTags, b: &MusicTags| {
            same_track(a, b, Some("Field  recording"), Some("FIELD RECORDING"))
        };
        assert!(case(&r, &r));
        assert!(case(&no_ids, &no_ids));
        assert!(case(&plain, &plain));
        assert!(case(
            &r,
            &MusicTags {
                track_gain_mdb: Some(-1200),
                genres: vec!["Electronic".into()],
                ..r.clone()
            }
        ));
        assert!(same_track(&r, &r, None, None));
        kept += 5;
        for other in [
            MusicTags {
                release_id: Some(id(8)),
                ..r.clone()
            },
            MusicTags {
                release_group_id: Some(id(9)),
                ..r.clone()
            },
            MusicTags {
                release_track_id: Some(id(10)),
                ..r.clone()
            },
            MusicTags {
                recording_id: Some(id(11)),
                ..r.clone()
            },
            MusicTags {
                artist_ids: vec![id(2), id(1)],
                ..r.clone()
            },
            MusicTags {
                album_artist_ids: vec![id(12)],
                ..r.clone()
            },
            MusicTags {
                catalog_number: Some(format!("RR{n}")),
                ..r.clone()
            },
            MusicTags {
                track: r.track.map(|v| v + 1),
                ..r.clone()
            },
            MusicTags {
                disc: Some(5),
                ..r.clone()
            },
            MusicTags {
                compilation: !r.compilation,
                ..r.clone()
            },
            MusicTags {
                edition: Some("Remastered".into()),
                ..r.clone()
            },
        ] {
            assert!(!case(&r, &other));
            held += 1;
        }
        for other in [
            MusicTags {
                album: None,
                ..no_ids.clone()
            },
            MusicTags {
                disc: None,
                ..no_ids.clone()
            },
            MusicTags {
                track: None,
                ..no_ids.clone()
            },
            MusicTags {
                year: None,
                ..no_ids.clone()
            },
        ] {
            assert!(!case(&no_ids, &other));
            held += 1;
        }
    }
    assert_eq!((kept, held), (500, 1500));
    println!(
        "Verified audio, synthetic tag pairs: {kept} retained, {held} held."
    );
}
