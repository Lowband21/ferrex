//! Couch shell presentation and explicit same-app Desktop editor journeys.
use super::{Destination, UiShellMessage, return_point::NavigationReturnPoint};
use crate::{
    common::{
        focus::SpatialAction,
        messages::{ContentTaskAuthority, DomainMessage, DomainUpdateResult},
    },
    domains::{
        auth::permissions::StatePermissionExt,
        settings::state::SettingsSection,
        ui::{
            channels::{self, ChannelsMessage, authoring::personal},
            collections,
            messages::UiMessage,
            settings_ui::{self, SettingsUiMessage},
            types::ViewState,
            views::{
                library_surface,
                tenfoot::{self, Route},
            },
        },
    },
    state::{InterfaceMode, State},
};
use ferrex_core::{
    api::types::collections::CollectionId,
    player_prelude::{EpisodeID, Media, MediaID, MovieID, SeasonID, SeriesID},
};
use iced::{
    Task,
    widget::{Id, operation::scroll_to, scrollable::AbsoluteOffset},
};
use uuid::Uuid;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EditorTarget {
    Collection(CollectionId),
    Channel(Uuid),
    NewPersonalChannel,
    ChannelSettings(Uuid),
    ChannelSource { channel_id: Uuid, source_id: Uuid },
    RetainedChannelDraft,
    FiniteChannel(Uuid),
    Settings(SettingsSection),
    Libraries,
    Administration,
    Users,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HeaderTarget {
    Home,
    Browse,
    Collections,
    Channels,
    Search,
    Account,
}

impl HeaderTarget {
    pub fn label(self) -> &'static str {
        match self {
            Self::Home => "Home",
            Self::Browse => "Browse",
            Self::Collections => "Collections",
            Self::Channels => "Channels",
            Self::Search => "Search",
            Self::Account => "Account",
        }
    }
    pub fn message(self) -> UiShellMessage {
        match self {
            Self::Home => UiShellMessage::SelectDestination(Destination::Home),
            Self::Browse => {
                UiShellMessage::SelectDestination(Destination::BrowseAll)
            }
            Self::Collections => {
                UiShellMessage::SelectDestination(Destination::Collections)
            }
            Self::Channels => {
                UiShellMessage::SelectDestination(Destination::Channels)
            }
            Self::Search => UiShellMessage::OpenSearchOverlay,
            Self::Account => UiShellMessage::OpenAccount,
        }
    }
}

pub const HEADER_TARGETS: [HeaderTarget; 6] = [
    HeaderTarget::Home,
    HeaderTarget::Browse,
    HeaderTarget::Collections,
    HeaderTarget::Channels,
    HeaderTarget::Search,
    HeaderTarget::Account,
];

#[derive(Debug, Clone)]
pub enum Message {
    Input(SpatialAction),
    WidgetInput {
        action: SpatialAction,
        repeat: bool,
    },
    WindowInput {
        window: iced::window::Id,
        action: SpatialAction,
        repeat: bool,
    },
    GamepadInput {
        window: iced::window::Id,
        generation: u64,
        epoch: Uuid,
        action: SpatialAction,
        repeat: bool,
    },
    NativeInputApplied {
        window: iced::window::Id,
        generation: u64,
        epoch: Uuid,
        scene: String,
        authority: ContentTaskAuthority,
        outcome: super::remote_scope::NativeOutcome,
    },
    DetailControlRevealed {
        media: MediaID,
        key: Id,
        scene: String,
        epoch: Uuid,
        authority: ContentTaskAuthority,
        measurement: crate::common::input_focus::RevealMeasurement,
    },
    FocusHeader,
    FocusContent,
    ActivateHeader(HeaderTarget),
    Access(tenfoot::access::Message),
    SearchKeyboard(super::search_keyboard::Message),
    SettingsScrolled(iced::widget::scrollable::Viewport),
    SettingsLayoutReady {
        key: crate::common::focus::SemanticFocusKey,
        witness: tenfoot::components::measure::LayoutWitness,
    },
    SettingsRevealed {
        key: crate::common::focus::SemanticFocusKey,
        witness: tenfoot::components::measure::LayoutWitness,
        measurement: crate::common::input_focus::RevealMeasurement,
    },
    BrowseLayoutReady {
        key: crate::common::focus::SemanticFocusKey,
        witness: tenfoot::components::measure::LayoutWitness,
    },
    BrowseRevealed {
        key: crate::common::focus::SemanticFocusKey,
        witness: tenfoot::components::measure::LayoutWitness,
        scroll: Id,
        measurement: crate::common::input_focus::RevealMeasurement,
    },
    CollectionsLayoutReady {
        key: crate::common::focus::SemanticFocusKey,
        witness: tenfoot::components::measure::LayoutWitness,
    },
    CollectionsTitleMeasured {
        key: String,
        height: f32,
        witness: tenfoot::components::measure::LayoutWitness,
    },
    CollectionsRevealed {
        key: crate::common::focus::SemanticFocusKey,
        witness: tenfoot::components::measure::LayoutWitness,
        scroll: Id,
        horizontal: bool,
        measurement: crate::common::input_focus::RevealMeasurement,
    },
    PosterMenuLayoutReady {
        poster: crate::infra::shader_widgets::poster::PosterInstanceKey,
        button: crate::domains::ui::menu::MenuButton,
        witness: tenfoot::components::measure::LayoutWitness,
    },
    PosterMenuRevealed {
        poster: crate::infra::shader_widgets::poster::PosterInstanceKey,
        button: crate::domains::ui::menu::MenuButton,
        witness: tenfoot::components::measure::LayoutWitness,
        scroll: Id,
        measurement: crate::common::input_focus::RevealMeasurement,
    },
    SettingsAction {
        scene: String,
        key: crate::common::focus::SemanticFocusKey,
        authority: Option<ContentTaskAuthority>,
    },
    ConfirmSignOut,
    CancelSignOut,
    SignOut,
    DismissNotice,
    RememberRemote {
        scene: String,
        point: RemotePoint,
        authority: Option<ContentTaskAuthority>,
    },
}

#[derive(Debug, Clone, PartialEq)]
pub struct RemotePoint {
    pub focus: Option<Id>,
    pub offsets:
        std::collections::HashMap<Id, iced::widget::scrollable::AbsoluteOffset>,
}

