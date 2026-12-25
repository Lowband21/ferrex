//! Notices what there is to tell.
//!
//! It looks at what the server knows anyway instead of asking every part of
//! it to report, so that no way into the library or into an account is
//! forgotten. What was told is remembered over a restart.

use super::{Message, post};
use crate::infra::{
    app_state::AppState,
    connections::{Connections, Seen},
    needs::{DATABASE_PATIENCE, stored},
};
use chrono::{DateTime, Local, TimeDelta, Utc};
use ferrex_console::{
    capital,
    clock::{lasting, many},
    connections::Wish,
    health::{Need, Remedy, Weight},
    page::Page,
};
use ferrex_core::domain::scan::orchestration::job::JobKind;
use serde::{Deserialize, Serialize};
use sqlx::PgPool;
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
    time::Duration,
};
use tokio::time::{MissedTickBehavior, timeout};
use tokio_util::sync::CancellationToken;
use tracing::debug;
use uuid::Uuid;

const LOOK: Duration = Duration::from_secs(15);
/// What may pass by itself is told if it is still there after this.
const SETTLE: TimeDelta = TimeDelta::seconds(40);
/// What is well for so long is well. It takes longer each time that the same
/// trouble comes back, so that a bad cable does not fill a phone.
const WELL: TimeDelta = TimeDelta::minutes(2);
/// The same trouble a day later is another one.
const DAY: TimeDelta = TimeDelta::hours(24);
/// When nothing was added for so long, a scan is done.
const QUIET: TimeDelta = TimeDelta::minutes(2);
/// But nobody waits longer than this to hear of new titles.
const LONGEST: TimeDelta = TimeDelta::hours(12);
/// So many names are enough.
const NAMES: i64 = 20;

/// Something that needed somebody, and who was told.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Told {
    title: String,
    /// The places that were told.
    to: BTreeSet<String>,
    at: DateTime<Utc>,
    /// How often it came back within a day.
    again: u32,
    /// Since when it is gone. It may return any moment. This begins anew with
    /// each start, because nobody has looked at anything then.
    #[serde(skip)]
    gone: Option<DateTime<Utc>>,
    /// They were told that it is over.
    over: bool,
}

/// Up to when something was told.
type Mark = fn(&mut Seen) -> &mut Option<DateTime<Utc>>;

/// What to say, and who should hear it.
#[derive(Debug, PartialEq)]
enum News {
    Trouble(Need),
    Over {
        key: String,
        title: String,
        lasted: TimeDelta,
    },
}

/// Whether trouble may be over in a moment: a disk or a database wakes up, or
/// a film plays at the second try. Everything else stays until somebody comes.
fn may_pass(key: &str) -> bool {
    match key.split_once(':') {
        Some(("folder" | "database" | "kept" | "conversion", _)) => true,
        Some(("room", folder)) => folder.ends_with(":closed"),
        _ => false,
    }
}

/// Whether trouble that is gone is over. Some is only forgotten: a film that
/// broke after a day, and upkeep that failed when the server starts again.
fn ends(key: &str) -> bool {
    !key.starts_with("conversion:") && key != "jobs:upkeep"
}

/// Compares what needs somebody with what was told about it.
fn compare(
    told: &mut BTreeMap<String, Told>,
    needs: Vec<Need>,
    now: DateTime<Utc>,
) -> Vec<News> {
    let mut news = Vec::new();
    let known: BTreeSet<_> = needs.iter().map(|n| n.key.clone()).collect();
    for (key, one) in told.iter_mut() {
        if known.contains(key) {
            one.gone = None;
            continue;
        }
        let gone = *one.gone.get_or_insert(now);
        if !one.over && now - gone >= WELL * (1 << one.again.min(5)) {
            one.over = true;
            if ends(key) {
                let (key, title) = (key.clone(), one.title.clone());
                news.push(News::Over {
                    key,
                    title,
                    lasted: gone - one.at,
                });
            }
        }
    }
    told.retain(|key, one| {
        !one.over || known.contains(key) || now - one.at < DAY
    });
    for need in needs.into_iter().filter(|n| n.weight >= Weight::Attention) {
        let since = DateTime::parse_from_rfc3339(&need.since);
        let since = since.map_or(now, |since| since.to_utc());
        let before = told.get(&need.key);
        let is_early = now - since < SETTLE && may_pass(&need.key);
        if is_early || before.is_some_and(|one| !one.over) {
            continue;
        }
        let one = Told {
            title: need.title.clone(),
            to: BTreeSet::new(),
            at: since,
            again: before.map_or(0, |one| one.again + 1),
            gone: None,
            over: false,
        };
        told.insert(need.key.clone(), one);
        news.push(News::Trouble(need));
    }
    news
}

