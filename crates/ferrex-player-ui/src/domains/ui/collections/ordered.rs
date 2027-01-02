//! Ordered entries live in the same account-scoped CollectionWorkspace as
//! the title editor. A view filter never participates in a saved order.
use super::{
    CollectionOperation, CollectionsMessage, collections_tab,
    collections_tab_mut, commands::authoring_error_message,
    guarded_collection_task,
};
use crate::{
    common::messages::{
        ContentTaskAuthority, DomainMessage, DomainUpdateResult,
    },
    domains::ui::{
        messages::UiMessage,
        shell_ui::{self, Destination, UiShellMessage},
    },
    state::State,
};
use ferrex_core::api::types::collections::*;
use ferrex_player_api::{
    collection_authoring::CollectionAuthoringSession, history::Delivery,
};
use iced::Task;
use uuid::Uuid;

#[derive(Debug, Clone)]
pub enum Action {
    Settings(CollectionId, Uuid, Box<settings::Step>),
    Listening(CollectionId, listening::Step),
    Playlists,
    Download(Uuid, u64),
    Together(Uuid, u64),
    Group {
        token: Uuid,
        revision: u64,
        devices: bool,
    },
    Listed {
        token: Uuid,
        revision: u64,
        choice: ListedChoice,
    },
    GroupMember {
        token: Uuid,
        revision: u64,
        entry: Uuid,
        scope: (Uuid, u64),
    },
    Solo {
        token: Uuid,
        revision: u64,
        output: Uuid,
        entry: Uuid,
    },
    All,
    Choose {
        targets: Vec<CollectionTarget>,
        append: bool,
        tracks: Vec<CollectionTarget>,
    },
    ChooseSeason {
        targets: Vec<CollectionTarget>,
        append: bool,
        tracks: Vec<CollectionTarget>,
    },
    SaveTo {
        collection_id: CollectionId,
        targets: Vec<CollectionTarget>,
        append: bool,
    },
    Play {
        collection_id: CollectionId,
        revision: u64,
    },
    Open(CollectionId),
    Inspected(
        CollectionId,
        Box<Option<(CollectionAuthoringSession, OrderedCollectionPage)>>,
    ),
    Directory(Result<Vec<OrderedCollectionSummary>, String>),
    Query(String),
    Category(PlaylistFilter),
    DirectoryPage(usize),
    NewForm(bool),
    NewAsPlaylist(bool),
    RefreshDestinations,
    Tracks(bool),
    Name(String),
    New,
    Created(Result<CollectionId, String>),
    Destination(CollectionId),
    Loaded(
        CollectionId,
        Box<
            Result<(CollectionAuthoringSession, OrderedCollectionPage), String>,
        >,
    ),
    Change(CollectionId, Change),
    Written(
        CollectionId,
        Box<
            Result<
                (OrderedCollectionReceipt, OrderedCollectionPage),
                (String, bool),
            >,
        >,
    ),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tools {
    Together,
    More,
}

/// A shared source can have more than one live playback. Pin the
/// requested action when drawing the button so a refresh can never
/// turn a Join into a new group or a first start into a second one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ListedChoice {
    Join,
    First,
    Another,
}

impl ListedChoice {
    fn allowed(self, live: bool, entries: bool, tools: Option<Tools>) -> bool {
        match self {
            Self::Join => live,
            Self::First => !live && entries,
            Self::Another => live && entries && tools == Some(Tools::More),
        }
    }
}

#[cfg(test)]
#[test]
fn a_listed_group_keeps_its_choice_while_the_saved_list_changes() {
    use ListedChoice::*;
    assert!(First.allowed(false, true, None));
    assert!(!First.allowed(true, true, None));
    assert!(!Join.allowed(false, true, None));
    // New starts need entries. A Join reads the group's frozen order.
    assert!(Join.allowed(true, false, None));
    assert!(!Another.allowed(true, false, Some(Tools::More)));
    assert!(!Another.allowed(true, true, None));
    assert!(Another.allowed(true, true, Some(Tools::More)));
}

#[derive(Debug, Clone)]
pub enum Change {
    Tools(Uuid, Tools),
    Pick(Uuid, Uuid),
    Close,
    Reload,
    Edit,
    Undo,
    Save,
    Retry,
    UndoAdded,
    Cancel,
    Move(Uuid, bool),
    MoveTo { visit: Uuid, entry: Uuid },
    PlaceBefore { ticket: Uuid, before: Option<Uuid> },
    CancelMove(Uuid),
    Remove(Uuid),
    Again(Uuid),
    Copy,
    Page(usize),
    Filter(String),
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum PlaylistFilter {
    #[default]
    All,
    Editable,
    Smart,
    Imported,
    Shared,
}

impl PlaylistFilter {
    fn includes(self, list: &OrderedCollectionSummary) -> bool {
        if !list.playlist {
            return false;
        }
        match self {
            Self::All => true,
            Self::Editable => list.editable,
            Self::Smart => list.smart,
            Self::Imported => list.imported,
            Self::Shared => list.owned == Some(false) && !list.imported,
        }
    }
}

const PLAYLIST_PAGE: usize = 32;
#[derive(Debug, Default, Clone)]
struct PlaylistWindow {
    visit: Uuid,
    total: usize,
    visible: Vec<usize>,
}

impl Picker {
    fn refresh_window(&mut self) {
        if !self.targets.is_empty() {
            return;
        }
        let query = self.query.trim().to_lowercase();
        let matches = self
            .lists
            .iter()
            .enumerate()
            .filter_map(|(i, list)| {
                (self.category.includes(list)
                    && (query.is_empty()
                        || list.title.to_lowercase().contains(&query)))
                .then_some(i)
            })
            .collect::<Vec<_>>();
        let last = matches.len().saturating_sub(1) / PLAYLIST_PAGE;
        self.directory_page = self.directory_page.min(last);
        self.window = PlaylistWindow {
            visit: Uuid::new_v4(),
            total: matches.len(),
            visible: matches
                .into_iter()
                .skip(self.directory_page * PLAYLIST_PAGE)
                .take(PLAYLIST_PAGE)
                .collect(),
        };
    }

    fn shown(&self) -> impl Iterator<Item = &OrderedCollectionSummary> {
        self.window
            .visible
            .iter()
            .filter_map(|&index| self.lists.get(index))
    }
}

/// Loading artwork must not run a directory sort or a filter on a clock tick.
pub(crate) fn directory_covers(
    state: &State,
) -> Option<(Uuid, impl Iterator<Item = &OrderedCollectionEntry>)> {
    use crate::domains::ui::{shell_ui::Scope, types::ViewState};
    if !matches!(state.domains.ui.state.view, ViewState::Library)
        || !matches!(state.domains.ui.state.scope, Scope::Collections)
    {
        return None;
    }
    let picker = collections_tab(state)?.async_state.picker.as_ref()?;
    if !picker.targets.is_empty()
        || picker.loading
        || picker.error.is_some()
        || !picker.authority.as_ref()?.is_current(state)
        || picker.window.visit.is_nil()
    {
        return None;
    }
    Some((
        picker.window.visit,
        picker
            .shown()
            .filter_map(|item| item.card.as_ref()?.lead.as_ref()),
    ))
}

#[derive(Debug, Copy, Clone, PartialEq, Eq)]
enum Container {
    Artist,
    Album,
    Season,
    Other,
}

impl Container {
    fn for_kind(kind: &str) -> Option<Self> {
        Some(match kind {
            "music.artist" => Self::Artist,
            "music.release" => Self::Album,
            "tv.season" => Self::Season,
            "music.recording" | "film.movie" | "tv.episode" => return None,
            _ => Self::Other,
        })
    }
}

#[derive(Debug, Default, Clone)]
pub(super) struct Picker {
    pub category: PlaylistFilter,
    pub directory_page: usize,
    window: PlaylistWindow,
    pub show_create: bool,
    playlist_choice: Option<bool>,
    subject: Option<String>,
    container: Option<Container>,
    pub authority: Option<ContentTaskAuthority>,
    pub targets: Vec<CollectionTarget>,
    pub tracks: Vec<CollectionTarget>,
    pub use_tracks: bool,
    pub append: bool,
    pub lists: Vec<OrderedCollectionSummary>,
    pub query: String,
    pub name: String,
    pub loading: bool,
    pub error: Option<String>,
    pub creating: Option<CreateManualCollectionOnceRequest>,
    pub copy: Option<OrderedCollectionEdit>,
}
impl Picker {
    fn selection(
        targets: Vec<CollectionTarget>,
        append: bool,
        tracks: Vec<CollectionTarget>,
        season: bool,
    ) -> Self {
        Self {
            targets,
            append,
            use_tracks: append && !tracks.is_empty(),
            container: if season {
                Some(Container::Season)
            } else if !tracks.is_empty() {
                Some(Container::Album)
            } else {
                None
            },
            tracks,
            ..Default::default()
        }
    }

