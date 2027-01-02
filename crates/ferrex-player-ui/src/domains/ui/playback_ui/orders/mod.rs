//! A private order belongs to the signed-in output. The decoder and the
//! existing source-specific permission checks remain the playback owners.
use ferrex_remote_core::wire::SessionId;
mod cards;
mod catalog_adapter;
mod collections;
mod cuts;
mod shuffle;
pub(crate) use collections::{
    add_to_playlist, direct_member, open_created, play as play_collection,
    play_member, play_together, playlists, save_catalog,
};
mod episodes;
mod library;
mod persistence;
mod saved_switch;
mod switch;
pub(crate) use saved_switch::can_switch_copy;
mod programme;
mod recent;
pub(crate) use programme::{
    ProgrammeGuide, guide_card, guide_playing, guide_rows, load_channels,
    view_channel,
};
pub(crate) fn collection_channels() -> UiMessage {
    programme::directory()
}
pub(crate) fn program_collection(
    id: ferrex_core::api::types::collections::CollectionId,
    revision: u64,
    title: &str,
) -> UiMessage {
    programme::preview(id, revision, title)
}
/// A channel clock admits changes through its own transport and receipts.
pub(crate) fn on_programme(state: &State) -> bool {
    state.orders.station.active()
}

pub(crate) use recent::{check_source, resume_source};
mod group;
pub(crate) use group::admit_here;
pub(crate) use group::{devices, offer_item};
mod session;
pub(crate) use session::{admit_channel, together};
mod gapless;
mod preview;
pub(crate) use gapless::Transition;
mod moving;
mod player;
mod update;
pub(crate) use update::apply;
#[cfg(all(feature = "desktop-integration", target_os = "linux"))]
pub(crate) use update::steps;
#[cfg(test)]
mod tests;
mod view;

use super::{PlaybackMessage, Point, ordinary::outage::PATIENCE};
use crate::{
    common::messages::{
        ContentTaskAuthority, DomainMessage, DomainUpdateResult,
    },
    domains::{
        player::messages::PlayerMessage,
        ui::{catalog, messages::UiMessage},
    },
    state::State,
};
use ferrex_client_core::play_order::{self, Placement, PlayOrder, Start};
use ferrex_core::{
    api::types::catalog::{
        EntryStart, ItemRef, OrderAction, OrderReply, OrderSource, PlayBlock,
        PlayBlockKind, PlayCursor, PlayEntry, PlayTarget, QueueMedia,
        QueueRepeat, RecentOrder,
    },
    player_prelude::{LibraryId, MediaID},
};
use ferrex_player_api::catalog::{
    CatalogConnection, FeatureGrant, RecoveredOrder,
};
use iced::Task;
use persistence::Failure;
use std::{
    collections::{HashMap, HashSet},
    sync::Arc,
    time::Instant,
};
use uuid::Uuid;

use catalog::order_bridge as bridge;
pub(crate) use catalog_adapter::{
    CatalogOrder, catalog_transport, prepared, project, selected,
};
pub(crate) use group::code_action;
pub(crate) use library::video;
pub(crate) use player::{
    admit_catalog, admit_video, can_offer_switch, observe, owns, owns_attempt,
    synchronize, transport,
};
pub(crate) use player::{failed_video, offered, refused_video};
pub(crate) use view::{
    bar_button, detail_actions, from_devices, overlay, up_next, up_next_actions,
};

fn connection(state: &State) -> Option<(CatalogConnection, FeatureGrant)> {
    let binding = ContentTaskAuthority::capture(state)?;
    if !state.is_authenticated
        || binding.snapshot.is_none()
        || !state.connection.network_actions()
    {
        return None;
    }
    let connection = state
        .companion_api
        .catalog_connection(binding.account_id)
        .ok()?;
    let grant = connection.grant().ok()?;
    Some((connection, grant))
}

