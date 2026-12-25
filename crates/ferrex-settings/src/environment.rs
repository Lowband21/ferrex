//! Settings from environment variables.
//!
//! Every setting has a variable of its own: `scanning.watch.every` is
//! `FERREX__SCANNING__WATCH__EVERY`, as in other home server programs. Names
//! that Ferrex used before still work.

use crate::{
    catalog::{self, OlderName, Setting},
    kind::Kind,
    settings::{Layer, Problem},
    value::{Value, write_time},
};
use std::{collections::BTreeMap, io, time::Duration};

/// What the environment says.
#[derive(Debug, Default)]
pub struct Reading {
    /// The values that can be used.
    pub layer: Layer,
    /// Which variable gave each of them.
    pub names: BTreeMap<&'static str, String>,
    /// The variables that cannot be used.
    pub problems: Vec<Problem>,
}

/// The variable that sets this setting.
pub fn name(setting: &Setting) -> String {
    format!("FERREX__{}", setting.key.replace('.', "__").to_uppercase())
}

/// Reads all settings from the environment.
///
/// A variable that is set to nothing counts as not set, because container
/// templates pass empty fields on. With `_FILE` after its name, a secret is
/// read from the file the variable names.
pub fn read(
    variable: impl Fn(&str) -> Option<String>,
    file: impl Fn(&str) -> io::Result<String>,
) -> Reading {
    let given = |name: &str| {
        variable(name)
            .map(|text| text.trim().to_owned())
            .filter(|text| !text.is_empty())
    };
    let mut reading = Reading::default();
    for setting in catalog::settings() {
        let own = name(setting);
        let same = OlderName::Same("");
        let mut names = vec![(own.as_str(), &same)];
        names.extend(setting.older.iter().map(|older| (older.name(), older)));
        for (name, form) in names {
            let from_file = format!("{name}_FILE");
            let (name, text) = if let Some(text) = given(name) {
                (name.to_owned(), Ok(text))
            } else if setting.kind.is_secret()
                && let Some(path) = given(&from_file)
            {
                let text = file(&path).map(|text| text.trim().to_owned());
                (from_file, text.map_err(|e| format!("names {path}: {e}")))
            } else {
                continue;
            };
            let value = text
                .and_then(|text| parse(&setting.kind, &text, form))
                .and_then(|value| setting.kind.check(&value));
            match value {
                Ok(value) => {
                    reading.layer.set(setting, Some(value));
                    reading.names.insert(setting.key, name);
                }
                Err(message) => {
                    reading.problems.push(Problem {
                        place: name,
                        message,
                    });
                }
            }
            break;
        }
    }
    reading
}

/// Reads a value as someone types it on a command line.
pub fn read_value(setting: &Setting, text: &str) -> Result<Value, String> {
    let same = OlderName::Same("");
    let value = parse(&setting.kind, text.trim(), &same)?;
    setting.kind.check(&value)
}

fn parse(kind: &Kind, text: &str, form: &OlderName) -> Result<Value, String> {
    match form {
        OlderName::Same(_) => {}
        OlderName::Millis(_) => {
            let millis = text.parse().map(Duration::from_millis);
            return match millis {
                Ok(time) => Ok(Value::Text(write_time(time))),
                Err(_) => Err("has to be a number of milliseconds".into()),
            };
        }
        OlderName::Switch { on, off, .. } => {
            let chosen = if switch(text)? { on } else { off };
            return Ok(Value::Text((*chosen).into()));
        }
    }
    Ok(match kind {
        Kind::Switch => Value::Switch(switch(text)?),
        Kind::Number { .. } => text
            .parse()
            .map_or_else(|_| Value::Text(text.into()), Value::Number),
        Kind::Decimal { .. } => text
            .parse()
            .map_or_else(|_| Value::Text(text.into()), Value::Decimal),
        Kind::List { .. } => {
            let texts = text.split(',').map(str::trim);
            let texts = texts.filter(|text| !text.is_empty());
            Value::List(texts.map(str::to_owned).collect())
        }
        _ => Value::Text(text.into()),
    })
}

fn switch(text: &str) -> Result<bool, String> {
    match text.to_ascii_lowercase().as_str() {
        "true" | "yes" | "on" | "1" => Ok(true),
        "false" | "no" | "off" | "0" => Ok(false),
        _ => Err("has to be true or false".into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::catalog::{metadata::TMDB_KEY, scanning::WATCH_EVERY};

    fn environment(variables: &[(&str, &str)]) -> Reading {
        let variable = |name: &str| {
            let found = variables.iter().find(|(given, _)| *given == name);
            found.map(|(_, text)| (*text).to_owned())
        };
        read(variable, |path| match path {
            "/run/secrets/tmdb" => Ok("0123456789abcdef\n".into()),
            _ => Err(io::ErrorKind::NotFound.into()),
        })
    }

    #[test]
    fn older_names_work_and_the_new_name_goes_first() {
        let key = TMDB_KEY.setting().key;
        let reading = environment(&[("TMDB_API_KEY", "older-older-older")]);
        assert_eq!(reading.names[key], "TMDB_API_KEY");
        let both = environment(&[
            ("TMDB_API_KEY", "older-older-older"),
            ("FERREX__METADATA__TMDB_KEY", "newer-newer-newer"),
        ]);
        let value = both.layer.get(key);
        assert_eq!(value, Some(&Value::Text("newer-newer-newer".into())));
    }

    #[test]
    fn a_secret_can_come_from_a_file() {
        let reading =
            environment(&[("TMDB_API_KEY_FILE", "/run/secrets/tmdb")]);
        let value = reading.layer.get(TMDB_KEY.setting().key);
        assert_eq!(value, Some(&Value::Text("0123456789abcdef".into())));
        let missing = environment(&[("TMDB_API_KEY_FILE", "/nowhere")]);
        assert!(missing.layer.is_empty());
        assert_eq!(missing.problems[0].place, "TMDB_API_KEY_FILE");
    }

    #[test]
    fn a_mistake_is_named_and_an_empty_field_is_none() {
        let name = name(WATCH_EVERY.setting());
        let reading = environment(&[(&name, "often"), ("TMDB_API_KEY", " ")]);
        assert!(reading.layer.is_empty());
        assert_eq!(reading.problems.len(), 1);
        assert_eq!(reading.problems[0].place, name);
    }
}
