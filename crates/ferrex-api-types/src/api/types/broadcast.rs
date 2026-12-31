//! Version 1 broadcast API. Instants are Unix seconds. Durations and padding are
//! seconds unless qualified. All identifiers come from Ferrex. In particular,
//! nothing in the guide is a provider URL, login or storage path.
//!
//! The current broadcast and a growing file are session transports. After
//! publication the ordinary movie or episode UUID is the playback authority.
use serde::{Deserialize, Serialize};
use uuid::Uuid;

/// Authenticated programme, preference, recording and tuning endpoints.
pub const ROOT: &str = "/api/v1/live";

/// Programme times are half-open. A missing guide is an empty programme list.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct GuideQuery {
    pub start: Option<i64>,
    pub end: Option<i64>,
    pub q: String,
    pub favourites: bool,
    pub show_hidden: bool,
    pub channel: Option<Uuid>,
    pub offset: usize,
    pub limit: Option<usize>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Guide {
    pub version: u8,
    pub now: i64,
    pub start: i64,
    pub end: i64,
    pub total: usize,
    /// A visible source is still fetching its first lineup or schedule.
    #[serde(default)]
    pub initializing: bool,
    /// At least one managed library pair is accessible, even when its
    /// live feed has been switched off or its provider is unavailable.
    #[serde(default)]
    pub recordings_available: bool,
    pub channels: Vec<Station>,
    pub sources: Vec<SourceStatus>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SourceStatus {
    pub id: Uuid,
    pub name: String,
    pub refreshed_at: Option<i64>,
    pub problem: Option<String>,
    /// None when there is no advertised or configured ceiling. Zero while unavailable.
    pub streams: Option<u16>,
    pub in_use: u16,
    pub can_record: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Station {
    pub id: Uuid,
    pub source: Uuid,
    pub name: String,
    pub number: String,
    pub group: Option<String>,
    pub favourite: bool,
    pub hidden: bool,
    /// One-based position within personal pins. Unpinned stations follow in source order.
    pub order: Option<i32>,
    pub programmes: Vec<Programme>,
}

#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default,
)]
#[serde(rename_all = "snake_case")]
pub enum Genre {
    Film,
    Series,
    Sport,
    News,
    #[default]
    Other,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Programme {
    pub id: Uuid,
    pub start: i64,
    pub end: i64,
    pub title: String,
    pub subtitle: Option<String>,
    pub description: Option<String>,
    pub genre: Genre,
    pub season: Option<u16>,
    pub episode: Option<u16>,
    /// None means there is no reliable premiere or rerun marker.
    pub new: Option<bool>,
    pub categories: Vec<String>,
    pub date: Option<String>,
}

#[derive(
    Debug, Clone, Copy, Serialize, Deserialize, Default, PartialEq, Eq,
)]
#[serde(default, deny_unknown_fields)]
pub struct Preference {
    pub favourite: bool,
    pub hidden: bool,
    /// One-based position within personal pins. Unpinned stations follow in source order.
    pub order: Option<i32>,
}

/// The server resolves programme metadata and times from the selected airing.
/// For a weekly timer, repeat the local start time on ISO weekdays (Monday 1)
/// in an IANA zone, keeping the specified elapsed duration over clock changes.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Schedule {
    Now {
        seconds: Option<u32>,
    },
    Programme {
        programme: Uuid,
    },
    Series {
        programme: Uuid,
        #[serde(default)]
        new_only: bool,
    },
    Timer {
        title: String,
        start: i64,
        end: i64,
        #[serde(default)]
        weekdays: Vec<u8>,
        #[serde(default)]
        zone: Option<String>,
    },
}

#[derive(
    Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq,
)]
#[serde(default, deny_unknown_fields)]
pub struct Options {
    pub before: u32,
    pub after: u32,
    pub priority: i16,
    pub keep_latest: Option<u16>,
    pub keep_days: Option<u16>,
    pub destination: Option<Uuid>,
    pub allow_repeats: bool,
}