fn msg(action: Action) -> DomainMessage {
    DomainMessage::Ui(ui(action))
}

pub(crate) fn recent_action(state: &State) -> Option<UiMessage> {
    offered(state).then(|| ui(Action::Recent))
}

fn ui(action: Action) -> UiMessage {
    PlaybackMessage::Order(Box::new(action)).into()
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Place {
    Entire,
    Append,
    Next,
}

#[derive(Clone)]
pub struct Selection {
    pub(crate) entries: Vec<PlayEntry>,
    pub(crate) titles: Vec<String>,
    pub(crate) blocks: Vec<PlayBlock>,
    pub(crate) source: Option<OrderSource>,
}

impl Selection {
    pub(crate) fn single(target: PlayTarget, name: String) -> Self {
        Self {
            entries: vec![play_order::entry(target, EntryStart::Beginning)],
            titles: vec![name],
            blocks: vec![],
            source: None,
        }
    }
}

#[derive(Clone)]
pub enum Action {
    Station(Box<programme::Event>),
    ChannelChoice(Uuid, bool),
    Share(group::Destination),
    GroupItem(PlayTarget, (Uuid, u64)),
    Open,
    Close,
    Recent,
    FromDevices,
    FoundQueue(Uuid, Box<Option<RecentOrder>>),
    ResumeSource(Uuid, Uuid, i64),
    Received(Uuid, Result<Vec<RecentOrder>, Failure>),
    Restore(Uuid, i64, bool),
    Discard(Uuid, i64),
    Discarded(Uuid, Result<Uuid, Failure>),
    Restored(Uuid, Result<Arc<RecoveredOrder>, Failure>),
    Saved(Uuid, Result<i64, Failure>),
    Released(Box<ContentTaskAuthority>, Result<(), Failure>),
    JoinCode,
    Cards(Uuid, Result<Arc<cards::Page>, Failure>),
    Verified(Start, Result<OrderSource, Failure>),
    Preflight(Uuid, Result<(), Failure>),
    Prepared(Start, Option<Arc<bridge::Active>>),
    Retry,
    CancelSwitch,
    RetryViewing(Uuid),
    CancelViewing(Uuid),
    RetryItem(Uuid),
    SkipItem(Uuid),
    SaveCopy,
    Choose(Uuid, bool),
    Confirm(Uuid),
    Cancel(Uuid),
    Expand(Uuid),
    Play(Uuid),
    Resume,
    Step(bool),
    PlayNext(Uuid),
    EditRun(Arc<[Uuid]>, Option<Placement>),
    Arrange {
        queue: Uuid,
        shape: u64,
        at: usize,
        first: Uuid,
        last: Uuid,
    },
    MoveBefore(Uuid, Option<Uuid>),
    CancelMove(Uuid),
    RowNumber(Uuid, String),
    ShowRow(Uuid),
    Move(Uuid, Option<Uuid>),
    Remove(Uuid),
    Clear,
    Undo,
    Repeat,
    Shuffle,
    SongSlots(Uuid, Result<Arc<Vec<u16>>, Failure>),
    Page(usize),
    AddVideo(MediaID, Place),
    AddCatalog(ItemRef, Place),
    Resolved(Uuid, Place, Option<Box<Selection>>),
    NextSeason(ItemRef),
    AddToPlaylist(MediaID),
    ExpandedGroup(Uuid, catalog::Visit, ItemRef, bool, Option<Box<Selection>>),
    SelectCollection(
        ferrex_core::api::types::collections::CollectionId,
        u64,
        Uuid,
        Place,
    ),
    LoadedCollection(Uuid, Option<Arc<collections::Loaded>>),
    SeasonChoice(Uuid, LibraryId, MediaID, Option<Box<Selection>>),
    CollectionReady(Uuid, Uuid, Option<Box<Selection>>),
    GroupReady(Uuid, group::Destination, Option<Box<Selection>>),
    SkipUnavailable(Uuid),
    SaveCollection,
    Preview(Uuid, bool, usize),
    ExitPreview(Uuid),
    SavePreview(Uuid),
    SourceChecked(Uuid, Option<Arc<preview::review::Source>>),
    ReviewOrder(Uuid),
    ComparisonPage(Uuid, Option<usize>),
    ReplaceSource(Uuid),
}

#[derive(Clone, Copy)]
struct Running {
    attempt: u64,
    play: Uuid,
}

#[derive(Default)]
struct Queue {
    // Local, single-use intention. Never save it to recent queues.
    after_open: Option<group::Destination>,
    order: PlayOrder,
    titles: HashMap<Uuid, String>,
    writer: persistence::Writer,
    shape: u64,
    // Only a decoder transition may advance the saved page without
    // transmitting a new order. Every intervening edit clears this.
    advance_from: Option<u64>,
    running: Option<Running>,
    // A pure catalog sequence can retain its gapless preload until the
    // first mixed edit. Once managed here, there is just one EOF owner.
    managed: bool,
    numbers: HashMap<u64, Uuid>,
    source_key: Option<Uuid>,
}

impl Queue {
    fn label(&self, id: Uuid) -> &str {
        self.titles
            .get(&id)
            .map(String::as_str)
            .unwrap_or("Unavailable")
    }

    fn append(&mut self, selection: Selection, place: Place) -> bool {
        let Selection {
            mut entries,
            titles,
            blocks,
            source,
        } = selection;
        if entries.is_empty() || titles.len() != entries.len() {
            return false;
        }
        let index = entries
            .iter()
            .map(|entry| entry.occurrence)
            .collect::<Vec<_>>();
        if let Some(source) = source {
            if self.order.state().entries.is_empty() {
                self.order = PlayOrder::from_source(source);
            } else if self.order.state().source != Some(source) {
                if !source.record_history
                    && self
                        .order
                        .state()
                        .source
                        .is_none_or(|current| current.record_history)
                {
                    return false;
                }
                // An inserted member from a different list is an ordinary
                // personal addition. Never attach the current station ticket.
                for entry in &mut entries {
                    entry.source_entry = None;
                }
            }
        }
        let position = if place == Place::Next {
            Placement::Next
        } else {
            Placement::Append
        };
        if !self.order.insert(entries, blocks, position) {
            return false;
        }
        self.titles.extend(index.into_iter().zip(titles));
        self.edited();
        true
    }

    fn advanced(&mut self) {
        self.advance_from = Some(self.shape);
        self.shape = self.shape.wrapping_add(1);
    }

    fn edited(&mut self) {
        self.advance_from = None;
        self.managed = true;
        self.shape = self.shape.wrapping_add(1);
        // Include Undo, even during a long run of remove and append.
        if self.titles.len() > self.order.state().entries.len() + 256 {
            let keys: HashSet<_> = self.order.retained_occurrences().collect();
            self.titles.retain(|id, _| keys.contains(id));
        }
    }

    fn copy(&mut self) {
        self.order = self.order.independent_copy();
        self.writer = Default::default();
        if let Some(active) = self.running.as_mut()
            && let Some(cursor) = self.order.state().cursor
        {
            active.play = cursor.play;
        }
    }
}

enum Launch {
    Channel(Box<programme::Admission>),
    Station {
        station: Uuid,
        visit: catalog::Visit,
    },
    Tune(Box<session::Tune>),
    Receive(Box<crate::remote::controller::Arrival>),
    Catalog(Box<catalog::Message>),
    Video(Box<PlaybackMessage>, Point),
    Start(Start),
    From(Box<Queue>, Uuid),
    Replace(Box<Queue>, bool),
    Discard(Uuid, i64),
}

enum Confirmation {
    ChannelNext(
        Box<Selection>,
        std::result::Result<(Uuid, PlayTarget), &'static str>,
    ),
    Switch(Launch),
    Checking(Launch, Instant),
    Insertion(Selection, u64, Place),
    Unavailable(Arc<collections::Loaded>, usize),
}

struct Prompt {
    id: Uuid,
    attempt: u64,
    request: Confirmation,
    title: String,
}

struct Opening {
    start: Start,
    // An old playback error must not reject a new async permission check.
    previous_attempt: u64,
    waiting_for_policy: bool,
    // The ordinary viewer retains its immutable Begin across retries.
    waiting_viewing: Option<Uuid>,
    dispatched: Option<u64>,
    requested: Instant,
    background: bool,
    /// Since when this item waits for a server that is away.
    away: Option<Instant>,
    /// When it is tried again.
    again: Option<Instant>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Panel {
    #[default]
    Closed,
    Current,
    Recent,
}

pub(crate) struct Controller {
    station: programme::Controller,
    authority: Option<ContentTaskAuthority>,
    output: Uuid,
    current: Option<Queue>,
    control_session: Option<SessionId>,
    cards: cards::Cards,
    shuffle: Option<shuffle::Request>,
    cut: Option<cuts::Cut>,
    panel: Panel,
    invitation: Option<group::Invitation>,
    admission: Option<group::Invitation>,
    prompt: Option<Prompt>,
    preview: Option<preview::Preview>,
    pending: Option<Launch>,
    replacing_attempt: Option<u64>,
    opening: Option<Opening>,
    failed: Option<Start>,
    query: Option<Uuid>,
    load: Option<Uuid>,
    recents: Vec<RecentOrder>,
    lookup: Option<(Uuid, Uuid)>,
    shortcut: Option<RecentOrder>,
    moving: Option<moving::Moving>,
    expanded: HashSet<Uuid>,
    page: usize,
    season: Option<ItemRef>,
    notice: Option<&'static str>,
    browsing: bool,
    timer: Option<catalog_adapter::Timer>,
    stopping: bool,
    retired: Option<u64>,
    changed: bool,
    bypass: bool,
    /// An update comes at that time even if nothing else happens.
    alarm: Option<Instant>,
}

impl std::fmt::Debug for Controller {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Controller")
            .field("panel", &self.panel)
            .field("active", &self.current.is_some())
            .field(
                "opening",
                &self
                    .opening
                    .as_ref()
                    .map(|o| (o.waiting_for_policy, o.dispatched)),
            )
            .field("pending", &self.pending.is_some())
            .field("stopping", &self.stopping)
            .field("failed", &self.failed.is_some())
            .field("notice", &self.notice)
            .finish_non_exhaustive()
    }
}

impl Default for Controller {
    fn default() -> Self {
        Self {
            station: programme::Controller::default(),
            authority: None,
            output: Uuid::new_v4(),
            current: None,
            control_session: None,
            cards: Default::default(),
            cut: None,
            shuffle: None,
            panel: Panel::Closed,
            invitation: None,
            admission: None,
            prompt: None,
            preview: None,
            pending: None,
            opening: None,
            replacing_attempt: None,
            query: None,
            load: None,
            failed: None,
            recents: Vec::new(),
            lookup: None,
            shortcut: None,
            moving: None,
            expanded: HashSet::new(),
            page: 0,
            season: None,
            notice: None,
            browsing: false,
            timer: None,
            stopping: false,
            retired: None,
            changed: false,
            bypass: false,
            alarm: None,
        }
    }
}

impl Opening {
    fn current(&self, attempt: u64) -> bool {
        self.dispatched.unwrap_or(self.previous_attempt) == attempt
    }
    /// The server is away, which says nothing about this item. Whether it may
    /// still wait for the server to come back.
    fn waits(&mut self, now: Instant) -> bool {
        let since = *self.away.get_or_insert(now);
        now.saturating_duration_since(since) < PATIENCE
    }
    fn installed(
        &mut self,
        previous: u64,
        id: MediaID,
        file: Uuid,
        attempt: u64,
    ) {
        let target = self.start.entry.target;
        if self.dispatched == Some(previous)
            && target.video_id() == Some(id)
            && target.version.is_none_or(|requested| requested == file)
        {
            self.dispatched = Some(attempt);
        }
    }
}

impl Controller {
    // Derive no wire identifiers from saved queues or their entries.
    // Consecutive renders of the same working order are one controller
    // target even when the next item needs a different decoder.
    fn owns_output(&self, attempt: u64) -> bool {
        self.current.is_some()
            && (self
                .current
                .as_ref()
                .and_then(|q| q.running)
                .is_some_and(|r| r.attempt == attempt)
                || self
                    .opening
                    .as_ref()
                    .is_some_and(|o| o.dispatched == Some(attempt)))
    }

    pub(crate) fn control_session(&self, attempt: u64) -> Option<SessionId> {
        self.owns_output(attempt)
            .then_some(self.control_session)
            .flatten()
    }

    pub(crate) fn bind_session(&mut self, attempt: u64, session: SessionId) {
        if self.owns_output(attempt) {
            self.control_session = Some(session);
        }
    }

    // Ordinary video can allocate one attempt to resolve the title and
    // another to open the decoder. Bind them only through its own admission.
    pub(super) fn installed(
        &mut self,
        previous: u64,
        id: MediaID,
        file: Uuid,
        attempt: u64,
    ) {
        if let Some(open) = &mut self.opening {
            open.installed(previous, id, file, attempt);
        }
    }
    pub(crate) fn independent(&self) -> bool {
        self.station.independent()
            || self
                .current
                .as_ref()
                .and_then(|q| q.order.state().source)
                .is_some_and(|s| !s.record_history)
    }

    pub(crate) fn independent_video(&self, id: MediaID) -> bool {
        self.independent()
            && self
                .opening
                .as_ref()
                .is_some_and(|o| o.start.entry.target.video_id() == Some(id))
    }

    /// Assert the same presentation on both sides of the completed write.
    #[cfg(test)]
    pub(crate) fn check_presentation(
        &self,
        id: Uuid,
        target: &str,
        stored: &RecentOrder,
    ) {
        let q = self.current.as_ref().expect("continuing queue");
        let order = q.order.state();
        let item = order.current().expect("current item");
        assert_eq!(order.id, id);
        assert_eq!(item.target.reference.item.0.to_string(), target);
        assert!(
            q.writer.failure.is_none(),
            "presentation save failed: {:?}",
            q.writer.failure
        );
        assert!(
            !q.pending(),
            "unacknowledged presentation at revision {}",
            q.writer.revision
        );
        assert_eq!(q.writer.revision, stored.revision);
        assert_eq!(
            item.target, stored.target,
            "saved target at revision {}",
            stored.revision
        );
    }

    pub(crate) fn playing_member(&self, collection: Uuid, entry: Uuid) -> bool {
        let Some(queue) = self.current.as_ref().filter(|q| q.running.is_some())
        else {
            return false;
        };
        let order = queue.order.state();
        order.source.and_then(|s| s.collection) == Some(collection)
            && order
                .current_index()
                .and_then(|index| order.entries.get(index))
                .is_some_and(|item| item.source_entry == Some(entry))
    }

    /// A mirrored decoder may rebuild the same queue. Its timer, active
    /// page and expansion belong to that queue only. Invalidate late page
    /// reads and additions on an actual replacement or release.
    fn install(&mut self, next: Option<Queue>) -> Option<Queue> {
        if self.queue_id() != next.as_ref().map(|q| q.order.state().id) {
            self.control_session = None;
            self.season = None;
            self.timer = None;
            self.moving = None;
            self.expanded.clear();
            self.cards = Default::default();
            self.shuffle = None;
            self.page = 0;
            self.load = None;
            self.failed = None;
            self.preview = None;
        }
        std::mem::replace(&mut self.current, next)
    }

    #[cfg(all(feature = "mpv-vulkan-composited", target_os = "linux"))]
    pub(crate) fn trial_save(&self) -> Option<Action> {
        Some(Action::SavePreview(self.preview.as_ref()?.id))
    }

    #[cfg(all(feature = "mpv-vulkan-composited", target_os = "linux"))]
    pub(crate) fn trial_released(&self) -> bool {
        self.current
            .as_ref()
            .is_none_or(|q| q.running.is_none() && q.clean(false))
    }

    #[cfg(all(feature = "mpv-vulkan-composited", target_os = "linux"))]
    pub(crate) fn trial_resume(
        &self,
        id: Uuid,
        elapsed: std::time::Duration,
    ) -> Option<Action> {
        if self.panel == Panel::Current && self.queue_id() == Some(id) {
            return self.trial_released().then_some(Action::Resume);
        }
        if self.panel != Panel::Recent || self.query.is_some() {
            return None;
        }
        let row = self.recents.iter().find(|q| q.id == id && !q.active)?;
        let saved = std::time::Duration::from_millis(row.cursor?.position_ms);
        (row.total == 3
            && row.index == 2
            && saved.abs_diff(elapsed) < std::time::Duration::from_millis(800))
        .then_some(Action::Restore(row.id, row.revision, false))
    }

    pub(crate) fn queue_id(&self) -> Option<Uuid> {
        self.current.as_ref().map(|q| q.order.state().id)
    }

    pub(crate) fn has_items(&self) -> bool {
        self.current
            .as_ref()
            .is_some_and(|q| !q.order.state().entries.is_empty())
    }

    /// A next item waits for a server that is away.
    fn held(&self) -> bool {
        self.opening.as_ref().is_some_and(|o| o.again.is_some())
    }

    /// Something that the viewer asked for waits for the server.
    pub(crate) fn waits(&self) -> bool {
        self.opening.is_some()
            || self.station.waits()
            || self.pending.is_some()
                && self
                    .current
                    .as_ref()
                    .is_some_and(|q| q.saves_again().is_some())
    }

    fn draft(&self) -> bool {
        self.current.as_ref().is_some_and(|q| {
            q.order.state().cursor.is_none()
                && !q.order.state().entries.is_empty()
        })
    }

    pub(crate) fn replacing_output(&self) -> bool {
        self.stopping && self.pending.is_some()
    }

    fn leaving(&self) -> bool {
        self.pending.is_some() || self.stopping || self.cut.is_some()
    }

    fn ask(&mut self, attempt: u64, title: String, request: Confirmation) {
        self.prompt = Some(Prompt {
            attempt,
            title,
            request,
            id: Uuid::new_v4(),
        });
    }

    fn reveal(&mut self) {
        self.moving = None;
        self.panel = Panel::Current;
        self.page = self
            .current
            .as_ref()
            .map(|q| self.around_current(q.order.state()))
            .unwrap_or_default();
    }

    fn insert(&mut self, selection: Selection, place: Place) {
        // A reply from a personal resume prompt cannot edit a channel.
        if self.station.active() {
            return;
        }
        let adds_offer = self.season.is_some_and(|next| {
            selection
                .entries
                .first()
                .is_some_and(|row| row.target.reference == next)
                || selection
                    .blocks
                    .first()
                    .is_some_and(|group| group.parent == next)
        });
        if place == Place::Entire {
            let mut queue = Queue::default();
            if queue.append(selection, place) {
                self.pending = Some(Launch::Replace(Box::new(queue), true));
            }
        } else if self
            .current
            .get_or_insert_with(Queue::default)
            .append(selection, place)
        {
            if adds_offer {
                self.season = None;
            }
            self.reveal();
        } else {
            self.notice = Some(
                "Couldn’t add these items without changing the queue’s history setting or exceeding its limit.",
            );
        }
    }
}
