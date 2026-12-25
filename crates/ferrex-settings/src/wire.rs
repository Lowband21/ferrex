//! What the server tells the console about its settings.
//!
//! A console may be older or newer than the server, so every setting comes
//! with all that is needed to show and change it.

use crate::{
    catalog::{self, Applies, Fallback, Level, Place, Setting},
    change::{Change, Refusal},
    environment,
    kind::{Item, Kind},
    settings::{Origin, Problem, Settings},
    value::Value,
};
use serde::{Deserialize, Serialize};

/// Where the settings are read and changed.
pub const SETTINGS: &str = "/api/v1/admin/settings";
/// Where changes are checked without being made.
pub const CHECK: &str = "/api/v1/admin/settings/check";
/// Where earlier changes are listed. `?key=` names one setting.
pub const HISTORY: &str = "/api/v1/admin/settings/history";
/// Where one of them is undone.
pub const UNDO: &str = "/api/v1/admin/settings/history/{id}/undo";

/// What someone wants to change.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ChangeRequest {
    /// The revision they looked at.
    pub revision: Option<u64>,
    /// All of it is changed, or nothing.
    pub changes: Vec<Change>,
}

/// What changing it would do.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct CheckAnswer {
    /// Why some of it cannot be changed. Nothing is, unless this is empty.
    pub refused: Vec<Refusal>,
    /// The settings whose value in use would become another one.
    pub changed: Vec<String>,
    /// Those of them that count after a restart.
    pub after_restart: Vec<String>,
}

/// Changes that were made together.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HistoryEntry {
    /// Its number.
    pub id: u64,
    /// When it happened, as in `2026-12-25T01:30:00Z`.
    pub at: String,
    /// Who did it.
    pub by: String,
    /// What changed.
    pub steps: Vec<HistoryStep>,
}

/// One setting before and after. `None` means it was not set.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HistoryStep {
    /// The setting.
    pub key: String,
    /// What to call it. Missing if this server no longer has it.
    pub title: Option<String>,
    /// What was set before.
    pub from: Option<Value>,
    /// What was set afterwards.
    pub to: Option<Value>,
    /// Whether it is a secret, whose values are left out.
    pub secret: bool,
}

/// All settings of a server.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SettingsView {
    /// Grows with every change. Send it back with yours, so nobody
    /// overwrites a change they have not seen.
    pub revision: u64,
    /// Who declares settings around the server, such as `NixOS`.
    pub declared_by: Option<String>,
    /// The sections, in the order to show them.
    pub sections: Vec<SectionView>,
    /// What could not be used from files and the environment.
    pub problems: Vec<Problem>,
    /// Settings that were changed and wait for a restart.
    pub waiting: Vec<String>,
    /// The folder on the server that holds the settings files.
    pub folder: String,
}

/// Settings that belong together.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SectionView {
    /// Its name in keys.
    pub id: String,
    /// Its heading.
    pub title: String,
    /// What it is about.
    pub help: String,
    /// Its settings.
    pub settings: Vec<SettingView>,
}

/// One setting and its values.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SettingView {
    /// Its name in the settings file.
    pub key: String,
    /// What to call it.
    pub title: String,
    /// What it does.
    pub help: String,
    /// Its shape and limits.
    pub shape: Shape,
    /// Who needs it.
    pub level: Level,
    /// When a change counts.
    pub applies: Applies,
    /// Where it may be changed.
    pub place: Place,
    /// The environment variable that sets it.
    pub variable: String,
    /// Whether the console must not change it.
    pub locked: bool,
    /// Where the value in use comes from.
    pub origin: Origin,
    /// The value in use. Always missing for a secret.
    pub value: Option<Value>,
    /// What the server uses in its place until the next start, because a
    /// folder does not work.
    pub instead: Option<Value>,
    /// What was set in the console or the file.
    pub set: Option<Value>,
    /// What the system declares.
    pub declared: Option<Value>,
    /// What holds when nobody chose anything.
    pub default: Option<Value>,
    /// What the default comes to, where it does not tell by itself: how one
    /// that depends on the machine is worked out, or what counts while the
    /// setting is empty.
    pub default_says: Option<String>,
    /// For a secret: whether there is one, and how it ends.
    pub secret: Option<SecretView>,
}

/// What may be told about a secret.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SecretView {
    /// Whether there is one.
    pub present: bool,
    /// Its last characters, if it is long enough to spare them.
    pub ends_with: Option<String>,
}

/// One entry of a choice.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Entry {
    /// What to send back.
    pub value: String,
    /// What to show.
    pub title: String,
}

/// The shape of a setting, as [`Kind`] has it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
#[allow(missing_docs)]
pub enum Shape {
    Switch,
    Number {
        min: i64,
        max: i64,
        unit: String,
        automatic: bool,
    },
    Decimal {
        min: f64,
        max: f64,
    },
    Time {
        min: u64,
        max: u64,
    },
    Size {
        min: u64,
        max: u64,
    },
    Choice {
        of: Vec<Entry>,
    },
    Text {
        optional: bool,
    },
    List {
        extensions: bool,
    },
    Path {
        folder: bool,
        optional: bool,
    },
    Socket,
    Url {
        https: bool,
    },
    Secret {
        min: usize,
    },
    /// Something a newer server knows. Show the value and offer no change.
    #[serde(other)]
    Unknown,
}

