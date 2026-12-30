pub mod subscriptions;

use std::time::Instant;

use crate::domains::ui::{
    background_ui::BackgroundMessage,
    collection_save::CollectionSaveMessage,
    collections::CollectionsMessage,
    feedback_ui::FeedbackMessage,
    header_ui::HeaderMessage,
    interaction_ui::InteractionMessage,
    library_ui::LibraryUiMessage,
    menu::PosterMenuMessage,
    playback_ui::PlaybackMessage,
    settings_ui::SettingsUiMessage,
    shell_ui::UiShellMessage,
    view_model_ui::ViewModelMessage,
    views::{
        tenfoot::{detail::TenFootDetailMessage, home::TenFootHomeMessage},
        virtual_carousel::VirtualCarouselMessage,
    },
    window_ui::WindowUiMessage,
};
use iced::Size;

#[derive(Clone)]
pub enum UiMessage {
    /// Frame-synchronized tick (from `window::frames()`), used to drive
    /// animation/motion updates without multiple per-frame subscriptions.
    FrameTick(Instant),

    Shell(UiShellMessage),
    Interaction(InteractionMessage),

    Library(LibraryUiMessage),
    Settings(SettingsUiMessage),
    ViewModels(ViewModelMessage),
    Header(HeaderMessage),
    Playback(PlaybackMessage),
    Feedback(FeedbackMessage),
    Collections(CollectionsMessage),
    CollectionSave(CollectionSaveMessage),
    Exploration(super::exploration::Message),
    SearchSession(super::search_sessions::Message),
    Channels(super::channels::ChannelsMessage),
    Artwork(super::artwork::Message),
    Sharing(super::sharing::Message),
    Remote(crate::remote::Message),
    Catalog(super::catalog::Message),
    Cut(crate::domains::player::cut::Message),
    Story(crate::domains::player::story::Message),
    BulkWatch(super::bulk_watch::Message),
    Connections(super::connections::Message),

    // Virtual carousel events (new module)
    VirtualCarousel(VirtualCarouselMessage),
    // 10-foot Home/detail spatial navigation
    TenFootHome(TenFootHomeMessage),
    TenFootDetail(TenFootDetailMessage),
    // Poster menu subdomain
    PosterMenu(PosterMenuMessage),
    // Window lifecycle and movement events
    Window(WindowUiMessage),
    // Background and transition updates
    Background(BackgroundMessage),

    #[cfg(feature = "debug-cache-overlay")]
    CacheOverlayTick,
    #[cfg(feature = "debug-cache-overlay")]
    CacheOverlayUpdated(
        crate::domains::ui::views::cache_debug_overlay::CacheOverlaySample,
    ),

    /// A press on a detail action, stepped on its page's DetailPage
    /// controller first (D17, I2).
    DetailActivate(Box<super::views::detail::page::DetailTap>),

    // No-op variant for UI elements that are not yet implemented
    NoOp,
}

impl UiMessage {
    pub fn name(&self) -> &'static str {
        match self {
            Self::FrameTick(_) => "UI::FrameTick",
            Self::Shell(msg) => msg.name(),
            Self::Interaction(msg) => msg.name(),
            Self::Library(msg) => msg.name(),
            Self::Settings(_) => "UI::Settings",
            Self::ViewModels(msg) => msg.name(),
            Self::Header(msg) => msg.name(),
            Self::Playback(msg) => msg.name(),
            Self::Feedback(msg) => msg.name(),
            Self::Collections(msg) => msg.name(),
            Self::CollectionSave(_) => "UI::CollectionSave",
            Self::Exploration(_) => "UI::Exploration",
            Self::SearchSession(_) => "UI::SearchSession",
            Self::Channels(_) => "UI::Channels",
            Self::Artwork(_) => "UI::Artwork",
            Self::Sharing(_) => "UI::Sharing",
            Self::Remote(_) => "UI::Remote",
            Self::Catalog(_) => "UI::Catalog",
            Self::Cut(_) => "UI::Cut",
            Self::Story(_) => "UI::Story",
            Self::BulkWatch(_) => "UI::BulkWatch",
            Self::Connections(_) => "UI::Connections",

            Self::VirtualCarousel(_) => "UI::VirtualCarousel",
            Self::TenFootHome(_) => "UI::TenFootHome",
            Self::TenFootDetail(_) => "UI::TenFootDetail",
            Self::PosterMenu(_) => "UI::PosterMenu",
            Self::Window(msg) => msg.name(),
            Self::Background(msg) => msg.name(),
            #[cfg(feature = "debug-cache-overlay")]
            Self::CacheOverlayTick => "UI::CacheOverlayTick",
            #[cfg(feature = "debug-cache-overlay")]
            Self::CacheOverlayUpdated(_) => "UI::CacheOverlayUpdated",

            Self::DetailActivate(_) => "UI::DetailActivate",
            Self::NoOp => "UI::NoOp",
        }
    }
}

