pub mod cross_domain;

// Message types are now defined in their respective domains
use crate::common::focus::FocusMessage;
use crate::domains::auth;
use crate::domains::library;
use crate::domains::media;
use crate::domains::metadata;
use crate::domains::player;
use crate::domains::settings;
#[cfg(feature = "unimplemented")]
use crate::domains::streaming;
use crate::domains::ui;

use crate::domains::search;
use crate::domains::user_management;

use ferrex_core::player_prelude::{
    LibraryId, MediaFile, MediaID, User, UserPermissions,
};
use iced::Task;

/// Result of a domain update operation.
///
/// This temporary alias preserves existing `ferrex-player` imports while the
/// generic helper lives in `ferrex-player-foundation`.
pub type DomainUpdate = ferrex_player_foundation::domain::DomainUpdate<
    DomainMessage,
    CrossDomainEvent,
>;

/// Result of a domain update that includes both a task and events to emit.
///
/// This temporary alias preserves existing `ferrex-player` imports while the
/// generic helper lives in `ferrex-player-foundation`.
pub type DomainUpdateResult =
    ferrex_player_foundation::domain::DomainUpdateResult<
        Task<DomainMessage>,
        CrossDomainEvent,
    >;

/// Authority captured when a native content task is launched: the connection
/// lifecycle's (D6), with the receipt it verified. Response decoding and
/// reducer application are distinct asynchronous boundaries.
#[derive(Clone, Debug)]
pub struct ContentTaskAuthority {
    /// The lifecycle's authority the task was launched under.
    pub authority: ferrex_presentation::Authority,
    pub account_id: uuid::Uuid,
    pub server_url: String,
    pub snapshot:
        Option<ferrex_player_api::content_access::ContentAccessReceipt>,
}
impl ContentTaskAuthority {
    /// The lifecycle's bound authority, if a session is bound.
    pub fn capture(state: &crate::state::State) -> Option<Self> {
        let authority = state.connection.authority()?.clone();
        let account_id = uuid::Uuid::parse_str(&authority.account.0).ok()?;
        Some(Self {
            account_id,
            server_url: state.server_url.clone(),
            snapshot: state.content_access.clone(),
            authority,
        })
    }

    /// The same session and corpus revision, with access as usable as at
    /// launch. A corpus change keeps the session but still fences results
    /// computed against the old corpus.
    pub fn is_current(&self, state: &crate::state::State) -> bool {
        Self::capture(state).is_some_and(|current| {
            current.authority == self.authority
                && current.snapshot.is_some() == self.snapshot.is_some()
        })
    }
}

/// The main domain message router
#[derive(Clone)]
pub enum DomainMessage {
    Endpoint(crate::endpoint::Message),
    /// The connection lifecycle's ticker, effect results and signals (D6).
    Connection(crate::connection::Message),
    /// A message fenced by the connection lifecycle's epoch it was sent
    /// under (`crate::endpoint::fence`); dropped under another.
    EndpointScoped {
        epoch: u64,
        message: Box<DomainMessage>,
    },
    CompanionReceiver(crate::domains::companion_receiver::shell::Message),
    CompanionReceiverTick,
    Remote(crate::remote::Message),
    LiveTarget(crate::live_target::Message),
    CompanionBoundary(crate::companion_receiver_root::normal::Message),
    /// Actual native window focus; contains no widget, account or content action.
    WindowFocusObserved {
        window: iced::window::Id,
        focused: bool,
    },
    /// Explicit local exit, handled by the desktop host without server authority.
    QuitRequested {
        window: iced::window::Id,
    },
    /// Native shutdown progress, handled before account/content fences.
    AppQuit(crate::common::quit::Message),

    /// Explicit development preview controls, handled by the application shell.
    DesignPreview(crate::infra::design_preview::DesignPreviewMessage),
    /// Authentication domain
    Auth(auth::messages::AuthMessage),

    /// Library management domain
    Library(library::messages::LibraryMessage),

    /// Startup completions settle at their owner before payload authority checks.
    LibraryStartup(crate::domains::library::startup::Message),

    /// Media playback domain
    Media(media::messages::MediaMessage),