impl From<&Kind> for Shape {
    fn from(kind: &Kind) -> Self {
        match *kind {
            Kind::Switch => Self::Switch,
            Kind::Number {
                min,
                max,
                unit,
                automatic,
            } => Self::Number {
                min,
                max,
                unit: unit.into(),
                automatic,
            },
            Kind::Decimal { min, max } => Self::Decimal { min, max },
            Kind::Time { min, max } => Self::Time { min, max },
            Kind::Size { min, max } => Self::Size { min, max },
            Kind::Choice { of } => Self::Choice {
                of: of
                    .iter()
                    .map(|one| Entry {
                        value: one.value.into(),
                        title: one.title.into(),
                    })
                    .collect(),
            },
            Kind::Text { optional } => Self::Text { optional },
            Kind::List { of } => Self::List {
                extensions: of == Item::Extension,
            },
            Kind::Path { folder, optional } => Self::Path { folder, optional },
            Kind::Socket => Self::Socket,
            Kind::Url { https } => Self::Url { https },
            Kind::Secret { min } => Self::Secret { min },
        }
    }
}

impl SettingsView {
    /// What to tell the console now. Secrets never become part of it.
    ///
    /// `started` are the settings that the server read at its start.
    pub fn new(
        settings: &Settings,
        started: &Settings,
        revision: u64,
        problems: Vec<Problem>,
        folder: String,
    ) -> Self {
        let waiting = started.differences(settings).into_iter();
        let waiting = waiting.filter(|one| one.applies == Applies::Restart);
        let by = &settings.declared().by;
        Self {
            revision,
            declared_by: (!by.is_empty()).then(|| by.clone()),
            sections: catalog::SECTIONS
                .iter()
                .map(|section| SectionView {
                    id: section.id.into(),
                    title: section.title.into(),
                    help: section.help.into(),
                    settings: section
                        .settings
                        .iter()
                        .map(|setting| SettingView::new(settings, setting))
                        .collect(),
                })
                .collect(),
            problems,
            waiting: waiting.map(|one| one.key.into()).collect(),
            folder,
        }
    }
}

impl SettingView {
    fn new(settings: &Settings, setting: &'static Setting) -> Self {
        let secret = setting.kind.is_secret();
        let shown = |value: Option<Value>| value.filter(|_| !secret);
        let key = setting.key;
        Self {
            key: key.into(),
            title: setting.title.into(),
            help: setting.help.into(),
            shape: Shape::from(&setting.kind),
            level: setting.level,
            applies: setting.applies,
            place: setting.place,
            variable: environment::name(setting),
            locked: settings.is_locked(setting),
            origin: settings.origin(setting),
            value: shown(Some(settings.value(setting))),
            instead: None,
            set: shown(settings.set().get(key).cloned()),
            declared: shown(settings.declared().layer.get(key).cloned()),
            default: shown(Some(setting.fallback())),
            default_says: match setting.fallback {
                Fallback::Machine { says, .. } => Some(says.into()),
                _ => None,
            },
            secret: secret.then(|| SecretView::new(&settings.value(setting))),
        }
    }
}

impl SecretView {
    fn new(value: &Value) -> Self {
        let Value::Text(text) = value else {
            return Self {
                present: false,
                ends_with: None,
            };
        };
        let letters: Vec<char> = text.chars().collect();
        let end = letters.len().saturating_sub(4);
        Self {
            present: !letters.is_empty(),
            // Four of at least sixteen help to tell two keys apart.
            ends_with: (letters.len() >= 16)
                .then(|| letters[end..].iter().collect()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Declared, Layer, catalog::metadata::TMDB_KEY};

    #[test]
    fn a_secret_never_leaves_the_server() {
        let key = TMDB_KEY.setting();
        let secret = |text: &str| Some(Value::Text(text.into()));
        let mut declared = Declared {
            by: "NixOS".into(),
            ..Default::default()
        };
        declared.layer.set(key, secret("declared-secret-1111"));
        let mut set = Layer::default();
        set.set(key, secret("chosen-in-the-console-2222"));
        let settings = Settings::new(declared, set);
        let started = Settings::default();
        let view = SettingsView::new(
            &settings,
            &started,
            7,
            Vec::new(),
            "/config".into(),
        );
        assert!(view.waiting.is_empty(), "a new key counts at once");

        let json = serde_json::to_string(&view).unwrap();
        assert!(!json.contains("declared-secret"), "{json}");
        assert!(!json.contains("chosen-in"), "{json}");
        assert!(json.contains("\"ends_with\":\"2222\""));
        assert_eq!(serde_json::from_str::<SettingsView>(&json).unwrap(), view);
    }

    #[test]
    fn a_shape_from_a_newer_server_can_still_be_read() {
        let shape = r#"{"kind":"schedule","every":"week"}"#;
        assert_eq!(
            serde_json::from_str::<Shape>(shape).unwrap(),
            Shape::Unknown
        );
    }
}
