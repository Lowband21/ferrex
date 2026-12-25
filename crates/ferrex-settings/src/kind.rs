//! The shapes a setting can have, with their limits.

use crate::value::{
    AUTOMATIC, Value, read_size, read_time, write_size, write_time,
};
use serde::Serialize;
use std::{net::SocketAddr, time::Duration};

/// One entry of a choice.
#[derive(Debug, Clone, Copy, Serialize)]
pub struct Choice {
    /// What stands in the settings file.
    pub value: &'static str,
    /// What the console calls it.
    pub title: &'static str,
}

/// What a list contains.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Item {
    /// File name endings, without the dot.
    Extension,
    /// Any short text.
    Text,
}

/// The shape of a setting.
#[derive(Debug, Clone, Copy, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Kind {
    /// On or off.
    Switch,
    /// A whole number.
    Number {
        /// Smallest number allowed.
        min: i64,
        /// Largest number allowed.
        max: i64,
        /// What is counted, such as `folders`.
        unit: &'static str,
        /// Whether `automatic` leaves the number to Ferrex.
        automatic: bool,
    },
    /// A number with decimals.
    Decimal {
        /// Smallest number allowed.
        min: f64,
        /// Largest number allowed.
        max: f64,
    },
    /// A length of time.
    Time {
        /// Shortest time allowed, in milliseconds.
        min: u64,
        /// Longest time allowed, in milliseconds.
        max: u64,
    },
    /// A number of bytes.
    Size {
        /// Smallest size allowed, in bytes.
        min: u64,
        /// Largest size allowed, in bytes.
        max: u64,
    },
    /// One of a few.
    Choice {
        /// The entries, in the order they are shown.
        of: &'static [Choice],
    },
    /// A line of text.
    Text {
        /// Whether it may stay empty.
        optional: bool,
    },
    /// Several short texts.
    List {
        /// What they are.
        of: Item,
    },
    /// A folder or file on the server.
    Path {
        /// Whether it is a folder.
        folder: bool,
        /// Whether it may stay empty.
        optional: bool,
    },
    /// An address and port to listen on, such as `0.0.0.0:3000`.
    Socket,
    /// A web address.
    Url {
        /// Whether it has to be encrypted.
        https: bool,
    },
    /// Something nobody else may read. It is never sent back to a client.
    Secret {
        /// Fewest characters allowed.
        min: usize,
    },
}

const LONGEST: usize = 4_096;

impl Kind {
    /// Checks a value and brings it into the form that is stored, or says in
    /// a few words what is wrong with it.
    pub fn check(&self, value: &Value) -> Result<Value, String> {
        match (self, value) {
            (Self::Switch, Value::Switch(_)) => Ok(value.clone()),
            (Self::Switch, _) => Err("has to be on or off".into()),
            (
                Self::Number {
                    automatic: true, ..
                },
                Value::Text(text),
            ) if text.eq_ignore_ascii_case(AUTOMATIC) => {
                Ok(Value::Text(AUTOMATIC.into()))
            }
            (
                Self::Number {
                    min,
                    max,
                    unit,
                    automatic,
                },
                value,
            ) => {
                let or = if *automatic { ", or automatic" } else { "" };
                let unit = if unit.is_empty() {
                    String::new()
                } else {
                    format!(" {unit}")
                };
                match value {
                    Value::Number(n) if (min..=max).contains(&n) => {
                        Ok(value.clone())
                    }
                    _ => Err(format!(
                        "has to be a whole number from {min} to {max}{unit}{or}"
                    )),
                }
            }
            (Self::Decimal { min, max }, value) => {
                let number = match value {
                    Value::Decimal(number) => *number,
                    Value::Number(number) => *number as f64,
                    _ => f64::NAN,
                };
                if number >= *min && number <= *max {
                    Ok(Value::Decimal(number))
                } else {
                    Err(format!("has to be a number from {min} to {max}"))
                }
            }
            (Self::Time { min, max }, value) => {
                let shown = |ms: &u64| write_time(Duration::from_millis(*ms));
                let time = text(value).and_then(read_time);
                match time {
                    Some(time)
                        if (u128::from(*min)..=u128::from(*max))
                            .contains(&time.as_millis()) =>
                    {
                        Ok(Value::Text(write_time(time)))
                    }
                    Some(_) => Err(format!(
                        "has to be from {} to {}",
                        shown(min),
                        shown(max)
                    )),
                    None => Err("has to be a time such as 30s or 5m".into()),
                }
            }
            (Self::Size { min, max }, value) => {
                match text(value).and_then(read_size) {
                    Some(size) if (min..=max).contains(&&size) => {
                        Ok(Value::Text(write_size(size)))
                    }
                    Some(_) => Err(format!(
                        "has to be from {} to {}",
                        write_size(*min),
                        write_size(*max)
                    )),
                    None => Err("has to be a size such as 20 GB".into()),
                }
            }
            (Self::Choice { of }, value) => {
                let chosen = text(value).and_then(|text| {
                    of.iter().find(|one| one.value.eq_ignore_ascii_case(text))
                });
                chosen.map(|one| Value::Text(one.value.into())).ok_or_else(
                    || {
                        let all: Vec<_> =
                            of.iter().map(|one| one.value).collect();
                        format!("has to be one of {}", all.join(", "))
                    },
                )
            }
            (Self::List { of }, Value::List(texts)) => list(*of, texts),
            (Self::List { .. }, _) => Err("has to be a list".into()),
            (_, value) => {
                let Some(text) = text(value).map(str::trim) else {
                    return Err("has to be a text".into());
                };
                if text.len() > LONGEST || text.contains(['\n', '\r', '\0']) {
                    return Err("has to be one line of ordinary length".into());
                }
                self.check_line(text)?;
                Ok(Value::Text(text.to_owned()))
            }
        }
    }

