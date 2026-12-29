pub mod all_libraries;
pub mod browse_actions;
pub(crate) mod index_retry;
pub(crate) mod query_state;
pub mod scoped_indices;
pub mod update;
pub use query_state::{BrowseQueryView, browse_query_view};

use crate::domains::ui::messages::UiMessage;
pub use update::update_library_ui;

use ferrex_core::player_prelude::{
    LibraryId, SortBy, SortOrder, UiDecade, UiGenre, UiResolution,
    UiWatchStatus,
};

#[derive(Clone)]
pub enum LibraryUiMessage {
    HomeRows(super::home_rows::runtime::Message),
    HomeAction(super::home_rows::actions::Message),
    IndexRetry(index_retry::Retry),
    BrowseAction(browse_actions::Message),
    CatalogueBootstrap(
        super::views::library_surface::catalogue_bootstrap::Message,
    ),
    ScopedIndexLoaded(
        LibraryId,
        uuid::Uuid,
        crate::common::messages::ContentTaskAuthority,
        Result<
            ferrex_player_api::catalog_indices::BrowsePage,
            ferrex_player_api::catalog_indices::IndexReadError,
        >,
    ),
    CardSummaries(super::views::library_surface::card_summaries::Message),
    BrowseControls(super::views::browse_controls::Message),
    /// Capture the accepted Browse query at click handling, before authoring.
    BeginBrowseSave,
    RetryAllLibraries,
    RetryAllLibraryReference(super::views::library_surface::MediaKey),
    AllLibraryReferencesLoaded(
        all_libraries::hydration::ReferenceFlight,
        Result<
            ferrex_player_api::media_references::ReferenceHydrationResponse,
            String,
        >,
    ),
    AllLibrariesLoaded(
        uuid::Uuid,
        crate::common::messages::ContentTaskAuthority,
        Result<
            ferrex_player_api::catalog_indices::BrowsePage,
            ferrex_player_api::catalog_indices::IndexReadError,
        >,
    ),
    ViewPreferencesLoaded(
        uuid::Uuid,
        u64,
        Result<super::views::library_surface::ViewPreferences, String>,
    ),
    ViewPreferencesSaved(u64, Result<(), String>),
    SetViewMode(
        super::views::library_surface::SurfaceId,
        super::views::library_surface::ViewMode,
    ),
    Cursor(super::views::library_surface::cursor::Message),
    SurfaceScrolled(
        super::views::library_surface::SurfaceId,
        iced::widget::scrollable::Viewport,
    ),
    // Sorting
    SetSortBy(SortBy), // Change sort field
    SetSortOrder(SortOrder),
    ToggleSortOrder, // Toggle ascending/descending
    ApplySortedPositions(LibraryId, Option<u64>, Vec<u32>), // Apply position indices with optional cache key
    ApplyFilteredPositions(LibraryId, u64, uuid::Uuid, Vec<u32>), // Apply filtered indices with cache key (Phase 1)
    RequestFilteredPositions, // Trigger fetching filtered positions for active library
    // Filter panel interactions
    ToggleFilterPanel, // Open/close the filter panel
    ToggleFilterContentRating(&'static str),
    ToggleFilterGenre(UiGenre), // Toggle a genre chip
    SetFilterDecade(UiDecade),  // Set a decade
    ClearFilterDecade,          // Clear decade selection
    SetFilterResolution(UiResolution),
    SetFilterWatchStatus(UiWatchStatus),
    ApplyFilters, // Build spec from UI inputs and request filtered positions
    ClearFilters, // Clear UI inputs and reset filters
    SortedIndexFailed(LibraryId, uuid::Uuid, String), // Report fetch failure
}

impl From<LibraryUiMessage> for UiMessage {
    fn from(msg: LibraryUiMessage) -> Self {
        UiMessage::Library(msg)
    }
}

impl LibraryUiMessage {
    pub fn name(&self) -> &'static str {
        match self {
            Self::HomeRows(..) => "UI::HomeRows",
            Self::HomeAction(..) => "UI::HomeAction",
            Self::ScopedIndexLoaded(..) => "UI::ScopedIndexLoaded",
            Self::CatalogueBootstrap(..) => "UI::CatalogueBootstrap",
            Self::BrowseAction(..) => "UI::BrowseAction",
            Self::IndexRetry(..) => "UI::IndexRetry",
            Self::CardSummaries(..) => "UI::CardSummaries",
            Self::BrowseControls(..) => "UI::BrowseControls",
            Self::BeginBrowseSave => "UI::BeginBrowseSave",
            Self::RetryAllLibraries => "UI::RetryAllLibraries",
            Self::RetryAllLibraryReference(..) => {
                "UI::RetryAllLibraryReference"
            }
            Self::AllLibraryReferencesLoaded(..) => {
                "UI::AllLibraryReferencesLoaded"
            }
            Self::AllLibrariesLoaded(..) => "UI::AllLibrariesLoaded",
            Self::ViewPreferencesLoaded(..) => "UI::ViewPreferencesLoaded",
            Self::ViewPreferencesSaved(..) => "UI::ViewPreferencesSaved",
            Self::SetViewMode(..) => "UI::SetViewMode",
            Self::Cursor(_) => "UI::LibraryCursor",
            Self::SurfaceScrolled(..) => "UI::SurfaceScrolled",
            Self::SetSortBy(_) => "UI::SetSortBy",
            Self::SetSortOrder(_) => "UI::SetSortOrder",
            Self::ToggleSortOrder => "UI::ToggleSortOrder",
            Self::ApplySortedPositions(_, _, _) => "UI::ApplySortedPositions",
            Self::ApplyFilteredPositions(_, _, _, _) => {
                "UI::ApplyFilteredPositions"
            }
            Self::RequestFilteredPositions => "UI::RequestFilteredPositions",
            Self::ToggleFilterPanel => "UI::ToggleFilterPanel",
            Self::ToggleFilterContentRating(_) => {
                "UI::ToggleFilterContentRating"
            }
            Self::ToggleFilterGenre(_) => "UI::ToggleFilterGenre",
            Self::SetFilterDecade(_) => "UI::SetFilterDecade",
            Self::ClearFilterDecade => "UI::ClearFilterDecade",
            Self::SetFilterResolution(_) => "UI::SetFilterResolution",
            Self::SetFilterWatchStatus(_) => "UI::SetFilterWatchStatus",
            Self::ApplyFilters => "UI::ApplyFilters",
            Self::ClearFilters => "UI::ClearFilters",
            Self::SortedIndexFailed(_, _, _) => "UI::SortedIndexFailed",
        }
    }
}

