//! Questions before something that cannot be taken back.

use crate::{connections::Part, libraries::REMEMBERED_DAYS, shares::Stage};
use ferrex_api_types::api::types::playback::WatchingKey;
use uuid::Uuid;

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
    /// Signs somebody out everywhere.
    SignOut {
        /// The account.
        id: Uuid,
        /// Their name.
        name: String,
    },
    /// Deletes an account.
    RemoveAccount {
        /// The account.
        id: Uuid,
        /// Their name.
        name: String,
    },
    /// Signs one device out.
    RemoveDevice {
        /// Whose it is.
        account: Uuid,
        /// The device.
        id: Uuid,
        /// What it is called.
        name: String,
    },
    /// Forgets a library.
    RemoveLibrary {
        /// The library.
        id: Uuid,
        /// Its name.
        name: String,
    },
    /// Forgets what is in a library and scans it from the start.
    ResetLibrary {
        /// The library.
        id: Uuid,
        /// Its name.
        name: String,
    },
    /// Deletes every account and library.
    StartFromNothing,
    /// Deletes a backup.
    RemoveBackup {
        /// The backup.
        name: String,
        /// When it was made, in words.
        made: String,
    },
    /// Ends a connection.
    Disconnect {
        /// What kind of connection it is.
        part: Part,
        /// Its id.
        id: String,
        /// What people call it.
        name: String,
    },
    /// Takes nothing more from a source, and gives back what it has brought.
    LeaveSource {
        /// The source.
        id: Uuid,
        /// Its name.
        name: String,
        /// Whether it is a friend's server.
        friend: bool,
    },
    /// Shares nothing more with a friend's server.
    EndShare {
        /// The share.
        id: Uuid,
        /// What it is called, or who asks to get in.
        name: String,
        /// How far it is.
        stage: Stage,
    },
    /// Goes on to something else, although this would be lost.
    Leave(Lost),
}

/// What would be lost if somebody went on to something else now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Lost {
    /// Something typed or chosen that nobody has saved, in words.
    Typed(String),
    /// The same, while it is on its way to the server.
    Sent(String),
    /// A key or an address that can be seen only once.
    New,
    /// Settings that nobody has applied.
    Settings,
}

impl Question {
    /// Names the button that it belongs to.
    pub fn about(&self) -> String {
        match self {
            Self::Stop { key, .. } => format!("stop {} {}", key.user, key.file),
            Self::Restore { name, .. } => format!("restore {name}"),
            Self::SignOut { id, .. } => format!("sign out {id}"),
            Self::RemoveAccount { id, .. }
            | Self::RemoveDevice { id, .. }
            | Self::RemoveLibrary { id, .. } => format!("remove {id}"),
            Self::ResetLibrary { id, .. } => format!("reset {id}"),
            Self::RemoveBackup { name, .. } => format!("remove {name}"),
            Self::StartFromNothing => "start from nothing".into(),
            Self::Disconnect { id, .. } => format!("disconnect {id}"),
            Self::LeaveSource { id, .. } => format!("disconnect {id}"),
            Self::EndShare { id, .. } => format!("end {id}"),
            Self::Leave(_) => "leave".into(),
        }
    }

