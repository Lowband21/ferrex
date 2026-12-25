//! Bind the existing keyboard to a current native editor, never to a copied draft.
use crate::{
    common::{
        editable_input, input_focus,
        messages::{ContentTaskAuthority, DomainMessage, DomainUpdateResult},
    },
    domains::{
        search::{
            SearchMessage,
            keyboard::{
                TenFootKeyboardAction, TenFootKeyboardDirection,
                TenFootKeyboardKey, TenFootKeyboardState,
            },
        },
        ui::{
            exploration,
            messages::UiMessage,
            search_sessions::{self, Route},
            types::ViewState,
        },
    },
    state::State,
};
use ferrex_core::{
    api::types::semantic_discovery::DiscoveryRefinementTarget,
    player_prelude::MediaID,
};
use iced::{Task, widget::Id};
use uuid::Uuid;

pub const TOGGLE_ID: &str = "tenfoot-search-edit";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Field {
    Query,
    Instruction,
    Quality,
    SaveTitle,
    FailedPrompt,
}
impl Field {
    pub const ALL: [Self; 5] = [
        Self::Query,
        Self::Instruction,
        Self::Quality,
        Self::SaveTitle,
        Self::FailedPrompt,
    ];
    pub fn id(self) -> Id {
        Id::from(match self {
            Self::Query => {
                crate::domains::ui::windows::focus::SEARCH_WINDOW_INPUT_ID
            }
            Self::Instruction => exploration::view::REFINEMENT_INPUT,
            Self::Quality => exploration::view::QUALITY_INPUT,
            Self::SaveTitle => exploration::view::SAVE_TITLE_INPUT,
            Self::FailedPrompt => exploration::view::FAILED_INPUT,
        })
    }
    pub fn from_id(id: &Id) -> Option<Self> {
        [
            Self::Query,
            Self::Instruction,
            Self::Quality,
            Self::SaveTitle,
            Self::FailedPrompt,
        ]
        .into_iter()
        .find(|field| field.id() == *id)
    }
}

#[derive(Debug)]
pub struct StateData {
    binding: Option<Token>,
    visit: Uuid,
    open: bool,
    keys_focused: bool,
}
impl Default for StateData {
    fn default() -> Self {
        Self {
            binding: None,
            visit: Uuid::new_v4(),
            open: false,
            keys_focused: false,
        }
    }
}

/// Values are authority/lifetime guards only; no user text or editor state.
#[derive(Clone, Debug)]
pub struct Token {
    pub field: Field,
    visit: Uuid,
    session: Uuid,
    workspace: search_sessions::Workspace,
    input_generation: u64,
    search_generation: u64,
    authority: ContentTaskAuthority,
    editor: Editor,
}
#[derive(Clone, Debug, PartialEq, Eq)]
struct Editor {
    epoch: Uuid,
    request: Option<Uuid>,
    proposal: Option<(Uuid, Uuid, Option<String>)>,
    quality: Option<MediaID>,
    failed: Option<(Uuid, Uuid, Uuid, String)>,
}
fn editor(state: &State, field: Field) -> Editor {
    let e = &state.domains.ui.state.exploration;
    let j = e.journal.as_ref();
    Editor {
        epoch: e.epoch,
        request: j.and_then(|j| j.current_request),
        proposal: e.displayed().map(|op| {
            (
                op.record.proposal_id,
                op.record.run_id,
                op.proposal_revision.clone(),
            )
        }),
        quality: if field == Field::Quality {
            j.and_then(|j| j.draft.as_ref()).and_then(|draft| {
                match &draft.target {
                    DiscoveryRefinementTarget::Quality { media_id, .. } => {
                        Some(*media_id)
                    }
                    _ => None,
                }
            })
        } else {
            None
        },
        failed: if field == Field::FailedPrompt {
            j.and_then(|j| j.failed_attempt.as_ref()).map(|f| {
                (
                    f.proposal_id,
                    f.run_id,
                    f.command.id(),
                    f.decision_revision.clone(),
                )
            })
        } else {
            None
        },
    }
}
pub fn available(state: &State) -> bool {
    state.interface_mode.is_tenfoot()
        && state.domains.search.state.presentation.is_open()
        && !matches!(
            state.domains.ui.state.view,
            ViewState::Search(Route::History)
        )
        && !state.domains.ui.state.search_sessions.confirm_clear
        && !state.domains.ui.state.collection_save.visible
        && !state.domains.ui.state.tenfoot_shell.confirm_sign_out
}
pub fn value(state: &State, field: Field) -> Option<&str> {
    if !available(state) {
        return None;
    }
    if field == Field::Query {
        let j = state.domains.ui.state.exploration.journal.as_ref();
        if j.is_some_and(|j| {
            j.draft.is_some()
                || j.save.is_some()
                || j.failed_attempt
                    .as_ref()
                    .is_some_and(|f| f.edited_prompt.is_some())
        }) {
            return None;
        }
        return Some(&state.domains.search.state.query);
    }
    exploration::view::keyboard_value(state, field)
}
pub fn capture(state: &State, field: Field) -> Option<Token> {
    value(state, field)?;
    Some(Token {
        field,
        visit: state.domains.ui.state.tenfoot_shell.search_keyboard.visit,
        session: state.domains.ui.state.search_sessions.active,
        workspace: state.domains.ui.state.search_sessions.workspace,
        input_generation: state.focus.input_generation(),
        search_generation: state.domains.search.state.generation,
        authority: ContentTaskAuthority::capture(state)
            .filter(|a| a.is_current(state))?,
        editor: editor(state, field),
    })
}
impl Token {
    fn current(&self, state: &State) -> bool {
        self.authority.is_current(state)
            && self.session == state.domains.ui.state.search_sessions.active
            && self.workspace
                == state.domains.ui.state.search_sessions.workspace
            && self.input_generation == state.focus.input_generation()
            && self.search_generation == state.domains.search.state.generation
            && self.editor == editor(state, self.field)
            && value(state, self.field).is_some()
    }
    fn active(&self, state: &State) -> bool {
        self.current(state)
            && state.domains.search.state.tenfoot_keyboard.is_open()
            && token(state).is_some_and(|current| {
                current.visit == self.visit && current.field == self.field
            })
    }
}
pub fn token(state: &State) -> Option<Token> {
    if !state.domains.search.state.tenfoot_keyboard.is_open() {
        return None;
    }
    if let Some(token) =
        &state.domains.ui.state.tenfoot_shell.search_keyboard.binding
    {
        return token.current(state).then(|| token.clone());
    }
    capture(state, Field::Query)
}
pub fn visit(state: &State) -> Option<Uuid> {
    token(state).map(|token| token.visit)
}

