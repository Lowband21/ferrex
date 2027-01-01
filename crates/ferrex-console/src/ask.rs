//! What the console asks the server, and what comes back.

use crate::{review::About, sharing, sources};
use serde::{Deserialize, de::DeserializeOwned};

/// Something to send to the server. Whoever draws the console sends it, with
/// the sign-in of its account, and hands the answer back.
#[derive(Clone, PartialEq, Eq)]
pub struct Request {
    /// What it is about. The answer has to come back with it.
    pub ask: Ask,
    /// How to ask.
    pub method: Method,
    /// Where, below the server's address.
    pub path: String,
    /// JSON to send along.
    pub body: Option<String>,
}

// A write may contain a provider link, password or other private input.
impl std::fmt::Debug for Request {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Request")
            .field("ask", &self.ask)
            .field("method", &self.method)
            .field("path", &self.path)
            .finish_non_exhaustive()
    }
}

/// How to ask.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Method {
    /// Look at something.
    Get,
    /// Do something.
    Post,
    /// Change something.
    Put,
    /// Remove something.
    Delete,
}

impl Method {
    /// Its name in HTTP.
    pub fn name(self) -> &'static str {
        match self {
            Self::Get => "GET",
            Self::Post => "POST",
            Self::Put => "PUT",
            Self::Delete => "DELETE",
        }
    }
}

/// What a request is about.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Ask {
    /// How the server is.
    Health,
    /// What the machine is doing.
    Machine,
    /// Who is watching.
    Activity,
    /// What was watched. The number tells a new question from an older one.
    Viewing(u64),
    /// What the viewings add up to.
    Statistics,
    /// Devices that have played something.
    Devices,
    /// How the library would play on one of them.
    Coverage(String),
    /// Every setting.
    Settings,
    /// To change settings.
    Apply,
    /// What was changed about a setting.
    History(String),
    /// Lines of the log since those that are known.
    LogNews,
    /// Lines of the log for a new question, or further back.
    LogPage(u64),
    /// Everybody with an account.
    People,
    /// What people changed. The number tells a new question from an older one.
    Changes(u64),
    /// To save an account or a library that somebody wrote about. The number
    /// tells the forms apart.
    Form(u64),
    /// Every library.
    Libraries,
    /// An administrator reading or replacing one section of live-tv.toml.
    Broadcast(u64),
    /// What the server did in the last 24 hours.
    Day,
    /// Every source.
    Sources,
    /// One of them, its catalogue, or what is taken from it. The number tells
    /// a late answer from one that still matters.
    Source(u64, sources::About),
    /// Everything that is shared with the servers of friends.
    Shares,
    /// One of them, or what could be in it. The number is as for a source.
    Share(u64, sharing::About),
    /// The folders in a folder of the server.
    Folders(String),
    /// A folder reply from the separately configured music source.
    MusicFolders(String),
    /// Files whose match is missing or doubtful. The number tells a late
    /// answer from one that still matters.
    Review(u64, About),
    /// Everything that is connected.
    Connections,
    /// To connect something or to change it. The number tells the forms
    /// apart.
    Connection(u64),
    /// To look at a program or to send a test, before anything is saved. The
    /// number tells it from an earlier one.
    Trial(u64),
    /// All backups.
    Backups,
    /// What works in the background.
    Jobs,
    /// Something somebody pressed a button for. The number tells them apart.
    Deed(u32),
}

/// Why there is no answer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Trouble {
    /// The status that the server gave, unless it did not answer at all.
    pub status: Option<u16>,
    /// What to tell people, without the last full stop.
    pub message: String,
    /// The answer as it came, since some refusals explain themselves.
    pub body: String,
}

impl Trouble {
    /// The server could not be reached.
    pub fn unreachable() -> Self {
        Self {
            status: None,
            message: "The server does not answer".into(),
            body: String::new(),
        }
    }

    /// What kind of refusal it is, if the server says so for a console that
    /// can help with it.
    pub fn code(&self) -> Option<String> {
        #[derive(Deserialize)]
        struct Coded {
            error: Code,
        }
        #[derive(Deserialize)]
        struct Code {
            code: Option<String>,
        }
        serde_json::from_str::<Coded>(&self.body).ok()?.error.code
    }

    /// The account may not do this.
    pub fn is_denied(&self) -> bool {
        matches!(self.status, Some(401 | 403))
    }

    /// Nobody can say whether it will work the next time.
    pub fn may_pass(&self) -> bool {
        self.status
            .is_none_or(|status| status >= 500 || status == 429)
    }
}

/// What came back: the status and the text.
pub type Answer = Result<(u16, String), Trouble>;

#[derive(Deserialize)]
#[serde(untagged)]
enum Failure {
    Detailed { error: Detail },
    Short { error: String },
}

#[derive(Deserialize)]
struct Detail {
    message: String,
}

#[derive(Deserialize)]
struct Envelope<T> {
    data: Option<T>,
}

/// Takes the data out of an answer.
pub fn read<T: DeserializeOwned>(answer: Answer) -> Result<T, Trouble> {
    let (status, body) = answer?;
    if !(200..300).contains(&status) {
        let sentence = |said: &str| said.trim_end_matches('.').to_owned();
        let message = match serde_json::from_str(&body) {
            Ok(Failure::Detailed { error }) => sentence(&error.message),
            Ok(Failure::Short { error }) => sentence(&error),
            Err(_) if status == 403 => "Your account may not do this".into(),
            Err(_) if status == 404 => "This server cannot do that yet".into(),
            Err(_) => format!("The server answered with error {status}"),
        };
        return Err(Trouble {
            status: Some(status),
            message,
            body,
        });
    }
    match serde_json::from_str(&body) {
        Ok(Envelope { data: Some(data) }) => Ok(data),
        _ => Err(Trouble {
            status: Some(status),
            message: "The server and this app do not understand each other. \
                      Update the older one"
                .into(),
            body,
        }),
    }
}

/// Whether something was done. What the answer says does not matter.
pub fn done(answer: Answer) -> Result<(), Trouble> {
    let (status, body) = answer?;
    if (200..300).contains(&status) {
        return Ok(());
    }
    read::<serde_json::Value>(Ok((status, body))).map(drop)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_refusal_says_what_the_server_says() {
        let read = |status, body: &str| read::<u8>(Ok((status, body.into())));
        assert_eq!(read(200, r#"{"status":"success","data":7}"#), Ok(7));
        let said = |status, body| read(status, body).unwrap_err().message;
        let detailed = r#"{"error":{"message":"Not now","status":409}}"#;
        assert_eq!(said(409, detailed), "Not now");
        let short = r#"{"status":"error","error":"Not here. Look there."}"#;
        assert_eq!(said(400, short), "Not here. Look there");
        assert_eq!(said(502, "<html>"), "The server answered with error 502");
        assert!(said(200, "<html>").contains("Update the older one"));
    }
}