    fn whole_label(&self) -> &'static str {
        match self.container {
            Some(Container::Artist) => "Artist",
            Some(Container::Season) => "Whole season",
            Some(Container::Album) => "Whole album",
            _ => "Save as one",
        }
    }

    fn expansion_label(&self) -> String {
        let noun = if self.container == Some(Container::Season) {
            "episode"
        } else {
            "track"
        };
        let n = self.tracks.len();
        let suffix = if n == 1 { "" } else { "s" };
        format!("{n} {noun}{suffix}")
    }

    fn new_as_playlist(&self) -> bool {
        // Keep one request and layout across an uncertain acknowledgment.
        if let Some(request) = self.creating.as_ref() {
            return request.collection.presentation
                == CollectionPresentationMode::Playlist;
        }
        self.playlist_choice.unwrap_or(
            self.targets.is_empty() || self.append || self.use_tracks,
        )
    }

    fn destinations(
        &self,
        last: Option<CollectionId>,
    ) -> Vec<&OrderedCollectionSummary> {
        let query = self.query.trim().to_lowercase();
        let mut options = self
            .lists
            .iter()
            .filter(|s| {
                (query.is_empty() || s.title.to_lowercase().contains(&query))
                    && self.eligible(s)
            })
            .collect::<Vec<_>>();
        if let Some(id) = last
            && let Some(at) = options.iter().position(|s| s.collection_id == id)
        {
            options[..=at].rotate_right(1);
        }
        options
    }

    pub fn selected(&self) -> &[CollectionTarget] {
        if self.use_tracks {
            &self.tracks
        } else {
            &self.targets
        }
    }
    pub fn eligible(&self, summary: &OrderedCollectionSummary) -> bool {
        if self.targets.is_empty() {
            summary.playlist
        } else {
            // A library playlist only accepts playable rows. Keep whole
            // album, season and artist objects in native collections even
            // when expansion is unavailable.
            if summary.library_playlist.is_some()
                && !self.use_tracks
                && (self.container.is_some() || !self.tracks.is_empty())
            {
                return false;
            }
            if summary.library_playlist.is_none()
                && matches!(summary.scope, CollectionMediaScope::All)
            {
                return summary.editable;
            }
            self.selected().iter().all(|t| summary.accepts(*t))
        }
    }
}

// Keep the row's occurrence identity while the destination is offscreen.
// A delayed press from a previous placement cannot move the next song.
#[derive(Debug, Clone)]
struct Moving {
    ticket: Uuid,
    entry: Uuid,
    index: usize,
    page: usize,
    query: String,
}

#[derive(Debug, Default, Clone)]
pub(crate) struct Editor {
    settings: Option<settings::Form>,
    moving: Option<Moving>,
    visit: Uuid,
    picked: Option<Uuid>,
    last_group_check: Option<std::time::Instant>,
    tools: Option<Tools>,
    options: Option<listening::Options>,
    pub active: bool,
    pub busy: bool,
    pub editing: bool,
    pub base: Option<OrderedCollectionPage>,
    pub session: Option<CollectionAuthoringSession>,
    pub edits: Vec<OrderedCollectionEdit>,
    pub rows: Vec<OrderedCollectionEntry>,
    pub query: String,
    pub page: usize,
    pub note: Option<String>,
    pub retry: Option<EditOrderedCollection>,
    pub undo_added: Option<Uuid>,
    pub existing: Option<Uuid>,
    pub authority: Option<ContentTaskAuthority>,
}

impl Editor {
    fn install(&mut self, base: OrderedCollectionPage) {
        self.settings = None;
        self.moving = None;
        self.visit = Uuid::new_v4();
        self.last_group_check = None;
        self.picked = None;
        self.tools = None;
        self.options = None;
        self.rows = base.entries.clone();
        self.base = Some(base);
        self.busy = false;
        self.retry = None;
        self.editing = false;
        self.edits.clear();
        self.undo_added = None;
        self.existing = None;
        self.note = None;
    }

    fn replay(&mut self) {
        let Some(base) = &self.base else { return };
        self.rows = base.entries.clone();
        self.note = None;
        let mut count = 0;
        for edit in &self.edits {
            match edit {
                OrderedCollectionEdit::Move { entry, before } => {
                    if let Some(i) =
                        self.rows.iter().position(|r| r.id == *entry)
                    {
                        let row = self.rows.remove(i);
                        let at = before
                            .and_then(|b| {
                                self.rows.iter().position(|r| r.id == b)
                            })
                            .unwrap_or(self.rows.len());
                        self.rows.insert(at, row);
                    }
                }
                OrderedCollectionEdit::Remove { entry } => {
                    self.rows.retain(|r| r.id != *entry)
                }
                OrderedCollectionEdit::Save { target } => {
                    count += usize::from(
                        !self.rows.iter().any(|e| e.target == Some(*target)),
                    )
                }
                OrderedCollectionEdit::Append { targets } => {
                    count += targets.len()
                }
                OrderedCollectionEdit::Copy { count: total, .. } => {
                    count += *total
                }
                OrderedCollectionEdit::UndoAdditions { .. }
                | OrderedCollectionEdit::Replace { .. } => {}
            }
        }
        if count > 0 {
            let repeats = self.edits.iter().any(|e| {
                matches!(
                    e,
                    OrderedCollectionEdit::Append { .. }
                        | OrderedCollectionEdit::Copy { .. }
                )
            });
            self.note = Some(
                if repeats
                    && base.duplicate_policy
                        != CollectionDuplicatePolicy::KeepAll
                {
                    format!(
                        "Adding {count}. Saving will allow repeats in this collection."
                    )
                } else {
                    format!("Adding {count} at the end")
                },
            );
        }
    }

    fn stage(&mut self, targets: Vec<CollectionTarget>, append: bool) {
        let Some(base) = &self.base else { return };
        if targets.is_empty() {
            return;
        }
        if !base.editable {
            self.note =
                Some("This list is read-only. Make a copy to edit it.".into());
            return;
        }
        let maximum = if append {
            ORDERED_COLLECTION_LIMIT.saturating_sub(self.rows.len())
        } else {
            ORDERED_BATCH
        };
        if targets.len() > maximum {
            self.note = Some(if append {
                format!(
                    "This collection has room for {maximum} more entries. Choose a smaller selection or a new collection."
                )
            } else {
                format!("Choose at most {maximum} additions together.")
            });
            return;
        }
        if append {
            self.edits.push(OrderedCollectionEdit::Append { targets });
        } else {
            self.existing = if let [target] = targets.as_slice() {
                self.rows
                    .iter()
                    .find(|e| e.target == Some(*target))
                    .map(|e| e.id)
            } else {
                None
            };
            let mut known: std::collections::HashSet<_> =
                self.rows.iter().filter_map(|v| v.target).collect();
            self.edits.extend(
                targets
                    .into_iter()
                    .filter(|t| known.insert(*t))
                    .map(|target| OrderedCollectionEdit::Save { target }),
            );
        }
        self.editing = !self.edits.is_empty();
        self.replay();
        if !self.editing {
            self.note = Some("Already saved".into());
        }
    }

