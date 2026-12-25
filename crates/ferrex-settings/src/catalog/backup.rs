//! Copies of everything that cannot be found out again.

section! {
    "backup", "Backups", "Copies of the database and the server's own files.";

    DAILY: bool = "backup.daily" {
        "Back up every day",
        "Watch history, collections, channels, artwork and accounts come back from a backup if the database is lost.",
        Kind::Switch,
        Fallback::Switch(true),
        applies: Applies::AtOnce,
    }
    HOUR: u32 = "backup.hour" {
        "Hour of the day",
        "The server is a little busier for a minute or two. If it is off at this hour, it catches up later.",
        Kind::Number { min: 0, max: 23, unit: "o'clock", automatic: false },
        Fallback::Number(4),
        applies: Applies::AtOnce,
    }
    KEEP: usize = "backup.keep" {
        "Daily backups to keep",
        "Older ones are removed. Those that you make yourself stay until you remove them.",
        Kind::Number { min: 1, max: 365, unit: "days", automatic: false },
        Fallback::Number(14),
        applies: Applies::AtOnce,
    }
    FOLDER: Option<PathBuf> = "backup.folder" {
        "Backup folder",
        "Another disk than the database's protects against a broken disk as well. Leave it empty to keep backups next to the settings.",
        Kind::Path { folder: true, optional: true },
        Fallback::Text(""),
        applies: Applies::AtOnce,
    }
}