impl Connections {
    /// The places that want to hear of something.
    fn listeners(&self, what: Wish) -> BTreeSet<String> {
        let now = self.now();
        let some = now.targets.iter().filter(|(_, one)| one.hears_of(what));
        some.map(|(id, _)| id.clone()).collect()
    }

    /// Tells this to everybody who wants to hear of it, and notes that it is
    /// told up to then. Both are written down at once, so that a server that
    /// stops in between neither repeats nor forgets anything.
    fn tell(&self, messages: &[Message], mark: Mark, until: DateTime<Utc>) {
        let listeners = |message: &Message| {
            message
                .what
                .map(|what| self.listeners(what))
                .unwrap_or_default()
        };
        let all: Vec<_> = messages.iter().map(|m| (m, listeners(m))).collect();
        self.note(|seen| {
            *mark(seen) = Some(until);
            for (message, to) in &all {
                for one in to {
                    seen.post(one, message);
                }
            }
            true
        });
        self.write_down();
    }

    fn tell_needs(&self, needs: Vec<Need>, now: DateTime<Utc>) {
        let mut news = Vec::new();
        self.note(|seen| {
            let before = seen.told.clone();
            news = compare(&mut seen.told, needs, now);
            before != seen.told
        });
        for one in news {
            match one {
                News::Trouble(need) => self.tell_trouble(need),
                News::Over { key, title, lasted } => {
                    self.tell_end(&key, &title, lasted);
                }
            }
        }
    }

    fn tell_trouble(&self, need: Need) {
        let what = match need.key.split(':').next() {
            Some("backup") => Wish::Backup,
            _ => Wish::Needs,
        };
        let mut to = self.listeners(what);
        // Nobody can be told of it by the way that does not work.
        if let Some(id) = need.key.strip_prefix("connection:") {
            to.remove(id);
        }
        let page = need.remedy.as_ref().and_then(Remedy::page);
        let message = Message {
            urgent: need.weight >= Weight::Trouble,
            about: Some(need.key.clone()),
            page: page.map(|page| page.name().into()),
            ..Message::new(what, need.title, need.detail)
        };
        self.note(|seen| {
            let told = seen.told.get_mut(&need.key);
            told.map(|told| told.to.clone_from(&to)).is_some()
        });
        self.post(&message, &to);
    }

    fn tell_end(&self, key: &str, title: &str, lasted: TimeDelta) {
        let mut to = BTreeSet::new();
        self.note(|seen| {
            let told = seen.told.get(key).map(|told| told.to.clone());
            to = told.unwrap_or_default();
            // Whoever did not hear of it yet need not hear of it at all.
            to.retain(|one| !seen.take_back(one, key));
            true
        });
        let to = &to & &self.listeners(Wish::Well);
        let lasted = lasting(lasted.num_seconds().max(0).unsigned_abs());
        let text = format!("It is over after {lasted}.");
        let title = format!("Well again: {title}");
        let message = Message {
            about: Some(key.to_owned()),
            ..Message::new(Wish::Well, title, text)
        };
        self.post(&message, &to);
    }

    /// Up to when something was told. The first time, nothing before now is
    /// worth telling.
    fn told_until(&self, mark: Mark, now: DateTime<Utc>) -> DateTime<Utc> {
        let mut until = now;
        self.note(|seen| {
            let place = mark(seen);
            let new = place.is_none();
            until = *place.get_or_insert(now);
            new
        });
        until
    }
}

