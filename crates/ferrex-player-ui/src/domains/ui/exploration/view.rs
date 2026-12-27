//! What is seen of a draft: how its request was understood, its picks, what
//! else was considered, and what can be changed about all of it.
use super::{Message, discovery_label, journal::Command, message};
mod editor;
mod options;
mod progress;
mod shelf;
mod status;
mod titles;
mod understood;
pub mod why;
use crate::{
    common::{editable_input::editable, messages::DomainMessage},
    domains::ui::{
        search_sessions::Route, shell_ui::search_keyboard::Field, theme,
        types::ViewState,
    },
    state::State,
};
pub use editor::inspector;
use ferrex_core::api::types::semantic_discovery::DiscoveryRefinementTarget;
use ferrex_model::MediaID;
use ferrex_player_kit::{
    Icon, Kit, Seam, Type, action, action::Action, field, height, icon_toggle,
    press::Press, tip, toggle, workbench::companion_seam,
};
use iced::{
    Element, Padding,
    font::Weight,
    widget::{Column, Id, container, text::IntoFragment, text_input},
};
pub use options::controls;
pub use shelf::{shelf, shelf_bounded};
pub use status::status;
pub use titles::{
    card_actions, considered, considered_actions, considered_confidence,
    considered_navigation,
};
pub use understood::{inline_review, interpretation};

pub const REFINEMENT_INPUT: &str = "exploration-refinement-input";
pub const SAVE_TITLE_INPUT: &str = "exploration-save-title-input";
pub const QUALITY_INPUT: &str = "exploration-quality-input";
pub const FAILED_INPUT: &str = "exploration-failed-prompt";

/// Between the picks and the form that turns them into a collection. Pushed
/// shut the form is only hidden, because it holds what somebody entered.
pub const SAVE_SEAM: Seam = companion_seam("search.save");

/// Whether the form for a collection was pushed shut. The television lays it
/// over the picks, without a seam.
pub fn hides_save(state: &State) -> bool {
    let journal = state.domains.ui.state.exploration.journal.as_ref();
    !state.interface_mode.is_tenfoot()
        && journal.is_some_and(|journal| journal.save.is_some())
        && state.domains.settings.panes.is_collapsed(&SAVE_SEAM)
}

pub(crate) fn keyboard_value(state: &State, field: Field) -> Option<&str> {
    let e = &state.domains.ui.state.exploration;
    let journal = e.journal.as_ref()?;
    if field == Field::FailedPrompt {
        return e
            .failed_actions_ready()
            .then(|| journal.failed_attempt.as_ref()?.edited_prompt.as_deref())
            .flatten();
    }
    if !is_showing(state) || !e.can_edit() {
        return None;
    }
    match field {
        Field::Instruction => Some(&journal.draft.as_ref()?.instruction),
        Field::Quality => match &journal.draft.as_ref()?.target {
            DiscoveryRefinementTarget::Quality { quality, .. } => Some(quality),
            _ => None,
        },
        Field::SaveTitle => Some(&journal.save.as_ref()?.title),
        _ => None,
    }
}

pub fn is_showing(state: &State) -> bool {
    let e = &state.domains.ui.state.exploration;
    state.domains.search.state.discovery.as_ref().map(|p| p.id)
        == e.displayed().map(|op| op.record.proposal_id)
        && e.displayed().is_some()
}

pub(super) fn progress_visible(state: &State) -> bool {
    let e = &state.domains.ui.state.exploration;
    !state.domains.ui.state.search_sessions.confirm_clear
        && !state.domains.ui.state.collection_save.visible
        && !state.domains.ui.state.tenfoot_shell.confirm_sign_out
        && state.domains.search.state.presentation.is_open()
        && (matches!(state.domains.ui.state.view, ViewState::Search(route)
            if route.session() == Some(state.domains.ui.state.search_sessions.active))
            || (state.interface_mode.is_tenfoot()
                && state.domains.search.state.presentation.is_overlay()
                && !matches!(
                    state.domains.ui.state.view,
                    ViewState::Search(Route::History)
                )))
        && (is_showing(state)
            || ((e.pending().is_some() || e.failed_attempt().is_some())
                && e.view_generation
                    == Some(state.domains.search.state.generation)))
}