    /// Player domain
    Player(player::messages::PlayerMessage),

    /// UI/View domain
    Ui(ui::messages::UiMessage),

    /// Metadata fetching domain
    Metadata(metadata::messages::MetadataMessage),

    /// Streaming/Transcoding domain
    #[cfg(feature = "unimplemented")]
    Streaming(streaming::messages::StreamingMessage),

    /// Settings domain
    Settings(settings::messages::SettingsMessage),

    /// User management domain
    UserManagement(user_management::messages::UserManagementMessage),

    /// Search domain
    Search(search::messages::SearchMessage),

    /// Focus orchestration
    Focus(FocusMessage),

    /// A delayed content response must still belong to the active authority.
    ContentScoped {
        authority: ContentTaskAuthority,
        message: Box<DomainMessage>,
    },

    /// Cross-domain coordination messages
    NoOp,
    Tick,
    ClearError,
    Event(CrossDomainEvent), // Cross-domain event for coordination
}

// Automatic routing from domain messages
impl From<auth::messages::AuthMessage> for DomainMessage {
    fn from(msg: auth::messages::AuthMessage) -> Self {
        DomainMessage::Auth(msg)
    }
}

impl From<library::messages::LibraryMessage> for DomainMessage {
    fn from(msg: library::messages::LibraryMessage) -> Self {
        DomainMessage::Library(msg)
    }
}

impl From<media::messages::MediaMessage> for DomainMessage {
    fn from(msg: media::messages::MediaMessage) -> Self {
        DomainMessage::Media(msg)
    }
}

impl From<player::messages::PlayerMessage> for DomainMessage {
    fn from(msg: player::messages::PlayerMessage) -> Self {
        DomainMessage::Player(msg)
    }
}

impl From<ui::messages::UiMessage> for DomainMessage {
    fn from(msg: ui::messages::UiMessage) -> Self {
        DomainMessage::Ui(msg)
    }
}

impl From<metadata::messages::MetadataMessage> for DomainMessage {
    fn from(msg: metadata::messages::MetadataMessage) -> Self {
        DomainMessage::Metadata(msg)
    }
}

#[cfg(feature = "unimplemented")]
impl From<streaming::messages::StreamingMessage> for DomainMessage {
    fn from(msg: streaming::messages::StreamingMessage) -> Self {
        DomainMessage::Streaming(msg)
    }
}

impl From<settings::messages::SettingsMessage> for DomainMessage {
    fn from(msg: settings::messages::SettingsMessage) -> Self {
        DomainMessage::Settings(msg)
    }
}

impl From<user_management::messages::UserManagementMessage> for DomainMessage {
    fn from(msg: user_management::messages::UserManagementMessage) -> Self {
        DomainMessage::UserManagement(msg)
    }
}

impl From<search::messages::SearchMessage> for DomainMessage {
    fn from(msg: search::messages::SearchMessage) -> Self {
        DomainMessage::Search(msg)
    }
}

impl From<FocusMessage> for DomainMessage {
    fn from(msg: FocusMessage) -> Self {
        DomainMessage::Focus(msg)
    }
}

impl DomainMessage {
    /// These reducers own request settlement and validate payload authority.
    /// Their lifetimes must not be inherited from the message that queued them.
    pub(crate) fn owns_completion_scope(&self) -> bool {
        use crate::domains::ui::{
            library_ui::LibraryUiMessage, messages::UiMessage,
            views::library_surface::card_summaries,
        };
        matches!(
            self,
            Self::LibraryStartup(_)
                // The connection lifecycle fences its own results (I2).
                | Self::Connection(_)
                | Self::CompanionReceiver(_)
                | Self::CompanionReceiverTick
                | Self::Remote(_)
                | Self::LiveTarget(_)
                | Self::CompanionBoundary(_)
                // The play-intent controller fences its own results (I2).
                | Self::Ui(UiMessage::Playback(
                    crate::domains::ui::playback_ui::PlaybackMessage::Intent { .. }
                ))
                | Self::Ui(UiMessage::Library(
                    LibraryUiMessage::ViewPreferencesLoaded(..)
                        | LibraryUiMessage::ViewPreferencesSaved(..)
                        | LibraryUiMessage::CardSummaries(
                            card_summaries::Message::CapabilitiesLoaded(..)
                                | card_summaries::Message::Loaded(..)
                        )
                ))
        )
    }

