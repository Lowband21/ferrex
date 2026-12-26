//! Keyed presentation and authoring state. No scheduling or playback authority.
use ferrex_core::api::types::collections::CollectionId;
use ferrex_model::{MediaID, SeriesID, channels::CanonicalSeriesKey};
use ferrex_player_api::channels::{PersonalChannelError, PersonalDelivery};
use std::collections::HashMap;
use uuid::Uuid;

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Authority {
    pub epoch: Uuid,
    pub account_id: Uuid,
    pub server: String,
    pub api_identity: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct DraftId(pub Uuid);

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum SourceTarget {
    Collection(CollectionId),
    Series(SeriesID),
}
impl SourceTarget {
    pub fn media_id(&self) -> Option<MediaID> {
        match self {
            Self::Series(id) => Some(MediaID::Series(*id)),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Progress {
    Ordinary,
    Independent,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StartAt {
    FromOrdinary,
    Beginning,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Processing {
    AfterEpisode,
    AfterTurn,
    AfterSeries,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SourceOrder {
    Ordered,
    ShuffledRounds,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CaughtUp {
    Wait,
    Repeat,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TurnKind {
    OneItem,
    EpisodeCount,
    ApproximateTime,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TurnSize {
    OneItem,
    EpisodeCount(u16),
    ApproximateTime(u64),
}

#[derive(Debug, Clone)]
pub struct Limits {
    pub max_sources: usize,
    pub max_turn_items: u16,
    pub max_forecast_items: u16,
    pub processing: Vec<Processing>,
    pub source_orders: Vec<SourceOrder>,
    pub turn_kinds: Vec<TurnKind>,
    pub caught_up: Vec<CaughtUp>,
    pub refresh_seconds: u64,
    pub manual_watch: bool,
    pub undo: bool,
    pub follow: bool,
}

#[derive(Debug, Clone)]
pub struct DraftSource {
    pub id: Uuid,
    pub target: SourceTarget,
    /// Authenticated display metadata only; never a scheduling key.
    pub title: String,
    pub progress: Progress,
    pub start: Option<StartAt>,
    pub processing: Processing,
    pub caught_up: CaughtUp,
}

#[derive(Debug, Clone)]
pub struct Draft {
    /// Stable for the entire editor visit, including preview and text edits.
    pub id: DraftId,
    pub generation: Uuid,
    pub editing: Option<(Uuid, u64)>,
    pub title: String,
    pub sources: Vec<DraftSource>,
    pub source_order: SourceOrder,
    pub turn_kind: TurnKind,
    pub episode_input: String,
    pub minute_input: String,
    /// Preserve an imported exact millisecond target until this input changes.
    pub imported_time: Option<(String, u64)>,
}

#[derive(Debug, Clone)]
pub struct DefinitionReview {
    pub draft_id: DraftId,
    pub channel_id: Uuid,
    pub base_revision: u64,
    /// Filled only by an authority/scene-fenced session read. Loading saved
    /// settings never replaces the user's draft or proves a write committed.
    pub latest: Option<Board>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DraftIssue {
    Name,
    NameTooLong,
    Sources,
    SourceLimit,
    Source(Uuid),
    Order,
    TurnSize,
}
impl DraftIssue {
    pub fn message(&self) -> &'static str {
        match self {
            Self::Name => "Give your channel a name.",
            Self::NameTooLong => super::super::SHORTEN_TITLE,
            Self::Sources => "Add a saved collection or a series.",
            Self::SourceLimit => "Remove a source to fit the server’s limit.",
            Self::Source(_) => "Review this source’s supported settings.",
            Self::Order => "Choose a source order supported by this server.",
            Self::TurnSize => "Enter a turn size supported by this server.",
        }
    }
}

impl Draft {
    pub fn new() -> Self {
        Self {
            id: DraftId(Uuid::new_v4()),
            generation: Uuid::new_v4(),
            editing: None,
            title: String::new(),
            sources: Vec::new(),
            source_order: SourceOrder::ShuffledRounds,
            turn_kind: TurnKind::OneItem,
            episode_input: "2".into(),
            minute_input: "45".into(),
            imported_time: None,
        }
    }
    pub fn changed(&mut self) {
        self.generation = Uuid::new_v4();
    }
    pub fn add_source(
        &mut self,
        target: SourceTarget,
        title: String,
    ) -> Option<Uuid> {
        if self.sources.iter().any(|s| s.target == target) {
            return None;
        }
        let id = Uuid::new_v4();
        self.sources.push(DraftSource {
            id,
            target,
            title,
            progress: Progress::Ordinary,
            start: None,
            processing: Processing::AfterTurn,
            caught_up: CaughtUp::Wait,
        });
        self.changed();
        Some(id)
    }
    pub fn source_mut(&mut self, id: Uuid) -> Option<&mut DraftSource> {
        self.sources.iter_mut().find(|s| s.id == id)
    }
    pub fn remove_source(&mut self, id: Uuid) -> bool {
        let before = self.sources.len();
        self.sources.retain(|s| s.id != id);
        if self.sources.len() == before {
            return false;
        }
        self.changed();
        true
    }
    pub fn move_source(&mut self, id: Uuid, later: bool) -> bool {
        let Some(index) = self.sources.iter().position(|s| s.id == id) else {
            return false;
        };
        let other = if later {
            index.checked_add(1)
        } else {
            index.checked_sub(1)
        };
        let Some(other) = other.filter(|i| *i < self.sources.len()) else {
            return false;
        };
        self.sources.swap(index, other);
        self.changed();
        true
    }
    pub fn turn_size(&self, limits: &Limits) -> Result<TurnSize, DraftIssue> {
        if !limits.turn_kinds.contains(&self.turn_kind) {
            return Err(DraftIssue::TurnSize);
        }
        match self.turn_kind {
            TurnKind::OneItem => Ok(TurnSize::OneItem),
            TurnKind::EpisodeCount => self
                .episode_input
                .trim()
                .parse::<u16>()
                .ok()
                .filter(|n| *n > 0 && *n <= limits.max_turn_items)
                .map(TurnSize::EpisodeCount)
                .ok_or(DraftIssue::TurnSize),
            TurnKind::ApproximateTime => self
                .approximate_time_ms()
                .map(TurnSize::ApproximateTime)
                .ok_or(DraftIssue::TurnSize),
        }
    }
    pub fn approximate_time_ms(&self) -> Option<u64> {
        if let Some((input, ms)) = &self.imported_time {
            if input == &self.minute_input {
                return Some(*ms).filter(|ms| *ms > 0);
            }
        }
        // Decimal minutes, rounded to milliseconds without floating point.
        let input = self.minute_input.trim();
        let (whole, fraction) = input.split_once('.').unwrap_or((input, ""));
        if whole.is_empty()
            || !whole.bytes().all(|b| b.is_ascii_digit())
            || fraction.len() > 6
            || !fraction.bytes().all(|b| b.is_ascii_digit())
        {
            return None;
        }
        let divisor = 10_u128.pow(fraction.len() as u32);
        let numerator = whole
            .parse::<u128>()
            .ok()?
            .checked_mul(divisor)?
            .checked_add(if fraction.is_empty() {
                0
            } else {
                fraction.parse().ok()?
            })?;
        let ms =
            numerator.checked_mul(60_000)?.checked_add(divisor / 2)? / divisor;
        u64::try_from(ms).ok().filter(|ms| *ms > 0)
    }
    /// Preview may discover existing shared cursors. Save separately requires
    /// its exact preview and all server-reported starting choices resolved.
    pub fn validate(&self, limits: &Limits) -> Result<TurnSize, DraftIssue> {
        if self.title.trim().is_empty() {
            return Err(DraftIssue::Name);
        }
        if self.title.trim().len() > super::super::TITLE_MAX_BYTES {
            return Err(DraftIssue::NameTooLong);
        }
        if self.sources.is_empty() && self.editing.is_none() {
            return Err(DraftIssue::Sources);
        }
        if self.sources.len() > limits.max_sources {
            return Err(DraftIssue::SourceLimit);
        }
        if !limits.source_orders.contains(&self.source_order) {
            return Err(DraftIssue::Order);
        }
        let mut ids = std::collections::HashSet::new();
        for source in &self.sources {
            if source.id.is_nil()
                || !ids.insert(source.id)
                || !limits.processing.contains(&source.processing)
                || !limits.caught_up.contains(&source.caught_up)
                || (source.progress == Progress::Ordinary
                    && source.caught_up == CaughtUp::Repeat)
                || (source.progress == Progress::Ordinary
                    && source.start.is_some())
            {
                return Err(DraftIssue::Source(source.id));
            }
        }
        self.turn_size(limits)
    }
}
impl Default for Draft {
    fn default() -> Self {
        Self::new()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PickerTab {
    Series,
    Collections,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Route {
    Directory,
    Builder,
    Board(Uuid),
    Sources(DraftId),
    Picker(DraftId),
    SourceSettings(DraftId, Uuid),
    TurnSettings(DraftId),
    WatchRecord(MediaID),
}
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum FocusKey {
    NewChannel,
    Builder,
    Channel(Uuid),
    Name(DraftId),
    AddSource(DraftId),
    Source(Uuid),
    BoardSource(Uuid, Uuid),
    SourceSettings(Uuid),
    SourceProgress(Uuid, Progress),
    Sources(Uuid),
    Order(SourceOrder),
    TurnSettings,
    PickerTab(PickerTab),
    PickerTarget(SourceTarget),
    Play(Uuid),
    NextTurn(Uuid),
    Watch(MediaID),
    StartingPoint(Uuid),
    Save,
    Back,
}
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum FocusScene {
    Directory,
    Builder,
    Board(Uuid),
    Draft(DraftId),
    Picker(DraftId, PickerTab),
    Source(DraftId, Uuid),
    Turn(DraftId),
    Watch(MediaID),
}
impl Route {
    pub fn focus_scene(&self, tab: PickerTab) -> FocusScene {
        match *self {
            Self::Directory => FocusScene::Directory,
            Self::Builder => FocusScene::Builder,
            Self::Board(id) => FocusScene::Board(id),
            Self::Sources(id) => FocusScene::Draft(id),
            Self::Picker(id) => FocusScene::Picker(id, tab),
            Self::SourceSettings(draft, source) => {
                FocusScene::Source(draft, source)
            }
            Self::TurnSettings(id) => FocusScene::Turn(id),
            Self::WatchRecord(id) => FocusScene::Watch(id),
        }
    }
}

#[derive(Debug, Clone)]
pub struct Presentation {
    pub route: Route,
    pub focus: Option<FocusKey>,
    pub selected_source: Option<Uuid>,
    pub selected_item: Option<MediaID>,
    pub board_scroll: f32,
    pub sources_scroll: f32,
    pub picker_tab: PickerTab,
    pub series_query: String,
    pub collections_query: String,
    pub series_scroll: f32,
    pub collections_scroll: f32,
}
impl Default for Presentation {
    fn default() -> Self {
        Self {
            route: Route::Directory,
            focus: Some(FocusKey::NewChannel),
            selected_source: None,
            selected_item: None,
            board_scroll: 0.0,
            sources_scroll: 0.0,
            picker_tab: PickerTab::Series,
            series_query: String::new(),
            collections_query: String::new(),
            series_scroll: 0.0,
            collections_scroll: 0.0,
        }
    }
}
/// This token intentionally has no runtime, ticket, receipt or pending write.
#[derive(Debug, Clone)]
pub struct ReturnToken {
    pub presentation: Presentation,
}
/// Guards are alongside presentation, never used as old playback authority.
#[derive(Debug, Clone)]
pub struct GuardedReturn {
    pub authority: Authority,
    pub scene: Uuid,
    pub token: ReturnToken,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum ReadTarget {
    Directory,
    Build,
    FindSource,
    Forecast(Uuid),
    Session(Uuid),
    Preview(DraftId),
    Picker(DraftId, PickerTab),
    Watch(MediaID),
    Following,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReadKey {
    pub authority: Authority,
    pub scene: Uuid,
    pub target: ReadTarget,
    pub request: Uuid,
    pub generation: Uuid,
}
#[derive(Debug, Clone)]
struct Flight {
    key: ReadKey,
    dirty: bool,
}
#[derive(Debug, Default)]
pub struct ReadGate {
    flights: HashMap<ReadTarget, Flight>,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReadCompletion {
    Obsolete,
    Finished { apply: bool, follow_up: bool },
}
impl ReadGate {
    /// One read per target; repeated invalidations coalesce to one follow-up.
    pub fn request(
        &mut self,
        authority: &Authority,
        scene: Uuid,
        target: ReadTarget,
        generation: Uuid,
    ) -> Option<ReadKey> {
        if let Some(flight) = self.flights.get_mut(&target) {
            flight.dirty = true;
            return None;
        }
        let key = ReadKey {
            authority: authority.clone(),
            scene,
            target: target.clone(),
            request: Uuid::new_v4(),
            generation,
        };
        self.flights.insert(
            target,
            Flight {
                key: key.clone(),
                dirty: false,
            },
        );
        Some(key)
    }
    pub fn complete(
        &mut self,
        key: &ReadKey,
        authority: &Authority,
        scene: Uuid,
        generation: Uuid,
    ) -> ReadCompletion {
        if &key.authority != authority
            || key.scene != scene
            || !self.flights.get(&key.target).is_some_and(|f| f.key == *key)
        {
            return ReadCompletion::Obsolete;
        }
        let flight = self.flights.remove(&key.target).expect("matched flight");
        ReadCompletion::Finished {
            apply: key.generation == generation,
            follow_up: flight.dirty || key.generation != generation,
        }
    }
    /// Navigation/hide/auth change revokes reads, not unresolved write records.
    pub fn leave_scene(&mut self) {
        self.flights.clear();
    }
    pub fn leave_target(&mut self, target: &ReadTarget) {
        self.flights.remove(target);
    }
    pub fn in_flight(&self, target: &ReadTarget) -> bool {
        self.flights.contains_key(target)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WritePhase {
    Pending,
    Uncertain,
    Rejected,
    Committed,
}
#[derive(Debug, Clone)]
pub struct WriteAttempt<P> {
    pub command_id: Uuid,
    pub authority: Authority,
    pub payload: P,
    pub phase: WritePhase,
    pub was_uncertain: bool,
    pub failure: Option<PersonalChannelError>,
}
impl<P> WriteAttempt<P> {
    pub fn new(authority: Authority, command_id: Uuid, payload: P) -> Self {
        Self {
            authority,
            command_id,
            payload,
            phase: WritePhase::Pending,
            was_uncertain: false,
            failure: None,
        }
    }
    pub fn failed(&mut self, failure: PersonalChannelError) {
        self.was_uncertain |= failure.delivery == PersonalDelivery::Uncertain;
        self.phase = if self.was_uncertain {
            WritePhase::Uncertain
        } else {
            WritePhase::Rejected
        };
        self.failure = Some(failure);
    }
    pub fn retry(&mut self) {
        self.phase = WritePhase::Pending;
        self.failure = None;
    }
    /// Caller first validates the receipt's operation identity and payload.
    pub fn acknowledge(
        &mut self,
        authority: &Authority,
        command_id: Uuid,
    ) -> bool {
        if &self.authority != authority || self.command_id != command_id {
            return false;
        }
        self.phase = WritePhase::Committed;
        self.failure = None;
        true
    }
    pub fn unresolved(&self) -> bool {
        matches!(self.phase, WritePhase::Pending | WritePhase::Uncertain)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ferrex_player_api::channels::PersonalChannelCode;
    fn authority() -> Authority {
        Authority {
            epoch: Uuid::new_v4(),
            account_id: Uuid::new_v4(),
            server: "http://127.0.0.1:9".into(),
            api_identity: 1,
        }
    }
    #[test]
    fn preview_edits_coalesce_and_old_scene_cannot_clear_new_flight() {
        let mut gate = ReadGate::default();
        let auth = authority();
        let scene = Uuid::new_v4();
        let target = ReadTarget::Preview(DraftId(Uuid::new_v4()));
        let before = Uuid::new_v4();
        let after = Uuid::new_v4();
        let first = gate.request(&auth, scene, target.clone(), before).unwrap();
        assert!(gate.request(&auth, scene, target.clone(), after).is_none());
        assert_eq!(
            gate.complete(&first, &auth, scene, after),
            ReadCompletion::Finished {
                apply: false,
                follow_up: true
            }
        );
        let second = gate.request(&auth, scene, target.clone(), after).unwrap();
        assert_eq!(
            gate.complete(&first, &auth, scene, after),
            ReadCompletion::Obsolete
        );
        assert!(gate.in_flight(&target));
        gate.leave_scene();
        let other_scene = Uuid::new_v4();
        let third = gate
            .request(&auth, other_scene, target.clone(), after)
            .unwrap();
        assert_eq!(
            gate.complete(&second, &auth, other_scene, after),
            ReadCompletion::Obsolete
        );
        assert_eq!(
            gate.complete(&third, &auth, other_scene, after),
            ReadCompletion::Finished {
                apply: true,
                follow_up: false
            }
        );
    }
    #[test]
    fn uncertain_write_survives_rejection_of_same_retry_and_wrong_account_receipt()
     {
        let auth = authority();
        let id = Uuid::new_v4();
        let mut write =
            WriteAttempt::new(auth.clone(), id, "immutable payload".to_owned());
        write.failed(PersonalChannelError::protocol(
            PersonalDelivery::Uncertain,
        ));
        write.retry();
        write.failed(PersonalChannelError {
            code: PersonalChannelCode::PreviewStale,
            delivery: PersonalDelivery::Rejected,
            status: Some(409),

            message: None,
        });
        assert_eq!(write.phase, WritePhase::Uncertain);
        assert_eq!(write.payload, "immutable payload");
        assert!(!write.acknowledge(&authority(), id));
        assert!(write.acknowledge(&auth, id));
    }
    #[test]
    fn draft_focus_and_source_identity_survive_edits_and_reorder() {
        let mut draft = Draft::new();
        let route = Route::Sources(draft.id);
        let a = draft
            .add_source(
                SourceTarget::Series(SeriesID(Uuid::new_v4())),
                "One".into(),
            )
            .unwrap();
        let b = draft
            .add_source(
                SourceTarget::Collection(CollectionId(Uuid::new_v4())),
                "Two".into(),
            )
            .unwrap();
        let generation = draft.generation;
        draft.title = "My channel".into();
        draft.changed();
        assert_ne!(draft.generation, generation);
        assert_eq!(
            route.focus_scene(PickerTab::Series),
            FocusScene::Draft(draft.id)
        );
        assert!(draft.move_source(b, false));
        assert_eq!(
            draft.sources.iter().map(|s| s.id).collect::<Vec<_>>(),
            vec![b, a]
        );
    }
    #[test]
    fn source_only_edits_preserve_imported_millisecond_turn_target() {
        let mut draft = Draft::new();
        draft.minute_input = "1.000017".into();
        draft.imported_time = Some((draft.minute_input.clone(), 60_001));
        draft.title = "New title".into();
        draft.changed();
        assert_eq!(draft.approximate_time_ms(), Some(60_001));
        draft.minute_input = "1.25".into();
        assert_eq!(draft.approximate_time_ms(), Some(75_000));
        draft.minute_input = "18446744073709551615".into();
        assert_eq!(draft.approximate_time_ms(), None);
    }
    #[test]
    fn personal_follow_membership_and_removal_apply_across_canonical_aliases() {
        let first = SeriesID(Uuid::new_v4());
        let other = SeriesID(Uuid::new_v4());
        let canonical_series_key = CanonicalSeriesKey {
            provider: ferrex_model::channels::CanonicalProvider::Tmdb,
            series_id: 42,
        };
        let member = FollowMembership {
            canonical_series_key,
            channel_id: Uuid::new_v4(),
            source_id: Uuid::new_v4(),
        };
        let mut cache = FollowingCache::default();
        cache.bind_alias(first, canonical_series_key);
        cache.bind_alias(other, canonical_series_key);
        let second = FollowMembership {
            source_id: Uuid::new_v4(),
            ..member.clone()
        };
        assert!(!cache.replace(vec![member.clone(), member.clone()]));
        assert!(!cache.replace(vec![
            member.clone(),
            FollowMembership {
                channel_id: Uuid::new_v4(),
                ..second.clone()
            }
        ]));
        assert!(cache.replace(vec![member.clone(), second]));
        assert_eq!(cache.get(first), Some(&member));
        assert_eq!(cache.get(other), Some(&member));
        assert!(cache.replace(Vec::new()));
        assert!(cache.get(first).is_none());
        assert!(cache.get(other).is_none());
    }
}

/// Authenticated server data projected for presentation. None of these types
/// serialize or schedule, and no forecast item is a playback directive.
#[derive(Debug, Clone)]
pub struct ChannelRow {
    pub id: Uuid,
    pub title: String,
    pub personal: bool,
    pub archived: bool,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlaybackStatus {
    Ready,
    Paused,
    Playing,
    Waiting,
    NeedsAttention,
}
#[derive(Debug, Clone)]
pub struct ItemView {
    pub media_id: MediaID,
    pub title: String,
    pub subtitle: Option<String>,
    pub duration_ms: Option<u64>,
    pub position_ms: u64,
    pub occurrence_id: Option<Uuid>,
}
#[derive(Debug, Clone)]
pub struct TurnView {
    pub key: String,
    pub source_id: Uuid,
    pub source_title: String,
    pub progress: Progress,
    pub items: Vec<ItemView>,
    pub partial: bool,
}
#[derive(Debug, Clone, Default)]
pub struct ForecastView {
    pub revision: String,
    pub definition_revision: u64,
    pub scheduler_revision: u64,
    pub watch_revision: u64,
    pub policy_revision: i64,
    pub corpus_revision: i64,
    pub evaluated_at: i64,
    pub valid_until: Option<std::time::Instant>,
    pub stale: bool,
    pub turns: Vec<TurnView>,
    pub notices: Vec<SourceNoticeView>,
    pub has_more: bool,
}
impl ForecastView {
    /// A partial turn either ran short of eligible episodes or reached
    /// the end of the requested forecast window.
    pub fn turn_note(&self, turn: &TurnView) -> Option<&'static str> {
        turn.partial.then(|| {
            if self.has_more
                && self.turns.last().is_some_and(|last| last.key == turn.key)
            {
                "This turn may continue beyond the preview."
            } else {
                "Fewer episodes are available for this turn."
            }
        })
    }

    pub fn is_stale(&self) -> bool {
        self.stale
            || self
                .valid_until
                .is_some_and(|until| std::time::Instant::now() >= until)
    }

    /// Forecast hashes are opaque. Retain every comparable server revision;
    /// equal session revisions do not order ordinary-watch/catalog changes.
    pub fn can_replace(&self, old: &Self) -> bool {
        self.definition_revision >= old.definition_revision
            && self.scheduler_revision >= old.scheduler_revision
            && self.watch_revision >= old.watch_revision
            && self.policy_revision >= old.policy_revision
            && self.corpus_revision >= old.corpus_revision
            && (self.definition_revision > old.definition_revision
                || self.scheduler_revision > old.scheduler_revision
                || self.watch_revision > old.watch_revision
                || self.policy_revision > old.policy_revision
                || self.corpus_revision > old.corpus_revision
                || self.evaluated_at >= old.evaluated_at)
    }
}
#[derive(Debug, Clone)]
pub struct SourceNoticeView {
    pub source_id: Uuid,
    pub state: SourceAvailability,
    pub message: String,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SourceAvailability {
    Ready,
    Waiting,
    Unavailable,
    NeedsStartingPoint,
}
#[derive(Debug, Clone)]
pub struct Board {
    pub channel_id: Uuid,
    pub definition_revision: u64,
    pub session_revision: u64,
    pub title: String,
    pub sources: Vec<DraftSource>,
    pub source_order: SourceOrder,
    pub turn_size: TurnSize,
    pub status: PlaybackStatus,
    pub has_started: bool,
    /// History precedes forecast, with a new occurrence for each replay.
    pub replaying: bool,
    pub current: Option<TurnView>,
    pub item_index: usize,
    pub future: ForecastView,
}
impl Board {
    pub fn edit(&self) -> Draft {
        let mut draft = Draft::new();
        draft.editing = Some((self.channel_id, self.definition_revision));
        draft.title = self.title.clone();
        draft.sources = self.sources.clone();
        draft.source_order = self.source_order;
        draft.set_turn_size(self.turn_size);
        draft
    }
}
impl Draft {
    pub(super) fn set_turn_size(&mut self, size: TurnSize) {
        match size {
            TurnSize::OneItem => self.turn_kind = TurnKind::OneItem,
            TurnSize::EpisodeCount(n) => {
                self.turn_kind = TurnKind::EpisodeCount;
                self.episode_input = n.to_string();
            }
            TurnSize::ApproximateTime(ms) => {
                self.turn_kind = TurnKind::ApproximateTime;
                let whole = ms / 60_000;
                let fraction =
                    (u128::from(ms % 60_000) * 1_000_000 + 30_000) / 60_000;
                self.minute_input = if fraction == 0 {
                    whole.to_string()
                } else {
                    format!("{whole}.{fraction:06}")
                        .trim_end_matches('0')
                        .to_owned()
                };
                self.imported_time = Some((self.minute_input.clone(), ms));
            }
        }
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InitializationHint {
    RequiresChoice,
    RetainExisting,
    Initialize,
    Mixed,
}
#[derive(Debug, Clone)]
pub struct Preview {
    pub id: Uuid,
    pub expires_at: i64,
    pub content_hash: String,
    pub draft_id: DraftId,
    pub generation: Uuid,
    pub initialization: HashMap<Uuid, InitializationHint>,
    pub forecast: ForecastView,
}
impl Preview {
    pub fn can_save(&self, draft: &Draft, now_ms: i64) -> bool {
        self.draft_id == draft.id
            && self.generation == draft.generation
            && !self.id.is_nil()
            && self.expires_at > now_ms
            && !self.content_hash.is_empty()
            && !self
                .initialization
                .values()
                .any(|v| *v == InitializationHint::RequiresChoice)
    }
}
#[derive(Debug, Clone)]
pub struct PickerItem {
    pub target: SourceTarget,
    pub series_key: Option<CanonicalSeriesKey>,
    pub title: String,
    pub subtitle: Option<String>,
}
#[derive(Debug, Clone)]
pub struct PickerPage {
    pub generation: Uuid,
    pub items: Vec<PickerItem>,
    pub cursor: Option<String>,
    pub loaded: bool,
    pub error: Option<String>,
}
impl Default for PickerPage {
    fn default() -> Self {
        Self {
            generation: Uuid::new_v4(),
            items: Vec::new(),
            cursor: None,
            loaded: false,
            error: None,
        }
    }
}
#[derive(Debug, Clone)]
pub struct GlobalItem {
    pub media_id: MediaID,
    pub canonical_key: String,
    pub watched: bool,
    pub completion_count: u64,
    pub revision: u64,
}
#[derive(Debug, Default)]
pub struct GlobalCache {
    items: HashMap<String, GlobalItem>,
    aliases: HashMap<MediaID, String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FollowMembership {
    pub canonical_series_key: CanonicalSeriesKey,
    pub channel_id: Uuid,
    pub source_id: Uuid,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FollowContext {
    pub series_id: SeriesID,
    /// Authenticated metadata hint for lookup; the server resolves enrollment.
    pub canonical_series_key: Option<CanonicalSeriesKey>,
}
/// Only a lookup hint from an authorized series reference. The server resolves
/// the selected series again when it accepts a Follow command.
pub(crate) fn series_key(tmdb_id: u64) -> Option<CanonicalSeriesKey> {
    let key = CanonicalSeriesKey {
        provider: ferrex_model::channels::CanonicalProvider::Tmdb,
        series_id: tmdb_id,
    };
    key.is_valid().then_some(key)
}

#[derive(Debug)]
pub struct FollowingCache {
    pub generation: Uuid,
    pub loaded: bool,
    pub error: Option<String>,
    aliases: HashMap<SeriesID, CanonicalSeriesKey>,
    members: HashMap<CanonicalSeriesKey, FollowMembership>,
}
impl Default for FollowingCache {
    fn default() -> Self {
        Self {
            generation: Uuid::new_v4(),
            loaded: false,
            error: None,
            aliases: HashMap::new(),
            members: HashMap::new(),
        }
    }
}
impl FollowingCache {
    pub fn bind_alias(&mut self, series: SeriesID, key: CanonicalSeriesKey) {
        if !key.is_valid() {
            return;
        }
        if self.aliases.len() >= 1024 && !self.aliases.contains_key(&series) {
            self.aliases.clear();
        }
        self.aliases.insert(series, key);
    }
    pub fn get(&self, series: SeriesID) -> Option<&FollowMembership> {
        self.aliases
            .get(&series)
            .and_then(|key| self.members.get(key))
    }
    pub fn canonical_for(
        &self,
        series: SeriesID,
    ) -> Option<CanonicalSeriesKey> {
        self.aliases.get(&series).copied()
    }
    pub fn replace(&mut self, members: Vec<FollowMembership>) -> bool {
        if members.len() > 50 {
            return false;
        }
        let mut next = HashMap::new();
        let mut sources = std::collections::HashSet::new();
        let channel = members.first().map(|member| member.channel_id);
        for member in members {
            if !member.canonical_series_key.is_valid()
                || member.channel_id.is_nil()
                || Some(member.channel_id) != channel
                || member.source_id.is_nil()
                || !sources.insert(member.source_id)
            {
                return false;
            }
            // Each ordinary source gets its own turn. Membership is per series.
            next.entry(member.canonical_series_key).or_insert(member);
        }
        self.members = next;
        self.generation = Uuid::new_v4();
        self.loaded = true;
        self.error = None;
        true
    }
    pub fn confirmed(&mut self, series: SeriesID, member: FollowMembership) {
        self.bind_alias(series, member.canonical_series_key);
        self.members.insert(member.canonical_series_key, member);
        self.generation = Uuid::new_v4();
        self.error = None;
    }
    pub fn invalidate(&mut self) {
        self.members.clear();
        self.loaded = false;
        self.generation = Uuid::new_v4();
    }
}
impl GlobalCache {
    pub fn get(&self, media: &MediaID) -> Option<&GlobalItem> {
        self.aliases.get(media).and_then(|key| self.items.get(key))
    }
    pub fn observe(&mut self, item: GlobalItem) {
        if item.canonical_key.is_empty() {
            return;
        }
        let key = item.canonical_key.clone();
        self.aliases.insert(item.media_id, key.clone());
        if self
            .items
            .get(&key)
            .is_none_or(|old| old.revision <= item.revision)
        {
            self.items.insert(key, item);
        }
    }
}
