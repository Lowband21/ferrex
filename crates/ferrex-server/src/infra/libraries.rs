//! Libraries as the console shows them: what they hold, where their files are
//! and how their scans go.

use crate::infra::{
    app_state::AppState,
    folders::Said,
    scan::scan_manager::{ScanLifecycleStatus, ScanSnapshot},
};
use chrono::{DateTime, SecondsFormat, Utc};
use ferrex_console::libraries::{
    Disk, Ended, Folder, How, Kind, Libraries, Library, Person, Scan, State,
};
use ferrex_core::{
    database::repositories::{
        library_facts::{self, EndedScan, FolderSize},
        reviews::Reviews,
    },
    error::Result,
    types::{Library as Stored, LibraryType},
};
use futures::future::join_all;
use uuid::Uuid;

/// So many scans of each library are told about.
const SCANS: i64 = 5;

/// Every library that `reader` may see, by name.
pub async fn read(state: &AppState, reader: Uuid) -> Result<Libraries> {
    let postgres = state.postgres();
    let pool = postgres.pool();
    let known = state.unit_of_work().libraries.list_libraries().await?;
    let holdings = library_facts::holdings(pool, reader).await?;
    let mut viewers = library_facts::viewers(pool, reader).await?;
    let mut ended = library_facts::ended_scans(pool, reader, SCANS).await?;
    let doubtful = Reviews::new(pool.clone()).beside_problems(reader).await?;
    let sizes = state.folders().sizes(pool).await?;
    let mut scans = state.scan_control().active_scans().await;

    let mut disks: Vec<(u64, Disk)> = Vec::new();
    let mut all = Vec::with_capacity(known.len());
    for one in known {
        let id = one.id.to_uuid();
        let Some(holding) = holdings.iter().find(|has| has.library == id)
        else {
            continue;
        };
        let said = one.paths.iter().map(|path| state.folders().recent(path));
        let said = join_all(said).await;
        let folders = one.paths.iter().zip(said).map(|(path, said)| {
            let path = path.display().to_string();
            let size = size_of(&sizes, id, &path);
            folder(path, size, said, &mut disks)
        });
        let folders: Vec<_> = folders.collect();
        let scan = scans.iter().position(|scan| scan.library_id == one.id);
        let scan = scan.map(|at| going_on(scans.swap_remove(at)));
        let ended = ended.extract_if(.., |scan| scan.library == id);
        let people = viewers.extract_if(.., |viewer| viewer.library == id);
        all.push(Library {
            id,
            kind: kind(&one),
            on: one.enabled,
            watches: one.watch_for_changes,
            regular: one.auto_scan,
            every_minutes: one.scan_interval_minutes,
            bytes: folders.iter().map(|folder| folder.bytes).sum(),
            folders,
            titles: number(holding.titles),
            episodes: number(holding.episodes),
            problems: number(holding.problems),
            doubtful: doubtful
                .iter()
                .find(|(library, _)| *library == id)
                .map_or(0, |(_, count)| *count),
            scan,
            ended: ended.map(over).collect(),
            people: people
                .map(|viewer| Person {
                    id: viewer.id,
                    name: viewer.name,
                })
                .collect(),
            name: one.name,
        });
    }
    let disks = disks.into_iter().map(|(_, disk)| disk).collect();
    Ok(Libraries { all, disks })
}

fn kind(one: &Stored) -> Kind {
    match one.library_type {
        LibraryType::Movies => Kind::Films,
        LibraryType::Series => Kind::Series,
    }
}

/// The number is never negative, but the database has no such type.
fn number(count: i64) -> u64 {
    count.unsigned_abs()
}

fn size_of(sizes: &[FolderSize], library: Uuid, path: &str) -> u64 {
    let mut sizes = sizes.iter();
    let size = sizes.find(|one| one.library == library && one.path == path);
    size.map_or(0, |one| number(one.bytes))
}

fn folder(
    path: String,
    bytes: u64,
    said: Said,
    disks: &mut Vec<(u64, Disk)>,
) -> Folder {
    let disk = said.disk.map(|(number, disk)| {
        let known = disks.iter().position(|(known, _)| *known == number);
        if let Some(at) = known {
            // The same disk can have several places. The shortest one says
            // the most.
            let known = &mut disks[at].1;
            if disk.place.len() < known.place.len() {
                known.place = disk.place;
            }
            return at;
        }
        disks.push((number, disk));
        disks.len() - 1
    });
    Folder {
        path,
        wrong: said.wrong.map(Into::into),
        bytes,
        disk,
    }
}

fn going_on(scan: ScanSnapshot) -> Scan {
    Scan {
        state: match scan.status {
            ScanLifecycleStatus::Pending => State::Waiting,
            ScanLifecycleStatus::Paused => State::Paused,
            _ => State::Running,
        },
        since: written(scan.started_at),
        done: scan.completed_items,
        total: scan.total_items,
        now: scan.current_path,
        problems: scan.needs_attention_items,
    }
}

fn over(scan: EndedScan) -> Ended {
    Ended {
        how: match scan.status.as_str() {
            "completed" => How::Done,
            "canceled" => How::Stopped,
            _ => How::Failed,
        },
        asked: matches!(scan.mode.as_str(), "manual" | "resume"),
        began: written(scan.started_at),
        at: written(scan.ended_at),
        folders: number(scan.folders),
        unchanged: scan.unchanged.map(number),
        problems: number(scan.problems),
        why: scan.error,
        times: scan.repeats.unsigned_abs(),
    }
}

fn written(at: DateTime<Utc>) -> String {
    at.to_rfc3339_opts(SecondsFormat::Secs, true)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_disk_that_has_several_places_is_told_once() {
        let mut disks = Vec::new();
        let mut on = |number, place: &str| {
            let disk = Disk {
                place: place.into(),
                size: 10,
                free: 5,
            };
            let said = Said {
                disk: Some((number, disk)),
                ..Said::default()
            };
            folder("/a".into(), 1, said, &mut disks).disk
        };
        assert_eq!(on(7, "/mnt/media/films"), Some(0));
        assert_eq!(on(8, "/mnt/other"), Some(1));
        assert_eq!(on(7, "/mnt/media"), Some(0));
        let places: Vec<_> =
            disks.iter().map(|(_, disk)| disk.place.as_str()).collect();
        assert_eq!(places, ["/mnt/media", "/mnt/other"]);
    }
}