    pub fn name(&self) -> &'static str {
        match self {
            Self::Endpoint(_) => "Endpoint",
            Self::Connection(_) => "Connection",
            Self::EndpointScoped { message, .. } => message.name(),
            Self::CompanionReceiver(_) => "CompanionReceiver",
            Self::CompanionReceiverTick => "CompanionReceiverTick",
            Self::Remote(_) => "Remote",
            Self::LiveTarget(_) => "LiveTarget",
            Self::CompanionBoundary(_) => "CompanionBoundary",
            Self::WindowFocusObserved { .. } => "WindowFocusObserved",
            Self::QuitRequested { .. } => "QuitRequested",
            Self::AppQuit(_) => "AppQuit",
            Self::DesignPreview(_) => "DomainMessage::DesignPreview",
            Self::Auth(msg) => msg.name(),
            Self::Library(msg) => msg.name(),
            Self::LibraryStartup(_) => "LibraryStartup",
            Self::Media(msg) => msg.name(),
            Self::Player(_) => "Player", // PlayerMessage doesn't have name() method yet
            Self::Ui(msg) => msg.name(),
            Self::Metadata(msg) => msg.name(),
            #[cfg(feature = "unimplemented")]
            Self::Streaming(msg) => msg.name(),
            Self::Settings(msg) => msg.name(),
            Self::UserManagement(msg) => msg.name(),
            Self::Search(msg) => msg.as_str(),
            Self::Focus(msg) => msg.name(),
            Self::ContentScoped { message, .. } => message.name(),
            Self::NoOp => "DomainMessage::NoOp",
            Self::Tick => "DomainMessage::Tick",
            Self::ClearError => "DomainMessage::ClearError",
            Self::Event(_) => "DomainMessage::Event",
        }
    }
}

impl std::fmt::Debug for DomainMessage {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Endpoint(_) => f.write_str("Endpoint"),
            Self::Connection(message) => {
                f.debug_tuple("Connection").field(message).finish()
            }
            Self::EndpointScoped { epoch, .. } => {
                f.debug_tuple("EndpointScoped").field(epoch).finish()
            }
            Self::CompanionReceiver(message) => {
                f.debug_tuple("CompanionReceiver").field(message).finish()
            }
            Self::CompanionReceiverTick => f.write_str("CompanionReceiverTick"),
            Self::Remote(_) => f.write_str("Remote"),
            Self::LiveTarget(_) => f.write_str("LiveTarget"),
            Self::CompanionBoundary(_) => f.write_str("CompanionBoundary"),
            Self::WindowFocusObserved { window, focused } => f
                .debug_struct("WindowFocusObserved")
                .field("window", window)
                .field("focused", focused)
                .finish(),
            Self::QuitRequested { window } => f
                .debug_struct("QuitRequested")
                .field("window", window)
                .finish(),
            Self::DesignPreview(msg) => {
                f.debug_tuple("DesignPreview").field(msg).finish()
            }
            Self::AppQuit(msg) => f.debug_tuple("AppQuit").field(msg).finish(),
            Self::Auth(msg) => write!(f, "DomainMessage::Auth({:?})", msg),
            Self::Library(msg) => {
                write!(f, "DomainMessage::Library({:?})", msg)
            }
            Self::LibraryStartup(msg) => {
                f.debug_tuple("LibraryStartup").field(msg).finish()
            }
            Self::Media(msg) => write!(f, "DomainMessage::Media({:?})", msg),
            Self::Player(msg) => write!(f, "DomainMessage::Player({:?})", msg),
            Self::Ui(msg) => write!(f, "DomainMessage::Ui({:?})", msg),
            Self::Metadata(msg) => {
                write!(f, "DomainMessage::Metadata({:?})", msg)
            }
            #[cfg(feature = "unimplemented")]
            Self::Streaming(msg) => {
                write!(f, "DomainMessage::Streaming({:?})", msg)
            }
            Self::Settings(msg) => {
                write!(f, "DomainMessage::Settings({:?})", msg)
            }
            Self::UserManagement(msg) => {
                write!(f, "DomainMessage::UserManagement({:?})", msg)
            }
            Self::Search(msg) => write!(f, "DomainMessage::Search({:?})", msg),
            Self::Focus(msg) => write!(f, "DomainMessage::Focus({:?})", msg),
            Self::ContentScoped { authority, message } => f
                .debug_struct("ContentScoped")
                .field("authority", authority)
                .field("message", message)
                .finish(),
            Self::NoOp => write!(f, "DomainMessage::NoOp"),
            Self::Tick => write!(f, "DomainMessage::Tick"),
            Self::ClearError => write!(f, "DomainMessage::ClearError"),
            Self::Event(event) => {
                write!(f, "DomainMessage::Event({:?})", event)
            }
        }
    }
}