    /// The question itself.
    pub fn title(&self) -> String {
        match self {
            Self::Stop { title, .. } => format!("Stop {title}?"),
            Self::Restore { made, .. } => {
                format!("Go back to the backup from {made}?")
            }
            Self::SignOut { name, .. } => {
                format!("Sign {name} out everywhere?")
            }
            Self::RemoveAccount { name, .. } => {
                format!("Delete the account of {name}?")
            }
            Self::RemoveDevice { name, .. } => format!("Sign {name} out?"),
            Self::RemoveLibrary { name, .. } => {
                format!("Delete the library {name}?")
            }
            Self::ResetLibrary { name, .. } => {
                format!("Scan {name} from the start?")
            }
            Self::RemoveBackup { made, .. } => {
                format!("Delete the backup from {made}?")
            }
            Self::StartFromNothing => "Start from nothing?".into(),
            Self::Disconnect { part, name, .. } => match part {
                Part::Key => format!("Revoke the key of {name}?"),
                Part::Target => format!("Send nothing more to {name}?"),
                _ => format!("Disconnect {name}?"),
            },
            Self::LeaveSource { name, .. } => format!("Disconnect {name}?"),
            Self::EndShare { name, stage, .. } => match stage {
                Stage::Invited => {
                    format!("Take the invitation of {name} back?")
                }
                Stage::Asked => format!("Refuse {name}?"),
                _ => format!("End the share {name} for good?"),
            },
            Self::Leave(Lost::Sent(_)) => "Leave before it is saved?".into(),
            Self::Leave(Lost::New) => "Leave without copying it?".into(),
            Self::Leave(_) => "Leave without saving?".into(),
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
            Self::SignOut { .. } => {
                "Every device asks for the password again. What plays now \
                 stops within a minute."
                    .into()
            }
            Self::RemoveAccount { .. } => {
                "Their history, places in films, collections and channels go \
                 with it. To keep them, let the account only not sign in."
                    .into()
            }
            Self::RemoveDevice { .. } => {
                "It asks for the password when somebody uses it again.".into()
            }
            Self::RemoveLibrary { .. } => format!(
                "Your files stay where they are. Ferrex forgets all it knows \
                 about them. If you add the same folders again within \
                 {REMEMBERED_DAYS} days, people find their places, \
                 collections and channels as they left them."
            ),
            Self::ResetLibrary { .. } => {
                "Your files and the library's settings stay. Ferrex forgets \
                 all it knows about the files and finds everything again. \
                 That can take hours, and what plays from it now stops. \
                 People's places, collections and channels come back with \
                 the titles."
                    .into()
            }
            Self::RemoveBackup { .. } => {
                "The file is gone for good. The others stay.".into()
            }
            Self::StartFromNothing => {
                "Every account and library goes, with all that anybody \
                 watched, collected or set up. Private libraries of others go \
                 as well, if there are any. The server makes a backup first \
                 and starts again. Its settings, connections and the record \
                 of changes stay, but keys for other programs stop working. \
                 Then it asks for a new administrator, with the code from its \
                 log. Your films and series stay where they are."
                    .into()
            }
            Self::Disconnect { part, .. } => {
                let words = match part {
                    Part::Key => {
                        "The next request with it is refused. Nobody can \
                         bring it back, but you can make a new one."
                    }
                    Part::Target => {
                        "Messages that still wait for it are thrown away."
                    }
                    _ => {
                        "Ferrex hears nothing more from it, and takes out \
                         what it has entered there itself. New titles still \
                         get into the library, but only with the regular \
                         scans."
                    }
                };
                words.into()
            }
            Self::LeaveSource { friend, .. } => {
                let forgets = match friend {
                    true => {
                        "Its rules are forgotten, and it takes a new \
                         invitation to connect it again."
                    }
                    false => {
                        "Its rules, its user name and its password are \
                         forgotten."
                    }
                };
                format!(
                    "Titles that only it has leave your libraries. What \
                     people watched stays, and is there again if the titles \
                     come back. {forgets}"
                )
            }
            Self::EndShare { stage, .. } => match stage {
                Stage::Invited => "Nobody can use it any more.".into(),
                Stage::Asked => "It gets nothing from here, and nobody can \
                     use the invitation again."
                    .into(),
                Stage::Paused => "Your titles leave the lists of the other \
                     server. What people there have watched stays known. The \
                     share cannot go on after that."
                    .into(),
                _ => "Your titles leave the lists of the other server. \
                      Films that run there stop once their players have used \
                      up what they have loaded. What people there have \
                      watched stays known. The share cannot go on after \
                      that. To stop it for a while, switch it off instead."
                    .into(),
            },
            Self::Leave(Lost::Typed(what)) => {
                format!("{what} is not saved yet, and would be lost.")
            }
            Self::Leave(Lost::Sent(what)) => format!(
                "{what} is still being saved, and would be lost if that fails."
            ),
            Self::Leave(Lost::New) => "What was just made can be seen only \
                 once. Copy it first."
                .into(),
            Self::Leave(Lost::Settings) => "What you changed in the settings \
                 is not applied yet, and would be lost."
                .into(),
        }
    }

    /// The word for yes.
    pub fn yes(&self) -> &'static str {
        match self {
            Self::Stop { .. } => "Stop",
            Self::Restore { .. } => "Restore",
            Self::SignOut { .. } | Self::RemoveDevice { .. } => "Sign out",
            Self::ResetLibrary { .. } => "Forget and scan",
            Self::StartFromNothing => "Delete everything",
            Self::Disconnect { part, .. } => match part {
                Part::Key => "Revoke",
                Part::Program => "Disconnect",
                _ => "Delete",
            },
            Self::LeaveSource { .. } => "Disconnect",
            Self::EndShare { stage, .. } => match stage {
                Stage::Invited => "Take it back",
                Stage::Asked => "Refuse",
                _ => "End it",
            },
            Self::RemoveBackup { .. }
            | Self::RemoveAccount { .. }
            | Self::RemoveLibrary { .. } => "Delete",
            Self::Leave(_) => "Leave",
        }
    }
}
