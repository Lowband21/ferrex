//! What people change on this server, as the record of changes keeps it.
//!
//! An action names what was changed and how, like `library.update`. Clients
//! filter by these names, so one that was ever used keeps its meaning.

use std::{collections::BTreeSet, net::IpAddr};

use ferrex_model::LibraryId;
use serde_json::{Map, Value};
use uuid::Uuid;

/// Who changes something, and from where. The default is the server itself.
#[derive(Debug, Clone, Default)]
pub struct Author {
    pub account: Option<Uuid>,
    /// What to call them if it is no account, such as `The command line`.
    pub name: Option<String>,
    /// The registered device they are signed in on.
    pub device: Option<Uuid>,
    /// What the app calls itself, for a login without such a device.
    pub agent: Option<String>,
    pub address: Option<IpAddr>,
}

impl Author {
    /// Another account at the same place. A program that has a key acts for an
    /// account, but it stays who it is.
    pub fn with_account(&self, account: Option<Uuid>) -> Self {
        Self {
            account: account.filter(|_| self.name.is_none()),
            ..self.clone()
        }
    }
}

/// What a change is about, by the name it has at that time.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Target {
    pub(crate) kind: &'static str,
    pub(crate) id: Option<String>,
    pub(crate) name: Option<String>,
}

pub(crate) const LIBRARY: &str = "library";

impl Target {
    /// The server as a whole.
    pub fn server() -> Self {
        Self {
            kind: "server",
            id: None,
            name: None,
        }
    }

    pub fn user(id: Uuid, name: &str) -> Self {
        Self::known("user", id, name)
    }

    pub fn library(id: LibraryId, name: &str) -> Self {
        Self::known(LIBRARY, id.0, name)
    }

    /// A group of settings. People read `name`, and `id` stays the same.
    pub fn settings(id: &str, name: &str) -> Self {
        Self::known("settings", id, name)
    }

    /// Something the server does again and again.
    pub fn task(id: &str, name: &str) -> Self {
        Self::known("task", id, name)
    }

    /// A backup, by the name of its file.
    pub fn backup(name: &str) -> Self {
        Self::known("backup", name, name)
    }

    /// A key that another program uses here.
    pub fn key(id: &str, name: &str) -> Self {
        Self::known("key", id, name)
    }

    /// Another program that the server works with, or a place that it sends
    /// messages to.
    pub fn connection(id: &str, name: &str) -> Self {
        Self::known("connection", id, name)
    }

    fn known(kind: &'static str, id: impl ToString, name: &str) -> Self {
        Self {
            kind,
            id: Some(id.to_string()),
            name: Some(name.to_owned()),
        }
    }

    /// For the sentence about it.
    pub fn name(&self) -> &str {
        self.name.as_deref().unwrap_or(self.kind)
    }

    fn library_id(&self) -> Option<Uuid> {
        let id = self.id.as_deref().filter(|_| self.kind == LIBRARY);
        id.and_then(|id| id.parse().ok())
    }
}

/// One change, in the words and values that people read later.
#[derive(Debug, Clone, PartialEq)]
pub struct Change {
    pub(crate) action: &'static str,
    pub(crate) target: Target,
    pub(crate) summary: String,
    pub(crate) before: Option<Value>,
    pub(crate) after: Option<Value>,
    pub(crate) libraries: Vec<Uuid>,
    pub(crate) operation: Option<Uuid>,
}

impl Change {
    /// `summary` is a sentence without its subject, like `Deleted the library
    /// Films`. It may name a library only when the change is about that one.
    pub fn new(
        action: &'static str,
        target: Target,
        summary: impl Into<String>,
    ) -> Self {
        Self {
            action,
            libraries: target.library_id().into_iter().collect(),
            target,
            summary: summary.into(),
            before: None,
            after: None,
            operation: None,
        }
    }

    /// An edit, with only the values that differ. `None` when nothing does.
    /// `summary` gets their names, like `name, paths`.
    pub fn edit(
        action: &'static str,
        target: Target,
        before: Value,
        after: Value,
        summary: impl FnOnce(&str) -> String,
    ) -> Option<Self> {
        let (before, after) = differences(before, after)?;
        let summary = summary(&names(&after));
        Some(
            Self::new(action, target, summary)
                .before(before)
                .after(after),
        )
    }

    pub fn before(mut self, values: Value) -> Self {
        self.before = Some(without_secrets(values));
        self
    }

    pub fn after(mut self, values: Value) -> Self {
        self.after = Some(without_secrets(values));
        self
    }

    /// Libraries that the values name, besides the one this is about.
    pub fn naming(mut self, ids: impl IntoIterator<Item = LibraryId>) -> Self {
        self.libraries.extend(ids.into_iter().map(|id| id.0));
        self.libraries.sort_unstable();
        self.libraries.dedup();
        self
    }

    /// Recorded a single time, however often the request is repeated.
    pub fn once(mut self, operation: Uuid) -> Self {
        self.operation = Some(operation);
        self
    }
}

