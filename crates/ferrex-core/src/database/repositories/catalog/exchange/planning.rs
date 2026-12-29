//! Resolve a portable list against authorized, playable audio only. Resolve
//! ambiguity explicitly. A missing release must not select a different issue.
use super::*;
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use unicode_normalization::UnicodeNormalization;

#[derive(PartialEq, Eq, Hash)]
enum Identity {
    Issue(Uuid),
    Relative(String),
    Recording(Uuid),
    Pair(Uuid, Uuid),
    Tags(String, String, String, u16, Option<u16>),
}

type Index = HashMap<Identity, Option<usize>>;

fn normalized(s: &str) -> String {
    s.trim().nfc().collect::<String>().to_lowercase()
}

fn keys(row: &ListeningRecord) -> impl Iterator<Item = Identity> {
    let tags = [&row.title, &row.artist, &row.album]
        .iter()
        .all(|v| !v.trim().is_empty());
    [
        row.release_track_id.map(Identity::Issue),
        row.path
            .as_deref()
            .and_then(ListeningRecord::relative)
            .map(|p| Identity::Relative(p.nfc().collect())),
        row.recording_id
            .zip(row.release_id)
            .map(|(r, a)| Identity::Pair(r, a)),
        tags.then(|| {
            Identity::Tags(
                normalized(&row.title),
                normalized(&row.artist),
                normalized(&row.album),
                row.disc.unwrap_or(1),
                row.track,
            )
        }),
        row.recording_id.map(Identity::Recording),
    ]
    .into_iter()
    .flatten()
}

fn compatible(a: &ListeningRecord, b: &ListeningRecord) -> bool {
    [
        (a.release_track_id, b.release_track_id),
        (a.release_id, b.release_id),
        (a.recording_id, b.recording_id),
    ]
    .into_iter()
    .all(|(one, other)| one.zip(other).is_none_or(|(one, other)| one == other))
}

/// A duplicate strong key can be narrowed by an exact path. Conflicting
/// identifiers are never resolved by an artist or title alone.
fn resolve(
    row: &ListeningRecord,
    index: &Index,
    local: &[Track],
) -> std::result::Result<Option<usize>, ()> {
    let mut ambiguous = false;
    for key in keys(row) {
        let Some(hit) = index.get(&key) else { continue };
        let Some(i) = *hit else {
            ambiguous = true;
            continue;
        };
        let other = &local[i].facts;
        if !compatible(row, other) {
            return Err(());
        }
        if ambiguous
            && !matches!(key, Identity::Relative(_) | Identity::Pair(..))
        {
            return Err(());
        }
        if matches!(key, Identity::Recording(_)) && row.release_id.is_some() {
            return Ok(None);
        }
        return Ok(Some(i));
    }
    if ambiguous { Err(()) } else { Ok(None) }
}

