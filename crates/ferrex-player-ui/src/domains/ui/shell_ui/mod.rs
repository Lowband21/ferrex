#[cfg(test)]
mod destination_tests;
pub(crate) mod destinations;
pub mod navigation;
pub mod remote_scope;
pub(crate) mod return_point;
pub mod search_keyboard;
pub mod tenfoot;
pub mod update;

use crate::domains::ui::{messages::UiMessage, tabs::TabId};
use ferrex_core::{
    api::types::collections::CollectionId,
    player_prelude::{EpisodeID, LibraryId, MovieID, SeasonID, SeriesID},
};
use iced::window;

pub use update::update_shell_ui;

/// Primary navigation intent. Browse currently selects one retained library.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Destination {
    Home,
    BrowseAll,
    Browse(LibraryId),
    Collections,
    Channels,
}

impl From<Scope> for Destination {
    fn from(scope: Scope) -> Self {
        match scope {
            Scope::Home => Self::Home,
            Scope::BrowseAll => Self::BrowseAll,
            Scope::Collections => Self::Collections,
            Scope::Library(id) => Self::Browse(id),
        }
    }
}

/// Represents the current scope of content being displayed
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Scope {
    /// Authorized known Movies and Series across libraries.
    BrowseAll,
    /// Home (curated view)
    Home,
    /// Collections summary/listing view
    Collections,
    /// Single library view
    Library(LibraryId),
}

impl Scope {
    /// Convert scope to corresponding tab ID
    pub fn to_tab_id(&self) -> TabId {
        match self {
            Scope::Home | Scope::BrowseAll => TabId::Home,
            Scope::Collections => TabId::Collections,
            Scope::Library(id) => TabId::Library(*id),
        }
    }

    /// Get library id from current library scope if present
    pub fn lib_id(&self) -> Option<LibraryId> {
        match self {
            Scope::Home | Scope::BrowseAll | Scope::Collections => None,
            Scope::Library(lib_id) => Some(*lib_id),
        }
    }
}

#[derive(Clone)]
pub enum UiShellMessage {
    TenFoot(tenfoot::Message),
    OpenAccount,
    OpenRemoteController,
    PlayOn(ferrex_core::player_prelude::MediaID),
    OpenDesktopEditor(tenfoot::EditorTarget),
    ReturnFromDesktopEditor,
    // Unified destination selection
    SelectDestination(Destination),
    SelectScope(Scope),

    // View navigation
    SelectLibraryAndMode(LibraryId),
    ViewMovieDetails(MovieID),
    ViewTvShow(SeriesID),
    ViewSeason(SeriesID, SeasonID),
    ViewEpisode(EpisodeID),
    ViewCollection(CollectionId),
    RetryBrowseQuery(LibraryId),
    RetryCollectionDefinition(CollectionId),

    // Header navigation
    NavigateHome,
    NavigateBack,

    // Main window lifecycle notifications
    MainWindowOpened(window::Id),
    MainWindowFocused,
    MainWindowUnfocused,
    RawWindowClosed(window::Id),

    // Dedicated native-player controls overlay lifecycle
    OpenPlayerOverlay,
    PlayerOverlayOpened(window::Id),
    PlayerOverlayResized(window::Id, iced::Size),
    ActivatePlayerOverlay,
    PlayerOverlayHandoffReady,
    PlayerOverlayFocused,
    ClosePlayerOverlay,

    // Search surface and query management
    UpdateSearchQuery(String),
    ApplySearchEdit {
        generation: u64,
        edit: crate::common::editable_input::EditOutcome,
    },
    ExecuteSearch,
    OpenSearchOverlay,
    OpenSearchOverlayWithSeed(String),
    PopOutSearch,
    CloseSearch,
    SearchDetachedOpened(window::Id),
    FocusSearchInput,

    // Cross-domain controls
    ToggleFullscreen,
    ToggleInterfaceMode,
}

impl From<UiShellMessage> for UiMessage {
    fn from(msg: UiShellMessage) -> Self {
        UiMessage::Shell(msg)
    }
}

