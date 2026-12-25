//! One owner for verified desktop catalogue initialization and rich demand.
use crate::{
    common::messages::{ContentTaskAuthority, DomainMessage},
    domains::{
        library::LibrariesLoadState,
        ui::{
            shell_ui::Scope,
            types::ViewState,
            views::library_surface::{self, card_summaries},
        },
    },
    state::State,
};
use ferrex_core::player_prelude::Library;
use ferrex_player_api::media_cards::CardSessionFence;
use ferrex_player_library::{
    types::LibrariesBootstrapPayload, update::LibraryUpdateContext,
};
use iced::Task;
use uuid::Uuid;

/// UI session identity, distinct from renewable content authority: the
/// connection lifecycle's session (D6). A new login, sign-out, another server
/// or an access change is another epoch; a token refresh and a new corpus
/// revision are not.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct SessionScope {
    pub account_id: Uuid,
    pub server_url: String,
    epoch: u64,
}
impl SessionScope {
    pub fn capture(state: &State) -> Option<Self> {
        let login = ContentTaskAuthority::capture(state)?;
        Some(Self {
            account_id: login.account_id,
            server_url: login.server_url,
            epoch: login.authority.epoch,
        })
    }
    pub fn is_current(&self, state: &State) -> bool {
        Self::capture(state).as_ref() == Some(self)
    }
}

#[derive(Debug, Default)]
enum Phase {
    #[default]
    SignedOut,
    VerifyingAccess,
    LoadingLibraries(Uuid),
    LoadingMetadata(Uuid),
    Ready,
    Failed(String),
}
#[derive(Debug, Default)]
enum Rich {
    #[default]
    NotRequested,
    Pending(Uuid),
    Ready(ContentTaskAuthority),
    Failed(String),
}
#[derive(Debug, Default)]
pub struct LibraryStartup {
    login: Option<ContentTaskAuthority>,
    authority: Option<ContentTaskAuthority>,
    phase: Phase,
    libraries: Option<Vec<Library>>,
    rich: Rich,
}
#[derive(Debug, Clone)]
pub enum Message {
    Authenticated,
    AccessChanged,
    Ensure,
    /// The libraries are others than when they were read.
    Reload,
    LibrariesLoaded {
        request: Uuid,
        authority: ContentTaskAuthority,
        result: Result<Vec<Library>, String>,
    },
    Loaded {
        request: Uuid,
        authority: ContentTaskAuthority,
        fence: Option<CardSessionFence>,
        rich: bool,
        result: Result<LibrariesBootstrapPayload, String>,
    },
    Retry,
    // Existing cold-browse fixtures can seed the list without duplicating HTTP setup.
    #[cfg(test)]
    Requested(Vec<Library>),
}
fn controller(state: &State) -> &LibraryStartup {
    &library_surface::retained(state).bootstrap
}
fn controller_mut(state: &mut State) -> &mut LibraryStartup {
    &mut library_surface::retained_mut(state).bootstrap
}
/// The same account on the same server. An access change within the login
/// starts a new epoch but is not a new login: its own reload keeps the
/// page (`clear_cached_content_keeping_frames`). A new login always passes
/// through no authority or `Authenticated`.
fn same_login(
    old: &ContentTaskAuthority,
    current: &ContentTaskAuthority,
) -> bool {
    old.account_id == current.account_id && old.server_url == current.server_url
}
pub(crate) fn invalidate(state: &mut State) {
    let login = controller(state).login.clone();
    *controller_mut(state) = LibraryStartup {
        login,
        ..Default::default()
    };
}
pub fn error(state: &State) -> Option<&str> {
    match &controller(state).phase {
        Phase::Failed(error) => Some(error),
        _ => match &controller(state).rich {
            Rich::Failed(error) => Some(error),
            _ => None,
        },
    }
}
pub fn rich_ready(state: &State) -> bool {
    matches!(&controller(state).rich, Rich::Ready(a) if a.is_current(state))
}
pub fn poster_ready(state: &State) -> bool {
    // Standalone view fixtures with no startup owner retain their existing rendering.
    (controller(state).login.is_none() && controller(state).libraries.is_none())
        || rich_ready(state)
}
/// Preloaded canonical cache for native-tree fixtures that exercise a loaded
/// page rather than the independent catalogue bootstrap transport.
pub(crate) fn fixture_rich_ready(state: &mut State) {
    let authority =
        verified(state).expect("current verified fixture authority");
    let libraries = state.domains.library.state.libraries.clone();
    *controller_mut(state) = LibraryStartup {
        login: Some(authority.clone()),
        authority: Some(authority.clone()),
        phase: Phase::Ready,
        libraries: Some(libraries),
        rich: Rich::Ready(authority),
    };
}
fn verified(state: &State) -> Option<ContentTaskAuthority> {
    ContentTaskAuthority::capture(state)
        .filter(|a| a.snapshot.is_some() && a.is_current(state))
}
fn fail(state: &mut State, error: String) {
    state.loading = false;
    state.domains.library.state.load_state = LibrariesLoadState::Failed {
        last_error: error.clone(),
    };
    controller_mut(state).phase = Phase::Failed(error);
}
fn completion(message: Message) -> DomainMessage {
    DomainMessage::LibraryStartup(message)
}
/// Unknown/failed capability and unresolved preferences never permit hidden rich reads.
fn needs_rich(state: &State) -> bool {
    if matches!(state.domains.ui.state.view, ViewState::Library)
        && state.domains.ui.state.scope == Scope::Home
    {
        return false;
    }
    if !library_surface::retained(state).preferences_ready()
        || card_summaries::support(state).is_none()
    {
        return false;
    }
    if card_summaries::support(state) == Some(false) {
        return true;
    }
    match state.domains.ui.state.view {
        // The desktop directory gets titles, guide facts and positions from
        // Channels. Only finite editing and ten-foot still use the local catalogue.
        ViewState::Channels => {
            state.interface_mode.is_tenfoot()
                || state.domains.ui.state.channels.personal_finite
        }
        // An individual library on an older server still needs the local
        // query path. Both display modes can use summaries on indexed views.
        ViewState::Library => {
            matches!(state.domains.ui.state.scope, Scope::Library(_))
                && card_summaries::scoped_support(state) == Some(false)
        }
        // Details/Play prepare their clicked identity; an open search uses existing
        // server search and targeted identity loading rather than a full bootstrap.
        _ => false,
    }
}