/// What differs between two values, on both sides. A field that one of them
/// lacks is null there.
fn differences(before: Value, after: Value) -> Option<(Value, Value)> {
    match (before, after) {
        (Value::Object(mut before), Value::Object(mut after)) => {
            let names = before.keys().chain(after.keys()).cloned();
            let (mut was, mut is) = (Map::new(), Map::new());
            for name in names.collect::<BTreeSet<_>>() {
                let before = before.remove(&name).unwrap_or_default();
                let after = after.remove(&name).unwrap_or_default();
                if let Some((before, after)) = differences(before, after) {
                    was.insert(name.clone(), before);
                    is.insert(name, after);
                }
            }
            (!is.is_empty()).then(|| (was.into(), is.into()))
        }
        (before, after) => (before != after).then_some((before, after)),
    }
}

/// The names of the fields as people read them.
fn names(values: &Value) -> String {
    let fields = values.as_object().into_iter().flatten();
    let names = fields.map(|(name, _)| name.replace('_', " "));
    names.collect::<Vec<_>>().join(", ")
}

/// Keeps secrets out, whoever passes them. That one was changed still shows.
fn without_secrets(value: Value) -> Value {
    match value {
        Value::Object(fields) => {
            let fields = fields.into_iter().map(|(name, value)| {
                let harmless = value.is_null() || value.is_boolean();
                let value = if is_secret(&name) && !harmless {
                    "(hidden)".into()
                } else {
                    without_secrets(value)
                };
                (name, value)
            });
            Value::Object(fields.collect())
        }
        Value::Array(values) => {
            values.into_iter().map(without_secrets).collect()
        }
        value => value,
    }
}

fn is_secret(name: &str) -> bool {
    const ENDINGS: [&str; 9] = [
        "password",
        "secret",
        "token",
        "key",
        "hash",
        "pin",
        "pepper",
        "proof",
        "credentials",
    ];
    let name = name.to_ascii_lowercase();
    ENDINGS.iter().any(|ending| name.ends_with(ending))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn edit(before: Value, after: Value) -> Option<Change> {
        let target = Target::settings("test", "Test");
        Change::edit("settings.update", target, before, after, str::to_owned)
    }

    #[test]
    fn a_program_is_not_mistaken_for_the_account_it_acts_for() {
        let anna = Some(Uuid::from_u128(1));
        let person = Author::default().with_account(anna);
        assert_eq!(person.account, anna);
        let program = Author {
            name: Some("Nightly script (key)".into()),
            ..Author::default()
        };
        assert_eq!(program.with_account(anna).account, None);
    }

    #[test]
    fn an_edit_keeps_only_what_differs() {
        let before = json!({"name": "Films", "auto_scan": true, "paths": ["/a"],
            "pin_policy": {"min_length": 4, "max_length": 8}});
        assert_eq!(edit(before.clone(), before.clone()), None);
        assert_eq!(edit(json!({"email": null}), json!({})), None);

        let mut after = before.clone();
        after["auto_scan"] = json!(false);
        after["pin_policy"]["min_length"] = json!(6);
        after["email"] = json!("a@example.com");
        let change = edit(before, after).unwrap();
        assert_eq!(change.summary, "auto scan, email, pin policy");
        assert_eq!(
            change.before,
            Some(json!({"auto_scan": true, "email": null,
                "pin_policy": {"min_length": 4}}))
        );
        assert_eq!(
            change.after,
            Some(json!({"auto_scan": false, "email": "a@example.com",
                "pin_policy": {"min_length": 6}}))
        );
    }

    #[test]
    fn secrets_are_hidden_wherever_they_hide() {
        let change = edit(
            json!({"api_key": "old", "smtp": {"Password": null}}),
            json!({"api_key": "new", "smtp": {"Password": "s3cret"},
                "hooks": [{"token": 1234}], "new_password": true,
                "password_policy": {"min_length": 8}}),
        )
        .unwrap();
        assert_eq!(
            change.after,
            Some(json!({"api_key": "(hidden)",
                "smtp": {"Password": "(hidden)"},
                "hooks": [{"token": "(hidden)"}], "new_password": true,
                "password_policy": {"min_length": 8}}))
        );
        assert_eq!(change.before.unwrap()["api_key"], "(hidden)");
    }

    #[test]
    fn a_change_knows_which_libraries_it_names() {
        let ids =
            [LibraryId(Uuid::from_u128(1)), LibraryId(Uuid::from_u128(2))];
        let change = Change::new(
            "library.update",
            Target::library(ids[1], "Films"),
            "Changed the library Films",
        );
        assert_eq!(change.libraries, [ids[1].0]);
        assert_eq!(change.naming(ids).libraries, [ids[0].0, ids[1].0]);
        let other = Target::user(Uuid::from_u128(2), "anna");
        let change = Change::new("user.update", other, "Changed anna");
        assert!(change.libraries.is_empty());
    }
}