pub fn keys_focused(state: &State) -> bool {
    state
        .domains
        .ui
        .state
        .tenfoot_shell
        .search_keyboard
        .keys_focused
}

#[derive(Clone)]
pub enum Message {
    Open(Token),
    NativeEditor(Token),
    Submit(Token),
    Move(Token, TenFootKeyboardDirection),
    Activate(Token),
    Key(Token, TenFootKeyboardKey),
    Close(Token),
    Apply(Token, editable_input::EditOutcome),
}
impl std::fmt::Debug for Message {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("SearchKeyboardMessage")
    }
}
pub fn message(message: Message) -> DomainMessage {
    DomainMessage::Ui(
        super::UiShellMessage::TenFoot(
            super::tenfoot::Message::SearchKeyboard(message),
        )
        .into(),
    )
}
/// The leaf binds pointer keys at rendering time, including the visit guard.
pub fn key_message(state: &State, key: TenFootKeyboardKey) -> DomainMessage {
    token(state)
        .map(|token| message(Message::Key(token, key)))
        .unwrap_or(DomainMessage::NoOp)
}
pub fn close_message(state: &State) -> DomainMessage {
    token(state)
        .map(|token| message(Message::Close(token)))
        .unwrap_or(DomainMessage::NoOp)
}
pub fn is_key_id(id: &Id) -> bool {
    TenFootKeyboardState::rows()
        .iter()
        .enumerate()
        .any(|(row, keys)| {
            keys.iter().enumerate().any(|(column, _)| {
                *id == Id::from(format!("tenfoot-search-key:{row}:{column}"))
            })
        })
}
pub fn child(state: &State) -> Option<Field> {
    [
        Field::SaveTitle,
        Field::Quality,
        Field::Instruction,
        Field::FailedPrompt,
    ]
    .into_iter()
    .find(|field| value(state, *field).is_some())
}
pub fn back_child(state: &mut State) -> Option<DomainUpdateResult> {
    let command = match child(state)? {
        Field::SaveTitle => exploration::Message::CloseSave,
        Field::Instruction | Field::Quality => {
            exploration::Message::CloseRefine
        }
        Field::FailedPrompt => exploration::Message::CancelFailedEdit,
        Field::Query => return None,
    };
    Some(exploration::update(state, command))
}
pub fn input(
    state: &mut State,
    action: crate::common::focus::SpatialAction,
) -> Option<DomainUpdateResult> {
    use crate::common::focus::{SpatialAction, SpatialDirection};
    let token = token(state)?;
    let command = match action {
        SpatialAction::Move(direction) => Message::Move(
            token,
            match direction {
                SpatialDirection::Up => TenFootKeyboardDirection::Up,
                SpatialDirection::Down => TenFootKeyboardDirection::Down,
                SpatialDirection::Left => TenFootKeyboardDirection::Left,
                SpatialDirection::Right => TenFootKeyboardDirection::Right,
            },
        ),
        SpatialAction::Activate => Message::Activate(token),
        SpatialAction::Back => Message::Close(token),
        _ => return None,
    };
    Some(update(state, command))
}
pub fn key_label(state: &State, key: TenFootKeyboardKey) -> String {
    if key == TenFootKeyboardKey::Search
        && (token(state).is_some_and(|token| token.field != Field::Query)
            || search_sessions::editor_submit(state).is_none())
    {
        "Done".into()
    } else if key == TenFootKeyboardKey::Search
        && state.domains.ui.state.search_sessions.workspace.builder()
    {
        "Build".into()
    } else {
        key.label()
    }
}

