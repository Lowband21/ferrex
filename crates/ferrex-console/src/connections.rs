//! Other programs that work with the server.

use serde::{Deserialize, Serialize};

/// Everything that is connected.
pub const CONNECTIONS: &str = "/api/v1/admin/connections";
/// A POST with a [`WantedKey`] makes a key. The answer is a [`NewKey`].
pub const KEYS: &str = "/api/v1/admin/connections/keys";
/// One of them. DELETE revokes it.
pub const KEY: &str = "/api/v1/admin/connections/keys/{id}";
/// The longest name that something may have.
pub const LONGEST_NAME: usize = 60;

/// What the console knows about other programs.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Connections {
    /// The file that they are kept in.
    pub file: String,
    /// Keys that other programs use here, by their names.
    pub keys: Vec<Key>,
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
#[serde(rename_all = "snake_case")]
pub enum May {
    /// How the server is and what it does.
    Look,
    /// The same, and having libraries scanned.
    Scan,
    /// What an administrator may do.
    Everything,
    /// Something a newer server knows.
    #[serde(other)]
    Unknown,
}

impl May {
    /// Those to choose from, the least first.
    pub const ALL: [Self; 3] = [Self::Look, Self::Scan, Self::Everything];

    /// What to call it.
    pub fn title(self) -> &'static str {
        match self {
            Self::Look => "Look",
            Self::Scan => "Look and scan",
            Self::Everything => "Everything",
            Self::Unknown => "Unknown",
        }
    }

    /// What a program can do with it, in a sentence.
    pub fn help(self) -> &'static str {
        match self {
            Self::Look => {
                "Sees whether the server is well, who is watching, what it \
                 works on and which libraries it has. Changes nothing."
            }
            Self::Scan => "Sees the same, and has libraries scanned.",
            Self::Everything => {
                "Does what an administrator may do, except make keys, \
                 restore backups and erase the server."
            }
            Self::Unknown => "Update this app to see what it does.",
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