#[derive(Debug, Default)]
pub struct ShellState {
    pub controller_epoch: ControllerEpoch,
    controller_signature: Option<String>,
    pub header_focus: Option<HeaderTarget>,
    pub remembered_header: Option<HeaderTarget>,
    editor: Option<EditorReturn>,
    pub notice: Option<String>,
    pub access: tenfoot::access::StateData,
    pub settings: tenfoot::settings::StateData,
    pub confirm_sign_out: bool,
    pub search_keyboard: super::search_keyboard::StateData,
    last_move: Option<std::time::Instant>,
    pub remote: std::collections::HashMap<String, RemotePoint>,
    remote_order: std::collections::VecDeque<String>,
    remote_authority: Option<(Uuid, String, usize)>,
    detail_returns: Vec<DetailReturn>,
}
#[derive(Debug)]
pub struct ControllerEpoch(pub Uuid);
impl Default for ControllerEpoch {
    fn default() -> Self {
        Self(Uuid::new_v4())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ControllerBinding {
    pub window: iced::window::Id,
    pub generation: u64,
    pub epoch: Uuid,
}

/// No device is opened here; the producer is described only for the active
/// native window. Secondary editors never acquire a controller subscription.
pub fn controller_binding(state: &State) -> Option<ControllerBinding> {
    if !state.interface_mode.is_tenfoot() {
        return None;
    }
    let window = state.windows.focused?;
    let main = state
        .windows
        .get(crate::domains::ui::windows::WindowKind::Main);
    let overlay = state
        .windows
        .get(crate::domains::ui::windows::WindowKind::PlayerOverlay);
    if main != Some(window)
        && !(overlay == Some(window)
            && matches!(tenfoot::route(state), Some(Route::Playback))
            && !state.domains.search.state.presentation.is_open())
    {
        return None;
    }
    if state.is_authenticated
        && !ContentTaskAuthority::capture(state)
            .is_some_and(|a| a.is_current(state))
    {
        return None;
    }
    Some(ControllerBinding {
        window,
        generation: state.focus.input_generation(),
        epoch: state.domains.ui.state.tenfoot_shell.controller_epoch.0,
    })
}

/// Rotate once per structural transition, including A -> B -> A. Draft edits,
/// highlight movement and loading feedback do not restart the held-input gate.
pub fn synchronize_controller(state: &mut State) {
    let binding = controller_binding(state);
    let authority = ContentTaskAuthority::capture(state).map(|a| {
        (
            a.account_id,
            a.server_url,
            a.api_identity,
            a.snapshot.map(|s| {
                (
                    s.server_id,
                    s.policy_revision,
                    s.corpus_revision,
                    s.permitted_library_ids,
                )
            }),
        )
    });
    let signature = format!(
        "{:?}:{:?}:{:?}:{:?}:{}:{}:{:?}",
        binding.map(|b| (b.window, b.generation)),
        tenfoot::route(state),
        super::remote_scope::current_scene(state),
        authority,
        state.domains.ui.state.collection_save.visible,
        state.domains.ui.state.tenfoot_shell.confirm_sign_out,
        state.domains.ui.state.poster_menu_open,
    );
    let shell = &mut state.domains.ui.state.tenfoot_shell;
    if shell.controller_signature.as_ref() != Some(&signature) {
        shell.controller_signature = Some(signature);
        shell.controller_epoch = Default::default();
        shell.last_move = None;
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum DetailScene {
    Movie(MovieID),
    Series(SeriesID),
    Season(SeriesID, SeasonID),
    Episode(EpisodeID),
}

pub(crate) fn detail_scene(view: &ViewState) -> Option<DetailScene> {
    match view {
        ViewState::MovieDetail { movie_id, .. } => {
            Some(DetailScene::Movie(*movie_id))
        }
        ViewState::SeriesDetail { series_id, .. } => {
            Some(DetailScene::Series(*series_id))
        }
        ViewState::SeasonDetail {
            series_id,
            season_id,
            ..
        } => Some(DetailScene::Season(*series_id, *season_id)),
        ViewState::EpisodeDetail { episode_id, .. } => {
            Some(DetailScene::Episode(*episode_id))
        }
        _ => None,
    }
}

/// A nested Detail caller contains only presentation and rejection guards.
#[derive(Debug)]
pub(crate) struct DetailReturn {
    scene: DetailScene,
    depth: usize,
    authority: ContentTaskAuthority,
    presentation: tenfoot::detail::TenFootDetailState,
    native: Option<(String, RemotePoint)>,
}

/// Reuse the existing guarded Detail return for the canonical channel child.
/// Navigation/history remain owned by personal_parent's NavigationReturnPoint.
pub(crate) fn capture_personal_detail_return(
    state: &State,
) -> Option<DetailReturn> {
    if !state.interface_mode.is_tenfoot() {
        return None;
    }
    let scene = detail_scene(&state.domains.ui.state.view)?;
    let media = match scene {
        DetailScene::Movie(id) => MediaID::Movie(id),
        DetailScene::Series(id) => MediaID::Series(id),
        DetailScene::Episode(id) => MediaID::Episode(id),
        DetailScene::Season(_, _) => return None,
    };
    let native_scene = super::remote_scope::detail_scene_key(state, media);
    Some(DetailReturn {
        scene,
        depth: state.domains.ui.state.navigation_history.len(),
        authority: ContentTaskAuthority::capture(state)
            .filter(|a| a.is_current(state))?,
        presentation: state.domains.ui.state.tenfoot_detail.clone(),
        native: state
            .domains
            .ui
            .state
            .tenfoot_shell
            .remote
            .get(&native_scene)
            .cloned()
            .map(|point| (native_scene, point)),
    })
}

pub(crate) fn restore_personal_detail_return(
    state: &mut State,
    saved: DetailReturn,
) -> Task<DomainMessage> {
    if !state.interface_mode.is_tenfoot()
        || Some(saved.scene) != detail_scene(&state.domains.ui.state.view)
        || saved.depth != state.domains.ui.state.navigation_history.len()
        || !saved.authority.is_current(state)
    {
        return Task::none();
    }
    let id = saved.presentation.scrollable_id.clone();
    let y = saved.presentation.scroll_y;
    state.domains.ui.state.tenfoot_detail = saved.presentation;
    // Use the preserved actual native action ID only in a freshly bound return
    // scope. The measured wrapper validates that it is still enabled on layout.
    let native_focus = saved.native.and_then(|(scene, point)| {
        let focus = point.focus.clone();
        drop(update(
            state,
            Message::RememberRemote {
                scene,
                point,
                authority: Some(saved.authority.clone()),
            },
        ));
        focus
    });
    crate::common::input_focus::synchronize(state);
    let scroll = state.windows.get(crate::domains::ui::windows::WindowKind::Main)
        .map(|window| {
            iced::advanced::widget::operate(iced::advanced::widget::operation::scope(
                crate::common::input_focus::scope_id(window, state.focus.input_generation()),
                iced::advanced::widget::operation::scrollable::scroll_to::<()>(
                    id,
                    iced::advanced::widget::operation::scrollable::AbsoluteOffset { x: None, y: Some(y) },
                ),
            )).map(|()| DomainMessage::NoOp)
        }).unwrap_or_else(Task::none);
    Task::batch([
        scroll,
        native_focus
            .map(crate::common::input_focus::main)
            .unwrap_or_else(Task::none),
    ])
}

pub(crate) fn capture_detail_navigation(
    state: &State,
    message: &UiShellMessage,
) -> Option<DetailReturn> {
    if !state.interface_mode.is_tenfoot()
        || !matches!(
            message,
            UiShellMessage::ViewMovieDetails(_)
                | UiShellMessage::ViewTvShow(_)
                | UiShellMessage::ViewSeason(_, _)
                | UiShellMessage::ViewEpisode(_)
                | UiShellMessage::ViewCollection(_)
                | UiShellMessage::OpenAccount
        )
    {
        return None;
    }
    Some(DetailReturn {
        scene: detail_scene(&state.domains.ui.state.view)?,
        depth: state.domains.ui.state.navigation_history.len(),
        authority: ContentTaskAuthority::capture(state)
            .filter(|a| a.is_current(state))?,
        presentation: state.domains.ui.state.tenfoot_detail.clone(),
        native: None,
    })
}

pub(crate) fn complete_detail_navigation(
    state: &mut State,
    previous: Option<DetailScene>,
    caller: Option<DetailReturn>,
    back: bool,
) -> Task<DomainMessage> {
    if !state.interface_mode.is_tenfoot() {
        return Task::none();
    }
    let current = detail_scene(&state.domains.ui.state.view);
    if current == previous {
        return Task::none();
    }
    let depth = state.domains.ui.state.navigation_history.len();
    if back {
        let saved = state
            .domains
            .ui
            .state
            .tenfoot_shell
            .detail_returns
            .iter()
            .rposition(|saved| {
                saved.depth == depth && Some(saved.scene) == current
            })
            .map(|index| {
                state
                    .domains
                    .ui
                    .state
                    .tenfoot_shell
                    .detail_returns
                    .remove(index)
            });
        state
            .domains
            .ui
            .state
            .tenfoot_shell
            .detail_returns
            .retain(|saved| saved.depth < depth);
        if let Some(saved) =
            saved.filter(|saved| saved.authority.is_current(state))
        {
            let id = saved.presentation.scrollable_id.clone();
            let y = saved.presentation.scroll_y;
            state.domains.ui.state.tenfoot_detail = saved.presentation;
            return scroll_to(id, AbsoluteOffset { x: 0.0, y });
        }
    } else if let Some(caller) = caller
        && depth > caller.depth
    {
        let frames = &mut state.domains.ui.state.tenfoot_shell.detail_returns;
        frames.retain(|saved| saved.depth < caller.depth);
        if frames.len() >= 64 {
            frames.remove(0);
        }
        frames.push(caller);
    }
    if current.is_some() {
        state.domains.ui.state.tenfoot_detail = Default::default();
        return scroll_to(
            state.domains.ui.state.tenfoot_detail.scrollable_id.clone(),
            AbsoluteOffset { x: 0.0, y: 0.0 },
        );
    } else if depth == 0 {
        state.domains.ui.state.tenfoot_shell.detail_returns.clear();
    }
    Task::none()
}

#[derive(Debug)]
struct EditorReturn {
    target: EditorTarget,
    authority: ContentTaskAuthority,
    navigation: NavigationReturnPoint,
    viewport: Option<(Id, f32)>,
    header_focus: Option<HeaderTarget>,
    library: super::return_point::LibraryPresentationReturn,
    personal: Option<personal::EditorPresentationReturn>,
    search: Option<(u64, crate::domains::search::types::SearchPresentation)>,
}

pub fn editor_active(state: &State) -> bool {
    state.domains.ui.state.tenfoot_shell.editor.is_some()
}

pub fn editor_target(state: &State) -> Option<EditorTarget> {
    state
        .domains
        .ui
        .state
        .tenfoot_shell
        .editor
        .as_ref()
        .map(|saved| saved.target)
}

fn same_session(authority: &ContentTaskAuthority, state: &State) -> bool {
    ContentTaskAuthority::capture(state).is_some_and(|current| {
        authority.account_id == current.account_id
            && authority.server_url == current.server_url
            && authority.api_identity == current.api_identity
            && match (&authority.snapshot, &current.snapshot) {
                (Some(old), Some(current)) => {
                    old.server_id == current.server_id
                        && current.is_current_at(chrono::Utc::now())
                }
                (None, None) => true,
                _ => false,
            }
    })
}

pub fn editor_available(state: &State, target: EditorTarget) -> bool {
    if editor_blocked_reason(state, target).is_some() {
        return false;
    }
    if ContentTaskAuthority::capture(state)
        .filter(|a| a.is_current(state))
        .is_none()
    {
        return false;
    }
    let personal = &state.domains.ui.state.channels.personal;
    let personal_channel = |id| {
        personal.limits.is_some()
            && personal
                .channels
                .iter()
                .any(|row| row.id == id && row.personal && !row.archived)
    };
    match target {
        EditorTarget::Collection(id) => collections::collections_tab(state)
            .and_then(|tab| tab.summary(id))
            .is_some_and(|summary| {
                collections::can_edit_collection(state, summary)
            }),
        EditorTarget::Channel(id) => {
            personal_channel(id) || finite_available(state, id)
        }
        EditorTarget::ChannelSettings(id) => personal_channel(id),
        EditorTarget::ChannelSource {
            channel_id,
            source_id,
        } => {
            personal_channel(channel_id)
                && personal.boards.get(&channel_id).is_some_and(|board| {
                    board.sources.iter().any(|source| source.id == source_id)
                })
        }
        EditorTarget::NewPersonalChannel => {
            personal.limits.is_some() && personal.draft.is_none()
        }
        EditorTarget::RetainedChannelDraft => {
            personal.limits.is_some() && personal.draft.is_some()
        }
        EditorTarget::FiniteChannel(id) => finite_available(state, id),
        EditorTarget::Settings(section) => match section {
            SettingsSection::Libraries => {
                state.permission_checker().can_view_library_settings()
            }
            SettingsSection::Users => {
                state.permission_checker().can_view_users()
            }
            SettingsSection::Server => {
                state.permission_checker().can_access_server_settings()
            }
            _ => true,
        },
        EditorTarget::Libraries => {
            state.permission_checker().can_view_library_settings()
        }
        EditorTarget::Administration => {
            state.permission_checker().can_view_admin_dashboard()
        }
        EditorTarget::Users => state.permission_checker().can_view_users(),
    }
}

/// Canonical drafts survive mode return. Only an explicit owner Save/Cancel
/// settles one; presentation must not replace it by entering another channel.
pub fn editor_blocked_reason(
    state: &State,
    target: EditorTarget,
) -> Option<&'static str> {
    let draft = state.domains.ui.state.channels.personal.draft.as_ref()?;
    let channel = match target {
        EditorTarget::Channel(id) if !finite_available(state, id) => Some(id),
        EditorTarget::ChannelSettings(id) => Some(id),
        EditorTarget::ChannelSource { channel_id, .. } => Some(channel_id),
        EditorTarget::NewPersonalChannel => {
            return Some("A channel draft is open in Desktop mode.");
        }
        _ => None,
    };
    channel
        .filter(|id| draft.editing.map(|(editing, _)| editing) != Some(*id))
        .map(|_| "A channel draft is open in Desktop mode.")
}

fn finite_available(state: &State, id: Uuid) -> bool {
    state.domains.ui.state.channels.available
        && state
            .domains
            .ui
            .state
            .channels
            .definitions
            .iter()
            .any(|channel| channel.id == id)
}

fn viewport(state: &State) -> Option<(Id, f32)> {
    let ui = &state.domains.ui.state;
    match tenfoot::route(state) {
        Some(Route::Home) => Some((
            ui.tenfoot_home.scrollable_id.clone(),
            ui.tenfoot_home.scroll_y,
        )),
        Some(Route::Detail) => Some((
            ui.tenfoot_detail.scrollable_id.clone(),
            ui.tenfoot_detail.scroll_y,
        )),
        Some(Route::Settings | Route::Management(_)) => Some((
            ui.tenfoot_shell.settings.scrollable_id.clone(),
            ui.tenfoot_shell.settings.scroll_y,
        )),
        _ => library_surface::current_surface(state)
            .and_then(|id| library_surface::retained(state).surfaces.get(&id))
            .map(|surface| (surface.scroll_id.clone(), surface.scroll_y)),
    }
}

pub fn enter_editor(
    state: &mut State,
    target: EditorTarget,
) -> DomainUpdateResult {
    if !state.interface_mode.is_tenfoot() || editor_active(state) {
        return DomainUpdateResult::task(Task::none());
    }
    if !editor_available(state, target) {
        state.domains.ui.state.tenfoot_shell.notice = Some(
            editor_blocked_reason(state, target)
                .unwrap_or("Editor unavailable.")
                .into(),
        );
        return DomainUpdateResult::task(Task::none());
    }
    let authority = ContentTaskAuthority::capture(state).unwrap();
    let search = state.domains.search.state.presentation.is_open().then(|| {
        (
            state.domains.search.state.generation,
            state.domains.search.state.presentation,
        )
    });
    state.domains.ui.state.tenfoot_shell.editor = Some(EditorReturn {
        target,
        authority,
        navigation: NavigationReturnPoint::capture(
            &state.domains.ui.state,
            &state.tab_manager,
        ),
        viewport: viewport(state),
        library: super::return_point::LibraryPresentationReturn::capture(state),
        header_focus: state.domains.ui.state.tenfoot_shell.header_focus,
        personal: matches!(state.domains.ui.state.view, ViewState::Channels)
            .then(|| {
                state
                    .domains
                    .ui
                    .state
                    .channels
                    .personal
                    .editor_presentation_return()
            })
            .flatten(),
        search,
    });
    let suspend = if search.is_some() {
        crate::domains::ui::search_surface::suspend_for_child(state)
    } else {
        Task::none()
    };
    state.interface_mode = InterfaceMode::Desktop;
    state.domains.ui.state.tenfoot_shell.notice = None;
    let mut result = match target {
        EditorTarget::Collection(id) => {
            state.domains.ui.state.scope = super::Scope::Collections;
            state.domains.ui.state.current_library_id = None;
            state
                .tab_manager
                .set_active_tab(crate::domains::ui::tabs::TabId::Collections);
            state.domains.ui.state.view =
                ViewState::CollectionDetail { collection_id: id };
            collections::update_collections_ui(
                state,
                collections::CollectionsMessage::LoadEditSnapshot(id),
            )
        }
        EditorTarget::Channel(id) if finite_available(state, id) => {
            enter_finite(state, id)
        }
        EditorTarget::FiniteChannel(id) => enter_finite(state, id),
        EditorTarget::Channel(id) => {
            state.domains.ui.state.view = ViewState::Channels;
            channels::update(
                state,
                ChannelsMessage::Personal(personal::Message::Edit(id)),
            )
        }
        EditorTarget::ChannelSettings(id) => {
            state.domains.ui.state.view = ViewState::Channels;
            let mut result = channels::update(
                state,
                ChannelsMessage::Personal(personal::Message::Edit(id)),
            );
            let settings = channels::update(
                state,
                ChannelsMessage::Personal(personal::Message::OpenTurnSettings),
            );
            result.task = Task::batch([result.task, settings.task]);
            result
        }
        EditorTarget::ChannelSource {
            channel_id,
            source_id,
        } => {
            state.domains.ui.state.view = ViewState::Channels;
            channels::update(
                state,
                ChannelsMessage::Personal(personal::Message::EditSource {
                    channel_id,
                    source_id,
                }),
            )
        }
        EditorTarget::NewPersonalChannel => {
            state.domains.ui.state.view = ViewState::Channels;
            channels::update(
                state,
                ChannelsMessage::Personal(personal::Message::New),
            )
        }
        EditorTarget::RetainedChannelDraft => {
            state.domains.ui.state.view = ViewState::Channels;
            let personal = &mut state.domains.ui.state.channels.personal;
            if let (Some(draft), Some(mut presentation)) =
                (personal.draft.as_ref(), personal.presentation_return())
            {
                if !matches!(
                    presentation.token.presentation.route,
                    personal::model::Route::Sources(_)
                        | personal::model::Route::Picker(_)
                        | personal::model::Route::SourceSettings(_, _)
                        | personal::model::Route::TurnSettings(_)
                ) {
                    presentation.token.presentation.route =
                        personal::model::Route::Sources(draft.id);
                    presentation.token.presentation.focus =
                        Some(personal::model::FocusKey::Name(draft.id));
                    personal.restore_presentation(&presentation);
                }
            }
            DomainUpdateResult::task(Task::none())
        }
        EditorTarget::Settings(section) => {
            state.domains.ui.state.view = ViewState::UserSettings;
            settings_ui::update_settings_ui(
                state,
                SettingsUiMessage::NavigateToSection(section),
            )
        }
        EditorTarget::Libraries => settings_ui::update_settings_ui(
            state,
            SettingsUiMessage::ShowLibraryManagement,
        ),
        EditorTarget::Administration => settings_ui::update_settings_ui(
            state,
            SettingsUiMessage::ShowAdminDashboard,
        ),
        EditorTarget::Users => settings_ui::update_settings_ui(
            state,
            SettingsUiMessage::ShowUserManagement,
        ),
    };
    result.task = Task::batch([suspend, result.task]);
    result
}

fn enter_finite(state: &mut State, id: Uuid) -> DomainUpdateResult {
    state.domains.ui.state.view = ViewState::Channels;
    // The existing draft/pending command stays with its controller.
    if state.domains.ui.state.channels.selected != Some(id) {
        let _ = channels::update(state, ChannelsMessage::Select(id));
    }
    if state
        .domains
        .ui
        .state
        .channels
        .draft
        .as_ref()
        .is_some_and(|draft| {
            draft.editing.is_some_and(|(editing, _)| editing == id)
        })
    {
        DomainUpdateResult::task(Task::none())
    } else {
        channels::update(state, ChannelsMessage::Edit)
    }
}

pub fn return_from_editor(state: &mut State) -> DomainUpdateResult {
    let Some(saved) = state.domains.ui.state.tenfoot_shell.editor.take() else {
        return DomainUpdateResult::task(Task::none());
    };
    state.interface_mode = InterfaceMode::TenFoot;
    if !same_session(&saved.authority, state) {
        // New authority must never receive the previous account's caller.
        state.domains.ui.state.tenfoot_shell.header_focus = None;
        state.domains.ui.state.tenfoot_shell.notice =
            Some("Account or server changed.".into());
        return super::destinations::select(state, Destination::Home);
    }
    let replaced_search = saved
        .search
        .filter(|(generation, _)| {
            *generation != state.domains.search.state.generation
        })
        .map(|_| match state.domains.ui.state.view.clone() {
            ViewState::Search(route) => ViewState::Search(route),
            _ => ViewState::Search(
                crate::domains::ui::search_sessions::Route::Entry(
                    state.domains.ui.state.search_sessions.active,
                ),
            ),
        });
    saved
        .navigation
        .clone()
        .restore(&mut state.domains.ui.state, &mut state.tab_manager);
    if let Some(current) = replaced_search {
        state.domains.ui.state.view = current;
        state.domains.search.state.presentation =
            crate::domains::search::types::SearchPresentation::Page;
    }
    state.domains.ui.state.tenfoot_shell.header_focus = saved.header_focus;
    let mut tasks = Vec::new();
    if let Some(personal) = saved.personal.as_ref() {
        let current = &mut state.domains.ui.state.channels.personal;
        let mut presentation = personal.clone();
        if let personal::model::Route::Board(id) =
            presentation.caller.token.presentation.route
            && !current
                .channels
                .iter()
                .any(|row| row.id == id && !row.archived)
        {
            presentation.caller.token.presentation.route =
                personal::model::Route::Directory;
            presentation.caller.token.presentation.selected_source = None;
            presentation.caller.token.presentation.selected_item = None;
            presentation.caller.token.presentation.focus = Some(
                current
                    .channels
                    .iter()
                    .find(|row| !row.archived)
                    .map(|row| personal::model::FocusKey::Channel(row.id))
                    .unwrap_or(personal::model::FocusKey::NewChannel),
            );
            state.domains.ui.state.tenfoot_shell.notice =
                Some("Channel unavailable.".into());
        }
        current.restore_editor_presentation(&presentation);
    }
    if let Some((generation, presentation)) = saved.search
        && generation == state.domains.search.state.generation
    {
        state.domains.search.state.presentation = presentation;
        tasks.push(crate::domains::ui::search_surface::resume_current(state));
    }
    if !saved.navigation_is_available(state) {
        let destination = match state.domains.ui.state.view {
            ViewState::CollectionDetail { .. } => Destination::Collections,
            ViewState::Channels => Destination::Channels,
            _ => match state.domains.ui.state.scope {
                super::Scope::Collections => Destination::Collections,
                super::Scope::Home => Destination::Home,
                _ => super::destinations::browse_destination(state)
                    .unwrap_or(Destination::Home),
            },
        };
        state.domains.ui.state.tenfoot_shell.notice =
            Some("Your previous selection is no longer available.".into());
        return super::destinations::select(state, destination);
    }
    if let Some((id, y)) = saved.viewport {
        tasks.push(scroll_to(id, AbsoluteOffset { x: 0.0, y }));
    }
    tasks.push(saved.library.restore(state));
    tasks.push(library_surface::restore_scroll(state));
    DomainUpdateResult::task(Task::batch(tasks))
}

impl EditorReturn {
    fn navigation_is_available(&self, state: &State) -> bool {
        if matches!(state.domains.ui.state.view, ViewState::Search(_)) {
            return true;
        }
        if state.domains.ui.state.scope.lib_id().is_some_and(|id| {
            !super::destinations::browse_libraries(state)
                .any(|library| library.id == id)
        }) {
            return false;
        }
        // Known metadata can establish a denied library. Absent local metadata
        // remains the current controller's loading/error state, not proof that
        // the server removed or denied the title.
        let media = match state.domains.ui.state.view {
            ViewState::MovieDetail { movie_id, .. } => {
                state.domains.ui.state.repo_accessor.get(&movie_id).ok()
            }
            ViewState::SeriesDetail { series_id, .. } => {
                state.domains.ui.state.repo_accessor.get(&series_id).ok()
            }
            ViewState::SeasonDetail { season_id, .. } => {
                state.domains.ui.state.repo_accessor.get(&season_id).ok()
            }
            ViewState::EpisodeDetail { episode_id, .. } => {
                state.domains.ui.state.repo_accessor.get(&episode_id).ok()
            }
            _ => None,
        };
        if let Some(media) = media {
            use ferrex_core::player_prelude::Media;
            let library = match media {
                Media::Movie(value) => value.library_id,
                Media::Series(value) => value.library_id,
                Media::Season(value) => value.library_id,
                Media::Episode(value) => value.library_id,
            };
            if ContentTaskAuthority::capture(state)
                .and_then(|a| a.snapshot)
                .is_some_and(|grant| {
                    !grant.permitted_library_ids.contains(&library)
                })
            {
                return false;
            }
        }
        match state.domains.ui.state.view {
            ViewState::Library => {
                state.domains.ui.state.scope.lib_id().is_none_or(|id| {
                    super::destinations::browse_libraries(state)
                        .any(|library| library.id == id)
                })
            }
            // A missing summary can be loading, a partial page or a failed
            // read. It cannot establish that this known caller was removed.
            ViewState::CollectionDetail { .. } => true,
            ViewState::LibraryManagement => {
                state.permission_checker().can_view_library_settings()
            }
            ViewState::AdminDashboard => {
                state.permission_checker().can_view_admin_dashboard()
            }
            ViewState::AdminUsers => {
                state.permission_checker().can_view_users()
            }
            _ => true,
        }
    }
}

pub fn update(state: &mut State, message: Message) -> DomainUpdateResult {
    use crate::common::focus::SpatialDirection;
    if let Message::RememberRemote {
        scene,
        point,
        authority,
    } = &message
    {
        if authority
            .as_ref()
            .is_some_and(|authority| authority.is_current(state))
        {
            let shell = &mut state.domains.ui.state.tenfoot_shell;
            if !shell.remote.contains_key(scene) {
                shell.remote_order.push_back(scene.clone());
                if shell.remote_order.len() > 128
                    && let Some(old) = shell.remote_order.pop_front()
                {
                    shell.remote.remove(&old);
                }
            }
            shell.remote.insert(scene.clone(), point.clone());
        }
        return DomainUpdateResult::task(Task::none());
    }
    if !state.interface_mode.is_tenfoot() {
        return DomainUpdateResult::task(Task::none());
    }
    match message {
        Message::GamepadInput {
            window,
            generation,
            epoch,
            action,
            repeat,
        } => {
            if controller_binding(state)
                != Some(ControllerBinding {
                    window,
                    generation,
                    epoch,
                })
            {
                return DomainUpdateResult::task(Task::none());
            }
            let main = state
                .windows
                .get(crate::domains::ui::windows::WindowKind::Main)
                == Some(window);
            let overlay =
                matches!(tenfoot::route(state), Some(Route::Playback))
                    && !state.domains.search.state.presentation.is_open()
                    && state.windows.get(
                        crate::domains::ui::windows::WindowKind::PlayerOverlay,
                    ) == Some(window);
            if !main && !overlay {
                return DomainUpdateResult::task(Task::none());
            }
            return update(state, Message::WidgetInput { action, repeat });
        }
        Message::NativeInputApplied {
            window,
            generation,
            epoch,
            scene,
            authority,
            outcome,
        } => {
            if state
                .windows
                .get(crate::domains::ui::windows::WindowKind::Main)
                != Some(window)
                || state.windows.focused != Some(window)
                || generation != state.focus.input_generation()
                || epoch
                    != state.domains.ui.state.tenfoot_shell.controller_epoch.0
                || super::remote_scope::current_scene(state).as_ref()
                    != Some(&scene)
                || !authority.is_current(state)
                || outcome.detail.is_some_and(|(media, require_active)| {
                    current_detail_context(state) != Some(media)
                        || tenfoot::detail::channel_controls_target(state)
                            != Some(media)
                        || (require_active
                            && !tenfoot::detail::channel_controls_active(
                                state, media,
                            ))
                })
            {
                return DomainUpdateResult::task(Task::none());
            }
            if outcome.detail.is_some() {
                // Preserve the same measured native point synchronously before
                // the outer-viewport measurement. No second focus cache.
                for message in &outcome.messages {
                    if let DomainMessage::Ui(UiMessage::Shell(
                        UiShellMessage::TenFoot(Message::RememberRemote {
                            scene,
                            point,
                            authority,
                        }),
                    )) = message
                    {
                        drop(update(
                            state,
                            Message::RememberRemote {
                                scene: scene.clone(),
                                point: point.clone(),
                                authority: authority.clone(),
                            },
                        ));
                    }
                }
            }
            let reveal = outcome
                .detail
                .zip(outcome.reveal)
                .map(|((media, _), key)| {
                    let scroll = state
                        .domains
                        .ui
                        .state
                        .tenfoot_detail
                        .scrollable_id
                        .clone();
                    crate::common::input_focus::measure_reveal(
                        state,
                        key.clone(),
                        scroll,
                    )
                    .map(move |measurement| {
                        DomainMessage::Ui(
                            UiShellMessage::TenFoot(
                                Message::DetailControlRevealed {
                                    media,
                                    key: key.clone(),
                                    scene: scene.clone(),
                                    epoch,
                                    authority: authority.clone(),
                                    measurement,
                                },
                            )
                            .into(),
                        )
                    })
                })
                .unwrap_or_else(Task::none);
            return DomainUpdateResult::task(Task::batch([
                Task::batch(outcome.messages.into_iter().map(Task::done)),
                reveal,
            ]));
        }
        Message::DetailControlRevealed {
            media,
            key,
            scene,
            epoch,
            authority,
            measurement,
        } => {
            if measurement.is_current(state)
                && state.windows.focused
                    == state
                        .windows
                        .get(crate::domains::ui::windows::WindowKind::Main)
                && epoch
                    == state.domains.ui.state.tenfoot_shell.controller_epoch.0
                && authority.is_current(state)
                && current_detail_context(state) == Some(media)
                && tenfoot::detail::channel_controls_active(state, media)
                && super::remote_scope::current_scene(state).as_ref()
                    == Some(&scene)
                && state
                    .domains
                    .ui
                    .state
                    .tenfoot_shell
                    .remote
                    .get(&scene)
                    .and_then(|point| point.focus.as_ref())
                    == Some(&key)
            {
                let detail = &mut state.domains.ui.state.tenfoot_detail;
                detail.scroll_y = measurement.y;
                detail.viewport_height = measurement.viewport_height;
                let id = detail.scrollable_id.clone();
                return DomainUpdateResult::task(measurement.apply(state, id));
            }
        }
        Message::RememberRemote { .. } => {
            unreachable!("presentation receipt handled before mode transition")
        }
        Message::WindowInput {
            window,
            action,
            repeat,
        } => {
            if state
                .windows
                .get(crate::domains::ui::windows::WindowKind::Main)
                != Some(window)
            {
                return DomainUpdateResult::task(Task::none());
            }
            return update(state, Message::WidgetInput { action, repeat });
        }
        Message::WidgetInput { action, repeat } => {
            if !crate::common::controller_input::admit_repeat(
                action,
                repeat,
                &mut state.domains.ui.state.tenfoot_shell.last_move,
                std::time::Instant::now(),
            ) {
                return DomainUpdateResult::task(Task::none());
            }
            return update(state, Message::Input(action));
        }
        Message::Access(message) => {
            return tenfoot::access::update(state, message);
        }
        Message::SettingsScrolled(viewport) => {
            let retained = &mut state.domains.ui.state.tenfoot_shell.settings;
            retained.scroll_y = viewport.absolute_offset().y;
            retained.viewport_height = viewport.bounds().height;
        }
        Message::SettingsLayoutReady { key, witness } => {
            return tenfoot::settings::layout_ready(state, key, witness);
        }
        Message::BrowseLayoutReady { key, witness } => {
            return tenfoot::browse::layout_ready(state, key, witness);
        }
        Message::CollectionsLayoutReady { key, witness } => {
            return tenfoot::collections::layout_ready(state, key, witness);
        }
        Message::CollectionsTitleMeasured {
            key,
            height,
            witness,
        } => {
            return tenfoot::collections::title_measured(
                state, key, height, witness,
            );
        }
        Message::CollectionsRevealed {
            key,
            witness,
            scroll,
            horizontal,
            measurement,
        } => {
            return tenfoot::collections::revealed(
                state,
                key,
                witness,
                scroll,
                horizontal,
                measurement,
            );
        }
        Message::PosterMenuLayoutReady {
            poster,
            button,
            witness,
        } => {
            return tenfoot::components::poster_reveal::layout_ready(
                state, poster, button, witness,
            );
        }
        Message::PosterMenuRevealed {
            poster,
            button,
            witness,
            scroll,
            measurement,
        } => {
            return tenfoot::components::poster_reveal::revealed(
                state,
                poster,
                button,
                witness,
                scroll,
                measurement,
            );
        }
        Message::BrowseRevealed {
            key,
            witness,
            scroll,
            measurement,
        } => {
            return tenfoot::browse::revealed(
                state,
                key,
                witness,
                scroll,
                measurement,
            );
        }
        Message::SettingsRevealed {
            key,
            witness,
            measurement,
        } => {
            if witness.is_current(state)
                && measurement.is_current(state)
                && matches!(
                    tenfoot::route(state),
                    Some(Route::Settings | Route::Management(_))
                )
                && state.domains.ui.state.tenfoot_shell.header_focus.is_none()
                && !state.domains.ui.state.tenfoot_shell.confirm_sign_out
                && state
                    .domains
                    .ui
                    .state
                    .tenfoot_shell
                    .settings
                    .focus
                    .focused()
                    == Some(&key)
            {
                let retained =
                    &mut state.domains.ui.state.tenfoot_shell.settings;
                retained.scroll_y = measurement.y;
                retained.viewport_height = measurement.viewport_height;
                let id = retained.scrollable_id.clone();
                return DomainUpdateResult::task(measurement.apply(state, id));
            }
        }
        Message::SettingsAction {
            scene,
            key,
            authority,
        } => {
            return tenfoot::settings::activate(
                state,
                &scene,
                &key,
                authority.as_ref(),
            );
        }
        Message::ConfirmSignOut => {
            use crate::common::focus::{
                FocusRect, SemanticFocusKey, SpatialFocusable,
            };
            state.domains.ui.state.tenfoot_shell.confirm_sign_out = true;
            state
                .domains
                .ui
                .state
                .tenfoot_shell
                .settings
                .focus
                .push_modal(
                    "sign-out",
                    vec![
                        SpatialFocusable::new(
                            SemanticFocusKey::new(
                                "confirmation",
                                "cancel",
                                "activate",
                            ),
                            FocusRect::new(0.0, 0.0, 200.0, 80.0),
                        ),
                        SpatialFocusable::new(
                            SemanticFocusKey::new(
                                "confirmation",
                                "sign-out",
                                "activate",
                            ),
                            FocusRect::new(240.0, 0.0, 200.0, 80.0),
                        ),
                    ],
                );
        }
        Message::CancelSignOut => {
            state.domains.ui.state.tenfoot_shell.confirm_sign_out = false;
            state
                .domains
                .ui
                .state
                .tenfoot_shell
                .settings
                .focus
                .pop_modal();
        }
        Message::SignOut => {
            if !state.domains.ui.state.tenfoot_shell.confirm_sign_out {
                return DomainUpdateResult::task(Task::none());
            }
            state.domains.ui.state.tenfoot_shell.confirm_sign_out = false;
            state
                .domains
                .ui
                .state
                .tenfoot_shell
                .settings
                .focus
                .pop_modal();
            return DomainUpdateResult::task(Task::done(DomainMessage::Auth(
                crate::domains::auth::messages::AuthMessage::Logout,
            )));
        }
        Message::SearchKeyboard(message) => {
            return super::search_keyboard::update(state, message);
        }
        Message::DismissNotice => {
            state.domains.ui.state.tenfoot_shell.notice = None
        }
        Message::FocusHeader => {
            state.domains.ui.state.tenfoot_shell.header_focus = Some(
                state
                    .domains
                    .ui
                    .state
                    .tenfoot_shell
                    .remembered_header
                    .unwrap_or(HeaderTarget::Home),
            );
        }
        Message::FocusContent => {
            state.domains.ui.state.tenfoot_shell.header_focus = None;
            return DomainUpdateResult::task(tenfoot::prepare_library(state));
        }
        Message::ActivateHeader(target) => {
            state.domains.ui.state.tenfoot_shell.remembered_header =
                Some(target);
            state.domains.ui.state.tenfoot_shell.header_focus = None;
            return super::update_shell_ui(state, target.message());
        }
        Message::Input(action) => {
            if !state.is_authenticated || tenfoot::access::server_editing(state)
            {
                return tenfoot::access::update(
                    state,
                    tenfoot::access::Message::Input(action),
                );
            }
            if let Some(result) =
                super::remote_scope::browse_save_input(state, action)
            {
                return result;
            }
            if state.domains.ui.state.collection_save.visible {
                return super::super::collection_save::spatial_message(action)
                    .map(|message| {
                        super::super::collection_save::update(state, message)
                    })
                    .unwrap_or_else(|| DomainUpdateResult::task(Task::none()));
            }
            if state.domains.ui.state.tenfoot_shell.confirm_sign_out {
                return sign_out_input(state, action);
            }
            if state.domains.search.state.tenfoot_keyboard.is_open()
                && let Some(result) = super::remote_scope::input(state, action)
            {
                return result;
            }
            if let Some(result) = super::search_keyboard::input(state, action) {
                return result;
            }
            if state.domains.search.state.presentation.is_open()
                && action == SpatialAction::Back
            {
                return super::update_shell_ui(
                    state,
                    UiShellMessage::NavigateBack,
                );
            }
            if matches!(tenfoot::route(state), Some(Route::Playback)) {
                return tenfoot::player_overlay::input(state, action);
            }
            if let Some(target) =
                state.domains.ui.state.tenfoot_shell.header_focus
            {
                let header_index = HEADER_TARGETS
                    .iter()
                    .position(|item| *item == target)
                    .unwrap_or(0);
                match action {
                    SpatialAction::Move(SpatialDirection::Down)
                        if tenfoot::header_wraps(state) && header_index < 3 =>
                    {
                        state.domains.ui.state.tenfoot_shell.header_focus =
                            Some(HEADER_TARGETS[header_index + 3]);
                    }
                    SpatialAction::Move(SpatialDirection::Up)
                        if tenfoot::header_wraps(state)
                            && header_index >= 3 =>
                    {
                        state.domains.ui.state.tenfoot_shell.header_focus =
                            Some(HEADER_TARGETS[header_index - 3]);
                    }
                    SpatialAction::Move(
                        SpatialDirection::Left | SpatialDirection::Right,
                    ) => {
                        let index = HEADER_TARGETS
                            .iter()
                            .position(|item| *item == target)
                            .unwrap_or(0);
                        let index = if action
                            == SpatialAction::Move(SpatialDirection::Left)
                        {
                            index.saturating_sub(1)
                        } else {
                            (index + 1).min(HEADER_TARGETS.len() - 1)
                        };
                        state.domains.ui.state.tenfoot_shell.header_focus =
                            Some(HEADER_TARGETS[index]);
                    }
                    SpatialAction::Activate => {
                        return update(state, Message::ActivateHeader(target));
                    }
                    SpatialAction::Back
                    | SpatialAction::Move(SpatialDirection::Down) => {
                        return update(state, Message::FocusContent);
                    }
                    SpatialAction::Search => {
                        return super::update_shell_ui(
                            state,
                            UiShellMessage::OpenSearchOverlay,
                        );
                    }
                    _ => {}
                }
            } else {
                return content_input(state, action);
            }
        }
    }
    DomainUpdateResult::task(Task::none())
}

/// Existing leaf reducers remain usable while new leaves are composed.
pub fn content_input(
    state: &mut State,
    action: SpatialAction,
) -> DomainUpdateResult {
    use crate::common::focus::SpatialDirection;
    use tenfoot::{
        detail::{TenFootDetailMessage as D, update_tenfoot_detail},
        home::{TenFootHomeMessage as H, update_tenfoot_home},
    };
    if action == SpatialAction::Search {
        return super::update_shell_ui(
            state,
            UiShellMessage::OpenSearchOverlay,
        );
    }
    if let Some(result) = super::remote_scope::input(state, action) {
        return result;
    }
    match tenfoot::route(state) {
        Some(Route::Home) => {
            if matches!(action, SpatialAction::Move(_)) {
                super::super::home_rows::runtime::channels::cancel_return_focus(
                    state,
                );
            }
            let boundary = matches!(action,SpatialAction::Move(direction) if tenfoot::home::at_header_boundary(state,direction));
            let mut result = update_tenfoot_home(
                state,
                match action {
                    SpatialAction::Move(direction) => H::Move(direction),
                    SpatialAction::Activate => H::ActivateFocused,
                    SpatialAction::Back => H::Back,
                    SpatialAction::Menu => H::OpenFocusedMenu,
                    SpatialAction::Search => H::Search,
                },
            );
            if boundary && state.domains.ui.state.poster_menu_open.is_none() {
                let _ = update(state, Message::FocusHeader);
            }
            result.task = Task::batch([result.task,
                super::super::home_rows::runtime::channels::release_moved_native_focus(state)]);
            result
        }
        Some(Route::Detail) => {
            if let SpatialAction::Move(direction) = action {
                // One detail build and plan solve serve both the header
                // boundary check and the move; neither reads state the other
                // changes before the move runs.
                let frame = tenfoot::detail::TenFootDetailFrame::new(state);
                if tenfoot::detail::at_header_boundary_with(
                    state, &frame, direction,
                ) {
                    return update(state, Message::FocusHeader);
                }
                return tenfoot::detail::move_tenfoot_detail_focus(
                    state, frame, direction,
                );
            }
            update_tenfoot_detail(
                state,
                match action {
                    SpatialAction::Move(direction) => D::Move(direction),
                    SpatialAction::Activate => D::ActivateFocused,
                    SpatialAction::Back => D::Back,
                    _ => return DomainUpdateResult::task(Task::none()),
                },
            )
        }
        Some(Route::Playback) => tenfoot::player_overlay::input(state, action),
        Some(Route::Settings | Route::Management(_)) => {
            tenfoot::settings::input(state, action)
        }
        Some(Route::Browse(_)) => tenfoot::browse::input(state, action),
        Some(Route::Collections | Route::Collection(_)) => {
            tenfoot::collections::input(state, action)
        }
        Some(Route::Channels)
            if action == SpatialAction::Back
                && !state.domains.ui.state.channels.personal_finite =>
        {
            if state.domains.ui.state.channels.personal.presentation.route
                == personal::model::Route::Directory
            {
                return super::update_shell_ui(
                    state,
                    UiShellMessage::NavigateBack,
                );
            }
            channels::update(
                state,
                ChannelsMessage::Personal(personal::Message::Back),
            )
        }
        Some(Route::Channels) if action == SpatialAction::Back => {
            channels::update(state, ChannelsMessage::PersonalDirectory)
        }
        _ => match action {
            SpatialAction::Back => {
                super::update_shell_ui(state, UiShellMessage::NavigateBack)
            }
            SpatialAction::Move(SpatialDirection::Up) => {
                update(state, Message::FocusHeader)
            }
            _ => DomainUpdateResult::task(Task::none()),
        },
    }
}

impl From<Message> for UiMessage {
    fn from(message: Message) -> Self {
        UiShellMessage::TenFoot(message).into()
    }
}

pub fn sign_out_input(
    state: &mut State,
    action: SpatialAction,
) -> DomainUpdateResult {
    match action {
        SpatialAction::Back => update(state, Message::CancelSignOut),
        SpatialAction::Move(direction) => {
            state
                .domains
                .ui
                .state
                .tenfoot_shell
                .settings
                .focus
                .move_focus(direction);
            DomainUpdateResult::task(Task::none())
        }
        SpatialAction::Activate => {
            let cancel = state
                .domains
                .ui
                .state
                .tenfoot_shell
                .settings
                .focus
                .focused()
                .is_none_or(|key| key.entity == "cancel");
            update(
                state,
                if cancel {
                    Message::CancelSignOut
                } else {
                    Message::SignOut
                },
            )
        }
        _ => DomainUpdateResult::task(Task::none()),
    }
}

pub fn sign_out_view<'a>(
    state: &'a State,
    background: iced::Element<'a, DomainMessage>,
) -> iced::Element<'a, DomainMessage> {
    use crate::domains::ui::views::components::primitives::{
        ControlRole, ControlState, ControlStyle,
    };
    use iced::{
        Length,
        widget::{button, column, container, row, text},
    };
    let sizes = &state.domains.ui.state.size_provider;
    let cancel = state
        .domains
        .ui
        .state
        .tenfoot_shell
        .settings
        .focus
        .focused()
        .is_none_or(|key| key.entity == "cancel");
    let action = |title: &'static str, message, focused| {
        button(text(title).size(sizes.scale_font(26.0)))
            .padding(20.0 * sizes.scale)
            .on_press(DomainMessage::Ui(
                UiShellMessage::TenFoot(message).into(),
            ))
            .style(ControlStyle::new(sizes).contextual().button(
                ControlRole::Secondary,
                ControlState {
                    focused,
                    selected: false,
                },
            ))
    };
    let panel = container(
        column![
            text("Sign out and switch account?").size(sizes.scale_font(34.0)),
            row![
                action("Cancel", Message::CancelSignOut, cancel),
                action("Sign out", Message::SignOut, !cancel)
            ]
            .spacing(20.0 * sizes.scale),
        ]
        .spacing(24.0 * sizes.scale),
    )
    .padding(32.0 * sizes.scale)
    .style(crate::domains::ui::theme::Container::Header.style());
    let overlay = container(panel)
        .center_x(Length::Fill)
        .center_y(Length::Fill)
        .style(|_: &iced::Theme| iced::widget::container::Style {
            background: Some(
                iced::Color::from_rgba(0.0, 0.0, 0.0, 0.72).into(),
            ),
            ..Default::default()
        });
    crate::domains::ui::widgets::modal_scope(
        background,
        overlay,
        |key, modifiers, repeat, composing| {
            if composing
                || modifiers.control()
                || modifiers.alt()
                || modifiers.logo()
            {
                return None;
            }
            use crate::common::focus::SpatialDirection;
            use iced::keyboard::{Key, key::Named};
            let action = match key {
                Key::Named(Named::ArrowLeft) => {
                    SpatialAction::Move(SpatialDirection::Left)
                }
                Key::Named(Named::ArrowRight) => {
                    SpatialAction::Move(SpatialDirection::Right)
                }
                Key::Named(Named::Enter) if !repeat => SpatialAction::Activate,
                Key::Named(Named::Escape | Named::Backspace) if !repeat => {
                    SpatialAction::Back
                }
                _ => return Some(DomainMessage::NoOp),
            };
            Some(DomainMessage::Ui(
                UiShellMessage::TenFoot(Message::WidgetInput {
                    action,
                    repeat,
                })
                .into(),
            ))
        },
    )
}

