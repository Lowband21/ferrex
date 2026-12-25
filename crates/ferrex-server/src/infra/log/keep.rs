//! Keeps what was logged lately, so that the console can show it.
//!
//! The latest lines are in memory. They are also written to a small file in
//! the server's home, because the lines right before a crash are the ones
//! that somebody wants to read after it.

use super::secrets;
use chrono::{SecondsFormat, Utc};
use ferrex_console::log::{Level, Line, PAGE, Page, Question};
use std::{
    collections::{BTreeSet, VecDeque},
    fmt,
    fs::{self, File},
    io::{self, Read, Seek, SeekFrom, Write},
    path::{Path, PathBuf},
    sync::{Mutex, MutexGuard, PoisonError},
    time::Duration,
};
use tokio_util::sync::CancellationToken;
use tracing::{
    Event, Subscriber,
    field::{Field, Visit},
};
use tracing_subscriber::layer::{Context, Layer};

/// How many lines the console can go back.
const KEPT: usize = 10_000;
/// A file this large makes room for a new one. One older file stays.
const FILE: u64 = 8 << 20;
/// How long a line waits before it is written to the file.
const PAUSE: Duration = Duration::from_secs(1);

static KEEPER: Keeper = Keeper(Mutex::new(Kept::new()));

/// The lines that this process wrote and those from before it started.
#[derive(Debug)]
pub struct Keeper(Mutex<Kept>);

#[derive(Debug)]
struct Kept {
    lines: VecDeque<Line>,
    last: u64,
    /// The number of the last line that is in the file.
    written: u64,
}

impl Kept {
    const fn new() -> Self {
        Self {
            lines: VecDeque::new(),
            last: 0,
            written: 0,
        }
    }
}

/// The log of this process.
pub fn keeper() -> &'static Keeper {
    &KEEPER
}

impl Keeper {
    /// Lines for someone who looks at the log, the latest last.
    pub fn page(&self, question: &Question) -> Page {
        let kept = self.kept();
        // Whoever follows the log must not miss the oldest of the new ones.
        let wanted = |line: &&Line| question.wants(line);
        let mut lines: Vec<Line>;
        let mut more = false;
        if question.after.is_some() {
            lines = kept
                .lines
                .iter()
                .filter(wanted)
                .take(PAGE)
                .cloned()
                .collect();
        } else {
            let mut found = kept.lines.iter().rev().filter(wanted);
            lines = found.by_ref().take(PAGE).cloned().collect();
            more = found.next().is_some();
            lines.reverse();
        }
        let last = match lines.last() {
            Some(line) if lines.len() == PAGE && question.after.is_some() => {
                line.id
            }
            _ => kept.last,
        };
        let parts: BTreeSet<_> = kept.lines.iter().map(|l| &l.part).collect();
        let parts = parts.into_iter().cloned().collect();
        Page {
            lines,
            last,
            more,
            parts,
        }
    }

    /// The latest lines, the latest last.
    pub fn latest(&self, count: usize) -> Vec<Line> {
        let kept = self.kept();
        let first = kept.lines.len().saturating_sub(count);
        kept.lines.iter().skip(first).cloned().collect()
    }

    fn add(&self, mut line: Line) {
        let mut kept = self.kept();
        kept.last += 1;
        line.id = kept.last;
        kept.lines.push_back(line);
        if kept.lines.len() > KEPT {
            kept.lines.pop_front();
        }
    }

    /// Puts the lines from before the start in front of those since.
    fn remember(&self, older: Vec<Line>) {
        let Some(before) = older.last().map(|line| line.id) else {
            return;
        };
        let mut kept = self.kept();
        for line in &mut kept.lines {
            line.id += before;
        }
        kept.last += before;
        kept.written += before;
        for line in older.into_iter().rev() {
            if kept.lines.len() >= KEPT {
                break;
            }
            kept.lines.push_front(line);
        }
    }

    /// What is not in the file yet.
    fn unwritten(&self) -> (String, u64) {
        let kept = self.kept();
        let new = kept.lines.iter().filter(|line| line.id > kept.written);
        let text = new
            .filter_map(|line| serde_json::to_string(line).ok())
            .fold(String::new(), |text, line| text + &line + "\n");
        (text, kept.last)
    }