pub(super) fn plan(
    archive: &ListeningArchive,
    local: &[Track],
) -> crate::error::Result<Plan> {
    if !archive.valid() {
        return Err(invalid());
    }
    let mut index = Index::new();
    for (i, track) in local.iter().enumerate() {
        for key in keys(&track.facts) {
            index
                .entry(key)
                .and_modify(|entry| *entry = None)
                .or_insert(Some(i));
        }
    }
    let mut seen = std::collections::HashSet::new();
    let mut summary = ImportSummary {
        snapshot: archive.snapshot,
        source: archive.source.clone(),
        total: archive.recordings.len() as u32,
        matched: 0,
        missing: 0,
        ambiguous: 0,
        duplicates: 0,
        preserved_edits: 0,
        preferences: 0,
        added_plays: 0,
        created_lists: 0,
        skipped_lists: 0,
        exceptions: Vec::new(),
        check: String::new(),
    };
    let mut changes = Vec::new();
    let mut resolved = Vec::with_capacity(archive.recordings.len());
    let mut hash = Sha256::new();
    hash.update(serde_json::to_vec(archive)?);
    for (n, row) in archive.recordings.iter().enumerate() {
        let hit = resolve(row, &index, local);
        let Ok(Some(i)) = hit else {
            if hit.is_err() {
                summary.ambiguous += 1;
            } else {
                summary.missing += 1;
            }
            if summary.exceptions.len() < 40 {
                summary.exceptions.push((n + 1) as u32);
            }
            resolved.push(None);
            hash.update(Uuid::nil().as_bytes());
            continue;
        };
        let track = &local[i];
        let prior = &track.facts;
        let id = track.id;
        resolved.push(Some(id));
        hash.update(id.as_bytes());
        hash.update(track.revision.to_be_bytes());
        hash.update(prior.plays.to_be_bytes());
        if !seen.insert(id) {
            summary.duplicates += 1;
            if summary.exceptions.len() < 40 {
                summary.exceptions.push((n + 1) as u32);
            }
            continue;
        }
        summary.matched += 1;
        let mut rating = prior.rating;
        let mut favorite = prior.favorite;
        if (row.favorite && !favorite)
            || (row.rating != 0 && row.rating != rating)
        {
            if track.revision > 0 {
                summary.preserved_edits += 1;
            } else {
                favorite |= row.favorite;
                if row.rating != 0 && rating == 0 {
                    rating = row.rating;
                }
            }
        }
        let preferences = rating != prior.rating || favorite != prior.favorite;
        let added = row.plays.saturating_sub(prior.plays);
        if preferences || added > 0 {
            summary.preferences += u32::from(preferences);
            summary.added_plays += u64::from(added);
            changes.push(Change {
                id,
                old_favorite: prior.favorite,
                old_rating: prior.rating,
                favorite,
                rating,
                added,
                revision: track.revision,
                preferences,
            });
        }
    }
    let mut lists = Vec::new();
    for list in &archive.lists {
        let Some(items) = list
            .entries
            .iter()
            .map(|i| resolved[*i as usize])
            .collect::<Option<Vec<_>>>()
        else {
            summary.skipped_lists += 1;
            continue;
        };
        let name = list.name.trim().to_owned();
        lists.push((name, items));
        summary.created_lists += 1;
    }
    hash.update(serde_json::to_vec(&summary)?);
    summary.check = hex::encode(hash.finalize());
    Ok(Plan {
        summary,
        changes,
        lists,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file(recordings: Vec<ListeningRecord>) -> ListeningArchive {
        ListeningArchive {
            format: 1,
            source: "Fixture".into(),
            snapshot: Uuid::new_v4(),
            recordings,
            lists: vec![],
        }
    }

    fn example() -> ListeningRecord {
        ListeningRecord {
            title: "First".into(),
            artist: "Élan".into(),
            album: "A".into(),
            track: Some(1),
            plays: 3,
            ..Default::default()
        }
    }

    #[test]
    fn catalog_transfer_requires_evidence_and_preserves_duplicates_in_lists() {
        let id = Uuid::new_v4();
        let mut a = example();
        a.release_track_id = Some(Uuid::new_v4());
        a.path = Some("Rec/Disk 1/A.flac".into());
        let other = ListeningRecord {
            path: Some("Rec/B.flac".into()),
            release_track_id: Some(Uuid::new_v4()),
            ..a.clone()
        };
        let local = [
            Track {
                id,
                revision: 0,
                facts: a.clone(),
            },
            Track {
                id: Uuid::new_v4(),
                revision: 1,
                facts: other,
            },
        ];
        let mut renamed = a.clone();
        renamed.path = Some("Rec/Unrelated.flac".into());
        renamed.plays = 12;
        let mut by_path = example();
        by_path.path = Some("Rec\\Disk 1\\A.flac".into());
        let mut conflict = by_path.clone();
        conflict.release_track_id = Some(Uuid::new_v4());
        let mut ambiguous = example();
        ambiguous.artist = "E\u{301}lan".into();
        let mut input = file(vec![
            renamed,
            by_path,
            conflict,
            ambiguous,
            ListeningRecord {
                title: "No data".into(),
                ..Default::default()
            },
        ]);
        input.lists = vec![
            ListeningList {
                name: "Twice".into(),
                entries: vec![0, 0, 1],
            },
            ListeningList {
                name: "Incomplete".into(),
                entries: vec![0, 4],
            },
        ];
        let preview = plan(&input, &local).unwrap();
        assert_eq!(preview.lists, [("Twice".to_string(), vec![id; 3])]);
        let stats = preview.summary;
        assert_eq!(
            (stats.added_plays, stats.matched, stats.duplicates),
            (9, 1, 1)
        );
        assert_eq!(
            (stats.skipped_lists, stats.ambiguous, stats.missing),
            (1, 2, 1)
        );
        assert_eq!(stats.exceptions, [2, 3, 4, 5]);
    }

    #[test]
    fn catalog_transfer_takes_the_larger_count_and_preserves_prior_edits() {
        let mut track = Track {
            id: Uuid::new_v4(),
            revision: 1,
            facts: example(),
        };
        let input = file(vec![ListeningRecord {
            plays: 2,
            favorite: true,
            rating: 4,
            ..example()
        }]);
        let p = plan(&input, std::slice::from_ref(&track)).unwrap();
        assert!(p.changes.is_empty());
        assert_eq!(p.summary.preserved_edits, 1);
        track.revision = 0;
        let next = plan(&input, &[track]).unwrap();
        assert_ne!(p.summary.check, next.summary.check);
        assert_eq!(next.changes.len(), 1);
        assert_eq!(next.changes[0].added, 0);
        assert_eq!(next.changes[0].rating, 4);
        for path in [
            "/source",
            "..\\other",
            "//host/music",
            "https://host",
            "C:\\song",
            "dir/../file",
        ] {
            assert!(ListeningRecord::relative(path).is_none());
        }
    }
}
