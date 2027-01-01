//! Other programs that work with the server.

pub mod draft;
pub mod shown;

pub use shown::Part;

use crate::libraries::Kind;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// Everything that is connected.
pub const CONNECTIONS: &str = "/api/v1/admin/connections";
/// A POST with a [`WantedKey`] makes a key. The answer is a [`NewKey`].
pub const KEYS: &str = "/api/v1/admin/connections/keys";
/// One of them. DELETE revokes it.
pub const KEY: &str = "/api/v1/admin/connections/keys/{id}";
/// A POST with a [`WantedTarget`] adds a place that messages go to.
pub const TARGETS: &str = "/api/v1/admin/connections/notify";
/// One of them. PUT changes it to a [`WantedTarget`], DELETE removes it.
pub const TARGET: &str = "/api/v1/admin/connections/notify/{id}";
/// Sends a message to a [`Trial`], whether or not it is saved.
pub const TRY_TARGET: &str = "/api/v1/admin/connections/notify/try";
/// A POST with a [`WantedProgram`] connects a program that brings films or
/// series. The answer is [`Connected`].
pub const PROGRAMS: &str = "/api/v1/admin/connections/programs";
/// One of them. PUT changes it to a [`WantedProgram`], and the answer is
/// [`Connected`]. DELETE disconnects it, and the answer is [`Parted`].
pub const PROGRAM: &str = "/api/v1/admin/connections/programs/{id}";
/// A POST finds out whether it works, and puts right what it can. If it does
/// not, the refusal says why.
pub const TRY_PROGRAM: &str = "/api/v1/admin/connections/programs/{id}/try";
/// Looks at the program of a [`Visit`] without connecting it. The answer is a
/// [`Sight`]. Without an address, it only says where a program may find this
/// server.
pub const VISIT: &str = "/api/v1/admin/connections/programs/look";
/// Where a connected program tells what it did, with a key of its own. Any
/// message will do that names a folder or a file.
pub const EVENTS: &str = "/api/v1/connections/{id}/events";
/// What the field is called that says where a program finds this server. The
/// server names it when somebody has to fill it in.
pub const REACH: &str = "It finds Ferrex at";
/// The code of a refusal because a program cannot reach this server. An
/// address in that field can help.
pub const CUT_OFF: &str = "program_is_cut_off";
/// The longest name that something may have.
pub const LONGEST_NAME: usize = 60;

/// What the console knows about other programs.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Connections {
    /// The file that they are kept in.
    pub file: String,
    /// Keys that other programs use here, by their names.
    pub keys: Vec<Key>,
    /// Music libraries an administrator can expose through a separate read-only key.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub music_sources: Vec<(uuid::Uuid, String)>,
    /// Where messages go, by their names.
    pub targets: Vec<Target>,
    /// Programs that bring films and series, by their names.
    pub programs: Vec<Program>,
}

/// A key that another program uses here.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Key {
    /// Its name in addresses, which stays the same.
    pub id: String,
    /// What people call it.
    pub name: String,
    /// What it opens.
    pub may: May,
    /// When it was made, unless somebody wrote it into the file by hand.
    pub made_at: Option<String>,
    /// Who made it.
    pub made_by: Option<String>,
    /// When it was used last, if ever.
    pub used: Option<Used>,
    /// Why it does not work any more.
    pub problem: Option<String>,
}

/// What a key opens.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(from = "String", into = "String")]
pub enum May {
    /// How the server is and what it does.
    Look,
    /// The same, and having libraries scanned.
    Scan,
    /// What an administrator may do, except about people.
    Everything,
    /// Read music from one ordinary library via the OpenSubsonic routes only.
    Music(uuid::Uuid),
    /// Something a newer server knows.
    Unknown,
}

impl From<String> for May {
    fn from(value: String) -> Self {
        match value.as_str() {
            "look" => Self::Look,
            "scan" => Self::Scan,
            "everything" => Self::Everything,
            text => text
                .strip_prefix("music:")
                .and_then(|s| s.parse::<uuid::Uuid>().ok())
                .filter(|id| !id.is_nil())
                .map_or(Self::Unknown, Self::Music),
        }
    }
}

impl From<May> for String {
    fn from(value: May) -> Self {
        match value {
            May::Look => "look".into(),
            May::Scan => "scan".into(),
            May::Everything => "everything".into(),
            May::Music(id) => format!("music:{id}"),
            May::Unknown => "unknown".into(),
        }
    }
}

impl May {
    /// Scope controls appear only when there are enabled, visible libraries.
    pub fn levels(music: &[(uuid::Uuid, String)]) -> Vec<(Self, String)> {
        Self::ALL
            .into_iter()
            .map(|may| (may, may.title().to_owned()))
            .chain(music.iter().map(|(id, name)| {
                (Self::Music(*id), format!("Music · {name}"))
            }))
            .collect()
    }

    /// Those to choose from, the least first.
    pub const ALL: [Self; 3] = [Self::Look, Self::Scan, Self::Everything];