pub fn synchronize(state: &mut State) {
    let current = ContentTaskAuthority::capture(state).map(|authority| {
        (
            authority.account_id,
            authority.server_url,
            authority.api_identity,
        )
    });
    let shell = &mut state.domains.ui.state.tenfoot_shell;
    if shell.remote_authority != current {
        shell.remote.clear();
        shell.remote_order.clear();
        shell.remote_authority = current;
    }
    if !state.is_authenticated {
        state.domains.ui.state.tenfoot_shell.editor = None;
        state.domains.ui.state.tenfoot_shell.header_focus = None;
        state.domains.ui.state.tenfoot_shell.confirm_sign_out = false;
        if state.interface_mode.is_tenfoot() {
            tenfoot::access::synchronize(state);
        }
    }
}

/// Current loaded, authorized Detail visible in the retained main window.
/// Read contexts never inherit a Series ID from an Episode or another route.
pub(crate) fn current_detail_context(state: &State) -> Option<MediaID> {
    use crate::domains::ui::windows::{PlayerOverlayWindowState, WindowKind};
    if !state.is_authenticated
        || !state.domains.auth.state.is_authenticated
        || state.endpoint.retiring
        || state.windows.get(WindowKind::Main).is_none()
        || state.windows.player_overlay_state()
            != PlayerOverlayWindowState::Closed
        || state.domains.search.state.presentation.is_open()
        || state.domains.ui.state.collection_save.visible
        || collections::authoring::browse_save_visible(state)
        || state.domains.ui.state.tenfoot_shell.confirm_sign_out
        || tenfoot::access::server_editing(state)
        || state.domains.ui.state.poster_menu_open.is_some()
        || state
            .domains
            .ui
            .state
            .library_maintenance_confirmation
            .is_some()
        || editor_active(state)
    {
        return None;
    }
    let authority =
        ContentTaskAuthority::capture(state).filter(|a| a.is_current(state))?;
    let grant = authority.snapshot?;
    if grant.account_id != authority.account_id {
        return None;
    }
    let (media, library) = match state.domains.ui.state.view {
        ViewState::MovieDetail { movie_id, .. } => {
            let Media::Movie(movie) =
                state.domains.ui.state.repo_accessor.get(&movie_id).ok()?
            else {
                return None;
            };
            (MediaID::Movie(movie_id), movie.library_id)
        }
        ViewState::EpisodeDetail { episode_id, .. } => {
            let Media::Episode(episode) =
                state.domains.ui.state.repo_accessor.get(&episode_id).ok()?
            else {
                return None;
            };
            (MediaID::Episode(episode_id), episode.library_id)
        }
        ViewState::SeriesDetail { series_id, .. } => {
            let Media::Series(series) =
                state.domains.ui.state.repo_accessor.get(&series_id).ok()?
            else {
                return None;
            };
            (MediaID::Series(series_id), series.library_id)
        }
        _ => return None,
    };
    grant
        .permitted_library_ids
        .contains(&library)
        .then_some(media)
}