    fn place(&mut self, ticket: Uuid, before: Option<Uuid>) {
        let Some(moving) = self.moving.as_ref().filter(|m| m.ticket == ticket)
        else {
            return;
        };
        let entry = moving.entry;
        if self.rows.get(moving.index).is_none_or(|e| e.id != entry) {
            return;
        }
        let at = match before {
            Some(key) => match self.rows.iter().position(|e| e.id == key) {
                Some(pos) => pos,
                None => return,
            },
            None => self.rows.len(),
        };
        if at == moving.index || at == moving.index + 1 {
            return;
        }
        let destination = at - usize::from(at > moving.index);
        self.moving = None;
        self.edits
            .push(OrderedCollectionEdit::Move { entry, before });
        self.query.clear();
        self.page = destination / WINDOW;
        self.replay();
    }

    fn local(&mut self, change: Change) {
        if self.busy || self.retry.is_some() {
            return;
        }
        if self.moving.is_some()
            && !matches!(change, Change::Page(_) | Change::Filter(_))
        {
            match change {
                Change::CancelMove(id)
                    if self.moving.as_ref().is_some_and(|m| m.ticket == id) =>
                {
                    if let Some(moving) = self.moving.take() {
                        self.page = moving.page;
                        self.query = moving.query;
                    }
                }
                Change::PlaceBefore { ticket, before } if self.editing => {
                    self.place(ticket, before)
                }
                Change::Cancel => {
                    self.moving = None;
                    self.local(Change::Cancel);
                }
                _ => {}
            }
            return;
        }
        if let Change::Tools(visit, tools) = &change {
            if self.active
                && !self.editing
                && self.visit == *visit
                && self.base.is_some()
            {
                self.picked = None;
                self.tools = (self.tools != Some(*tools)).then_some(*tools);
            }
            return;
        }
        self.tools = None;
        if let Change::Pick(visit, entry) = &change {
            if self.visit == *visit
                && self.active
                && !self.editing
                && self
                    .base
                    .as_ref()
                    .is_some_and(|p| p.access.is_some() || p.shared_source)
                && self.rows.iter().any(|r| {
                    r.id == *entry && r.available && r.target.is_some()
                })
            {
                self.picked = (self.picked != Some(*entry)).then_some(*entry);
            }
            return;
        }
        self.picked = None;
        match change {
            Change::Edit => {
                self.editing = self.base.as_ref().is_some_and(|b| b.editable)
            }
            Change::Page(page) => self.page = page,
            Change::Filter(query) => {
                self.query = query;
                self.page = 0;
            }
            Change::Cancel => {
                self.edits.clear();
                self.editing = false;
                self.replay()
            }
            Change::Close if self.edits.is_empty() => self.active = false,
            Change::Again(id) if !self.editing && self.existing == Some(id) => {
                self.editing = true;
                self.existing = None;
                self.local(Change::Again(id))
            }
            _ if !self.editing => (),
            Change::Undo => {
                self.edits.pop();
                self.replay()
            }
            Change::Again(id) => {
                if let Some(target) = self
                    .rows
                    .iter()
                    .find(|e| e.id == id && e.available)
                    .and_then(|e| e.target)
                {
                    self.stage(vec![target], true);
                }
            }
            Change::Remove(entry) => {
                self.edits.push(OrderedCollectionEdit::Remove { entry });
                self.replay()
            }
            Change::MoveTo { visit, entry }
                if self.active
                    && self.visit == visit
                    && self.rows.len() > 1
                    && self.base.as_ref().is_some_and(|p| p.editable)
                    && !matches!(
                        self.edits.first(),
                        Some(OrderedCollectionEdit::Copy { .. })
                    ) =>
            {
                let Some(index) = self.rows.iter().position(|e| e.id == entry)
                else {
                    return;
                };
                self.moving = Some(Moving {
                    ticket: Uuid::new_v4(),
                    entry,
                    index,
                    page: self.page,
                    query: std::mem::take(&mut self.query),
                });
                self.page = index / WINDOW;
            }
            Change::Move(entry, earlier) if self.query.trim().is_empty() => {
                let Some(i) = self.rows.iter().position(|v| v.id == entry)
                else {
                    return;
                };
                let before = if earlier {
                    let Some(previous) = i.checked_sub(1) else {
                        return;
                    };
                    Some(self.rows[previous].id)
                } else {
                    if i + 1 >= self.rows.len() {
                        return;
                    }
                    self.rows.get(i + 2).map(|v| v.id)
                };
                self.edits
                    .push(OrderedCollectionEdit::Move { entry, before });
                self.replay()
            }
            _ => (),
        }
    }

    fn request(&self) -> Option<EditOrderedCollection> {
        let base = self.base.as_ref()?;
        if !base.editable || self.edits.is_empty() || self.moving.is_some() {
            return None;
        }
        Some(EditOrderedCollection {
            operation_id: Uuid::now_v7(),
            expected_revision: base.revision,
            observation: base.observation.clone(),
            keep_all: self.edits.iter().any(|v| {
                matches!(
                    v,
                    OrderedCollectionEdit::Append { .. }
                        | OrderedCollectionEdit::Copy { .. }
                )
            }),
            edits: self.edits.clone(),
        })
    }
}

#[cfg(all(feature = "mpv-vulkan-composited", target_os = "linux"))]
pub(crate) fn trial_picker(state: &State, name: &str) -> bool {
    collections_tab(state)
        .and_then(|tab| tab.async_state.picker.as_ref())
        .is_some_and(|p| {
            !p.loading
                && p.error.is_none()
                && p.name == name
                && p.targets.len() == 3
                && p.append
        })
}

pub(super) fn message(action: Action) -> UiMessage {
    CollectionsMessage::Ordered(action).into()
}
fn done(action: Action) -> DomainMessage {
    DomainMessage::Ui(message(action))
}

fn editor(state: &mut State, id: CollectionId) -> &mut Editor {
    &mut collections_tab_mut(state)
        .workspaces
        .entry(id)
        .or_default()
        .ordered
}

