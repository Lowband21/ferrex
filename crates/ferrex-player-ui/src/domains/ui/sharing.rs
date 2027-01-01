//! Visibility is edited independently of artwork and programming. Only the
//! open, authenticated editor can hold a directory response.
use super::{
    messages::UiMessage, theme, types::ViewState,
    views::components::primitives::couch_helper,
    widgets::keyboard_action::keyboard_action_with_id,
};
use crate::{
    common::messages::{
        ContentTaskAuthority, DomainMessage, DomainUpdateResult,
    },
    state::State,
};
use SharingTarget::{Channel, Collection, Playlist};
use SharingVisibility::{Private, Public, Shared};
use ferrex_core::api::types::{
    channels::ChannelAccess,
    collections::{CollectionId, CollectionVisibility},
};
use ferrex_player_api::{
    history::{Delivery, HistoryError, HistoryFailure},
    sharing::*,
};
use ferrex_player_kit::{
    Icon, Ink, Kit, Type, alone, dialog::Dialog, field, prose, ruled, segments,
    space, switch, word,
};
use iced::{
    Alignment, Element, Length, Task,
    widget::{
        Column, Row, button, checkbox, column, container, row, scrollable, text,
    },
};
use std::collections::BTreeSet;
use uuid::Uuid;

pub struct Editor {
    visit: Uuid,
    authority: ContentTaskAuthority,
    session: SharingSession,
    target: SharingTarget,
    title: String,
    pending: Option<Uuid>,
    saving: bool,
    draft: Option<Draft>,
    error: Option<&'static str>,
}

impl std::fmt::Debug for Editor {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Visibility editor")
    }
}

struct Draft {
    settings: SharingSettings,
    progress: Option<ChannelProgress>,
    record_listens: Option<bool>,
    music_assistant: Option<bool>,
    visibility: SharingVisibility,
    selected: BTreeSet<Uuid>,
    users: Option<Vec<SharingUser>>,
    search: String,
}
impl Draft {
    fn new(settings: SharingSettings) -> Self {
        Self {
            progress: settings.channel_progress,
            record_listens: settings.record_listens,
            music_assistant: settings.music_assistant,
            visibility: settings.visibility,
            selected: settings.shared_user_ids.iter().copied().collect(),
            settings,
            users: None,
            search: String::new(),
        }
    }

    fn set_visibility(&mut self, visibility: SharingVisibility) -> bool {
        if !self.settings.is_owner
            || (visibility == Shared && !self.settings.can_share_with_users)
        {
            return false;
        }
        self.visibility = visibility;
        if visibility != Public && self.music_assistant.is_some() {
            self.music_assistant = Some(false);
        }
        self.search.clear();
        if visibility != Shared {
            self.users = None;
        }
        visibility == Shared && self.users.is_none()
    }

    fn load_users(&mut self, users: Vec<SharingUser>) {
        if self.visibility == Shared
            && self.settings.is_owner
            && self.settings.can_share_with_users
        {
            let valid: BTreeSet<_> = users.iter().map(|u| u.id).collect();
            self.selected.retain(|id| valid.contains(id));
            self.users = Some(users);
        }
    }

    fn toggle(&mut self, id: Uuid, selected: bool) {
        if !self.settings.is_owner
            || self.visibility != Shared
            || !self.settings.can_share_with_users
            || !self
                .users
                .as_ref()
                .is_some_and(|users| users.iter().any(|user| user.id == id))
        {
            return;
        }
        if selected {
            self.selected.insert(id);
        } else {
            self.selected.remove(&id);
        }
    }

    fn channel_progress(&self) -> Option<ChannelProgress> {
        self.progress.filter(|_| self.visibility != Private)
    }

    fn progress_warning(&self) -> Option<&'static str> {
        let choice = self.channel_progress()?;
        if self.settings.visibility != Private
            && self.settings.record_listens != self.record_listens
        {
            return Some(
                "Changing listening history ends the current group. Saved places are kept.",
            );
        }
        (self.settings.visibility != Private
            && self.settings.channel_progress != Some(choice))
        .then_some(
            "Changing progress ends the current group. Saved places are kept.",
        )
    }

    fn request(&self) -> Option<SetVisibilityRequest> {
        if !self.settings.is_owner {
            return None;
        }
        let ids = if self.visibility == Shared {
            if !self.settings.can_share_with_users
                || self.selected.is_empty()
                || self.users.is_none()
            {
                return None;
            }
            self.selected.iter().copied().collect()
        } else {
            Vec::new()
        };
        let progress = self.channel_progress();
        if self.visibility == self.settings.visibility
            && self.record_listens == self.settings.record_listens
            && self.music_assistant == self.settings.music_assistant
            && (self.visibility == Private
                || progress == self.settings.channel_progress)
            && (self.visibility != Shared
                || self.selected
                    == self.settings.shared_user_ids.iter().copied().collect())
        {
            return None;
        }
        Some(SetVisibilityRequest {
            record_listens: self.record_listens,
            music_assistant: self
                .music_assistant
                .filter(|_| self.visibility == Public),
            channel_progress: progress,
            visibility: self.visibility,
            expected_revision: self.settings.revision,
            shared_user_ids: ids,
        })
    }
}

#[derive(Clone)]
pub enum Message {
    Open(SharingTarget, String),
    Loaded(Uuid, Result<SharingSettings, HistoryError>),
    Choose(SharingVisibility),
    Progress(ChannelProgress),
    RecordListens(bool),
    MusicAssistant(bool),
    Search(String),
    Toggle(Uuid, bool),
    Users(Uuid, Result<Vec<SharingUser>, HistoryError>),
    Save,
    Saved(Uuid, Result<SharingSettings, HistoryError>),
    Reload,
    Close,
}

// Replies can contain a full directory and searches contain account names.
impl std::fmt::Debug for Message {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Visibility message")
    }
}