impl UiShellMessage {
    pub fn name(&self) -> &'static str {
        match self {
            Self::TenFoot(_) => "UI::TenFoot",
            Self::OpenAccount => "UI::OpenAccount",
            Self::OpenRemoteController => "UI::OpenRemoteController",
            Self::PlayOn(_) => "UI::PlayOn",
            Self::OpenDesktopEditor(_) => "UI::OpenDesktopEditor",
            Self::ReturnFromDesktopEditor => "UI::ReturnFromDesktopEditor",
            // Unified destination selection
            Self::SelectDestination(_) => "UI::SelectDestination",
            Self::SelectScope(_) => "UI::SelectScope",

            // View navigation
            Self::SelectLibraryAndMode(_) => "UI::SelectLibraryAndMode",
            Self::ViewMovieDetails(_) => "UI::ViewMovieDetails",
            Self::ViewTvShow(_) => "UI::ViewTvShow",
            Self::ViewSeason(_, _) => "UI::ViewSeason",
            Self::ViewEpisode(_) => "UI::ViewEpisode",
            Self::ViewCollection(_) => "UI::ViewCollection",
            Self::RetryBrowseQuery(_) => "UI::RetryBrowseQuery",
            Self::RetryCollectionDefinition(_) => {
                "UI::RetryCollectionDefinition"
            }

            // Header navigation
            Self::NavigateHome => "UI::NavigateHome",
            Self::NavigateBack => "UI::NavigateBack",

            // Main window lifecycle notifications
            Self::MainWindowOpened(_) => "UI::MainWindowOpened",
            Self::MainWindowFocused => "UI::MainWindowFocused",
            Self::MainWindowUnfocused => "UI::MainWindowUnfocused",
            Self::RawWindowClosed(_) => "UI::RawWindowClosed",
            Self::OpenPlayerOverlay => "UI::OpenPlayerOverlay",
            Self::PlayerOverlayOpened(_) => "UI::PlayerOverlayOpened",
            Self::PlayerOverlayResized(_, _) => "UI::PlayerOverlayResized",
            Self::ActivatePlayerOverlay => "UI::ActivatePlayerOverlay",
            Self::PlayerOverlayHandoffReady => "UI::PlayerOverlayHandoffReady",
            Self::PlayerOverlayFocused => "UI::PlayerOverlayFocused",
            Self::ClosePlayerOverlay => "UI::ClosePlayerOverlay",

            // Search surface and query management
            Self::ApplySearchEdit { .. } => "UI::ApplySearchEdit",
            Self::UpdateSearchQuery(_) => "UI::UpdateSearchQuery",
            Self::ExecuteSearch => "UI::ExecuteSearch",
            Self::OpenSearchOverlay => "UI::OpenSearchOverlay",
            Self::OpenSearchOverlayWithSeed(_) => {
                "UI::OpenSearchOverlayWithSeed"
            }
            Self::PopOutSearch => "UI::PopOutSearch",
            Self::CloseSearch => "UI::CloseSearch",
            Self::SearchDetachedOpened(_) => "UI::SearchDetachedOpened",
            Self::FocusSearchInput => "UI::FocusSearchInput",
            Self::ToggleFullscreen => "UI::ToggleFullscreen",
            Self::ToggleInterfaceMode => "UI::ToggleInterfaceMode",
        }
    }
}

