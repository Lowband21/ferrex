//! Setup shared by the two administrator consoles. Addresses are write-only.
//! Settings are staged until applied or restarted, with one revision per file generation.
use crate::ask::{self, Answer, Ask, Method, Request};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use uuid::Uuid;

/// Only administrators may see or stage receiver settings.
pub const SETUP: &str = "/api/v1/admin/live-tv";
/// Activate a reviewed file generation without restarting the server.
pub const ACTIVATE: &str = "/api/v1/admin/live-tv/activate";

/// Only the saved revision is accepted. Never submit another set of settings.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Activate {
    /// File revision displayed to the administrator.
    pub revision: String,
}

/// Search the running server's lineup while editing a correction.
pub const LOOKUP: &str = "/api/v1/admin/live-tv/stations";

/// Look up a channel without disclosing stream addresses or provider keys.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Lookup {
    /// Source key in the administrator settings.
    pub source: String,
    /// Shared account keys are already UUIDs.
    pub account: bool,
    /// Part of the name or channel number.
    pub query: String,
}

/// One match in the active lineup.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Choice {
    /// Station identity used by the guide and recorder.
    pub id: Uuid,
    /// Current number and name.
    pub label: String,
    /// Whether programme information is available.
    pub listed: bool,
}

/// The piece of setup being edited.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    /// Recording and timeshift limits.
    Storage,
    /// A playlist export or a single HLS URL.
    Playlist,
    /// A physical receiver or a compatible service.
    Tuner,
    /// The live feed from an existing account.
    Xtream,
    /// An override for a single channel.
    Correction,
}

impl Kind {
    /// Forms available from Add source.
    pub const SOURCES: [Self; 3] = [Self::Playlist, Self::Tuner, Self::Xtream];
    /// Name used for this form in both consoles.
    pub fn label(self) -> &'static str {
        match self {
            Self::Storage => "Recording storage",
            Self::Playlist => "M3U or M3U8",
            Self::Tuner => "HDHomeRun",
            Self::Xtream => "Xtream Codes",
            Self::Correction => "Channel correction",
        }
    }
    /// Short description above the editor.
    pub fn guidance(self) -> &'static str {
        match self {
            Self::Storage => {
                "Mount a separate writable folder on the server. Keep the same folder once recording starts. Retention applies to unprotected recordings."
            }
            Self::Playlist => {
                "Paste a playlist URL, including a Dispatcharr export. Enter local file paths directly in live-tv.toml on the server."
            }
            Self::Tuner => {
                "Use the receiver’s HTTP base address. Ferrex checks discover.json and lineup.json when it starts."
            }
            Self::Xtream => {
                "Live TV and on-demand playback share one login and connection limit. Only people allowed under Who may watch in Sources can tune in or record. Choose access to saved recordings here."
            }
            Self::Correction => {
                "Find a channel by name or number. You can also enter its playlist tvg-id, tuner number or Xtream stream number. Leave optional fields blank to keep the source values."
            }
        }
    }

    /// Fields in presentation order.
    pub fn controls(self) -> &'static [Field] {
        use Field::*;
        match self {
            Self::Storage => &[
                Directory, Quota, Reserve, Minutes, Buffer, Trash, Age, Count,
            ],
            Self::Playlist | Self::Tuner => &[
                Name,
                Location,
                Guide,
                Origins,
                Streams,
                Refresh,
                Share,
                Convert,
                RecordingsOnly,
            ],
            Self::Xtream => &[
                Account,
                Name,
                Guide,
                Refresh,
                Share,
                Convert,
                RecordingsOnly,
            ],
            Self::Correction => &[Channel, Name, Number, GuideId, Order, Hide],
        }
    }
}

/// A setting shared by the native and web forms.
#[derive(
    Debug, Copy, Clone, Serialize, Deserialize, PartialEq, Eq, PartialOrd, Ord,
)]
#[serde(rename_all = "snake_case")]
pub enum Field {
    /// Private writable directory on the server.
    Directory,
    /// Managed recording budget in GiB.
    Quota,
    /// Free space to leave on the recording volume in MiB.
    Reserve,
    /// Maximum playback window in minutes.
    Minutes,
    /// Buffer limit per tune in MiB.
    Buffer,
    /// Recovery period in hours.
    Trash,
    /// Optional retention limit in days.
    Age,
    /// Optional count of recordings to keep per rule.
    Count,
    /// Reference to an existing live provider.
    Account,
    /// Label to show in the guide.
    Name,
    /// Private address of the playlist or receiver.
    Location,
    /// Optional XMLTV override.
    Guide,
    /// Additional stream origins the operator approves.
    Origins,
    /// Optional limit on concurrent tunes.
    Streams,
    /// Import interval in minutes.
    Refresh,
    /// Allow multiple consumers of the same channel.
    Share,
    /// Convert to H.264 and AAC instead of keeping the original codecs.
    Convert,
    /// Leave the managed libraries available without connecting to the source.
    RecordingsOnly,
    /// Channel key within the source.
    Channel,
    /// Display number override.
    Number,
    /// Exact XMLTV identifier.
    GuideId,
    /// Sort position in the directory.
    Order,
    /// Exclude this channel from the source.
    Hide,
}

impl Field {
    /// Setting name including units where relevant.
    pub fn label(self) -> &'static str {
        use Field::*;
        match self {
            Directory => "Recording folder on the server",
            Quota => "Recording quota in GiB",
            Reserve => "Keep free in MiB",
            Minutes => "Rewind limit in minutes",
            Buffer => "Buffer per tune in MiB",
            Trash => "Hours to recover deleted recordings",
            Age => "Maximum age in days",
            Count => "Maximum recordings per rule",
            Account => "Shared account ID",
            Name => "Name",
            Location => "Source address",
            Guide => "XMLTV guide address",
            Origins => "Additional stream origins",
            Streams => "Maximum streams",
            Refresh => "Refresh every (minutes)",
            Share => {
                "Reuse a channel stream for multiple viewers and recordings"
            }
            Convert => "Convert to H.264 and AAC for compatibility",
            RecordingsOnly => {
                "Recordings only · Stop live viewing, recording and guide updates"
            }
            Channel => "Find a channel or enter its key",
            Number => "Channel number",
            GuideId => "XMLTV channel ID",
            Order => "Sort position",
            Hide => "Hide for everyone",
        }
    }
    /// Example or explanation for a new setting.
    pub fn hint(self) -> &'static str {
        use Field::*;
        match self {
            Directory => "/recordings",
            Quota => "100",
            Reserve => "2048",
            Minutes => "60",
            Buffer => "4096",
            Trash => "48",
            Age | Count => "Optional",
            Location => "Enter a server URL",
            Guide => "Optional",
            Origins => {
                "Comma-separated origins, e.g. https://video.example.org"
            }
            Refresh => "360",
            Streams => "Automatic",
            Account => "Account UUID",
            Name => "Display name",
            Channel => "Station identifier",
            Number | GuideId | Order => "Use the source value",
            Share | Convert | RecordingsOnly | Hide => "",
        }
    }
    /// Mask typed addresses and omit saved addresses.
    pub fn secret(self) -> bool {
        matches!(self, Self::Location | Self::Guide)
    }
    /// A digits-only keyboard is appropriate for these non-negative limits.
    pub fn numeric(self) -> bool {
        use Field::*;
        matches!(
            self,
            Quota
                | Reserve
                | Minutes
                | Buffer
                | Trash
                | Age
                | Count
                | Refresh
                | Streams
        )
    }
    /// Whether to render a switch.
    pub fn toggle(self) -> bool {
        matches!(
            self,
            Self::Share | Self::Convert | Self::RecordingsOnly | Self::Hide
        )
    }
}

