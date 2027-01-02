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
    /// Zero reads source access and status without listing any stations.
    pub limit: Option<usize>,
}

impl GuideQuery {
    /// A Channels visit must never request a station's programme data.
    /// The nil filter also matches no stations on servers that clamp the
    /// minimum page size to one.
    pub fn access() -> Self {
        Self {
            limit: Some(0),
            channel: Some(Uuid::nil()),
            ..Self::default()
        }
    }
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
    /// This login can watch but cannot change the lineup or schedule.
    #[serde(default)]
    pub read_only: bool,
    /// Guide bookings and Record now can check the reviewed listing.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub checks_airing: bool,
    pub channels: Vec<Station>,
    pub sources: Vec<SourceStatus>,
}

/// Entry points for this login. A source can still be loading or have no
/// matching stations. Recording permission controls writes only.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum GuideAccess {
    #[default]
    None,
    Recordings,
    Live,
}

impl Guide {
    pub fn access(&self) -> GuideAccess {
        if self.version != 1 {
            GuideAccess::None
        } else if !self.sources.is_empty() {
            GuideAccess::Live
        } else if self.recordings_available {
            GuideAccess::Recordings
        } else {
            GuideAccess::None
        }
    }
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

impl Station {
    /// The programme spanning this instant, using the guide’s half-open interval.
    pub fn at(&self, now: i64) -> Option<&Programme> {
        self.programmes
            .iter()
            .find(|p| p.start <= now && now < p.end)
    }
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
    /// XMLTV omitted the stop time. The next listing supplies the estimate.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub end_inferred: bool,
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
        /// Precondition for guide bookings and Record now. The server supplies the metadata.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        expected_airing: Option<AirTime>,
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
    /// Resolve one conflict without changing any rule or stopping a capture.
    RecordInstead {
        choice: AiringChoice,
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

/// Confirm the actual show and padded interval, including guide corrections
/// made after a recording ID was assigned.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct BookedAiring {
    pub id: Uuid,
    pub programme: Uuid,
    /// Opaque revision of the station and listing the viewer compared.
    pub revision: Uuid,
    pub start: i64,
    pub end: i64,
}

impl From<&Recording> for BookedAiring {
    fn from(row: &Recording) -> Self {
        // Programme IDs follow the station and start time. An episode can
        // change in place. Keep both sides of an offer small and bind only
        // the identifying fields, so a synopsis edit won't invalidate it.
        let p = &row.programme;
        let labels = serde_json::to_vec(&(
            &row.station,
            &p.title,
            &p.subtitle,
            p.season,
            p.episode,
            p.start,
            p.end,
            p.end_inferred,
            p.new,
        ))
        .expect("serializable airing fields");
        Self {
            id: row.id,
            programme: p.id,
            revision: Uuid::new_v5(&row.channel, &labels),
            start: row.start,
            end: row.end,
        }
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct AiringChoice {
    pub record: BookedAiring,
    pub skip: BookedAiring,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Recorder {
    pub now: i64,
    /// Session restriction independent of the permissions on each source.
    #[serde(default)]
    pub read_only: bool,
    pub storage: Storage,
    pub rules: Vec<Rule>,
    pub recordings: Vec<Recording>,
    pub destinations: Vec<Destination>,
    /// The viewer's own eligible pairs. Capacity is rechecked on confirmation.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub choices: Vec<AiringChoice>,
    /// Only playable, authorized recordings, grouped by their published series.
    /// Never persisted in the recorder ledger. This view belongs to the caller.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub shelf: Vec<WatchGroup>,
    /// Returned just to the scheduling client. A replay of the same request
    /// identifies the same rule, even if the listings have changed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub saved_rule: Option<Uuid>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct WatchGroup {
    /// The published series ID, or the item ID of a standalone recording.
    pub id: Uuid,
    pub lead: Uuid,
    pub editions: Vec<WatchEdition>,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub struct WatchEdition {
    /// References an entry in the same response's recordings.
    pub id: Uuid,
    pub position_ms: u64,
    /// The same watch policy as Continue Watching, including mapped endings.
    pub resume: bool,
    pub watched: bool,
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
        assert_eq!(archived.access(), GuideAccess::Recordings);
        assert_eq!(guide.access(), GuideAccess::Live);
        assert!(archived.read_only && !guide.read_only && !recorder.read_only);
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
        let card = &recorder.shelf[0];
        assert_eq!(card.lead, job.id);
        assert_eq!(card.id, job.media.unwrap().series.unwrap());
        assert_eq!(card.editions[0].position_ms, 734_000);
        assert!(card.editions[0].resume);
        let family: Recorder =
            serde_json::from_value(fixture["household"].clone()).unwrap();
        assert_eq!(json!(family), fixture["household"]);
        assert!(family.read_only);
        let edition = &family.recordings[0];
        assert!(edition.shared && edition.rule.is_nil() && !edition.protected);
        assert_eq!(edition.media, job.media);
        assert!(family.shelf.is_empty()); // Version 1 servers can omit it.
        assert_eq!(
            fixture["retain"],
            json!(Command::Retain {
                recording: job.id,
                library: recorder.destinations[0].id,
            })
        );
    }

    #[test]
    fn one_airing_choice_roundtrips_both_reviewed_bookings() {
        let fixture: serde_json::Value = serde_json::from_str(include_str!(
            "../../../fixtures/broadcast/series.json"
        ))
        .unwrap();
        let recorder: Recorder =
            serde_json::from_value(fixture["competition"].clone()).unwrap();
        assert_eq!(json!(recorder), fixture["competition"]);
        let choice = recorder.choices[0];
        assert_eq!(choice.record, BookedAiring::from(&recorder.recordings[0]));
        assert_eq!(choice.skip, BookedAiring::from(&recorder.recordings[1]));
        let mut corrected = recorder.recordings[1].clone();
        corrected.programme.description = Some("Updated synopsis".into());
        assert_eq!(choice.skip, BookedAiring::from(&corrected));
        corrected.programme.episode = Some(4);
        assert_ne!(choice.skip, BookedAiring::from(&corrected));
        let command = Command::RecordInstead { choice };
        assert_eq!(json!(command), fixture["record_instead"]);
        assert_eq!(
            serde_json::from_value::<Command>(
                fixture["record_instead"].clone()
            )
            .unwrap(),
            command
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
    /// Unix timestamp in milliseconds of the oldest buffered frame.
    pub first_ms: Option<i64>,
    pub ended: bool,
    pub problem: Option<String>,
    /// Updated with the lease even while paused, independent of a search or
    /// date filter left behind in the guide. Absent on a recording screen.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub air: Option<OnAir>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct OnAir {
    pub channel: Uuid,
    pub station: String,
    pub number: String,
    pub now: i64,
    pub can_record: bool,
    /// Whether this viewer is recording this channel. Unknown while a booking
    /// is being committed. Never reflects a different viewer's tuner usage.
    pub own_recording: Option<bool>,
    pub listings: Vec<AirTime>,
}

/// A small title strip for the playback clock, without full guide text.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct AirTime {
    pub start: i64,
    pub end: i64,
    /// XMLTV omitted the stop time. The next listing supplies the estimate.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub end_inferred: bool,
    pub title: String,
    pub subtitle: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub season: Option<u16>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub episode: Option<u16>,
}

impl From<&Programme> for AirTime {
    fn from(p: &Programme) -> Self {
        Self {
            start: p.start,
            end: p.end,
            end_inferred: p.end_inferred,
            title: p.title.clone(),
            subtitle: p.subtitle.clone(),
            season: p.season,
            episode: p.episode,
        }
    }
}
