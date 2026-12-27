//! The definitions. One file per section, in the order people see them.

use crate::{
    kind::Kind,
    settings::Settings,
    value::{Typed, Value},
};
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, fmt, marker::PhantomData, sync::LazyLock};

/// Defines a section: a typed key for the server's code and the definition
/// of each setting, side by side so they cannot drift apart.
macro_rules! section {
    (
        $id:literal, $title:literal, $help:literal;
        $($(#[doc = $doc:literal])* $name:ident: $type:ty = $key:literal {
            $title_of:literal,
            $help_of:literal,
            $kind:expr,
            $fallback:expr
            $(, applies: $applies:expr)?
            $(, level: $level:expr)?
            $(, place: $place:expr)?
            $(, private: $private:expr)?
            $(, older: [$($older:expr),+ $(,)?])?
            $(,)?
        })+
    ) => {
        #[allow(unused_imports)]
        use $crate::{
            catalog::{
                Applies, Fallback, Key, Level, OlderName, Place, Section, Setting,
            },
            kind::{Choice, Item, Kind},
            value::{Size, Value},
        };
        #[allow(unused_imports)]
        use std::{path::PathBuf, time::Duration};

        $(
            #[doc = $title_of]
            pub const $name: Key<$type> = Key::new($key);
        )+

        /// This section.
        pub static SECTION: Section = Section {
            id: $id,
            title: $title,
            help: $help,
            settings: &[$(Setting {
                key: $key,
                title: $title_of,
                help: $help_of,
                kind: $kind,
                fallback: $fallback,
                applies: section!(@or Applies::Restart $(, $applies)?),
                level: section!(@or Level::Everyday $(, $level)?),
                place: section!(@or Place::Console $(, $place)?),
                private: section!(@or false $(, $private)?),
                older: section!(@list $($($older),+)?),
            }),+],
        };

        #[cfg(test)]
        pub(super) fn read_every_default() {
            $({
                let setting = $name.setting();
                let value = setting.fallback();
                let read = <$type as $crate::Typed>::read(&value);
                assert!(read.is_some(), "{} is not a {}", $key, stringify!($type));
            })+
        }
    };
    (@or $default:expr) => { $default };
    (@or $default:expr, $given:expr) => { $given };
    (@list) => { &[] };
    (@list $($older:expr),+) => { &[$($older),+] };
}

pub mod backup;
pub mod conversion;
pub mod database;
pub mod discovery;
pub mod experimental;
pub mod folders;
pub mod history;
pub mod log;
pub mod metadata;
pub mod network;
pub mod remote;
pub mod scanning;
pub mod sign_in;
pub mod subtitles;

/// All sections, in the order people see them.
pub static SECTIONS: &[&Section] = &[
    &folders::SECTION,
    &scanning::SECTION,
    &metadata::SECTION,
    &conversion::SECTION,
    &sign_in::SECTION,
    &network::SECTION,
    &remote::SECTION,
    &history::SECTION,
    &subtitles::SECTION,
    &discovery::SECTION,
    &experimental::SECTION,
    &backup::SECTION,
    &database::SECTION,
    &log::SECTION,
];

/// Settings that belong together.
#[derive(Debug)]
pub struct Section {
    /// Its name in keys and in the settings file.
    pub id: &'static str,
    /// Its heading.
    pub title: &'static str,
    /// What it is about, in a sentence.
    pub help: &'static str,
    /// Its settings, the most useful first.
    pub settings: &'static [Setting],
}

/// One setting.
#[derive(Debug)]
pub struct Setting {
    /// Its name in the settings file, such as `scanning.watch.every`.
    pub key: &'static str,
    /// What the console calls it.
    pub title: &'static str,
    /// What it does and when to change it.
    pub help: &'static str,
    /// Its shape and limits.
    pub kind: Kind,
    /// What holds when nobody chose anything.
    pub fallback: Fallback,
    /// When a change counts.
    pub applies: Applies,
    /// Who needs it.
    pub level: Level,
    /// Where it may be changed.
    pub place: Place,
    /// Whether it is private although its kind does not say so.
    private: bool,
    /// Environment variables that set it in earlier versions.
    pub older: &'static [OlderName],
}

impl Setting {
    /// Whether the value may tell whose server it is, as the name of a machine
    /// often does. A report for others only says that there is one.
    pub fn is_private(&self) -> bool {
        self.private
            || matches!(self.kind, Kind::Secret { .. } | Kind::Url { .. })
    }

