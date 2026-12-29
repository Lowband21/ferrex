//! Explicit actions hydrate only the disclosed card or exact Continue target.
#[path = "actions/layout.rs"]
mod layout_actions;
use super::runtime;
use crate::{
    common::messages::{
        ContentTaskAuthority, DomainMessage, DomainUpdateResult,
    },
    domains::ui::{
        collection_save::CollectionSaveMessage,
        library_ui::LibraryUiMessage,
        menu::MenuButton,
        messages::UiMessage,
        playback_ui::{self, PlaybackMessage},
        shell_ui::{self, UiShellMessage},
    },
    infra::shader_widgets::poster::PosterInstanceKey,
    state::State,
};
use ferrex_core::player_prelude::{Media, MediaID};
use ferrex_player_api::media_references::{
    ReferenceHydrationRequest, ReferenceHydrationResponse,
};
use iced::Task;
pub use layout_actions::{finish_action, poster_action, wide_action};
use uuid::Uuid;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    Details,
    Play,
    Save,
    Watch,
    Connections,
}
#[derive(Debug, Clone)]
pub enum Message {
    StartLayout(layout_actions::Selection),
    LayoutLoaded(
        layout_actions::Read,
        Result<layout_actions::Response, String>,
    ),
}
#[derive(Debug, Default)]
pub struct StateData {
    flight: Option<Flight>,
    layout_menu: Option<LayoutMenu>,
}
#[derive(Debug)]
struct LayoutMenu {
    poster: PosterInstanceKey,
    messages: [Option<UiMessage>; 5],
}

/// Capture the actual owner-produced commands when the menu opens. A target
/// changing under the same occurrence cannot turn an old Resume into Next.
pub fn capture_layout_menu(
    state: &mut State,
    poster: &PosterInstanceKey,
) -> bool {
    let Some(occurrence) =
        runtime::layout::occurrence_for_poster(state, poster)
    else {
        return false;
    };
    let menu = LayoutMenu {
        poster: poster.clone(),
        // Stable shader order is also the pointer/keyboard order.
        messages: [
            Action::Play,
            Action::Details,
            Action::Watch,
            Action::Save,
            Action::Connections,
        ]
        .map(|action| {
            poster_action(
                state,
                runtime::layout::visit(state),
                &occurrence,
                action,
            )
        }),
    };
    if menu.messages.iter().all(Option::is_none) {
        return false;
    }
    state.domains.ui.state.home_rows.actions.layout_menu = Some(menu);
    true
}

pub fn layout_menu_message(
    state: &State,
    poster: &PosterInstanceKey,
    button: MenuButton,
) -> Option<UiMessage> {
    let menu = state
        .domains
        .ui
        .state
        .home_rows
        .actions
        .layout_menu
        .as_ref()?;
    if menu.poster != *poster
        || state.domains.ui.state.poster_menu_open.as_ref() != Some(poster)
    {
        return None;
    }
    menu.messages[button.shader_index() as usize].clone()
}

impl StateData {
    pub(crate) fn unavailable(
        &self,
        poster: &PosterInstanceKey,
    ) -> crate::domains::ui::menu::Unavailable {
        self.layout_menu
            .as_ref()
            .filter(|menu| menu.poster == *poster)
            .map(|menu| {
                crate::domains::ui::menu::Unavailable::from_commands(
                    &menu.messages,
                )
            })
            .unwrap_or_default()
    }
}

#[derive(Debug)]
enum Flight {
    Layout(layout_actions::Read),
}
#[cfg(test)]
impl StateData {
    pub(crate) fn has_pending_read(&self) -> bool {
        self.flight.is_some()
    }
}
fn failure(state: &mut State) -> DomainUpdateResult {
    state.domains.ui.state.error_message =
        Some("Could not load this title.".into());
    DomainUpdateResult::task(Task::none())
}
pub fn update(state: &mut State, value: Message) -> DomainUpdateResult {
    match value {
        Message::StartLayout(selection) => {
            layout_actions::start(state, selection)
        }
        Message::LayoutLoaded(read, response) => {
            layout_actions::loaded(state, read, response)
        }
    }
}