impl std::fmt::Debug for UiMessage {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::FrameTick(_) => write!(f, "UI::FrameTick"),
            Self::Shell(msg) => write!(f, "UI::Shell({:?})", msg),
            Self::Interaction(msg) => write!(f, "UI::Interaction({:?})", msg),
            Self::Library(msg) => write!(f, "UI::Library({:?})", msg),
            Self::Settings(msg) => write!(f, "UI::Settings({:?})", msg),
            Self::ViewModels(msg) => write!(f, "UI::ViewModels({:?})", msg),
            Self::Header(msg) => write!(f, "UI::Header({:?})", msg),
            Self::Playback(msg) => write!(f, "UI::Playback({:?})", msg),
            Self::Feedback(msg) => write!(f, "UI::Feedback({:?})", msg),
            Self::Channels(msg) => write!(f, "UI::Channels({:?})", msg),
            Self::Artwork(_) => write!(f, "UI::Artwork"),
            Self::Sharing(_) => write!(f, "UI::Sharing"),
            Self::Remote(message) => write!(f, "UI::Remote({message:?})"),
            Self::Catalog(_) => write!(f, "UI::Catalog"),
            Self::Cut(_) => write!(f, "UI::Cut"),
            Self::Story(_) => write!(f, "UI::Story"),
            Self::BulkWatch(_) => write!(f, "UI::BulkWatch"),
            Self::Connections(_) => write!(f, "UI::Connections"),
            Self::Exploration(msg) => write!(f, "UI::{:?}", msg),
            Self::SearchSession(msg) => write!(f, "UI::{:?}", msg),
            Self::CollectionSave(msg) => {
                write!(f, "UI::CollectionSave({:?})", msg)
            }
            Self::Collections(msg) => {
                write!(f, "UI::Collections({:?})", msg)
            }

            Self::VirtualCarousel(msg) => {
                write!(f, "UI::VirtualCarousel({:?})", msg)
            }
            Self::TenFootHome(msg) => {
                write!(f, "UI::TenFootHome({:?})", msg)
            }
            Self::TenFootDetail(msg) => {
                write!(f, "UI::TenFootDetail({:?})", msg)
            }
            Self::PosterMenu(msg) => write!(f, "UI::PosterMenu({:?})", msg),
            Self::Window(msg) => write!(f, "UI::Window({:?})", msg),
            Self::Background(msg) => write!(f, "UI::Background({:?})", msg),
            #[cfg(feature = "debug-cache-overlay")]
            Self::CacheOverlayTick => write!(f, "UI::CacheOverlayTick"),
            #[cfg(feature = "debug-cache-overlay")]
            Self::CacheOverlayUpdated(sample) => {
                write!(f, "UI::CacheOverlayUpdated({:?})", sample)
            }
            Self::DetailActivate(tap) => {
                write!(f, "UI::DetailActivate({tap:?})")
            }
            Self::NoOp => write!(f, "UI::NoOp"),
        }
    }
}

/// UI domain events
#[derive(Clone, Debug)]
pub enum UIEvent {
    WindowResized(Size),
    ScrollPositionChanged,
    SearchExecuted(String),
}