/// Looks for news until the server stops.
pub async fn watch(state: AppState, stop: CancellationToken) {
    let all = state.connections().clone();
    let settings = Arc::clone(state.settings_store());
    tokio::spawn(post::deliver(all.clone(), settings, stop.clone()));
    let mut looks = tokio::time::interval(LOOK);
    looks.set_missed_tick_behavior(MissedTickBehavior::Delay);
    loop {
        tokio::select! {
            () = stop.cancelled() => return,
            _ = looks.tick() => {}
        }
        let postgres = state.postgres();
        let pool = postgres.pool();
        // Nobody knows who reads a message, so it names no private library,
        // and none at all while the database does not say which those are.
        let private = stored(private(pool)).await;
        let needs = state.needs().list(|library| {
            private
                .as_ref()
                .is_some_and(|all| !all.contains(&library.0))
        });
        let now = Utc::now();
        all.tell_needs(needs, now);
        // A database that does not answer is told as a need, so nothing here
        // may wait for it without an end.
        let news = async {
            if let Err(error) = devices(&all, pool, now).await {
                debug!(%error, "cannot look for new devices");
            }
            if let Err(error) = titles(&all, pool, now).await {
                debug!(%error, "cannot look for new titles");
            }
        };
        let _ = timeout(DATABASE_PATIENCE, news).await;
    }
}

/// Libraries that somebody keeps for themselves.
async fn private(pool: &PgPool) -> sqlx::Result<Vec<Uuid>> {
    sqlx::query_scalar!(
        "SELECT id FROM libraries WHERE private_owner_id IS NOT NULL"
    )
    .fetch_all(pool)
    .await
}

/// Tells who signed in where nobody was before.
pub async fn devices(
    all: &Connections,
    pool: &PgPool,
    now: DateTime<Utc>,
) -> sqlx::Result<()> {
    // Whoever is signing in right now is there at the next look.
    let now = now - TimeDelta::seconds(5);
    let since = all.told_until(|seen| &mut seen.devices_until, now);
    let new = sqlx::query!(
        r#"SELECT u.display_name AS "person!", d.device_name AS "device?",
                  d.platform AS "platform?", d.created_at AS "at!"
           FROM auth_device_sessions d JOIN users u ON u.id = d.user_id
           WHERE d.created_at > $1 AND d.created_at <= $2
           UNION ALL
           -- A browser has no device of its own. Later tokens of the same
           -- sign-in are no news.
           SELECT u.display_name, NULL, NULL, t.issued_at
           FROM auth_refresh_tokens t JOIN users u ON u.id = t.user_id
           WHERE t.issued_at > $1 AND t.issued_at <= $2
             AND t.device_session_id IS NULL AND t.generation = 1
             AND t.origin_scope = 'full'
           ORDER BY 4
           LIMIT 10"#,
        since,
        now
    )
    .fetch_all(pool)
    .await?;
    // If there are more, the next look finds them.
    let Some(until) = new.last().map(|one| one.at) else {
        return Ok(());
    };
    let messages = new.into_iter().map(|one| {
        let at = one.at.with_timezone(&Local).format("%H:%M on %-d %B");
        let place = match (&one.device, &one.platform) {
            (Some(device), Some(platform)) => {
                format!("{device} ({platform})")
            }
            (Some(device), None) => device.clone(),
            (None, _) => "A browser, or an app that names no device".into(),
        };
        let title = format!("{} signed in on a new device", one.person);
        let text = format!(
            "{place}, at {at}. If that was somebody else, change the \
             password and remove the device."
        );
        Message {
            urgent: true,
            page: Some(Page::People.name().into()),
            ..Message::new(Wish::Device, title, text)
        }
    });
    let messages: Vec<Message> = messages.collect();
    all.tell(&messages, |seen| &mut seen.devices_until, until);
    Ok(())
}