impl From<Message> for UiMessage {
    fn from(value: Message) -> Self {
        Self::Sharing(value)
    }
}

fn route(state: &State) -> Option<SharingTarget> {
    let ui = &state.domains.ui.state;
    match ui.view {
        ViewState::Library => super::catalog::sharing_playlist(state),
        ViewState::CollectionDetail { collection_id } => {
            super::collections::ordered::legacy_sharing(state, collection_id)
                .or(Some(Collection(collection_id.0)))
        }
        ViewState::Channels => {
            use super::channels::authoring::personal::model::Route;
            if ui.channels.personal_finite {
                ui.channels.selected.map(Channel)
            } else if let Route::Board(id) =
                ui.channels.personal.presentation.route
            {
                Some(Channel(id))
            } else {
                None
            }
        }
        _ => None,
    }
}

fn current(state: &State, editor: &Editor) -> bool {
    editor.authority.is_current(state)
        && editor.session.current()
        && route(state) == Some(editor.target)
}

pub(crate) fn remote_scene(state: &State) -> Option<String> {
    if !state.interface_mode.is_tenfoot() {
        return None;
    }
    let editor = state
        .domains
        .ui
        .state
        .sharing
        .as_ref()
        .filter(|e| current(state, e))?;
    Some(format!("visibility:{}", editor.visit))
}

pub(super) fn synchronize(state: &mut State) {
    if state
        .domains
        .ui
        .state
        .sharing
        .as_ref()
        .is_some_and(|e| !current(state, e))
    {
        state.domains.ui.state.sharing = None;
    }
}

fn task(
    future: impl std::future::Future<Output = Message> + Send + 'static,
) -> Task<DomainMessage> {
    Task::perform(future, |m| DomainMessage::Ui(m.into()))
}

impl Editor {
    fn start(&mut self) -> (Uuid, SharingSession) {
        let id = Uuid::now_v7();
        self.pending = Some(id);
        self.error = None;
        (id, self.session.clone())
    }

    fn read(&mut self) -> Task<DomainMessage> {
        self.draft = None;
        let (id, session) = self.start();
        let target = self.target;
        task(async move { Message::Loaded(id, session.read(target).await) })
    }

    fn people(&mut self) -> Task<DomainMessage> {
        let (id, session) = self.start();
        task(async move { Message::Users(id, session.users().await) })
    }

    fn fail(&mut self, error: HistoryError) {
        // A permission change or conflict requires a fresh settings read.
        // Never keep account names visible under a stale grant.
        self.draft = None;
        self.error = Some(if error.delivery == Delivery::Uncertain {
            "Save could not be confirmed. Reload to check the saved visibility."
        } else {
            match error.failure {
                HistoryFailure::AccessDenied => {
                    "Permission changed. Reload to see the choices available to you."
                }
                HistoryFailure::Conflict => {
                    "Visibility or content changed. Reload before making another change."
                }
                HistoryFailure::Missing | HistoryFailure::Gone => {
                    "Visibility settings are unavailable for this item."
                }
                HistoryFailure::InvalidRequest => {
                    "The selection is no longer valid. Reload and choose active users."
                }
                _ => {
                    "Could not reach visibility settings. Check your connection and try again."
                }
            }
        });
    }
}