impl std::fmt::Debug for LibraryUiMessage {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::HomeRows(..) => f.write_str("UI::HomeRows"),
            Self::HomeAction(..) => f.write_str("UI::HomeAction"),
            Self::ScopedIndexLoaded(..) => f.write_str("ScopedIndexLoaded"),
            Self::CatalogueBootstrap(..) => f.write_str("CatalogueBootstrap"),
            Self::BrowseAction(..) => f.write_str("BrowseAction"),
            Self::IndexRetry(..) => f.write_str("IndexRetry"),
            Self::CardSummaries(..) => write!(f, "UI::CardSummaries"),
            Self::BrowseControls(..) => write!(f, "UI::BrowseControls"),
            Self::BeginBrowseSave => write!(f, "UI::BeginBrowseSave"),
            Self::RetryAllLibraries => write!(f, "UI::RetryAllLibraries"),
            Self::RetryAllLibraryReference(..) => {
                write!(f, "UI::RetryAllLibraryReference")
            }
            Self::AllLibraryReferencesLoaded(..) => {
                write!(f, "UI::AllLibraryReferencesLoaded")
            }
            Self::AllLibrariesLoaded(..) => write!(f, "UI::AllLibrariesLoaded"),
            Self::ViewPreferencesLoaded(..) => {
                write!(f, "UI::ViewPreferencesLoaded")
            }
            Self::ViewPreferencesSaved(..) => {
                write!(f, "UI::ViewPreferencesSaved")
            }
            Self::SetViewMode(..) => write!(f, "UI::SetViewMode"),
            Self::Cursor(_) => write!(f, "UI::LibraryCursor"),
            Self::SurfaceScrolled(..) => write!(f, "UI::SurfaceScrolled"),
            Self::SetSortBy(sort) => write!(f, "UI::SetSortBy({sort:?})"),
            Self::SetSortOrder(order) => {
                write!(f, "UI::SetSortOrder({order:?})")
            }
            Self::ToggleSortOrder => write!(f, "UI::ToggleSortOrder"),
            Self::ApplySortedPositions(_, cache_key, _) => match cache_key {
                Some(hash) => {
                    write!(f, "UI::ApplySortedPositions(hash={hash})")
                }
                None => write!(f, "UI::ApplySortedPositions"),
            },
            Self::ApplyFilteredPositions(_, hash, _, _) => {
                write!(f, "UI::ApplyFilteredPositions(hash={hash})")
            }
            Self::RequestFilteredPositions => {
                write!(f, "UI::RequestFilteredPositions")
            }
            Self::ToggleFilterPanel => write!(f, "UI::ToggleFilterPanel"),
            Self::ToggleFilterContentRating(_) => {
                write!(f, "UI::ToggleFilterContentRating")
            }
            Self::ToggleFilterGenre(_) => write!(f, "UI::ToggleFilterGenre"),
            Self::SetFilterDecade(_) => write!(f, "UI::SetFilterDecade"),
            Self::ClearFilterDecade => write!(f, "UI::ClearFilterDecade"),
            Self::SetFilterResolution(_) => {
                write!(f, "UI::SetFilterResolution")
            }
            Self::SetFilterWatchStatus(_) => {
                write!(f, "UI::SetFilterWatchStatus")
            }
            Self::ApplyFilters => write!(f, "UI::ApplyFilters"),
            Self::ClearFilters => write!(f, "UI::ClearFilters"),
            Self::SortedIndexFailed(_, _, _) => {
                write!(f, "UI::SortedIndexFailed")
            }
        }
    }
}