    /// Shapes that are a line of text with rules of their own.
    fn check_line(&self, line: &str) -> Result<(), String> {
        let empty = line.is_empty();
        match self {
            Self::Text { optional } if empty && !optional => {
                Err("must not be empty".into())
            }
            Self::Path { optional: true, .. } if empty => Ok(()),
            Self::Path { .. } if !line.starts_with('/') => {
                Err("has to be a full path that starts with /".into())
            }
            Self::Socket if line.parse::<SocketAddr>().is_err() => {
                Err("has to be an address with a port, such as 0.0.0.0:3000"
                    .into())
            }
            Self::Url { https } if !empty => {
                let rest = line.strip_prefix("https://").or_else(|| {
                    line.strip_prefix("http://").filter(|_| !https)
                });
                let host = rest.and_then(|rest| rest.split(['/', '?']).next());
                match host {
                    Some(host) if !host.is_empty() && !host.contains('@') => {
                        Ok(())
                    }
                    _ if *https => Err("has to start with https:// and must \
                                        not contain a password"
                        .into()),
                    _ => {
                        Err("has to be a web address without a password".into())
                    }
                }
            }
            Self::Secret { min } if !empty && line.chars().count() < *min => {
                Err(format!("needs at least {min} characters"))
            }
            _ => Ok(()),
        }
    }

    /// Whether the value must never leave the server.
    pub fn is_secret(&self) -> bool {
        matches!(self, Self::Secret { .. })
    }
}

fn text(value: &Value) -> Option<&str> {
    match value {
        Value::Text(text) => Some(text),
        _ => None,
    }
}

fn list(of: Item, texts: &[String]) -> Result<Value, String> {
    let mut kept: Vec<String> = Vec::with_capacity(texts.len());
    for text in texts {
        let text = match of {
            Item::Text => text.trim().to_owned(),
            Item::Extension => {
                text.trim().trim_start_matches('.').to_ascii_lowercase()
            }
        };
        let odd = |c: char| matches!(c, '/' | '\\' | '*' | '.');
        if text.is_empty() || text.len() > LONGEST {
            return Err("must not have empty entries".into());
        }
        if of == Item::Extension && text.contains(odd) {
            return Err(format!("has `{text}`, which is not a file ending"));
        }
        if !kept.contains(&text) {
            kept.push(text);
        }
    }
    Ok(Value::List(kept))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn said(kind: Kind, value: Value) -> String {
        kind.check(&value).unwrap_err()
    }

    #[test]
    fn values_are_stored_in_one_form() {
        let time = Kind::Time {
            min: 1_000,
            max: 86_400_000,
        };
        let text = |text: &str| Value::Text(text.into());
        assert_eq!(time.check(&text("90 sec")), Ok(text("1m 30s")));
        let list = Kind::List {
            of: Item::Extension,
        };
        let given = [".MKV", "mp4", "mkv"].map(String::from).to_vec();
        let kept = ["mkv", "mp4"].map(String::from).to_vec();
        assert_eq!(list.check(&Value::List(given)), Ok(Value::List(kept)));
        let number = Kind::Number {
            min: 1,
            max: 8,
            unit: "films",
            automatic: true,
        };
        assert_eq!(number.check(&text("Automatic")), Ok(text("automatic")));
    }

    #[test]
    fn a_refusal_says_what_would_be_right() {
        let number = Kind::Number {
            min: 1,
            max: 8,
            unit: "films",
            automatic: true,
        };
        assert_eq!(
            said(number, Value::Number(9)),
            "has to be a whole number from 1 to 8 films, or automatic"
        );
        let time = Kind::Time {
            min: 10_000,
            max: 3_600_000,
        };
        let text = |text: &str| Value::Text(text.into());
        assert_eq!(said(time, text("1s")), "has to be from 10s to 1h");
        assert_eq!(
            said(time, Value::Number(5)),
            "has to be a time such as 30s or 5m"
        );
        let url = Kind::Url { https: true };
        for wrong in ["http://a.example", "https://", "https://me:pw@a.example"]
        {
            assert!(url.check(&text(wrong)).is_err(), "{wrong}");
        }
        let path = Kind::Path {
            folder: true,
            optional: false,
        };
        assert!(path.check(&text("media")).is_err());
    }
}