/// Admission to a source, in addition to library grants.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Access {
    /// Allow any eligible viewer.
    pub everyone: bool,
    /// Explicit list used when everyone is off.
    pub viewers: BTreeSet<Uuid>,
    /// None grants recording to all admitted viewers. Empty means view only.
    pub recorders: Option<BTreeSet<Uuid>>,
    /// Libraries that recorders may add to without global update rights.
    #[serde(default)]
    pub file_into: BTreeSet<Uuid>,
}

/// One edit, possibly containing new private addresses.
#[derive(Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Form {
    /// Selects the fields and validation rules.
    pub kind: Kind,
    /// Stable source key for existing sources and channel corrections.
    pub source: Option<String>,
    /// Text of each entered value.
    pub values: BTreeMap<Field, String>,
    /// Admission settings on a source form.
    pub access: Option<Access>,
}

impl std::fmt::Debug for Form {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Form")
            .field("kind", &self.kind)
            .finish_non_exhaustive()
    }
}

impl Form {
    /// Start a blank edit with conservative access defaults.
    pub fn new(kind: Kind, source: Option<String>) -> Self {
        let mut values = BTreeMap::new();
        let access = Kind::SOURCES.contains(&kind).then(|| {
            values.insert(Field::Share, "true".to_string());
            values.insert(Field::Refresh, "360".to_string());
            Access::default()
        });
        Self {
            kind,
            source,
            values,
            access,
        }
    }
    /// Read the field, using empty text for an unset value.
    pub fn get(&self, field: Field) -> &str {
        self.values.get(&field).map(String::as_str).unwrap_or("")
    }
    /// Read a switch.
    pub fn on(&self, field: Field) -> bool {
        self.get(field) == "true"
    }
    /// Fields for this operation, omitting immutable identity.
    pub fn controls(&self) -> impl Iterator<Item = Field> + '_ {
        self.kind
            .controls()
            .iter()
            .copied()
            .filter(|f| *f != Field::Account || self.source.is_none())
            .filter(|f| *f != Field::RecordingsOnly || self.source.is_some())
    }
    /// Explain what an empty secret field will do.
    pub fn hint(&self, field: Field) -> &'static str {
        if field.secret() && self.source.is_some() {
            "Leave blank to keep the saved address"
        } else {
            field.hint()
        }
    }
    /// Check a filled-in value without sending a request or exposing it in errors.
    pub fn field_problem(&self, field: Field) -> Option<&'static str> {
        use Field::*;
        let raw = self.get(field).trim();
        if raw.is_empty() {
            return None;
        }
        let invalid = |min: i64, max: i64| {
            !raw.parse::<i64>().is_ok_and(|n| (min..=max).contains(&n))
        };
        let limit = i64::from(u32::MAX);
        let issue = match field {
            Quota if invalid(1, limit) => "Set a quota of at least 1 GiB.",
            Reserve if invalid(16, limit) => "Keep at least 16 MiB free.",
            Minutes if invalid(1, 1440) => {
                "Choose a rewind limit from 1 to 1,440 minutes."
            }
            Buffer if invalid(16, limit) => {
                "Allow at least 16 MiB for each buffer."
            }
            Trash if invalid(1, 8760) => {
                "Choose a Trash recovery period from 1 to 8,760 hours."
            }
            Age if invalid(1, 65535) => {
                "Choose 1 to 65,535 days or leave age blank."
            }
            Count if invalid(1, 65535) => {
                "Keep 1 to 65,535 recordings per rule or leave the count blank."
            }
            Refresh if invalid(1, 10080) => {
                "Refresh every 1 to 10,080 minutes."
            }
            Streams if invalid(1, 256) => {
                "Set 1 to 256 streams or leave blank for automatic limits."
            }
            Order if raw.parse::<i32>().is_err() => {
                "Enter a whole number for sort position."
            }
            Channel if raw.len() > 256 => "Shorten the channel name or key.",
            Name if self.access.is_some() && raw.len() > 160 => {
                "Shorten the source name."
            }
            _ => return None,
        };

        Some(issue)
    }
    /// First issue that prevents review, before server validation.
    pub fn problem(&self) -> Option<&'static str> {
        if self.kind == Kind::Storage
            && self.get(Field::Directory).trim().is_empty()
        {
            return Some("Enter the mounted recording folder.");
        }
        if self.kind == Kind::Correction
            && self.get(Field::Channel).trim().is_empty()
        {
            return Some("Find a channel or enter its key.");
        }
        if let Some(issue) =
            self.controls().find_map(|field| self.field_problem(field))
        {
            return Some(issue);
        }
        if let Some(access) = &self.access {
            if self.get(Field::Name).trim().is_empty() {
                return Some("Give this source a name.");
            }
            if self.source.is_none()
                && self.kind != Kind::Xtream
                && self.get(Field::Location).trim().is_empty()
            {
                return Some("Enter the source address.");
            }
            if self.source.is_none()
                && self.kind == Kind::Xtream
                && Uuid::parse_str(self.get(Field::Account)).is_err()
            {
                return Some("Choose a shared account.");
            }
            if !access.everyone && access.viewers.is_empty() {
                return Some("Choose who can watch.");
            }
        }
        None
    }
}