fn open(
    state: &mut State,
    id: CollectionId,
    addition: Option<(Vec<CollectionTarget>, bool)>,
    copy: Option<OrderedCollectionEdit>,
) -> DomainUpdateResult {
    let Some(access) = state
        .content_access
        .as_ref()
        .filter(|v| v.is_current(crate::host_now()))
    else {
        return DomainUpdateResult::task(Task::none());
    };
    let capture = state
        .api_service
        .collection_authoring_session(access.account_id, access.server_id);
    let authority = ContentTaskAuthority::capture(state);
    let tab = collections_tab_mut(state);
    let workspace = tab.workspaces.entry(id).or_default();
    if workspace.is_editing()
        || workspace.edit_loading
        || workspace.ordered.busy
        || workspace.ordered.retry.is_some()
        || !workspace.ordered.edits.is_empty()
    {
        workspace.ordered.note =
            Some("Finish the current changes before adding more.".into());
        return shell_ui::update_shell_ui(
            state,
            UiShellMessage::ViewCollection(id),
        );
    }
    let viewing = addition.is_none() && copy.is_none();
    workspace.toolbar_panel = None;
    workspace.ordered = Editor {
        active: true,
        busy: true,
        authority,
        ..Default::default()
    };
    if let Some((targets, append)) = addition {
        workspace.ordered.edits = if append {
            vec![OrderedCollectionEdit::Append { targets }]
        } else {
            targets
                .into_iter()
                .map(|target| OrderedCollectionEdit::Save { target })
                .collect()
        };
    }
    if let Some(copy) = copy {
        workspace.ordered.edits = vec![copy];
    }
    // Back returns to the same playlist page. A destination picker for
    // adding entries is transient and has no place in the back stack.
    if let Some(picker) = tab.async_state.picker.as_mut() {
        if picker.targets.is_empty() {
            picker.show_create = false;
            picker.creating = None;
            picker.name.clear();
            picker.error = None;
        } else {
            tab.async_state.picker = None;
        }
    }
    let mut opened =
        shell_ui::update_shell_ui(state, UiShellMessage::ViewCollection(id));
    let task = Task::perform(
        async move {
            let session = capture.await.map_err(authoring_error_message)?;
            let page =
                session.ordered(id).await.map_err(authoring_error_message)?;
            Ok((session, page))
        },
        move |result| done(Action::Loaded(id, Box::new(result))),
    );
    opened.task = Task::batch([
        opened.task,
        if viewing {
            crate::domains::ui::playback_ui::orders::check_source(state, id.0)
        } else {
            Task::none()
        },
        guarded_collection_task(state, CollectionOperation::Ordered(id), task),
    ]);
    opened
}

fn choose(
    state: &mut State,
    targets: Vec<CollectionTarget>,
    append: bool,
    tracks: Vec<CollectionTarget>,
    season: bool,
) -> DomainUpdateResult {
    let Some(_) = state
        .content_access
        .as_ref()
        .filter(|v| v.is_current(crate::host_now()))
    else {
        return DomainUpdateResult::task(Task::none());
    };
    let (subject, container) = match targets.as_slice() {
        [CollectionTarget::Catalog { target }] => {
            crate::domains::ui::catalog::order_bridge::save_subject(
                state, *target,
            )
            .map(|title| {
                (Some(title.title.clone()), Container::for_kind(&title.kind))
            })
            .unwrap_or_default()
        }
        [CollectionTarget::Video { media_id, .. }] => (
            crate::domains::ui::playback_ui::orders::video(state, *media_id)
                .map(|(_, name)| name),
            None,
        ),
        _ => Default::default(),
    };
    let mut result = shell_ui::update_shell_ui(
        state,
        UiShellMessage::SelectDestination(Destination::Collections),
    );
    let authority = ContentTaskAuthority::capture(state);
    let selection = Picker::selection(targets, append, tracks, season);
    collections_tab_mut(state).async_state.picker = Some(Picker {
        subject,
        container: container.or(selection.container),
        authority,
        loading: true,
        ..selection
    });
    result.task = Task::batch([result.task, directory_task(state)]);
    result
}

fn refresh_directory(state: &mut State) -> Task<DomainMessage> {
    let Some(picker) = collections_tab(state)
        .and_then(|t| t.async_state.picker.as_ref())
        .filter(|p| {
            p.targets.is_empty()
                && p.authority.as_ref().is_some_and(|a| a.is_current(state))
        })
    else {
        return Task::none();
    };
    if picker.creating.is_some() {
        return Task::none();
    }
    if let Some(picker) = collections_tab_mut(state).async_state.picker.as_mut()
    {
        picker.loading = true;
        picker.error = None;
    }
    directory_task(state)
}

fn directory_task(state: &mut State) -> Task<DomainMessage> {
    let browse = collections_tab(state)
        .and_then(|tab| tab.async_state.picker.as_ref())
        .is_some_and(|picker| picker.targets.is_empty());
    let Some(access) = state
        .content_access
        .as_ref()
        .filter(|v| v.is_current(crate::host_now()))
    else {
        return Task::none();
    };
    let capture = state
        .api_service
        .collection_authoring_session(access.account_id, access.server_id);
    let task = Task::perform(
        async move {
            let session = capture.await.map_err(authoring_error_message)?;
            if browse {
                session.playlist_directory().await
            } else {
                session.ordered_directory().await
            }
            .map_err(authoring_error_message)
        },
        |result| done(Action::Directory(result)),
    );
    guarded_collection_task(state, CollectionOperation::OrderedDirectory, task)
}

fn create(state: &mut State) -> DomainUpdateResult {
    let Some(access) = state
        .content_access
        .as_ref()
        .filter(|v| v.is_current(crate::host_now()))
    else {
        return DomainUpdateResult::task(Task::none());
    };
    let account = access.account_id;
    let capture = state
        .api_service
        .collection_authoring_session(account, access.server_id);
    let Some(picker) = collections_tab_mut(state).async_state.picker.as_mut()
    else {
        return DomainUpdateResult::task(Task::none());
    };
    if picker.name.trim().is_empty() || picker.loading {
        return DomainUpdateResult::task(Task::none());
    }
    let request = picker.creating.clone().unwrap_or_else(|| {
        let mut collection = super::default_manual_collection_request();
        collection.title = picker.name.trim().into();
        collection.owner.owner_type = CollectionOwnerType::User;
        collection.owner.user_id = Some(account);
        if picker.new_as_playlist() {
            collection.presentation = CollectionPresentationMode::Playlist;
        }
        if picker.targets.is_empty() || picker.use_tracks || picker.append {
            collection.duplicate_policy = CollectionDuplicatePolicy::KeepAll;
        }
        CreateManualCollectionOnceRequest {
            request_id: Uuid::now_v7(),
            collection,
        }
    });
    picker.loading = true;
    picker.creating = Some(request.clone());
    let task = Task::perform(
        async move {
            let session = capture.await.map_err(authoring_error_message)?;
            session
                .create_ordered(&request)
                .await
                .map_err(authoring_error_message)
        },
        |result| done(Action::Created(result)),
    );
    DomainUpdateResult::task(guarded_collection_task(
        state,
        CollectionOperation::OrderedDirectory,
        task,
    ))
}

/// Commit a comparison the owner already reviewed. Preserve the operation
/// key if delivery is uncertain. Reuse the normal collection workspace so
/// leaving the queue cannot bypass an edit already in progress.
pub(crate) fn replace_from_review(
    state: &mut State,
    session: CollectionAuthoringSession,
    base: OrderedCollectionPage,
    members: Vec<ReviewedMember>,
    repeats: bool,
) -> Task<DomainMessage> {
    let id = base.collection_id;
    let Some(authority) = ContentTaskAuthority::capture(state) else {
        return Task::none();
    };
    if !base.editable
        || base.total != base.entries.len()
        || members.is_empty()
        || members.len() > ORDERED_COLLECTION_LIMIT
    {
        return Task::none();
    }
    let workspace =
        collections_tab_mut(state).workspaces.entry(id).or_default();
    if workspace.is_editing()
        || workspace.edit_loading
        || workspace.ordered.busy
        || workspace.ordered.retry.is_some()
        || !workspace.ordered.edits.is_empty()
    {
        workspace.ordered.note = Some(
            "Finish the current changes before replacing this order.".into(),
        );
        return shell_ui::update_shell_ui(
            state,
            UiShellMessage::ViewCollection(id),
        )
        .task;
    }
    let request = EditOrderedCollection {
        operation_id: Uuid::now_v7(),
        expected_revision: base.revision,
        observation: base.observation.clone(),
        keep_all: repeats,
        edits: vec![OrderedCollectionEdit::Replace { members }],
    };
    workspace.toolbar_panel = None;
    let mut editor = Editor {
        active: true,
        authority: Some(authority),
        session: Some(session),
        ..Default::default()
    };
    editor.install(base);
    editor.retry = Some(request);
    workspace.ordered = editor;
    let navigate =
        shell_ui::update_shell_ui(state, UiShellMessage::ViewCollection(id));
    Task::batch([navigate.task, submit(state, id, Change::Retry).task])
}