    /// The value that holds when nobody chose anything.
    pub fn fallback(&self) -> Value {
        match self.fallback {
            Fallback::Switch(on) => Value::Switch(on),
            Fallback::Number(number) => Value::Number(number),
            Fallback::Decimal(number) => Value::Decimal(number),
            Fallback::Text(text) => Value::Text(text.to_owned()),
            Fallback::List(texts) => {
                Value::List(texts.iter().map(|text| text.to_string()).collect())
            }
            Fallback::Machine { value, .. } => value(),
        }
    }
}

/// What holds when nobody chose anything.
#[derive(Clone, Copy)]
pub enum Fallback {
    /// On or off.
    Switch(bool),
    /// A whole number.
    Number(i64),
    /// A number with decimals.
    Decimal(f64),
    /// A text, a time, a size, a choice or a path.
    Text(&'static str),
    /// A list.
    List(&'static [&'static str]),
    /// Something that depends on the machine.
    Machine {
        /// Works it out.
        value: fn() -> Value,
        /// Explains it, such as `one per processor thread`.
        says: &'static str,
    },
}

impl fmt::Debug for Fallback {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Switch(on) => write!(f, "{on}"),
            Self::Number(number) => write!(f, "{number}"),
            Self::Decimal(number) => write!(f, "{number}"),
            Self::Text(text) => write!(f, "{text:?}"),
            Self::List(texts) => write!(f, "{texts:?}"),
            Self::Machine { says, .. } => f.write_str(says),
        }
    }
}

/// When a change counts.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Applies {
    /// As soon as it is saved.
    AtOnce,
    /// After the server has been restarted.
    Restart,
}

/// Who needs a setting.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Level {
    /// Most people who run a server.
    Everyday,
    /// People with an unusual library, machine or network.
    Advanced,
}

/// Where a setting may be changed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Place {
    /// In the console as well.
    Console,
    /// Only by someone with access to the machine: in the settings file, the
    /// environment or the system's own configuration. A program that the
    /// server runs belongs here, or a stolen session could run anything.
    Machine,
}

/// An environment variable from an earlier version.
#[derive(Debug, Clone, Copy)]
pub enum OlderName {
    /// It is written as the setting is now.
    Same(&'static str),
    /// It counts milliseconds.
    Millis(&'static str),
    /// It was on or off and is a choice now.
    Switch {
        /// The variable.
        name: &'static str,
        /// The choice that `true` stands for.
        on: &'static str,
        /// The choice that `false` stands for.
        off: &'static str,
    },
}

impl OlderName {
    /// The variable.
    pub fn name(&self) -> &'static str {
        match self {
            Self::Same(name)
            | Self::Millis(name)
            | Self::Switch { name, .. } => name,
        }
    }
}

/// The name of a setting, with the type that server code reads it as.
pub struct Key<T> {
    name: &'static str,
    kind: PhantomData<fn() -> T>,
}

impl<T: Typed> Key<T> {
    pub(crate) const fn new(name: &'static str) -> Self {
        Self {
            name,
            kind: PhantomData,
        }
    }

    /// The name in the settings file.
    pub fn name(&self) -> &'static str {
        self.name
    }

    /// The definition.
    pub fn setting(&self) -> &'static Setting {
        find(self.name).expect("a key is made together with its setting")
    }
}

impl<T> fmt::Debug for Key<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name)
    }
}

static BY_KEY: LazyLock<BTreeMap<&'static str, &'static Setting>> =
    LazyLock::new(|| {
        settings().map(|setting| (setting.key, setting)).collect()
    });

/// Every setting, in the order people see them.
pub fn settings() -> impl Iterator<Item = &'static Setting> {
    SECTIONS.iter().flat_map(|section| section.settings)
}

/// The setting with this key.
pub fn find(key: &str) -> Option<&'static Setting> {
    BY_KEY.get(key).copied()
}

/// Whether settings have keys below this name.
pub fn has_group(name: &str) -> bool {
    let below = format!("{name}.");
    let next = BY_KEY.range(below.as_str()..).next();
    next.is_some_and(|(key, _)| key.starts_with(&below))
}

/// The key that someone probably meant.
pub fn nearest(key: &str) -> Option<&'static str> {
    let distances = BY_KEY.keys().map(|known| (distance(key, known), *known));
    let (distance, known) = distances.min()?;
    (distance <= 2 + key.len() / 8).then_some(known)
}