impl Form {
    /// Review what the server will use. Addresses, tokens and origin lists
    /// must not appear here, even for a newly entered private feed.
    fn review_settings(&self, setup: &Setup) -> Vec<(&'static str, String)> {
        use Field::*;
        let field = |key: Field| {
            let value = self.get(key).trim();
            if value.is_empty() { key.hint() } else { value }
        };
        if self.kind == Kind::Storage {
            let mut limits = vec![];
            if !self.get(Age).trim().is_empty() {
                limits.push(format!("Up to {} days", field(Age)));
            }
            if !self.get(Count).trim().is_empty() {
                limits
                    .push(format!("Keep the latest {} per rule", field(Count)));
            }
            if limits.is_empty() {
                limits.push("No age or count limit".to_owned());
            }
            return vec![
                (
                    "Storage",
                    format!(
                        "{} GiB quota · Keep {} MiB free",
                        field(Quota),
                        field(Reserve)
                    ),
                ),
                (
                    "Live buffer",
                    format!(
                        "Up to {} min or {} MiB per channel stream",
                        field(Minutes),
                        field(Buffer)
                    ),
                ),
                ("Retention", limits.join(" · ")),
                (
                    "Trash",
                    format!("{} h to restore deleted recordings", field(Trash)),
                ),
            ];
        }
        if self.kind == Kind::Correction {
            let inherited = |key| {
                if self.get(key).trim().is_empty() {
                    "From source"
                } else {
                    self.get(key).trim()
                }
            };
            return vec![
                ("Name", inherited(Name).into()),
                ("Number", inherited(Number).into()),
                ("Sort position", inherited(Order).into()),
                ("Guide match", inherited(GuideId).into()),
                (
                    "Visibility",
                    if self.on(Hide) {
                        "Hidden for everyone"
                    } else {
                        "Available in the guide"
                    }
                    .into(),
                ),
            ];
        }
        if self.on(RecordingsOnly) {
            return vec![];
        }
        let limit = match self.kind {
            Kind::Xtream => "Shared with the provider account",
            Kind::Playlist if self.get(Streams).trim().is_empty() => {
                "1 (playlist default)"
            }
            Kind::Tuner if self.get(Streams).trim().is_empty() => {
                "Detected from the receiver"
            }
            _ => field(Streams),
        };
        let guide = if !self.get(Guide).trim().is_empty() {
            "New XMLTV address"
        } else if self.source.is_some()
            && setup
                .sources
                .iter()
                .any(|s| s.form.source == self.source && s.guide_saved)
        {
            "Saved XMLTV address"
        } else {
            match self.kind {
                Kind::Tuner => "No XMLTV guide",
                Kind::Xtream => "Provider listings",
                _ => "Playlist guide if available",
            }
        };
        let mut details = vec![
            ("Stream limit", limit.to_owned()),
            (
                "Same channel",
                if self.on(Share) {
                    "Share a stream for viewing and recording"
                } else {
                    "Use a separate stream for each viewer and recording"
                }
                .into(),
            ),
            (
                "Video and audio",
                if self.on(Convert) {
                    "Convert to H.264 and AAC"
                } else {
                    "Keep source codecs"
                }
                .into(),
            ),
            ("Guide", guide.to_owned()),
            (
                "Refresh",
                field(Refresh)
                    .parse()
                    .map(crate::libraries::every)
                    .unwrap_or_else(|_| "Check the refresh interval".into()),
            ),
        ];
        if self.source.is_some() && !self.get(Location).trim().is_empty() {
            details
                .insert(0, ("Connection", "Replace the saved address".into()));
        }
        let origins = self
            .get(Origins)
            .split(',')
            .filter(|s| !s.trim().is_empty())
            .count();
        if origins > 0 {
            details.push(("Additional origins", origins.to_string()));
        }
        details
    }
}

/// A named choice in an account list.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Person {
    /// Stable account ID.
    pub id: Uuid,
    /// Label visible to the administrator.
    pub name: String,
}

/// One existing source in the settings file.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Source {
    /// Saved configuration without endpoint addresses.
    pub form: Form,
    /// Whether a guide override exists.
    pub guide_saved: bool,
    /// Most recent import result.
    pub status: String,
    /// Per-channel overrides.
    pub corrections: Vec<Form>,
    /// Active station names keyed only by saved correction keys.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub stations: BTreeMap<String, Choice>,
}

/// Redacted configuration and status of the running recorder.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Setup {
    /// Opaque token for optimistic concurrency.
    pub revision: String,
    /// Whether recording storage has been set up.
    pub configured: bool,
    /// Whether the running configuration differs from the saved one.
    pub restart: bool,
    /// Disk and retention settings.
    pub storage: Form,
    /// Disk capacity or a diagnostic.
    pub report: String,
    /// Saved sources.
    pub sources: Vec<Source>,
    /// Server accounts eligible for grants.
    pub people: Vec<Person>,
    /// Shared providers that allow live TV.
    #[serde(default)]
    pub accounts: Vec<Person>,
    /// Local libraries available to the administrator.
    #[serde(default)]
    pub libraries: Vec<Person>,
}

/// Stage one reviewed edit on the server.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Change {
    /// File generation used to prepare this edit.
    pub revision: String,
    /// The submitted values.
    pub form: Form,
    /// Remove the selected source or correction.
    pub remove: bool,
}

/// Editable form state is scoped to one visit. Never print a typed address.
#[derive(Clone)]
pub enum Action {
    /// Request a fresh snapshot.
    Reload,
    /// Explain the effect on live viewers before reloading.
    ReviewActivation,
    /// Apply the saved version between recording cycles.
    Activate,
    /// Expand or collapse optional controls, preserving draft values.
    Options,
    /// Open the specified editor.
    Edit(Form),
    /// Search the active lineup for a channel to correct.
    Find,
    /// Correct a specific guide entry.
    Choose(Choice),
    /// Change a single setting.
    Input(Field, String),
    /// Toggle admission for all viewers.
    Everyone,
    /// Toggle one viewer.
    View(Uuid),
    /// Toggle recording for all admitted viewers.
    EveryoneRecords,
    /// Toggle one recorder grant.
    Record(Uuid),
    /// Allow recorders on this source to file into one library.
    FileInto(Uuid),
    /// Show a summary, with true for a removal.
    Review(bool),
    /// Send the reviewed change.
    Apply,
    /// Leave the review or discard the edit.
    Back,
}
impl std::fmt::Debug for Action {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Live TV setup")
    }
}

/// Local editor and outstanding operation for this console.
#[derive(Debug, Default)]
pub struct Panel {
    /// Latest snapshot accepted for this visit.
    pub setup: Option<Setup>,
    /// Current unsaved edit.
    pub form: Option<Form>,
    /// Pending confirmation, true for a removal.
    pub review: Option<bool>,
    /// Displayable validation or server problem.
    pub issue: Option<String>,
    saved: Option<Form>,
    looking: bool,
    activating: bool,
    confirm_activation: bool,
    options: bool,
    feedback: Option<&'static str>,
    choices: Option<Vec<Choice>>,
    chosen: Option<Choice>,
    operation: u64,
    busy: bool,
}

