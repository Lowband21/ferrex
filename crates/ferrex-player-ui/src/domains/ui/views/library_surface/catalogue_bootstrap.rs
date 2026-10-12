//! Metadata first; canonical overlays are prepared only for a rich consumer.
use super::{SurfaceId, ViewMode, card_summaries};
use crate::{
    common::messages::{ContentTaskAuthority, DomainMessage},
    domains::{
        library::LibrariesLoadState,
        ui::{library_ui::LibraryUiMessage, shell_ui::Scope, types::ViewState},
    },
    state::State,
};
use ferrex_core::player_prelude::Library;
use ferrex_player_api::media_cards::CardSessionFence;
use ferrex_player_library::types::LibrariesBootstrapPayload;
use iced::Task;
use uuid::Uuid;

#[derive(Debug, Default)]
pub struct Policy {
    login: Option<ContentTaskAuthority>,
    libraries: Option<Vec<Library>>,
    metadata_ready: bool,
    rich_ready: Option<ContentTaskAuthority>,
    flight: Option<Uuid>,
    pub error: Option<String>,
}
#[derive(Debug, Clone)]
pub enum Message {
    Requested(Vec<Library>),
    Loaded {
        request: Uuid,
        authority: ContentTaskAuthority,
        fence: Option<CardSessionFence>,
        rich: bool,
        result: Result<LibrariesBootstrapPayload, String>,
    },
    Retry,
}
fn policy(state: &State) -> &Policy {
    &super::retained(state).bootstrap
}
fn policy_mut(state: &mut State) -> &mut Policy {
    &mut super::retained_mut(state).bootstrap
}
fn same_login(state: &State, old: &ContentTaskAuthority) -> bool {
    ContentTaskAuthority::capture(state).is_some_and(|a| {
        a.account_id == old.account_id
            && a.server_url == old.server_url
            && a.api_identity == old.api_identity
    })
}
pub fn rich_ready(state: &State) -> bool {
    policy(state)
        .rich_ready
        .as_ref()
        .is_some_and(|a| a.is_current(state))
}
pub fn poster_ready(state: &State) -> bool {
    policy(state).libraries.is_none() || rich_ready(state)
}
/// Full consumers retain an honest loading/retry state while metadata is usable.
pub(crate) fn loading(
    state: &State,
) -> iced::Element<'_, crate::domains::ui::messages::UiMessage> {
    use iced::widget::{button, column, container, text};
    let error = policy(state)
        .error
        .as_deref()
        .or_else(|| card_summaries::capability_error(state));
    if let Some(error) = error {
        column![
            text(error),
            button("Retry loading titles").on_press(
                LibraryUiMessage::CatalogueBootstrap(Message::Retry).into()
            )
        ]
        .spacing(12)
        .into()
    } else {
        container(text("Loading title details…")).into()
    }
}
/// Unknown/failed capability and unresolved preferences never permit hidden rich reads.
fn needs_rich(state: &State) -> bool {
    if matches!(state.domains.ui.state.view, ViewState::Library)
        && state.domains.ui.state.scope == Scope::Home
        && crate::domains::ui::home_rows::runtime::managed(state)
    {
        return false;
    }
    if !super::retained(state).preferences_ready
        || card_summaries::support(state).is_none()
    {
        return false;
    }
    if card_summaries::support(state) == Some(false) {
        return true;
    }
    match state.domains.ui.state.view {
        ViewState::Channels => true,
        ViewState::Library => match state.domains.ui.state.scope {
            Scope::Home => true,
            Scope::BrowseAll => {
                super::retained(state).preferences.browse == ViewMode::Posters
            }
            Scope::Library(id) => {
                super::retained(state)
                    .preferences
                    .mode(SurfaceId::Library(id))
                    == ViewMode::Posters
                    || card_summaries::scoped_support(state) == Some(false)
            }
            Scope::Collections => false,
        },
        // Details/Play prepare their clicked identity; an open search uses existing
        // server search and targeted identity loading rather than a full bootstrap.
        _ => false,
    }
}
pub(crate) fn reconcile(state: &mut State) -> Task<DomainMessage> {
    if policy(state)
        .login
        .as_ref()
        .is_some_and(|a| !same_login(state, a))
    {
        *policy_mut(state) = Policy::default();
    }
    if policy(state).login.as_ref().is_some_and(|old| {
        old.snapshot.is_none() && state.content_access.is_some()
    }) {
        // The outer router rejects callbacks captured before initial content
        // verification. Restart their owners rather than retain pending flags
        // for completions that can no longer reach these reducers.
        let libraries = policy(state).libraries.clone();
        *policy_mut(state) = Policy {
            login: ContentTaskAuthority::capture(state),
            libraries,
            ..Default::default()
        };
        let surfaces = super::retained_mut(state);
        if !surfaces.preferences_ready {
            surfaces.preferences_requested = false;
        }
    }
    let preferences = if policy(state).libraries.is_some() {
        super::load_preferences(state)
    } else {
        Task::none()
    };
    if policy(state).flight.is_some()
        || policy(state).error.is_some()
        || policy(state).libraries.is_none()
    {
        return preferences;
    }
    let rich = policy(state).metadata_ready;
    if rich && (rich_ready(state) || !needs_rich(state)) {
        return preferences;
    }
    let Some(authority) = ContentTaskAuthority::capture(state) else {
        return preferences;
    };
    let request = Uuid::new_v4();
    policy_mut(state).flight = Some(request);
    let api = state.api_service.clone();
    let disk = state.disk_media_repo_cache.clone();
    let libraries = policy(state).libraries.clone().unwrap();
    let fence = card_summaries::session_fence(state);
    let bootstrap = Task::perform(
        async move {
            crate::domains::library::update_handlers::library_loaded::fetch_libraries_bootstrap_with_policy(api, disk, libraries, rich).await.map_err(|e| e.to_string())
        },
        move |result| {
            DomainMessage::Ui(
                LibraryUiMessage::CatalogueBootstrap(Message::Loaded {
                    request,
                    authority: authority.clone(),
                    fence: fence.clone(),
                    rich,
                    result,
                })
                .into(),
            )
        },
    );
    Task::batch([preferences, bootstrap])
}
pub(crate) fn update(
    state: &mut State,
    message: Message,
) -> Task<DomainMessage> {
    match message {
        Message::Requested(libraries) => {
            let login = ContentTaskAuthority::capture(state);
            *policy_mut(state) = Policy {
                login,
                libraries: Some(libraries),
                ..Default::default()
            };
            return super::load_preferences(state);
        }
        Message::Loaded {
            request,
            authority,
            fence,
            rich,
            result,
        } => {
            if policy(state).flight != Some(request) {
                return Task::none();
            }
            policy_mut(state).flight = None;
            if !same_login(state, &authority)
                || (rich && !authority.is_current(state))
                || fence.as_ref().is_some_and(|f| !f.is_current())
            {
                return Task::none();
            }
            let result = result.and_then(|payload| crate::domains::library::update_handlers::library_loaded::install_libraries_bootstrap_with_readiness(state, payload).map_err(|e| e.to_string()));
            match result {
                Ok(complete) => {
                    state.domains.library.state.load_state =
                        LibrariesLoadState::Succeeded {
                            user_id: Some(authority.account_id),
                            server_url: state.server_url.clone(),
                        };
                    state.loading = false;
                    policy_mut(state).metadata_ready = true;
                    if rich {
                        if complete {
                            policy_mut(state).rich_ready =
                                ContentTaskAuthority::capture(state);
                        } else {
                            policy_mut(state).error = Some("Some library details could not be prepared. Retry loading titles.".into());
                        }
                    }
                }
                Err(error) => {
                    state.loading = false;
                    state.domains.library.state.load_state =
                        LibrariesLoadState::Failed {
                            last_error: error.clone(),
                        };
                    policy_mut(state).error = Some(error);
                }
            }
        }
        Message::Retry => {
            policy_mut(state).error = None;
            let cards =
                card_summaries::update(state, card_summaries::Message::Retry);
            return cards;
        }
    }
    Task::none()
}
