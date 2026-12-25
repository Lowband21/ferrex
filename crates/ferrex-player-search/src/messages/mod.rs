//! Search domain messages and subscription DTOs.
//!
//! Message types cover query updates, result selection, calibration, keyboard
//! input, and search execution outcomes.

use super::keyboard::{TenFootKeyboardDirection, TenFootKeyboardKey};
use super::metrics::SearchPerformanceMetrics;
use super::types::{
    SearchMediaTab, SearchMode, SearchRequestIdentity, SearchResponse,
};
use ferrex_player_api::api_types::Media;

/// Search subscription payloads.
pub mod subscriptions;

/// Search domain messages
#[derive(Clone)]
pub enum SearchMessage {
    // User actions
    /// Update search query text
    UpdateQuery(String),
    /// Execute search (called after debounce)
    ExecuteSearch,
    /// Explicit semantic request; never emitted by typing or Search/Enter.
    Discover,
    CancelDiscovery,
    ToggleExplanation(String),
    /// Select a Search parent type, or locally filter explicit Discover results.
    SetMediaTab(SearchMediaTab),
    DiscoveryStarted {
        identity: SearchRequestIdentity,
        result: Result<
            ferrex_core::api::types::semantic_discovery::DiscoveryStartResponse,
            String,
        >,
    },
    DiscoveryPolled {
        identity: SearchRequestIdentity,
        proposal_id: uuid::Uuid,
        result: Result<
            ferrex_core::api::types::semantic_discovery::DiscoveryRunRecord,
            String,
        >,
    },
    DiscoveryCancellationFinished {
        report: bool,
        identity: SearchRequestIdentity,
        result: Result<(), String>,
    },
    /// Clear search and results
    ClearSearch,
    /// Select a search result
    SelectResult(Media),
    /// Load more results (pagination)
    LoadMore,
    /// Viewport-triggered paging is bound to the page that was actually shown.
    PrefetchMore {
        generation: u64,
        cursor: String,
    },
    /// Toggle between dropdown and fullscreen modes
    ToggleMode,
    /// Set specific mode
    SetMode(SearchMode),
    /// Navigate selection up
    SelectPrevious,
    /// Navigate selection down
    SelectNext,
    /// Select current highlighted result
    SelectCurrent,
    /// Focus the adjacent Save action, or return to the query input.
    ToggleSaveFocus {
        backward: bool,
    },
    /// Actual result-list scroll, retained across a Save modal.
    ResultsScrolled(f32),
    ResultsViewport {
        generation: u64,
        cursor: Option<String>,
        offset: f32,
        near_end: bool,
    },
    /// A bounded card reading surface or episode list was scrolled.
    CardScrolled(String, f32),
    /// The native query editor gained pointer or keyboard focus.
    QueryFocused,
    /// Handle escape press inside search window
    HandleEscape,
    /// Move focus within the 10-foot on-screen keyboard.
    TenFootKeyboardMove(TenFootKeyboardDirection),
    /// Activate the currently focused 10-foot on-screen keyboard key.
    TenFootKeyboardActivate,
    /// Press a specific 10-foot on-screen keyboard key.
    TenFootKeyboardPress(TenFootKeyboardKey),
    /// Show the 10-foot on-screen keyboard.
    ShowTenFootKeyboard,
    /// Hide the 10-foot on-screen keyboard.
    HideTenFootKeyboard,

    // Internal events
    /// Debounced search trigger
    SearchDebounced(SearchRequestIdentity),
    /// Results received from search execution
    ResultsReceived {
        identity: SearchRequestIdentity,
        results: Vec<SearchResponse>,
        total_count: usize,
        next_cursor: Option<String>,
        append: bool,
        group_count: usize,
    },
    /// Search error occurred
    SearchError {
        identity: SearchRequestIdentity,
        error: String,
    },
    /// A further page did not arrive. Without a reason the server refused it,
    /// because the results have changed since the first one.
    PageError {
        identity: SearchRequestIdentity,
        error: Option<String>,
    },
    /// Set searching state
    SetSearching(bool),
    /// Record search performance metrics
    RecordMetrics(SearchPerformanceMetrics),

    // Cross-domain coordination
    /// Request media details for result preview
    RequestMediaDetails(Media),
    /// Refresh search when media content changes
    RefreshFromMediaStore,

    // Internal calibration complete
    #[doc(hidden)]
    _CalibrationComplete(super::calibrator::CalibrationResults),

    /// Run calibration to determine optimal search strategy
    RunCalibration,
}