pub(super) fn update(
    state: &mut State,
    message: Message,
) -> DomainUpdateResult {
    let none = || DomainUpdateResult::task(Task::none());
    synchronize(state);
    if let Message::Open(target, title) = message {
        if state.domains.ui.state.sharing.is_some()
            || route(state) != Some(target)
        {
            return none();
        }
        let (Some(authority), Ok(session)) = (
            ContentTaskAuthority::capture(state),
            state.companion_api.sharing_session(),
        ) else {
            return none();
        };
        let mut editor = Editor {
            visit: Uuid::now_v7(),
            authority,
            session,
            target,
            title,
            pending: None,
            saving: false,
            draft: None,
            error: None,
        };
        let read = editor.read();
        state.domains.ui.state.sharing = Some(editor);
        return DomainUpdateResult::task(read);
    }
    let Some(editor) = state.domains.ui.state.sharing.as_mut() else {
        return none();
    };
    let mut work = Task::none();
    match message {
        Message::Close if !editor.saving => {
            state.domains.ui.state.sharing = None;
        }
        Message::Loaded(id, result) if editor.pending == Some(id) => {
            editor.pending = None;
            match result {
                Ok(settings) => {
                    if let Playlist(_, _, version) = editor.target
                        && (version != settings.revision
                            || !settings.is_owner
                            || settings.record_listens.is_none())
                    {
                        editor.error = Some(
                            "The playlist changed. Reopen it before sharing.",
                        );
                        return none();
                    }
                    let show = settings.is_owner
                        && settings.can_share_with_users
                        && settings.visibility == Shared;
                    editor.draft = Some(Draft::new(settings));
                    if show {
                        work = editor.people();
                    }
                }
                Err(error) => editor.fail(error),
            }
        }
        Message::Users(id, result) if editor.pending == Some(id) => {
            editor.pending = None;
            match result {
                Ok(users) => {
                    if let Some(draft) = &mut editor.draft {
                        draft.load_users(users);
                    }
                }
                Err(error) => editor.fail(error),
            }
        }
        Message::Saved(id, result) if editor.pending == Some(id) => {
            editor.pending = None;
            editor.saving = false;
            match result {
                Ok(settings) => {
                    let target = editor.target;
                    state.domains.ui.state.sharing = None;
                    match target {
                        Playlist(_, id, _)
                            if matches!(
                                state.domains.ui.state.view,
                                ViewState::CollectionDetail { .. }
                            ) =>
                        {
                            use super::collections::{
                                CollectionsMessage, ordered::Action,
                            };
                            let open = Action::Open(CollectionId(id));
                            work = Task::done(DomainMessage::Ui(
                                CollectionsMessage::Ordered(open).into(),
                            ));
                        }
                        Playlist(..) => {
                            work = super::catalog::playlist_changed(
                                state,
                                settings.revision,
                            )
                        }
                        Collection(id) => {
                            work=Task::batch([
                                super::collections::start_collections_refresh(state),
                                super::collections::start_collection_detail_load(state,CollectionId(id)),
                            ]);
                        }
                        Channel(id) => {
                            let guide = &mut state
                                .domains
                                .ui
                                .state
                                .channels
                                .personal
                                .guide;
                            if let Some(facts) = guide.facts.get_mut(&id) {
                                let progress =
                                    settings.channel_progress.map(|p| {
                                        if settings.visibility == Private {
                                            ChannelProgress::Individual
                                        } else {
                                            p
                                        }
                                    });
                                if progress
                                    != facts.access.as_ref().and_then(
                                        |access| access.channel_progress,
                                    )
                                {
                                    facts.title = None;
                                    facts.current_media = None;
                                    facts.position = 0;
                                    facts.duration = None;
                                    facts.note = None;
                                    facts.selected = false;
                                }
                                facts.access = Some(ChannelAccess {
                                    shared_bookmark: None,
                                    channel_progress: progress,
                                    visibility: settings.visibility,
                                    is_owner: settings.is_owner,
                                });
                            }
                            work = super::channels::personal_root::invalidate(
                                state,
                            );
                        }
                    }
                }
                Err(error) => editor.fail(error),
            }
        }
        _ if editor.pending.is_some() => {}
        Message::Reload => work = editor.read(),
        Message::Choose(choice) => {
            if editor
                .draft
                .as_mut()
                .is_some_and(|d| d.set_visibility(choice))
            {
                work = editor.people();
            }
        }
        Message::MusicAssistant(value) => {
            if let Some(draft) = &mut editor.draft
                && draft.settings.is_owner
                && draft.visibility == Public
                && draft.settings.music_assistant.is_some()
            {
                draft.music_assistant = Some(value);
            }
        }
        Message::RecordListens(value) => {
            if let Some(draft) = &mut editor.draft
                && draft.settings.is_owner
                && draft.settings.record_listens.is_some()
            {
                draft.record_listens = Some(value);
            }
        }
        Message::Progress(value) => {
            if let Some(draft) = &mut editor.draft
                && draft.settings.is_owner
                && draft.visibility != Private
                && draft.progress.is_some()
            {
                draft.progress = Some(value);
            }
        }
        Message::Toggle(id, value) => {
            if let Some(draft) = &mut editor.draft {
                draft.toggle(id, value);
            }
        }
        Message::Search(search) => {
            if let Some(draft) = &mut editor.draft {
                draft.search = search;
            }
        }
        Message::Save => {
            if let Some(request) =
                editor.draft.as_ref().and_then(Draft::request)
            {
                let (id, session) = editor.start();
                let target = editor.target;
                editor.saving = true;
                work = task(async move {
                    Message::Saved(id, session.save(target, &request).await)
                });
            }
        }
        _ => {}
    }
    DomainUpdateResult::task(work)
}

pub(crate) fn label(value: SharingVisibility) -> &'static str {
    match value {
        Private => "Private",
        Shared => "Shared",
        Public => "Public",
    }
}

fn choice_style(selected: bool) -> theme::Button {
    if selected {
        theme::Button::Chosen
    } else {
        theme::Button::Secondary
    }
}

fn action_id(message: &Message, name: &str) -> iced::widget::Id {
    // Both rows can have a button named “Shared” at the same time.
    match message {
        Message::Progress(ChannelProgress::Shared) => {
            iced::widget::Id::new("sharing-progress-shared")
        }
        Message::Progress(ChannelProgress::Individual) => {
            iced::widget::Id::new("sharing-progress-individual")
        }
        _ => iced::widget::Id::from(format!("sharing-{name}")),
    }
}

fn action<'a>(
    state: &State,
    name: &str,
    message: Message,
    enabled: bool,
    look: theme::Button,
) -> Element<'a, UiMessage> {
    let sizes = &state.domains.ui.state.size_provider;
    let scale = sizes.scale;
    let id = action_id(&message, name);
    let event: UiMessage = message.into();
    let style = if enabled {
        look
    } else {
        theme::Button::Disabled
    };
    let button = button(text(name.to_owned()).size(sizes.scale_font(24.)))
        .padding([12. * scale, 18. * scale])
        .style(style.style())
        .on_press_maybe(enabled.then(|| event.clone()));
    if enabled {
        keyboard_action_with_id(button, event, scale, id)
    } else {
        button.into()
    }
}

pub fn channel_entry<'a>(
    state: &State,
    id: Uuid,
    title: &str,
    enabled: bool,
) -> Element<'a, UiMessage> {
    let access = state
        .domains
        .ui
        .state
        .channels
        .personal
        .guide
        .facts
        .get(&id)
        .and_then(|f| f.access.as_ref());
    let visibility = access.map(|a| a.visibility);
    if let Some(access) = access
        && !access.is_owner
    {
        return text(format!("{} · View only", label(access.visibility)))
            .size(state.domains.ui.state.size_provider.font.caption)
            .into();
    }
    entry(state, Channel(id), title, visibility, enabled)
}

pub fn collection_entry<'a>(
    state: &State,
    id: Uuid,
    title: &str,
    visibility: CollectionVisibility,
    enabled: bool,
) -> Element<'a, UiMessage> {
    let visibility = match visibility {
        CollectionVisibility::Private => Private,
        CollectionVisibility::Public => Public,
        CollectionVisibility::Shared => Shared,
        CollectionVisibility::System => {
            return iced::widget::Space::new().into();
        }
    };
    entry(state, Collection(id), title, Some(visibility), enabled)
}