/// Cross-domain event bus for coordination
#[derive(Clone, Debug)]
pub enum CrossDomainEvent {
    // Auth events
    UserAuthenticated(User, UserPermissions),
    UserLoggedOut,
    AuthenticationComplete, // Signals auth flow is complete and app should proceed
    AuthConfigurationChanged, // Auth settings/configuration was changed
    AuthCommandRequested(crate::domains::auth::messages::AuthCommand), // Request to execute auth command
    AuthCommandCompleted(
        crate::domains::auth::messages::AuthCommand,
        crate::domains::auth::messages::AuthCommandResult,
    ), // Auth command execution completed

    // Library events
    LibraryUpdated,
    MediaListChanged,
    LibrarySelected(LibraryId),
    LibrarySelectHome, // Select all libraries (show all content)
    RequestLibraryRefresh, // Request to refresh library list
    // NOTE: Library management events moved to direct messages in Task 2.5

    // Media events
    MediaStartedPlaying(MediaFile),
    MediaStopped,
    MediaPaused,
    MediaToggleFullscreen, // Toggle fullscreen mode
    MediaPlayWithId(MediaFile, MediaID), // Play media with tracking ID

    // Player coordination events
    MediaStarted(MediaID), // Player notifies media domain of started playback

    // Window management events
    HideWindow, // Hide the application window (e.g., for external MPV)
    RestoreWindow(bool), // Restore window with fullscreen state
    SetWindowMode(iced::window::Mode), // Set specific window mode

    NativePresenterAttached,
    NativePresenterUnavailable,
    PlaybackExited,

    WindowResized(iced::Size),
    DatabaseCleared, // Database was cleared, refresh needed
    // NOTE: Navigation events moved to direct UI messages in Task 2.3

    // Metadata events
    MetadataUpdated(MediaID),
    BatchMetadataReady(Vec<crate::infra::api_types::Media>),
    RequestBatchMetadataFetch(
        Vec<(uuid::Uuid, Vec<crate::infra::api_types::Media>)>,
    ), // Request batch metadata fetching
    MediaLoaded, // Media has been loaded and is ready

    // Additional library events
    LibraryChanged(LibraryId), // Library selection changed
    // Children updates for series/season detail views
    SeriesChildrenChanged(ferrex_core::player_prelude::SeriesID),
    SeasonChildrenChanged(ferrex_core::player_prelude::SeasonID),

    // Cleanup events for logout
    ClearMediaStore,      // Clear media store data
    ClearLibraries,       // Clear libraries and current_library_id
    ClearCurrentShowData, // Clear current show UI state (season_details, carousels)

    // ViewModels update events
    RequestViewModelRefresh, // Request UI domain to refresh all ViewModels

    // Search events
    SearchInProgress(bool), // Search is in progress (multi-consumer: UI loading state)
    // NOTE: Search command events moved to direct Search messages in Task 2.10
    NavigateToMedia(crate::infra::api_types::Media), // Navigate to selected media (UI event)
    RequestMediaDetails(crate::infra::api_types::Media), // Request details for media

    // Generic no-op event
    NoOp,
}

/// Event handler that domains can implement
pub trait DomainEventHandler {
    type Message;

    fn handle_event(
        &self,
        event: &CrossDomainEvent,
    ) -> Option<Task<Self::Message>>;
}