    fn write(&self, file: &Path) -> io::Result<()> {
        let (text, last) = self.unwritten();
        if text.is_empty() {
            return Ok(());
        }
        if fs::metadata(file).is_ok_and(|about| about.len() > FILE) {
            fs::rename(file, older(file))?;
        }
        let mut options = fs::OpenOptions::new();
        options.read(true).append(true).create(true);
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
        let mut file = options.open(file)?;
        // After a crash, the next line must not join the one it cut off.
        let start = if ends_a_line(&mut file)? { "" } else { "\n" };
        file.write_all(format!("{start}{text}").as_bytes())?;
        self.kept().written = last;
        Ok(())
    }

    fn kept(&self) -> MutexGuard<'_, Kept> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// Whether whatever was written last is complete.
fn ends_a_line(file: &mut File) -> io::Result<bool> {
    if file.metadata()?.len() == 0 {
        return Ok(true);
    }
    let mut last = [0];
    file.seek(SeekFrom::End(-1))?;
    file.read_exact(&mut last)?;
    Ok(last == *b"\n")
}

fn older(file: &Path) -> PathBuf {
    file.with_extension("1.jsonl")
}

/// The file in the server's home.
fn file(home: &Path) -> PathBuf {
    home.join("logs/server.jsonl")
}

/// Brings back what was logged before the start.
pub fn remember(home: &Path) {
    let file = file(home);
    let mut lines = read(&older(&file));
    lines.extend(read(&file));
    // Numbers start anew if someone deletes one of the files in between.
    let mut last = 0;
    lines.retain(|line| {
        let later = line.id > last;
        last = last.max(line.id);
        later
    });
    KEEPER.remember(lines);
}

/// The lines at the end of a file.
fn read(file: &Path) -> Vec<Line> {
    let tail = || -> io::Result<Vec<u8>> {
        let mut file = File::open(file)?;
        let length = file.metadata()?.len();
        file.seek(SeekFrom::Start(length.saturating_sub(FILE)))?;
        let mut bytes = Vec::new();
        file.read_to_end(&mut bytes)?;
        Ok(bytes)
    };
    // A line that is cut off at either end is not readable and is left out.
    tail()
        .unwrap_or_default()
        .split(|byte| *byte == b'\n')
        .filter_map(|line| serde_json::from_slice(line).ok())
        .collect()
}

/// Writes the log to its file until the server stops.
pub async fn write(home: PathBuf, stop: CancellationToken) {
    let file = file(&home);
    let folder = file.parent().map(Path::to_path_buf).unwrap_or_default();
    let mut worked = true;
    loop {
        let stopping = tokio::time::timeout(PAUSE, stop.cancelled()).await;
        let (folder, file) = (folder.clone(), file.clone());
        let written = tokio::task::spawn_blocking(move || {
            fs::create_dir_all(folder).and_then(|()| KEEPER.write(&file))
        });
        match written.await {
            Ok(Ok(())) => worked = true,
            // Saying it every second would only fill the log.
            Ok(Err(error)) if worked => {
                worked = false;
                tracing::warn!(%error, "the log cannot be written to its file");
            }
            _ => {}
        }
        if stopping.is_ok() {
            return;
        }
    }
}

/// Hands every line to the keeper.
#[derive(Debug, Clone, Copy)]
pub struct Keeping;

impl<S: Subscriber> Layer<S> for Keeping {
    fn on_event(&self, event: &Event<'_>, _: Context<'_, S>) {
        let about = event.metadata();
        let level = match *about.level() {
            tracing::Level::ERROR => Level::Error,
            tracing::Level::WARN => Level::Warn,
            tracing::Level::INFO => Level::Info,
            tracing::Level::DEBUG => Level::Debug,
            tracing::Level::TRACE => Level::Trace,
        };
        let mut said = Said::default();
        event.record(&mut said);
        KEEPER.add(Line {
            id: 0,
            at: Utc::now().to_rfc3339_opts(SecondsFormat::Millis, true),
            level,
            part: part(about.target()),
            text: secrets::hide(&said.text),
            about: said
                .about
                .into_iter()
                .map(|(name, value)| {
                    let value = secrets::hide_in(&name, &value);
                    (name, value)
                })
                .collect(),
        });
    }
}

#[derive(Debug, Default)]
struct Said {
    text: String,
    about: Vec<(String, String)>,
}

impl Said {
    fn add(&mut self, field: &Field, value: String) {
        if field.name() == "message" {
            self.text = value;
        } else {
            self.about.push((field.name().into(), value));
        }
    }
}

impl Visit for Said {
    fn record_str(&mut self, field: &Field, value: &str) {
        self.add(field, value.into());
    }

    fn record_debug(&mut self, field: &Field, value: &dyn fmt::Debug) {
        self.add(field, format!("{value:?}"));
    }