pub(super) fn entry<'a>(
    state: &State,
    target: SharingTarget,
    title: &str,
    visibility: Option<SharingVisibility>,
    enabled: bool,
) -> Element<'a, UiMessage> {
    let caption = visibility.map_or_else(
        || "Visibility".to_owned(),
        |value| format!("Visibility · {}", label(value)),
    );
    let id = format!("sharing-{caption}");
    let open: Option<UiMessage> =
        enabled.then(|| Message::Open(target, title.to_owned()).into());
    let sizes = &state.domains.ui.state.size_provider;
    if !state.interface_mode.is_tenfoot() {
        use ferrex_player_kit::action;
        let kit = &sizes.kit();
        let control = if matches!(target, Channel(_)) {
            let mark = match visibility {
                Some(Private) => Icon::Lock,
                Some(Public) => Icon::Globe,
                Some(Shared) | None => Icon::Users,
            };
            action(kit, visibility.map_or("Visibility", label))
                .icon(mark)
                .named(caption)
                .explained("Change channel visibility")
        } else {
            action(kit, caption).icon(Icon::Eye)
        };
        return control.bare().id(id).on_press_maybe(open).into();
    }
    let look = couch_helper(sizes, Icon::Eye, caption, 24.0)
        .on_press_maybe(open.clone());
    match open {
        Some(open) => keyboard_action_with_id(
            look,
            open,
            sizes.scale,
            iced::widget::Id::from(id),
        ),
        None => look.into(),
    }
}

/// Who the choice lets in.
fn audience(visibility: SharingVisibility) -> &'static str {
    match visibility {
        Private => "Only you can access this item.",
        Public => {
            "Everyone on this server can access this item, including people who join later."
        }
        Shared => "Only the owner and selected users can access this item.",
    }
}

/// What sharing does not change.
fn help(target: SharingTarget) -> &'static str {
    match target {
        Playlist(..) => {
            "Everyone needs access to this Music library. Only you can edit the playlist."
        }
        Collection(_) => {
            "Library access still applies. Each viewer sees their own watch progress."
        }
        Channel(_) => {
            "Viewers need access to the libraries and live collections. Library history updates for each viewer. Independent titles leave it unchanged."
        }
    }
}

fn progress_heading(target: SharingTarget) -> &'static str {
    if matches!(target, Playlist(..)) {
        "Playlist progress"
    } else {
        "Channel progress"
    }
}
fn progress_detail(
    target: SharingTarget,
    mode: ChannelProgress,
) -> &'static str {
    if matches!(target, Playlist(..)) {
        match mode {
            ChannelProgress::Shared => {
                "One saved place. Play joins anyone listening. Everyone can control playback."
            }
            ChannelProgress::Individual => {
                "Play joins the first listener, who controls playback. Guests keep their own place and can listen separately."
            }
        }
    } else {
        super::channels::tuning::description(mode)
    }
}

const BRIDGE_HINT: &str = "Anyone using a Music Assistant key for this library can see the name and current songs, including smart selections. They can keep copies after you turn this off.";
const BRIDGE_CHOICES: [(bool, &str); 2] =
    [(false, "Off"), (true, "Include playlist")];
const HISTORY_HINT: &str = "Library history counts plays on this playlist. Independent keeps your place without adding plays to library history.";
const HISTORY_CHOICES: [(bool, &str); 2] =
    [(true, "Library history"), (false, "Independent")];
const PROGRESS_CHOICES: [(ChannelProgress, &str); 2] = [
    (ChannelProgress::Shared, "Shared"),
    (ChannelProgress::Individual, "Individual"),
];

const NOT_ALLOWED: &str = "An administrator must allow sharing with specific users before you can choose people.";

/// The editor on the desktop.
fn desktop<'a>(state: &'a State, editor: &'a Editor) -> Dialog<'a, UiMessage> {
    use ferrex_player_kit::{action, label as line};
    let kit = &state.domains.ui.state.size_provider.kit();
    let idle = editor.pending.is_none();
    let panel =
        alone(kit, "Visibility")
            .note(editor.title.as_str())
            .scrolls("sharing-body")
            .width(540.0)
            .action(action(kit, "Close").id("sharing-Close").on_press_maybe(
                (!editor.saving).then(|| Message::Close.into()),
            ));
    let Some(draft) = &editor.draft else {
        let Some(error) = editor.error else {
            return panel.waits("Loading visibility…");
        };
        let again = action(kit, "Reload").id("sharing-Reload");
        let again = again.on_press_maybe(idle.then(|| Message::Reload.into()));
        return panel.say(error).action(again);
    };
    let owner = draft.settings.is_owner;
    let with_people = draft.settings.can_share_with_users;
    let mut panel = if owner {
        let choices = [Private, Shared, Public].into_iter().filter(|one| {
            *one != Shared || with_people || draft.visibility == Shared
        });
        let choices = choices.map(|one| (one, label(one)));
        let choose = |one| UiMessage::from(Message::Choose(one));
        let choices = segments(kit, choices, &draft.visibility, choose);
        panel.push(choices.id("sharing-visibility").disabled(!idle))
    } else {
        let visibility = label(draft.visibility);
        panel.say(format!("{visibility} · Only the owner can make changes."))
    };
    panel = panel.say(audience(draft.visibility));
    if let Some(progress) = draft.channel_progress() {
        panel = panel.push(line(kit, progress_heading(editor.target)).strong());
        if owner {
            let choose = |value| UiMessage::from(Message::Progress(value));
            let choices = segments(kit, PROGRESS_CHOICES, &progress, choose);
            panel = panel.push(choices.id("sharing-progress").disabled(!idle));
        }
        panel = panel.say(progress_detail(editor.target, progress));
        if owner {
            panel = panel.push(field::guidance(kit, draft.progress_warning()));
        }
    }
    if let Some(record) = &draft.record_listens {
        let choices = segments(kit, HISTORY_CHOICES, record, |value| {
            UiMessage::from(Message::RecordListens(value))
        });
        panel = panel
            .push(line(kit, "Listening history").strong())
            .push(choices.id("sharing-listens").disabled(!idle || !owner))
            .say(HISTORY_HINT);
    }
    if owner
        && draft.visibility == Public
        && let Some(enabled) = &draft.music_assistant
    {
        let choices = segments(kit, BRIDGE_CHOICES, enabled, |value| {
            UiMessage::from(Message::MusicAssistant(value))
        });
        panel = panel
            .push(line(kit, "Music Assistant").strong())
            .push(choices.id("sharing-music-assistant").disabled(!idle))
            .say(BRIDGE_HINT);
    }
    if owner && !with_people {
        panel = panel.push(prose(kit, NOT_ALLOWED, Type::Small, Ink::Dim));
    }
    let chooses = owner && with_people && draft.visibility == Shared;
    panel = match &draft.users {
        Some(users) if chooses && users.is_empty() => {
            panel.say("There are no other active accounts on this server.")
        }
        Some(users) if chooses => {
            let search = field::text(kit, &draft.search)
                .icon(Icon::Search)
                .placeholder("Find a user")
                .id("sharing-search")
                .width(Length::Fill)
                .on_input(|words| Message::Search(words).into());
            let count = format!("{} selected", draft.selected.len());
            let count = line(kit, count).size(Type::Small).ink(Ink::Dim);
            let head = Row::new()
                .push(search)
                .push(count)
                .spacing(kit.px(space::GAP))
                .align_y(Alignment::Center);
            panel.push(head).push(people(kit, editor, draft, users))
        }
        None if chooses => panel.waits("Loading people…"),
        _ => panel,
    };
    panel = panel.push(prose(kit, help(editor.target), Type::Small, Ink::Dim));
    if !owner {
        return panel;
    }
    let able = idle && draft.request().is_some();
    panel.action(
        action(kit, "Save visibility")
            .lead()
            .busy(editor.saving)
            .id("sharing-Save visibility")
            .on_press_maybe(able.then(|| Message::Save.into())),
    )
}

