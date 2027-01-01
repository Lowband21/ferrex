//! Sign-in presentation. Credentials and validation stay in the auth owner.
mod native_focus;
/// TV setup and phone authorization.
pub mod phone;

use crate::{
    common::{
        editable_input::{self, EditOutcome, QueryEdit},
        focus::{
            FocusRect, SemanticFocusKey, SemanticFocusState, SpatialAction,
            SpatialDirection, SpatialFocusable, ids,
        },
        input_focus,
        messages::{DomainMessage, DomainUpdateResult},
    },
    domains::{
        auth::{
            messages::AuthMessage,
            types::{AuthenticationFlow, CredentialType},
            update::update_auth,
        },
        ui::{
            shell_ui::{UiShellMessage, tenfoot},
            views::components::primitives::{
                ControlRole, ControlState, ControlStyle, PinnedPanel,
            },
            widgets::modal_scope,
            windows::WindowKind,
        },
    },
    state::State,
};
use ferrex_player_api::auth::EnrollmentPurpose;
use ferrex_player_auth::types::CodeKind;
use ferrex_player_kit::{tone, word};
use iced::{
    Element, Length, Size, Task,
    widget::{
        Id, Space, button, column, container, responsive, row, scrollable,
        text, text_input,
    },
};

const KEYBOARD_SCROLL_ID: &str = "tenfoot-access-keyboard-scroll";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Field {
    Server,
    Username,
    Credential,
    Pin,
    ConfirmPin,
}
impl Field {
    fn name(self) -> &'static str {
        match self {
            Self::Server => "Server address or connection link",
            Self::Username => "Username",
            Self::Credential => "Password or PIN",
            Self::Pin => "PIN",
            Self::ConfirmPin => "Confirm PIN",
        }
    }
    fn key(self) -> SemanticFocusKey {
        SemanticFocusKey::new("fields", self.name(), "keyboard")
    }
    pub fn widget_id(self, flow: &AuthenticationFlow) -> Id {
        self.id(flow)
    }
    fn id(self, flow: &AuthenticationFlow) -> Id {
        match self {
            Self::Server => Id::from("tenfoot-server-address"),
            Self::Username => ids::auth_pre_auth_username(),
            Self::Credential => {
                if matches!(
                    flow,
                    AuthenticationFlow::EnteringCredentials {
                        input_type: CredentialType::Pin { .. },
                        ..
                    }
                ) {
                    ids::auth_pin_entry()
                } else if matches!(
                    flow,
                    AuthenticationFlow::PreAuthLogin { .. }
                ) {
                    ids::auth_pre_auth_password()
                } else {
                    ids::auth_password_entry()
                }
            }
            Self::Pin => ids::auth_pin_setup_pin(),
            Self::ConfirmPin => ids::auth_pin_setup_confirm_pin(),
        }
    }
    fn message(self, value: String) -> Option<AuthMessage> {
        Some(match self {
            Self::Server => return None,
            Self::Username => AuthMessage::PreAuthUpdateUsername(value),
            Self::Credential => AuthMessage::UpdateCredential(value),
            Self::Pin => AuthMessage::UpdatePin(value),
            Self::ConfirmPin => AuthMessage::UpdateConfirmPin(value),
        })
    }
}

#[derive(Debug)]
pub struct StateData {
    // Allocate the invite and approval state only while the TV is pairing.
    phone: Option<Box<phone::Session>>,
    server: Option<ServerDraft>,
    pub focus: SemanticFocusState,
    pub keyboard: Option<Field>,
    keyboard_visit: uuid::Uuid,
    native_editor: bool,
    pub uppercase: bool,
    pub symbols: bool,
    scene: String,
    pub scrollable_id: Id,
    pub scroll_y: f32,
    pub viewport_height: f32,
}
impl Default for StateData {
    fn default() -> Self {
        Self {
            phone: None,
            server: None,
            focus: Default::default(),
            keyboard: None,
            keyboard_visit: uuid::Uuid::nil(),
            native_editor: true,
            uppercase: false,
            symbols: false,
            scene: String::new(),
            scrollable_id: Id::unique(),
            scroll_y: 0.0,
            viewport_height: 0.0,
        }
    }
}

#[derive(Debug)]
struct ServerDraft {
    value: String,
    visit: uuid::Uuid,
    lookup: Option<uuid::Uuid>,
}
pub fn server_editing(state: &State) -> bool {
    state.domains.ui.state.tenfoot_shell.access.server.is_some()
}
pub fn server_lookup(state: &State) -> Option<uuid::Uuid> {
    state
        .domains
        .ui
        .state
        .tenfoot_shell
        .access
        .server
        .as_ref()
        .and_then(|draft| draft.lookup)
}
/// This screen owns the controller: signed out, the server editor, or the
/// lifecycle's access-error screen (D6).
pub fn active(state: &State) -> bool {
    !state.is_authenticated
        || server_editing(state)
        || crate::domains::ui::views::auth::access_error_shown(state)
}
pub(crate) fn server_visit(state: &State) -> Option<uuid::Uuid> {
    state
        .domains
        .ui
        .state
        .tenfoot_shell
        .access
        .server
        .as_ref()
        .map(|s| s.visit)
}
fn edit_field(
    state: &mut State,
    field: Field,
    value: String,
) -> DomainUpdateResult {
    if field == Field::Server {
        if let Some(draft) =
            state.domains.ui.state.tenfoot_shell.access.server.as_mut()
        {
            draft.value = value;
            draft.lookup = None;
        }
        state.endpoint.error = None;
        DomainUpdateResult::task(Task::none())
    } else {
        update_auth(state, field.message(value).expect("auth field"))
    }
}
pub(crate) fn keyboard_visit(state: &State) -> Option<uuid::Uuid> {
    let access = &state.domains.ui.state.tenfoot_shell.access;
    access.keyboard.map(|_| access.keyboard_visit)
}

#[derive(Clone)]
pub enum Message {
    Phone(phone::Message),
    OpenServer,
    CloseServer,
    /// Connect to the editor's address.
    ConnectServer,
    ServerResolved {
        visit: uuid::Uuid,
        request: uuid::Uuid,
        picker: u64,
        result: Result<String, String>,
    },
    ServerTyped {
        visit: uuid::Uuid,
        value: String,
    },
    Input(SpatialAction),
    Revealed {
        key: SemanticFocusKey,
        keyboard_visit: Option<uuid::Uuid>,
        measurement: input_focus::RevealMeasurement,
    },
    EditorRevealed {
        field: Field,
        visit: uuid::Uuid,
        measurement: input_focus::RevealMeasurement,
    },
    EditorLayoutReady {
        field: Field,
        visit: uuid::Uuid,
        generation: u64,
    },
    OpenKeyboard(Field),
    CloseKeyboard,
    Key(String),
    BoundKey {
        field: Field,
        visit: uuid::Uuid,
        key: String,
    },
    ActivateAction {
        scene: String,
        generation: u64,
        key: SemanticFocusKey,
    },
    Typed {
        field: Field,
        value: String,
    },
    FocusField(Field),
    Scrolled(iced::widget::scrollable::Viewport),
    Edited {
        generation: u64,
        field: Field,
        edit: EditOutcome,
    },
}
impl std::fmt::Debug for Message {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Phone(_) => "Access::Phone",
            Self::OpenServer => "Access::OpenServer",
            Self::CloseServer => "Access::CloseServer",
            Self::ConnectServer => "Access::ConnectServer",
            Self::ServerResolved { .. } => "Access::ServerResolved",
            Self::ServerTyped { .. } => "Access::ServerTyped",
            Self::Input(_) => "Access::Input",
            Self::Revealed { .. } => "Access::Revealed",
            Self::EditorRevealed { .. } => "Access::EditorRevealed",
            Self::EditorLayoutReady { .. } => "Access::EditorLayoutReady",
            Self::OpenKeyboard(_) => "Access::OpenKeyboard",
            Self::CloseKeyboard => "Access::CloseKeyboard",
            Self::Key(_) => "Access::Key",
            Self::BoundKey { .. } => "Access::BoundKey",
            Self::ActivateAction { .. } => "Access::ActivateAction",
            Self::Typed { .. } => "Access::Typed",
            Self::FocusField(_) => "Access::FocusField",
            Self::Scrolled(_) => "Access::Scrolled",
            Self::Edited { .. } => "Access::Edited",
        })
    }
}
fn message(message: Message) -> DomainMessage {
    DomainMessage::Ui(
        UiShellMessage::TenFoot(tenfoot::Message::Access(message)).into(),
    )
}
fn shell(message: UiShellMessage) -> DomainMessage {
    DomainMessage::Ui(message.into())
}