impl std::fmt::Debug for SearchMessage {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            // User actions
            Self::UpdateQuery(query) => write!(f, "UpdateQuery({})", query),
            Self::ExecuteSearch => write!(f, "ExecuteSearch"),
            Self::Discover => write!(f, "Discover"),
            Self::CancelDiscovery => write!(f, "CancelDiscovery"),
            Self::ToggleExplanation(_) => write!(f, "ToggleExplanation"),
            Self::DiscoveryStarted { .. } => write!(f, "DiscoveryStarted"),
            Self::DiscoveryPolled { .. } => write!(f, "DiscoveryPolled"),
            Self::DiscoveryCancellationFinished { .. } => {
                write!(f, "DiscoveryCancellationFinished")
            }
            Self::ClearSearch => write!(f, "ClearSearch"),
            Self::SelectResult(media_ref) => {
                write!(f, "SelectResult({:?})", media_ref)
            }
            Self::LoadMore => write!(f, "LoadMore"),
            Self::PrefetchMore { .. } => write!(f, "PrefetchMore"),
            Self::ToggleMode => write!(f, "ToggleMode"),
            Self::SetMode(mode) => write!(f, "SetMode({:?})", mode),
            Self::SelectPrevious => write!(f, "SelectPrevious"),
            Self::SelectNext => write!(f, "SelectNext"),
            Self::SelectCurrent => write!(f, "SelectCurrent"),
            Self::ToggleSaveFocus { backward } => {
                write!(f, "ToggleSaveFocus({backward})")
            }
            Self::ResultsScrolled(y) => write!(f, "ResultsScrolled({y})"),
            Self::ResultsViewport { offset, .. } => {
                write!(f, "ResultsViewport({offset})")
            }
            Self::CardScrolled(_, y) => write!(f, "CardScrolled({y})"),
            Self::QueryFocused => write!(f, "QueryFocused"),
            Self::SetMediaTab(tab) => write!(f, "SetMediaTab({tab:?})"),
            Self::HandleEscape => write!(f, "HandleEscape"),
            Self::TenFootKeyboardMove(direction) => {
                write!(f, "TenFootKeyboardMove({direction:?})")
            }
            Self::TenFootKeyboardActivate => {
                write!(f, "TenFootKeyboardActivate")
            }
            Self::TenFootKeyboardPress(key) => {
                write!(f, "TenFootKeyboardPress({key:?})")
            }
            Self::ShowTenFootKeyboard => write!(f, "ShowTenFootKeyboard"),
            Self::HideTenFootKeyboard => write!(f, "HideTenFootKeyboard"),

            // Internal events
            Self::SearchDebounced(query) => {
                write!(f, "SearchDebounced({:?})", query)
            }
            Self::ResultsReceived {
                identity,
                results,
                total_count,
                ..
            } => {
                write!(
                    f,
                    "ResultsReceived(query: {}, results: {}, total: {})",
                    identity.query,
                    results.len(),
                    total_count
                )
            }
            Self::SearchError { error, .. } => {
                write!(f, "SearchError({})", error)
            }
            Self::PageError { error, .. } => {
                write!(f, "PageError({:?})", error)
            }
            Self::SetSearching(searching) => {
                write!(f, "SetSearching({})", searching)
            }
            Self::RecordMetrics(_) => write!(f, "RecordMetrics(...)"),

            // Cross-domain coordination
            Self::RequestMediaDetails(media_ref) => {
                write!(f, "RequestMediaDetails({:?})", media_ref)
            }
            Self::RefreshFromMediaStore => write!(f, "RefreshFromMediaStore"),

            // Internal calibration
            Self::_CalibrationComplete(_) => {
                write!(f, "_CalibrationComplete(...)")
            }
            Self::RunCalibration => write!(f, "RunCalibration"),
        }
    }
}

/// Search domain events that other domains can listen to
#[derive(Clone, Debug)]
pub enum SearchEvent {
    /// Search query changed
    QueryChanged(String),
    /// Search started
    SearchStarted,
    /// Search completed with result count
    SearchCompleted(usize),
    /// User selected a search result
    ResultSelected(Media),
    /// Search mode changed
    ModeChanged(SearchMode),
    /// Search cleared
    SearchCleared,
}

impl SearchMessage {
    /// Convert to string for debugging
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::UpdateQuery(_) => "UpdateQuery",
            Self::ExecuteSearch => "ExecuteSearch",
            Self::Discover => "Discover",
            Self::CancelDiscovery => "CancelDiscovery",
            Self::ToggleExplanation(_) => "ToggleExplanation",
            Self::DiscoveryStarted { .. } => "DiscoveryStarted",
            Self::DiscoveryPolled { .. } => "DiscoveryPolled",
            Self::DiscoveryCancellationFinished { .. } => {
                "DiscoveryCancellationFinished"
            }
            Self::ClearSearch => "ClearSearch",
            Self::SelectResult(_) => "SelectResult",
            Self::LoadMore => "LoadMore",
            Self::PrefetchMore { .. } => "PrefetchMore",
            Self::ToggleMode => "ToggleMode",
            Self::SetMode(_) => "SetMode",
            Self::SelectPrevious => "SelectPrevious",
            Self::SelectNext => "SelectNext",
            Self::SelectCurrent => "SelectCurrent",
            Self::ToggleSaveFocus { .. } => "ToggleSaveFocus",
            Self::ResultsScrolled(_) => "ResultsScrolled",
            Self::ResultsViewport { .. } => "ResultsViewport",
            Self::CardScrolled(..) => "CardScrolled",
            Self::QueryFocused => "QueryFocused",
            Self::SetMediaTab(_) => "SetMediaTab",
            Self::HandleEscape => "HandleEscape",
            Self::TenFootKeyboardMove(_) => "TenFootKeyboardMove",
            Self::TenFootKeyboardActivate => "TenFootKeyboardActivate",
            Self::TenFootKeyboardPress(_) => "TenFootKeyboardPress",
            Self::ShowTenFootKeyboard => "ShowTenFootKeyboard",
            Self::HideTenFootKeyboard => "HideTenFootKeyboard",
            Self::SearchDebounced(_) => "SearchDebounced",
            Self::ResultsReceived { .. } => "ResultsReceived",
            Self::SearchError { .. } => "SearchError",
            Self::PageError { .. } => "PageError",
            Self::SetSearching(_) => "SetSearching",
            Self::RecordMetrics(_) => "RecordMetrics",
            Self::RequestMediaDetails(_) => "RequestMediaDetails",
            Self::RefreshFromMediaStore => "RefreshFromMediaStore",
            Self::_CalibrationComplete(_) => "_CalibrationComplete",
            Self::RunCalibration => "RunCalibration",
        }
    }
}