/// Tells of new titles, once nothing more is added.
pub async fn titles(
    all: &Connections,
    pool: &PgPool,
    now: DateTime<Utc>,
) -> sqlx::Result<()> {
    let since = all.told_until(|seen| &mut seen.titles_until, now);
    // What somebody keeps for themselves is nobody else's news.
    let films = sqlx::query!(
        r#"SELECT m.title AS "title!",
                  extract(year FROM d.release_date)::int AS year,
                  count(*) OVER () AS "all!",
                  min(m.discovered_at) OVER () AS "first!",
                  max(m.discovered_at) OVER () AS "last!"
           FROM movie_references m
           JOIN libraries l ON l.id = m.library_id
           LEFT JOIN movie_metadata d ON d.movie_id = m.id
           WHERE m.discovered_at > $1 AND l.private_owner_id IS NULL
           ORDER BY m.title
           LIMIT $2"#,
        since,
        NAMES
    )
    .fetch_all(pool)
    .await?;
    let series = sqlx::query!(
        r#"SELECT s.title AS "title!", count(*) AS "episodes!",
                  min(e.season_number) AS "season!",
                  min(e.episode_number) AS "episode!",
                  (sum(count(*)) OVER ())::bigint AS "all!",
                  count(*) OVER () AS "series!",
                  min(min(e.discovered_at)) OVER () AS "first!",
                  max(max(e.discovered_at)) OVER () AS "last!"
           FROM episode_references e
           JOIN series s ON s.id = e.series_id
           JOIN libraries l ON l.id = s.library_id
           WHERE e.discovered_at > $1 AND l.private_owner_id IS NULL
           GROUP BY s.id, s.title
           ORDER BY s.title
           LIMIT $2"#,
        since,
        NAMES
    )
    .fetch_all(pool)
    .await?;
    let times = films.iter().map(|one| (one.first, one.last));
    let times = times.chain(series.iter().map(|one| (one.first, one.last)));
    let times = times.reduce(|a, b| (a.0.min(b.0), a.1.max(b.1)));
    let Some((first, last)) = times else {
        return Ok(());
    };
    if now - first < LONGEST && (now - last < QUIET || is_adding(pool).await?) {
        return Ok(());
    }

    let mut lines = Vec::new();
    for one in &films {
        let year = one.year.map(|year| format!(" ({year})"));
        lines.push(format!("{}{}", one.title, year.unwrap_or_default()));
    }
    for one in &series {
        lines.push(match one.episodes {
            1 => {
                format!("{}: S{:02}E{:02}", one.title, one.season, one.episode)
            }
            some => format!("{}: {some} episodes", one.title),
        });
    }
    let count =
        |number: Option<i64>| u64::try_from(number.unwrap_or(0)).unwrap_or(0);
    let new_films = count(films.first().map(|one| one.all));
    let new_episodes = count(series.first().map(|one| one.all));
    let all_series = count(series.first().map(|one| one.series));
    let more = (new_films + all_series).saturating_sub(lines.len() as u64);
    if more > 0 {
        lines.push(format!("and {more} more"));
    }
    let parts = [
        (new_films, "new film", "new films"),
        (new_episodes, "new episode", "new episodes"),
    ];
    let parts = parts.into_iter().filter(|(count, ..)| *count > 0);
    let parts: Vec<_> = parts
        .map(|(count, one, more)| many(count, one, more))
        .collect();
    let title = capital(&parts.join(" and "));
    let message = Message::new(Wish::Titles, title, lines.join("\n"));
    all.tell(&[message], |seen| &mut seen.titles_until, last);
    Ok(())
}