/// Everyone on this server whose name fits the search.
fn people<'a>(
    kit: &Kit,
    editor: &Editor,
    draft: &'a Draft,
    users: &'a [SharingUser],
) -> Element<'a, UiMessage> {
    use ferrex_player_kit::label as line;
    let idle = editor.pending.is_none();
    let query = draft.search.trim().to_lowercase();
    let fits = |user: &SharingUser| {
        let name = format!("{}  ·  @{}", user.display_name, user.username);
        name.to_lowercase().contains(&query)
    };
    let users = users.iter().enumerate().filter(|(_, user)| fits(user));
    let rows = users.map(|(index, user)| {
        let id = user.id;
        let chosen = draft.selected.contains(&id);
        let account = line(kit, format!("@{}", user.username));
        let who = Row::new()
            .push(line(kit, user.display_name.as_str()).strong())
            .push(account.size(Type::Small).ink(Ink::Dim).fill())
            .spacing(kit.px(space::GAP))
            .align_y(Alignment::Center);
        // The names and IDs of accounts stay out of what remembers the focus.
        let turn =
            switch(kit, chosen, move |on| Message::Toggle(id, on).into())
                .beside(who)
                .disabled(!idle)
                .id(format!("sharing-person-{}-{index}", editor.visit));
        ruled(kit, turn).padding(0.0).into()
    });
    let rows: Vec<Element<'a, UiMessage>> = rows.collect();
    if rows.is_empty() {
        return prose(kit, "No matching users", Type::Body, Ink::Soft).into();
    }
    Column::with_children(rows).into()
}