fn field_value(state: &State, field: Field) -> Option<&str> {
    if field == Field::Server {
        return state
            .domains
            .ui
            .state
            .tenfoot_shell
            .access
            .server
            .as_ref()
            .map(|d| d.value.as_str());
    }
    match (&state.domains.auth.state.auth_flow, field) {
        (
            AuthenticationFlow::PreAuthLogin { username, .. },
            Field::Username,
        ) => Some(username),
        (
            AuthenticationFlow::PreAuthLogin { password, .. },
            Field::Credential,
        ) => Some(password.as_str()),
        (
            AuthenticationFlow::EnteringCredentials { input, .. }
            | AuthenticationFlow::SignInCode { input, .. },
            Field::Credential,
        ) => Some(input.as_str()),
        (AuthenticationFlow::SettingUpPin { pin, .. }, Field::Pin) => {
            Some(pin.as_str())
        }
        (
            AuthenticationFlow::SettingUpPin { confirm_pin, .. },
            Field::ConfirmPin,
        ) => Some(confirm_pin.as_str()),
        _ => None,
    }
}
fn fields(state: &State) -> Vec<Field> {
    if state.domains.ui.state.tenfoot_shell.access.phone.is_some() {
        return vec![];
    }
    if server_editing(state) {
        return vec![Field::Server];
    }
    if lifecycle_screen(state) {
        return vec![];
    }
    match state.domains.auth.state.auth_flow {
        AuthenticationFlow::PreAuthLogin { .. } => {
            vec![Field::Username, Field::Credential]
        }
        AuthenticationFlow::EnteringCredentials { .. }
        | AuthenticationFlow::SignInCode { .. } => {
            vec![Field::Credential]
        }
        AuthenticationFlow::SettingUpPin {
            purpose: Some(EnrollmentPurpose::VerifyExisting),
            ..
        } => vec![Field::Pin],
        AuthenticationFlow::SettingUpPin { .. } => {
            vec![Field::Pin, Field::ConfirmPin]
        }
        _ => vec![],
    }
}
/// One access action; a disabled one shows why and does nothing.
struct Action {
    key: String,
    label: String,
    message: Option<DomainMessage>,
}
/// Connecting, the recovery card or an access error: the connection
/// lifecycle's own view shows instead of the login flow (D6).
fn lifecycle_screen(state: &State) -> bool {
    matches!(
        state.connection.state(),
        Some(ferrex_presentation::connection_lifecycle::ConnectionState::Connecting { .. })
    ) || crate::domains::auth::update::lifecycle_screen(state)
}
/// The recovery actions the lifecycle's view lists, enabled exactly when it
/// says; Change server opens this screen's address editor.
fn lifecycle_actions(state: &State) -> Vec<Action> {
    use ferrex_presentation::{
        Availability, connection_lifecycle::ConnectionActionKind as Kind,
    };
    let mut actions = Vec::new();
    for action in state.connection.actions() {
        let key = match action.kind {
            Kind::Retry => "retry-server-status",
            Kind::SignOut => "sign-out",
            Kind::ChangeServer => "server",
            Kind::Quit => "quit",
            // Not offered on the desktop (`connection::capabilities`).
            _ => continue,
        };
        let (label, press) = match &action.availability {
            Availability::Enabled => (
                action.label.en.clone(),
                Some(crate::connection::action_message(
                    action.kind,
                    message(Message::OpenServer),
                )),
            ),
            Availability::Disabled { reason } => {
                (format!("{} · {}", action.label.en, reason.en), None)
            }
        };
        actions.push(Action {
            key: key.into(),
            label,
            message: press,
        });
    }
    actions
}
fn actions(state: &State) -> Vec<Action> {
    if let Some(phone) = &state.domains.ui.state.tenfoot_shell.access.phone {
        return phone.action().into_iter().collect();
    }
    let mut actions = Vec::new();
    let mut push = |key: String, label: String, message| {
        actions.push(Action {
            key,
            label,
            message: Some(message),
        })
    };
    if server_editing(state) {
        push(
            "connect-server".into(),
            "Connect".into(),
            message(Message::ConnectServer),
        );
        push(
            "cancel-server".into(),
            "Cancel".into(),
            message(Message::CloseServer),
        );
        if !state.is_authenticated && server_lookup(state).is_none() {
            push(
                "phone-setup".into(),
                "Connect with phone".into(),
                message(Message::Phone(phone::Message::SetUp)),
            );
        }
        if state
            .domains
            .ui
            .state
            .tenfoot_shell
            .access
            .server
            .as_ref()
            .is_some_and(|draft| draft.lookup.is_some())
        {
            actions[0].label = "Looking up…".into();
            actions[0].message = None;
        }
        actions.extend(
            lifecycle_actions(state)
                .into_iter()
                .filter(|action| action.key == "quit"),
        );
        return actions;
    }
    let flow = if lifecycle_screen(state) {
        None
    } else {
        Some(&state.domains.auth.state.auth_flow)
    };
    if matches!(
        flow,
        Some(
            AuthenticationFlow::SelectingUser { .. }
                | AuthenticationFlow::PreAuthLogin { loading: false, .. }
        )
    ) && state.connection.player_sign_in_url().is_some()
    {
        push(
            "provider".into(),
            "Use provider".into(),
            DomainMessage::Auth(AuthMessage::UseProvider),
        );
    }
    match flow {
        Some(AuthenticationFlow::SignInCode {
            loading: false,
            remember_device,
            ..
        }) => {
            push(
                "remember".into(),
                format!(
                    "Remember this device · {}",
                    if *remember_device { "On" } else { "Off" }
                ),
                DomainMessage::Auth(AuthMessage::ToggleRememberDevice),
            );
            push(
                "sign-in".into(),
                "Sign in".into(),
                DomainMessage::Auth(AuthMessage::SubmitCredential),
            );
            push(
                "back".into(),
                "Back".into(),
                DomainMessage::Auth(AuthMessage::Back),
            );
        }
        Some(AuthenticationFlow::SelectingUser { users, .. }) => {
            for user in users {
                push(
                    user.id.to_string(),
                    user.display_name.clone(),
                    DomainMessage::Auth(AuthMessage::SelectUser(user.id)),
                );
            }
        }
        Some(AuthenticationFlow::PreAuthLogin {
            loading,
            remember_device,
            ..
        }) => {
            if !loading {
                push(
                    "remember".into(),
                    format!(
                        "Remember this device · {}",
                        if *remember_device { "On" } else { "Off" }
                    ),
                    DomainMessage::Auth(
                        AuthMessage::PreAuthToggleRememberDevice,
                    ),
                );
                push(
                    "sign-in".into(),
                    "Sign in".into(),
                    DomainMessage::Auth(AuthMessage::PreAuthSubmit),
                );
            }
        }
        Some(AuthenticationFlow::EnteringCredentials {
            loading,
            input_type,
            remember_device,
            ..
        }) => {
            if !loading {
                // A PIN keeps what was chosen with the password.
                if matches!(input_type, CredentialType::Password) {
                    push(
                        "remember".into(),
                        format!(
                            "Remember this device · {}",
                            if *remember_device { "On" } else { "Off" }
                        ),
                        DomainMessage::Auth(AuthMessage::ToggleRememberDevice),
                    );
                }
                push(
                    "sign-in".into(),
                    "Sign in".into(),
                    DomainMessage::Auth(AuthMessage::SubmitCredential),
                );
                if matches!(input_type, CredentialType::Pin { .. }) {
                    push(
                        "password".into(),
                        "Use password".into(),
                        DomainMessage::Auth(AuthMessage::UsePasswordLogin),
                    );
                }
                push(
                    "back".into(),
                    "Choose another account".into(),
                    DomainMessage::Auth(AuthMessage::BackToUserSelection),
                );
            }
        }
        Some(AuthenticationFlow::SettingUpPin {
            purpose,
            loading: false,
            ..
        }) => {
            push(
                "save-pin".into(),
                if *purpose == Some(EnrollmentPurpose::VerifyExisting) {
                    "Verify PIN"
                } else {
                    "Save PIN"
                }
                .into(),
                DomainMessage::Auth(AuthMessage::SubmitPin),
            );
            push(
                "skip-pin".into(),
                "Skip for now".into(),
                DomainMessage::Auth(AuthMessage::Back),
            );
        }
        _ => {}
    }
    if phone::allowed(state) {
        push("phone-sign-in".into(), "Sign in with phone".into(),
             message(Message::Phone(phone::Message::SignIn)));
    } else if lifecycle_screen(state) && !state.is_authenticated
        && state.connection.offers(ferrex_presentation::connection_lifecycle::ConnectionActionKind::ChangeServer) {
        push("phone-setup".into(), "Connect with phone".into(),
             message(Message::Phone(phone::Message::SetUp)));
    }
    push(
        "desktop".into(),
        "Desktop mode".into(),
        shell(UiShellMessage::ToggleInterfaceMode),
    );
    // The lifecycle's recovery actions (D6), with Desktop mode before Quit.
    let desktop = actions.pop();
    let mut listed = lifecycle_actions(state);
    let quit = listed
        .iter()
        .position(|action| action.key == "quit")
        .map(|index| listed.remove(index));
    actions.extend(listed);
    if !super::NATIVE_TV {
        actions.extend(desktop);
    }
    actions.extend(quit);
    actions
}
fn action_key(action: &Action) -> SemanticFocusKey {
    SemanticFocusKey::new("access-actions", &action.key, "activate")
}
fn scene(state: &State) -> String {
    if let Some(phone) = &state.domains.ui.state.tenfoot_shell.access.phone {
        return format!("phone:{}", phone.visit);
    }
    if let Some(visit) = server_visit(state) {
        return format!("server-selection:{visit}");
    }
    if lifecycle_screen(state) {
        return format!(
            "connection:{:?}",
            state.connection.state().map(std::mem::discriminant)
        );
    }
    match &state.domains.auth.state.auth_flow {
        AuthenticationFlow::EnteringCredentials {
            user, input_type, ..
        } => format!("credentials:{}:{input_type:?}", user.id),
        AuthenticationFlow::SettingUpPin { user, .. } => {
            format!("setup-pin:{}", user.id)
        }
        flow => format!("access:{:?}", std::mem::discriminant(flow)),
    }
}
pub fn synchronize(state: &mut State) {
    let scene = scene(state);
    let fields = fields(state);
    let actions = actions(state);
    let retained = &mut state.domains.ui.state.tenfoot_shell.access;
    if retained.scene != scene {
        *retained = StateData {
            server: retained.server.take(),
            phone: retained.phone.take(),
            scene: scene.clone(),
            ..Default::default()
        };
    }
    if retained
        .keyboard
        .is_some_and(|field| !fields.contains(&field))
    {
        retained.keyboard = None;
        retained.focus.pop_modal();
    }
    let mut targets = fields
        .iter()
        .enumerate()
        .map(|(index, field)| {
            SpatialFocusable::new(
                field.key(),
                FocusRect::new(0.0, index as f32 * 96.0, 700.0, 76.0),
            )
        })
        .collect::<Vec<_>>();
    targets.extend(actions.iter().enumerate().map(|(index, action)| {
        SpatialFocusable::new(
            action_key(action),
            FocusRect::new(
                0.0,
                (index + fields.len()) as f32 * 96.0,
                700.0,
                76.0,
            ),
        )
    }));
    retained.focus.register(scene, targets);
}

