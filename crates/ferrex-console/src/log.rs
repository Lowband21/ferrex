//! What the server wrote down about its work.

use serde::{Deserialize, Serialize};
use std::fmt::Write as _;

/// Where the log is. A [`Question`] says which lines to send.
pub const LOG: &str = "/api/v1/admin/log";
/// A text file about the server for someone who helps.
pub const REPORT: &str = "/api/v1/admin/log/report";
/// The most lines that one answer has.
pub const PAGE: usize = 500;

/// One thing that happened.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Line {
    /// Its number. Later lines have larger ones, also after a restart.
    pub id: u64,
    /// When it happened, as RFC 3339 with milliseconds.
    pub at: String,
    /// How much it matters.
    pub level: Level,
    /// The part of the server that wrote it, such as `scan` or `sign in`.
    pub part: String,
    /// What happened.
    pub text: String,
    /// What it was about, as names and values.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub about: Vec<(String, String)>,
}

/// How much a line matters.
#[derive(
    Debug,
    Clone,
    Copy,
    Default,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Serialize,
    Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum Level {
    /// Steps that only someone who looks for a fault wants to see.
    Trace,
    /// Details that help to find a fault.
    Debug,
    /// The normal course of things.
    #[default]
    Info,
    /// Something that may need someone.
    Warn,
    /// Something that did not work.
    Error,
}

impl Level {
    /// From the least to the most important.
    pub const ALL: [Self; 5] = [
        Self::Trace,
        Self::Debug,
        Self::Info,
        Self::Warn,
        Self::Error,
    ];

    /// Its name in addresses and files.
    pub fn name(self) -> &'static str {
        match self {
            Self::Trace => "trace",
            Self::Debug => "debug",
            Self::Info => "info",
            Self::Warn => "warn",
            Self::Error => "error",
        }
    }

    /// What to call it.
    pub fn title(self) -> &'static str {
        match self {
            Self::Trace => "Trace",
            Self::Debug => "Debug",
            Self::Info => "Info",
            Self::Warn => "Warning",
            Self::Error => "Error",
        }
    }
}

/// Which lines somebody wants.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Question {
    /// Only what came after this number, for a log that is being followed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub after: Option<u64>,
    /// Only what came before this number, to go further back.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub before: Option<u64>,
    /// Only lines that matter at least this much.
    #[serde(default)]
    pub level: Level,
    /// Only lines of this part of the server.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub part: Option<String>,
    /// Only lines with all of these words.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub find: String,
}

impl Question {
    /// The address to ask at.
    pub fn address(&self) -> String {
        let mut address = format!("{LOG}?level={}", self.level.name());
        if let Some(after) = self.after {
            let _ = write!(address, "&after={after}");
        }
        if let Some(before) = self.before {
            let _ = write!(address, "&before={before}");
        }
        if let Some(part) = &self.part {
            let _ = write!(address, "&part={}", crate::escape(part));
        }
        if !self.find.trim().is_empty() {
            let _ = write!(address, "&find={}", crate::escape(&self.find));
        }
        address
    }

    /// Whether a line is one of those that somebody wants.
    pub fn wants(&self, line: &Line) -> bool {
        self.after.is_none_or(|after| line.id > after)
            && self.before.is_none_or(|before| line.id < before)
            && line.level >= self.level
            && self.part.as_ref().is_none_or(|part| *part == line.part)
            && self.find.split_whitespace().all(|word| line.contains(word))
    }
}

impl Line {
    /// Whether a word is anywhere in it, whatever its case.
    fn contains(&self, word: &str) -> bool {
        let word = word.to_lowercase();
        let has = |text: &str| text.to_lowercase().contains(&word);
        has(&self.text)
            || has(&self.part)
            || self
                .about
                .iter()
                .any(|(name, value)| has(name) || has(value))
    }

    /// The whole line as text, to copy it.
    pub fn plain(&self) -> String {
        let mut text = format!(
            "{} {:<5} {}: {}",
            self.at,
            self.level.name(),
            self.part,
            self.text
        );
        for (name, value) in &self.about {
            let _ = write!(text, " {name}={value}");
        }
        text
    }
}

/// Lines of the log, the latest last.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Page {
    /// The lines.
    pub lines: Vec<Line>,
    /// The number of the last line there is, wanted or not. Ask with it as
    /// `after` to follow the log.
    pub last: u64,
    /// Whether there are more such lines before these.
    pub more: bool,
    /// Every part of the server that wrote something, in order.
    pub parts: Vec<String>,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line() -> Line {
        Line {
            id: 7,
            at: "2026-01-02T03:04:05.678Z".into(),
            level: Level::Warn,
            part: "scan".into(),
            text: "The folder does not answer".into(),
            about: vec![("folder".into(), "/media/Films".into())],
        }
    }

    #[test]
    fn a_question_finds_words_in_any_order_and_place() {
        let find = |find: &str| {
            Question {
                find: find.into(),
                ..Question::default()
            }
            .wants(&line())
        };
        assert!(find("films ANSWER"));
        assert!(find("  "));
        assert!(!find("films question"));
    }

    #[test]
    fn a_question_leaves_out_what_is_known_or_unimportant() {
        let wants = |after, before, level| {
            let part = Some("scan".to_owned());
            let question = Question {
                after,
                before,
                level,
                part,
                find: String::new(),
            };
            question.wants(&line())
        };
        assert!(wants(Some(6), Some(8), Level::Warn));
        assert!(!wants(Some(7), None, Level::Warn));
        assert!(!wants(None, Some(7), Level::Warn));
        assert!(!wants(None, None, Level::Error));
    }

    #[test]
    fn what_people_type_arrives_as_they_typed_it() {
        let question = Question {
            after: Some(3),
            find: "a&b=ü 1".into(),
            ..Question::default()
        };
        assert_eq!(
            question.address(),
            "/api/v1/admin/log?level=info&after=3&find=a%26b%3D%C3%BC%201"
        );
    }
}
