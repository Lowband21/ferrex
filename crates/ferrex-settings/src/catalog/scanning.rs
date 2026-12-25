//! How the server finds new and changed files.

use super::Rule;

fn threads() -> i64 {
    let threads = std::thread::available_parallelism();
    threads.map_or(1, |threads| threads.get() as i64)
}

section! {
    "scanning", "Scanning", "How Ferrex finds new and changed files.";

    WATCH_MODE: String = "scanning.watch.mode" {
        "Look for changes",
        "Automatic listens to local disks and checks network folders on a timer, because those often do not report changes.",
        Kind::Choice { of: &[
            Choice { value: "automatic", title: "Automatic" },
            Choice { value: "listen", title: "Listen" },
            Choice { value: "timer", title: "Timer" },
        ] },
        Fallback::Text("automatic"),
    }
    WATCH_EVERY: Duration = "scanning.watch.every" {
        "Time between checks",
        "Used when folders are checked on a timer. Shorter finds new files sooner and reads the disks more often.",
        Kind::Time { min: 1_000, max: 86_400_000 },
        Fallback::Text("30s"),
    }
    WATCH_SLOWEST: Duration = "scanning.watch.slowest" {
        "Longest time between checks",
        "A folder that cannot be read is checked less and less often, down to this.",
        Kind::Time { min: 1_000, max: 86_400_000 },
        Fallback::Text("5m"),
        level: Level::Advanced,
    }
    WATCH_SETTLE: Duration = "scanning.watch.settle" {
        "Wait for a file to settle",
        "Collects changes that arrive together, so one download causes one scan.",
        Kind::Time { min: 10, max: 60_000 },
        Fallback::Text("250ms"),
        level: Level::Advanced,
    }
    WATCH_BATCH: usize = "scanning.watch.batch" {
        "Changes handled together",
        "More than this at once leads to a full check of the folder.",
        Kind::Number { min: 1, max: 1_000_000, unit: "changes", automatic: false },
        Fallback::Number(8_192),
        level: Level::Advanced,
    }
    SWEEP: bool = "scanning.sweep.enabled" {
        "Check everything regularly",
        "Finds what listening missed. How often is set for each library.",
        Kind::Switch,
        Fallback::Switch(true),
    }
    SWEEP_FOLDERS: usize = "scanning.sweep.folders" {
        "Folders per regular check",
        "Larger libraries are checked in turns of this size. Raise it if new titles in a large library take several checks to appear.",
        Kind::Number { min: 1, max: 1_000_000, unit: "folders", automatic: false },
        Fallback::Number(512),
        level: Level::Advanced,
    }
    SWEEP_JOBS: usize = "scanning.sweep.jobs" {
        "Waiting work per library",
        "A regular check adds no more than this for one library, so the others get their turn.",
        Kind::Number { min: 1, max: 100_000, unit: "jobs", automatic: false },
        Fallback::Number(128),
        level: Level::Advanced,
    }
    SWEEP_TICK: Duration = "scanning.sweep.tick" {
        "Look for due checks every",
        "The shortest useful interval of a library is at least this long.",
        Kind::Time { min: 1_000, max: 3_600_000 },
        Fallback::Text("1m"),
        level: Level::Advanced,
    }
    SWEEP_AFTER_ERROR: Duration = "scanning.sweep.after_error" {
        "Wait after a failed check",
        "Gives a sleeping disk or a network share time to come back.",
        Kind::Time { min: 1_000, max: 86_400_000 },
        Fallback::Text("5m"),
        level: Level::Advanced,
    }
    SWEEP_STALLED: Duration = "scanning.sweep.stalled" {
        "Treat a scan as stuck after",
        "Counts from its last progress.",
        Kind::Time { min: 60_000, max: 86_400_000 },
        Fallback::Text("30m"),
        level: Level::Advanced,
    }
    MISSING_KEEP: Duration = "scanning.missing.keep" {
        "Keep missing files for",
        "A title stays in the library this long after its file is gone. It protects you when a disk or share is away for a while.",
        Kind::Time { min: 0, max: 7_776_000_000 },
        Fallback::Text("15m"),
    }
    MISSING_CHECK: Duration = "scanning.missing.check" {
        "Settle missing files every",
        "How often Ferrex looks whether the time above is over.",
        Kind::Time { min: 1_000, max: 86_400_000 },
        Fallback::Text("1m"),
        level: Level::Advanced,
    }
    EXTENSIONS: Vec<String> = "scanning.files.videos" {
        "Files that are videos",
        "File endings that Ferrex adds to a library.",
        Kind::List { of: Item::Extension },
        Fallback::List(&[
            "mp4", "mkv", "avi", "mov", "webm", "flv", "wmv", "m4v", "mpg",
            "mpeg", "3gp", "ts", "m2ts", "mts", "ogv",
        ]),
    }
    SKIP_EXTENSIONS: Vec<String> = "scanning.files.skip" {
        "Skip files ending in",
        "For downloads that are still arriving, such as part or tmp.",
        Kind::List { of: Item::Extension },
        Fallback::List(&[]),
    }
    SKIP_PATHS: Vec<String> = "scanning.files.skip_paths" {
        "Skip folders",
        "Patterns such as **/.staging/**.",
        Kind::List { of: Item::Text },
        Fallback::List(&[]),
    }
    FOLDERS_AT_ONCE: usize = "scanning.at_once.folders" {
        "Folders at the same time",
        "More is faster on SSDs and often slower on hard disks.",
        Kind::Number { min: 1, max: 256, unit: "folders", automatic: false },
        Fallback::Number(6),
    }
    FOLDERS_PER_DISK: usize = "scanning.at_once.folders_per_disk" {
        "Folders at the same time per disk",
        "Spares a hard disk when libraries lie on several.",
        Kind::Number { min: 1, max: 256, unit: "folders", automatic: false },
        Fallback::Number(16),
        level: Level::Advanced,
    }
    SERIES_AT_ONCE: usize = "scanning.at_once.series" {
        "Series at the same time",
        "Working out seasons and episodes.",
        Kind::Number { min: 1, max: 64, unit: "series", automatic: false },
        Fallback::Number(2),
        level: Level::Advanced,
    }
    FILES_AT_ONCE: usize = "scanning.at_once.files" {
        "Files read at the same time",
        "Finding out what a video file contains.",
        Kind::Number { min: 1, max: 64, unit: "files", automatic: false },
        Fallback::Number(2),
        level: Level::Advanced,
    }
    METADATA_AT_ONCE: usize = "scanning.at_once.metadata" {
        "Titles looked up at the same time",
        "The provider slows down servers that ask too much.",
        Kind::Number { min: 1, max: 64, unit: "titles", automatic: false },
        Fallback::Number(4),
        level: Level::Advanced,
    }
    INDEX_AT_ONCE: usize = "scanning.at_once.index" {
        "Titles stored at the same time",
        "Writing finished titles into the library.",
        Kind::Number { min: 1, max: 64, unit: "titles", automatic: false },
        Fallback::Number(1),
        level: Level::Advanced,
    }
    ARTWORK_AT_ONCE: usize = "scanning.at_once.artwork" {
        "Artwork jobs at the same time",
        "Fetching the pictures of new titles.",
        Kind::Number { min: 1, max: 64, unit: "jobs", automatic: false },
        Fallback::Number(4),
        level: Level::Advanced,
    }
    REQUESTS_PER_SECOND: u32 = "scanning.at_once.requests" {
        "Requests to the provider per second",
        "Stay below what your key allows.",
        Kind::Number { min: 1, max: 1_000, unit: "requests", automatic: false },
        Fallback::Number(100),
        level: Level::Advanced,
    }
    LOOKUPS: usize = "scanning.at_once.lookups" {
        "Room for lookups",
        "How many lookups may be under way in all, whatever they are for.",
        Kind::Number { min: 1, max: 1_024, unit: "lookups", automatic: false },
        Fallback::Machine {
            value: || Value::Number(threads() * 2),
            says: "two for each processor thread",
        },
        level: Level::Advanced,
    }
    ATTEMPTS: u16 = "scanning.retry.attempts" {
        "Tries before giving up",
        "What still fails after this is listed as a problem.",
        Kind::Number { min: 1, max: 100, unit: "tries", automatic: false },
        Fallback::Number(5),
        level: Level::Advanced,
    }
    RETRY_FIRST: Duration = "scanning.retry.first" {
        "Wait before the second try",
        "Every further wait is longer.",
        Kind::Time { min: 100, max: 3_600_000 },
        Fallback::Text("2s"),
        level: Level::Advanced,
    }
    RETRY_LONGEST: Duration = "scanning.retry.longest" {
        "Longest wait between tries",
        "Waits do not grow beyond this.",
        Kind::Time { min: 100, max: 86_400_000 },
        Fallback::Text("5m"),
        level: Level::Advanced,
    }
    JOB_TIME: Duration = "scanning.retry.job_time" {
        "Longest time for one job",
        "A job that takes longer is stopped and tried again.",
        Kind::Time { min: 60_000, max: 86_400_000 },
        Fallback::Text("30m"),
        level: Level::Advanced,
    }
}

pub(super) const RULES: &[Rule] = &[
    Rule {
        key: "scanning.watch.slowest",
        broken: |settings| {
            settings.get(&WATCH_SLOWEST) < settings.get(&WATCH_EVERY)
        },
        message: "must not be shorter than the time between checks",
    },
    Rule {
        key: "scanning.retry.longest",
        broken: |settings| {
            settings.get(&RETRY_LONGEST) < settings.get(&RETRY_FIRST)
        },
        message: "must not be shorter than the wait before the second try",
    },
];