fn keyboard_rows(state: &State) -> Vec<Vec<String>> {
    let retained = &state.domains.ui.state.tenfoot_shell.access;
    let symbols = retained.symbols;
    let rows = if symbols {
        vec!["!@#$%^&*()", "-_=+[]{};:", "'\"\\|,./?<>"]
    } else {
        vec!["1234567890", "qwertyuiop", "asdfghjkl", "zxcvbnm"]
    };
    let mut rows = rows
        .into_iter()
        .map(|row| {
            row.chars()
                .map(|c| {
                    if retained.uppercase {
                        c.to_ascii_uppercase().to_string()
                    } else {
                        c.to_string()
                    }
                })
                .collect()
        })
        .collect::<Vec<Vec<String>>>();
    rows.push(
        ["aA", "Symbols", "Space", "⌫", "Done"]
            .into_iter()
            .map(String::from)
            .collect(),
    );
    rows
}
fn register_keyboard(state: &mut State, push: bool) {
    let rows = keyboard_rows(state);
    let targets = rows
        .iter()
        .enumerate()
        .flat_map(|(y, row)| {
            row.iter().enumerate().map(move |(x, label)| {
                SpatialFocusable::new(
                    SemanticFocusKey::new(
                        format!("keyboard-row:{y}"),
                        label,
                        "key",
                    ),
                    FocusRect::new(
                        x as f32 * 80.0,
                        y as f32 * 80.0,
                        70.0,
                        70.0,
                    ),
                )
            })
        })
        .collect();
    let retained = &mut state.domains.ui.state.tenfoot_shell.access;
    if push {
        retained.focus.push_modal("access-keyboard", targets);
    } else {
        retained.focus.register("access-keyboard", targets);
    }
}

fn reveal_focus(state: &mut State) -> Task<DomainMessage> {
    let retained = &state.domains.ui.state.tenfoot_shell.access;
    let Some(key) = retained.focus.focused().cloned() else {
        return Task::none();
    };
    let visit = keyboard_visit(state);
    let id = if visit.is_some() {
        Id::from(KEYBOARD_SCROLL_ID)
    } else {
        retained.scrollable_id.clone()
    };
    input_focus::measure_reveal(state, input_focus::reveal_id(&key), id).map(
        move |measurement| {
            message(Message::Revealed {
                key: key.clone(),
                keyboard_visit: visit,
                measurement,
            })
        },
    )
}

fn reveal_editor(state: &State, field: Field) -> Task<DomainMessage> {
    let Some(visit) = keyboard_visit(state) else {
        return Task::none();
    };
    let id = state
        .domains
        .ui
        .state
        .tenfoot_shell
        .access
        .scrollable_id
        .clone();
    input_focus::measure_reveal(state, input_focus::reveal_id(&field.key()), id)
        .map(move |measurement| {
            message(Message::EditorRevealed {
                field,
                visit,
                measurement,
            })
        })
}