/// Root mapping also binds already-released leaves before their additive
/// caller update arrives. Existing session/content envelopes remain intact.
pub fn bind_native_message(
    state: &State,
    command: DomainMessage,
) -> DomainMessage {
    match command {
        DomainMessage::Search(
            request @ (SearchMessage::ExecuteSearch | SearchMessage::Discover),
        ) => {
            if matches!(request, SearchMessage::Discover)
                != state.domains.ui.state.search_sessions.workspace.builder()
            {
                return DomainMessage::NoOp;
            }
            capture(state, Field::Query)
                .map(|token| message(Message::Submit(token)))
                .unwrap_or(DomainMessage::NoOp)
        }
        DomainMessage::ContentScoped {
            authority,
            message: inner,
        } => DomainMessage::ContentScoped {
            authority,
            message: Box::new(bind_native_message(state, *inner)),
        },
        DomainMessage::Ui(UiMessage::SearchSession(
            search_sessions::Message::Forward { id, message: inner },
        )) => DomainMessage::Ui(UiMessage::SearchSession(
            search_sessions::Message::Forward {
                id,
                message: Box::new(bind_native_message(state, *inner)),
            },
        )),
        DomainMessage::Search(SearchMessage::TenFootKeyboardPress(key)) => {
            key_message(state, key)
        }
        DomainMessage::Search(SearchMessage::TenFootKeyboardActivate) => {
            token(state)
                .map(|token| message(Message::Activate(token)))
                .unwrap_or(DomainMessage::NoOp)
        }
        DomainMessage::Search(SearchMessage::TenFootKeyboardMove(
            direction,
        )) => token(state)
            .map(|token| message(Message::Move(token, direction)))
            .unwrap_or(DomainMessage::NoOp),
        DomainMessage::Search(SearchMessage::HideTenFootKeyboard) => {
            token(state)
                .map(|token| message(Message::Close(token)))
                .unwrap_or(DomainMessage::NoOp)
        }
        DomainMessage::Search(SearchMessage::ShowTenFootKeyboard) => {
            capture(state, Field::Query)
                .map(|token| message(Message::Open(token)))
                .unwrap_or(DomainMessage::NoOp)
        }
        command => command,
    }
}
pub fn close(state: &mut State) -> DomainUpdateResult {
    let field = token(state).map(|token| token.field);
    invalidate(state);
    state.domains.search.state.tenfoot_keyboard.close();
    DomainUpdateResult::task(
        field
            .map(|field| input_focus::search(state, field.id()))
            .unwrap_or_else(Task::none),
    )
}
pub fn invalidate(state: &mut State) {
    let keyboard = &mut state.domains.ui.state.tenfoot_shell.search_keyboard;
    keyboard.binding = None;
    keyboard.visit = Uuid::new_v4();
    keyboard.open = false;
    keyboard.keys_focused = false;
}
pub fn synchronize(state: &mut State) {
    let invalid = state
        .domains
        .ui
        .state
        .tenfoot_shell
        .search_keyboard
        .binding
        .as_ref()
        .map_or_else(
            || {
                state.domains.search.state.tenfoot_keyboard.is_open()
                    && capture(state, Field::Query).is_none()
            },
            |binding| !binding.current(state),
        );
    let open = state.domains.search.state.tenfoot_keyboard.is_open();
    if invalid {
        state.domains.search.state.tenfoot_keyboard.close();
    }
    if invalid
        || (!open && state.domains.ui.state.tenfoot_shell.search_keyboard.open)
    {
        invalidate(state);
    } else {
        state.domains.ui.state.tenfoot_shell.search_keyboard.open = open;
    }
}
pub fn update(state: &mut State, command: Message) -> DomainUpdateResult {
    let none = || DomainUpdateResult::task(Task::none());
    match command {
        Message::Open(mut binding) => {
            if !binding.current(state)
                || binding.visit
                    != state
                        .domains
                        .ui
                        .state
                        .tenfoot_shell
                        .search_keyboard
                        .visit
            {
                return none();
            }
            binding.visit = Uuid::new_v4();
            let field = binding.field;
            let target =
                &mut state.domains.ui.state.tenfoot_shell.search_keyboard;
            target.visit = binding.visit;
            target.binding = (field != Field::Query).then_some(binding);
            target.open = true;
            target.keys_focused = false;
            state.domains.search.state.tenfoot_keyboard.open();
            DomainUpdateResult::task(input_focus::search(state, field.id()))
        }
        Message::NativeEditor(binding) => {
            if binding.active(state) {
                state
                    .domains
                    .ui
                    .state
                    .tenfoot_shell
                    .search_keyboard
                    .keys_focused = false;
            }
            none()
        }
        Message::Submit(binding) => {
            let open = state.domains.search.state.tenfoot_keyboard.is_open();
            if binding.field != Field::Query
                || !binding.current(state)
                || if open {
                    !binding.active(state)
                } else {
                    binding.visit
                        != state
                            .domains
                            .ui
                            .state
                            .tenfoot_shell
                            .search_keyboard
                            .visit
                }
            {
                return none();
            }
            let close = if open {
                close(state).task
            } else {
                Task::none()
            };
            // Only the exact editor visit may submit its destination's action.
            let Some(command) = search_sessions::editor_submit(state) else {
                return DomainUpdateResult::task(close);
            };
            let search =
                crate::domains::search::update::update(state, command).task;
            DomainUpdateResult::task(Task::batch([close, search]))
        }
        Message::Move(binding, direction) => {
            if binding.active(state) {
                state
                    .domains
                    .ui
                    .state
                    .tenfoot_shell
                    .search_keyboard
                    .keys_focused = true;
                state
                    .domains
                    .search
                    .state
                    .tenfoot_keyboard
                    .move_focus(direction);
            }
            none()
        }
        Message::Close(binding) => {
            if binding.active(state) {
                close(state)
            } else {
                none()
            }
        }
        Message::Activate(binding) => {
            let Some(key) =
                state.domains.search.state.tenfoot_keyboard.focused_key()
            else {
                return none();
            };
            update(state, Message::Key(binding, key))
        }
        Message::Key(binding, key) => {
            if !binding.active(state) {
                return none();
            }
            state
                .domains
                .ui
                .state
                .tenfoot_shell
                .search_keyboard
                .keys_focused = true;
            state.domains.search.state.tenfoot_keyboard.focus_key(key);
            match TenFootKeyboardState::action_for_key(key) {
                TenFootKeyboardAction::Edit(edit) => {
                    let Some(window) =
                        state.windows.get(input_focus::search_window(state))
                    else {
                        return none();
                    };
                    DomainUpdateResult::task(
                        iced::advanced::widget::operate(
                            iced::advanced::widget::operation::scope(
                                input_focus::scope_id(
                                    window,
                                    binding.input_generation,
                                ),
                                editable_input::edit(binding.field.id(), edit),
                            ),
                        )
                        .map(move |edit| {
                            message(Message::Apply(binding.clone(), edit))
                        }),
                    )
                }
                TenFootKeyboardAction::ExecuteSearch
                    if binding.field == Field::Query =>
                {
                    let closed = close(state);
                    let Some(command) = search_sessions::editor_submit(state)
                    else {
                        return closed;
                    };
                    let action = search_sessions::bind(
                        state.domains.ui.state.search_sessions.active,
                        DomainMessage::Search(command),
                    );
                    DomainUpdateResult::task(Task::batch([
                        closed.task,
                        Task::done(action),
                    ]))
                }
                TenFootKeyboardAction::ExecuteSearch
                | TenFootKeyboardAction::CloseKeyboard => close(state),
            }
        }
        Message::Apply(binding, edit) => {
            if !binding.active(state)
                || value(state, binding.field) != Some(edit.previous.as_str())
            {
                return none();
            }
            let command = match binding.field {
                Field::Query => {
                    return super::update_shell_ui(
                        state,
                        super::UiShellMessage::UpdateSearchQuery(edit.value),
                    );
                }
                Field::Instruction => {
                    exploration::Message::Instruction(edit.value)
                }
                Field::SaveTitle => exploration::Message::SaveTitle(edit.value),
                Field::FailedPrompt => {
                    exploration::Message::FailedPrompt(edit.value)
                }
                Field::Quality => {
                    let Some(media_id) = binding.editor.quality else {
                        return none();
                    };
                    exploration::Message::Target(
                        DiscoveryRefinementTarget::Quality {
                            media_id,
                            quality: edit.value,
                        },
                    )
                }
            };
            exploration::update(state, command)
        }
    }
}