/// The sole both-mode lifecycle binder owns Follow and Movie/Episode read
/// contexts. Hidden/modal callers clear context through the canonical facade.
pub fn synchronize_follow(state: &mut State) -> Task<DomainMessage> {
    let visible = current_detail_context(state);
    let follow = match visible {
        Some(MediaID::Series(series_id)) => {
            Some(personal::model::FollowContext {
                series_id,
                canonical_series_key: None,
            })
        }
        _ => None,
    };
    let watch = visible
        .filter(|id| matches!(id, MediaID::Movie(_) | MediaID::Episode(_)));
    let mut tasks = Vec::new();
    if state.domains.ui.state.channels.personal.follow_context != follow {
        tasks.push(
            channels::update(
                state,
                ChannelsMessage::Personal(personal::Message::FollowContext(
                    follow,
                )),
            )
            .task,
        );
    }
    if state.domains.ui.state.channels.personal.watch_context != watch {
        tasks.push(
            channels::update(
                state,
                ChannelsMessage::Personal(personal::Message::WatchContext(
                    watch,
                )),
            )
            .task,
        );
    }
    Task::batch(tasks)
}

#[cfg(test)]
mod polish_tests {
    use super::*;
    use crate::domains::ui::home_rows::runtime::{self, layout};
    use futures::StreamExt;
    use std::sync::{Arc, Mutex};

