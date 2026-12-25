//! Common UI types moved from monolithic state

use ferrex_core::{
    api::types::collections::CollectionId,
    player_prelude::{EpisodeID, MovieID, SeasonID, SeriesID},
};

/// View state representing which screen/page is currently shown
#[derive(Debug, Clone, Default)]
pub enum ViewState {
    #[default]
    Library,
    Channels,
    Search(super::search_sessions::Route),
    LibraryManagement, // New view for library management
    AdminDashboard,    // New comprehensive admin dashboard
    AdminUsers,        // Admin user management page
    Player,
    LoadingVideo {
        url: String,
    },
    VideoError {
        message: String,
    },
    MovieDetail {
        movie_id: MovieID, // Store full reference for efficient access
    },
    SeriesDetail {
        series_id: SeriesID, // Keep as string for now, will convert to SeriesID later
    },
    SeasonDetail {
        series_id: SeriesID,
        season_id: SeasonID,
    },
    EpisodeDetail {
        episode_id: EpisodeID, // Keep as string for now
    },
    CollectionDetail {
        collection_id: CollectionId,
    },
    UserSettings, // User settings and preferences view
    /// The server console, which has a frame of its own.
    Console,
}

#[cfg_attr(
    any(
        feature = "profile-with-puffin",
        feature = "profile-with-tracy",
        feature = "profile-with-tracing"
    ),
    profiling::all_functions
)]
impl ViewState {
    /// Returns true if this view should show the main header
    pub fn has_header(&self) -> bool {
        matches!(
            self,
            ViewState::Library
                | ViewState::Channels
                | ViewState::Search(_)
                | ViewState::LibraryManagement
                | ViewState::AdminDashboard
                | ViewState::AdminUsers
                | ViewState::UserSettings
                | ViewState::MovieDetail { .. }
                | ViewState::SeriesDetail { .. }
                | ViewState::SeasonDetail { .. }
                | ViewState::EpisodeDetail { .. }
                | ViewState::CollectionDetail { .. }
        )
    }

    /// Returns true if this view should show the background shader
    pub fn has_background(&self) -> bool {
        !matches!(
            self,
            ViewState::Player
                | ViewState::LoadingVideo { .. }
                | ViewState::VideoError { .. }
                | ViewState::Console
        )
    }

    /// Unscaled estimate for legacy shader descriptors. Views and hit
    /// regions use the measured header from `views::header::actual_height`.
    pub fn header_height(&self) -> Option<f32> {
        self.has_header()
            .then_some(super::views::header::ROW_HEIGHT)
    }

    /// Returns layout regions for background shader effects
    /// (For future use with shadows and visual divisions)
    pub fn layout_regions(&self) -> LayoutRegions {
        LayoutRegions {
            header_height: self.header_height(),
            has_sidebar: matches!(self, ViewState::AdminDashboard),
            content_padding: match self {
                ViewState::Library => 0.0, // No padding, grid goes edge to edge
                ViewState::Player => 0.0,
                ViewState::CollectionDetail { .. } => 32.0,
                _ => 20.0, // Standard content padding
            },
        }
    }
}

/// Layout information for background shader effects
#[derive(Debug, Clone, Copy)]
#[allow(dead_code)]
pub struct LayoutRegions {
    pub header_height: Option<f32>,
    pub has_sidebar: bool,
    pub content_padding: f32,
}

/// Backdrop aspect ratio mode
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub enum BackdropAspectMode {
    /// Automatically select aspect ratio based on window dimensions
    #[default]
    Auto,
    /// Force 21:9 aspect ratio regardless of window dimensions
    Force21x9,
}