/// The ID of the control that sends this. It stays the same while the word on
/// the control changes, so that it keeps the keyboard.
fn action_key(message: &Message, label: &str) -> String {
    let key = match message {
        Message::Keep(id) => format!("keep:{id}"),
        Message::Exclude(id) => format!("exclude:{id}"),
        Message::Select(id) => format!("select:{id}"),
        Message::SaveMember(id) => format!("save-member:{id}"),
        Message::SavePin(id) => format!("save-pin:{id}"),
        Message::Refine(Some(id)) => format!("refine:{id}"),
        Message::Refine(None) => "refine-remaining".into(),
        Message::AddConsidered(id) => format!("add-considered:{id}"),
        Message::InspectConsidered(id) => format!("inspect-considered:{id}"),
        Message::Target(target) => format!(
            "target:{}",
            ferrex_core::application::lab_selection::canonical_hash(target)
                .unwrap_or_default()
        ),
        Message::ConsideredSort(order) => format!("considered-sort:{order:?}"),
        Message::SelectionScope(value) => format!("selection-scope:{value}"),
        Message::BrowseConsidered(cursor) => {
            use sha2::Digest;
            format!(
                "considered-page:{:x}",
                sha2::Sha256::digest(cursor.as_deref().unwrap_or_default())
            )
        }
        Message::ReviewSave => "review-save".into(),
        Message::Create => "create".into(),
        Message::SubmitRefinement => "submit-refinement".into(),
        Message::Apply => "apply".into(),
        Message::Cancel => "cancel".into(),
        Message::CloseRefine => "close-refine".into(),
        Message::CloseSave => "close-save".into(),
        Message::Continue => "continue".into(),
        Message::Resume => "resume".into(),
        Message::CheckStatus => "check-status".into(),
        Message::Retry => "retry".into(),
        Message::CheckFailed => "check-failed".into(),
        Message::RetryFailed => "retry-failed".into(),
        Message::RetryFailedWithPrimary => "retry-failed-primary".into(),
        Message::EditFailed => "edit-failed".into(),
        Message::SubmitEditedFailed => "submit-edited-failed".into(),
        Message::CancelFailedEdit => "cancel-failed-edit".into(),
        Message::FailureDetails => "failure-details".into(),
        Message::RetryRestore => "retry-restore".into(),
        Message::EditInterpretation => "edit-interpretation".into(),
        Message::Start => "start".into(),
        Message::BuildOptions => "build-options".into(),
        Message::DiscoverPrimary => "discover-primary".into(),
        Message::CompareLocal => "compare-local".into(),
        Message::CompareHosted => "compare-hosted".into(),
        Message::AddConsideredPage => "add-considered-page".into(),
        Message::PreviousConsidered => "previous-considered".into(),
        Message::CloseConsidered => "close-considered".into(),
        Message::RefreshModels => "refresh-models".into(),
        _ => format!("control:{label}:{:?}", std::mem::discriminant(message)),
    };
    format!("exploration:{key}")
}

/// The name of a title of the draft, whether it was picked or only considered.
fn choice_title(state: &State, id: MediaID) -> String {
    let e = &state.domains.ui.state.exploration;
    let picks = e
        .current
        .as_ref()
        .and_then(|op| op.record.proposal.as_ref());
    picks
        .and_then(|p| p.choices.iter().find(|c| c.media_id == id))
        .map(|c| c.title.clone())
        .or_else(|| Some(e.considered_cards.get(&id)?.title.clone()))
        .unwrap_or_else(|| "Title unavailable".into())
}

/// Holds the place of something that comes and goes, so that what follows
/// keeps the keyboard. The gap is there only together with it.
fn slot<'a>(
    content: Option<Element<'a, DomainMessage>>,
    gap: Padding,
) -> Element<'a, DomainMessage> {
    let gap = if content.is_some() {
        gap
    } else {
        Padding::ZERO
    };
    container(Column::new().push(content)).padding(gap).into()
}

/// A button for one step of a draft.
fn step<'a>(
    kit: &Kit,
    word: impl IntoFragment<'a>,
    sends: Message,
    usable: bool,
) -> Action<'a, DomainMessage> {
    let word = word.into_fragment();
    let id = action_key(&sends, &word);
    action(kit, word)
        .id(id)
        .on_press_maybe(usable.then(|| message(sends)))
}

/// A step that only helps beside what the draft shows.
fn helper<'a>(
    kit: &Kit,
    sign: Icon,
    word: &'static str,
    sends: Message,
    usable: bool,
) -> Action<'a, DomainMessage> {
    step(kit, word, sends, usable).bare().icon(sign)
}

/// Something about a draft that is on or off. It shows which, as a button
/// does not.
fn turn<'a>(
    kit: &Kit,
    word: impl IntoFragment<'a>,
    on: bool,
    sends: Message,
    usable: bool,
) -> Press<'a, DomainMessage> {
    let word = word.into_fragment();
    let id = action_key(&sends, &word);
    let sends = message(sends);
    toggle(kit, word, on, sends.clone())
        .height(kit.px(height::CONTROL))
        .on_press_maybe(usable.then_some(sends))
        .id(id)
}

/// Keep the same focus target and a readable name when a toggle changes.
fn tool_toggle<'a>(
    kit: &Kit,
    id: String,
    name: String,
    sign: Icon,
    on: bool,
    sends: Message,
    usable: bool,
) -> Element<'a, DomainMessage> {
    let sends = message(sends);
    let control = icon_toggle(kit, sign, name.clone(), on, sends.clone())
        .on_press_maybe(usable.then_some(sends))
        .id(id);
    tip(kit, control, name).into()
}

/// What the draft says about itself is one text: what happened, and mostly
/// what to do about it. This finds where the second part begins.
fn said(error: &str) -> (&str, &str) {
    let (first, rest) = error.split_once(". ").unwrap_or((error, ""));
    if first.chars().count() <= 64 {
        (first.trim_end_matches('.'), rest)
    } else {
        ("The draft needs attention", error)
    }
}

/// An input of a draft. The remote types through the keyboard on the screen,
/// which edits an input of Iced.
fn input<'a>(
    state: &State,
    kit: &Kit,
    id: &'static str,
    value: &'a str,
    placeholder: &'static str,
    on_input: impl Fn(String) -> DomainMessage + 'a,
    on_submit: Option<DomainMessage>,
) -> Element<'a, DomainMessage> {
    if state.interface_mode.is_tenfoot() {
        let input = text_input(placeholder, value)
            .id(id)
            .font(Kit::font(Weight::Normal))
            .size(kit.type_size(Type::Body).0)
            .padding(kit.px(9.0))
            .style(theme::TextInput::style())
            .on_input(on_input)
            .on_submit_maybe(on_submit);
        return editable(input, value, Id::new(id));
    }
    let input = field::text(kit, value)
        .placeholder(placeholder)
        .id(id)
        .on_input(on_input);
    match on_submit {
        Some(submit) => input.on_submit(submit).into(),
        None => input.into(),
    }
}
