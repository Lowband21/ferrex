//! What the server tells the console about its settings.
//!
//! A console may be older or newer than the server, so every setting comes
//! with all that is needed to show and change it.

use crate::{
    catalog::{self, Applies, Fallback, Level, Place, Setting},
    environment,
    kind::{Item, Kind},
    settings::{Origin, Problem, Settings},
    value::Value,
};
use serde::{Deserialize, Serialize};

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
    /// What was set in the console or the file.
    pub set: Option<Value>,
    /// What the system declares.
    pub declared: Option<Value>,
    /// What holds when nobody chose anything.
    pub default: Option<Value>,
    /// Explains a default that depends on the machine.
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
    pub fn new(
        settings: &Settings,
        revision: u64,
        problems: Vec<Problem>,
    ) -> Self {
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
        let view = SettingsView::new(&settings, 7, Vec::new());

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
