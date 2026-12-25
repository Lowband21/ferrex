//! Account-bound desktop administration. This is the single state owner for all entries.
use crate::{
    common::messages::{DomainMessage, DomainUpdateResult},
    domains::ui::settings_ui::SettingsUiMessage,
    state::State,
};
use ferrex_core::{
    api::{
        routes::v1,
        types::{
            content_access::UpdateContentAccessRequest,
            discovery_settings::{
                DiscoveryModelOverride, DiscoveryModelSettingsResponse,
                DiscoveryModelSettingsUpdate,
            },
            playback::PlaybackActivity,
            users_admin::{CreateUserRequest, UpdateUserRequest},
        },
    },
    domain::users::rbac::{OverridePermissionRequest, Role, UserPermissions},
    domain::users::user::{UserSession, UserUpdateRequest},
    player_prelude::User,
};
use ferrex_player_api::admin::{AdminSession, ManagedUser};
use iced::Task;
use reqwest::Method;
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};
static NEXT_REQUEST: std::sync::atomic::AtomicU64 =
    std::sync::atomic::AtomicU64::new(1);
pub(super) fn next_request() -> u64 {
    NEXT_REQUEST.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
}
pub const POLICY_GROUPS: [(&str, &str); 4] = [
    ("admin_password_policy", "Administrator passwords"),
    ("user_password_policy", "User passwords"),
    ("pin_policy", "PIN security"),
    ("device_trust_policy", "Remembered devices"),
];
use super::SettingsSection;
use uuid::Uuid;

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Default)]
pub enum Route {
    #[default]
    Profile,
    Users,
    User(Option<Uuid>),
    Roles,
    Content(Uuid),
    Permissions(Uuid),
    Sessions(Option<Uuid>),
    Devices,
    Playback,
    Policy,
    Discovery,
}
impl Route {
    pub fn account_id(&self) -> Option<Uuid> {
        match self {
            Self::User(Some(id))
            | Self::Content(id)
            | Self::Permissions(id)
            | Self::Sessions(Some(id)) => Some(*id),
            _ => None,
        }
    }
}

pub const DISPLAY_SETTINGS_SCROLL_ID: &str = "settings-display";
pub const LIBRARY_MANAGEMENT_SCROLL_ID: &str = "library-management-content";