impl Panel {
    /// Whether a request is pending.
    pub fn busy(&self) -> bool {
        self.busy
    }
    /// Whether navigation would discard an edit or a review.
    pub fn dirty(&self) -> bool {
        self.form != self.saved || self.review.is_some()
    }
    /// Forget the draft and invalidate outstanding replies.
    pub fn close(&mut self) {
        self.operation = self.operation.wrapping_add(1);
        self.busy = false;
        self.form = None;
        self.review = None;
        self.saved = None;
        self.issue = None;
        self.setup = None;
        self.looking = false;
        self.activating = false;
        self.confirm_activation = false;
        self.options = false;
        self.feedback = None;
        self.chosen = None;
        self.choices = None;
    }
    /// Apply a control event and return any resulting requests.
    pub fn edit(&mut self, action: Action) -> Vec<Request> {
        if self.busy {
            return vec![];
        }
        self.issue = None;
        self.feedback = None;
        if self.confirm_activation
            && !matches!(action, Action::Back | Action::Activate)
        {
            return vec![];
        }
        match action {
            Action::Options if self.form.is_some() && self.review.is_none() => {
                self.options = !self.options
            }
            Action::Back if self.confirm_activation => {
                self.confirm_activation = false
            }
            Action::ReviewActivation if self.form.is_none() => {
                self.confirm_activation = self
                    .setup
                    .as_ref()
                    .is_some_and(|s| s.restart && s.configured);
            }
            Action::Back if self.review.take().is_some() => {}
            Action::Back => {
                self.form = None;
                self.saved = None
            }
            Action::Edit(form)
                if self.setup.is_some() && self.form.is_none() =>
            {
                self.chosen = self
                    .setup
                    .as_ref()
                    .and_then(|setup| {
                        setup
                            .sources
                            .iter()
                            .find(|s| s.form.source == form.source)
                    })
                    .and_then(|s| s.stations.get(form.get(Field::Channel)))
                    .cloned();
                self.options = form.source.is_some()
                    || (form.kind == Kind::Storage
                        && self.setup.as_ref().is_some_and(|s| s.configured));
                self.choices = None;
                self.saved = Some(form.clone());
                self.form = Some(form);
            }
            Action::Reload if self.form.is_none() => return self.request(None),
            Action::Activate
                if self.form.is_none() && self.confirm_activation =>
            {
                self.confirm_activation = false;
                let Some(setup) =
                    self.setup.as_ref().filter(|s| s.configured && s.restart)
                else {
                    return vec![];
                };
                let request = Activate {
                    revision: setup.revision.clone(),
                };
                self.activating = true;
                self.busy = true;
                self.operation = self.operation.wrapping_add(1);
                return vec![Request {
                    ask: Ask::Broadcast(self.operation),
                    method: Method::Post,
                    path: ACTIVATE.into(),
                    body: Some(
                        serde_json::to_string(&request)
                            .expect("activation revision serializes"),
                    ),
                }];
            }
            Action::Find if self.review.is_none() => {
                let Some(form) =
                    self.form.as_ref().filter(|f| f.kind == Kind::Correction)
                else {
                    return vec![];
                };
                let Some(source) = form.source.clone() else {
                    return vec![];
                };
                let Some(saved) = self.setup.as_ref().and_then(|s| {
                    s.sources
                        .iter()
                        .find(|s| s.form.source.as_ref() == Some(&source))
                }) else {
                    return vec![];
                };
                let query = form.get(Field::Channel).trim().to_owned();
                let lookup = Lookup {
                    source,
                    account: saved.form.kind == Kind::Xtream,
                    query,
                };
                self.choices = None;
                self.looking = true;
                self.busy = true;
                self.operation = self.operation.wrapping_add(1);
                return vec![Request {
                    ask: Ask::Broadcast(self.operation),
                    method: Method::Post,
                    path: LOOKUP.into(),
                    body: Some(
                        serde_json::to_string(&lookup)
                            .expect("channel query serializes"),
                    ),
                }];
            }
            Action::Choose(choice) if self.review.is_none() => {
                if let Some(form) =
                    self.form.as_mut().filter(|f| f.kind == Kind::Correction)
                {
                    form.values
                        .insert(Field::Channel, format!("@{}", choice.id));
                    self.chosen = Some(choice);
                    self.choices = None;
                }
            }
            Action::Apply => {
                if let (Some(remove), Some(form), Some(setup)) =
                    (self.review, &self.form, &self.setup)
                {
                    if !remove && form.problem().is_some() {
                        return vec![];
                    }
                    let change = Change {
                        revision: setup.revision.clone(),
                        form: form.clone(),
                        remove,
                    };
                    return self.request(Some(
                        serde_json::to_string(&change)
                            .expect("setup serializes"),
                    ));
                }
            }
            Action::Review(remove)
                if self
                    .form
                    .as_ref()
                    .is_some_and(|f| remove || f.problem().is_none()) =>
            {
                self.review = Some(remove);
            }
            action if self.review.is_none() => {
                let Some(form) = &mut self.form else {
                    return vec![];
                };
                if let Action::Input(field, value) = action {
                    if form.kind.controls().contains(&field) {
                        if field == Field::Channel {
                            self.choices = None;
                            self.chosen = None;
                        }
                        if field == Field::Account {
                            let Some(accounts) =
                                self.setup.as_ref().map(|s| &s.accounts)
                            else {
                                return vec![];
                            };
                            let Some(chosen) = accounts
                                .iter()
                                .find(|a| a.id.to_string() == value)
                            else {
                                return vec![];
                            };
                            let name = form.get(Field::Name);
                            if name.trim().is_empty()
                                || accounts.iter().any(|a| {
                                    a.id.to_string() == form.get(field)
                                        && a.name == name
                                })
                            {
                                form.values
                                    .insert(Field::Name, chosen.name.clone());
                            }
                        }
                        form.values.insert(field, value);
                    }
                } else if let Some(grants) = &mut form.access {
                    match action {
                        Action::Everyone => grants.everyone = !grants.everyone,
                        Action::View(id) => flip(&mut grants.viewers, id),
                        Action::EveryoneRecords => {
                            grants.recorders =
                                grants.recorders.is_none().then(BTreeSet::new)
                        }
                        Action::FileInto(id) => flip(&mut grants.file_into, id),
                        Action::Record(id) => {
                            if let Some(set) = &mut grants.recorders {
                                flip(set, id)
                            }
                        }
                        _ => {}
                    }
                }
            }
            _ => {}
        }
        vec![]
    }
    fn request(&mut self, body: Option<String>) -> Vec<Request> {
        self.busy = true;
        self.operation = self.operation.wrapping_add(1);
        vec![Request {
            ask: Ask::Broadcast(self.operation),
            method: if body.is_some() {
                Method::Put
            } else {
                Method::Get
            },
            path: SETUP.into(),
            body,
        }]
    }
    /// Accept a reply only for the current operation.
    pub fn answer(&mut self, operation: u64, answer: Answer) {
        if !self.busy || self.operation != operation {
            return;
        }
        self.busy = false;
        self.review = None;
        if std::mem::take(&mut self.looking) {
            match ask::read::<Vec<Choice>>(answer){
                Ok(matches)=>self.choices=Some(matches),
                Err(_)=>self.issue=Some("No running lineup for this source. Check the source status or apply the saved settings.".into()),
            }
            return;
        }
        let activating = std::mem::take(&mut self.activating);
        match ask::read::<Setup>(answer){
            Ok(data)=>{
                self.feedback=if activating && !data.restart{Some("Live TV settings applied. Refresh status to check the new lineup.")}
                    else if self.form.is_some() && data.restart{Some("Changes saved. The running settings have not changed yet.")}
                    else{None};
                self.form=None;
                self.saved=None;
                self.setup=Some(data);
                self.issue=None;
            }
            Err(reason)=>self.issue=Some(match reason.status{
                Some(400|409) if activating=>reason.message,
                Some(409)=>"Settings changed elsewhere. Close this form and refresh before trying again.".into(),
                Some(403)=>"Only an administrator can configure Live TV.".into(),
                Some(404)=>"Update the server to set up Live TV.".into(),
                Some(400|422)=>"Check the folder, source address, access and limits. The server kept the previous configuration.".into(),
                _=>"Couldn’t verify the settings. Refresh to see what was saved.".into(),
            })
        }
    }
}
fn flip(set: &mut BTreeSet<Uuid>, id: Uuid) {
    if !set.remove(&id) {
        set.insert(id);
    }
}