fn submit(
    state: &mut State,
    id: CollectionId,
    change: Change,
) -> DomainUpdateResult {
    let e = editor(state, id);
    if e.busy {
        return DomainUpdateResult::task(Task::none());
    }
    let Some(session) = e.session.clone() else {
        return DomainUpdateResult::task(Task::none());
    };
    let request = match change {
        Change::Retry => e.retry.clone(),
        Change::UndoAdded
            if !e.editing && e.undo_added.is_some() && e.retry.is_none() =>
        {
            e.edits = e
                .undo_added
                .into_iter()
                .map(|operation_id| OrderedCollectionEdit::UndoAdditions {
                    operation_id,
                })
                .collect();
            e.request()
        }
        Change::Save if e.editing && e.retry.is_none() => e.request(),
        _ => None,
    };
    let Some(request) = request else {
        return DomainUpdateResult::task(Task::none());
    };
    e.busy = true;
    e.retry = Some(request.clone());
    e.note = None;
    let task = Task::perform(
        async move {
            let receipt =
                session.edit_ordered(id, &request).await.map_err(|error| {
                    let unknown = error.delivery == Delivery::Uncertain;
                    (authoring_error_message(error), unknown)
                })?;
            let page = session.ordered(id).await.map_err(|_| {
                ("Saved. Retry to verify the order.".into(), true)
            })?;
            if page.revision < receipt.revision {
                return Err((
                    "Saved. The latest order is not available yet.".into(),
                    true,
                ));
            }
            Ok((receipt, page))
        },
        move |result| done(Action::Written(id, Box::new(result))),
    );
    DomainUpdateResult::task(guarded_collection_task(
        state,
        CollectionOperation::Ordered(id),
        task,
    ))
}

/// The video grid cannot represent a music occurrence. Inspect just the first
/// page on ordinary detail reads. Never replace an open draft or a newer visit.
pub(super) fn inspect(
    state: &mut State,
    id: CollectionId,
) -> Task<DomainMessage> {
    let Some(access) = state
        .content_access
        .as_ref()
        .filter(|v| v.is_current(crate::host_now()))
    else {
        return Task::none();
    };
    let Some(tab) = collections_tab(state) else {
        return Task::none();
    };
    let Some(super::CollectionDetailLoadState::Loaded(detail)) =
        tab.detail_states.get(&id)
    else {
        return Task::none();
    };
    let summary = &detail.summary;
    if !super::is_manual_collection(summary) {
        return Task::none();
    }
    let mut prefer =
        summary.presentation == CollectionPresentationMode::Playlist;
    if let Some(w) = tab.workspaces.get(&id) {
        let e = &w.ordered;
        if w.is_editing()
            || w.edit_loading
            || e.busy
            || e.editing
            || e.retry.is_some()
            || !e.edits.is_empty()
        {
            return Task::none();
        }
        if e.active {
            if e.base
                .as_ref()
                .is_none_or(|page| page.revision >= summary.version.revision)
            {
                return Task::none();
            }
            prefer = true;
        }
    }
    let capture = state
        .api_service
        .collection_authoring_session(access.account_id, access.server_id);
    let task = Task::perform(
        async move {
            let session = capture.await.ok()?;
            let page = session.ordered_if_needed(id, prefer).await.ok()??;
            Some((session, page))
        },
        move |result| done(Action::Inspected(id, Box::new(result))),
    );
    guarded_collection_task(state, CollectionOperation::Ordered(id), task)
}

// Use a distinct visit for each read, including a refresh at the same
// revision. Neither a retained workspace nor another collection with the
// same revision can finish an in-flight group or download action.
fn current(
    state: &State,
    token: Uuid,
    revision: u64,
) -> Option<(&Editor, &OrderedCollectionPage)> {
    let crate::domains::ui::types::ViewState::CollectionDetail {
        collection_id: id,
    } = state.domains.ui.state.view
    else {
        return None;
    };
    let e = &collections_tab(state)?.workspaces.get(&id)?.ordered;
    if token.is_nil()
        || e.visit != token
        || e.settings.is_some()
        || !e.active
        || e.busy
        || e.editing
        || e.retry.is_some()
        || !e.authority.as_ref()?.is_current(state)
    {
        return None;
    }
    let page = e.base.as_ref()?;
    (page.collection_id == id && page.revision == revision).then_some((e, page))
}

/// Discovery always names the read-only source and the current revision.
/// It has no access to a private play order, edits or the prior visit.
pub(crate) fn refresh_group(state: &mut State) -> Task<DomainMessage> {
    use crate::remote::party;
    let crate::domains::ui::types::ViewState::CollectionDetail {
        collection_id: id,
    } = state.domains.ui.state.view
    else {
        return Task::none();
    };
    let Some(e) = collections_tab(state)
        .and_then(|t| t.workspaces.get(&id))
        .map(|w| &w.ordered)
    else {
        return Task::none();
    };
    let Some(base) = e.base.as_ref() else {
        return Task::none();
    };
    if !base.shared_source
        || base.access.is_some()
        || base.collection_id != id
        || e.last_group_check.is_some_and(|when| {
            when.elapsed() < std::time::Duration::from_secs(15)
        })
        || !party::collection_groups(state)
        || party::active(state)
        || current(state, e.visit, base.revision).is_none()
    {
        return Task::none();
    }
    let revision = base.revision;
    editor(state, id).last_group_check = Some(std::time::Instant::now());
    party::refresh_collection_group(state, id.0, revision)
}

fn group_live(state: &State, base: &OrderedCollectionPage) -> bool {
    base.shared_source
        && base.access.is_none()
        && crate::remote::party::collection_group_available(
            state,
            base.collection_id.0,
            base.revision,
        )
}

pub(crate) fn station(
    state: &State,
    token: Uuid,
    revision: u64,
) -> Option<Uuid> {
    let (_, page) = current(state, token, revision)?;
    page.access.map(|a| a.station).filter(|id| !id.is_nil())
}

fn launch(
    state: &mut State,
    token: Uuid,
    revision: u64,
    together: bool,
) -> Task<DomainMessage> {
    use crate::domains::ui::{
        catalog::{downloads::collection, order_bridge},
        playback_ui::orders,
    };
    let Some((editor, page)) = current(state, token, revision) else {
        return Task::none();
    };
    if together {
        let title = format!("“{}” on the group player", page.title);
        return orders::together(
            state,
            order_bridge::station_visit(token, revision),
            title,
        );
    }
    if collection::days(state, page).is_none() {
        return Task::none();
    }
    let Some(session) = editor.session.clone() else {
        return Task::none();
    };
    let (id, observed) = (page.collection_id, page.observation.clone());
    collection::from_order(state, session, id, revision, observed)
}

