/// A packaged TV cannot open a desktop editor or another window.
pub(crate) const NATIVE_TV: bool = cfg!(all(
    feature = "webos",
    target_os = "linux",
    not(feature = "desktop-integration")
));

#[cfg(feature = "webos")]
pub(crate) use ferrex_tv_shell::scroll;
#[cfg(not(feature = "webos"))]
pub(crate) mod scroll {
    pub fn layer<'a, M: 'a>(
        content: iced::Element<'a, M>,
    ) -> iced::Element<'a, M> {
        content
    }
    pub fn overscan() -> f32 {
        0.
    }
}

pub mod access;
pub mod browse;
pub mod channels;
pub mod collections;
pub mod components;
pub mod detail;
pub mod discovery;
pub mod home;
pub mod player_overlay;
pub mod search;
pub mod settings;

pub use crate::domains::ui::shell_ui::tenfoot::{EditorTarget, Message};

use crate::{
    domains::ui::{shell_ui::Scope, types::ViewState},
    state::State,
};
use ferrex_core::{
    api::types::collections::CollectionId, player_prelude::LibraryId,
};

/// Derived presentation route; retained shell/domain state remains authoritative.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Route {
    Home,
    Browse(LibraryId),
    Collections,
    Collection(CollectionId),
    Channels,
    Search,
    Detail,
    Settings,
    Playback,
}

pub fn route(state: &State) -> Option<Route> {
    if !state.interface_mode.is_tenfoot() || !state.is_authenticated {
        return None;
    }
    Some(match state.domains.ui.state.view {
        ViewState::Library => match state.domains.ui.state.scope {
            Scope::Home => Route::Home,
            Scope::Library(id) => Route::Browse(id),
            Scope::Collections => Route::Collections,
            Scope::BrowseAll => {
                crate::domains::ui::shell_ui::destinations::browse_destination(
                    state,
                )
                .and_then(|destination| match destination {
                    crate::domains::ui::shell_ui::Destination::Browse(id) => {
                        Some(Route::Browse(id))
                    }
                    crate::domains::ui::shell_ui::Destination::BrowseAll => {
                        crate::domains::ui::catalog::libraries(state)
                            .next()
                            .map(|(id, _)| Route::Browse(id))
                    }
                    _ => None,
                })
                .unwrap_or(Route::Home)
            }
        },
        ViewState::Channels => Route::Channels,
        ViewState::Search(_) => Route::Search,
        ViewState::CollectionDetail { collection_id } => {
            Route::Collection(collection_id)
        }
        ViewState::MovieDetail { .. }
        | ViewState::SeriesDetail { .. }
        | ViewState::SeasonDetail { .. }
        | ViewState::EpisodeDetail { .. } => Route::Detail,
        // The console needs a keyboard and a pointer, so it never opens here.
        ViewState::UserSettings | ViewState::Console => Route::Settings,
        ViewState::Player
        | ViewState::LoadingVideo { .. }
        | ViewState::VideoError { .. } => Route::Playback,
    })
}

/// The pixels in one unit of a title's page and of the page of one that did
/// not play. A 1080p screen has 960 by 540 units.
pub(crate) fn unit(state: &State) -> f32 {
    let size = state.window_size;
    // A smaller screen is usually nearer, so it does not shrink all the way.
    let fit = (size.width / 1920.0)
        .min(size.height / 1080.0)
        .clamp(0.72, 1.5);
    2.0 * state.domains.ui.state.size_provider.scale * fit
}

pub fn is_home(state: &State) -> bool {
    route(state) == Some(Route::Home)
}

pub fn header_wraps(_state: &State) -> bool {
    false
}
pub fn header_collapsed(_state: &State) -> bool {
    false
}

pub(crate) fn sidebar_visible(state: &State) -> bool {
    state.interface_mode.is_tenfoot()
        && state.is_authenticated
        && state.domains.ui.state.view.has_header()
}

pub(crate) fn sidebar_width(state: &State) -> f32 {
    let sizes = &state.domains.ui.state.size_provider;
    sizes.scale(72.0).min(state.window_size.width * 0.16)
}

pub(crate) fn sidebar_item_height(state: &State) -> f32 {
    use crate::domains::ui::shell_ui::tenfoot::HEADER_TARGETS;
    // The fixed slots include Back to top. Reserve the title/collection
    // and recovery shortcuts below Account even on pages without them.
    let controls = HEADER_TARGETS.len() + 2;
    state
        .domains
        .ui
        .state
        .size_provider
        .scale(55.0)
        // Back's place above the destinations is kept on every page, so they
        // never move; the rest is their spacing.
        .min(state.window_size.height / (controls as f32 + 2.1))
}

pub(crate) fn content_width(state: &State) -> f32 {
    (state.window_size.width - sidebar_width(state)).max(1.0)
}

pub(crate) fn library_surface_id(
    state: &State,
) -> Option<super::library_surface::SurfaceId> {
    use super::library_surface::SurfaceId;
    match route(state) {
        Some(Route::Browse(id)) => Some(SurfaceId::Library(id)),
        Some(Route::Collections) => Some(SurfaceId::Collections),
        Some(Route::Collection(id)) => Some(SurfaceId::Collection(id)),
        _ => None,
    }
}
pub(crate) fn prepare_library(
    state: &mut State,
) -> iced::Task<crate::common::messages::DomainMessage> {
    if let Some(id) = library_surface_id(state) {
        super::library_surface::retained_mut(state).surface_mut(id);
    }
    components::navigation::prepare(state)
}
