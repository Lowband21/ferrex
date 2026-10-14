//! Couch presentation reuses the current exploration journal and recovery UI.
use crate::{
    common::messages::DomainMessage,
    domains::{search::SearchMessage, ui::exploration},
    state::State,
};
use iced::{Element, widget::column};

use super::search::controls;

/// Recovery belongs to the active session even before it has any result cards.
pub(super) fn has_work(state: &State) -> bool {
    let e = &state.domains.ui.state.exploration;
    e.displayed().is_some()
        || e.pending().is_some()
        || e.loading
        || e.blocked
        || e.quarantined.is_some()
        || e.error.is_some()
        || e.failed_operation.is_some()
        || e.receipt.is_some()
        || e.capabilities_error.is_some()
        || e.journal
            .as_ref()
            .is_some_and(|j| j.failed_attempt.is_some())
}

/// Use the journal controller in couch mode as well as Desktop. The legacy
/// SearchMessage::Discover path does not enter that controller in ten-foot.
pub(super) fn primary_action(
    state: &State,
) -> (&'static str, Option<DomainMessage>) {
    use exploration::{Message, journal::Command};
    let e = &state.domains.ui.state.exploration;
    if let Some(pending) = e.pending() {
        return if matches!(pending.command, Command::Create(_)) {
            ("Saving collection…", None)
        } else {
            (
                "Cancel discovery",
                (!pending.cancel_requested)
                    .then(|| exploration::message(Message::Cancel)),
            )
        };
    }
    let search = &state.domains.search.state;
    if search.is_discovering {
        // Retain cancellation for a legacy request resumed from older state.
        return (
            "Cancel discovery",
            Some(DomainMessage::Search(SearchMessage::CancelDiscovery)),
        );
    }
    ("Discover", start_action(state))
}

pub(super) fn start_action(state: &State) -> Option<DomainMessage> {
    let e = &state.domains.ui.state.exploration;
    let search = &state.domains.search.state;
    (!search.query.trim().is_empty()
        && !search.is_discovering
        && e.pending().is_none()
        && !e.loading
        && !e.blocked
        && e.quarantined.is_none()
        && e.preview.is_none())
    .then(|| exploration::message(exploration::Message::Start))
}

pub fn guidance(
    state: &State,
    scale: f32,
) -> Option<Element<'_, DomainMessage>> {
    let mut content = column![].spacing(12.0 * scale);
    let mut showing = false;
    let e = &state.domains.ui.state.exploration;
    if e.loading {
        content = content.push(controls::label(
            state,
            "Loading discovery…",
            24.0,
            true,
        ));
        showing = true;
    }
    if let Some(status) = exploration::view::status(state, scale) {
        content = content.push(status);
        showing = true;
    }
    if let Some(interpretation) =
        exploration::view::interpretation(state, scale)
    {
        content = content.push(interpretation);
        showing = true;
    }
    if let Some(error) = &e.capabilities_error {
        content = content.push(controls::label(state, error, 22.0, true));
        showing = true;
    }
    if e.capabilities_error.is_some() || e.error.is_some() {
        content = content.push(controls::action(
            state,
            "tenfoot-discovery-refresh-models",
            "Check discovery availability",
            (!e.capabilities_loading && !e.loading && !e.blocked).then(|| {
                exploration::message(exploration::Message::RefreshModels)
            }),
            false,
        ));
        showing = true;
    }
    showing.then(|| content.into())
}

pub fn inspector(
    state: &State,
    scale: f32,
) -> Option<Element<'_, DomainMessage>> {
    exploration::view::inspector(state, scale)
}

pub fn shelf(state: &State, scale: f32) -> Option<Element<'_, DomainMessage>> {
    exploration::view::shelf(state, scale)
}