/// The rendered settings page, including sections outside the account workspace.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Location {
    Section(SettingsSection),
    Account {
        section: SettingsSection,
        route: Route,
    },
    LibraryForm(ferrex_model::LibraryId),
}
impl Location {
    pub fn new(section: SettingsSection, route: &Route) -> Self {
        match section {
            SettingsSection::Profile
            | SettingsSection::Users
            | SettingsSection::Devices
            | SettingsSection::Server => Self::Account {
                section,
                route: route.clone(),
            },
            _ => Self::Section(section),
        }
    }
    pub fn section(&self) -> SettingsSection {
        match self {
            Self::Section(section) | Self::Account { section, .. } => *section,
            Self::LibraryForm(_) => SettingsSection::Libraries,
        }
    }
    pub fn scroll_id(&self) -> Option<iced::widget::Id> {
        match self {
            Self::LibraryForm(id) => {
                Some(iced::widget::Id::from(format!("library-form-{id:?}")))
            }
            Self::Section(SettingsSection::Libraries) => {
                Some(iced::widget::Id::from(LIBRARY_MANAGEMENT_SCROLL_ID))
            }
            Self::Account { section, route } => Some(iced::widget::Id::from(
                format!("settings-{section:?}-{route:?}"),
            )),
            Self::Section(
                section @ (SettingsSection::Playback
                | SettingsSection::Security),
            ) => Some(iced::widget::Id::from(format!("settings-{section:?}"))),
            _ => None,
        }
    }
    fn scroll_to(&self, offset: f32) -> Task<DomainMessage> {
        self.scroll_id().map_or_else(Task::none, |id| {
            iced::widget::operation::scroll_to(
                id,
                iced::widget::scrollable::AbsoluteOffset { x: 0.0, y: offset },
            )
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ViewportScope {
    pub location: Location,
    pub epoch: u64,
}
#[derive(Debug, Clone)]
pub struct Viewport {
    pub scope: ViewportScope,
    pub offset: f32,
    restore_after_load: bool,
}
#[derive(Debug, Clone)]
pub struct ReturnPoint {
    pub location: Location,
    pub offset: f32,
}
#[derive(Debug, Clone, Default)]
pub struct Draft {
    pub fields: BTreeMap<String, String>,
    pub selected: BTreeSet<Uuid>,
    pub revision: i64,
}
impl Draft {
    pub fn text(&self, key: &str) -> &str {
        self.fields.get(key).map(String::as_str).unwrap_or("")
    }
    pub fn flag(&self, key: &str) -> bool {
        self.text(key) == "true"
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeviceChange {
    Revoke,
    ForgetTrust,
    Remove,
}

#[derive(Debug, Clone)]
pub enum Action {
    Save,
    Delete(Uuid),
    RevokeSession(Uuid),
    Override(String, bool),
    ChangeDevice(Uuid, DeviceChange),
    SaveRoles,
}
#[derive(Clone)]
pub enum Message {
    Scan(super::scan_intents::controls::Message),
    Playback(super::server_playback::Message),
    Open(Route),
    OpenSection(SettingsSection, Route),
    Scrolled(ViewportScope, f32),
    Back,
    Refresh,
    Edit(String, String),
    Select(Uuid, bool),
    Password(String),
    ConfirmPassword(String),
    CurrentPassword(String),
    Search(String),
    Ask(Action),
    SubmitFromField(u64),
    Cancel,
    Execute,
    ModalNext,
    ModalActivate,
    Reconcile(bool),
    Loaded(u64, Result<Loaded, String>),
    Finished(u64, Result<Outcome, String>),
}
impl std::fmt::Debug for Message {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("AccountWorkspaceMessage(<redacted>)")
    }
}
#[derive(Debug, Clone, Default)]
pub struct Loaded {
    pub users: Vec<ManagedUser>,
    pub roles: Vec<Role>,
    pub permissions: Option<UserPermissions>,
    pub data: Value,
    pub libraries: Vec<Value>,
    pub trusted: Vec<Value>,
    pub current_device_session_id: Option<Uuid>,
    pub playback: Option<PlaybackActivity>,
}
impl Loaded {
    pub fn device(&self, id: Uuid) -> Option<&Value> {
        self.data.as_array()?.iter().find(|device| {
            device["id"].as_str().and_then(|v| v.parse::<Uuid>().ok())
                == Some(id)
        })
    }
    pub fn device_is_current(&self, id: Uuid) -> bool {
        self.current_device_session_id == Some(id)
    }
    pub fn device_is_remembered(&self, id: Uuid) -> bool {
        self.trusted.iter().any(|v| {
            v["device_id"].as_str().and_then(|v| v.parse::<Uuid>().ok())
                == Some(id)
        })
    }
}
#[derive(Debug, Clone)]
pub enum SignInReason {
    ServerRevoked(Option<String>),
    Unconfirmed,
}
#[derive(Debug, Clone)]
pub struct Outcome {
    pub loaded: Loaded,
    pub notice: String,
    pub route: Route,
    pub conflict: bool,
    pub sign_in: Option<SignInReason>,
    pub verified: bool,
}
#[derive(Default)]
pub struct Workspace {
    pub performance_scroll_y: f32,
    pub scans: super::scan_intents::controls::Controls,
    pub playback: super::server_playback::Page,
    pub route: Route,
    pub stack: Vec<ReturnPoint>,
    pub viewport: Option<Viewport>,
    registered_focus_generation: Option<u64>,
    pub drafts: BTreeMap<Route, Draft>,
    pub loaded: Loaded,
    pub target_account: Option<ManagedUser>,
    pub identity: Option<Uuid>,
    pub session: Option<AdminSession>,
    pub generation: u64,
    pub busy: bool,
    pub error: Option<String>,
    pub notice: Option<String>,
    pub confirm: Option<Action>,
    pub confirm_selected: bool,
    pub password: String,
    pub current_password: String,
    pub confirm_password: String,
    pub search: String,
    pub conflict: bool,
}
impl Workspace {
    pub fn draft(&self) -> Draft {
        self.drafts.get(&self.route).cloned().unwrap_or_default()
    }
    pub fn account_label(&self, id: Uuid) -> String {
        match self.target_account.as_ref().filter(|u| u.id == id) {
            Some(user) if !user.username.trim().is_empty() => {
                if user.display_name.trim().is_empty()
                    || user.display_name == user.username
                {
                    user.username.clone()
                } else {
                    format!("{} ({})", user.display_name, user.username)
                }
            }
            _ => format!("Account {id}"),
        }
    }
    fn bind_account_target(&mut self, route: &Route) {
        let previous = self.target_account.take();
        self.target_account = route.account_id().and_then(|id| {
            self.loaded
                .users
                .iter()
                .find(|user| user.id == id)
                .cloned()
                .or_else(|| previous.filter(|user| user.id == id))
        });
    }
    fn accept_loaded_identity(&mut self, data: &Loaded) {
        let Some(id) = self.route.account_id() else {
            self.target_account = None;
            return;
        };
        if let Some(user) = data.users.iter().find(|user| user.id == id) {
            self.target_account = Some(user.clone());
        } else if matches!(self.route, Route::User(Some(_)))
            || self
                .target_account
                .as_ref()
                .is_some_and(|user| user.id != id)
        {
            self.target_account = None;
        }
    }
    pub fn clear_secrets(&mut self) {
        self.password.clear();
        self.current_password.clear();
        self.confirm_password.clear();
    }
}
fn message(m: Message) -> DomainMessage {
    DomainMessage::Ui(SettingsUiMessage::Workspace(m).into())
}
pub fn broad_admin(state: &State) -> bool {
    state
        .domains
        .auth
        .state
        .user_permissions
        .as_ref()
        .is_some_and(|p| {
            p.has_role("admin")
                || p.has_all_permissions(&[
                    "users:create",
                    "users:read",
                    "users:update",
                    "users:delete",
                    "users:manage_roles",
                ])
        })
}
pub fn allowed(state: &State, permission: &str) -> bool {
    state
        .domains
        .auth
        .state
        .user_permissions
        .as_ref()
        .is_some_and(|p| p.has_permission(permission))
}
pub fn enter(state: &mut State, route: Route) -> DomainUpdateResult {
    update_with_entry(state, Message::Open(route), true)
}
pub fn location(state: &State) -> Location {
    if state.domains.settings.current_section == SettingsSection::Libraries
        && let Some(form) = &state.domains.library.state.library_form_data
    {
        return Location::LibraryForm(form.id);
    }
    Location::new(
        state.domains.settings.current_section,
        &state.domains.settings.workspace.route,
    )
}

/// All settings scroll owners publish observations through the same scope fence.
pub fn track_viewport<'a>(
    state: &State,
    location: Location,
    body: iced::widget::Scrollable<'a, crate::domains::ui::messages::UiMessage>,
) -> iced::widget::Scrollable<'a, crate::domains::ui::messages::UiMessage> {
    let Some(id) = location.scroll_id() else {
        return body;
    };
    let body = body.id(id);
    if let Some(viewport) = state
        .domains
        .settings
        .workspace
        .viewport
        .as_ref()
        .filter(|viewport| viewport.scope.location == location)
    {
        let scope = viewport.scope.clone();
        body.on_scroll(move |viewport| {
            SettingsUiMessage::Workspace(Message::Scrolled(
                scope.clone(),
                viewport.absolute_offset().y,
            ))
            .into()
        })
    } else {
        body
    }
}
fn bind_workspace_identity(state: &mut State) {
    let account = state
        .domains
        .auth
        .state
        .user_permissions
        .as_ref()
        .map(|p| p.user_id);
    let stale = state.domains.settings.workspace.identity != account
        || state
            .domains
            .settings
            .workspace
            .session
            .as_ref()
            .is_some_and(|s| !s.is_current());
    if stale {
        state.domains.settings.workspace = Workspace {
            identity: account,
            generation: next_request(),
            ..Default::default()
        };
    }
    if state.domains.settings.workspace.session.is_none() {
        state.domains.settings.workspace.session =
            state.companion_api.admin_session().ok();
    }
}
fn unregister_fields(state: &mut State) {
    if let Some(generation) = state
        .domains
        .settings
        .workspace
        .registered_focus_generation
        .take()
        && state.focus.is_generation(generation)
    {
        state.focus.clear();
    }
}
pub(super) fn begin_viewport(
    state: &mut State,
    offset: f32,
) -> Task<DomainMessage> {
    let location = location(state);
    let w = &mut state.domains.settings.workspace;
    w.viewport = Some(Viewport {
        scope: ViewportScope {
            location: location.clone(),
            epoch: next_request(),
        },
        offset,
        restore_after_load: w.busy,
    });
    location.scroll_to(offset)
}

/// The library model is already open; checkpoint its preceding measured list.
pub fn begin_library_form(state: &mut State) -> Task<DomainMessage> {
    if !matches!(location(state), Location::LibraryForm(_)) {
        return Task::none();
    }
    bind_workspace_identity(state);
    let w = &mut state.domains.settings.workspace;
    if !w
        .viewport
        .as_ref()
        .is_some_and(|v| matches!(v.scope.location, Location::LibraryForm(_)))
    {
        let caller = Location::Section(SettingsSection::Libraries);
        let offset = w
            .viewport
            .as_ref()
            .filter(|v| v.scope.location == caller)
            .map_or(0.0, |v| v.offset);
        w.stack.push(ReturnPoint {
            location: caller,
            offset,
        });
    }
    begin_viewport(state, 0.0)
}

/// Cancel, local Back and successful close all return through this checkpoint.
pub fn finish_library_form(state: &mut State) -> Task<DomainMessage> {
    if location(state) != Location::Section(SettingsSection::Libraries)
        || !state
            .domains
            .settings
            .workspace
            .viewport
            .as_ref()
            .is_some_and(|v| {
                matches!(v.scope.location, Location::LibraryForm(_))
            })
    {
        return Task::none();
    }
    bind_workspace_identity(state);
    if state.domains.settings.workspace.viewport.is_none() {
        return Task::none();
    }
    let w = &mut state.domains.settings.workspace;
    let offset = if w.stack.last().is_some_and(|p| {
        p.location == Location::Section(SettingsSection::Libraries)
    }) {
        w.stack.pop().unwrap().offset
    } else {
        0.0
    };
    let scroll = begin_viewport(state, offset);
    super::scan_intents::controls::begin_visit(state);
    scroll
}
/// A deliberate sidebar/root entry starts its own viewport, without discarding drafts.
pub fn begin_root_section(state: &mut State) -> Task<DomainMessage> {
    bind_workspace_identity(state);
    state.domains.settings.workspace.stack.clear();
    if matches!(
        location(state),
        Location::Section(_) | Location::LibraryForm(_)
    ) {
        state.domains.settings.workspace.target_account = None;
        unregister_fields(state);
    }
    let owned_scroll_id = match state.domains.settings.current_section {
        SettingsSection::Display => Some(DISPLAY_SETTINGS_SCROLL_ID),
        SettingsSection::Theme => Some("appearance-theme-scroll"),
        SettingsSection::Performance => {
            state.domains.settings.workspace.performance_scroll_y = 0.0;
            Some("settings-performance")
        }
        _ => None,
    };
    let scroll = begin_viewport(state, 0.0);
    super::scan_intents::controls::begin_visit(state);
    if let Some(id) = owned_scroll_id {
        Task::batch([
            scroll,
            iced::widget::operation::scroll_to(
                iced::widget::Id::from(id),
                iced::widget::scrollable::AbsoluteOffset { x: 0.0, y: 0.0 },
            ),
        ])
    } else {
        scroll
    }
}
fn record_viewport(
    state: &mut State,
    scope: ViewportScope,
    offset: f32,
) -> DomainUpdateResult {
    let current = location(state);
    let account = state
        .domains
        .auth
        .state
        .user_permissions
        .as_ref()
        .map(|p| p.user_id);
    let w = &mut state.domains.settings.workspace;
    if !offset.is_finite()
        || scope.location != current
        || w.identity != account
        || w.session.as_ref().is_some_and(|s| !s.is_current())
    {
        return DomainUpdateResult::task(Task::none());
    }
    if let Some(viewport) = &mut w.viewport
        && viewport.scope == scope
        && !viewport.restore_after_load
    {
        viewport.offset = offset.max(0.0);
    }
    DomainUpdateResult::task(Task::none())
}
pub fn field_id(key: &str) -> iced::widget::Id {
    iced::widget::Id::from(format!("settings.workspace.{key}"))
}
pub fn update(state: &mut State, msg: Message) -> DomainUpdateResult {
    update_with_entry(state, msg, false)
}
fn update_with_entry(
    state: &mut State,
    msg: Message,
    root_entry: bool,
) -> DomainUpdateResult {
    let msg = match msg {
        Message::Scrolled(scope, offset) => {
            return record_viewport(state, scope, offset);
        }
        msg => msg,
    };
    bind_workspace_identity(state);
    if let Message::Scan(message) = msg {
        return super::scan_intents::controls::update(state, message);
    }
    if let Message::Playback(message) = msg {
        return super::server_playback::update(state, message);
    }
    let leaving_workspace = matches!(&msg, Message::Back)
        && !state.domains.settings.workspace.busy
        && state.domains.settings.workspace.stack.is_empty();
    let loaded = matches!(&msg, Message::Loaded(..));
    let mut result = update_inner(state, msg, root_entry);
    let current = location(state);
    let w = &mut state.domains.settings.workspace;
    if loaded
        && !w.busy
        && let Some(viewport) = &mut w.viewport
        && viewport.restore_after_load
        && viewport.scope.location == current
    {
        viewport.restore_after_load = false;
        result.task =
            Task::batch([result.task, current.scroll_to(viewport.offset)]);
    }
    if leaving_workspace
        || !matches!(
            state.domains.ui.state.view,
            crate::common::ViewState::UserSettings
        )
        || !matches!(current, Location::Account { .. })
    {
        state.domains.settings.workspace.target_account = None;
        unregister_fields(state);
        return result;
    }
    let w = &state.domains.settings.workspace;
    let mut keys = match &w.route {
        Route::Profile => vec![
            "display_name",
            "current_password",
            "password",
            "confirm_password",
        ],
        Route::Users => vec!["search"],
        Route::User(id)
            if allowed(
                state,
                if id.is_some() {
                    "users:update"
                } else {
                    "users:create"
                },
            ) =>
        {
            let mut keys = vec![
                "display_name",
                "email",
                "avatar_url",
                "password",
                "confirm_password",
            ];
            if id.is_none() {
                keys.insert(0, "username");
            }
            keys
        }
        Route::Permissions(_) => vec!["reason"],
        Route::Discovery
            if broad_admin(state) && !w.draft().flag("use_defaults") =>
        {
            vec!["model", "provider"]
        }
        _ => vec![],
    }
    .into_iter()
    .map(str::to_owned)
    .collect::<Vec<_>>();
    if w.route == Route::Policy {
        keys.clear();
        let draft = w.draft();
        for (group, _) in POLICY_GROUPS {
            let prefix = format!("/{group}/");
            keys.extend(
                draft
                    .fields
                    .iter()
                    .filter(|(key, value)| {
                        key.starts_with(prefix.as_str())
                            && value.as_str() != "true"
                            && value.as_str() != "false"
                    })
                    .map(|(key, _)| key.clone()),
            );
        }
    }
    if w.busy || w.confirm.is_some() {
        keys.clear();
    }
    let scope = format!(
        "{:?}:{:?}:{:?}:{}:{}",
        w.identity,
        state.domains.settings.current_section,
        w.route,
        w.confirm.is_some(),
        w.busy
    );
    state.focus.register_settings_fields(
        scope,
        keys.iter().map(|k| field_id(k)).collect(),
    );
    state.domains.settings.workspace.registered_focus_generation =
        Some(state.focus.generation());
    result
}
fn update_inner(
    state: &mut State,
    msg: Message,
    root_entry: bool,
) -> DomainUpdateResult {
    let (msg, target_section) = match msg {
        Message::OpenSection(section, route) => {
            (Message::Open(route), Some(section))
        }
        msg => (msg, None),
    };
    let msg = match msg {
        Message::SubmitFromField(generation) => {
            if generation != state.focus.input_generation()
                || state.domains.settings.workspace.confirm.is_some()
                || state.domains.settings.workspace.busy
                || !matches!(
                    state.domains.settings.workspace.route,
                    Route::Profile | Route::User(_)
                )
            {
                return DomainUpdateResult::task(Task::none());
            }
            Message::Ask(Action::Save)
        }
        Message::ModalActivate
            if state.domains.settings.workspace.confirm.is_some() =>
        {
            if state.domains.settings.workspace.confirm_selected {
                Message::Execute
            } else {
                Message::Cancel
            }
        }
        msg => msg,
    };
    let can_roles = allowed(state, "users:manage_roles");
    let broad = broad_admin(state);
    let section = state.domains.settings.current_section;
    let w = &mut state.domains.settings.workspace;
    match msg {
        Message::Scan(_) | Message::Playback(_) => {
            unreachable!("these controls own their messages")
        }

        Message::Loaded(g, result) if g == w.generation => {
            w.busy = false;
            match result {
                Ok(data) => {
                    w.accept_loaded_identity(&data);
                    reconcile_discovery_read(w, &data);
                    seed(w, &data);
                    w.loaded = data;
                }
                Err(e) => w.error = Some(e),
            }
        }
        Message::Finished(g, result) if g == w.generation => {
            w.busy = false;
            match result {
                Ok(out) => {
                    if !out.verified
                        && w.route != out.route
                        && let Some(draft) = w.drafts.get(&w.route).cloned()
                    {
                        w.drafts.insert(out.route.clone(), draft);
                    }
                    w.route = out.route;
                    w.accept_loaded_identity(&out.loaded);
                    w.conflict = out.conflict;
                    w.notice = Some(out.notice);
                    if out.verified {
                        w.drafts.remove(&w.route);
                    }
                    seed(w, &out.loaded);
                    w.loaded = out.loaded;
                    if let Some(reason) = out.sign_in {
                        use crate::domains::auth::messages::AuthMessage;
                        let message = match reason {
                            SignInReason::ServerRevoked(notice) => {
                                let Some(session) = w.session.clone() else {
                                    return DomainUpdateResult::task(
                                        Task::none(),
                                    );
                                };
                                AuthMessage::RetireRevokedSession(
                                    session, notice,
                                )
                            }
                            SignInReason::Unconfirmed => {
                                let Some(session) = w.session.clone() else {
                                    return DomainUpdateResult::task(
                                        Task::none(),
                                    );
                                };
                                AuthMessage::EndUnconfirmedSession(
                                    session,
                                    w.notice.clone(),
                                )
                            }
                        };
                        return DomainUpdateResult::task(Task::done(
                            DomainMessage::Auth(message),
                        ));
                    }
                }
                Err(e) => w.error = Some(e),
            }
        }
        Message::Loaded(..) | Message::Finished(..) => {}
        _ if w.busy => {}
        Message::Open(route) => {
            let target_section = target_section.unwrap_or(section);
            let caller = Location::new(section, &w.route);
            let changed = w.route != route || section != target_section;
            // Capture saved identity before child reads replace the loaded
            // user list. Drafts and the signed-in administrator are not targets.
            w.bind_account_target(&route);
            if root_entry {
                // Clear after identity validation too: this is a fresh root.
                w.stack.clear();
            } else if changed {
                let offset = w
                    .viewport
                    .as_ref()
                    .filter(|v| v.scope.location == caller)
                    .map_or(0.0, |v| v.offset);
                w.stack.push(ReturnPoint {
                    location: caller,
                    offset,
                });
            }
            w.route = route;
            w.clear_secrets();
            w.confirm = None;
            w.error = None;
            w.notice = None;
            w.conflict = false;
            let section_update = if section != target_section {
                super::update::navigation::handle_navigate_to_section(
                    state,
                    target_section,
                )
            } else {
                DomainUpdateResult::task(Task::none())
            };
            let mut result = load(state, can_roles, broad);
            result.task = Task::batch([result.task, section_update.task]);
            result.events.extend(section_update.events);
            if root_entry || changed {
                result.task =
                    Task::batch([result.task, begin_viewport(state, 0.0)]);
            }
            return result;
        }
        Message::Back => {
            let Some(caller) = w.stack.pop() else {
                w.target_account = None;
                w.clear_secrets();
                return DomainUpdateResult::task(Task::done(DomainMessage::Ui(crate::domains::ui::shell_ui::UiShellMessage::NavigateBack.into())));
            };
            if let Location::Account { route, .. } = &caller.location {
                w.bind_account_target(route);
                w.route = route.clone();
            } else {
                w.target_account = None;
            }
            w.clear_secrets();
            w.confirm = None;
            w.error = None;
            w.notice = None;
            w.conflict = false;
            state.domains.settings.current_section = caller.location.section();
            let mut result =
                if matches!(caller.location, Location::Account { .. }) {
                    load(state, can_roles, broad)
                } else {
                    DomainUpdateResult::task(Task::none())
                };
            result.task = Task::batch([
                result.task,
                begin_viewport(state, caller.offset),
            ]);
            return result;
        }
        Message::OpenSection(..) | Message::Scrolled(..) => {
            unreachable!("normalized settings navigation message")
        }
        Message::Refresh => {
            w.confirm = None;
            w.error = None;
            return load(state, can_roles, broad);
        }
        Message::Edit(key, value) => {
            w.drafts
                .entry(w.route.clone())
                .or_default()
                .fields
                .insert(key, value);
            w.notice = None;
        }
        Message::Select(id, on) => {
            let d = w.drafts.entry(w.route.clone()).or_default();
            if on {
                d.selected.insert(id);
            } else {
                d.selected.remove(&id);
            }
            w.notice = None;
        }
        Message::Password(s) => w.password = s,
        Message::CurrentPassword(s) => w.current_password = s,
        Message::ConfirmPassword(s) => w.confirm_password = s,
        Message::Search(s) => w.search = s,
        Message::Ask(action) => {
            if let Action::ChangeDevice(id, change) = &action
                && (w.route != Route::Devices
                    || w.loaded.device(*id).is_none_or(|device| {
                        (device["status"] == "revoked"
                            && *change != DeviceChange::Remove)
                            || (*change == DeviceChange::ForgetTrust
                                && !w.loaded.device_is_remembered(*id))
                    }))
            {
                return DomainUpdateResult::task(Task::none());
            }
            w.error = None;
            w.confirm = Some(action);
            w.confirm_selected = false;
        }
        Message::Cancel => w.confirm = None,
        Message::ModalNext => {
            if w.confirm.is_some() {
                w.confirm_selected = !w.confirm_selected;
            }
        }
        Message::ModalActivate | Message::SubmitFromField(_) => {}
        Message::Reconcile(keep) => {
            if !keep {
                w.drafts.remove(&w.route);
                let data = w.loaded.clone();
                seed(w, &data);
            } else if let Some(d) = w.drafts.get_mut(&w.route) {
                d.revision =
                    w.loaded.data["revision"].as_i64().unwrap_or(d.revision);
            }
            w.conflict = false;
            w.notice = Some(
                "Latest settings reviewed. Save to apply your selection."
                    .into(),
            );
        }
        Message::Execute => {
            let Some(action) = w.confirm.take() else {
                return DomainUpdateResult::task(Task::none());
            };
            if w.route == Route::Discovery
                && (!broad || w.conflict || w.loaded.data["enabled"] != true)
            {
                w.error = Some("Load and review the current collection builder settings before saving.".into());
                return DomainUpdateResult::task(Task::none());
            }
            if matches!(action, Action::Save)
                && !w.password.is_empty()
                && w.password != w.confirm_password
            {
                w.error = Some("Passwords do not match.".into());
                return DomainUpdateResult::task(Task::none());
            }
            let Some(session) = w.session.clone() else {
                return DomainUpdateResult::task(Task::none());
            };
            let route = w.route.clone();
            let draft = w.draft();
            let password = std::mem::take(&mut w.password);
            let current = std::mem::take(&mut w.current_password);
            w.confirm_password.clear();
            w.busy = true;
            w.generation = next_request();
            let g = w.generation;
            let auth = state.domains.auth.state.auth_service.clone();
            return DomainUpdateResult::task(Task::perform(
                async move {
                    let current_device = if matches!(
                        &action,
                        Action::ChangeDevice(..)
                    ) {
                        auth.current_device_session_id().await.map_err(|_| {
                            "Could not identify this device. Reopen Devices before trying again.".to_owned()
                        })?
                    } else {
                        None
                    };
                    mutate(
                        session,
                        route,
                        draft,
                        action,
                        password,
                        current,
                        can_roles,
                        broad,
                        current_device,
                    )
                    .await
                },
                move |r| message(Message::Finished(g, r)),
            ));
        }
    }
    DomainUpdateResult::task(Task::none())
}
fn load(state: &mut State, roles: bool, broad: bool) -> DomainUpdateResult {
    let w = &mut state.domains.settings.workspace;
    let Some(session) = w.session.clone() else {
        w.error = Some("Sign in again with your password.".into());
        return DomainUpdateResult::task(Task::none());
    };
    w.busy = true;
    w.generation = next_request();
    let g = w.generation;
    let route = w.route.clone();
    let auth = state.domains.auth.state.auth_service.clone();
    DomainUpdateResult::task(Task::perform(
        async move {
            let current_device = if matches!(route, Route::Devices) {
                auth.current_device_session_id().await.map_err(|_| {
                    "Could not identify this device. Refresh Devices before removing access.".to_owned()
                })?
            } else {
                None
            };
            read(session, route, roles, broad, current_device).await
        },
        move |r| message(Message::Loaded(g, r)),
    ))
}
async fn get<T: serde::de::DeserializeOwned>(
    s: &AdminSession,
    path: &str,
) -> Result<T, String> {
    s.request(Method::GET, path, None)
        .await
        .map_err(|e| e.message)
}
async fn read(
    s: AdminSession,
    route: Route,
    roles: bool,
    broad: bool,
    current_device: Option<Uuid>,
) -> Result<Loaded, String> {
    let mut out = Loaded::default();
    match route {
        Route::Profile => {
            out.data = get(&s, "/api/v1/users/me").await?;
        }
        Route::Users => out.users = s.users().await.map_err(|e| e.message)?,
        Route::User(id) => {
            if roles {
                let v: Value = get(&s, "/api/v1/roles").await?;
                out.roles = serde_json::from_value(v["roles"].clone())
                    .map_err(|e| e.to_string())?;
            }
            if let Some(id) = id {
                out.users = s.users().await.map_err(|e| e.message)?;
                if roles {
                    out.permissions = Some(
                        get(&s, &format!("/api/v1/users/{id}/permissions"))
                            .await?,
                    );
                }
            }
        }
        Route::Roles => {
            let v: Value = get(&s, "/api/v1/roles").await?;
            out.data = v.clone();
            out.roles = serde_json::from_value(v["roles"].clone())
                .map_err(|e| e.to_string())?;
        }
        Route::Content(id) => {
            if !broad {
                return Err("Administrator access is required for library access policies.".into());
            }
            out.data =
                get(&s, &format!("/api/v1/admin/users/{id}/content-access"))
                    .await?;
            out.libraries = get(&s, "/api/v1/libraries").await?;
        }
        Route::Permissions(id) => {
            out.permissions = Some(
                get(&s, &format!("/api/v1/users/{id}/permissions")).await?,
            );
            out.data = get(&s, "/api/v1/permissions").await?;
        }
        Route::Sessions(id) => {
            out.data = get(&s, &session_path(id)).await?;
        }
        Route::Devices => {
            let devices: Vec<Value> = get(&s, v1::auth::device::LIST).await?;
            out.trusted = get(&s, v1::auth::device::LIST_TRUSTED).await?;
            if devices.iter().any(|d| {
                d["id"]
                    .as_str()
                    .and_then(|v| v.parse::<Uuid>().ok())
                    .is_none()
            }) || out.trusted.iter().any(|d| {
                d["device_id"]
                    .as_str()
                    .and_then(|v| v.parse::<Uuid>().ok())
                    .is_none()
            }) {
                return Err(
                    "The server returned an incomplete device list.".into()
                );
            }
            out.data = Value::Array(devices);
            out.current_device_session_id = current_device;
        }
        Route::Playback => {
            out.playback = Some(get(&s, v1::admin::playback::ACTIVITY).await?);
        }
        Route::Policy => {
            if !broad {
                return Err(
                    "Administrator access is required for server security."
                        .into(),
                );
            }
            out.data =
                get(&s, "/api/v1/admin/security/password-policy").await?;
        }
        Route::Discovery => {
            if !broad {
                return Err(
                    "Administrator access is required for collection builder settings."
                        .into(),
                );
            }
            let settings: DiscoveryModelSettingsResponse =
                get(&s, "/api/v1/admin/discovery/model").await?;
            if settings.version != 1 || settings.revision < 0 {
                return Err(
                    "The server returned unsupported collection builder settings."
                        .into(),
                );
            }
            out.data =
                serde_json::to_value(settings).map_err(|e| e.to_string())?;
        }
    }
    Ok(out)
}
fn session_path(id: Option<Uuid>) -> String {
    id.map(|id| format!("/api/v1/admin/users/{id}/sessions"))
        .unwrap_or("/api/v1/users/sessions".into())
}
// Omit an absent optional field. An explicitly cleared existing value remains
// Some("") so the server's update contract can distinguish clearing from absence.
fn optional_account_field(
    d: &Draft,
    key: &str,
    editing: bool,
) -> Option<String> {
    let value = d.text(key).trim();
    (!value.is_empty()
        || (editing && !d.text(&format!("_original_{key}")).is_empty()))
    .then(|| value.to_owned())
}

fn seed(w: &mut Workspace, data: &Loaded) {
    if w.drafts.contains_key(&w.route) {
        return;
    }
    let mut d = Draft::default();
    match w.route {
        Route::Profile => {
            d.fields.insert(
                "display_name".into(),
                data.data["display_name"].as_str().unwrap_or("").into(),
            );
        }
        Route::User(id) => {
            d.fields.insert("is_active".into(), "true".into());
            if let Some(u) = data.users.iter().find(|u| Some(u.id) == id) {
                for (key, value) in [
                    ("username", u.username.as_str()),
                    ("display_name", u.display_name.as_str()),
                    ("email", u.email.as_deref().unwrap_or("")),
                    ("avatar_url", u.avatar_url.as_deref().unwrap_or("")),
                    ("_original_email", u.email.as_deref().unwrap_or("")),
                    (
                        "_original_avatar_url",
                        u.avatar_url.as_deref().unwrap_or(""),
                    ),
                ] {
                    d.fields.insert(key.into(), value.into());
                }
                d.fields.insert("is_active".into(), u.is_active.to_string());
                if let Some(p) = &data.permissions {
                    d.selected = p.roles.iter().map(|r| r.id).collect();
                }
            }
        }
        Route::Content(_) => {
            d.revision = data.data["revision"].as_i64().unwrap_or(0);
            d.fields.insert(
                "all_libraries".into(),
                data.data["all_libraries"]
                    .as_bool()
                    .unwrap_or(false)
                    .to_string(),
            );
            d.selected = data.data["library_ids"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|v| v.as_str()?.parse().ok())
                .collect();
        }
        Route::Policy => flatten_policy("", &data.data, &mut d.fields),
        Route::Discovery => {
            d.revision = data.data["revision"].as_i64().unwrap_or(0);
            let custom = !data.data["override"].is_null();
            d.fields
                .insert("use_defaults".into(), (!custom).to_string());
            let choice = if custom {
                &data.data["override"]
            } else {
                &data.data["effective"]["planning"]
            };
            for key in ["model", "provider"] {
                d.fields.insert(
                    key.into(),
                    choice[key].as_str().unwrap_or("").into(),
                );
            }
        }
        _ => {}
    }
    w.drafts.insert(w.route.clone(), d);
}
pub fn flatten_policy(
    prefix: &str,
    v: &Value,
    out: &mut BTreeMap<String, String>,
) {
    if let Some(map) = v.as_object() {
        for (k, v) in map {
            flatten_policy(&format!("{prefix}/{k}"), v, out)
        }
    } else if v.is_boolean() || v.is_number() {
        out.insert(prefix.into(), v.to_string());
    }
}
async fn mutate(
    s: AdminSession,
    route: Route,
    d: Draft,
    action: Action,
    password: String,
    current: String,
    roles: bool,
    broad: bool,
    current_device: Option<Uuid>,
) -> Result<Outcome, String> {
    let removing_device =
        matches!(action, Action::ChangeDevice(_, DeviceChange::Remove));
    let password_changed = !password.is_empty();
    let mut target = route.clone();
    let mut conflict = false;
    let mut sign_in = false;
    let mut verified = false;
    let mut notice = String::new();
    let write: Result<Value, ferrex_player_api::admin::AdminError> =
        match action.clone() {
            Action::Delete(id) => {
                target = Route::Users;
                s.request(Method::DELETE, &format!("/api/v1/users/{id}"), None)
                    .await
            }
            Action::RevokeSession(id) => {
                s.request(
                    Method::DELETE,
                    &format!(
                        "{}/{}",
                        session_path(if let Route::Sessions(id) = route {
                            id
                        } else {
                            None
                        }),
                        id
                    ),
                    None,
                )
                .await
            }
            Action::Override(permission, granted) => {
                let Route::Permissions(id) = route else {
                    return Err("Select an account first.".into());
                };
                s.request(
                    Method::POST,
                    &format!("/api/v1/users/{id}/permissions/override"),
                    Some(
                        serde_json::to_value(OverridePermissionRequest {
                            user_id: id,
                            permission,
                            granted,
                            reason: Some(d.text("reason").into()),
                        })
                        .unwrap(),
                    ),
                )
                .await
            }
            Action::ChangeDevice(id, change) => {
                s.request(
                    Method::POST,
                    match change {
                        DeviceChange::Revoke => v1::auth::device::REVOKE,
                        DeviceChange::ForgetTrust => {
                            v1::auth::device::REVOKE_TRUST
                        }
                        DeviceChange::Remove => v1::auth::device::REMOVE,
                    },
                    Some(json!({"device_id":id})),
                )
                .await
            }
            Action::SaveRoles => {
                let Route::User(Some(id)) = route else {
                    return Err("Select an account first.".into());
                };
                s.request(
                    Method::PUT,
                    &format!("/api/v1/users/{id}/roles"),
                    Some(json!(d.selected)),
                )
                .await
            }
            Action::Save => match route {
                Route::Profile => {
                    if d.text("display_name").trim().is_empty() {
                        return Err("Display name is required.".into());
                    }
                    sign_in = !password.is_empty();
                    let body = UserUpdateRequest {
                        display_name: Some(
                            d.text("display_name").trim().into(),
                        ),
                        current_password: (!password.is_empty())
                            .then_some(current),
                        new_password: (!password.is_empty())
                            .then_some(password),
                    };
                    s.request(
                        Method::PUT,
                        "/api/v1/users/me",
                        Some(serde_json::to_value(body).unwrap()),
                    )
                    .await
                }
                Route::User(id) => {
                    if d.text("display_name").trim().is_empty() {
                        return Err("Display name is required.".into());
                    }
                    let body = if id.is_some() {
                        serde_json::to_value(UpdateUserRequest {
                            display_name: Some(d.text("display_name").into()),
                            email: optional_account_field(&d, "email", true),
                            avatar_url: optional_account_field(
                                &d,
                                "avatar_url",
                                true,
                            ),
                            is_active: Some(d.flag("is_active")),
                            role_ids: roles
                                .then(|| d.selected.iter().copied().collect()),
                            new_password: (!password.is_empty())
                                .then_some(password),
                        })
                        .unwrap()
                    } else {
                        if s.users().await.map_err(|e| e.message)?.iter().any(
                            |u| {
                                u.username
                                    == d.text("username").trim().to_lowercase()
                            },
                        ) {
                            return Err("That username already exists. Open the existing account to review its saved state.".into());
                        }
                        if password.is_empty() {
                            return Err(
                                "A password is required for a new account."
                                    .into(),
                            );
                        }
                        serde_json::to_value(CreateUserRequest {
                            username: d.text("username").trim().to_lowercase(),
                            display_name: d.text("display_name").into(),
                            email: optional_account_field(&d, "email", false),
                            avatar_url: optional_account_field(
                                &d,
                                "avatar_url",
                                false,
                            ),
                            is_active: d.flag("is_active"),
                            role_ids: d.selected.iter().copied().collect(),
                            password,
                        })
                        .unwrap()
                    };
                    s.request(
                        if id.is_some() {
                            Method::PUT
                        } else {
                            Method::POST
                        },
                        &id.map(|id| format!("/api/v1/users/{id}"))
                            .unwrap_or("/api/v1/users".into()),
                        Some(body),
                    )
                    .await
                }
                Route::Content(id) => {
                    let body = UpdateContentAccessRequest {
                        expected_revision: d.revision,
                        all_libraries: d.flag("all_libraries"),
                        library_ids: d
                            .selected
                            .iter()
                            .map(|id| ferrex_model::LibraryId(*id))
                            .collect(),
                    };
                    s.request(
                        Method::PUT,
                        &format!("/api/v1/admin/users/{id}/content-access"),
                        Some(serde_json::to_value(body).unwrap()),
                    )
                    .await
                }
                Route::Policy => {
                    let mut body: Value =
                        get(&s, "/api/v1/admin/security/password-policy")
                            .await?;
                    for (k, v) in &d.fields {
                        if let Some(slot) = body.pointer_mut(k) {
                            *slot = serde_json::from_str(v).map_err(|_| {
                                format!(
                                    "Invalid value for {}",
                                    k.replace('/', " ")
                                )
                            })?;
                        }
                    }
                    s.request(
                        Method::PUT,
                        "/api/v1/admin/security/password-policy",
                        Some(body),
                    )
                    .await
                }
                Route::Discovery => {
                    if !broad {
                        return Err("Administrator access is required for collection builder settings.".into());
                    }
                    let body = discovery_update(&d)?;
                    s.request(
                        Method::PUT,
                        "/api/v1/admin/discovery/model",
                        Some(serde_json::to_value(body).unwrap()),
                    )
                    .await
                }
                _ => return Err("This page has no pending changes.".into()),
            },
        };
    if write.is_ok()
        && matches!(&action, Action::ChangeDevice(id, _) if Some(*id) == current_device)
    {
        // This acknowledgement ends the originating device's bearer. A saved-state
        // read through that bearer must not turn success into an uncertain write.
        return Ok(Outcome {
            loaded: Loaded::default(),
            notice: "This device's access has ended. Sign in with your password to continue.".into(),
            route: target,
            conflict: false,
            sign_in: Some(SignInReason::ServerRevoked(None)),
            verified: false,
        });
    }
    if sign_in {
        let mut session_revoked = write.is_ok();
        if let Err(error) = &write {
            let session_ended = if error.status == Some(401) {
                matches!(s.request::<Value>(Method::GET, "/api/v1/users/me", None)
                    .await, Err(e) if e.status == Some(401))
            } else {
                false
            };
            session_revoked = session_ended;
            if !error.uncertain && (error.status != Some(401) || !session_ended)
            {
                return Err(format!(
                    "{} The password was cleared; enter it again only after correcting the request.",
                    error.message
                ));
            }
        }
        let notice = if write.is_ok() {
            "Password changed. Sign in again.".to_owned()
        } else {
            "Password outcome is unconfirmed. Sign in with your intended password; no retry was sent.".into()
        };
        let reason = if session_revoked {
            SignInReason::ServerRevoked(write.is_err().then(|| notice.clone()))
        } else {
            SignInReason::Unconfirmed
        };
        return Ok(Outcome {
            loaded: Loaded::default(),
            notice,
            route: target,
            conflict: false,
            sign_in: Some(reason),
            verified: false,
        });
    }
    if let Route::User(None) = route {
        let users = s.users().await.map_err(|e| e.message)?;
        if let Some(u) = users
            .iter()
            .find(|u| u.username == d.text("username").trim().to_lowercase())
        {
            target = Route::User(Some(u.id));
        }
    }
    let loaded = if let (Action::RevokeSession(_), Route::Sessions(account)) =
        (&action, &route)
    {
        match s.request(Method::GET, &session_path(*account), None).await {
            Ok(data) => Loaded {
                data,
                ..Default::default()
            },
            Err(error) if error.status == Some(401) => {
                return Ok(Outcome {
                    loaded: Loaded::default(),
                    notice: "This session has ended. Sign in with your password to continue.".into(),
                    route: target,
                    conflict: false,
                    sign_in: Some(SignInReason::ServerRevoked(Some(
                        "This session has ended. Sign in with your password to continue.".into(),
                    ))),
                    verified: false,
                });
            }
            Err(error) => {
                return Err(format!(
                    "Saved outcome is unconfirmed: {} Refresh before retrying.",
                    error.message
                ));
            }
        }
    } else {
        read(s, target.clone(), roles, broad, current_device).await.map_err(|e|format!("Saved outcome is unconfirmed: {e} Your non-secret draft is retained; refresh before retrying."))?
    };
    match action {
        Action::Delete(id) => {
            verified = !loaded.users.iter().any(|u| u.id == id)
        }
        Action::RevokeSession(id) => {
            let sessions: Vec<UserSession> =
                serde_json::from_value(loaded.data.clone())
                    .map_err(|e| e.to_string())?;
            verified = !sessions.iter().any(|s| s.id == id);
        }
        Action::Override(name, granted) => {
            verified = loaded
                .permissions
                .as_ref()
                .and_then(|p| p.permissions.get(&name))
                .copied()
                == Some(granted)
        }
        Action::ChangeDevice(id, change) => {
            let device = loaded.device(id);
            let remembered = loaded.device_is_remembered(id);
            verified = match change {
                DeviceChange::Remove => device.is_none() && !remembered,
                DeviceChange::Revoke => {
                    device.is_none_or(|d| d["status"] == "revoked")
                }
                DeviceChange::ForgetTrust => !remembered,
            };
        }
        Action::SaveRoles => {
            verified = loaded.permissions.as_ref().is_some_and(|p| {
                p.roles.iter().map(|r| r.id).collect::<BTreeSet<_>>()
                    == d.selected
            })
        }
        Action::Save => match &route {
            Route::Profile => {
                let u: User = serde_json::from_value(loaded.data.clone())
                    .map_err(|e| e.to_string())?;
                verified = u.display_name == d.text("display_name").trim();
            }
            Route::User(_) => {
                if let Route::User(Some(id)) = target {
                    verified =
                        loaded.users.iter().find(|u| u.id == id).is_some_and(
                            |u| {
                                u.display_name == d.text("display_name")
                                    && u.email.as_deref().unwrap_or("")
                                        == d.text("email").trim()
                                    && u.avatar_url.as_deref().unwrap_or("")
                                        == d.text("avatar_url").trim()
                                    && u.is_active == d.flag("is_active")
                            },
                        ) && (!roles
                            || (matches!(route, Route::User(None))
                                && d.selected.is_empty())
                            || loaded.permissions.as_ref().is_some_and(|p| {
                                p.roles
                                    .iter()
                                    .map(|r| r.id)
                                    .collect::<BTreeSet<_>>()
                                    == d.selected
                            }));
                }
            }
            Route::Content(_) => {
                conflict =
                    write.as_ref().err().is_some_and(|e| e.status == Some(409));
                let ids: BTreeSet<Uuid> = loaded.data["library_ids"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|v| v.as_str()?.parse().ok())
                    .collect();
                verified = write.is_ok()
                    && loaded.data["all_libraries"].as_bool()
                        == Some(d.flag("all_libraries"))
                    && (d.flag("all_libraries") || ids == d.selected);
            }
            Route::Policy => {
                verified = d.fields.iter().all(|(k, v)| {
                    loaded
                        .data
                        .pointer(k)
                        .is_some_and(|actual| actual.to_string() == *v)
                })
            }
            Route::Discovery => {
                conflict =
                    write.as_ref().err().is_some_and(|e| e.status == Some(409));
                let desired = discovery_update(&d)?.model_override;
                let actual: DiscoveryModelSettingsResponse =
                    serde_json::from_value(loaded.data.clone())
                        .map_err(|e| e.to_string())?;
                // Reconcile the saved state after a lost response; never replay a write.
                verified = !conflict
                    && (write.is_ok()
                        || write.as_ref().err().is_some_and(|e| e.uncertain))
                    && actual.revision > d.revision
                    && actual.model_override == desired;
            }
            _ => {}
        },
    }
    if conflict {
        notice = if route == Route::Discovery {
            "The builder settings changed elsewhere. Review the current model before saving your changes."
        } else {
            "Library access changed elsewhere. Your selection is retained. Review the latest policy before saving."
        }.into();
    } else if verified {
        notice = if removing_device {
            "Device removed. Its name is available again."
        } else {
            "Saved and verified."
        }
        .into();
        if let Err(e) = &write {
            notice = format!(
                "Saved state verified after a request error. {}",
                e.message
            );
        }
    } else if removing_device {
        notice = write.as_ref().err().map_or_else(
            || "Couldn't confirm removal. Refresh the device list before trying again.".into(),
            |e| e.message.clone(),
        );
    } else if let Err(e) = &write {
        notice = format!("{} Your draft is retained.", e.message);
    } else {
        notice="The server has not confirmed the requested state. Your draft is retained; refresh before trying again.".into();
    }
    if password_changed && let Err(error) = &write {
        verified = false;
        if error.uncertain {
            notice.push_str(" Password outcome is unconfirmed. The password was cleared and will not be retried.");
        } else {
            notice.push_str(" The password request was rejected. Re-enter it only after correcting the error.");
        }
    }
    Ok(Outcome {
        loaded,
        notice,
        route: target,
        conflict,
        sign_in: None,
        verified,
    })
}

fn discovery_update(d: &Draft) -> Result<DiscoveryModelSettingsUpdate, String> {
    let model_override = if d.flag("use_defaults") {
        None
    } else {
        let model = d.text("model").trim();
        let provider = d.text("provider").trim();
        if model.is_empty() || provider.is_empty() {
            return Err("Enter both the model ID and provider ID.".into());
        }
        Some(DiscoveryModelOverride {
            model: model.into(),
            provider: provider.into(),
        })
    };
    let update = DiscoveryModelSettingsUpdate {
        expected_revision: d.revision,
        model_override,
    };
    update.validate().map_err(str::to_owned)?;
    Ok(update)
}

fn reconcile_discovery_read(w: &mut Workspace, data: &Loaded) {
    if w.route != Route::Discovery {
        return;
    }
    let Some(draft) = w.drafts.get(&Route::Discovery) else {
        return;
    };
    let Ok(actual) = serde_json::from_value::<DiscoveryModelSettingsResponse>(
        data.data.clone(),
    ) else {
        return;
    };
    if actual.revision == draft.revision {
        return;
    }
    if actual.revision > draft.revision
        && discovery_update(draft).is_ok_and(|desired| {
            desired.model_override == actual.model_override
        })
    {
        // This is positive state reconciliation, including after a lost write/read
        // response. No mutation is dispatched, and another admin's write is not
        // attributed to this client.
        w.drafts.remove(&Route::Discovery);
        w.conflict = false;
        w.notice = Some("Current server settings match your choice.".into());
    } else {
        w.conflict = true;
        w.notice = Some("The builder settings changed elsewhere. Review the current model before saving your changes.".into());
    }
}

impl std::fmt::Debug for Workspace {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AccountWorkspace")
            .field("route", &self.route)
            .field("busy", &self.busy)
            .finish_non_exhaustive()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        io::{Read, Write},
        net::TcpListener,
    };

    async fn fixture(
        responses: Vec<(u16, Value)>,
    ) -> (AdminSession, std::thread::JoinHandle<Vec<String>>) {
        fixture_with_truncated_body(responses, false).await
    }

    async fn fixture_with_truncated_body(
        responses: Vec<(u16, Value)>,
        truncate: bool,
    ) -> (AdminSession, std::thread::JoinHandle<Vec<String>>) {
        fixture_responses(
            responses
                .into_iter()
                .map(|(status, body)| (status, body, truncate))
                .collect(),
        )
        .await
    }

    async fn fixture_responses(
        responses: Vec<(u16, Value, bool)>,
    ) -> (AdminSession, std::thread::JoinHandle<Vec<String>>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let client = ferrex_player_api::ApiClient::new(format!(
            "http://{}",
            listener.local_addr().unwrap()
        ));
        let thread = std::thread::spawn(move || {
            let mut requests = Vec::new();
            for (status, body, truncate) in responses {
                let (mut socket, _) = listener.accept().unwrap();
                let mut bytes = [0u8; 8192];
                let n = socket.read(&mut bytes).unwrap();
                requests.push(
                    String::from_utf8_lossy(&bytes[..n])
                        .lines()
                        .next()
                        .unwrap()
                        .to_owned(),
                );
                let body = body.to_string();
                write!(socket,"HTTP/1.1 {status} Result\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",body.len() + usize::from(truncate)).unwrap();
            }
            requests
        });
        client
            .set_token(Some(ferrex_core::player_prelude::AuthToken {
                access_token: "fixture".into(),
                refresh_token: "fixture".into(),
                expires_in: 3600,
                session_id: None,
                device_session_id: None,
                user_id: None,
                scope: Default::default(),
            }))
            .await;
        (client.admin_session().unwrap(), thread)
    }

    fn discovery_settings(revision: i64, choice: Value) -> Value {
        let effective = if choice.is_null() {
            json!({"model":"vendor/default", "provider":"default-provider"})
        } else {
            choice.clone()
        };
        json!({"status":"success", "data":{
            "version":1, "revision":revision, "enabled":true, "override":choice,
            "effective":{"planning":effective,"selection":effective,"research":effective}, "updated_at":null
        }})
    }

    #[tokio::test]
    async fn discovery_saved_state_reconciles_lost_reply_and_reset_without_replaying()
     {
        for (use_defaults, lost_reply) in
            [(false, false), (false, true), (true, true)]
        {
            let choice = if use_defaults {
                Value::Null
            } else {
                json!({"model":"vendor/new-model", "provider":"new-provider"})
            };
            let saved = discovery_settings(8, choice);
            let (session, server) = fixture_responses(vec![
                (200, saved.clone(), lost_reply),
                (200, saved, false),
            ])
            .await;
            let draft = Draft {
                revision: 7,
                fields: BTreeMap::from([
                    ("use_defaults".into(), use_defaults.to_string()),
                    ("model".into(), "vendor/new-model".into()),
                    ("provider".into(), "new-provider".into()),
                ]),
                ..Default::default()
            };
            let out = mutate(
                session,
                Route::Discovery,
                draft,
                Action::Save,
                String::new(),
                String::new(),
                false,
                true,
                None,
            )
            .await
            .unwrap();
            assert!(out.verified && !out.conflict);
            assert_eq!(
                server.join().unwrap(),
                vec![
                    "PUT /api/v1/admin/discovery/model HTTP/1.1",
                    "GET /api/v1/admin/discovery/model HTTP/1.1",
                ]
            );
        }
    }

    #[tokio::test]
    async fn discovery_conflict_preserves_original_draft_and_revision_until_reviewed()
     {
        let (session, server) = fixture(vec![
            (409, json!({"error":"revision changed"})),
            (200, discovery_settings(9, json!({"model":"vendor/other", "provider":"other-provider"}))),
        ]).await;
        let draft = Draft {
            revision: 7,
            fields: BTreeMap::from([
                ("use_defaults".into(), "false".into()),
                ("model".into(), "vendor/mine".into()),
                ("provider".into(), "mine-provider".into()),
            ]),
            ..Default::default()
        };
        let out = mutate(
            session,
            Route::Discovery,
            draft.clone(),
            Action::Save,
            String::new(),
            String::new(),
            false,
            true,
            None,
        )
        .await
        .unwrap();
        assert!(out.conflict && !out.verified);
        let mut workspace = Workspace {
            route: Route::Discovery,
            drafts: BTreeMap::from([(Route::Discovery, draft)]),
            ..Default::default()
        };
        seed(&mut workspace, &out.loaded);
        assert_eq!(workspace.draft().revision, 7);
        assert_eq!(workspace.draft().text("model"), "vendor/mine");
        assert_eq!(out.loaded.data["override"]["model"], "vendor/other");
        assert_eq!(server.join().unwrap().len(), 2);
    }

    #[tokio::test]
    async fn discovery_rejected_or_unadvanced_save_does_not_claim_success() {
        for revision in [7, 8] {
            let (session, server) = fixture(vec![
                (400, json!({"error":"Model is unavailable"})),
                (200, discovery_settings(revision, Value::Null)),
            ])
            .await;
            let draft = Draft {
                revision: 7,
                fields: BTreeMap::from([
                    ("use_defaults".into(), "false".into()),
                    ("model".into(), "vendor/mine".into()),
                    ("provider".into(), "mine-provider".into()),
                ]),
                ..Default::default()
            };
            let out = mutate(
                session,
                Route::Discovery,
                draft,
                Action::Save,
                String::new(),
                String::new(),
                false,
                true,
                None,
            )
            .await
            .unwrap();
            assert!(!out.verified);
            assert!(out.notice.contains("draft is retained"));
            assert_eq!(server.join().unwrap().len(), 2);
        }
    }

    #[test]
    fn discovery_refresh_reconciles_a_saved_choice_or_requires_explicit_revision_review()
     {
        for matching in [true, false] {
            let draft = Draft {
                revision: 7,
                fields: BTreeMap::from([
                    ("use_defaults".into(), "false".into()),
                    ("model".into(), "vendor/mine".into()),
                    ("provider".into(), "mine-provider".into()),
                ]),
                ..Default::default()
            };
            let choice = if matching {
                json!({"model":"vendor/mine", "provider":"mine-provider"})
            } else {
                json!({"model":"vendor/other", "provider":"other-provider"})
            };
            let data = Loaded {
                data: discovery_settings(8, choice)["data"].clone(),
                ..Default::default()
            };
            let mut w = Workspace {
                route: Route::Discovery,
                drafts: BTreeMap::from([(Route::Discovery, draft)]),
                ..Default::default()
            };
            reconcile_discovery_read(&mut w, &data);
            seed(&mut w, &data);
            assert_eq!(w.conflict, !matching);
            assert_eq!(w.draft().revision, if matching { 8 } else { 7 });
            assert_eq!(w.draft().text("model"), "vendor/mine");
        }
    }

    #[tokio::test]
    async fn device_identity_uses_session_id_without_trust_or_row_order() {
        let current = Uuid::new_v4();
        let other = Uuid::new_v4();
        let (session, server) = fixture(vec![
            (
                200,
                json!({"status":"success","data":[
                    {"id":other,"name":"same name","status":"trusted"},
                    {"id":current,"name":"same name","status":"pending"}
                ]}),
            ),
            (200, json!({"status":"success","data":[{"device_id":other,"is_current":true}]})),
        ])
        .await;
        let mut loaded =
            read(session, Route::Devices, false, false, Some(current))
                .await
                .unwrap();
        assert!(loaded.device_is_current(current));
        assert!(!loaded.device_is_current(other));
        assert_eq!(loaded.device(current).unwrap()["status"], "pending");
        assert!(
            !loaded
                .trusted
                .iter()
                .any(|v| v["device_id"] == current.to_string())
        );
        loaded.data.as_array_mut().unwrap().reverse();
        assert!(loaded.device_is_current(current));
        assert!(!loaded.device_is_current(other));
        // An unknown session identity never falls back to a trust flag or name.
        loaded.current_device_session_id = None;
        assert!(!loaded.device_is_current(current));
        assert!(!loaded.device_is_current(other));
        loaded.data = json!([{"id":other,"name":"same name"}]);
        assert!(loaded.device(current).is_none());
        assert_eq!(loaded.device(other).unwrap()["id"], other.to_string());
        assert_eq!(
            server.join().unwrap(),
            vec![
                "GET /api/v1/auth/device/list HTTP/1.1",
                "GET /api/v1/auth/device/trusted HTTP/1.1",
            ]
        );
    }

    #[tokio::test]
    async fn device_identity_read_discards_a_retired_session_response() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let client = ferrex_player_api::ApiClient::new(format!(
            "http://{}",
            listener.local_addr().unwrap()
        ));
        let current = Uuid::new_v4();
        let token = ferrex_core::player_prelude::AuthToken {
            access_token: "old-fixture".into(),
            refresh_token: "fixture".into(),
            expires_in: 3600,
            session_id: None,
            device_session_id: Some(current),
            user_id: Some(Uuid::new_v4()),
            scope: Default::default(),
        };
        client.set_token(Some(token.clone())).await;
        let session = client.admin_session().unwrap();
        let (started, wait_started) = tokio::sync::oneshot::channel();
        let (respond, wait_response) = std::sync::mpsc::channel();
        let server = std::thread::spawn(move || {
            let (mut socket, _) = listener.accept().unwrap();
            let mut bytes = [0; 8192];
            let n = socket.read(&mut bytes).unwrap();
            let request = String::from_utf8_lossy(&bytes[..n])
                .lines()
                .next()
                .unwrap()
                .to_owned();
            started.send(()).unwrap();
            wait_response
                .recv_timeout(std::time::Duration::from_secs(5))
                .unwrap();
            let body =
                json!({"status":"success","data":[{"id":current,"name":"old account device"}]})
                    .to_string();
            write!(socket, "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).unwrap();
            request
        });
        let pending = tokio::spawn(read(
            session,
            Route::Devices,
            false,
            false,
            Some(current),
        ));
        wait_started.await.unwrap();
        client
            .set_token(Some(ferrex_core::player_prelude::AuthToken {
                access_token: "replacement-fixture".into(),
                user_id: Some(Uuid::new_v4()),
                device_session_id: Some(Uuid::new_v4()),
                ..token
            }))
            .await;
        respond.send(()).unwrap();
        let result = pending.await.unwrap();
        assert!(matches!(result, Err(error) if error.contains("discarded")));
        assert_eq!(
            server.join().unwrap(),
            "GET /api/v1/auth/device/list HTTP/1.1"
        );
    }

    #[tokio::test]
    async fn rejected_self_password_does_not_sign_out_or_retry() {
        let (session, server) = fixture(vec![(
            400,
            json!({"error":"Current password is incorrect"}),
        )])
        .await;
        let draft = Draft {
            fields: BTreeMap::from([("display_name".into(), "QA".into())]),
            ..Default::default()
        };
        let result = mutate(
            session,
            Route::Profile,
            draft,
            Action::Save,
            "new-secret".into(),
            "wrong-secret".into(),
            false,
            false,
            None,
        )
        .await;
        assert!(
            matches!(result, Err(e) if e.contains("Current password is incorrect"))
        );
        assert_eq!(
            server.join().unwrap(),
            vec!["PUT /api/v1/users/me HTTP/1.1"]
        );
    }

    #[tokio::test]
    async fn password_success_and_interrupted_response_have_distinct_sign_in_reasons()
     {
        for truncate in [false, true] {
            let (session, server) = fixture_with_truncated_body(
                vec![(200, json!({"status":"success","data":null}))],
                truncate,
            )
            .await;
            let draft = Draft {
                fields: BTreeMap::from([("display_name".into(), "QA".into())]),
                ..Default::default()
            };
            let out = mutate(
                session,
                Route::Profile,
                draft,
                Action::Save,
                "new-secret".into(),
                "current-secret".into(),
                false,
                false,
                None,
            )
            .await
            .unwrap();
            if truncate {
                assert!(matches!(out.sign_in, Some(SignInReason::Unconfirmed)));
                assert!(out.notice.contains("unconfirmed"));
            } else {
                assert!(matches!(
                    out.sign_in,
                    Some(SignInReason::ServerRevoked(None))
                ));
            }
            assert_eq!(
                server.join().unwrap(),
                vec!["PUT /api/v1/users/me HTTP/1.1"]
            );
        }
    }

    #[tokio::test]
    async fn current_session_revoke_returns_to_sign_in_without_retry() {
        let id = Uuid::new_v4();
        let (session, server) = fixture(vec![
            (204, Value::Null),
            (401, json!({"error":"Session revoked"})),
        ])
        .await;
        let out = mutate(
            session,
            Route::Sessions(None),
            Draft::default(),
            Action::RevokeSession(id),
            String::new(),
            String::new(),
            false,
            false,
            None,
        )
        .await
        .unwrap();
        assert!(matches!(out.sign_in, Some(SignInReason::ServerRevoked(_))));
        assert!(!out.verified);
        assert_eq!(
            server.join().unwrap(),
            vec![
                format!("DELETE /api/v1/users/sessions/{id} HTTP/1.1"),
                "GET /api/v1/users/sessions HTTP/1.1".into(),
            ]
        );
    }

    #[tokio::test]
    async fn device_change_acked_current_device_retires_without_readback() {
        for (change, path) in [
            (DeviceChange::Revoke, "revoke"),
            (DeviceChange::ForgetTrust, "revoke-trust"),
            (DeviceChange::Remove, "remove"),
        ] {
            let device = Uuid::new_v4();
            let (session, server) =
                fixture(vec![(200, json!({"status":"success","data":null}))])
                    .await;
            let out = mutate(
                session,
                Route::Devices,
                Draft::default(),
                Action::ChangeDevice(device, change),
                String::new(),
                String::new(),
                false,
                false,
                Some(device),
            )
            .await
            .unwrap();
            assert!(matches!(
                out.sign_in,
                Some(SignInReason::ServerRevoked(None))
            ));
            assert!(out.notice.contains("Sign in with your password"));
            assert!(!out.notice.contains("unconfirmed"));
            assert!(out.loaded.data.is_null() && out.loaded.trusted.is_empty());
            assert!(!out.verified);
            assert_eq!(
                server.join().unwrap(),
                vec![format!("POST /api/v1/auth/device/{path} HTTP/1.1")]
            );
        }
    }

    #[tokio::test]
    async fn device_revoke_other_device_keeps_canonical_verification() {
        for trust in [false, true] {
            let device = Uuid::new_v4();
            let current = Uuid::new_v4();
            let (session, server) = fixture(vec![
                (200, json!({"status":"success","data":null})),
                (200, json!({"status":"success","data":[{"id":device,"status":"revoked"},{"id":current,"status":"pending"}]})),
                (200, json!({"status":"success","data":[]})),
            ]).await;
            let out = mutate(
                session,
                Route::Devices,
                Draft::default(),
                Action::ChangeDevice(
                    device,
                    if trust {
                        DeviceChange::ForgetTrust
                    } else {
                        DeviceChange::Revoke
                    },
                ),
                String::new(),
                String::new(),
                false,
                false,
                Some(current),
            )
            .await
            .unwrap();
            assert!(out.sign_in.is_none() && out.verified);
            assert!(out.loaded.device_is_current(current));
            assert!(!out.loaded.device_is_current(device));
            assert_eq!(out.notice, "Saved and verified.");
            let path = if trust { "revoke-trust" } else { "revoke" };
            assert_eq!(
                server.join().unwrap(),
                vec![
                    format!("POST /api/v1/auth/device/{path} HTTP/1.1"),
                    "GET /api/v1/auth/device/list HTTP/1.1".into(),
                    "GET /api/v1/auth/device/trusted HTTP/1.1".into(),
                ]
            );
        }
    }

    #[tokio::test]
    async fn device_removal_requires_absence_from_both_server_lists() {
        let id = Uuid::new_v4();
        for (devices, remembered, removed) in [
            (json!([{"id":id, "status":"revoked"}]), json!([]), false),
            (json!([]), json!([{"device_id":id}]), false),
            (json!([]), json!([]), true),
        ] {
            let (session, server) = fixture(vec![
                (200, json!({"status":"success","data":null})),
                (200, json!({"status":"success","data":devices})),
                (200, json!({"status":"success","data":remembered})),
            ])
            .await;
            let out = mutate(
                session,
                Route::Devices,
                Draft::default(),
                Action::ChangeDevice(id, DeviceChange::Remove),
                String::new(),
                String::new(),
                false,
                false,
                Some(Uuid::new_v4()),
            )
            .await
            .unwrap();
            assert_eq!(out.verified, removed);
            assert_eq!(out.notice.contains("Device removed"), removed);
            assert!(out.sign_in.is_none());
            assert_eq!(
                server.join().unwrap(),
                [
                    "POST /api/v1/auth/device/remove HTTP/1.1",
                    "GET /api/v1/auth/device/list HTTP/1.1",
                    "GET /api/v1/auth/device/trusted HTTP/1.1",
                ]
            );
        }
    }

    #[tokio::test]
    async fn device_revoke_uncertain_current_device_preserves_reconciliation() {
        for readback_unauthorized in [false, true] {
            let device = Uuid::new_v4();
            let mut responses =
                vec![(200, json!({"status":"success","data":null}), true)];
            if readback_unauthorized {
                responses.push((401, json!({"error":"Session ended"}), false));
            } else {
                responses.extend([
                    (200, json!({"status":"success","data":[{"id":device,"status":"trusted"}]}), false),
                    (200, json!({"status":"success","data":[{"device_id":device,"is_current":true}]}), false),
                ]);
            }
            let (session, server) = fixture_responses(responses).await;
            let draft = Draft {
                fields: BTreeMap::from([(
                    "note".into(),
                    "Keep my draft".into(),
                )]),
                ..Default::default()
            };
            let result = mutate(
                session,
                Route::Devices,
                draft.clone(),
                Action::ChangeDevice(device, DeviceChange::ForgetTrust),
                String::new(),
                String::new(),
                false,
                false,
                Some(device),
            )
            .await;
            if readback_unauthorized {
                assert!(
                    matches!(result, Err(error) if error.contains("unconfirmed"))
                );
            } else {
                let out = result.unwrap();
                assert!(out.sign_in.is_none() && !out.verified);
                assert!(out.notice.contains("draft is retained"));
                let mut workspace = Workspace {
                    route: Route::Devices,
                    drafts: BTreeMap::from([(Route::Devices, draft)]),
                    ..Default::default()
                };
                seed(&mut workspace, &out.loaded);
                assert_eq!(workspace.draft().text("note"), "Keep my draft");
            }
            let requests = server.join().unwrap();
            assert_eq!(
                requests.iter().filter(|r| r.starts_with("POST ")).count(),
                1
            );
            assert_eq!(
                requests[0],
                "POST /api/v1/auth/device/revoke-trust HTTP/1.1"
            );
            assert_eq!(requests[1], "GET /api/v1/auth/device/list HTTP/1.1");
            assert_eq!(
                requests.len(),
                if readback_unauthorized { 2 } else { 3 }
            );
        }
    }

    #[tokio::test]
    async fn device_revoke_rejection_or_failed_envelope_is_not_an_ack() {
        for status in [401, 500, 200] {
            let device = Uuid::new_v4();
            let (session, server) = fixture(vec![
                (status, json!({"status":"error","error":"not acknowledged"})),
                (401, json!({"error":"Sign in required"})),
            ])
            .await;
            assert!(
                mutate(
                    session,
                    Route::Devices,
                    Draft::default(),
                    Action::ChangeDevice(device, DeviceChange::ForgetTrust),
                    String::new(),
                    String::new(),
                    false,
                    false,
                    Some(device),
                )
                .await
                .is_err()
            );
            assert_eq!(
                server.join().unwrap(),
                vec![
                    "POST /api/v1/auth/device/revoke-trust HTTP/1.1",
                    "GET /api/v1/auth/device/list HTTP/1.1",
                ]
            );
        }
    }

    #[tokio::test]
    async fn password_rejection_401_does_not_end_a_valid_session() {
        let (session, server) = fixture(vec![
            (401, json!({"error":"Current password is incorrect"})),
            (200, json!({"display_name":"QA"})),
        ])
        .await;
        let draft = Draft {
            fields: BTreeMap::from([("display_name".into(), "QA".into())]),
            ..Default::default()
        };
        assert!(
            mutate(
                session,
                Route::Profile,
                draft,
                Action::Save,
                "new-secret".into(),
                "wrong-secret".into(),
                false,
                false,
                None,
            )
            .await
            .is_err()
        );
        assert_eq!(
            server.join().unwrap(),
            vec![
                "PUT /api/v1/users/me HTTP/1.1",
                "GET /api/v1/users/me HTTP/1.1",
            ]
        );
    }

    #[tokio::test]
    async fn content_conflict_reads_latest_without_replaying_draft() {
        let account = Uuid::new_v4();
        let library = Uuid::new_v4();
        let (session, server) = fixture(vec![
            (409,json!({"error":"revision changed"})),
            (200,json!({"status":"success","data":{"revision":8,"all_libraries":true,"library_ids":[]}})),
            (200,json!({"status":"success","data":[]})),
        ]).await;
        let draft = Draft {
            fields: BTreeMap::from([("all_libraries".into(), "false".into())]),
            selected: BTreeSet::from([library]),
            revision: 7,
        };
        let out = mutate(
            session,
            Route::Content(account),
            draft.clone(),
            Action::Save,
            String::new(),
            String::new(),
            false,
            true,
            None,
        )
        .await
        .unwrap();
        assert!(out.conflict && !out.verified);
        let mut workspace = Workspace {
            route: Route::Content(account),
            drafts: BTreeMap::from([(Route::Content(account), draft)]),
            ..Default::default()
        };
        seed(&mut workspace, &out.loaded);
        assert_eq!(workspace.draft().revision, 7);
        assert_eq!(workspace.draft().selected, BTreeSet::from([library]));
        assert_eq!(out.loaded.data["revision"], 8);
        assert_eq!(
            server
                .join()
                .unwrap()
                .iter()
                .filter(|r| r.starts_with("PUT "))
                .count(),
            1
        );
    }
}