    fn record_error(
        &mut self,
        field: &Field,
        value: &(dyn std::error::Error + 'static),
    ) {
        // The cause is usually what one wants to know.
        let mut text = value.to_string();
        let mut cause = value.source();
        while let Some(error) = cause {
            let more = error.to_string();
            if !text.contains(&more) {
                text = format!("{text}: {more}");
            }
            cause = error.source();
        }
        self.add(field, text);
    }
}

/// The first of these that a module's path contains names its part.
const PARTS: [(&str, &str); 25] = [
    ("scan", "scan"),
    ("orchestration", "scan"),
    ("tmdb", "metadata"),
    ("providers", "metadata"),
    ("metadata", "metadata"),
    ("image", "artwork"),
    ("artwork", "artwork"),
    ("thumbnail", "artwork"),
    ("playback", "playback"),
    ("transcod", "playback"),
    ("stream", "playback"),
    ("setup", "sign in"),
    ("auth", "sign in"),
    ("users", "sign in"),
    ("attempts", "sign in"),
    ("settings", "settings"),
    ("ferrexctl", "settings"),
    ("intelligence", "discovery"),
    ("discovery", "discovery"),
    ("channel", "channels"),
    ("direct", "remote access"),
    ("remote", "remote access"),
    ("iroh", "remote access"),
    ("database", "database"),
    ("sqlx", "database"),
];

fn part(target: &str) -> String {
    let known = PARTS.iter().find(|(path, _)| target.contains(path));
    match known {
        Some((_, part)) => (*part).into(),
        None if target.starts_with("ferrex") => "server".into(),
        // A library that nobody thought of is named as it is.
        None => target.split("::").next().unwrap_or(target).into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line(id: u64, text: &str) -> Line {
        Line {
            id,
            at: "2026-01-02T03:04:05.678Z".into(),
            level: Level::Info,
            part: "scan".into(),
            text: text.into(),
            about: Vec::new(),
        }
    }

    fn keeper() -> Keeper {
        Keeper(Mutex::new(Kept::new()))
    }

    fn ids(page: &Page) -> Vec<u64> {
        page.lines.iter().map(|line| line.id).collect()
    }

    #[test]
    fn the_log_goes_on_after_a_restart() {
        let home = tempfile::tempdir().unwrap();
        let file = home.path().join("server.jsonl");
        let first = keeper();
        first.add(line(0, "one"));
        first.add(line(0, "two"));
        first.write(&file).unwrap();
        first.add(line(0, "three"));
        first.write(&file).unwrap();
        // The power went out in the middle of a line.
        let mut end = fs::OpenOptions::new().append(true).open(&file).unwrap();
        end.write_all(b"{\"id\":4,\"at").unwrap();

        let second = keeper();
        second.add(line(0, "started again"));
        second.remember(read(&file));
        let page = second.page(&Question::default());
        assert_eq!(ids(&page), [1, 2, 3, 4]);
        assert_eq!(page.lines[3].text, "started again");
        second.write(&file).unwrap();
        let texts: Vec<_> = read(&file).into_iter().map(|l| l.text).collect();
        assert_eq!(texts, ["one", "two", "three", "started again"]);
    }

    #[test]
    fn whoever_follows_a_busy_log_misses_nothing() {
        let keeper = keeper();
        for number in 0..PAGE + 20 {
            keeper.add(line(0, &number.to_string()));
        }
        let first = keeper.page(&Question {
            after: Some(0),
            ..Default::default()
        });
        assert_eq!((first.lines.len(), first.last), (PAGE, PAGE as u64));
        let after = Some(first.last);
        let next = keeper.page(&Question {
            after,
            ..Default::default()
        });
        assert_eq!((next.lines.len(), next.last), (20, PAGE as u64 + 20));

        let latest = keeper.page(&Question::default());
        assert!(latest.more);
        assert_eq!(latest.lines[0].id, 21);
        let before = Some(latest.lines[0].id);
        let back = keeper.page(&Question {
            before,
            ..Default::default()
        });
        assert_eq!((ids(&back).len(), back.more), (20, false));
    }

    #[test]
    fn parts_have_names_that_people_know() {
        let named = [
            ("ferrex_core::domain::scan::orchestration::budget", "scan"),
            (
                "ferrex_core::infra::media::providers::tmdb_api_provider",
                "metadata",
            ),
            ("ferrex_server::infra::middleware::attempts", "sign in"),
            ("ferrex_server", "server"),
            ("hyper::proto::h1", "hyper"),
        ];
        for (target, name) in named {
            assert_eq!(part(target), name, "{target}");
        }
    }
}