    /// What to call it.
    pub fn title(self) -> &'static str {
        match self {
            Self::Look => "Look",
            Self::Scan => "Look and scan",
            Self::Everything => "Everything",
            Self::Music(_) => "OpenSubsonic · read music",
            Self::Unknown => "Unknown",
        }
    }

    /// What a program can do with it, in a sentence.
    pub fn help(self) -> &'static str {
        match self {
            Self::Look => {
                "Sees whether the server is well, who is watching, what it \
                 works on and which libraries it has, and changes nothing"
            }
            Self::Scan => "Sees the same, and has libraries scanned",
            Self::Everything => {
                "Does what an administrator may do, except change accounts \
                 and how people sign in, make keys, restore backups and \
                 erase the server"
            }
            Self::Music(_) => {
                "Lets Music Assistant browse and stream one Music library. Use this as its API token over HTTPS. Keep query strings out of proxy logs."
            }
            Self::Unknown => "Update this app to see what it does",
        }
    }
}

/// When something was used, and where that came from.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Used {
    /// When.
    pub at: String,
    /// The address on the network.
    pub from: Option<String>,
    /// What the program calls itself, such as `curl/8.5.0`.
    pub by: Option<String>,
}

/// What somebody wants a new key to be.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WantedKey {
    /// What to call it, such as the program that uses it.
    pub name: String,
    /// What it opens.
    pub may: May,
}

/// A key that was just made. Nobody can see it again.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NewKey {
    /// Its name in addresses.
    pub id: String,
    /// The key itself, to copy it into the other program.
    pub key: String,
}

impl std::fmt::Debug for NewKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("NewKey")
            .field("id", &self.id)
            .finish_non_exhaustive()
    }
}

/// A place that messages go to. Its password is not part of it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Target {
    /// Its name in addresses, which stays the same.
    pub id: String,
    /// What people call it, such as `Anna's phone`.
    pub name: String,
    /// How messages get there.
    pub by: By,
    /// Where that is. The part of a Discord address that opens it is left
    /// out.
    pub address: String,
    /// Who signs in there.
    pub user: String,
    /// Whether it has a password or a token.
    pub has_password: bool,
    /// Whom an email is from.
    pub from: String,
    /// Whom an email goes to.
    pub to: Vec<String>,
    /// What it hears of.
    pub wants: Vec<Wish>,
    /// When a message arrived there last.
    pub arrived_at: Option<String>,
    /// How many messages wait because they cannot be delivered.
    pub waiting: usize,
    /// Why they cannot be delivered.
    pub problem: Option<String>,
}

/// What somebody wants such a place to be.
#[derive(Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct WantedTarget {
    /// What to call it.
    pub name: String,
    /// How messages get there.
    pub by: By,
    /// Where that is: `https://ntfy.sh/a-topic`, the address of a webhook, or
    /// a mail server with its port, such as `mail.example.org:587`.
    pub address: String,
    /// Who signs in there, if somebody has to.
    pub user: String,
    /// The password or token. Without one, a place that is there already
    /// keeps the one it has.
    pub password: Option<String>,
    /// Whom an email is from.
    pub from: String,
    /// Whom an email goes to.
    pub to: Vec<String>,
    /// What it hears of.
    pub wants: Vec<Wish>,
}

impl std::fmt::Debug for WantedTarget {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("WantedTarget")
            .field("name", &self.name)
            .field("by", &self.by)
            .finish_non_exhaustive()
    }
}

/// Something to try before or after it is saved.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Trial {
    /// The place that it changes, if it is one that is there already.
    pub id: Option<String>,
    /// What to try.
    pub target: WantedTarget,
}

/// How messages get somewhere.
#[derive(
    Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum By {
    /// To a phone, through a topic of ntfy.
    #[default]
    Ntfy,
    /// Into a channel of Discord.
    Discord,
    /// As an email.
    Email,
    /// As JSON, for another program.
    Webhook,
    /// Something a newer server knows.
    #[serde(other)]
    Unknown,
}

impl By {
    /// Those to choose from.
    pub const ALL: [Self; 4] =
        [Self::Ntfy, Self::Discord, Self::Email, Self::Webhook];

    /// What to call it.
    pub fn title(self) -> &'static str {
        match self {
            Self::Ntfy => "ntfy",
            Self::Discord => "Discord",
            Self::Email => "Email",
            Self::Webhook => "Webhook",
            Self::Unknown => "Unknown",
        }
    }
}

/// What a message can be about.
#[derive(
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Hash,
    Serialize,
    Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum Wish {
    /// Something needs somebody.
    Needs,
    /// It is well again.
    Well,
    /// A backup failed.
    Backup,
    /// Somebody signed in on a new device.
    Device,
    /// New titles, once a scan is done.
    Titles,
    /// Something a newer server knows.
    #[serde(other)]
    Unknown,
}

