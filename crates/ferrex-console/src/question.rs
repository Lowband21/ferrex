//! Questions before something that cannot be taken back.

use ferrex_api_types::api::types::playback::WatchingKey;

/// Something that waits for a yes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Question {
    /// Ends what someone watches.
    Stop {
        /// Who and what.
        key: WatchingKey,
        /// Their name.
        person: String,
        /// What they watch.
        title: String,
    },
    /// Replaces everything with a backup.
    Restore {
        /// The backup.
        name: String,
        /// When it was made, in words.
        made: String,
    },
    /// Deletes a backup.
    RemoveBackup {
        /// The backup.
        name: String,
        /// When it was made, in words.
        made: String,
    },
}

impl Question {
    /// Names the button that it belongs to.
    pub fn about(&self) -> String {
        match self {
            Self::Stop { key, .. } => format!("stop {} {}", key.user, key.file),
            Self::Restore { name, .. } => format!("restore {name}"),
            Self::RemoveBackup { name, .. } => format!("remove {name}"),
        }
    }

    /// The question itself.
    pub fn title(&self) -> String {
        match self {
            Self::Stop { title, .. } => format!("Stop {title}?"),
            Self::Restore { made, .. } => {
                format!("Go back to the backup from {made}?")
            }
            Self::RemoveBackup { made, .. } => {
                format!("Delete the backup from {made}?")
            }
        }
    }

    /// What a yes leads to.
    pub fn consequence(&self) -> String {
        match self {
            Self::Stop { person, .. } => format!(
                "{person} sees that an administrator stopped it, and can \
                 start it again in a minute."
            ),
            Self::Restore { .. } => "Everything is as it was then: history, \
                 collections, accounts and settings. The server backs up how \
                 it is now first, and is away for a minute or two."
                .into(),
            Self::RemoveBackup { .. } => {
                "The file is gone for good. The others stay.".into()
            }
        }
    }

    /// The word for yes.
    pub fn yes(&self) -> &'static str {
        match self {
            Self::Stop { .. } => "Stop",
            Self::Restore { .. } => "Restore",
            Self::RemoveBackup { .. } => "Delete",
        }
    }
}
