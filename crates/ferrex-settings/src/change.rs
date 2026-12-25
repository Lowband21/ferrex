//! Checking what someone wants to change, before anything happens.

use crate::{
    catalog::{self, Applies, Place, Setting},
    settings::{Layer, Settings},
    value::Value,
};
use serde::{Deserialize, Serialize};

/// One wish.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Change {
    /// The setting.
    pub key: String,
    /// Its new value. `None` returns to what the system declares, or to the
    /// default.
    #[serde(default)]
    pub value: Option<Value>,
}

/// Why a wish cannot be granted.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Refusal {
    /// The setting it is about.
    pub key: String,
    /// What is wrong, to be read after the setting's title.
    pub message: String,
}

/// Changes that passed every check.
#[derive(Debug, Clone)]
pub struct Checked {
    /// The server's settings with the changes.
    pub settings: Settings,
    /// What to write into the file.
    pub written: Vec<(&'static Setting, Option<Value>)>,
    /// The settings whose value in use becomes another one.
    pub changed: Vec<&'static Setting>,
}

impl Checked {
    /// Whether some of it only counts after a restart.
    pub fn needs_restart(&self) -> bool {
        self.changed
            .iter()
            .any(|setting| setting.applies == Applies::Restart)
    }
}

/// Checks all changes together. Either all of them can be made or none.
pub fn check(
    current: &Settings,
    changes: &[Change],
) -> Result<Checked, Vec<Refusal>> {
    let mut refused = Vec::new();
    let mut set: Layer = current.set().clone();
    let mut written = Vec::with_capacity(changes.len());
    for Change { key, value } in changes {
        let mut refuse = |message: String| {
            refused.push(Refusal {
                key: key.clone(),
                message,
            });
        };
        let Some(setting) = catalog::find(key) else {
            refuse("is not a setting of this server".into());
            continue;
        };
        if current.is_locked(setting) {
            let by = &current.declared().by;
            refuse(format!("is locked by {by}"));
            continue;
        }
        if setting.place == Place::Machine {
            refuse("can only be changed on the machine itself".into());
            continue;
        }
        let value = value.as_ref().map(|value| setting.kind.check(value));
        match value.transpose() {
            Ok(value) => {
                set.set(setting, value.clone());
                written.push((setting, value));
            }
            Err(message) => refuse(message),
        }
    }
    let next = current.with_set(set);
    let known: Vec<_> = catalog::contradictions(current);
    for (setting, message) in catalog::contradictions(&next) {
        // A server that already runs with one must stay changeable.
        if !known.iter().any(|(other, _)| other.key == setting.key) {
            let key = setting.key.to_owned();
            refused.push(Refusal {
                key,
                message: message.to_owned(),
            });
        }
    }
    if !refused.is_empty() {
        return Err(refused);
    }
    let changed = current.differences(&next);
    Ok(Checked {
        settings: next,
        written,
        changed,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        Declared,
        catalog::scanning::{WATCH_EVERY, WATCH_SLOWEST},
    };

    fn change(key: &str, value: Option<&str>) -> Change {
        let value = value.map(|text| Value::Text(text.into()));
        Change {
            key: key.into(),
            value,
        }
    }

    #[test]
    fn all_changes_are_made_or_none() {
        let current = Settings::default();
        let every = WATCH_EVERY.name();
        let refused = check(
            &current,
            &[
                change(every, Some("5m")),
                change("scanning.speed", Some("fast")),
                change(WATCH_SLOWEST.name(), Some("never")),
            ],
        )
        .unwrap_err();
        assert_eq!(refused.len(), 2, "{refused:?}");

        let checked = check(&current, &[change(every, Some("300s"))]).unwrap();
        assert_eq!(checked.written[0].1, Some(Value::Text("5m".into())));
        assert_eq!(checked.changed.len(), 1);
        // Setting what is in use already is allowed and changes nothing.
        let same = check(&checked.settings, &[change(every, Some("5m"))]);
        assert!(same.unwrap().changed.is_empty());
        let back = check(&checked.settings, &[change(every, None)]).unwrap();
        assert!(back.settings.set().is_empty());
    }

    #[test]
    fn values_that_contradict_each_other_are_refused_together() {
        let current = Settings::default();
        let wrong = [
            change(WATCH_EVERY.name(), Some("20m")),
            change(WATCH_SLOWEST.name(), Some("10m")),
        ];
        let refused = check(&current, &wrong).unwrap_err();
        assert_eq!(refused[0].key, WATCH_SLOWEST.name());
    }

    #[test]
    fn a_session_cannot_choose_the_programs_the_server_runs() {
        let current = Settings::default();
        for key in ["conversion.ffmpeg", "conversion.ffprobe"] {
            let wish = [change(key, Some("/media/uploads/anything"))];
            assert_eq!(check(&current, &wish).unwrap_err()[0].key, key);
        }
    }

    #[test]
    fn a_locked_setting_says_who_locked_it() {
        let mut declared = Declared {
            by: "NixOS".into(),
            ..Default::default()
        };
        declared.locked.insert(WATCH_EVERY.name());
        let current = Settings::new(declared, Layer::default());
        let refused =
            check(&current, &[change(WATCH_EVERY.name(), None)]).unwrap_err();
        assert_eq!(refused[0].message, "is locked by NixOS");
    }
}