impl std::fmt::Debug for UiShellMessage {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::TenFoot(message) => write!(f, "UI::TenFoot({message:?})"),
            Self::OpenAccount => write!(f, "UI::OpenAccount"),
            Self::OpenRemoteController => write!(f, "UI::OpenRemoteController"),
            Self::PlayOn(item) => write!(f, "UI::PlayOn({item:?})"),
            Self::OpenDesktopEditor(target) => {
                write!(f, "UI::OpenDesktopEditor({target:?})")
            }
            Self::ReturnFromDesktopEditor => {
                write!(f, "UI::ReturnFromDesktopEditor")
            }
            UiShellMessage::SelectDestination(destination) => {
                write!(f, "UI::SelectDestination({destination:?})")
            }
            UiShellMessage::SelectScope(scope) => {
                write!(f, "UI::SelectScope({:?})", scope)
            }
            UiShellMessage::SelectLibraryAndMode(id) => {
                write!(f, "UI::SelectLibraryAndMode({})", id)
            }
            UiShellMessage::ViewMovieDetails(movie) => {
                write!(f, "UI::ViewMovieDetails({:?})", movie)
            }
            UiShellMessage::ViewTvShow(id) => {
                write!(f, "UI::ViewTvShow({})", id)
            }
            UiShellMessage::ViewSeason(series_id, season_id) => {
                write!(f, "UI::ViewSeason({}, {})", series_id, season_id)
            }
            UiShellMessage::ViewEpisode(id) => {
                write!(f, "UI::ViewEpisode({})", id)
            }
            UiShellMessage::ViewCollection(id) => {
                write!(f, "UI::ViewCollection({})", id)
            }
            UiShellMessage::RetryBrowseQuery(_) => {
                write!(f, "UI::RetryBrowseQuery")
            }
            UiShellMessage::RetryCollectionDefinition(_) => {
                write!(f, "UI::RetryCollectionDefinition")
            }
            UiShellMessage::NavigateHome => write!(f, "UI::NavigateHome"),
            UiShellMessage::NavigateBack => write!(f, "UI::NavigateBack"),
            UiShellMessage::MainWindowOpened(id) => {
                write!(f, "UI::MainWindowOpened({:?})", id)
            }
            UiShellMessage::MainWindowFocused => {
                write!(f, "UI::MainWindowFocused")
            }
            UiShellMessage::MainWindowUnfocused => {
                write!(f, "UI::MainWindowUnfocused")
            }
            UiShellMessage::RawWindowClosed(id) => {
                write!(f, "UI::RawWindowClosed({:?})", id)
            }
            UiShellMessage::OpenPlayerOverlay => {
                write!(f, "UI::OpenPlayerOverlay")
            }
            UiShellMessage::PlayerOverlayOpened(id) => {
                write!(f, "UI::PlayerOverlayOpened({:?})", id)
            }
            UiShellMessage::PlayerOverlayResized(id, size) => {
                write!(f, "UI::PlayerOverlayResized({id:?}, {size:?})")
            }
            UiShellMessage::ActivatePlayerOverlay => {
                write!(f, "UI::ActivatePlayerOverlay")
            }
            UiShellMessage::PlayerOverlayHandoffReady => {
                write!(f, "UI::PlayerOverlayHandoffReady")
            }
            UiShellMessage::PlayerOverlayFocused => {
                write!(f, "UI::PlayerOverlayFocused")
            }
            UiShellMessage::ClosePlayerOverlay => {
                write!(f, "UI::ClosePlayerOverlay")
            }
            UiShellMessage::ApplySearchEdit { .. } => {
                write!(f, "UI::ApplySearchEdit")
            }
            UiShellMessage::UpdateSearchQuery(_) => {
                write!(f, "UI::UpdateSearchQuery")
            }
            UiShellMessage::ExecuteSearch => write!(f, "UI::ExecuteSearch"),
            UiShellMessage::OpenSearchOverlay => {
                write!(f, "UI::OpenSearchOverlay")
            }
            UiShellMessage::OpenSearchOverlayWithSeed(_) => {
                write!(f, "UI::OpenSearchOverlayWithSeed")
            }
            UiShellMessage::PopOutSearch => write!(f, "UI::PopOutSearch"),
            UiShellMessage::CloseSearch => write!(f, "UI::CloseSearch"),
            UiShellMessage::SearchDetachedOpened(id) => {
                write!(f, "UI::SearchDetachedOpened({:?})", id)
            }
            UiShellMessage::FocusSearchInput => {
                write!(f, "UI::FocusSearchInput")
            }
            UiShellMessage::ToggleFullscreen => {
                write!(f, "UI::ToggleFullscreen")
            }
            UiShellMessage::ToggleInterfaceMode => {
                write!(f, "UI::ToggleInterfaceMode")
            }
        }
    }
}