pub fn update(state: &mut State, input: Message) -> DomainUpdateResult {
    if !state.interface_mode.is_tenfoot()
        || (!active(state) && !matches!(input, Message::OpenServer))
    {
        return DomainUpdateResult::task(Task::none());
    }
    synchronize(state);
    // A phone screen owns input. Late keyboard edits and lookup callbacks
    // from the underlying form do not belong to this visit.
    if state.domains.ui.state.tenfoot_shell.access.phone.is_some()
        && !matches!(
            &input,
            Message::Phone(_)
                | Message::Input(_)
                | Message::ActivateAction { .. }
                | Message::Scrolled(_)
                | Message::Revealed { .. }
                | Message::CloseKeyboard
                | Message::CloseServer
        )
    {
        return DomainUpdateResult::task(Task::none());
    }
    match input {
        Message::Phone(event) => {
            let result = phone::update(state, event);
            synchronize(state);
            input_focus::synchronize(state);
            result
        }
        Message::OpenServer => {
            let mut picker = DomainUpdateResult::task(Task::none());
            if !server_editing(state) {
                // This editor is the lifecycle's server picker (D6).
                let (opened, result) = crate::connection::open_picker(state);
                if !opened {
                    return result;
                }
                picker = result;
                let retained = &mut state.domains.ui.state.tenfoot_shell.access;
                retained.server = Some(ServerDraft {
                    value: state.selected_endpoint.clone(),
                    visit: uuid::Uuid::new_v4(),
                    lookup: None,
                });
                retained.keyboard = None;
                retained.focus = Default::default();
            }
            synchronize(state);
            input_focus::synchronize(state);
            DomainUpdateResult::with_events(
                Task::batch([
                    picker.task,
                    input_focus::main(
                        Field::Server.id(&state.domains.auth.state.auth_flow),
                    ),
                ]),
                picker.events,
            )
        }
        Message::CloseServer => {
            let picker = crate::connection::picker_cancelled(state);
            let retained = &mut state.domains.ui.state.tenfoot_shell.access;
            retained.server = None;
            retained.keyboard = None;
            retained.keyboard_visit = uuid::Uuid::new_v4();
            retained.focus = Default::default();
            synchronize(state);
            if let Some(opener) = actions(state)
                .iter()
                .find(|action| action.key == "server")
                .map(action_key)
            {
                state
                    .domains
                    .ui
                    .state
                    .tenfoot_shell
                    .access
                    .focus
                    .focus(opener);
            }
            input_focus::synchronize(state);
            DomainUpdateResult::with_events(
                Task::batch([
                    picker.task,
                    if state.is_authenticated {
                        Task::none()
                    } else {
                        reveal_focus(state)
                    },
                ]),
                picker.events,
            )
        }
        Message::ConnectServer => {
            let Some((value, visit, lookup)) = state
                .domains
                .ui
                .state
                .tenfoot_shell
                .access
                .server
                .as_ref()
                .map(|draft| (draft.value.clone(), draft.visit, draft.lookup))
            else {
                return DomainUpdateResult::task(Task::none());
            };
            if lookup.is_some() {
                return DomainUpdateResult::task(Task::none());
            }
            if let Err(error) =
                ferrex_connect::discovery::validate_chooser_input(&value)
            {
                state.endpoint.error = Some(error.to_string());
                return DomainUpdateResult::task(Task::none());
            }
            if ferrex_connect::discovery::is_directory_connection_link(&value) {
                let Some(picker) = state.connection.picker_token() else {
                    return DomainUpdateResult::task(Task::none());
                };
                let request = uuid::Uuid::new_v4();
                state
                    .domains
                    .ui
                    .state
                    .tenfoot_shell
                    .access
                    .server
                    .as_mut()
                    .unwrap()
                    .lookup = Some(request);
                state.endpoint.error = None;
                let task = Task::perform(
                    async move {
                        ferrex_connect::NativeConnection::resolve_link(value).await.and_then(|descriptor| descriptor.to_link())
                        .map_err(|_| "Could not look up that connection. Check the code link or ask the owner for a new one.".to_owned())
                    },
                    move |result| {
                        message(Message::ServerResolved {
                            visit,
                            request,
                            picker,
                            result,
                        })
                    },
                );
                return DomainUpdateResult::task(crate::endpoint::fence(
                    task,
                    state.connection.epoch(),
                ));
            }
            let normalize = ferrex_player_api::ApiClient::normalize_profile;
            let same_address = normalize(&value)
                .ok()
                .zip(normalize(&state.selected_endpoint).ok())
                .is_some_and(|(draft, current)| draft == current);
            if same_address {
                // The current address: no choice was made (D6), as Cancel.
                return update(state, Message::CloseServer);
            }
            // Validation, retirement and replacement remain with Select.
            DomainUpdateResult::task(Task::done(DomainMessage::Endpoint(
                crate::endpoint::Message::Select(value),
            )))
        }
        Message::ServerResolved {
            visit,
            request,
            picker,
            result,
        } => {
            if state.connection.picker_token() != Some(picker)
                || !state
                    .domains
                    .ui
                    .state
                    .tenfoot_shell
                    .access
                    .server
                    .as_ref()
                    .is_some_and(|draft| {
                        draft.visit == visit && draft.lookup == Some(request)
                    })
            {
                return DomainUpdateResult::task(Task::none());
            }
            match result {
                Ok(destination) => DomainUpdateResult::task(Task::done(
                    DomainMessage::Endpoint(
                        crate::endpoint::Message::SelectForPicker {
                            destination,
                            picker,
                            request,
                        },
                    ),
                )),
                Err(error) => {
                    state
                        .domains
                        .ui
                        .state
                        .tenfoot_shell
                        .access
                        .server
                        .as_mut()
                        .unwrap()
                        .lookup = None;
                    state.endpoint.error = Some(error);
                    DomainUpdateResult::task(Task::none())
                }
            }
        }
        Message::ServerTyped { visit, value } => {
            if server_visit(state) == Some(visit) {
                state.domains.ui.state.tenfoot_shell.access.native_editor =
                    true;
                edit_field(state, Field::Server, value)
            } else {
                DomainUpdateResult::task(Task::none())
            }
        }

        Message::Scrolled(viewport) => {
            let retained = &mut state.domains.ui.state.tenfoot_shell.access;
            retained.scroll_y = viewport.absolute_offset().y;
            retained.viewport_height = viewport.bounds().height;
            DomainUpdateResult::task(Task::none())
        }
        Message::FocusField(field) => {
            let keyboard = state.domains.ui.state.tenfoot_shell.access.keyboard;
            if keyboard.is_some() && keyboard != Some(field) {
                return update(state, Message::OpenKeyboard(field));
            }
            state.domains.ui.state.tenfoot_shell.access.native_editor = true;
            if keyboard.is_none() {
                state
                    .domains
                    .ui
                    .state
                    .tenfoot_shell
                    .access
                    .focus
                    .focus(field.key());
            }
            DomainUpdateResult::task(Task::none())
        }
        Message::Typed { field, value } => {
            if field_value(state, field).is_none() {
                return DomainUpdateResult::task(Task::none());
            }
            state.domains.ui.state.tenfoot_shell.access.native_editor = true;
            let keyboard = state.domains.ui.state.tenfoot_shell.access.keyboard;
            if keyboard.is_none() {
                state
                    .domains
                    .ui
                    .state
                    .tenfoot_shell
                    .access
                    .focus
                    .focus(field.key());
            }
            let edit = edit_field(state, field, value).task;
            let focus = if keyboard.is_some() && keyboard != Some(field) {
                update(state, Message::OpenKeyboard(field)).task
            } else {
                Task::none()
            };
            DomainUpdateResult::task(Task::batch([edit, focus]))
        }
        Message::Revealed {
            key,
            keyboard_visit: visit,
            measurement,
        } => {
            if !measurement.is_current(state)
                || keyboard_visit(state) != visit
                || state.domains.ui.state.tenfoot_shell.access.focus.focused()
                    != Some(&key)
            {
                return DomainUpdateResult::task(Task::none());
            }
            if visit.is_some() {
                return DomainUpdateResult::task(
                    measurement.apply(state, Id::from(KEYBOARD_SCROLL_ID)),
                );
            }
            let retained = &mut state.domains.ui.state.tenfoot_shell.access;
            retained.scroll_y = measurement.y;
            retained.viewport_height = measurement.viewport_height;
            let id = retained.scrollable_id.clone();
            DomainUpdateResult::task(measurement.apply(state, id))
        }
        Message::EditorLayoutReady {
            field,
            visit,
            generation,
        } => {
            let retained = &state.domains.ui.state.tenfoot_shell.access;
            if retained.keyboard != Some(field)
                || retained.keyboard_visit != visit
                || generation != state.focus.input_generation()
            {
                return DomainUpdateResult::task(Task::none());
            }
            DomainUpdateResult::task(Task::batch([
                reveal_editor(state, field),
                reveal_focus(state),
            ]))
        }
        Message::EditorRevealed {
            field,
            visit,
            measurement,
        } => {
            let retained = &mut state.domains.ui.state.tenfoot_shell.access;
            if retained.keyboard != Some(field)
                || retained.keyboard_visit != visit
            {
                return DomainUpdateResult::task(Task::none());
            }
            let id = retained.scrollable_id.clone();
            if !measurement.is_current(state) {
                return DomainUpdateResult::task(Task::none());
            }
            state.domains.ui.state.tenfoot_shell.access.scroll_y =
                measurement.y;
            state.domains.ui.state.tenfoot_shell.access.viewport_height =
                measurement.viewport_height;
            DomainUpdateResult::task(measurement.apply(state, id))
        }
        Message::OpenKeyboard(field) => {
            if field_value(state, field).is_none() {
                return DomainUpdateResult::task(Task::none());
            }
            let retained = &mut state.domains.ui.state.tenfoot_shell.access;
            let push = retained.keyboard != Some(field);
            if push {
                if retained.keyboard.is_some() {
                    retained.focus.pop_modal();
                }
                retained.focus.focus(field.key());
                retained.keyboard_visit = uuid::Uuid::new_v4();
            }
            retained.keyboard = Some(field);
            retained.native_editor = true;
            register_keyboard(state, push);
            input_focus::synchronize(state);
            DomainUpdateResult::task(Task::batch([
                input_focus::main(
                    field.id(&state.domains.auth.state.auth_flow),
                ),
                reveal_editor(state, field),
                reveal_focus(state),
            ]))
        }
        Message::CloseKeyboard => {
            let field = state.domains.ui.state.tenfoot_shell.access.keyboard;
            state.domains.ui.state.tenfoot_shell.access.keyboard = None;
            state.domains.ui.state.tenfoot_shell.access.native_editor = true;
            state.domains.ui.state.tenfoot_shell.access.keyboard_visit =
                uuid::Uuid::new_v4();
            state
                .domains
                .ui
                .state
                .tenfoot_shell
                .access
                .focus
                .pop_modal();
            input_focus::synchronize(state);
            DomainUpdateResult::task(Task::batch([
                field
                    .map(|field| {
                        input_focus::main(
                            field.id(&state.domains.auth.state.auth_flow),
                        )
                    })
                    .unwrap_or_else(Task::none),
                reveal_focus(state),
            ]))
        }
        Message::BoundKey { field, visit, key } => {
            let retained = &state.domains.ui.state.tenfoot_shell.access;
            if retained.keyboard != Some(field)
                || retained.keyboard_visit != visit
            {
                return DomainUpdateResult::task(Task::none());
            }
            update(state, Message::Key(key))
        }
        Message::ActivateAction {
            scene: expected,
            generation,
            key,
        } => {
            if expected != scene(state)
                || generation != state.focus.input_generation()
            {
                return DomainUpdateResult::task(Task::none());
            }
            let Some(press) = actions(state)
                .into_iter()
                .find(|action| action_key(action) == key)
                .and_then(|action| action.message)
            else {
                return DomainUpdateResult::task(Task::none());
            };
            let _ = update(state, Message::CloseKeyboard);
            state.domains.ui.state.tenfoot_shell.access.focus.focus(key);
            DomainUpdateResult::task(Task::done(press))
        }
        Message::Key(key) => {
            let Some(field) =
                state.domains.ui.state.tenfoot_shell.access.keyboard
            else {
                return DomainUpdateResult::task(Task::none());
            };
            let Some(row) = keyboard_rows(state)
                .iter()
                .position(|row| row.contains(&key))
            else {
                return DomainUpdateResult::task(Task::none());
            };
            state.domains.ui.state.tenfoot_shell.access.native_editor = false;
            state.domains.ui.state.tenfoot_shell.access.focus.focus(
                SemanticFocusKey::new(
                    format!("keyboard-row:{row}"),
                    &key,
                    "key",
                ),
            );
            if key == "Done" {
                return update(state, Message::CloseKeyboard);
            }
            if key == "aA" || key == "Symbols" {
                let retained = &mut state.domains.ui.state.tenfoot_shell.access;
                if key == "aA" {
                    retained.uppercase = !retained.uppercase;
                } else {
                    retained.symbols = !retained.symbols;
                }
                register_keyboard(state, false);
                return DomainUpdateResult::task(Task::none());
            }
            let edit = if key == "⌫" {
                QueryEdit::Backspace
            } else if key == "Space" {
                QueryEdit::Insert(" ".into())
            } else {
                QueryEdit::Insert(key)
            };
            let generation = state.focus.input_generation();
            let Some(window) = state.windows.get(WindowKind::Main) else {
                return DomainUpdateResult::task(Task::none());
            };
            DomainUpdateResult::task(
                iced::advanced::widget::operate(
                    iced::advanced::widget::operation::scope(
                        input_focus::scope_id(window, generation),
                        Box::new(editable_input::edit(
                            field.id(&state.domains.auth.state.auth_flow),
                            edit,
                        )),
                    ),
                )
                .map(move |edit| {
                    message(Message::Edited {
                        generation,
                        field,
                        edit,
                    })
                }),
            )
        }
        Message::Edited {
            generation,
            field,
            edit,
        } => {
            if generation != state.focus.input_generation()
                || field_value(state, field) != Some(edit.previous.as_str())
            {
                return DomainUpdateResult::task(Task::none());
            }
            edit_field(state, field, edit.value)
        }
        Message::Input(action) => match action {
            SpatialAction::Move(direction) => {
                if state
                    .domains
                    .ui
                    .state
                    .tenfoot_shell
                    .access
                    .keyboard
                    .is_some()
                {
                    state.domains.ui.state.tenfoot_shell.access.native_editor =
                        false;
                }
                state
                    .domains
                    .ui
                    .state
                    .tenfoot_shell
                    .access
                    .focus
                    .move_focus(direction);
                let key = state
                    .domains
                    .ui
                    .state
                    .tenfoot_shell
                    .access
                    .focus
                    .focused()
                    .cloned();
                // Release native text focus when moving to a command. This is a
                // navigation effect, never a response to a credential edit.
                let task = if state
                    .domains
                    .ui
                    .state
                    .tenfoot_shell
                    .access
                    .keyboard
                    .is_none()
                    && key
                        .as_ref()
                        .is_some_and(|key| key.region == "access-actions")
                {
                    Task::batch(fields(state).into_iter().map(|field| {
                        Task::done(DomainMessage::Focus(
                            crate::common::focus::FocusMessage::Request {
                                window: WindowKind::Main,
                                action: input_focus::Action::Release {
                                    target: field.id(&state
                                        .domains
                                        .auth
                                        .state
                                        .auth_flow),
                                },
                            },
                        ))
                    }))
                } else {
                    Task::none()
                };
                DomainUpdateResult::task(Task::batch([
                    task,
                    reveal_focus(state),
                ]))
            }
            SpatialAction::Activate => {
                let Some(key) = state
                    .domains
                    .ui
                    .state
                    .tenfoot_shell
                    .access
                    .focus
                    .focused()
                    .cloned()
                else {
                    return DomainUpdateResult::task(Task::none());
                };
                if state
                    .domains
                    .ui
                    .state
                    .tenfoot_shell
                    .access
                    .keyboard
                    .is_some()
                {
                    return update(state, Message::Key(key.entity));
                }
                if let Some(field) =
                    fields(state).into_iter().find(|field| field.key() == key)
                {
                    return update(state, Message::OpenKeyboard(field));
                }
                DomainUpdateResult::task(
                    actions(state)
                        .into_iter()
                        .find(|action| action_key(action) == key)
                        .and_then(|action| action.message)
                        .map_or_else(Task::none, Task::done),
                )
            }
            SpatialAction::Back => {
                if let Some(visit) = state
                    .domains
                    .ui
                    .state
                    .tenfoot_shell
                    .access
                    .phone
                    .as_ref()
                    .map(|session| session.visit)
                {
                    return update(
                        state,
                        Message::Phone(phone::Message::Cancel(visit)),
                    );
                }
                if state
                    .domains
                    .ui
                    .state
                    .tenfoot_shell
                    .access
                    .keyboard
                    .is_some()
                {
                    update(state, Message::CloseKeyboard)
                } else if server_editing(state) {
                    update(state, Message::CloseServer)
                } else {
                    update_auth(state, AuthMessage::Back)
                }
            }
            SpatialAction::Menu => {
                if let Some(field) = fields(state).first() {
                    update(state, Message::OpenKeyboard(*field))
                } else {
                    DomainUpdateResult::task(Task::none())
                }
            }
            _ => DomainUpdateResult::task(Task::none()),
        },
    }
}

