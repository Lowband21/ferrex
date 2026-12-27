//! The values in use and where each of them comes from.

use crate::{
    catalog::{self, Applies, Key, Setting},
    value::{Typed, Value},
};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet},
    fmt,
};

/// Values for some of the settings, by key.
#[derive(Clone, Default, PartialEq)]
pub struct Layer(BTreeMap<&'static str, Value>);

impl fmt::Debug for Layer {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let secret = |key: &str| {
            catalog::find(key).is_none_or(|setting| setting.kind.is_secret())
        };
        let shown = self.0.iter().map(|(key, value)| {
            let hidden = secret(key).then(|| "***".to_owned());
            (key, hidden.unwrap_or_else(|| value.to_string()))
        });
        f.debug_map().entries(shown).finish()
    }
}

impl Layer {
    /// The value of a setting in this layer.
    pub fn get(&self, key: &str) -> Option<&Value> {
        self.0.get(key)
    }

    /// Sets a value, or takes it out of the layer.
    pub fn set(&mut self, setting: &Setting, value: Option<Value>) {
        match value {
            Some(value) => self.0.insert(setting.key, value),
            None => self.0.remove(setting.key),
        };
    }

    /// All values, by key.
    pub fn iter(&self) -> impl Iterator<Item = (&'static str, &Value)> {
        self.0.iter().map(|(key, value)| (*key, value))
    }

    /// Whether the layer says nothing.
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// Takes over every value of another layer.
    pub fn cover_with(&mut self, other: Self) {
        self.0.extend(other.0);
    }
}

/// What the system around the server says about its settings.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Declared {
    /// Who says so, such as `NixOS`, for people to read.
    pub by: String,
    /// The values.
    pub layer: Layer,
    /// Settings that the console must not change.
    pub locked: BTreeSet<&'static str>,
}

/// Where the value in use comes from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Origin {
    /// Nobody chose anything else.
    Default,
    /// The system around the server declares it.
    Declared,
    /// Someone set it in the console or in the settings file.
    Set,
}

/// Something in a file or the environment that could not be used.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Problem {
    /// Where it is, such as `ferrex.toml, line 12` or a variable's name.
    pub place: String,
    /// What is wrong with it.
    pub message: String,
}

/// The settings of a server at one moment.
#[derive(Debug, Clone, Default)]
pub struct Settings {
    declared: Declared,
    set: Layer,
}

impl Settings {
    /// Puts the layers together. Every value has to have passed its check.
    pub fn new(declared: Declared, set: Layer) -> Self {
        Self { declared, set }
    }

    /// The value in use, as the type its key promises.
    pub fn get<T: Typed>(&self, key: &Key<T>) -> T {
        let setting = key.setting();
        T::read(&self.value(setting))
            .or_else(|| T::read(&setting.fallback()))
            .expect("the catalog's tests read every setting as its type")
    }

    /// The value in use.
    pub fn value(&self, setting: &Setting) -> Value {
        let key = setting.key;
        let chosen = match self.origin(setting) {
            Origin::Set => self.set.get(key),
            Origin::Declared => self.declared.layer.get(key),
            Origin::Default => None,
        };
        chosen.cloned().unwrap_or_else(|| setting.fallback())
    }

    /// Where the value in use comes from.
    pub fn origin(&self, setting: &Setting) -> Origin {
        let key = setting.key;
        if self.set.get(key).is_some() && !self.is_locked(setting) {
            Origin::Set
        } else if self.declares(setting) {
            Origin::Declared
        } else {
            Origin::Default
        }
    }

    /// Whether the system says something else than the default. A module may
    /// pass on every default, and that is not worth telling people.
    fn declares(&self, setting: &Setting) -> bool {
        let declared = self.declared.layer.get(setting.key);
        declared.is_some_and(|value| *value != setting.fallback())
    }

    /// Whether the console must not change it.
    pub fn is_locked(&self, setting: &Setting) -> bool {
        self.declared.locked.contains(setting.key)
    }

    /// What the system around the server declares.
    pub fn declared(&self) -> &Declared {
        &self.declared
    }

    /// What someone set in the console or in the settings file.
    pub fn set(&self) -> &Layer {
        &self.set
    }

    /// The same system with other values set in the console.
    pub fn with_set(&self, set: Layer) -> Self {
        Self {
            declared: self.declared.clone(),
            set,
        }
    }

    /// The settings whose value in use differs between the two.
    pub fn differences(&self, other: &Self) -> Vec<&'static Setting> {
        catalog::settings()
            .filter(|setting| self.value(setting) != other.value(setting))
            .collect()
    }

    /// The settings whose value only counts after the next start of a server
    /// that `started` with these.
    pub fn waiting(&self, started: &Self) -> Vec<&'static Setting> {
        let mut changed = self.differences(started);
        changed.retain(|setting| setting.applies == Applies::Restart);
        changed
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::catalog::scanning::{WATCH_EVERY, WATCH_MODE};
    use std::time::Duration;

    fn text(text: &str) -> Option<Value> {
        Some(Value::Text(text.into()))
    }

    #[test]
    fn printing_settings_for_a_log_hides_secrets() {
        let key = crate::catalog::metadata::TMDB_KEY.setting();
        let mut set = Layer::default();
        set.set(key, text("0123456789abcdef"));
        set.set(WATCH_EVERY.setting(), text("5m"));
        let printed = format!("{:?}", Settings::default().with_set(set));
        assert!(!printed.contains("0123456789abcdef"), "{printed}");
        assert!(printed.contains("5m"));
    }

    #[test]
    fn the_console_goes_before_the_system_and_that_before_the_default() {
        let every = WATCH_EVERY.setting();
        let mut declared = Declared {
            by: "NixOS".into(),
            ..Default::default()
        };
        let mut settings = Settings::default();
        let default = settings.get(&WATCH_EVERY);
        assert_eq!(settings.origin(every), Origin::Default);

        declared.layer.set(every, text("2m"));
        settings = Settings::new(declared.clone(), Layer::default());
        assert_eq!(settings.get(&WATCH_EVERY), Duration::from_secs(120));
        assert_eq!(settings.origin(every), Origin::Declared);

        let mut set = Layer::default();
        set.set(every, text("5m"));
        let changed = settings.with_set(set.clone());
        assert_eq!(changed.get(&WATCH_EVERY), Duration::from_secs(300));
        assert_eq!(changed.origin(every), Origin::Set);
        let keys: Vec<_> = settings
            .differences(&changed)
            .iter()
            .map(|s| s.key)
            .collect();
        assert_eq!(keys, [every.key]);

        // A lock holds even over a value that was set before it.
        declared
            .locked
            .extend([every.key, WATCH_MODE.setting().key]);
        let locked = Settings::new(declared.clone(), set);
        assert_eq!(locked.get(&WATCH_EVERY), Duration::from_secs(120));
        assert_eq!(locked.origin(WATCH_MODE.setting()), Origin::Default);
        declared.layer.set(every, None);
        let bare = Settings::new(declared, Layer::default());
        assert_eq!(bare.get(&WATCH_EVERY), default);
    }
}