/// Both hosts describe the same edits and use native controls for them.
#[derive(Debug)]
pub enum Line<'a> {
    /// Start a section.
    Heading(String),
    /// Labelled values for a review, without private addresses.
    Summary(Vec<(&'static str, String)>),
    /// Explain a setting or its current state.
    Note(String),
    /// Explain why the requested operation is unavailable.
    Problem(String),
    /// Related actions presented together.
    Buttons(Vec<Button>),
    /// A labelled yes or no choice.
    Switch(String, bool, Action),
    /// The current value and control type for one field.
    Input(&'a Form, Field),
}
/// An action rendered by the host console.
#[derive(Debug)]
pub struct Button {
    /// Text shown on the button.
    pub title: String,
    /// Event produced on activation.
    pub action: Action,
    /// Emphasize the primary action.
    pub lead: bool,
    /// Style as a destructive operation.
    pub danger: bool,
    /// Suppress activation.
    pub disabled: bool,
}
impl Button {
    fn new(title: impl Into<String>, action: Action) -> Self {
        Self {
            title: title.into(),
            action,
            lead: false,
            danger: false,
            disabled: false,
        }
    }
    fn lead(mut self) -> Self {
        self.lead = true;
        self
    }
    fn danger(mut self) -> Self {
        self.danger = true;
        self
    }
    fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }
}

impl Panel {
    /// Render the current editor state in reading order.
    pub fn lines(&self) -> Vec<Line<'_>> {
        use Line::*;
        let mut rows = vec![];
        if let Some(issue) = &self.issue {
            rows.push(Problem(issue.clone()))
        }
        if let Some(text) = self.feedback {
            rows.push(Note(text.into()))
        }
        if self.busy {
            rows.push(Note(
                if self.activating {
                    "Applying settings and refreshing channels…"
                } else if self.looking {
                    "Finding channels…"
                } else if self.form.is_some() {
                    "Saving Live TV settings…"
                } else {
                    "Reading Live TV settings…"
                }
                .into(),
            ));
            return rows;
        }
        let Some(data) = &self.setup else {
            rows.push(Buttons(vec![Button::new("Try again", Action::Reload)]));
            return rows;
        };
        if self.confirm_activation {
            rows.push(Heading("Apply Live TV changes?".into()));
            rows.push(Note("Applying closes live players and refreshes the guide. Ferrex leaves the running settings in place if a recording is in progress or starts soon.".into()));
            rows.push(Note(
                "You can also wait for the next server restart.".into(),
            ));
            rows.push(Buttons(vec![
                Button::new("Back", Action::Back),
                Button::new("Apply now", Action::Activate).lead(),
            ]));
            return rows;
        }
        if let Some(form) = &self.form {
            let title = form.kind.label();
            rows.push(Heading(if self.review == Some(false) {
                format!("Review · {title}")
            } else {
                title.into()
            }));
            if let Some(remove) = self.review {
                let summary = if remove {
                    if form.kind == Kind::Correction {
                        "Remove this correction and use the source settings?"
                            .into()
                    } else {
                        format!(
                            "Remove {}? This hides its recordings and pauses cleanup. Saved files still count toward the quota. To keep watching them, choose Recordings only instead. To restore access after removal, keep the source ID {} for live-tv.toml.",
                            form.get(Field::Name),
                            form.source.as_deref().unwrap_or_default()
                        )
                    }
                } else if form.kind == Kind::Storage {
                    format!(
                        "Use {} for recordings? A shorter retention period can move older, unprotected recordings to Trash when applied.",
                        form.get(Field::Directory)
                    )
                } else if let Some(rights) = &form.access {
                    let who = if rights.everyone {
                        "Everyone with library access".into()
                    } else if rights.viewers.len() == 1 {
                        data.people
                            .iter()
                            .find(|person| rights.viewers.contains(&person.id))
                            .map_or_else(
                                || {
                                    "One selected account with library access"
                                        .to_owned()
                                },
                                |person| {
                                    format!(
                                        "{} (with library access)",
                                        person.name
                                    )
                                },
                            )
                    } else {
                        format!(
                            "{} selected accounts with library access",
                            rights.viewers.len()
                        )
                    };
                    let mut message = if form.on(Field::RecordingsOnly) {
                        format!(
                            "Stop tuning {}? Scheduled programmes will be missed while this is on. {who} can still watch existing recordings. Retention and Trash expiry continue.",
                            form.get(Field::Name)
                        )
                    } else if form.kind == Kind::Xtream {
                        format!(
                            "Use {} for Live TV? {who} can watch recordings from this source, including existing ones. Live viewing also requires access to the provider account.",
                            form.get(Field::Name)
                        )
                    } else {
                        format!(
                            "Save {}? {who} can watch this source and its existing recordings once the change is applied.",
                            form.get(Field::Name)
                        )
                    };
                    if !form.on(Field::RecordingsOnly) {
                        let granted = match rights.recorders.as_ref().map(
                            |set| {
                                set.iter()
                                    .filter(|id| {
                                        rights.everyone
                                            || rights.viewers.contains(id)
                                    })
                                    .count()
                            },
                        ) {
                            None => "Everyone who can watch can also record."
                                .to_owned(),
                            Some(0) => {
                                "Viewing only. No one can schedule recordings."
                                    .to_owned()
                            }
                            Some(1) => {
                                "One selected account can record.".to_owned()
                            }
                            Some(n) => format!(
                                "Recording is limited to {n} selected accounts with access."
                            ),
                        };
                        message.push(' ');
                        message.push_str(&granted);
                    }
                    for library in &data.libraries {
                        if rights.file_into.contains(&library.id) {
                            message.push_str(&format!(
                                " Recorders may also file into {}.",
                                library.name
                            ));
                        }
                    }
                    message
                } else {
                    format!(
                        "Save the correction for {}?",
                        self.chosen.as_ref().map_or_else(
                            || form.get(Field::Channel),
                            |c| c.label.as_str()
                        )
                    )
                };
                rows.push(Note(summary));
                if !remove {
                    let values = form.review_settings(data);
                    if !values.is_empty() {
                        rows.push(Summary(values));
                    }
                    rows.push(Note("Saving keeps live players running. Applying the settings closes them.".into()));
                }
                let apply = Button::new(
                    if remove { "Remove" } else { "Save settings" },
                    Action::Apply,
                );
                rows.push(Buttons(vec![
                    Button::new("Back", Action::Back),
                    if remove { apply.danger() } else { apply.lead() },
                ]));
                return rows;
            }
            rows.push(Note(form.kind.guidance().into()));
            if form.source.is_some()
                && form.access.is_some()
                && form.kind != Kind::Xtream
            {
                rows.push(Note("Saved addresses stay on the server. Enter a new URL only to replace one.".into()));
            }
            let mut options = false;
            let mut visible_error = None;
            for field in form.controls() {
                let boundary = match form.kind {
                    Kind::Tuner | Kind::Playlist => field == Field::Origins,
                    Kind::Xtream => field == Field::Guide,
                    Kind::Storage => field == Field::Buffer,
                    Kind::Correction => false,
                };
                if boundary {
                    let label = match (form.kind, self.options) {
                        (Kind::Storage, false) => "Buffer size and retention",
                        (_, false) => "Stream and guide options",
                        (_, true) => "Fewer options",
                    };
                    rows.push(Buttons(vec![Button::new(
                        label,
                        Action::Options,
                    )]));
                    options = true;
                }
                if options && !self.options {
                    continue;
                }
                if field == Field::Trash {
                    rows.push(Heading("Automatic retention".into()));
                    rows.push(Note("Age and count limits apply to unprotected recordings. Leave either blank for no default limit.".into()));
                }
                if field == Field::Guide && form.kind == Kind::Xtream {
                    rows.push(Note("The provider guide is used by default. Enter a separate XMLTV address to override it.".into()));
                }
                if field == Field::Channel
                    && let Some(c) = &self.chosen
                {
                    rows.push(Note(format!(
                        "{} · {}",
                        c.label,
                        if c.listed {
                            "Guide available"
                        } else {
                            "No listings"
                        }
                    )));
                    if self
                        .saved
                        .as_ref()
                        .is_none_or(|s| s.get(field).is_empty())
                    {
                        rows.push(Buttons(vec![Button::new(
                            "Choose another channel",
                            Action::Input(field, String::new()),
                        )]));
                    }
                    continue;
                }
                if field == Field::Account {
                    let mut count = 0;
                    for account in &data.accounts {
                        let id = account.id.to_string();
                        if data.sources.iter().any(|s| {
                            s.form.kind == Kind::Xtream
                                && s.form.source.as_ref() == Some(&id)
                        }) {
                            continue;
                        }
                        count += 1;
                        let selected = form.get(field) == id;
                        let action = Action::Input(field, id);
                        let button = if selected {
                            Button::new(
                                format!("Selected · {}", account.name),
                                action,
                            )
                            .lead()
                        } else {
                            Button::new(account.name.clone(), action)
                        };
                        rows.push(Buttons(vec![button]));
                    }
                    if count == 0 {
                        rows.push(Note(if data.accounts.is_empty() {
                            "Connect or enable an Xtream Codes account in Sources first.".into()
                        } else {
                            "All enabled accounts are already in Live TV. Edit an existing source to change it.".into()
                        }));
                    }
                    continue;
                }
                if field.toggle() {
                    rows.push(Switch(
                        field.label().into(),
                        form.on(field),
                        Action::Input(field, (!form.on(field)).to_string()),
                    ));
                } else {
                    if visible_error.is_none() {
                        visible_error = form.field_problem(field);
                    }
                    rows.push(Input(form, field));
                }
                if field == Field::Channel {
                    rows.push(Buttons(vec![Button::new(
                        "Find channel",
                        Action::Find,
                    )]));
                    if let Some(matches) = &self.choices {
                        if matches.is_empty() {
                            rows.push(Note("No channels matched. Try the number or part of the name.".into()))
                        }
                        for c in matches {
                            let status = if c.listed {
                                "Guide available"
                            } else {
                                "No listings"
                            };
                            rows.push(Buttons(vec![Button::new(
                                format!("{} · {status}", c.label),
                                Action::Choose(c.clone()),
                            )]));
                        }
                        if matches.len() == 12 {
                            rows.push(Note("Showing the first 12 matches. Type more to narrow the search.".into()))
                        }
                    }
                }
            }
            if let Some(rights) = &form.access {
                rows.push(Heading("Who can watch".into()));
                rows.push(Note("Viewing also requires library access to both recording libraries for this source. Changes affect existing recordings.".into()));
                rows.push(Switch(
                    "All viewers".into(),
                    rights.everyone,
                    Action::Everyone,
                ));
                if !rights.everyone {
                    for person in &data.people {
                        rows.push(Switch(
                            format!("Watch · {}", person.name),
                            rights.viewers.contains(&person.id),
                            Action::View(person.id),
                        ))
                    }
                }
                rows.push(Heading("Who can record".into()));
                rows.push(Switch(
                    "All viewers of this source".into(),
                    rights.recorders.is_none(),
                    Action::EveryoneRecords,
                ));
                if let Some(allowed) = &rights.recorders {
                    if !allowed.iter().any(|id| {
                        rights.everyone || rights.viewers.contains(id)
                    }) {
                        rows.push(Note("Viewing only. Select a viewer to let them schedule recordings.".into()));
                    }
                    for person in data.people.iter().filter(|p| {
                        rights.everyone || rights.viewers.contains(&p.id)
                    }) {
                        rows.push(Switch(
                            format!("Record · {}", person.name),
                            allowed.contains(&person.id),
                            Action::Record(person.id),
                        ))
                    }
                }
                if !data.libraries.is_empty() {
                    rows.push(Heading("Add to Library".into()));
                    rows.push(Note("Choose where recorders without library management permission can keep broadcasts permanently. Only matching libraries with the same or a narrower audience qualify.".into()));
                    for library in &data.libraries {
                        rows.push(Switch(
                            library.name.clone(),
                            rights.file_into.contains(&library.id),
                            Action::FileInto(library.id),
                        ));
                    }
                }
            }
            if let Some(problem) = form.problem()
                && Some(problem) != visible_error
            {
                rows.push(Problem(problem.into()));
            }
            let mut buttons = vec![Button::new("Cancel", Action::Back)];
            if form.source.is_some()
                && (form.kind != Kind::Correction
                    || self.saved.as_ref().is_some_and(|f| {
                        !f.get(Field::Channel).is_empty()
                            && f.get(Field::Channel) == form.get(Field::Channel)
                    }))
            {
                buttons
                    .push(Button::new("Remove", Action::Review(true)).danger());
            }
            buttons.push(
                Button::new("Review", Action::Review(false))
                    .lead()
                    .disabled(form.problem().is_some()),
            );
            rows.push(Buttons(buttons));
            return rows;
        }
        if data.restart && data.configured {
            rows.push(Note(
                "Saved settings are waiting to be applied. You can review the impact now or wait for the next server restart.".into(),
            ));
            rows.push(Buttons(vec![
                Button::new("Apply saved settings", Action::ReviewActivation)
                    .lead(),
            ]));
        }
        if !data.configured {
            rows.push(Heading("Set up Live TV".into()));
            rows.push(Note("Start with a writable folder for rewind and recordings. Then add a tuner, playlist or provider account and choose who can watch.".into()));
        } else {
            rows.push(Heading("Recording storage".into()));
            rows.push(Note(data.report.clone()));
        }
        if data.configured {
            rows.push(Note(format!(
                "{} · {} GiB quota · {} min rewind · {} h in Trash",
                data.storage.get(Field::Directory),
                data.storage.get(Field::Quota),
                data.storage.get(Field::Minutes),
                data.storage.get(Field::Trash)
            )));
        }
        let storage = Button::new(
            if data.configured {
                "Change limits"
            } else {
                "Set up storage"
            },
            Action::Edit(data.storage.clone()),
        );
        rows.push(Buttons(vec![
            if data.configured {
                storage
            } else {
                storage.lead()
            },
            Button::new("Refresh status", Action::Reload),
        ]));
        if data.configured {
            rows.push(Heading("Add a source".into()));
            rows.push(Note("Use a receiver, a provider account or a playlist. Dispatcharr can supply an M3U playlist and XMLTV guide.".into()));
            rows.push(Buttons(
                Kind::SOURCES
                    .iter()
                    .map(|k| {
                        Button::new(
                            k.label(),
                            Action::Edit(Form::new(*k, None)),
                        )
                    })
                    .collect(),
            ));
        }
        for source in &data.sources {
            let form = &source.form;
            rows.push(Heading(form.get(Field::Name).to_string()));
            rows.push(Note(format!(
                "{} · {}{}",
                form.kind.label(),
                source.status,
                if source.guide_saved {
                    " · XMLTV configured"
                } else {
                    ""
                }
            )));
            let correction = Form::new(Kind::Correction, form.source.clone());
            rows.push(Buttons(vec![
                Button::new("Edit source", Action::Edit(form.clone())),
                Button::new("Correct a channel", Action::Edit(correction)),
            ]));
            for (index, fixed) in source.corrections.iter().enumerate() {
                let key = fixed.get(Field::Channel);
                let name = source
                    .stations
                    .get(key)
                    .map(|c| c.label.clone())
                    .unwrap_or_else(|| {
                        let title = format!(
                            "{}  {}",
                            fixed.get(Field::Number),
                            fixed.get(Field::Name)
                        );
                        if !title.trim().is_empty() {
                            title.trim().to_owned()
                        } else if key.starts_with('@') {
                            format!("Correction {}", index + 1)
                        } else {
                            format!("Channel {key}")
                        }
                    });
                let flag = if fixed.on(Field::Hide) {
                    " · Hidden"
                } else {
                    ""
                };
                rows.push(Buttons(vec![Button::new(
                    format!("Edit {name}{flag}"),
                    Action::Edit(fixed.clone()),
                )]));
            }
        }
        rows
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        access::Access as Session,
        desk::{Desk, Effect, Message},
        page::{Page, Tab},
    };

    #[test]
    fn form_reports_the_invalid_limit_before_saving() {
        use Field::*;
        let mut form = Form::new(Kind::Storage, None);
        form.values.insert(Directory, "/recordings".into());
        for (field, value) in [
            (Quota, "0"),
            (Buffer, "15"),
            (Trash, "8761"),
            (Minutes, "1441"),
            (Count, "0"),
            (Age, "0"),
            (Reserve, "four"),
        ] {
            form.values.insert(field, value.into());
            assert!(form.problem().is_some(), "{field:?}");
            form.values.remove(&field);
        }
        assert!(form.problem().is_none());
        let mut form = Form::new(Kind::Playlist, None);
        form.values
            .insert(Location, "https://feed.invalid/playlist".into());
        form.values.insert(Name, "City".into());
        form.access.as_mut().unwrap().everyone = true;
        form.values.insert(Streams, "257".into());
        assert!(form.problem().unwrap().contains("streams"));
        form.values.insert(Streams, "2".into());
        form.values.insert(Refresh, "0".into());
        assert!(form.problem().unwrap().contains("Refresh"));
    }

    #[test]
    fn review_distinguishes_source_defaults_and_omits_provider_addresses() {
        use Field::*;
        let setup = Setup {
            configured: false,
            restart: false,
            revision: "test".into(),
            storage: Form::new(Kind::Storage, None),
            report: String::new(),
            sources: vec![],
            people: vec![],
            libraries: vec![],
            accounts: vec![],
        };
        let mut form = Form::new(Kind::Playlist, None);
        for key in [Location, Guide, Origins] {
            form.values
                .insert(key, "https://private.invalid/guide".into());
        }
        let details = form.review_settings(&setup);
        assert!(!format!("{details:?}").contains("private.invalid"));
        assert!(
            details.contains(&("Stream limit", "1 (playlist default)".into()))
        );
        assert!(details.contains(&("Guide", "New XMLTV address".into())));
        assert!(details.contains(&("Refresh", "Every 6 hours".into())));
        assert!(details.contains(&("Additional origins", "1".into())));
        let tuner = Form::new(Kind::Tuner, None).review_settings(&setup);
        assert!(
            tuner.contains(&(
                "Stream limit",
                "Detected from the receiver".into()
            ))
        );
        let provider = Form::new(Kind::Xtream, None).review_settings(&setup);
        assert!(provider.contains(&("Guide", "Provider listings".into())));
        let mut disk = setup.storage.clone();
        disk.values.insert(Age, "30".into());
        disk.values.insert(Count, "3".into());
        let settings = disk.review_settings(&setup);
        assert!(settings.contains(&(
            "Retention",
            "Up to 30 days · Keep the latest 3 per rule".into()
        )));
        assert!(
            settings.contains(&(
                "Trash",
                "48 h to restore deleted recordings".into()
            ))
        );
    }

    #[test]
    fn restricted_accounts_do_not_see_the_receiver_editor() {
        let limited = Session::new(
            false,
            [
                "server:update_settings",
                "server:read_settings",
                "libraries:read",
            ],
        );
        assert!(!limited.tabs(Page::Libraries).any(|t| t == Tab::Broadcast));
        assert!(
            Session::all()
                .tabs(Page::Libraries)
                .any(|t| t == Tab::Broadcast)
        );
    }

    #[test]
    fn selecting_an_account_needs_no_login_and_keeps_a_custom_name() {
        let first = Uuid::from_u128(1);
        let second = Uuid::from_u128(2);
        let mut panel = Panel {
            setup: Some(Setup {
                revision: "first".into(),
                configured: true,
                restart: false,
                storage: Form::new(Kind::Storage, None),
                report: String::new(),
                sources: vec![],
                people: vec![],
                libraries: vec![],
                accounts: vec![
                    Person {
                        id: first,
                        name: "At home".into(),
                    },
                    Person {
                        id: second,
                        name: "Cable".into(),
                    },
                ],
            }),
            ..Default::default()
        };
        panel.edit(Action::Edit(Form::new(Kind::Xtream, None)));
        assert!(!panel.lines().iter().any(|row| matches!(
            row,
            Line::Input(_, Field::Account | Field::Location)
        )));
        let pick = |id: Uuid| Action::Input(Field::Account, id.to_string());
        panel.edit(pick(first));
        assert_eq!(panel.form.as_ref().unwrap().get(Field::Name), "At home");
        panel.edit(pick(second));
        assert_eq!(panel.form.as_ref().unwrap().get(Field::Name), "Cable");
        panel.edit(Action::Input(Field::Name, "Guest room TV".into()));
        panel.edit(pick(first));
        panel.edit(Action::Everyone);
        panel.edit(Action::Review(false));
        assert!(panel.lines().iter().any(|row|matches!(row,Line::Note(text) if text.contains("provider account"))));
        let request = panel.edit(Action::Apply).pop().unwrap();
        let saved: Change =
            serde_json::from_str(request.body.as_deref().unwrap()).unwrap();
        assert_eq!(saved.form.get(Field::Name), "Guest room TV");
        assert_eq!(saved.form.get(Field::Account), first.to_string());
        assert!(!saved.form.values.contains_key(&Field::Location));
    }

    #[test]
    fn lookup_keeps_the_correction_and_uses_a_stable_guide_id() {
        let source = Some("roof".to_string());
        let mut panel = Panel {
            setup: Some(Setup {
                revision: "one".into(),
                configured: true,
                restart: false,
                storage: Form::new(Kind::Storage, None),
                report: String::new(),
                sources: vec![Source {
                    form: Form::new(Kind::Tuner, source.clone()),
                    guide_saved: false,
                    status: String::new(),
                    corrections: vec![],
                    stations: BTreeMap::new(),
                }],
                people: vec![],
                accounts: vec![],
                libraries: vec![],
            }),
            ..Default::default()
        };
        panel.edit(Action::Edit(Form::new(Kind::Correction, source)));
        panel.edit(Action::Input(Field::Channel, "weather".into()));
        panel.edit(Action::Input(Field::GuideId, "coast".into()));
        let find = panel.edit(Action::Find).pop().unwrap();
        assert_eq!(find.path, LOOKUP);
        let request: Lookup =
            serde_json::from_str(&find.body.unwrap()).unwrap();
        assert_eq!(request.query, "weather");
        assert!(!request.account);
        let id = Uuid::new_v4();
        let data = vec![Choice {
            id,
            label: "Weather".into(),
            listed: false,
        }];
        let answer =
            serde_json::json!({"status":"success","data":data}).to_string();
        panel.answer(panel.operation, Ok((200, answer)));
        let result = panel.choices.as_ref().unwrap()[0].clone();
        panel.edit(Action::Choose(result));
        assert!(panel.edit(Action::Apply).is_empty());
        panel.edit(Action::Review(false));
        let save = panel.edit(Action::Apply).pop().unwrap();
        let change: Change = serde_json::from_str(&save.body.unwrap()).unwrap();
        assert_eq!(change.form.get(Field::Channel), format!("@{id}"));
        assert_eq!(change.form.get(Field::GuideId), "coast");
    }

    #[test]
    fn reloads_ignore_late_answers_and_changes_require_review() {
        let mut desk = Desk::default();
        desk.console.access = Session::all();
        desk.update(Message::Open(Page::Libraries));
        let tasks = desk.update(Message::Tab(Tab::Broadcast));
        let read = tasks
            .into_iter()
            .find_map(|t| {
                if let Effect::Ask(r) = t {
                    Some(r)
                } else {
                    None
                }
            })
            .unwrap();
        assert_eq!(read.path, SETUP);
        let data = Setup {
            revision: "first".into(),
            configured: true,
            restart: false,
            storage: Form::new(Kind::Storage, None),
            report: String::new(),
            sources: vec![],
            people: vec![],
            accounts: vec![],
            libraries: vec![],
        };
        let body =
            serde_json::json!({"status":"success","data":data}).to_string();
        desk.update(Message::Answered(read.ask, Ok((200, body))));
        let panel = &mut desk.broadcast;
        assert!(panel.edit(Action::Activate).is_empty());
        panel.setup.as_mut().unwrap().restart = true;
        assert!(panel.edit(Action::Activate).is_empty());
        assert!(panel.edit(Action::ReviewActivation).is_empty());
        assert!(
            panel.lines().iter().any(
                |l| matches!(l,Line::Note(t) if t.contains("live players"))
            )
        );
        panel.edit(Action::Back);
        assert!(panel.edit(Action::Activate).is_empty());
        panel.edit(Action::ReviewActivation);
        let action = panel.edit(Action::Activate).pop().unwrap();
        assert_eq!(action.path, ACTIVATE);
        assert_eq!(
            serde_json::from_str::<Activate>(action.body.as_ref().unwrap())
                .unwrap()
                .revision,
            "first"
        );
        panel.answer(panel.operation,Ok((409,serde_json::json!({"error":{"message":"A recording is active.","status":409}}).to_string())));
        assert_eq!(panel.issue.as_deref(), Some("A recording is active"));
        assert!(panel.setup.as_ref().unwrap().restart);
        let input = "http://example.invalid/private";
        panel.edit(Action::Edit(Form::new(Kind::Playlist, None)));
        assert!(
            !panel
                .lines()
                .iter()
                .any(|l| matches!(l, Line::Input(_, Field::Streams)))
        );
        panel.edit(Action::Options);
        panel.edit(Action::Input(Field::Streams, "0".into()));
        assert_eq!(
            panel.form.as_ref().unwrap().field_problem(Field::Streams),
            Some("Set 1 to 256 streams or leave blank for automatic limits.")
        );
        panel.edit(Action::Review(false));
        assert!(panel.review.is_none());
        panel.edit(Action::Input(Field::Streams, "3".into()));
        assert!(
            panel
                .lines()
                .iter()
                .any(|l| matches!(l, Line::Input(_, Field::Streams)))
        );
        panel.edit(Action::Options);
        assert_eq!(panel.form.as_ref().unwrap().get(Field::Streams), "3");
        panel.edit(Action::Input(Field::Location, input.into()));
        panel.edit(Action::Input(Field::Name, "TV".into()));
        assert!(panel.form.as_ref().unwrap().problem().is_some());
        panel.edit(Action::Everyone);
        assert!(panel.edit(Action::Apply).is_empty());
        panel.edit(Action::Review(false));
        let review = panel.lines();
        assert!(review.iter().any(|line|matches!(line,Line::Summary(values) if values.contains(&("Stream limit","3".into())))));
        assert!(!format!("{review:?}").contains(input));
        let req = panel.edit(Action::Apply).pop().unwrap();
        assert!(req.body.as_ref().unwrap().contains(input));
        assert!(!format!("{req:?} {panel:?}").contains(input));
        panel.close();
        panel.answer(panel.operation.wrapping_sub(1), Ok((400, String::new())));
        assert!(panel.form.is_none() && panel.issue.is_none());
    }
}