pub(super) fn update(state: &mut State, action: Action) -> DomainUpdateResult {
    match action {
        Action::Listening(id, step) => {
            return listening::change(state, id, step);
        }
        Action::Choose {
            targets,
            append,
            tracks,
        } => return choose(state, targets, append, tracks, false),
        Action::ChooseSeason {
            targets,
            append,
            tracks,
        } => return choose(state, targets, append, tracks, true),
        Action::Settings(id, visit, step) => {
            return settings::update(state, id, visit, *step);
        }
        Action::Playlists => {
            return choose(state, vec![], false, vec![], false);
        }
        Action::All => {
            collections_tab_mut(state).async_state.picker = None;
        }
        Action::Open(id) => return open(state, id, None, None),
        Action::SaveTo {
            collection_id,
            targets,
            append,
        } => return open(state, collection_id, Some((targets, append)), None),
        Action::New => return create(state),
        Action::Inspected(id, result) => {
            let authority = ContentTaskAuthority::capture(state);
            let tab = collections_tab_mut(state);
            if let Some((session, page)) = *result
                && let Some(super::CollectionDetailLoadState::Loaded(detail)) =
                    tab.detail_states.get(&id)
                && page.revision == detail.summary.version.revision
                && let Some(w) = tab.workspaces.get_mut(&id)
                && !w.ordered.busy
                && w.ordered.settings.is_none()
                && !w.ordered.editing
                && w.ordered.edits.is_empty()
                && w.ordered.retry.is_none()
                && !w.is_editing()
                && !w.edit_loading
            {
                w.ordered = Editor {
                    active: true,
                    authority,
                    session: Some(session),
                    ..Default::default()
                };
                w.ordered.install(page);
                return DomainUpdateResult::task(
                    crate::domains::ui::playback_ui::orders::check_source(
                        state, id.0,
                    ),
                );
            }
        }
        Action::Loaded(id, result) => {
            let e = editor(state, id);
            e.busy = false;
            match *result {
                Ok((session, page)) => {
                    let edits = std::mem::take(&mut e.edits);
                    e.install(page);
                    e.session = Some(session);
                    if matches!(
                        edits.first(),
                        Some(OrderedCollectionEdit::Copy { .. })
                    ) {
                        if e.base.as_ref().is_some_and(|b| b.editable) {
                            e.edits = edits;
                            e.editing = true;
                            e.replay()
                        }
                        return DomainUpdateResult::task(Task::none());
                    }
                    let append = matches!(
                        edits.first(),
                        Some(OrderedCollectionEdit::Append { .. })
                    );
                    let targets = edits
                        .into_iter()
                        .flat_map(|edit| match edit {
                            OrderedCollectionEdit::Append { targets } => {
                                targets
                            }
                            OrderedCollectionEdit::Save { target } => {
                                vec![target]
                            }
                            _ => vec![],
                        })
                        .collect::<Vec<_>>();
                    if !targets.is_empty() {
                        e.stage(targets, append);
                    }
                }
                Err(why) => {
                    e.note = Some(why);
                    e.edits.clear();
                }
            }
        }
        Action::Change(id, _)
            if collections_tab(state)
                .and_then(|tab| tab.workspaces.get(&id))
                .is_some_and(|w| w.ordered.settings.is_some()) =>
        {
            return DomainUpdateResult::task(Task::none());
        }
        Action::Change(id, change) => match change {
            Change::Save | Change::Retry | Change::UndoAdded => {
                return submit(state, id, change);
            }
            Change::Reload => {
                let e = editor(state, id);
                if e.busy || e.retry.is_some() {
                    return DomainUpdateResult::task(Task::none());
                }
                e.edits.clear();
                return open(state, id, None, None);
            }
            Change::Copy => {
                let e = editor(state, id);
                if let Some(targets) =
                    e.rows.iter().map(|v| v.target).collect::<Option<Vec<_>>>()
                    && !targets.is_empty()
                {
                    let Some(page) = &e.base else {
                        return DomainUpdateResult::task(Task::none());
                    };
                    let copy = OrderedCollectionEdit::Copy {
                        source: id,
                        observation: page.observation.clone(),
                        count: targets.len(),
                    };
                    let result = choose(state, targets, true, vec![], false);
                    if let Some(picker) =
                        &mut collections_tab_mut(state).async_state.picker
                    {
                        picker.copy = Some(copy);
                    }
                    return result;
                }
            }
            _ => editor(state, id).local(change),
        },
        Action::Written(id, result) => {
            let e = editor(state, id);
            e.busy = false;
            match *result {
                Ok((receipt, page)) => {
                    let added = !receipt.added.is_empty()
                        && e.retry.as_ref().is_some_and(|req| {
                            req.edits.iter().any(|c| {
                                matches!(
                                    c,
                                    OrderedCollectionEdit::Save { .. }
                                        | OrderedCollectionEdit::Append { .. }
                                        | OrderedCollectionEdit::Copy { .. }
                                )
                            })
                        });
                    if receipt.revision == page.revision {
                        let replaced = e.retry.as_ref().is_some_and(|req| {
                            matches!(
                                req.edits.as_slice(),
                                [OrderedCollectionEdit::Replace { .. }]
                            )
                        });
                        e.install(page);
                        e.undo_added = (!replaced && !receipt.added.is_empty())
                            .then_some(receipt.operation_id);
                        e.note = Some("Saved".into());
                    } else {
                        e.install(page);
                        e.note =
                            Some("Saved. Showing newer changes too.".into());
                    }
                    if added {
                        collections_tab_mut(state).async_state.last_addition =
                            Some(id);
                    }
                    return DomainUpdateResult::task(Task::batch([
                        super::start_collections_refresh(state),
                        refresh_directory(state),
                        super::start_collection_detail_load(state, id),
                        super::start_collection_items_load(
                            state, id, None, false,
                        ),
                    ]));
                }
                Err((why, unknown)) => {
                    if !unknown {
                        e.retry = None;
                        if !e.editing {
                            e.edits.clear();
                        }
                    }
                    e.note = Some(why);
                }
            }
        }
        Action::GroupMember {
            token,
            revision,
            entry,
            scope,
        } => {
            use crate::domains::ui::playback_ui::orders;
            let Some(target) = current(state, token, revision)
                .and_then(|(editor, _)| {
                    editor.rows.iter().find(|row| row.id == entry)
                })
                .and_then(orders::direct_member)
            else {
                return DomainUpdateResult::task(Task::none());
            };
            return DomainUpdateResult::task(orders::offer_item(
                state, target, scope,
            ));
        }
        Action::Solo {
            token,
            revision,
            output,
            entry,
        } => {
            use crate::domains::ui::catalog::order_bridge;
            let Some((editor, page)) = current(state, token, revision) else {
                return DomainUpdateResult::task(Task::none());
            };
            if editor.picked != Some(entry)
                || !page
                    .entries
                    .iter()
                    .any(|e| e.id == entry && e.available && e.target.is_some())
            {
                return DomainUpdateResult::task(Task::none());
            }
            let id = page.collection_id;
            let visit = order_bridge::station_visit(token, revision);
            return DomainUpdateResult::task(order_bridge::on_my_own(
                state, visit, output, id, entry,
            ));
        }
        Action::Listed {
            token,
            revision,
            choice,
        } => {
            use crate::remote::party;
            let Some((e, page)) = current(state, token, revision) else {
                return DomainUpdateResult::task(Task::none());
            };
            if !page.shared_source
                || page.access.is_some()
                || !choice.allowed(
                    group_live(state, page),
                    !e.rows.is_empty(),
                    e.tools,
                )
                || !party::collection_groups(state)
                || crate::domains::ui::playback_ui::orders::code_action(state)
                    .is_none()
            {
                return DomainUpdateResult::task(Task::none());
            }
            // The offer names the source revision. A private working order
            // (including any manual insertions) can never be advertised.
            let id = page.collection_id;
            let shown = editor(state, id);
            shown.tools = None;
            shown.picked = None;
            shown.last_group_check = None;
            return DomainUpdateResult::task(if choice != ListedChoice::Join {
                party::list_collection(state, id.0, revision)
            } else {
                party::find_collection_group(state, id.0, revision)
            });
        }
        Action::Group {
            token,
            revision,
            devices,
        } => {
            let Some((e, page)) = current(state, token, revision) else {
                return DomainUpdateResult::task(Task::none());
            };
            let allowed = if page.shared_source {
                devices && e.tools == Some(Tools::More)
            } else {
                e.tools == Some(Tools::Together)
            };
            if page.access.is_some() || !allowed || e.rows.is_empty() {
                return DomainUpdateResult::task(Task::none());
            }
            let id = page.collection_id;
            editor(state, id).tools = None;
            return crate::domains::ui::playback_ui::orders::play_together(
                state, id, revision, devices,
            );
        }
        Action::Together(token, rev) => {
            return DomainUpdateResult::task(launch(state, token, rev, true));
        }
        Action::Download(token, rev) => {
            return DomainUpdateResult::task(launch(state, token, rev, false));
        }
        Action::Play { .. } => (),
        other => {
            let Some(picker) =
                collections_tab_mut(state).async_state.picker.as_mut()
            else {
                return DomainUpdateResult::task(Task::none());
            };
            match other {
                Action::Directory(result) => {
                    picker.loading = false;
                    match result {
                        Ok(mut lists) => {
                            lists.sort_by_cached_key(|s| {
                                (s.title.to_lowercase(), s.collection_id.0)
                            });
                            picker.lists = lists;
                            picker.refresh_window();
                            picker.error = None;
                        }
                        Err(why) => picker.error = Some(why),
                    }
                }
                Action::Query(value) => {
                    picker.query = value;
                    picker.directory_page = 0;
                    picker.refresh_window();
                }
                Action::Category(category) => {
                    picker.category = category;
                    picker.directory_page = 0;
                    picker.refresh_window();
                }
                Action::DirectoryPage(page) => {
                    picker.directory_page = page;
                    picker.refresh_window();
                }
                Action::NewForm(visible)
                    if picker.creating.is_none() && !picker.loading =>
                {
                    picker.show_create = visible;
                    if !visible {
                        picker.name.clear();
                    } else {
                        return DomainUpdateResult::task(
                            iced::widget::operation::focus(
                                iced::widget::Id::new("playlist-name"),
                            ),
                        );
                    }
                }
                Action::RefreshDestinations
                    if !picker.loading && picker.creating.is_none() =>
                {
                    picker.loading = true;
                    picker.error = None;
                    return DomainUpdateResult::task(directory_task(state));
                }
                Action::NewAsPlaylist(yes)
                    if !picker.targets.is_empty()
                        && picker.creating.is_none() =>
                {
                    picker.playlist_choice = Some(yes);
                }
                Action::Name(value) if picker.creating.is_none() => {
                    picker.name = value
                }
                Action::Tracks(tracks)
                    if !picker.tracks.is_empty()
                        && picker.creating.is_none() =>
                {
                    picker.directory_page = 0;
                    picker.use_tracks = tracks
                }
                Action::Created(Err(why)) => {
                    picker.loading = false;
                    picker.error = Some(why);
                }
                Action::Destination(id)
                    if picker.loading
                        || picker.creating.is_some()
                        || !picker.lists.iter().any(|list| {
                            list.collection_id == id && picker.eligible(list)
                        }) =>
                {
                    ()
                }
                Action::Destination(id) | Action::Created(Ok(id)) => {
                    let created = picker.creating.is_some();
                    let targets = picker.selected().to_vec();
                    let append = picker.append || picker.use_tracks;
                    let copy = picker.copy.clone();
                    let mut result = open(
                        state,
                        id,
                        (!targets.is_empty()).then_some((targets, append)),
                        copy,
                    );
                    if created {
                        result.task = Task::batch([
                            result.task,
                            refresh_directory(state),
                            super::start_collections_refresh(state),
                        ]);
                    }
                    return result;
                }
                _ => (),
            }
        }
    }
    DomainUpdateResult::task(Task::none())
}