pub fn view(state: &State) -> Element<'_, DomainMessage> {
    responsive(move |bounds| access_view(state, bounds)).into()
}

fn access_view(state: &State, bounds: Size) -> Element<'_, DomainMessage> {
    let sizes = &state.domains.ui.state.size_provider;
    let short =
        sizes.viewport(bounds.width, bounds.height).design_height < 360.0;
    if state.domains.ui.state.tenfoot_shell.access.phone.is_none()
        && !server_editing(state)
        && !lifecycle_screen(state)
        && matches!(
            state.domains.auth.state.auth_flow,
            AuthenticationFlow::FirstRunSetup { .. }
        )
    {
        // The setup wizard already owns a pinned footer and scrolling body.
        // Give it the real viewport instead of unbounding it inside Access's
        // sign-in scroll. Keep the existing native Access input isolation.
        let retained = &state.domains.ui.state.tenfoot_shell.access;
        let mut exits = row![].width(Length::Fill).spacing(sizes.spacing.sm);
        for action in actions(state) {
            let key = action_key(&action);
            exits = exits.push(
                container(
                    button(text(action.label).size(if short {
                        sizes.font.caption
                    } else {
                        sizes.scale_font(26.0)
                    }))
                    .padding(if short {
                        sizes.spacing.xs
                    } else {
                        sizes.scale(16.0)
                    })
                    .width(Length::Fill)
                    .on_press_maybe(action.message.is_some().then(|| {
                        message(Message::ActivateAction {
                            scene: scene(state),
                            generation: state.focus.input_generation(),
                            key: key.clone(),
                        })
                    }))
                    .style(control_style(
                        retained.focus.focused() == Some(&key),
                        sizes,
                    )),
                )
                .id(input_focus::reveal_id(&key))
                .width(Length::Fill),
            );
        }
        let wizard = crate::domains::ui::views::auth::view_auth(state);
        return modal_scope(
            Space::new().width(Length::Fill).height(Length::Fill),
            PinnedPanel::new(wizard, exits).spacing(sizes.spacing.xs),
            |key, modifiers, repeat, composing| {
                if composing
                    || modifiers.control()
                    || modifiers.alt()
                    || modifiers.logo()
                {
                    return None;
                }
                use iced::keyboard::{Key, key::Named};
                let action = match key {
                    Key::Named(Named::ArrowUp) => {
                        SpatialAction::Move(SpatialDirection::Up)
                    }
                    Key::Named(Named::ArrowDown) => {
                        SpatialAction::Move(SpatialDirection::Down)
                    }
                    Key::Named(Named::Enter) if !repeat => {
                        SpatialAction::Activate
                    }
                    Key::Named(Named::Escape) if !repeat => SpatialAction::Back,
                    Key::Named(Named::Enter | Named::Escape) => {
                        return Some(DomainMessage::NoOp);
                    }
                    Key::Named(Named::ContextMenu) if !repeat => {
                        SpatialAction::Menu
                    }
                    _ => return None,
                };
                Some(shell(UiShellMessage::TenFoot(
                    super::Message::WidgetInput { action, repeat },
                )))
            },
        );
    }
    let scale = sizes.scale;
    let retained = &state.domains.ui.state.tenfoot_shell.access;
    let fields = fields(state);
    let focused = retained.focus.focused().cloned();
    // Connecting, the recovery card or an access error: the connection
    // lifecycle's own copy (D6).
    let lifecycle = (!server_editing(state) && lifecycle_screen(state))
        .then(|| state.connection.view())
        .flatten();
    let title = if let Some(phone) = &retained.phone {
        phone.title().to_owned()
    } else if server_editing(state) {
        "Server".to_owned()
    } else if let Some(view) = lifecycle {
        view.status.short.clone()
    } else {
        match &state.domains.auth.state.auth_flow {
            AuthenticationFlow::LoadingUsers => "Loading accounts…".to_owned(),
            AuthenticationFlow::CheckingDevice { .. } => {
                "Checking device…".to_owned()
            }
            AuthenticationFlow::FirstRunSetup { .. } => {
                "Set up Ferrex".to_owned()
            }
            AuthenticationFlow::SelectingUser { .. } => {
                "Who's watching?".to_owned()
            }
            AuthenticationFlow::SignInCode { kind, .. } => match kind {
                CodeKind::Authenticator { username, .. } => {
                    format!("Verify sign-in for {username}")
                }
                CodeKind::Provider { .. } => {
                    "Sign in with your provider".to_owned()
                }
            },
            AuthenticationFlow::EnteringCredentials { user, .. } => {
                format!("Sign in as {}", user.display_name)
            }
            AuthenticationFlow::SettingUpPin {
                purpose: Some(EnrollmentPurpose::VerifyExisting),
                ..
            } => "Verify your PIN".to_owned(),
            AuthenticationFlow::SettingUpPin { .. } => {
                "Set up a PIN".to_owned()
            }
            _ => "Sign in".to_owned(),
        }
    };
    let mut form =
        column![text(title).size(sizes.scale_font(38.0))].spacing(16.0 * scale);
    if let Some(phone) = &retained.phone {
        form = form.push(phone.body(scale));
    } else if !server_editing(state) {
        form = form
            .push(text(state.connection_label()).size(sizes.scale_font(22.0)));
        if let Some(view) = lifecycle {
            form = form.push(
                text(
                    state
                        .connection_problem()
                        .unwrap_or(view.status.detail.as_str()),
                )
                .size(sizes.scale_font(22.0)),
            );
        }
    }
    let mut credential = Field::Credential.name();
    if retained.phone.is_none()
        && !server_editing(state)
        && lifecycle.is_none()
        && let AuthenticationFlow::SignInCode { kind, .. } =
            &state.domains.auth.state.auth_flow
    {
        let hint = match kind {
            CodeKind::Authenticator { .. } => {
                credential = "Authenticator or recovery code";
                "Enter the six digits from your authenticator or a recovery code.".to_owned()
            }
            CodeKind::Provider { url } => {
                credential = "Player code";
                format!(
                    "Open {url} in a browser and sign in. Enter the player code here within two minutes."
                )
            }
        };
        form = form.push(text(hint).size(sizes.scale_font(22.0)));
    }
    let error = if retained.phone.is_some() {
        None
    } else if server_editing(state) {
        state.endpoint.error.as_deref()
    } else {
        match &state.domains.auth.state.auth_flow {
            AuthenticationFlow::SelectingUser { error, .. }
            | AuthenticationFlow::PreAuthLogin { error, .. }
            | AuthenticationFlow::SignInCode { error, .. }
            | AuthenticationFlow::EnteringCredentials { error, .. }
            | AuthenticationFlow::SettingUpPin { error, .. } => {
                error.as_deref()
            }
            _ => None,
        }
    };
    form = form.push(ferrex_player_kit::field::guidance(
        &sizes.kit(),
        error.filter(|error| !error.trim().is_empty()),
    ));
    for field in fields.iter().copied() {
        let value = field_value(state, field).unwrap_or("");
        let input = editable_input::editable(
            text_input(
                if field == Field::Credential {
                    credential
                } else {
                    field.name()
                },
                value,
            )
            .id(field.id(&state.domains.auth.state.auth_flow))
            .on_input({
                let visit = server_visit(state);
                move |value| {
                    message(if field == Field::Server {
                        Message::ServerTyped {
                            visit: visit.expect("visible server draft"),
                            value,
                        }
                    } else {
                        Message::Typed { field, value }
                    })
                }
            })
            .secure(field != Field::Username && field != Field::Server)
            .style(crate::domains::ui::theme::TextInput::style())
            .padding(16.0 * scale)
            .size(sizes.scale_font(26.0))
            .width(Length::Fill),
            value,
            field.id(&state.domains.auth.state.auth_flow),
        );
        let has_focus = focused == Some(field.key());
        let input =
            native_focus::observe(input, message(Message::FocusField(field)));
        let control = container(
            row![
                input,
                button(text("Keyboard").size(sizes.scale_font(24.0)))
                    .padding(16.0 * scale)
                    .on_press(message(Message::OpenKeyboard(field)))
                    .style(control_style(has_focus, sizes))
            ]
            .spacing(12.0 * scale),
        );
        let control = control.id(input_focus::reveal_id(&field.key()));
        form = form.push(control);
    }
    for action in actions(state) {
        let action_focus = action_key(&action);
        let has_focus = focused == Some(action_focus.clone());
        let control = container(
            button(text(action.label).size(sizes.scale_font(26.0)))
                .padding(16.0 * scale)
                .width(Length::Fill)
                .on_press_maybe(action.message.is_some().then(|| {
                    message(Message::ActivateAction {
                        scene: scene(state),
                        generation: state.focus.input_generation(),
                        key: action_focus.clone(),
                    })
                }))
                .style(control_style(has_focus, sizes)),
        )
        .width(Length::Fill);
        let control = control.id(input_focus::reveal_id(&action_focus));
        form = form.push(control);
    }
    let mut keyboard = column![].spacing(8.0 * scale);
    if retained.keyboard.is_some() {
        for (index, keys) in keyboard_rows(state).into_iter().enumerate() {
            let mut keys_row = row![].spacing(8.0 * scale);
            for label in keys {
                let has_focus = focused
                    == Some(SemanticFocusKey::new(
                        format!("keyboard-row:{index}"),
                        &label,
                        "key",
                    ));
                let control = container(
                    button(
                        text(label.clone())
                            .size(sizes.scale_font(24.0))
                            .width(Length::Fill)
                            .center(),
                    )
                    .padding(12.0 * scale)
                    .width(Length::Fill)
                    .on_press(message(Message::BoundKey {
                        field: retained.keyboard.expect("visible keyboard"),
                        visit: retained.keyboard_visit,
                        key: label.clone(),
                    }))
                    .style(control_style(has_focus, sizes)),
                )
                .width(Length::Fill);
                let key = SemanticFocusKey::new(
                    format!("keyboard-row:{index}"),
                    &label,
                    "key",
                );
                let control = control.id(input_focus::reveal_id(&key));
                keys_row = keys_row.push(control);
            }
            keyboard = keyboard.push(keys_row);
        }
    } else {
        keyboard = keyboard.push(Space::new());
    }
    let form = scrollable(
        container(form).max_width(1100.0 * scale).padding(if short {
            8.0 * scale
        } else {
            32.0 * scale
        }),
    )
    .id(retained.scrollable_id.clone())
    .on_scroll(|viewport| message(Message::Scrolled(viewport)))
    .width(Length::Fill)
    .height(Length::Fill);
    // OpenKeyboard's task can measure the preceding, taller form layout.
    // Observe this actual post-layout viewport before measuring the editor.
    let form = super::components::measure::observe_height(
        form.into(),
        format!(
            "access-editor:{:?}:{}:{}:{:?}:{scale}",
            retained.keyboard,
            retained.keyboard_visit,
            state.focus.input_generation(),
            bounds
        ),
        0.0,
        move |_| {
            retained.keyboard.map(|field| {
                message(Message::EditorLayoutReady {
                    field,
                    visit: retained.keyboard_visit,
                    generation: state.focus.input_generation(),
                })
            })
        },
    );
    let keyboard = retained.keyboard.map(|_| {
        scrollable(container(keyboard).padding(8.0 * scale))
            .id(KEYBOARD_SCROLL_ID)
            .width(Length::Fill)
            .height(Length::Fill)
            .into()
    });
    let content =
        super::components::editor::with_keyboard(form, keyboard, bounds, scale);
    let content = container(content)
        .width(Length::Fill)
        .height(Length::Fill)
        .style(|_| container::Style {
            background: Some(tone::canvas().into()),
            text_color: Some(word::text()),
            ..Default::default()
        });
    // Stable wrapper preserves the input tree when the keyboard opens/closes.
    modal_scope(
        Space::new().width(Length::Fill).height(Length::Fill),
        content,
        move |key, modifiers, repeat, composing| {
            if composing
                || modifiers.control()
                || modifiers.alt()
                || modifiers.logo()
            {
                return None;
            }
            use iced::keyboard::{Key, key::Named};
            let action = match key {
                Key::Named(Named::ArrowUp) => {
                    SpatialAction::Move(SpatialDirection::Up)
                }
                Key::Named(Named::ArrowDown) => {
                    SpatialAction::Move(SpatialDirection::Down)
                }
                Key::Named(Named::ArrowLeft) if retained.keyboard.is_some() => {
                    SpatialAction::Move(SpatialDirection::Left)
                }
                Key::Named(Named::ArrowRight)
                    if retained.keyboard.is_some() =>
                {
                    SpatialAction::Move(SpatialDirection::Right)
                }
                Key::Named(Named::Enter)
                    if retained.keyboard.is_some()
                        && retained.native_editor =>
                {
                    return None;
                }
                Key::Named(Named::Enter) if !repeat => SpatialAction::Activate,
                Key::Named(Named::Escape) if !repeat => SpatialAction::Back,
                Key::Named(Named::Enter | Named::Escape) => {
                    return Some(DomainMessage::NoOp);
                }
                Key::Named(Named::ContextMenu) if !repeat => {
                    SpatialAction::Menu
                }
                _ => return None,
            };
            Some(shell(UiShellMessage::TenFoot(
                super::Message::WidgetInput { action, repeat },
            )))
        },
    )
}

