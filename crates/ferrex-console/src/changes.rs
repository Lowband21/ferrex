//! What people changed on the server.

use crate::{
    Facts,
    ask::{Ask, Method, Request, Trouble},
    browser, capital,
    clock::Clock,
    rights,
};
use ferrex_api_types::api::{
    routes::v1::admin::CHANGES,
    types::server_changes::{ServerChange, ServerChangesPage},
};
use ferrex_settings::catalog;
use serde_json::Value;
use std::collections::BTreeSet;

/// The record as somebody looks at it.
#[derive(Debug, Default)]
pub struct ChangesDesk {
    person: Option<String>,
    area: Area,
    changes: Vec<ServerChange>,
    next: Option<String>,
    number: u64,
    waiting: bool,
    trouble: Option<String>,
}

/// What changes can be about.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Area {
    /// All of them.
    #[default]
    Everything,
    /// Who may sign in, and what they may do and see.
    Accounts,
    /// Libraries and their folders.
    Libraries,
    /// Scans that somebody started or stopped.
    Scans,
    /// Settings.
    Settings,
    /// Films that somebody stopped.
    Playback,
    /// Backups that were made or restored.
    Backups,
    /// Other programs, their keys, and where messages go.
    Connections,
    /// Regular tasks that somebody started.
    Jobs,
    /// The server itself.
    Server,
}

impl Area {
    /// All of them, as they are listed.
    pub const ALL: [Self; 10] = [
        Self::Everything,
        Self::Accounts,
        Self::Libraries,
        Self::Scans,
        Self::Settings,
        Self::Playback,
        Self::Backups,
        Self::Connections,
        Self::Jobs,
        Self::Server,
    ];

    /// What to call it.
    pub fn title(self) -> &'static str {
        match self {
            Self::Everything => "Everything",
            Self::Accounts => "Accounts",
            Self::Libraries => "Libraries",
            Self::Scans => "Scans",
            Self::Settings => "Settings",
            Self::Playback => "Playback",
            Self::Backups => "Backups",
            Self::Connections => "Connections",
            Self::Jobs => "Jobs",
            Self::Server => "Server",
        }
    }

    /// The area with this name.
    pub fn named(title: &str) -> Self {
        let mut all = Self::ALL.into_iter();
        all.find(|area| area.title() == title).unwrap_or_default()
    }

    /// How the names of its changes begin.
    fn begins(self) -> Option<&'static str> {
        Some(match self {
            Self::Everything => return None,
            Self::Accounts => "user.",
            Self::Libraries => "library.",
            Self::Scans => "scan.",
            Self::Settings => "settings.",
            Self::Playback => "playback.",
            Self::Backups => "backup.",
            Self::Connections => "connection.",
            Self::Jobs => "task.",
            Self::Server => "server.",
        })
    }
}

impl ChangesDesk {
    /// The changes that fit, the latest first.
    pub fn changes(&self) -> &[ServerChange] {
        &self.changes
    }

    /// The change with this id.
    pub fn change(&self, id: uuid::Uuid) -> Option<&ServerChange> {
        self.changes.iter().find(|one| one.id == id)
    }

    /// Whether there are older ones to ask for.
    pub fn has_more(&self) -> bool {
        self.next.is_some()
    }

    /// Whether an answer is on its way.
    pub fn is_waiting(&self) -> bool {
        self.waiting
    }

    /// Whose changes are shown, by what they sign in as.
    pub fn person(&self) -> Option<&str> {
        self.person.as_deref()
    }

    /// What they are about.
    pub fn area(&self) -> Area {
        self.area
    }

    /// Why the last question has no answer.
    pub fn trouble(&self) -> Option<&str> {
        self.trouble.as_deref()
    }

    /// Shows the changes of one person, or about one thing.
    pub fn look_for(
        &mut self,
        person: Option<String>,
        area: Area,
    ) -> Vec<Request> {
        (self.person, self.area) = (person, area);
        self.changes.clear();
        self.next = None;
        self.ask()
    }

    /// Goes further back.
    pub fn go_back(&mut self) -> Vec<Request> {
        if self.waiting || self.next.is_none() {
            return Vec::new();
        }
        self.ask()
    }

    fn ask(&mut self) -> Vec<Request> {
        self.number += 1;
        self.waiting = true;
        self.trouble = None;
        let parts = [
            ("person", self.person.as_deref()),
            ("action", self.area.begins()),
            ("cursor", self.next.as_deref()),
        ];
        let parts = parts.into_iter().filter_map(|(name, value)| {
            Some(format!("{name}={}", crate::escape(value?)))
        });
        let query = parts.collect::<Vec<_>>().join("&");
        let path = match query.as_str() {
            "" => CHANGES.to_owned(),
            query => format!("{CHANGES}?{query}"),
        };
        let ask = Ask::Changes(self.number);
        vec![Request {
            ask,
            method: Method::Get,
            path,
            body: None,
        }]
    }

    pub(crate) fn turn(
        &mut self,
        number: u64,
        page: Result<ServerChangesPage, Trouble>,
    ) {
        // Somebody already looks for something else.
        if number != self.number {
            return;
        }
        self.waiting = false;
        match page {
            Ok(page) => {
                self.next = page.next_cursor;
                self.changes.extend(page.changes);
            }
            Err(trouble) => self.trouble = Some(trouble.message),
        }
    }
}