/// Sharing must use the original library route for catalog stations. A
/// mixed manual order uses the collection route regardless of presentation.
pub(crate) fn legacy_sharing(
    state: &State,
    id: CollectionId,
) -> Option<ferrex_player_api::sharing::SharingTarget> {
    let e = &collections_tab(state)?.workspaces.get(&id)?.ordered;
    if !e.active
        || e.editing
        || e.busy
        || e.retry.is_some()
        || !e.authority.as_ref()?.is_current(state)
    {
        return None;
    }
    let page = e.base.as_ref()?;
    if !page.access?.is_owner {
        return None;
    }
    let library = page.library_playlist.map(|v| v.library).or_else(|| {
        page.entries
            .iter()
            .find_map(|row| row.target)
            .map(|t| t.library())
    })?;
    Some(ferrex_player_api::sharing::SharingTarget::Playlist(
        library.0,
        id.0,
        page.revision,
    ))
}

mod listening;
mod settings;
mod view;
pub(crate) const WINDOW: usize = 50;
pub(crate) use view::{detail_view, picker_view};

#[cfg(test)]
mod tests {
    use super::*;
    use ferrex_model::{
        LibraryId,
        catalog::{ItemId, ItemRef},
    };

    #[test]
    fn ordered_editor_expands_only_explicit_additions_by_default() {
        let library = LibraryId::new();
        let item = || CollectionTarget::Catalog {
            target: ItemRef {
                library,
                item: ItemId::generate(),
            },
        };
        let container = item();
        let a = item();
        let b = item();
        for season in [true, false] {
            let choices = |append| {
                Picker::selection(
                    vec![container],
                    append,
                    vec![a, b, a],
                    season,
                )
            };
            assert_eq!(choices(false).selected(), &[container]);
            assert_eq!(
                choices(false).whole_label(),
                if season {
                    "Whole season"
                } else {
                    "Whole album"
                }
            );
            let mut add = choices(true);
            assert_eq!(add.selected(), &[a, b, a]);
            assert_eq!(
                add.expansion_label(),
                if season { "3 episodes" } else { "3 tracks" }
            );
            add.use_tracks = false;
            assert_eq!(add.selected(), &[container]);
            let empty =
                Picker::selection(vec![container], true, vec![], season);
            assert_eq!(empty.selected(), &[container]);
        }
    }

    #[test]

    fn choosing_a_destination_never_overrides_the_scope_or_search() {
        let target = CollectionTarget::Catalog {
            target: ItemRef {
                library: LibraryId::new(),
                item: ItemId::generate(),
            },
        };
        let mut picker = Picker {
            targets: vec![target],
            ..Picker::default()
        };
        let item = |name: &str| OrderedCollectionSummary {
            title: name.into(),
            owned: Some(true),
            library_playlist: None,
            card: None,
            collection_id: CollectionId(Uuid::new_v4()),
            revision: 1,
            editable: true,
            playlist: true,
            imported: false,
            smart: false,
            scope: CollectionMediaScope::All,
        };
        let other = item("Example");
        let recent = item("Recent");
        let last = Some(recent.collection_id);
        picker.lists = vec![other.clone(), recent.clone()];
        assert_eq!(picker.destinations(last), vec![&recent, &other]);
        picker.query = "EXA".into();
        assert_eq!(picker.destinations(last), vec![&other]);
        picker.query.clear();
        picker.lists[1].editable = false;
        assert_eq!(picker.destinations(last), vec![&other]);
        picker.lists[1].editable = true;
        picker.lists[1].library_playlist = Some(LibraryId::new());
        assert_eq!(picker.destinations(last), vec![&other]);
        picker.lists[1].library_playlist = Some(target.library());
        assert_eq!(picker.destinations(last), vec![&picker.lists[1], &other]);
        picker.container = Container::for_kind("music.artist");
        assert_eq!(picker.whole_label(), "Artist");
        assert_eq!(picker.destinations(last), vec![&other]);
        picker.tracks = vec![target];
        picker.use_tracks = true;
        assert_eq!(picker.destinations(last), vec![&picker.lists[1], &other]);
        picker.use_tracks = false;
        assert!(!picker.new_as_playlist());
        picker.append = true;
        assert!(picker.new_as_playlist());
        picker.playlist_choice = Some(false);
        assert!(!picker.new_as_playlist());
    }