/// Whether the server is still busy with new files. Artwork and subtitles
/// may come later, and what waits for another try can wait for hours.
async fn is_adding(pool: &PgPool) -> sqlx::Result<bool> {
    let kinds = [
        JobKind::FolderScan,
        JobKind::SeriesResolve,
        JobKind::MediaAnalyze,
        JobKind::EpisodeMatch,
        JobKind::MetadataEnrich,
        JobKind::IndexUpsert,
    ]
    .map(|kind| kind as i16);
    sqlx::query_scalar!(
        r#"SELECT EXISTS (
               SELECT 1 FROM orchestrator_jobs
               WHERE kind = ANY($1)
                 AND (state = 'leased'
                      OR state = 'ready' AND available_at <= now())
           ) AS "any!""#,
        &kinds[..]
    )
    .fetch_one(pool)
    .await
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::SecondsFormat;

    fn need(key: &str, since: DateTime<Utc>) -> Need {
        Need {
            key: key.into(),
            weight: Weight::Attention,
            since: since.to_rfc3339_opts(SecondsFormat::Secs, true),
            title: format!("{key} is gone"),
            detail: String::new(),
            remedy: None,
        }
    }

    /// Looks every 15 seconds for some minutes at trouble that is there
    /// whenever `there` says so. Returns after how many seconds what was told.
    fn told(minutes: i64, there: impl Fn(i64) -> bool) -> Vec<(i64, bool)> {
        let start = DateTime::from_timestamp(1_798_225_080, 0).unwrap();
        let (mut told, mut since) = (BTreeMap::new(), None);
        let mut all = Vec::new();
        for look in 0..minutes * 4 {
            let (seconds, now) =
                (look * 15, start + TimeDelta::seconds(look * 15));
            since = there(seconds).then(|| since.unwrap_or(now));
            let needs = since.map(|since| need("folder:/a", since));
            let needs = needs.into_iter().collect();
            for news in compare(&mut told, needs, now) {
                all.push((seconds, matches!(news, News::Trouble(_))));
            }
        }
        all
    }

    #[test]
    fn trouble_is_told_once_and_so_is_its_end() {
        assert_eq!(told(60, |_| true), [(45, true)]);
        assert_eq!(told(60, |at| at < 30), [], "a disk that woke up");
        let hour = told(60, |at| at < 600);
        assert_eq!(hour, [(45, true), (720, false)]);
        // Gone for a moment is not over.
        assert_eq!(told(60, |at| at % 300 > 60).len(), 1);
    }

    #[test]
    fn only_what_may_pass_by_itself_waits() {
        let now = DateTime::from_timestamp(1_798_225_080, 0).unwrap();
        for (key, waits) in [
            ("folder:5:0", true),
            ("database:silent", true),
            ("room:/cache:closed", true),
            ("kept:trouble", true),
            ("conversion:broken", true),
            ("room:/cache", false),
            ("metadata:refused", false),
            ("jobs:crashed", false),
            ("backup:failed", false),
            ("connection:phone-7abc", false),
        ] {
            let needs = vec![need(key, now)];
            let news = compare(&mut BTreeMap::new(), needs, now);
            assert_eq!(news.is_empty(), waits, "{key}");
        }
    }

    #[test]
    fn nothing_is_well_again_because_it_is_forgotten() {
        let start = DateTime::from_timestamp(1_798_225_080, 0).unwrap();
        for (key, ends) in [
            ("folder:5:0", true),
            ("backup:failed", true),
            ("connection:finder-7abc", true),
            ("jobs:crashed", true),
            ("jobs:upkeep", false),
            ("conversion:broken", false),
        ] {
            let mut told: BTreeMap<String, Told> = BTreeMap::new();
            let mut starts = |hours, needs: &[Need]| {
                let text = serde_json::to_string(&told).unwrap();
                told = serde_json::from_str(&text).unwrap();
                let now = start + TimeDelta::hours(hours);
                compare(&mut told, needs.to_vec(), now).len()
            };
            let need = [need(key, start)];
            assert_eq!([starts(1, &need), starts(2, &need)], [1, 0], "{key}");
            // The first look comes before anybody knows what is wrong.
            assert_eq!([starts(3, &[]), starts(4, &[])], [0, 0], "{key}");
            assert_eq!(starts(5, &need), 0, "{key}");

            let now = start + TimeDelta::hours(6);
            assert_eq!(compare(&mut told, Vec::new(), now), []);
            let over = compare(&mut told, Vec::new(), now + WELL);
            assert_eq!(over.len(), usize::from(ends), "{key}");
        }
    }

    #[test]
    fn a_bad_cable_does_not_fill_a_phone() {
        // Three minutes gone, three minutes there, for six hours.
        let news = told(360, |at| at % 360 >= 180);
        assert!(news.len() <= 6, "{news:?}");
    }

    #[test]
    fn only_what_matters_is_told() {
        let start = Utc::now() - TimeDelta::hours(1);
        let small = Need {
            weight: Weight::Notice,
            ..need("a:b", start)
        };
        let news = compare(&mut BTreeMap::new(), vec![small], Utc::now());
        assert_eq!(news, []);
    }
}