/// One command per mutation. Request IDs make retries safe over flaky links.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub enum Command {
    Schedule {
        request: Uuid,
        channel: Uuid,
        schedule: Schedule,
        #[serde(default)]
        options: Options,
    },
    Revise {
        rule: Uuid,
        /// Omit to keep the current series filter.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        new_only: Option<bool>,
        options: Options,
    },
    CancelRule {
        rule: Uuid,
    },
    Cancel {
        recording: Uuid,
    },
    Protect {
        recording: Uuid,
        protected: bool,
    },
    Retain {
        recording: Uuid,
        library: Uuid,
    },
    Delete {
        recording: Uuid,
    },
    Restore {
        recording: Uuid,
    },
    Retry {
        recording: Uuid,
    },
    Preference {
        channel: Uuid,
        preference: Preference,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Rule {
    pub id: Uuid,
    pub source: Uuid,
    pub channel: Uuid,
    pub title: String,
    pub schedule: Schedule,
    pub options: Options,
    pub problem: Option<String>,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    Upcoming,
    Conflict,
    Recording,
    Finalizing,
    Completed,
    Partial,
    Failed,
    Cancelled,
    Deleted,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Recording {
    pub id: Uuid,
    /// A finished edition already visible through a recording library.
    /// Other accounts may play it. Only its scheduler manages the capture.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub shared: bool,
    pub source: Uuid,
    pub rule: Uuid,
    pub channel: Uuid,
    pub station: String,
    pub programme: Programme,
    /// Includes configured padding on personal bookings. Shared editions
    /// expose only the public programme interval.
    pub start: i64,
    pub end: i64,
    pub status: Status,
    pub problem: Option<String>,
    /// The viewer's own bookings occupying tuners at the first predicted
    /// conflict. Other viewers' identities and programmes are private.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub overlaps: Vec<Uuid>,
    pub protected: bool,
    pub permanent: bool,
    pub recover_until: Option<i64>,
    pub bytes: u64,
    pub duration_ms: u64,
    pub media: Option<Published>,
}

/// Identifies the ordinary library item. Series and season are absent for films.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub struct Published {
    pub file: Uuid,
    pub library: Uuid,
    pub item: Uuid,
    pub series: Option<Uuid>,
    pub season: Option<Uuid>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Destination {
    pub id: Uuid,
    pub name: String,
    pub series: bool,
    pub sources: Vec<Uuid>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct Storage {
    pub used: u64,
    pub quota: u64,
    pub available: u64,
    pub reserve: u64,
    pub trash_hours: u32,
    pub problem: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Recorder {
    pub now: i64,
    pub storage: Storage,
    pub rules: Vec<Rule>,
    pub recordings: Vec<Recording>,
    pub destinations: Vec<Destination>,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Hash)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Tune {
    Channel { channel: Uuid },
    Recording { recording: Uuid },
}

/// A short, scoped stream URL, relative to the connected server. It is a
/// credential. Clients must never log or persist it.
#[derive(Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Screen {
    pub id: Uuid,
    pub manifest: String,
    pub window_seconds: u32,
    pub start_at_beginning: bool,
}

impl std::fmt::Debug for Screen {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Screen")
            .field("id", &self.id)
            .finish_non_exhaustive()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    // The phone and TV test bundles consume these exact responses. Decoding
    // alone would miss an extra field or a change to omission of null values.
    #[test]
    fn clients_replay_the_same_series_guide_publication_and_filing_request() {
        let fixture: serde_json::Value = serde_json::from_str(include_str!(
            "../../../fixtures/broadcast/series.json"
        ))
        .unwrap();
        let guide: Guide =
            serde_json::from_value(fixture["guide"].clone()).unwrap();
        let recorder: Recorder =
            serde_json::from_value(fixture["recorder"].clone()).unwrap();
        let archived: Guide =
            serde_json::from_value(fixture["recordings_only"].clone()).unwrap();
        assert_eq!(json!(archived), fixture["recordings_only"]);
        assert!(archived.sources.is_empty() && archived.recordings_available);
        assert_eq!(guide.sources[0].streams, None);
        assert_eq!(json!(guide), fixture["guide"]);
        assert_eq!(json!(recorder), fixture["recorder"]);
        assert_eq!(
            recorder.recordings[0].programme,
            guide.channels[0].programmes[0]
        );
        assert_eq!(guide.channels[0].programmes[1].new, None);
        let job = &recorder.recordings[1];
        assert_eq!(job.media.unwrap().item, job.id);
        assert!(!job.shared);
        let family: Recorder =
            serde_json::from_value(fixture["household"].clone()).unwrap();
        assert_eq!(json!(family), fixture["household"]);
        let edition = &family.recordings[0];
        assert!(edition.shared && edition.rule.is_nil() && !edition.protected);
        assert_eq!(edition.media, job.media);
        assert_eq!(
            fixture["retain"],
            json!(Command::Retain {
                recording: job.id,
                library: recorder.destinations[0].id,
            })
        );
    }

    #[test]
    fn contracts_have_no_client_authority_or_upstream_addresses() {
        let id = Uuid::new_v4();
        let mut body = json!({"op":"schedule", "request":id,"channel":id,
            "schedule":{"kind":"series","programme":id,"new_only":true}});
        let command: Command = serde_json::from_value(body.clone()).unwrap();
        assert!(matches!(
            command,
            Command::Schedule {
                options: Options {
                    allow_repeats: false,
                    ..
                },
                ..
            }
        ));
        body["owner"] = json!(id);
        assert!(serde_json::from_value::<Command>(body).is_err());
        assert!(
            serde_json::from_value::<Tune>(json!({
                "kind":"channel","channel":id,"url":"http://example.invalid"
            }))
            .is_err()
        );
        let screen = Screen {
            id,
            manifest: "private-playback-ticket".into(),
            window_seconds: 900,
            start_at_beginning: false,
        };
        assert!(!format!("{screen:?}").contains("private-playback-ticket"));
    }
}

/// Validated periodically by a screen, including when paused.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Reception {
    /// Earliest addressable media time on this tune, independent of wall time.
    pub start_ms: u64,
    pub duration_ms: u64,
    pub first_ms: Option<i64>,
    pub ended: bool,
    pub problem: Option<String>,
}