    #[test]
    fn ordered_editor_roundtrip_keeps_repeat_identity() {
        let target = CollectionTarget::Catalog {
            target: ItemRef {
                library: LibraryId::new(),
                item: ItemId::generate(),
            },
        };
        let first = Uuid::now_v7();
        let second = Uuid::now_v7();
        let entry = |id| OrderedCollectionEntry {
            music: None,
            id,
            target: Some(target),
            catalog_kind: Some("music.recording".into()),
            title: "Song".into(),
            available: true,
        };
        let mut page = OrderedCollectionPage {
            shared_source: false,
            library_playlist: None,
            record_listens: true,
            access: None,
            collection_id: CollectionId::new(),
            title: "Mix".into(),
            revision: 1,
            duplicate_policy: CollectionDuplicatePolicy::DeduplicateMedia,
            editable: true,
            entries: vec![entry(first)],
            next: None,
            total: 1,
            observation: "one".into(),
            requires_ordered: false,
        };
        let mut e = Editor::default();
        e.install(page.clone());
        e.stage(vec![target], false);
        assert!(e.request().is_none());
        assert_eq!(e.note.as_deref(), Some("Already saved"));
        e.local(Change::Edit);
        e.local(Change::Again(first));
        let add = e.request().unwrap();
        assert!(add.keep_all);
        assert_eq!(
            add.edits,
            vec![OrderedCollectionEdit::Append {
                targets: vec![target]
            }]
        );
        e.local(Change::Undo);
        assert!(e.request().is_none());
        page.entries.push(entry(second));
        page.total = 2;
        page.revision = 2;
        page.observation = "two".into();
        e.install(page);
        e.local(Change::Edit);
        e.local(Change::Filter("Song".into()));
        e.local(Change::Move(second, true));
        assert!(e.request().is_none());
        e.local(Change::Filter(String::new()));
        e.local(Change::Move(second, true));
        assert_eq!(e.rows[0].id, second);
        let request = e.request().unwrap();
        assert_eq!(request.expected_revision, 2);
        assert_eq!(
            request.edits,
            vec![OrderedCollectionEdit::Move {
                entry: second,
                before: Some(first)
            }]
        );
        e.local(Change::Remove(first));
        assert_eq!(e.rows.len(), 1);
        assert_eq!(e.rows[0].id, second);
        e.local(Change::Undo);
        assert_eq!(e.rows[1].id, first);
        e.local(Change::Cancel);
        assert_eq!(e.rows[0].id, first);

        // Place just the second copy on a distant page. Destination
        // filtering preserves the complete order. Closing a move keeps
        // earlier staged edits, and an old destination cannot be replayed.
        let mut many = e.base.clone().unwrap();
        let n = WINDOW * 3 + 1;
        many.entries.extend((2..n).map(|_| entry(Uuid::now_v7())));
        many.total = many.entries.len();
        let last = many.entries.last_mut().unwrap();
        last.title = "Destination".into();
        let tail = last.id;
        e.install(many);
        e.active = true;
        let visit = e.visit;
        e.local(Change::Edit);
        e.local(Change::MoveTo {
            visit,
            entry: second,
        });
        let old = e.moving.as_ref().unwrap().ticket;
        e.local(Change::Page(2));
        e.local(Change::CancelMove(old));
        assert_eq!(e.page, 0);
        assert!(e.request().is_none());
        e.local(Change::MoveTo {
            visit,
            entry: second,
        });
        let ticket = e.moving.as_ref().unwrap().ticket;
        e.local(Change::PlaceBefore {
            ticket: old,
            before: None,
        });
        assert!(e.moving.is_some());
        e.local(Change::Filter("Destination".into()));
        e.local(Change::PlaceBefore {
            ticket,
            before: Some(tail),
        });
        assert_eq!(e.rows[0].id, first);
        assert_eq!(e.rows[n - 2].id, second);
        assert_eq!(e.rows[n - 1].id, tail);
        assert_eq!(e.page, (n - 2) / WINDOW);
        assert!(e.query.is_empty());
        assert_eq!(
            e.request().unwrap().edits,
            vec![OrderedCollectionEdit::Move {
                entry: second,
                before: Some(tail)
            }]
        );
        e.local(Change::MoveTo {
            visit,
            entry: first,
        });
        let end = e.moving.as_ref().unwrap().ticket;
        assert!(e.request().is_none());
        e.local(Change::PlaceBefore {
            ticket: end,
            before: None,
        });
        assert_eq!(e.rows[n - 1].id, first);
        e.local(Change::Undo);
        assert_eq!(e.rows[n - 2].id, second);
        assert_eq!(e.rows[0].id, first);
    }
}
pub(crate) fn matches_filter(
    entry: &OrderedCollectionEntry,
    query: &str,
) -> bool {
    if query.is_empty() || entry.title.to_lowercase().contains(query) {
        return true;
    }
    entry
        .music
        .as_ref()
        .filter(|_| entry.available)
        .is_some_and(|m| {
            [&m.artist, &m.album]
                .into_iter()
                .flatten()
                .any(|s| s.to_lowercase().contains(query))
        })
}

pub(crate) fn track_length(ms: u64) -> String {
    let seconds = ms / 1000;
    if seconds >= 3600 {
        format!(
            "{}:{:02}:{:02}",
            seconds / 3600,
            seconds / 60 % 60,
            seconds % 60
        )
    } else {
        format!("{}:{:02}", seconds / 60, seconds % 60)
    }
}

pub(crate) fn music_detail(entry: &OrderedCollectionEntry) -> Option<String> {
    let music = entry.music.as_ref().filter(|_| entry.available)?;
    let mut fields = Vec::new();
    for field in [music.artist.as_deref(), music.album.as_deref()]
        .into_iter()
        .flatten()
    {
        if field != entry.title && !fields.iter().any(|v| v == field) {
            fields.push(field.to_string());
        }
    }
    (!fields.is_empty()).then(|| fields.join("  ·  "))
}

/// Give durations their own right-aligned column. Like credits they
/// belong to this occurrence only while its title remains accessible.
pub(crate) fn music_length(entry: &OrderedCollectionEntry) -> Option<String> {
    let music = entry.music.as_ref().filter(|_| entry.available)?;
    music.duration_ms.map(track_length)
}

#[cfg(test)]
mod playlist_rows {
    use super::*;
    #[test]
    fn listening_metadata_follows_occurrences_and_access() {
        let mut entry = OrderedCollectionEntry {
            id: Uuid::new_v4(),
            title: "Orbit".into(),
            available: true,
            target: None,
            catalog_kind: Some("music.recording".into()),
            music: Some(CollectionMusic {
                revision: 2,
                cover_revision: None,
                artist: Some("Artist".into()),
                album: Some("New Record".into()),
                duration_ms: Some(188001),
            }),
        };
        assert_eq!(
            music_detail(&entry).as_deref(),
            Some("Artist  ·  New Record")
        );
        assert_eq!(music_length(&entry).as_deref(), Some("3:08"));
        assert_eq!(track_length(3722000), "1:02:02");
        assert!(
            matches_filter(&entry, "artist")
                && matches_filter(&entry, "record")
        );
        entry.available = false;
        assert!(
            music_detail(&entry).is_none()
                && music_length(&entry).is_none()
                && !matches_filter(&entry, "artist")
        );
    }
}