    #[tokio::test]
    async fn d6_desktop_home_inside_editor_reads_then_returns_to_couch_with_authority_fence()
     {
        let body = Arc::new(Mutex::new(Vec::new()));
        let capability = Arc::new(Mutex::new(Vec::new()));
        let prepared = body.clone();
        let prepared_capability = capability.clone();
        let capability_response = capability.clone();
        let response = body.clone();
        let (mut state, server) = layout::tests::fixture_transport(
            move |wire| {
                *prepared_capability.lock().unwrap() = serde_json::to_vec(&serde_json::json!({
                    "status": "success", "data": {"schema_version": 1, "server_id": wire.server_id, "home": {"version": 1}}
                })).unwrap();
                *prepared.lock().unwrap() = serde_json::to_vec(
                    &ferrex_core::api::types::ApiResponse::success(wire.clone()),
                ).unwrap();
            },
            vec![
                Box::new(move |request| {
                    assert!(request.starts_with(b"GET /api/v1/native-capabilities HTTP/1.1\r\n"));
                    capability_response.lock().unwrap().clone()
                }),
                Box::new(move |request| {
                    assert!(request.starts_with(b"GET /api/v1/home?include_hidden=true&limit=20 HTTP/1.1\r\n"));
                    response.lock().unwrap().clone()
                }),
            ],
        ).await;
        let main = iced::window::Id::unique();
        state
            .windows
            .set(crate::domains::ui::windows::WindowKind::Main, main);
        state.domains.ui.state.view = ViewState::UserSettings;
        state.domains.ui.state.tenfoot_shell.settings.scroll_y = 617.0;
        let retained_scroll = state
            .domains
            .ui
            .state
            .tenfoot_shell
            .settings
            .scrollable_id
            .clone();
        drop(enter_editor(
            &mut state,
            EditorTarget::Settings(SettingsSection::Display),
        ));
        assert!(editor_active(&state));
        drop(super::super::destinations::select(
            &mut state,
            Destination::Home,
        ));
        let task = layout::reconcile(&mut state);
        assert!(
            layout::loading(&state),
            "Desktop Home must read while the couch caller is retained"
        );
        assert!(runtime::channels::eligible(&state));
        if let Some(mut stream) = iced_runtime::task::into_stream(task) {
            while let Some(iced_runtime::Action::Output(DomainMessage::Ui(
                UiMessage::Library(
                    crate::domains::ui::library_ui::LibraryUiMessage::HomeRows(
                        message,
                    ),
                ),
            ))) = stream.next().await
            {
                drop(runtime::update(&mut state, message));
            }
        }
        server.join().unwrap();
        assert!(layout::snapshot(&state).is_some());
        assert!(!layout::loading(&state));
        state.domains.ui.state.collection_save.visible = true;
        assert!(
            !runtime::channels::eligible(&state),
            "editor exception cannot bypass a modal"
        );
        state.domains.ui.state.collection_save.visible = false;
        drop(return_from_editor(&mut state));
        assert!(state.interface_mode.is_tenfoot());
        assert!(matches!(
            state.domains.ui.state.view,
            ViewState::UserSettings
        ));
        assert_eq!(
            state.domains.ui.state.tenfoot_shell.settings.scrollable_id,
            retained_scroll
        );
        assert_eq!(
            state.domains.ui.state.tenfoot_shell.settings.scroll_y,
            617.0
        );
        assert!(!editor_active(&state));

        drop(enter_editor(
            &mut state,
            EditorTarget::Settings(SettingsSection::Display),
        ));
        if let crate::domains::auth::types::AuthenticationFlow::Authenticated { user, .. } =
            &mut state.domains.auth.state.auth_flow
        {
            user.id = Uuid::new_v4();
        }
        state.content_access = None;
        drop(return_from_editor(&mut state));
        assert!(matches!(state.domains.ui.state.view, ViewState::Library));
        assert_eq!(state.domains.ui.state.scope, super::super::Scope::Home);
        assert_eq!(
            state.domains.ui.state.tenfoot_shell.notice.as_deref(),
            Some("Account or server changed.")
        );
        assert!(layout::snapshot(&state).is_none());
    }
}
