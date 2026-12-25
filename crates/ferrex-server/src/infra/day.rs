//! What the server did in the last 24 hours, from what it keeps anyway.

use crate::infra::{app_state::AppState, backup};
use chrono::{DateTime, SecondsFormat, TimeDelta, Utc};
use ferrex_console::day::{Day, Kind, Work};
use ferrex_core::{
    database::repositories::{
        library_facts,
        viewings::{Viewings, Wanted},
    },
    error::Result,
};
use uuid::Uuid;

/// Nobody watches more in a day.
const VIEWINGS: i64 = 500;
/// A viewing that was touched so many seconds ago still goes on.
const JUST_NOW: i64 = 60;

/// Everything that `reader` may know of.
pub async fn read(state: &AppState, reader: Uuid) -> Result<Day> {
    let now = Utc::now();
    let since = now - TimeDelta::hours(24);
    let postgres = state.postgres();
    let pool = postgres.pool();

    let scans = library_facts::scans_since(pool, reader, since).await?;
    let mut done: Vec<_> = scans
        .into_iter()
        .map(|scan| Work {
            kind: Kind::Scan,
            about: scan.library,
            began: written(scan.started_at),
            ended: scan.ended_at.map(written),
            failed: scan.status == "failed",
            times: scan.repeats.unsigned_abs(),
        })
        .collect();

    let seen = Viewings::new(pool.clone());
    let seen = seen.list(reader, &Wanted::default(), VIEWINGS).await?;
    let seen = seen.into_iter().filter(|one| one.ended_at >= since);
    done.extend(seen.filter(|one| one.converted).map(|one| {
        Work {
            kind: Kind::Conversion,
            about: format!("{} for {}", one.title, one.person),
            began: written(one.started_at),
            ended: ((now - one.ended_at).num_seconds() > JUST_NOW)
                .then(|| written(one.ended_at)),
            failed: false,
            times: 1,
        }
    }));

    let moment = |kind, about: &str, at: String, failed| Work {
        kind,
        about: about.into(),
        began: at.clone(),
        ended: Some(at),
        failed,
        times: 1,
    };
    let lately = |at: &String| {
        DateTime::parse_from_rfc3339(at).is_ok_and(|at| at >= since)
    };
    let made = backup::view(state).await.map(|all| all.list);
    for one in made.unwrap_or_default() {
        if lately(&one.made_at) {
            let about = one.why.title();
            done.push(moment(Kind::Backup, about, one.made_at, false));
        }
    }
    for task in state.regular().list() {
        let kind = match task.task.as_str() {
            "upkeep" => Kind::Upkeep,
            // One that was made is among the backups.
            "backup" if task.failed => Kind::Backup,
            _ => continue,
        };
        if let Some(at) = task.last_at.filter(lately) {
            done.push(moment(kind, &task.title, at, task.failed));
        }
    }
    Ok(Day { done })
}

fn written(at: DateTime<Utc>) -> String {
    at.to_rfc3339_opts(SecondsFormat::Secs, true)
}