pub fn editor_view(state: &State) -> Option<Element<'_, UiMessage>> {
    let editor = state
        .domains
        .ui
        .state
        .sharing
        .as_ref()
        .filter(|e| current(state, e))?;
    if !state.interface_mode.is_tenfoot() {
        return Some(desktop(state, editor).into());
    }
    let sizes = &state.domains.ui.state.size_provider;
    let scale = sizes.scale;
    let words = sizes.scale_font(22.);
    let notes = sizes.scale_font(18.);
    let idle = editor.pending.is_none();
    let muted = word::soft();
    let mut content = column![
        text("Visibility").size(sizes.scale_font(28.)),
        text(editor.title.as_str()).size(words),
    ]
    .spacing(14. * scale)
    .width(Length::Fill);
    let mut can_save = false;
    if let Some(draft) = &editor.draft {
        if draft.settings.is_owner {
            let mut options = row![].spacing(8. * scale);
            for value in [Private, Shared, Public] {
                let enabled = idle
                    && (value != Shared || draft.settings.can_share_with_users);
                options = options.push(action(
                    state,
                    label(value),
                    Message::Choose(value),
                    enabled,
                    choice_style(draft.visibility == value),
                ));
            }
            content = content.push(options.wrap());
        } else {
            content = content.push(
                text(format!(
                    "{} · Only the owner can make changes.",
                    label(draft.visibility)
                ))
                .size(words),
            );
        }
        content = content.push(text(audience(draft.visibility)).size(words));
        if let Some(progress) = draft.channel_progress() {
            content =
                content.push(text(progress_heading(editor.target)).size(words));
            if draft.settings.is_owner {
                let mut choices = row![].spacing(8. * scale);
                for (choice, title) in PROGRESS_CHOICES {
                    choices = choices.push(action(
                        state,
                        title,
                        Message::Progress(choice),
                        idle,
                        choice_style(progress == choice),
                    ));
                }
                content = content.push(choices.wrap());
            }
            let explanation = progress_detail(editor.target, progress);
            content = content.push(text(explanation).size(notes).color(muted));
            if draft.settings.is_owner {
                let note = text(draft.progress_warning().unwrap_or_default())
                    .size(notes);
                content = content.push(scrollable(note).height(notes * 2.8));
            }
        }
        if let Some(record) = draft.record_listens {
            let mut choices = row![].spacing(8. * scale);
            for (value, title) in HISTORY_CHOICES {
                choices = choices.push(action(
                    state,
                    title,
                    Message::RecordListens(value),
                    idle && draft.settings.is_owner,
                    choice_style(value == record),
                ));
            }
            content = content
                .push(text("Listening history"))
                .push(choices.wrap())
                .push(text(HISTORY_HINT).size(notes).color(muted));
        }
        if draft.settings.is_owner
            && draft.visibility == Public
            && let Some(enabled) = draft.music_assistant
        {
            let mut choices = row![].spacing(8. * scale);
            for (value, title) in BRIDGE_CHOICES {
                choices = choices.push(action(
                    state,
                    title,
                    Message::MusicAssistant(value),
                    idle,
                    choice_style(value == enabled),
                ));
            }
            content = content
                .push(text("Music Assistant"))
                .push(choices.wrap())
                .push(text(BRIDGE_HINT).size(notes).color(muted));
        }
        if draft.settings.is_owner && !draft.settings.can_share_with_users {
            let notice = text(NOT_ALLOWED).size(notes).color(muted);
            content = content.push(notice);
        }
        if draft.visibility == Shared
            && draft.settings.is_owner
            && draft.settings.can_share_with_users
        {
            if let Some(users) = &draft.users {
                if users.is_empty() {
                    let notice =
                        "There are no other active accounts on this server.";
                    content = content.push(text(notice).size(words));
                } else {
                    content = content.push(
                        text(format!("{} selected", draft.selected.len()))
                            .size(words),
                    );
                    for (index, person) in users.iter().enumerate() {
                        let name = format!(
                            "{}  ·  @{}",
                            person.display_name, person.username
                        );
                        let id = person.id;
                        let checked = draft.selected.contains(&id);
                        let mut choice = checkbox(checked)
                            .label(name)
                            .text_size(words)
                            .style(theme::Checkbox::style());
                        if idle {
                            choice = choice.on_toggle(move |v| {
                                Message::Toggle(id, v).into()
                            });
                            // Native focus is scoped to this visit. Keep account names
                            // and IDs out of the shell's remembered focus positions.
                            let focus = iced::widget::Id::from(format!(
                                "sharing-person-{}-{index}",
                                editor.visit
                            ));
                            content = content.push(keyboard_action_with_id(
                                container(choice)
                                    .padding(6. * scale)
                                    .width(Length::Fill),
                                Message::Toggle(id, !checked).into(),
                                scale,
                                focus,
                            ));
                        } else {
                            content = content.push(choice);
                        }
                    }
                }
            } else {
                content = content.push(text("Loading people…").size(words));
            }
        }
        let help = help(editor.target);
        content = content.push(text(help).size(notes).color(muted));
        can_save = idle && draft.request().is_some();
    } else if let Some(error) = editor.error {
        content = content.push(text(error).size(words)).push(action(
            state,
            "Reload",
            Message::Reload,
            idle,
            theme::Button::Secondary,
        ));
    } else {
        content = content.push(text("Loading visibility…").size(words));
    }
    let mut controls = row![action(
        state,
        "Close",
        Message::Close,
        !editor.saving,
        theme::Button::Secondary,
    )]
    .spacing(10. * scale);
    if editor.draft.as_ref().is_some_and(|d| d.settings.is_owner) {
        controls = controls.push(action(
            state,
            if editor.saving {
                "Saving…"
            } else {
                "Save visibility"
            },
            Message::Save,
            can_save,
            theme::Button::Primary,
        ));
    }
    Some(
        container(
            column![
                scrollable(content.padding(8. * scale)).height(Length::Fill),
                container(controls.wrap()).padding([0., 8. * scale]),
            ]
            .spacing(18. * scale)
            .max_width(680. * scale),
        )
        .padding(24. * scale)
        .center_x(Length::Fill)
        .height(Length::Fill)
        .into(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn owner(visibility: SharingVisibility) -> SharingSettings {
        SharingSettings {
            record_listens: None,
            music_assistant: None,
            channel_progress: None,
            visibility,
            revision: 7,
            is_owner: true,
            can_share_with_users: true,
            shared_user_ids: vec![],
        }
    }

    #[test]
    fn shared_visibility_and_progress_have_distinct_keyboard_targets() {
        assert_ne!(
            action_id(&Message::Choose(Shared), "Shared"),
            action_id(&Message::Progress(ChannelProgress::Shared), "Shared")
        );
    }

    #[test]
    fn music_assistant_requires_a_deliberate_publication() {
        let mut draft = Draft::new(SharingSettings {
            music_assistant: Some(false),
            record_listens: Some(true),
            ..owner(Public)
        });
        assert!(draft.request().is_none());
        draft.music_assistant = Some(true);
        assert_eq!(draft.request().unwrap().music_assistant, Some(true));
        draft.set_visibility(Private);
        assert_eq!(draft.request().unwrap().music_assistant, None);
        draft.set_visibility(Public);
        assert!(draft.request().is_none());
    }

    #[test]
    fn playlist_history_is_separate_from_group_visibility() {
        let mut draft = Draft::new(SharingSettings {
            record_listens: Some(true),
            channel_progress: Some(ChannelProgress::Shared),
            ..owner(Private)
        });
        assert!(draft.request().is_none());
        draft.record_listens = Some(false);
        let change = draft.request().unwrap();
        assert_eq!(change.record_listens, Some(false));
        assert_eq!(change.channel_progress, None);
        draft.set_visibility(Public);
        assert_eq!(draft.request().unwrap().record_listens, Some(false));
        draft.settings.visibility = Public;
        assert!(draft.progress_warning().is_some());
        draft.settings.is_owner = false;
        assert!(draft.request().is_none());
    }

    #[test]
    fn progress_is_a_channel_only_change_and_private_has_no_mode() {
        let mut draft = Draft::new(SharingSettings {
            record_listens: None,
            music_assistant: None,
            channel_progress: Some(ChannelProgress::Shared),
            ..owner(Public)
        });
        assert!(draft.request().is_none());
        draft.progress = Some(ChannelProgress::Individual);
        assert_eq!(draft.request().unwrap().channel_progress, draft.progress);
        assert!(draft.progress_warning().is_some());
        draft.set_visibility(Private);
        assert_eq!(draft.request().unwrap().channel_progress, None);
        assert!(draft.progress_warning().is_none());
        draft.set_visibility(Public);
        assert_eq!(
            draft.request().unwrap().channel_progress,
            Some(ChannelProgress::Individual)
        );
    }

    fn people() -> Vec<SharingUser> {
        ["account1", "account2"]
            .into_iter()
            .map(|username| SharingUser {
                id: Uuid::now_v7(),
                display_name: "Alex".into(),
                username: username.into(),
            })
            .collect()
    }

    #[tokio::test]
    async fn sharing_native_picker_discards_late_replies_and_hides_people_on_authority_loss()
     {
        use crate::domains::ui::widgets::keyboard_action::NativeAction;
        use iced::{
            Rectangle, Size,
            advanced::{
                renderer::Headless,
                widget::{Id, Operation},
            },
        };
        use iced_runtime::{UserInterface, user_interface::Cache};
        #[derive(Default)]
        struct Actions(Vec<Message>);
        impl Operation for Actions {
            fn traverse(&mut self, f: &mut dyn FnMut(&mut dyn Operation)) {
                f(self);
            }
            fn custom(
                &mut self,
                _: Option<&Id>,
                _: Rectangle,
                value: &mut dyn std::any::Any,
            ) {
                if let Some(action) =
                    value.downcast_ref::<NativeAction<UiMessage>>()
                    && let UiMessage::Sharing(message) = &action.message
                {
                    self.0.push(message.clone());
                }
            }
        }
        let mut renderer = <iced::Renderer as Headless>::new(
            iced::Font::DEFAULT,
            iced::Pixels(16.),
            None,
        )
        .await
        .unwrap();
        let mut actions = |state: &State| {
            let mut ui = UserInterface::build(
                editor_view(state).unwrap(),
                Size::new(760., 530.),
                Cache::default(),
                &mut renderer,
            );
            let mut controls = Actions::default();
            ui.operate(&renderer, &mut controls);
            controls.0
        };
        let mut state = Box::new(
            crate::domains::ui::home_rows::runtime::layout::tests::fixture()
                .await,
        );
        let item = CollectionId::new();
        state.domains.ui.state.view = ViewState::CollectionDetail {
            collection_id: item,
        };
        let open = Message::Open(Collection(item.0), "Watch later".into());
        let pending = |state: &State| {
            state
                .domains
                .ui
                .state
                .sharing
                .as_ref()
                .unwrap()
                .pending
                .unwrap()
        };
        drop(update(&mut state, open.clone()));
        let first = pending(&state);
        drop(update(
            &mut state,
            Message::Loaded(first, Ok(owner(Shared))),
        ));
        let late = pending(&state);
        drop(update(&mut state, Message::Close));
        drop(update(&mut state, open));
        let second = pending(&state);
        drop(update(
            &mut state,
            Message::Loaded(second, Ok(owner(Private))),
        ));
        let choices = actions(&state);
        let shared = choices
            .into_iter()
            .find(|m| matches!(m, Message::Choose(Shared)))
            .unwrap();
        drop(update(&mut state, shared));
        let current = pending(&state);
        drop(update(&mut state, Message::Users(late, Ok(people()))));
        assert!(
            !actions(&state)
                .iter()
                .any(|m| matches!(m, Message::Toggle(..) | Message::Save))
        );
        let users = people();
        let allowed = users[1].id;
        drop(update(&mut state, Message::Users(current, Ok(users))));
        assert!(remote_scene(&state).is_some());
        assert_eq!(
            actions(&state)
                .iter()
                .filter(|m| matches!(m, Message::Toggle(_, true)))
                .count(),
            2
        );
        state.interface_mode = crate::state::InterfaceMode::Desktop;
        drop(update(&mut state, Message::Search("account2".into())));
        let filtered = actions(&state)
            .into_iter()
            .filter(|m| matches!(m, Message::Toggle(..)))
            .collect::<Vec<_>>();
        assert!(
            matches!(filtered.as_slice(),[Message::Toggle(id,true)] if *id==allowed)
        );
        drop(update(&mut state, filtered[0].clone()));
        assert!(actions(&state).iter().any(|m| matches!(m, Message::Save)));
        state.content_access = None;
        assert!(editor_view(&state).is_none());
        drop(update(&mut state, Message::Save));
        assert!(state.domains.ui.state.sharing.is_none());
    }

    /// Somebody shares a collection on the desktop, and the server has named
    /// the people.
    async fn sharing() -> (Box<State>, Vec<SharingUser>) {
        let mut state = Box::new(
            crate::domains::ui::home_rows::runtime::layout::tests::fixture()
                .await,
        );
        state.interface_mode = crate::state::InterfaceMode::Desktop;
        let item = CollectionId::new();
        state.domains.ui.state.view = ViewState::CollectionDetail {
            collection_id: item,
        };
        let answer = |state: &mut State, answer: &dyn Fn(Uuid) -> Message| {
            let editor = state.domains.ui.state.sharing.as_ref().unwrap();
            let answer = answer(editor.pending.unwrap());
            drop(update(state, answer));
        };
        let open = Message::Open(Collection(item.0), "Watch later".into());
        drop(update(&mut state, open));
        answer(&mut state, &|asked| {
            Message::Loaded(asked, Ok(owner(Shared)))
        });
        let users = people();
        answer(&mut state, &|asked| {
            Message::Users(asked, Ok(users.clone()))
        });
        (state, users)
    }

    #[tokio::test]
    async fn desktop_channel_owner_can_change_progress_without_changing_the_audience()
     {
        let mut state = Box::new(
            crate::domains::ui::home_rows::runtime::layout::tests::fixture()
                .await,
        );
        state.interface_mode = crate::state::InterfaceMode::Desktop;
        let id = Uuid::now_v7();
        let ui = &mut state.domains.ui.state;
        ui.view = ViewState::Channels;
        ui.channels.personal_finite = true;
        ui.channels.selected = Some(id);
        drop(update(
            &mut state,
            Message::Open(Channel(id), "Weeknights".into()),
        ));
        let asked = state
            .domains
            .ui
            .state
            .sharing
            .as_ref()
            .unwrap()
            .pending
            .unwrap();
        let settings = SharingSettings {
            record_listens: None,
            music_assistant: None,
            channel_progress: Some(ChannelProgress::Shared),
            ..owner(Public)
        };
        drop(update(&mut state, Message::Loaded(asked, Ok(settings))));
        let mut window = iced_test::Simulator::with_size(
            iced::Settings::default(),
            iced::Size::new(900., 760.),
            editor_view(&state).unwrap(),
        );
        window.click("Individual").unwrap();
        let mut messages = window.into_messages();
        let Some(UiMessage::Sharing(Message::Progress(progress))) =
            messages.next()
        else {
            panic!("the progress control did not select a mode")
        };
        assert_eq!(progress, ChannelProgress::Individual);
        assert!(messages.next().is_none());
        drop(messages);
        drop(update(&mut state, Message::Progress(progress)));
        let editor = state.domains.ui.state.sharing.as_ref().unwrap();
        let request = editor.draft.as_ref().unwrap().request().unwrap();
        assert_eq!(request.visibility, Public);
        assert_eq!(request.channel_progress, Some(progress));
    }

    #[tokio::test]
    async fn people_are_chosen_with_the_keyboard_alone() {
        let (mut state, _) = sharing().await;
        let mut tour = crate::testing::tour::Tour::new();
        tour.visit_only(&mut state, "@account2", |state| {
            let editor = editor_view(state).expect("the editor is open");
            editor.map(crate::common::messages::DomainMessage::Ui)
        });
        tour.end();
    }

    #[tokio::test]
    async fn a_press_on_a_name_chooses_the_person() {
        let (state, users) = sharing().await;
        let mut window = iced_test::Simulator::with_size(
            iced::Settings::default(),
            iced::Size::new(760.0, 530.0),
            editor_view(&state).unwrap(),
        );
        window.click("@account2").unwrap();
        let said: Vec<_> = window.into_messages().collect();
        assert!(
            matches!(said.as_slice(), [UiMessage::Sharing(Message::Toggle(id, true))] if *id == users[1].id)
        );
    }

    #[test]
    fn sharing_requires_an_owner_and_permission_before_loading_people() {
        for (is_owner, can_share_with_users) in [(false, true), (true, false)] {
            let mut draft = Draft::new(SharingSettings {
                record_listens: None,
                music_assistant: None,
                is_owner,
                can_share_with_users,
                ..owner(Private)
            });
            assert!(!draft.set_visibility(Shared));
            let rows = people();
            let id = rows[0].id;
            draft.load_users(rows);
            draft.toggle(id, true);
            assert!(draft.users.is_none());
            assert!(draft.selected.is_empty());
            assert!(draft.request().is_none());
            assert!(!draft.set_visibility(Public));
            assert_eq!(draft.request().is_some(), is_owner);
        }
    }

    #[test]
    fn sharing_multiselect_uses_account_ids_and_drops_recipients_from_public_writes()
     {
        let mut draft = Draft::new(owner(Private));
        assert!(draft.set_visibility(Shared));
        let rows = people();
        let (a, b) = (rows[0].id, rows[1].id);
        draft.toggle(a, true);
        draft.load_users(rows);
        draft.toggle(Uuid::now_v7(), true);
        assert!(draft.request().is_none());
        draft.toggle(a, true);
        draft.toggle(a, true);
        draft.toggle(b, true);
        let change = draft.request().expect("two accounts selected");
        assert_eq!(change.expected_revision, 7);
        assert_eq!(change.visibility, Shared);
        assert_eq!(
            BTreeSet::from_iter(change.shared_user_ids),
            BTreeSet::from([a, b])
        );
        draft.toggle(b, false);
        assert_eq!(
            draft.request().expect("one account").shared_user_ids,
            vec![a]
        );
        draft.set_visibility(Public);
        assert!(draft.users.is_none());
        assert!(
            draft
                .request()
                .expect("visible to all")
                .shared_user_ids
                .is_empty()
        );
        draft.set_visibility(Private);
        assert!(draft.request().is_none());
    }

    #[test]
    fn sharing_reloads_active_accounts_and_can_be_made_private_after_permission_loss()
     {
        let mut rows = people();
        let (a, b) = (rows[0].id, rows[1].id);
        let mut saved = owner(Shared);
        saved.shared_user_ids = vec![b, a];
        let mut draft = Draft::new(saved.clone());
        draft.load_users(rows.clone());
        assert!(draft.request().is_none());
        rows.pop();
        draft.load_users(rows);
        assert_eq!(
            draft
                .request()
                .expect("remove inactive account")
                .shared_user_ids,
            vec![a]
        );
        saved.can_share_with_users = false;
        saved.shared_user_ids.clear();
        let mut draft = Draft::new(saved);
        assert!(draft.request().is_none());
        draft.set_visibility(Private);
        let change = draft.request().expect("return to owner only");
        assert_eq!(change.visibility, Private);
        assert!(change.shared_user_ids.is_empty());
    }
}
