//! Whether the server is well, and what it needs from its operator.

use crate::{
    capital,
    clock::{Clock, lasting},
    connections::Part,
    page::Page,
};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

/// Where the server says how it is.
pub const HEALTH: &str = "/api/v1/admin/health";
/// Where it is asked to look again right now.
pub const LOOK_AGAIN: &str = "/api/v1/admin/health/look";

/// How the server is.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Health {
    /// The version that runs.
    pub version: String,
    /// When it started, as in `2026-12-25T01:30:00Z`.
    pub started_at: String,
    /// Where a browser on another device finds the console, as in
    /// `https://films.example.org`, if the server knows it. `/#backups` after
    /// it opens the page with this name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub address: Option<String>,
    /// What needs someone, the heaviest and oldest first.
    pub needs: Vec<Need>,
}

/// Something that does not go away by itself.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Need {
    /// Stays the same as long as it is the same need.
    pub key: String,
    /// How much it matters.
    pub weight: Weight,
    /// Since when.
    pub since: String,
    /// What is wrong, in a sentence without a full stop.
    pub title: String,
    /// What that means for people, and what to do.
    pub detail: String,
    /// What the console can offer to do about it.
    pub remedy: Option<Remedy>,
}

/// How much something matters.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum Weight {
    /// Good to know. Nothing suffers from it yet.
    Notice,
    /// Something does not work as it should.
    Attention,
    /// People notice it, or something may be lost.
    Trouble,
}

/// What the console can offer to do.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "do", rename_all = "snake_case")]
pub enum Remedy {
    /// Show a setting.
    OpenSetting {
        /// Its key.
        key: String,
    },
    /// Show a library, or all of them to somebody who has none yet.
    OpenLibrary {
        /// Its id, or nothing.
        id: String,
    },
    /// Show what films are converted with.
    OpenPlayback,
    /// Show what the server does in the background, and what failed.
    OpenJobs,
    /// Show all backups.
    OpenBackups,
    /// Show files whose match is missing or doubtful.
    OpenReview,
    /// Show other programs, and where messages go.
    OpenConnections {
        /// Which of them it is about, if it is about one.
        one: Option<(Part, String)>,
    },
    /// Show the systems of others that titles come from, or what is shared
    /// with them.
    OpenSources {
        /// The source or the share that it is about.
        one: Option<Uuid>,
        /// It is about a share.
        #[serde(default)]
        share: bool,
    },
    /// Look again, once someone did something about it.
    LookAgain,
    /// Something a newer server knows.
    #[serde(other)]
    Unknown,
}

impl Health {
    /// The one sentence that stands above everything else.
    pub fn summary(&self) -> String {
        let count = |weight| {
            self.needs
                .iter()
                .filter(|need| need.weight >= weight)
                .count()
        };
        match (count(Weight::Attention), count(Weight::Notice)) {
            (0, 0) => "Everything is well.".into(),
            (0, _) => "Running.".into(),
            (1, _) => "Running. One thing needs you.".into(),
            (many, _) => format!("Running. {} things need you.", number(many)),
        }
    }
}

impl Health {
    /// `Two things need you`, above the list of them.
    pub fn title(&self) -> String {
        match self.needs.len() {
            1 => "One thing needs you".into(),
            many => format!("{} things need you", number(many)),
        }
    }

    /// `Running for 4 days`.
    pub fn running(&self, clock: &Clock) -> Option<String> {
        let started = clock.read(&self.started_at)?.timestamp_millis();
        let seconds = (clock.now_ms() - started).max(0) / 1_000;
        Some(format!("Running for {}", lasting(seconds.unsigned_abs())))
    }
}

impl Need {
    /// Since when, and what it means.
    pub fn said(&self, clock: &Clock) -> String {
        format!("{}. {}", capital(&clock.since(&self.since)), self.detail)
    }
}

impl Remedy {
    /// The word on its button. A remedy that this console does not know gets
    /// none.
    pub fn word(&self) -> Option<&'static str> {
        Some(match self {
            Self::OpenSetting { .. } => "Open setting",
            Self::OpenLibrary { id } if id.is_empty() => "Add a library",
            Self::OpenLibrary { .. } => "Open library",
            Self::OpenReview => "Look at them",
            Self::OpenConnections { .. } => "Open connections",
            Self::OpenSources { share: true, .. } => "Open share",
            Self::OpenSources { .. } => "Open source",
            Self::OpenPlayback => "Open playback",
            Self::OpenJobs => "Open jobs",
            Self::OpenBackups => "Open backups",
            Self::LookAgain => "Check again",
            Self::Unknown => return None,
        })
    }

    /// The page that it opens, if it opens one.
    pub fn page(&self) -> Option<Page> {
        Some(match self {
            Self::OpenSetting { key } => {
                let section = key.split('.').next().unwrap_or_default();
                Page::with(section).map_or(Page::AllSettings, |(page, _)| page)
            }
            Self::OpenLibrary { .. } => Page::Libraries,
            Self::OpenPlayback => Page::Playback,
            Self::OpenJobs => Page::Jobs,
            Self::OpenBackups => Page::Backups,
            Self::OpenReview => Page::Review,
            Self::OpenConnections { .. } => Page::Connections,
            Self::OpenSources { .. } => Page::Sources,
            Self::LookAgain | Self::Unknown => return None,
        })
    }
}

/// Small numbers read better as words.
pub fn number(number: usize) -> String {
    const WORDS: [&str; 10] = [
        "No", "One", "Two", "Three", "Four", "Five", "Six", "Seven", "Eight",
        "Nine",
    ];
    WORDS
        .get(number)
        .map_or_else(|| number.to_string(), |w| (*w).to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn health(weights: &[Weight]) -> Health {
        let needs = weights.iter().map(|weight| Need {
            key: "key".into(),
            weight: *weight,
            since: "2026-12-25T01:30:00Z".into(),
            title: "Title".into(),
            detail: "Detail.".into(),
            remedy: None,
        });
        Health {
            version: "1".into(),
            started_at: "2026-12-25T01:30:00Z".into(),
            address: None,
            needs: needs.collect(),
        }
    }

    #[test]
    fn a_notice_does_not_call_for_anyone() {
        use Weight::{Attention, Notice, Trouble};
        let said = |weights: &[Weight]| health(weights).summary();
        assert_eq!(said(&[]), "Everything is well.");
        assert_eq!(said(&[Notice]), "Running.");
        assert_eq!(said(&[Notice, Trouble]), "Running. One thing needs you.");
        assert_eq!(
            said(&[Attention, Trouble]),
            "Running. Two things need you."
        );
    }

    #[test]
    fn a_remedy_of_a_newer_server_is_no_error() {
        let remedy = r#"{"do":"order_a_disk","size":"14 TB"}"#;
        assert_eq!(
            serde_json::from_str::<Remedy>(remedy).unwrap(),
            Remedy::Unknown
        );
    }
}