/// Who it was.
pub fn who(change: &ServerChange) -> &str {
    let actor = change.actor.as_ref();
    actor.map_or("The server itself", |actor| actor.name.as_str())
}

/// What there is to know about a change.
pub fn facts(change: &ServerChange, clock: &Clock) -> Facts {
    let at = change.changed_at.to_rfc3339();
    let mut known = vec![
        ("Who", who(change).to_owned()),
        ("When", capital(&clock.say(&at))),
    ];
    let device = change.device.as_deref().map(browser::device);
    known.extend(device.map(|device| ("Device", device)));
    let address = change.address.clone();
    known.extend(address.map(|address| ("Address", address)));
    known
}

/// A value that a change touched.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Difference {
    /// What it is.
    pub name: String,
    /// What it was, if it was there.
    pub before: Option<String>,
    /// What it is now, if it still is.
    pub after: Option<String>,
}

/// What was different before and after, by name.
pub fn differences(change: &ServerChange) -> Vec<Difference> {
    let fields = |value: &Option<Value>| match value {
        Some(Value::Object(fields)) => fields.clone(),
        Some(Value::Null) | None => serde_json::Map::new(),
        Some(other) => {
            serde_json::Map::from_iter([("value".to_owned(), other.clone())])
        }
    };
    let (before, after) = (fields(&change.before), fields(&change.after));
    let names: BTreeSet<_> = before.keys().chain(after.keys()).collect();
    let all = names.into_iter().map(|name| Difference {
        name: title(name),
        before: before.get(name).map(say),
        after: after.get(name).map(say),
    });
    all.collect()
}

/// What to call a value. The record knows settings and rights by the names
/// that never change.
fn title(name: &str) -> String {
    let setting = catalog::find(name).map(|setting| setting.title);
    let known = setting.or_else(|| rights::title(name));
    known.map_or_else(|| capital(&name.replace('_', " ")), str::to_owned)
}

fn say(value: &Value) -> String {
    match value {
        Value::Null => "Nothing".into(),
        Value::Bool(true) => "On".into(),
        Value::Bool(false) => "Off".into(),
        Value::String(text) if text.is_empty() => "Nothing".into(),
        Value::String(text) => text.clone(),
        Value::Number(number) => number.to_string(),
        Value::Array(all) if all.is_empty() => "Nothing".into(),
        Value::Array(all) => all.iter().map(say).collect::<Vec<_>>().join(", "),
        Value::Object(fields) => {
            let all = fields.iter();
            let all = all.map(|(name, value)| format!("{name} {}", say(value)));
            all.collect::<Vec<_>>().join(", ")
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn change(before: Value, after: Value) -> ServerChange {
        serde_json::from_value(json!({
            "id": "00000000-0000-0000-0000-000000000001",
            "changed_at": "2026-12-25T18:00:00Z",
            "action": "library.update",
            "target": { "kind": "library", "name": "Films" },
            "summary": "Changed the library Films",
            "before": before,
            "after": after,
        }))
        .unwrap()
    }

    #[test]
    fn a_change_says_what_was_different() {
        let one = change(
            json!({ "folders": ["/a", "/b"], "auto_scan": true }),
            json!({ "folders": ["/a"], "auto_scan": false, "name": "Films" }),
        );
        assert_eq!(who(&one), "The server itself");
        let said: Vec<_> = differences(&one)
            .into_iter()
            .map(|one| (one.name, one.before, one.after))
            .collect();
        let some = |text: &str| Some(text.to_owned());
        let expected = [
            ("Auto scan".to_owned(), some("On"), some("Off")),
            ("Folders".to_owned(), some("/a, /b"), some("/a")),
            ("Name".to_owned(), None, some("Films")),
        ];
        assert_eq!(said, expected);
        assert_eq!(differences(&change(Value::Null, Value::Null)), []);
        let after = json!({ "scanning.watch.every": "5m", "users:read": true });
        let names = differences(&change(Value::Null, after)).into_iter();
        let names: Vec<_> = names.map(|one| one.name).collect();
        assert_eq!(names, ["Time between checks", "See accounts"]);
    }

    #[test]
    fn older_changes_come_after_those_that_are_known() {
        let mut desk = ChangesDesk::default();
        let everything = desk.look_for(None, Area::Everything).remove(0);
        assert_eq!(everything.path, CHANGES);
        let anna = desk.look_for(Some("anna".into()), Area::Accounts);
        assert!(anna[0].path.ends_with("?person=anna&action=user."));
        let page = |next: Option<&str>| ServerChangesPage {
            changes: vec![change(Value::Null, Value::Null)],
            next_cursor: next.map(String::from),
        };
        desk.turn(1, Ok(page(None)));
        assert!(desk.changes().is_empty(), "nobody asks that any more");
        desk.turn(2, Ok(page(Some("a b"))));
        let older = desk.go_back().remove(0);
        assert!(older.path.ends_with("&cursor=a%20b"), "{}", older.path);
        assert_eq!(desk.go_back(), [], "one page at a time");
        desk.turn(3, Ok(page(None)));
        assert_eq!((desk.changes().len(), desk.has_more()), (2, false));
    }
}