impl Wish {
    /// Those to choose from.
    pub const ALL: [Self; 5] = [
        Self::Needs,
        Self::Well,
        Self::Backup,
        Self::Device,
        Self::Titles,
    ];

    /// What to call it.
    pub fn title(self) -> &'static str {
        match self {
            Self::Needs => "Something needs somebody",
            Self::Well => "It is well again",
            Self::Backup => "A backup failed",
            Self::Device => "Sign-in on a new device",
            Self::Titles => "New titles",
            Self::Unknown => "Unknown",
        }
    }

    /// When a message comes, in a sentence.
    pub fn help(self) -> &'static str {
        match self {
            Self::Needs => {
                "A folder is gone, a disk is full, a key is refused or a \
                 backup failed. Each trouble is told once"
            }
            Self::Well => "What was told before is over",
            Self::Backup => "Only backups that could not be made",
            Self::Device => {
                "Somebody signs in on a device that this server does not know"
            }
            Self::Titles => {
                "New films and episodes, in one message when a scan is done"
            }
            Self::Unknown => "Update this app to see what it is",
        }
    }
}

/// A program that puts films or series into the library.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Program {
    /// Its name in addresses, which stays the same.
    pub id: String,
    /// What people call it.
    pub name: String,
    /// What it brings, films or series or both, as far as anybody knows.
    pub brings: Vec<Kind>,
    /// Its version, if it told.
    pub version: Option<String>,
    /// Where it is. This is empty if somebody has it send messages here by
    /// hand, because Ferrex never asks such a program for anything.
    pub address: String,
    /// Where it finds this server.
    pub reach: String,
    /// Its folders, and what they are called here.
    pub folders: Vec<Folder>,
    /// How many more there are, of libraries that the reader may not see.
    pub hidden: usize,
    /// When it last told of something.
    pub heard_at: Option<String>,
    /// What that was, unless it is in a library that the reader may not see.
    pub heard_of: Option<Heard>,
    /// Why it does not work as it should.
    pub problem: Option<String>,
}

impl Program {
    /// Whether somebody has entered in the program itself where to send its
    /// messages.
    pub fn is_by_hand(&self) -> bool {
        self.address.is_empty()
    }
}

/// What a program told of.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Heard {
    /// What it was, such as `Heat (1995)` or `a test`.
    pub title: String,
    /// Whether that is somewhere here.
    pub found: bool,
}

/// A folder of such a program.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Folder {
    /// What the program calls it.
    pub there: String,
    /// What it is called here, if that is known. An empty name says that it
    /// is meant to stay out of Ferrex.
    pub here: Option<String>,
    /// The library that it belongs to.
    pub library: Option<String>,
}

/// What somebody wants the connection to be. An address and a key are enough
/// for a program that Ferrex can set up, and a name for all others. The server
/// works out the rest.
#[derive(Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct WantedProgram {
    /// What to call it, if not as it calls itself.
    pub name: String,
    /// Where it is, such as `http://nas:8080`. If this is empty, somebody has
    /// it send its messages here by hand.
    pub address: String,
    /// Its key, from its settings. Without one, a connection that is there
    /// already keeps the one it has.
    pub key: Option<String>,
    /// Where it finds this server, if that has to be corrected.
    pub reach: Option<String>,
    /// What its folders are called here, by what it calls them, as far as
    /// that has to be corrected. An empty name keeps one out of Ferrex.
    pub folders: BTreeMap<String, String>,
    /// Whether to make a new address for one that was connected by hand. The
    /// old one stops working.
    pub renew: bool,
}

impl std::fmt::Debug for WantedProgram {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("WantedProgram")
            .field("name", &self.name)
            .finish_non_exhaustive()
    }
}

/// A program to look at before it is connected or changed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Visit {
    /// The connection that it changes, if it is one that is there already.
    pub id: Option<String>,
    /// What to look at.
    pub program: WantedProgram,
}

/// A connection that was just made or changed.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Connected {
    /// Everything that is connected now.
    pub connections: Connections,
    /// Where the program has to send its messages, with the key in it, if
    /// somebody has to enter that there. Nobody can see it again.
    pub enter: Option<String>,
}

impl std::fmt::Debug for Connected {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Connected")
            .field("connections", &self.connections)
            .finish_non_exhaustive()
    }
}

/// What a look at a program found.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Sight {
    /// What it brings, films or series or both.
    pub brings: Vec<Kind>,
    /// What it calls itself.
    pub name: String,
    /// Its version.
    pub version: String,
    /// Its address, corrected if it was not quite right.
    pub address: String,
    /// Where it probably finds this server.
    pub reach: String,
    /// Its folders, and what they are probably called here.
    pub folders: Vec<Folder>,
    /// How many more there are, of libraries that the reader may not see.
    pub hidden: usize,
}

/// What became of a connection that was ended.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Parted {
    /// Everything that is still connected.
    pub connections: Connections,
    /// What somebody has to do in the program, if it could not be told.
    pub left: Option<String>,
}