/// How many letters have to change to make one word of the other.
fn distance(a: &str, b: &str) -> usize {
    let b: Vec<char> = b.chars().collect();
    let mut row: Vec<usize> = (0..=b.len()).collect();
    for (i, letter) in a.chars().enumerate() {
        let mut diagonal = row[0];
        row[0] = i + 1;
        for (j, other) in b.iter().enumerate() {
            let same = diagonal + usize::from(letter != *other);
            diagonal = row[j + 1];
            row[j + 1] = same.min(diagonal + 1).min(row[j] + 1);
        }
    }
    row[b.len()]
}

/// Settings that contradict each other, each with what is wrong.
pub fn contradictions(
    settings: &Settings,
) -> Vec<(&'static Setting, &'static str)> {
    let rules = [
        scanning::RULES,
        sign_in::RULES,
        network::RULES,
        remote::RULES,
        discovery::RULES,
    ];
    rules
        .into_iter()
        .flatten()
        .filter(|rule| (rule.broken)(settings))
        .map(|rule| {
            let setting = find(rule.key).expect("a rule is about a setting");
            (setting, rule.message)
        })
        .collect()
}

/// Something that has to hold between several settings.
pub(crate) struct Rule {
    /// The setting to correct.
    key: &'static str,
    /// Whether the settings break it.
    broken: fn(&Settings) -> bool,
    /// What is wrong, to be read after the setting's title.
    message: &'static str,
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;

    #[test]
    fn every_definition_is_whole() {
        let mut keys = BTreeSet::new();
        let mut names = BTreeSet::new();
        for section in SECTIONS {
            for setting in section.settings {
                let key = setting.key;
                assert!(key.starts_with(&format!("{}.", section.id)), "{key}");
                assert!(keys.insert(key), "{key} is defined twice");
                assert!(!setting.title.ends_with('.'), "{key}: title");
                assert!(setting.help.ends_with('.'), "{key}: help");
                let value = setting.fallback();
                let checked = setting.kind.check(&value);
                assert_eq!(checked, Ok(value), "{key}: default");
                for older in setting.older {
                    let name = older.name();
                    assert!(names.insert(name), "{name} is used twice");
                }
            }
        }
        // A key that is also the start of others could not be written down.
        for key in &keys {
            assert!(!has_group(key), "{key} is a setting and a group");
        }
        assert!(contradictions(&Settings::default()).is_empty());
    }

    /// Whoever adds a setting that takes any text decides whether a report may
    /// show it to everybody. If not, it needs `private: true`.
    #[test]
    fn what_can_name_a_machine_is_private() {
        let shown = BTreeSet::from([
            // Patterns and programs, because files are often the cause.
            "scanning.files.skip_paths",
            "conversion.ffmpeg",
            "conversion.ffprobe",
            // Languages, models and words that others have made up.
            "metadata.language",
            "metadata.region",
            "network.https.ciphers",
            "network.browsers.methods",
            "network.browsers.headers",
            "subtitles.search.languages",
            "discovery.model",
            "discovery.provider",
            "discovery.local.model",
            "log.filter",
            // Mostly a number, and the report replaces those.
            "network.listen",
        ]);
        let text = "https://muellers.example";
        let any = [Value::from(text), Value::List(vec![text.into()])];
        let takes_any = |setting: &&Setting| {
            any.iter().any(|value| setting.kind.check(value).is_ok())
        };
        let open = settings().filter(|setting| !setting.is_private());
        let open = open.filter(takes_any).map(|setting| setting.key);
        assert_eq!(open.collect::<BTreeSet<_>>(), shown);
    }

    #[test]
    fn every_default_reads_as_its_type() {
        folders::read_every_default();
        scanning::read_every_default();
        metadata::read_every_default();
        conversion::read_every_default();
        sign_in::read_every_default();
        network::read_every_default();
        remote::read_every_default();
        history::read_every_default();
        subtitles::read_every_default();
        discovery::read_every_default();
        experimental::read_every_default();
        backup::read_every_default();
        database::read_every_default();
        log::read_every_default();
    }

    #[test]
    fn a_slip_of_the_pen_is_recognized() {
        let every = scanning::WATCH_EVERY.name();
        assert_eq!(nearest("scanning.watch.evry"), Some(every));
        assert_eq!(nearest("scaning.watch.every"), Some(every));
        assert_eq!(nearest("plugins"), None);
    }
}
