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
        origins,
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
    let features = crate::infra::config::catalog_features(state.config());
    let offered =
        !crate::infra::demo_mode::is_demo_mode(state) && features.any();
    let mut presets = Vec::new();
    let mut lookup = std::collections::HashMap::new();
    let mut music = std::collections::HashMap::new();
    let mut rows = known
        .into_iter()
        .map(|one| {
            (
                one.id,
                kind(&one),
                one.name,
                one.paths,
                one.enabled,
                one.watch_for_changes,
                one.auto_scan,
                one.scan_interval_minutes,
            )
        })
        .collect::<Vec<_>>();
    if offered {
        use crate::handlers::catalog::{management::source, repository};
        use ferrex_core::api::types::catalog::LibraryFamily;
        for (family, kind) in [
            (LibraryFamily::Music, Kind::Music),
            (LibraryFamily::MixedVideo, Kind::Anime),
        ] {
            if source(state, family).is_ok() {
                presets.push(kind);
            }
        }
        for one in repository(state).library_settings(reader).await? {
            let kind = match one.family {
                LibraryFamily::Music => Kind::Music,
                LibraryFamily::MixedVideo => Kind::Anime,
                _ => continue,
            };
            if kind == Kind::Music {
                music.insert(one.id.0, one.music_lookup);
            } else if kind == Kind::Anime {
                lookup.insert(
                    one.id.0,
                    crate::handlers::admin::review::lookup_choice(
                        state,
                        one.id.0,
                        one.anime_lookup,
                    ),
                );
            }
            let source = one.source();
            rows.push((
                one.id,
                kind,
                one.name,
                source.roots,
                one.schedule.enabled,
                one.watch,
                one.schedule.regular,
                one.schedule.minutes,
            ));
        }
        rows.sort_by_cached_key(|(id, _, name, ..)| {
            (name.to_lowercase(), id.to_uuid())
        });
    }
    // Read one aggregate for the same authorized directory. A refresh
    // never invokes a provider. Retry causes use only the closed enum.
    let mut music_progress = Vec::new();
    if !music.is_empty() {
        let ids = music.keys().copied().collect::<Vec<_>>();
        for report in sqlx::query_file!(
            "src/infra/libraries/music_progress.sql",
            &ids,
            reader
        )
        .fetch_all(pool)
        .await?
        {
            let diagnostic = report
                .diagnostic
                .and_then(|v| serde_json::from_value(v).ok());
            music_progress.push(ferrex_console::libraries::MusicProgress {
                library: report.library,
                enabled: report.enabled,
                ready: report.ready,
                completed: report.completed.map(written),
                total: number(report.total),
                illustrated: number(report.illustrated),
                matched: number(report.matched),
                review: number(report.review),
                kept: number(report.kept),
                waiting: number(report.waiting),
                retry: report.retry.map(written),
                diagnostic,
            });
        }
    }
    let profiles = if offered && features.anime {
        use ferrex_core::database::repositories::library::PostgresLibraryRepository;
        Some(
            PostgresLibraryRepository::new(pool.clone())
                .anime_libraries(reader)
                .await?,
        )
    } else {
        None
    };
    let holdings = library_facts::holdings(pool, reader).await?;
    let mut viewers = library_facts::viewers(pool, reader).await?;
    let mut ended = library_facts::ended_scans(pool, reader, SCANS).await?;
    let doubtful = Reviews::new(pool.clone()).beside_problems(reader).await?;
    let sizes = state.folders().sizes(pool).await?;
    let mut scans = state.scan_control().active_scans().await;

    let recorded = match state.broadcast.get().await {
        Some(live) => live.inventory().await,
        None => Default::default(),
    };
    let mut disks: Vec<(u64, Disk)> = Vec::new();
    let mut all = Vec::with_capacity(rows.len());
    for (library_id, kind, name, paths, on, watches, regular, every_minutes) in
        rows
    {
        let id = library_id.to_uuid();
        let Some(holding) = holdings.iter().find(|has| has.library == id)
        else {
            continue;
        };
        let said = paths.iter().map(|path| state.folders().recent(path));
        let said = join_all(said).await;
        let folders = paths.iter().zip(said).map(|(path, said)| {
            let path = path.display().to_string();
            let size = size_of(&sizes, id, &path);
            folder(path, size, said, &mut disks)
        });
        let folders: Vec<_> = folders.collect();
        let scan = if matches!(kind, Kind::Music | Kind::Anime) {
            state
                .scan_control()
                .orchestrator()
                .catalog_progress(library_id)
                .await
        } else {
            scans
                .iter()
                .position(|scan| scan.library_id == library_id)
                .map(|at| going_on(scans.swap_remove(at)))
        };
        let ended = ended.extract_if(.., |scan| scan.library == id);
        let people = viewers.extract_if(.., |viewer| viewer.library == id);
        all.push(Library {
            id,
            recordings: holding.recordings,
            kind,
            on,
            watches,
            lookup: lookup.remove(&id),
            music_lookup: music.remove(&id),
            anime: profiles
                .as_ref()
                .filter(|_| matches!(kind, Kind::Films | Kind::Series))
                .map(|entries| entries.contains(&id)),
            regular,
            every_minutes,
            bytes: folders.iter().map(|folder| folder.bytes).sum::<u64>()
                + recorded.get(&id).copied().unwrap_or(0),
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
            name,
        });
    }
    let disks = disks.into_iter().map(|(_, disk)| disk).collect();
    Ok(Libraries {
        all,
        music_progress,
        disks,
        music_lookup: offered
            && features.music
            && presets.contains(&Kind::Music),
        anime_lookup: offered
            && features.anime
            && presets.contains(&Kind::Anime),
        presets,
        from_sources: !origins::all(pool).await?.is_empty(),
    })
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