fn control_style(
    focused: bool,
    sizes: &crate::infra::design_tokens::SizeProvider,
) -> impl Fn(&iced::Theme, iced::widget::button::Status) -> iced::widget::button::Style
{
    ControlStyle::couch(sizes).button(
        ControlRole::Secondary,
        ControlState {
            focused,
            selected: false,
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        domains::auth::security::secure_credential::SecureCredential,
        state::InterfaceMode,
    };

    fn fixture() -> State {
        let mut state = State::new("http://127.0.0.1:9".into());
        state.interface_mode = InterfaceMode::TenFoot;
        state.domains.auth.state.auth_flow = AuthenticationFlow::PreAuthLogin {
            username: String::new(),
            password: SecureCredential::new("retained-password".into()),
            show_password: false,
            remember_device: false,
            error: None,
            loading: false,
        };
        state
    }

    fn signed_out_for_phone() -> State {
        let mut state = fixture();
        let flow = state.domains.auth.state.auth_flow.clone();
        crate::connection::testing::signed_out(&mut state);
        state.domains.auth.state.auth_flow = flow;
        state
    }

    fn check_phone_screen(state: &State, label: &'static str) {
        let mut ui = iced_test::Simulator::with_size(
            iced::Settings::default(),
            Size::new(1920.0, 1080.0),
            view(state),
        );
        let content = ui.find(label).unwrap().visible_bounds().unwrap();
        let cancel = ui.find("Cancel").unwrap().visible_bounds().unwrap();
        assert!(content.y + content.height <= cancel.y);
        assert!(cancel.y + cancel.height <= 1080.0);
        assert!(ui.find("Keyboard").is_err());
    }

    fn phone_visit(state: &State) -> Option<uuid::Uuid> {
        state
            .domains
            .ui
            .state
            .tenfoot_shell
            .access
            .phone
            .as_ref()
            .map(|session| session.visit)
    }

    #[tokio::test]
    async fn back_from_phone_sign_in_keeps_the_form_and_invalidates_late_approval()
     {
        use ferrex_player_auth::manager::television::{Failure, Progress};
        let mut state = signed_out_for_phone();
        assert!(actions(&state).iter().any(|a| a.key == "phone-sign-in"));
        drop(update(&mut state, Message::Phone(phone::Message::SignIn)));
        let first = phone_visit(&state).unwrap();
        assert!(fields(&state).is_empty());
        assert_eq!(actions(&state)[0].key, "cancel-phone");
        let code = "1P75FQA0";
        let message = Message::Phone(phone::Message::Status(
            first,
            Progress::Code {
                code: code.to_owned(),
                server: uuid::Uuid::new_v4(),
            },
        ));
        assert!(!format!("{message:?}").contains(code));
        drop(update(&mut state, message.clone()));
        assert!(
            !format!("{:?}", state.domains.ui.state.tenfoot_shell.access)
                .contains(code)
        );
        check_phone_screen(&state, "1P75  FQA0");
        drop(update(&mut state, Message::Input(SpatialAction::Back)));
        assert!(phone_visit(&state).is_none());
        assert_eq!(
            field_value(&state, Field::Credential),
            Some("retained-password")
        );
        drop(update(&mut state, Message::Phone(phone::Message::SignIn)));
        let next = phone_visit(&state).unwrap();
        assert_ne!(next, first);
        drop(update(&mut state, message));
        drop(update(
            &mut state,
            Message::Phone(phone::Message::Complete(
                first,
                Box::new(Err(Failure::Expired)),
            )),
        ));
        drop(update(
            &mut state,
            Message::Phone(phone::Message::Cancel(first)),
        ));
        assert_eq!(phone_visit(&state), Some(next));
        assert_eq!(actions(&state)[0].label, "Cancel");
        drop(update(
            &mut state,
            Message::Phone(phone::Message::Complete(
                next,
                Box::new(Err(Failure::Declined)),
            )),
        ));
        assert_eq!(actions(&state)[0].label, "Back");
        drop(update(&mut state, Message::Input(SpatialAction::Back)));
        assert!(phone_visit(&state).is_none());
    }

    #[tokio::test]
    async fn invite_belongs_to_the_picker_and_a_login_cannot_follow_a_new_server()
     {
        let mut state = signed_out_for_phone();
        drop(update(&mut state, Message::OpenServer));
        let picker = state.connection.picker_token().unwrap();
        assert!(actions(&state).iter().any(|a| a.key == "phone-setup"));
        drop(update(&mut state, Message::Phone(phone::Message::SetUp)));
        let visit = phone_visit(&state).unwrap();
        let invite = "ferrex://tv-setup/v1/example";
        let display =
            Message::Phone(phone::Message::Invite(visit, invite.into()));
        assert!(!format!("{display:?}").contains(invite));
        drop(update(&mut state, display.clone()));
        check_phone_screen(&state, "Connect with your phone");
        drop(update(&mut state, Message::Input(SpatialAction::Back)));
        assert_eq!(state.connection.picker_token(), Some(picker));
        assert!(server_editing(&state));
        drop(update(&mut state, display));
        assert!(phone_visit(&state).is_none());
        drop(update(&mut state, Message::CloseServer));
        drop(update(&mut state, Message::Phone(phone::Message::SignIn)));
        assert!(phone_visit(&state).is_some());
        let mut replacement = signed_out_for_phone();
        phone::transfer(
            &mut state,
            &mut replacement,
            "https://another.invalid",
        );
        assert!(phone_visit(&state).is_none());
        assert!(phone_visit(&replacement).is_none());
    }

    #[tokio::test]
    async fn first_run_phone_setup_closes_its_own_picker_on_back() {
        let mut state = fixture();
        crate::connection::testing::no_server(&mut state);
        assert!(actions(&state).iter().any(|a| a.key == "phone-setup"));
        assert!(!actions(&state).iter().any(|a| a.key == "phone-sign-in"));
        drop(update(&mut state, Message::Phone(phone::Message::SetUp)));
        let visit = phone_visit(&state).expect("phone setup from no server");
        assert!(state.connection.picker_token().is_some());
        drop(update(
            &mut state,
            Message::Phone(phone::Message::Failed(
                visit,
                "The invite expired.",
            )),
        ));
        assert_eq!(actions(&state)[0].label, "Back");
        drop(update(&mut state, Message::Input(SpatialAction::Back)));
        assert!(phone_visit(&state).is_none());
        assert!(!server_editing(&state));
        assert!(state.connection.picker_token().is_none());
        assert!(actions(&state).iter().any(|a| a.key == "phone-setup"));
    }

    #[tokio::test]
    async fn approved_phone_goes_through_existing_pin_enrollment_before_browsing()
     {
        let mut account = fixture();
        crate::connection::testing::sign_in(&mut account);
        let AuthenticationFlow::Authenticated { mut user, .. } =
            account.domains.auth.state.auth_flow.clone()
        else {
            panic!("fixture user");
        };
        // Admission sets this only after persisting the device sign-in.
        user.preferences.auto_login_enabled = true;
        let approved = ferrex_player_api::auth::PlayerAuthResult {
            user,
            permissions: Default::default(),
            device_has_pin: false,
            pin_enrollment: Some(EnrollmentPurpose::VerifyExisting),
        };
        let mut state = signed_out_for_phone();
        drop(update(&mut state, Message::Phone(phone::Message::SignIn)));
        let visit = phone_visit(&state).unwrap();
        drop(update(
            &mut state,
            Message::Phone(phone::Message::Complete(
                visit,
                Box::new(Ok(approved)),
            )),
        ));
        assert!(phone_visit(&state).is_none());
        assert!(!state.is_authenticated);
        assert!(!state.domains.auth.state.is_authenticated);
        assert!(matches!(
            state.domains.auth.state.auth_flow,
            AuthenticationFlow::SettingUpPin {
                purpose: Some(EnrollmentPurpose::VerifyExisting),
                ..
            }
        ));
        assert!(
            crate::domains::library::startup::SessionScope::capture(&state)
                .is_none()
        );
        assert!(actions(&state).iter().any(|a| a.label == "Verify PIN"));
        assert!(!actions(&state).iter().any(|a| a.key == "phone-sign-in"));
    }

    #[tokio::test]
    async fn remembering_is_offered_with_a_password_only() {
        let mut state = fixture();
        crate::connection::testing::sign_in(&mut state);
        let AuthenticationFlow::Authenticated { user, .. } =
            state.domains.auth.state.auth_flow.clone()
        else {
            panic!("signed in");
        };
        let mut offered = |input_type| {
            state.domains.auth.state.auth_flow =
                AuthenticationFlow::EnteringCredentials {
                    user: user.clone(),
                    input_type,
                    input: SecureCredential::new(String::new()),
                    show_password: false,
                    remember_device: false,
                    error: None,
                    attempts_remaining: None,
                    loading: false,
                };
            let actions = actions(&state);
            assert!(actions.iter().any(|action| action.key == "sign-in"));
            actions.iter().any(|action| action.key == "remember")
        };
        assert!(offered(CredentialType::Password));
        assert!(!offered(CredentialType::Pin {
            min_length: 4,
            max_length: 8,
        }));
    }

    #[tokio::test]
    async fn connection_lookup_cannot_outlive_a_controller_edit_or_visit() {
        let mut state = fixture();
        crate::connection::testing::signed_out(&mut state);
        drop(update(&mut state, Message::OpenServer));
        let visit = server_visit(&state).unwrap();
        drop(update(
            &mut state,
            Message::ServerTyped {
                visit,
                value:
                    "https://directory.invalid/ferrex-connect/join/0123456789"
                        .into(),
            },
        ));
        drop(update(&mut state, Message::ConnectServer));
        let request = state
            .domains
            .ui
            .state
            .tenfoot_shell
            .access
            .server
            .as_ref()
            .unwrap()
            .lookup
            .unwrap();
        let picker = state.connection.picker_token().unwrap();
        assert!(actions(&state)[0].message.is_none());
        assert!(
            actions(&state)[1].message.is_some(),
            "Cancel remains reachable"
        );
        let late = Message::ServerResolved {
            visit,
            request,
            picker,
            result: Ok("http://different.invalid".into()),
        };
        drop(edit_field(&mut state, Field::Server, "new draft".into()));
        assert!(
            iced_runtime::task::into_stream(
                update(&mut state, late.clone()).task
            )
            .is_none()
        );
        assert_eq!(field_value(&state, Field::Server), Some("new draft"));
        drop(update(&mut state, Message::CloseServer));
        drop(update(&mut state, Message::OpenServer));
        assert!(
            iced_runtime::task::into_stream(update(&mut state, late).task)
                .is_none()
        );
        assert_ne!(server_visit(&state), Some(visit));
        assert_eq!(state.selected_endpoint, "http://127.0.0.1:9");
    }

    #[tokio::test]
    async fn completion_access_keyboard_pointer_follows_its_key_and_rejects_old_visits()
     {
        let mut state = fixture();
        drop(update(&mut state, Message::OpenKeyboard(Field::Username)));
        let old = state.domains.ui.state.tenfoot_shell.access.keyboard_visit;
        let mut ui = iced_test::Simulator::with_size(
            iced::Settings::default(),
            iced::Size::new(1920.0, 1080.0),
            view(&state),
        );
        ui.click("q").unwrap();
        let messages = ui.into_messages().collect::<Vec<_>>();
        for message in messages {
            let DomainMessage::Ui(
                crate::domains::ui::messages::UiMessage::Shell(
                    UiShellMessage::TenFoot(super::super::Message::Access(
                        message,
                    )),
                ),
            ) = message
            else {
                panic!("Expected access keyboard action");
            };
            drop(update(&mut state, message));
        }
        assert_eq!(
            state
                .domains
                .ui
                .state
                .tenfoot_shell
                .access
                .focus
                .focused()
                .unwrap()
                .entity,
            "q"
        );
        drop(update(&mut state, Message::OpenKeyboard(Field::Credential)));
        let focus = state
            .domains
            .ui
            .state
            .tenfoot_shell
            .access
            .focus
            .focused()
            .cloned();
        drop(update(
            &mut state,
            Message::BoundKey {
                field: Field::Username,
                visit: old,
                key: "aA".into(),
            },
        ));
        assert!(!state.domains.ui.state.tenfoot_shell.access.uppercase);
        assert_eq!(
            state.domains.ui.state.tenfoot_shell.access.focus.focused(),
            focus.as_ref()
        );
        drop(update(&mut state, Message::CloseKeyboard));
        assert_eq!(
            state.domains.ui.state.tenfoot_shell.access.focus.focused(),
            Some(&Field::Credential.key())
        );
        drop(update(&mut state, Message::OpenKeyboard(Field::Username)));
        drop(update(
            &mut state,
            Message::BoundKey {
                field: Field::Username,
                visit: old,
                key: "aA".into(),
            },
        ));
        assert!(!state.domains.ui.state.tenfoot_shell.access.uppercase);
        assert_eq!(
            field_value(&state, Field::Credential),
            Some("retained-password")
        );
    }

    #[tokio::test]
    async fn remote_edits_use_canonical_auth_values_and_reject_stale_widget_results()
     {
        let mut state = fixture();
        let _ = update(
            &mut state,
            Message::Typed {
                field: Field::Username,
                value: "viewer".into(),
            },
        );
        assert_eq!(field_value(&state, Field::Username), Some("viewer"));
        let generation = state.focus.input_generation();
        let _ = update(
            &mut state,
            Message::Edited {
                generation: generation + 1,
                field: Field::Credential,
                edit: EditOutcome {
                    previous: "retained-password".into(),
                    value: "stale replacement".into(),
                },
            },
        );
        assert_eq!(
            field_value(&state, Field::Credential),
            Some("retained-password")
        );
        let _ = update(
            &mut state,
            Message::Edited {
                generation,
                field: Field::Credential,
                edit: EditOutcome {
                    previous: "different draft".into(),
                    value: "stale replacement".into(),
                },
            },
        );
        assert_eq!(
            field_value(&state, Field::Credential),
            Some("retained-password")
        );
    }

    /// D6: Connect on the current address makes no choice. The picker is
    /// reported `Cancelled` and the editor closes, as on the desktop.
    #[tokio::test]
    async fn connect_on_the_current_address_cancels_the_server_picker() {
        let mut state = fixture();
        crate::connection::testing::signed_out(&mut state);
        drop(update(&mut state, Message::OpenServer));
        assert!(server_editing(&state));
        assert!(state.connection.picker_open());
        drop(update(&mut state, Message::ConnectServer));
        assert!(!server_editing(&state));
        assert!(!state.connection.picker_open());
    }

    #[tokio::test]
    async fn access_keyboard_debug_redacts_input_and_back_keeps_the_credentials()
     {
        let mut state = fixture();
        let _ = update(&mut state, Message::OpenKeyboard(Field::Credential));
        let _ = update(&mut state, Message::Input(SpatialAction::Back));
        assert!(
            state
                .domains
                .ui
                .state
                .tenfoot_shell
                .access
                .keyboard
                .is_none()
        );
        assert_eq!(
            field_value(&state, Field::Credential),
            Some("retained-password")
        );
        let debug = format!(
            "{:?}",
            Message::Typed {
                field: Field::Credential,
                value: "private secret".into()
            }
        );
        assert!(!debug.contains("private secret"));
    }
}