/// Reconcile one startup owner after auth/access/route reducers have run.
/// View rendering never starts protected catalogue work.
pub(crate) fn reconcile(state: &mut State) -> Task<DomainMessage> {
    let login = ContentTaskAuthority::capture(state);
    let replaced = match (&controller(state).login, &login) {
        (Some(old), Some(current)) => !same_login(old, current),
        (Some(_), None) => true,
        _ => false,
    };
    if replaced {
        // The receipt is the lifecycle's, already the new session's.
        crate::common::messages::cross_domain::clear_cached_content(state);
        *controller_mut(state) = LibraryStartup::default();
    }
    controller_mut(state).login = login.clone();
    let preferences = library_surface::load_preferences(state);
    let Some(_) = login else {
        invalidate(state);
        return preferences;
    };
    let Some(authority) = verified(state) else {
        invalidate(state);
        controller_mut(state).phase = Phase::VerifyingAccess;
        return preferences;
    };
    if controller(state)
        .authority
        .as_ref()
        .is_some_and(|old| !old.is_current(state))
    {
        invalidate(state);
    }
    controller_mut(state).authority = Some(authority.clone());
    if matches!(
        controller(state).phase,
        Phase::SignedOut | Phase::VerifyingAccess
    ) {
        let request = Uuid::new_v4();
        controller_mut(state).phase = Phase::LoadingLibraries(request);
        state.domains.library.state.load_state = LibrariesLoadState::InProgress;
        let api = state.api_service.clone();
        return Task::batch([
            preferences,
            Task::perform(
                async move {
                    ferrex_player_library::update_handlers::library_loaded::fetch_libraries_list(api).await.map_err(|e| e.to_string())
                },
                move |result| {
                    completion(Message::LibrariesLoaded {
                        request,
                        authority: authority.clone(),
                        result,
                    })
                },
            ),
        ]);
    }
    if !matches!(controller(state).phase, Phase::Ready)
        || !matches!(controller(state).rich, Rich::NotRequested)
        || !needs_rich(state)
    {
        return preferences;
    }
    let request = Uuid::new_v4();
    controller_mut(state).rich = Rich::Pending(request);
    let rich = true;
    Task::batch([preferences, fetch_metadata(state, request, authority, rich)])
}
fn fetch_metadata(
    state: &State,
    request: Uuid,
    authority: ContentTaskAuthority,
    rich: bool,
) -> Task<DomainMessage> {
    let api = state.api_service.clone();
    let disk = state.disk_media_repo_cache.clone();
    let libraries = controller(state).libraries.clone().unwrap_or_default();
    let fence = card_summaries::session_fence(state);
    Task::perform(
        async move {
            super::update_handlers::library_loaded::fetch_libraries_bootstrap_with_policy(api, disk, libraries, rich).await.map_err(|e| e.to_string())
        },
        move |result| {
            completion(Message::Loaded {
                request,
                authority: authority.clone(),
                fence: fence.clone(),
                rich,
                result,
            })
        },
    )
}
pub(crate) fn update(
    state: &mut State,
    message: Message,
) -> Task<DomainMessage> {
    match message {
        Message::Authenticated => {
            // A new session bound by the connection lifecycle. Token refresh
            // and same-session grant renewal do not emit this event.
            let replacing = controller(state).login.is_some()
                || state.domains.library.state.repo_accessor.is_initialized();
            if replacing {
                crate::common::messages::cross_domain::clear_cached_content(
                    state,
                );
            } else {
                invalidate(state);
            }
            let login = ContentTaskAuthority::capture(state);
            *controller_mut(state) = LibraryStartup {
                login,
                ..Default::default()
            };
        }
        Message::AccessChanged => {}
        Message::Ensure => {
            // This is the existing deliberate library refresh command, not
            // passive reconciliation. Failed reads remain stopped otherwise.
            if matches!(controller(state).phase, Phase::Failed(_)) {
                controller_mut(state).phase = Phase::VerifyingAccess;
            }
        }
        Message::Reload => {
            // Answers that are on their way are out of date as well. With
            // these two nothing waits for them any more.
            let owner = controller_mut(state);
            owner.phase = Phase::VerifyingAccess;
            owner.rich = Rich::NotRequested;
        }
        Message::LibrariesLoaded {
            request,
            authority,
            result,
        } => {
            if !matches!(controller(state).phase, Phase::LoadingLibraries(id) if id == request)
            {
                return Task::none();
            }
            // Settle the matching flight even when the result cannot be installed.
            controller_mut(state).phase = Phase::VerifyingAccess;
            if !authority.is_current(state) || authority.snapshot.is_none() {
                return Task::none();
            }
            match result {
                Ok(libraries) => {
                    return start_metadata(state, libraries, authority);
                }
                Err(error) => fail(state, error),
            }
        }
        Message::Loaded {
            request,
            authority,
            fence,
            rich,
            result,
        } => {
            let pending = if rich {
                matches!(controller(state).rich, Rich::Pending(id) if id == request)
            } else {
                matches!(controller(state).phase, Phase::LoadingMetadata(id) if id == request)
            };
            if !pending {
                return Task::none();
            }
            if rich {
                controller_mut(state).rich = Rich::NotRequested;
            } else {
                controller_mut(state).phase = Phase::VerifyingAccess;
            }
            if authority.snapshot.is_none()
                || !authority.is_current(state)
                || fence.as_ref().is_some_and(|f| !f.is_current())
            {
                return Task::none();
            }
            let result = result.and_then(|payload| super::update_handlers::library_loaded::install_libraries_bootstrap_with_readiness(state, payload).map_err(|e| e.to_string()));
            match result {
                Ok(complete) => {
                    state.domains.library.state.load_state =
                        LibrariesLoadState::Succeeded {
                            user_id: Some(authority.account_id),
                            server_url: state.server_url.clone(),
                        };
                    state.loading = false;
                    controller_mut(state).phase = Phase::Ready;
                    if rich {
                        controller_mut(state).rich = if complete {
                            Rich::Ready(authority)
                        } else {
                            Rich::Failed("Some library details could not be prepared. Retry loading titles.".into())
                        };
                    }
                }
                Err(error) if rich => {
                    controller_mut(state).rich = Rich::Failed(error);
                }
                Err(error) => fail(state, error),
            }
        }
        Message::Retry => {
            let surfaces = library_surface::retained_mut(state);
            if matches!(
                surfaces.preference_load,
                library_surface::PreferenceLoadState::Failed(_)
            ) {
                surfaces.preference_load =
                    library_surface::PreferenceLoadState::Idle;
                surfaces.preference_error = None;
            }
            if matches!(controller(state).phase, Phase::Failed(_)) {
                controller_mut(state).phase = Phase::VerifyingAccess;
            }
            if matches!(controller(state).rich, Rich::Failed(_)) {
                controller_mut(state).rich = Rich::NotRequested;
            }
            return card_summaries::update(
                state,
                card_summaries::Message::Retry,
            );
        }
        #[cfg(test)]
        Message::Requested(libraries) => {
            let Some(authority) = verified(state) else {
                return Task::none();
            };
            controller_mut(state).login = Some(authority.clone());
            controller_mut(state).authority = Some(authority.clone());
            return start_metadata(state, libraries, authority);
        }
    }
    Task::none()
}
fn start_metadata(
    state: &mut State,
    libraries: Vec<Library>,
    authority: ContentTaskAuthority,
) -> Task<DomainMessage> {
    state.set_libraries_for_navigation(&libraries);
    let request = Uuid::new_v4();
    let owner = controller_mut(state);
    owner.libraries = Some(libraries);
    owner.phase = Phase::LoadingMetadata(request);
    owner.rich = Rich::NotRequested;
    fetch_metadata(state, request, authority, false)
}
