//! Search domain types and state management

use ferrex_core::query::types::SearchField;
use ferrex_model::{LibraryId, MediaID};
use std::collections::HashMap;
use std::time::{Duration, Instant};

use ferrex_player_api::api_types::Media;

use super::keyboard::TenFootKeyboardState;

pub const SEARCH_RESULTS_SCROLL_ID: &str = "search-window-results";

/// Where search UI is currently presented
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SearchPresentation {
    /// Search UI is hidden
    Hidden,
    /// Search is a primary application route.
    Page,
    /// Search UI is shown as an in-app overlay
    Overlay,
    /// Search UI is shown in a detached window
    DetachedWindow,
}

impl SearchPresentation {
    pub fn is_open(self) -> bool {
        !matches!(self, SearchPresentation::Hidden)
    }

    pub fn is_overlay(self) -> bool {
        matches!(self, SearchPresentation::Overlay)
    }
}

/// Search UI mode
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SearchMode {
    /// Dropdown overlay below search bar
    Dropdown,
    /// Full screen search view
    FullScreen,
}

/// Parent group selection for Search; presentation-only for explicit Discover.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum SearchMediaTab {
    #[default]
    Movies,
    Series,
}
impl SearchMediaTab {
    pub fn index(self) -> usize {
        match self {
            Self::Movies => 0,
            Self::Series => 1,
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            Self::Movies => "Movies",
            Self::Series => "Series",
        }
    }
    pub fn group_type(
        self,
    ) -> ferrex_core::api::types::search::GlobalSearchGroupType {
        use ferrex_core::api::types::search::GlobalSearchGroupType;
        match self {
            Self::Movies => GlobalSearchGroupType::Movie,
            Self::Series => GlobalSearchGroupType::Series,
        }
    }
    pub fn for_id(id: ferrex_model::MediaID) -> Self {
        match id {
            ferrex_model::MediaID::Movie(_) => Self::Movies,
            _ => Self::Series,
        }
    }
}

/// Search execution strategy
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SearchStrategy {
    /// Local (client-side) search — reserved for future use
    Client,
    /// Query server directly (current behavior)
    Server,
    /// Hybrid approach — reserved for future evaluation
    Hybrid,
}

/// Individual search result with relevance info
#[derive(Debug, Clone)]
pub struct SearchResponse {
    /// The media reference
    /// A returned Discovery identity may have no hydrated card. Keep its row.
    pub media_ref: Option<Media>,
    /// Display title
    pub title: String,
    /// Subtitle (e.g., "Series • S01E05" or "2024 • Action")
    pub subtitle: Option<String>,
    /// Year of release
    pub year: Option<i32>,
    /// Poster URL if available
    pub poster_url: Option<String>,
    /// Server evidence label; never a fabricated confidence percentage.
    pub match_label: String,
    pub search_match: Option<crate::presentation::SearchMatchPresentation>,
    pub group_id: String,
    pub is_episode_match: bool,
    pub discovery_facts: Vec<String>,
    pub discovery_interpretation: Option<String>,
    /// User-facing model opinion, separate from server-rendered catalog support.
    pub discovery_selection_rationale: Option<
        ferrex_core::api::types::semantic_discovery::DiscoverySelectionRationale,
    >,
    /// Which field matched the search
    pub match_field: SearchField,
    /// Library this result belongs to
    pub library_id: Option<LibraryId>,
}

impl SearchResponse {
    /// Explain credits and alternate names without repeating an ordinary title match.
    pub fn visible_match_evidence(&self) -> Option<&str> {
        let label = self
            .match_label
            .split_once(" · ")
            .map_or(self.match_label.as_str(), |(_, label)| label);
        (!label.is_empty()
            && (self.match_field != SearchField::Title
                || label.starts_with("Original title: ")
                || label.starts_with("Alternate title: ")))
        .then_some(label)
    }
}

#[derive(Debug, Clone)]
pub struct SearchPage {
    pub results: Vec<SearchResponse>,
    pub total_groups: usize,
    pub next_cursor: Option<String>,
    pub policy_revision: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SearchRequestIdentity {
    pub generation: u64,
    pub scope: String,
    pub query: String,
    pub fields: Vec<SearchField>,
    pub library_id: Option<LibraryId>,
    pub fuzzy: bool,
    pub filters_identity: String,
}

impl SearchRequestIdentity {
    fn same_query(&self, other: &Self) -> bool {
        self.scope == other.scope
            && self.query == other.query
            && self.fields == other.fields
            && self.library_id == other.library_id
            && self.fuzzy == other.fuzzy
            && self.filters_identity == other.filters_identity
    }
}

/// In-memory admitted page and view, retained independently for each result tab.
#[derive(Debug, Clone)]
pub struct SearchTabPage {
    identity: SearchRequestIdentity,
    captured_at: Instant,
    results: Vec<SearchResponse>,
    total: usize,
    loaded: usize,
    cursor: Option<String>,
    consumed_cursors: Vec<String>,
    scroll: f32,
    selected: Option<usize>,
    card_offsets: HashMap<String, f32>,
}

/// Search cache entry
#[derive(Debug, Clone)]
pub struct CachedSearchResponses {
    /// The cached results
    pub results: Vec<SearchResponse>,
    /// When this cache entry was created
    pub timestamp: Instant,
    /// Total number of results (for pagination)
    pub total_count: usize,
    /// The query that produced these results
    pub query: String,
    /// Strategy used to get these results
    pub strategy: SearchStrategy,
}

/// What somebody tried to do. When it did not work, another try repeats this
/// and nothing else.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Attempt {
    /// A search, or a draft.
    #[default]
    Search,
    /// To get a further page of the results.
    Page,
    /// To open one of the titles.
    Open(MediaID),
    /// To save one of the titles to a collection.
    Save(MediaID),
}

/// Main search domain state
#[derive(Debug, Clone)]
pub struct SearchState {
    pub discovery:
        Option<ferrex_core::api::types::semantic_discovery::DiscoveryProposal>,
    pub discovery_id: Option<uuid::Uuid>,
    /// An explanation is shown only after the user asks to inspect it.
    pub explanation_id: Option<String>,
    pub is_discovering: bool,
    pub discovery_started: Option<Instant>,
    pub discovery_target_count: usize,
    pub generation: u64,
    pub next_cursor: Option<String>,
    pub consumed_cursors: Vec<String>,
    pub loaded_groups: usize,
    /// Current search query
    pub query: String,
    /// Previous query (for incremental search)
    pub previous_query: Option<String>,
    /// Current search results
    pub results: Vec<SearchResponse>,
    /// Whether a search is in progress
    pub is_searching: bool,
    /// Current search presentation surface
    pub presentation: SearchPresentation,
    /// Current UI mode
    pub mode: SearchMode,
    /// Total result count (for pagination)
    pub total_results: usize,
    /// Number of results currently displayed
    pub displayed_results: usize,
    /// Results per page for pagination
    pub page_size: usize,
    /// Selected result index (for keyboard navigation)
    pub selected_index: Option<usize>,
    /// Current scroll offset of the search window results list (in pixels)
    pub window_scroll_offset: f32,
    /// Per-card reading and episode offsets within this result set.
    pub card_scroll_offsets: HashMap<String, f32>,
    pub media_tab: SearchMediaTab,
    pub tab_scroll_offsets: [f32; 2],
    pub tab_selections: [Option<usize>; 2],
    pub tab_pages: [Option<SearchTabPage>; 2],
    /// Indicates that escape was pressed once and next press should close
    pub escape_pending: bool,
    pub save_focused: bool,
    /// Search result cache (query -> results)
    pub cache: HashMap<String, CachedSearchResponses>,
    /// Cache TTL
    pub cache_ttl: Duration,
    /// Last search timestamp (for debouncing)
    pub last_search_time: Option<Instant>,
    /// Minimum time between searches
    pub debounce_duration: Duration,
    /// Current search strategy
    pub current_strategy: Option<SearchStrategy>,
    /// Error message if search failed
    pub error: Option<String>,
    /// What the error is about; see [`SearchState::fail`].
    pub failed: Attempt,
    /// An automatic search must never take the keyboard from the query.
    pub background_request: bool,
    /// Selected library for search scope
    pub library_id: Option<LibraryId>,
    /// Exact filters shared by deterministic Search and explicit Discover.
    pub filters: ferrex_core::query::types::MediaFilters,
    /// Search fields to include
    pub search_fields: Vec<SearchField>,
    /// Enable fuzzy matching
    pub fuzzy_matching: bool,
    /// Decision engine for strategy selection
    pub decision_engine: SearchDecisionEngine,
    /// Last search performance metric (for recording)
    pub last_metric: Option<super::metrics::SearchPerformanceMetrics>,
    /// 10-foot on-screen keyboard state for remote text entry.
    pub tenfoot_keyboard: TenFootKeyboardState,
}

impl Default for SearchState {
    fn default() -> Self {
        Self {
            discovery: None,
            discovery_id: None,
            explanation_id: None,
            is_discovering: false,
            discovery_started: None,
            discovery_target_count: 12,
            generation: 0,
            next_cursor: None,
            consumed_cursors: Vec::new(),
            loaded_groups: 0,
            query: String::new(),
            previous_query: None,
            results: Vec::new(),
            is_searching: false,
            presentation: SearchPresentation::Hidden,
            mode: SearchMode::Dropdown,
            total_results: 0,
            displayed_results: 0,
            page_size: 10, // Show 10 results in dropdown
            selected_index: None,
            window_scroll_offset: 0.0,
            card_scroll_offsets: HashMap::new(),
            media_tab: SearchMediaTab::default(),
            tab_scroll_offsets: [0.0; 2],
            tab_selections: [None; 2],
            tab_pages: [None, None],
            escape_pending: false,
            save_focused: false,
            cache: HashMap::new(),
            cache_ttl: Duration::from_secs(300), // 5 minute cache
            last_search_time: None,
            debounce_duration: Duration::from_millis(200),
            current_strategy: None,
            error: None,
            failed: Attempt::default(),
            background_request: false,
            library_id: None,
            filters: Default::default(),
            search_fields: vec![SearchField::All],
            fuzzy_matching: true,
            decision_engine: SearchDecisionEngine::new_simple(), // Start with simple engine
            last_metric: None,
            tenfoot_keyboard: TenFootKeyboardState::default(),
        }
    }
}

#[cfg_attr(
    any(
        feature = "profile-with-puffin",
        feature = "profile-with-tracy",
        feature = "profile-with-tracing"
    ),
    profiling::all_functions
)]
impl SearchState {
    /// Says what did not work, and why.
    pub fn fail(&mut self, attempt: Attempt, why: impl Into<String>) {
        self.failed = attempt;
        self.error = Some(why.into());
    }

    /// Whether the next page was asked for and did not get through.
    pub fn lacks_page(&self) -> bool {
        self.error.is_some() && self.failed == Attempt::Page
    }

    pub(crate) fn capture_tab_page(&mut self, identity: SearchRequestIdentity) {
        self.retain_tab_pages(&identity);
        self.tab_pages[self.media_tab.index()] = Some(SearchTabPage {
            identity,
            captured_at: Instant::now(),
            results: self.results.clone(),
            total: self.total_results,
            loaded: self.loaded_groups,
            cursor: self.next_cursor.clone(),
            consumed_cursors: self.consumed_cursors.clone(),
            scroll: self.window_scroll_offset,
            selected: self.selected_index,
            card_offsets: self.card_scroll_offsets.clone(),
        });
    }

    pub(crate) fn retain_tab_pages(
        &mut self,
        identity: &SearchRequestIdentity,
    ) {
        for page in &mut self.tab_pages {
            if page.as_ref().is_some_and(|page| {
                !page.identity.same_query(identity)
                    || page.captured_at.elapsed() >= self.cache_ttl
            }) {
                *page = None;
            }
        }
    }

    pub(crate) fn remember_tab_view(&mut self) {
        if let Some(page) = &mut self.tab_pages[self.media_tab.index()] {
            page.scroll = self.window_scroll_offset;
            page.selected = self.selected_index;
            page.card_offsets.clone_from(&self.card_scroll_offsets);
        }
    }

    pub(crate) fn restore_tab_page(
        &mut self,
        identity: &SearchRequestIdentity,
    ) -> bool {
        let Some(page) = self.tab_pages[self.media_tab.index()]
            .as_ref()
            .filter(|page| {
                page.identity.same_query(identity)
                    && page.captured_at.elapsed() < self.cache_ttl
            })
            .cloned()
        else {
            return false;
        };
        self.results = page.results;
        self.total_results = page.total;
        self.loaded_groups = page.loaded;
        self.displayed_results = self.results.len();
        self.next_cursor = page.cursor;
        self.consumed_cursors = page.consumed_cursors;
        self.window_scroll_offset = page.scroll;
        self.selected_index = page.selected;
        self.card_scroll_offsets = page.card_offsets;
        self.is_searching = false;
        self.error = None;
        true
    }

    /// Counts describe a complete selected-type query, never a loaded mixed page.
    pub fn tab_result_count(&self, tab: SearchMediaTab) -> Option<usize> {
        if self.discovery.is_some() || self.is_discovering {
            return Some(
                self.results
                    .iter()
                    .filter(|r| {
                        !r.is_episode_match && self.visible_in_tab(r, tab)
                    })
                    .count(),
            );
        }
        self.tab_pages[tab.index()].as_ref().map(|page| page.total)
    }
    /// Guard at presentation time as well as conversion, including restored rows.
    pub fn supports_discovery_explanations(&self) -> bool {
        self.discovery
            .as_ref()
            .is_some_and(supports_discovery_contract)
    }

    /// Recheck both format and exact displayed choice after restoration. A row
    /// retained from a parent must not supply the reason for a child result.
    pub fn selection_rationale<'a>(
        &self,
        result: &'a SearchResponse,
    ) -> Option<&'a str> {
        if !self.supports_discovery_explanations() {
            return None;
        }
        let rationale = result.discovery_selection_rationale.as_ref()?;
        if !supports_selection_rationale(rationale) {
            return None;
        }
        let current = self.discovery.as_ref()?.choices.iter().any(|choice| {
            let group_matches = choice.card.as_ref().map_or_else(
                || choice.media_id.as_uuid().to_string() == result.group_id,
                |card| card.id == result.group_id,
            );
            group_matches
                && choice
                    .selection_rationale
                    .as_ref()
                    .is_some_and(|stored| stored == rationale)
        });
        current.then_some(rationale.text.as_str())
    }

    pub fn selection_caveat<'a>(
        &self,
        result: &'a SearchResponse,
    ) -> Option<&'a str> {
        self.selection_rationale(result)?;
        result
            .discovery_selection_rationale
            .as_ref()?
            .caveat
            .as_deref()
    }

    pub fn discovery_explanation_notice(&self) -> Option<&'static str> {
        if self.supports_discovery_explanations() {
            return None;
        }
        match self.discovery.as_ref()?.selection_contract_version {
            None => Some("Older result explanations are hidden."),
            Some(_) => {
                Some("This result uses an unsupported explanation format.")
            }
        }
    }

    /// Missing Discovery cards still have a typed proposal identity. If the
    /// type itself is unavailable, keep the row reachable in either tab.
    pub fn result_media_tab(
        &self,
        result: &SearchResponse,
    ) -> Option<SearchMediaTab> {
        if result.is_episode_match {
            return Some(SearchMediaTab::Series);
        }
        match result.media_ref.as_ref() {
            Some(Media::Movie(_)) => Some(SearchMediaTab::Movies),
            Some(_) => Some(SearchMediaTab::Series),
            None => self.discovery.as_ref().and_then(|proposal| {
                proposal
                    .choices
                    .iter()
                    .find(|choice| {
                        choice.media_id.as_uuid().to_string() == result.group_id
                    })
                    .map(|choice| SearchMediaTab::for_id(choice.media_id))
            }),
        }
    }
    pub fn visible_in_tab(
        &self,
        result: &SearchResponse,
        tab: SearchMediaTab,
    ) -> bool {
        self.result_media_tab(result).is_none_or(|kind| kind == tab)
    }
    /// A draft is one ranked set. The media tabs below its picks filter
    /// only the additional candidates, never the titles being reviewed.
    pub fn visible_result(&self, result: &SearchResponse) -> bool {
        self.discovery.is_some() || self.visible_in_tab(result, self.media_tab)
    }

    pub fn visible_result_indices(&self) -> Vec<usize> {
        self.results
            .iter()
            .enumerate()
            .filter_map(|(index, result)| {
                self.visible_result(result).then_some(index)
            })
            .collect()
    }
    pub fn select_in_media_tab(&mut self, backwards: bool) {
        let visible = self.visible_result_indices();
        if visible.is_empty() {
            self.selected_index = None;
            return;
        }
        let position = self
            .selected_index
            .and_then(|index| visible.iter().position(|i| *i == index));
        let next = match (position, backwards) {
            (None, false) => 0,
            (None, true) => visible.len() - 1,
            (Some(index), false) => (index + 1) % visible.len(),
            (Some(index), true) => (index + visible.len() - 1) % visible.len(),
        };
        self.selected_index = Some(visible[next]);
    }
    pub fn set_media_tab(&mut self, tab: SearchMediaTab) {
        if self.media_tab == tab {
            return;
        }
        if self.discovery.is_some() {
            self.media_tab = tab;
            return;
        }
        self.tab_scroll_offsets[self.media_tab.index()] =
            self.window_scroll_offset;
        self.tab_selections[self.media_tab.index()] = self.selected_index;
        self.media_tab = tab;
        self.window_scroll_offset = self.tab_scroll_offsets[tab.index()];
        self.selected_index =
            self.tab_selections[tab.index()].filter(|index| {
                self.results
                    .get(*index)
                    .is_some_and(|result| self.visible_in_tab(result, tab))
            });
        self.escape_pending = false;
        self.save_focused = false;
    }
    pub fn reset_result_positions(&mut self) {
        self.window_scroll_offset = 0.0;
        self.selected_index = None;
        self.card_scroll_offsets.clear();
        self.tab_scroll_offsets = [0.0; 2];
        self.tab_selections = [None; 2];
    }

    /// Check if we should execute a new search (debouncing)
    pub fn should_search(&self) -> bool {
        if self.query.is_empty() {
            return false;
        }

        match self.last_search_time {
            None => true,
            Some(last_time) => last_time.elapsed() >= self.debounce_duration,
        }
    }

    /// Get cached results if available and not expired
    pub fn get_cached_results(
        &self,
        query: &str,
    ) -> Option<&CachedSearchResponses> {
        self.cache.get(query).and_then(|cached| {
            if cached.timestamp.elapsed() < self.cache_ttl {
                Some(cached)
            } else {
                None
            }
        })
    }

    /// Cache search results
    pub fn cache_results(
        &mut self,
        query: String,
        results: Vec<SearchResponse>,
        strategy: SearchStrategy,
    ) {
        let total_count = results.len();
        self.cache.insert(
            query.clone(),
            CachedSearchResponses {
                results,
                timestamp: Instant::now(),
                total_count,
                query,
                strategy,
            },
        );
    }

    /// Clear search state
    pub fn clear(&mut self) {
        self.tab_pages = [None, None];
        self.discovery = None;
        self.explanation_id = None;
        self.discovery_id = None;
        self.is_discovering = false;
        self.discovery_started = None;
        self.generation = self.generation.wrapping_add(1);
        self.next_cursor = None;
        self.consumed_cursors.clear();
        self.loaded_groups = 0;
        self.query.clear();
        self.previous_query = None;
        self.results.clear();
        self.is_searching = false;
        self.selected_index = None;
        self.save_focused = false;
        self.reset_result_positions();
        self.error = None;
        self.total_results = 0;
        self.displayed_results = 0;
        self.escape_pending = false;
        self.save_focused = false;
    }

    /// Navigate selection up
    pub fn select_previous(&mut self) {
        if self.results.is_empty() {
            return;
        }

        self.selected_index = match self.selected_index {
            None => Some(self.results.len() - 1),
            Some(0) => Some(self.results.len() - 1),
            Some(i) => Some(i - 1),
        };
    }

    /// Navigate selection down
    pub fn select_next(&mut self) {
        if self.results.is_empty() {
            return;
        }

        self.selected_index = match self.selected_index {
            None => Some(0),
            Some(i) if i >= self.results.len() - 1 => Some(0),
            Some(i) => Some(i + 1),
        };
    }

    /// Get currently selected result
    pub fn get_selected(&self) -> Option<&SearchResponse> {
        self.selected_index.and_then(|i| self.results.get(i))
    }

    /// Set search mode
    pub fn set_mode(&mut self, mode: SearchMode) {
        self.mode = mode;

        // Adjust page size based on mode
        self.page_size = match mode {
            SearchMode::Dropdown => 10,
            SearchMode::FullScreen => 50,
        };
        self.escape_pending = false;
    }
}

pub(crate) fn supports_discovery_contract(
    proposal: &ferrex_core::api::types::semantic_discovery::DiscoveryProposal,
) -> bool {
    match proposal.selection_contract_version {
        Some(2) => true,
        Some(4) => {
            proposal.query_plan.as_ref().is_some_and(|p| p.version == 3)
                && proposal.evaluation.as_ref().is_some_and(|e| e.version == 2)
        }
        Some(5) => {
            proposal
                .query_plan
                .as_ref()
                .is_some_and(|p| matches!(p.version, 3 | 4))
                && proposal.evaluation.as_ref().is_none_or(|e| e.version == 2)
        }
        Some(3) => {
            proposal
                .query_plan
                .as_ref()
                .is_some_and(|plan| matches!(plan.version, 1 | 2))
                && proposal
                    .evaluation
                    .as_ref()
                    .is_some_and(|evaluation| evaluation.version == 1)
        }
        _ => false,
    }
}

pub(crate) fn supports_selection_rationale(
    rationale: &ferrex_core::api::types::semantic_discovery::DiscoverySelectionRationale,
) -> bool {
    use ferrex_core::api::types::semantic_discovery::{
        DISCOVERY_SELECTION_RATIONALE_MAX_CHARS,
        DISCOVERY_SELECTION_RATIONALE_VERSION,
    };
    matches!(rationale.version, DISCOVERY_SELECTION_RATIONALE_VERSION | 2)
        && !rationale.text.trim().is_empty()
        && rationale.text.chars().count()
            <= DISCOVERY_SELECTION_RATIONALE_MAX_CHARS
        && rationale.caveat.as_ref().is_none_or(|text| {
            text.chars().count() <= DISCOVERY_SELECTION_RATIONALE_MAX_CHARS
                && !text.chars().any(char::is_control)
        })
}

/// Search decision engine that determines execution strategy
#[derive(Debug, Clone)]
pub struct SearchDecisionEngine {
    /// Optional performance metrics for informed decisions
    metrics: Option<Box<super::metrics::PerformanceHistory>>,
    /// Optional calibration results
    calibration: Option<super::calibrator::CalibrationResults>,
    /// Network monitor
    network_monitor: Option<Box<super::metrics::NetworkMonitor>>,
}

#[cfg_attr(
    any(
        feature = "profile-with-puffin",
        feature = "profile-with-tracy",
        feature = "profile-with-tracing"
    ),
    profiling::all_functions
)]
impl SearchDecisionEngine {
    /// Create a new simple decision engine (no metrics)
    pub fn new_simple() -> Self {
        Self {
            metrics: None,
            calibration: None,
            network_monitor: None,
        }
    }

    /// Create an enhanced decision engine with metrics
    pub fn new_with_metrics() -> Self {
        Self {
            metrics: Some(Box::new(super::metrics::PerformanceHistory::new())),
            calibration: None,
            network_monitor: Some(Box::new(
                super::metrics::NetworkMonitor::new(),
            )),
        }
    }

    /// Update calibration results
    pub fn set_calibration(
        &mut self,
        calibration: super::calibrator::CalibrationResults,
    ) {
        self.calibration = Some(calibration);
    }

    /// Record a search execution for learning
    pub fn record_execution(
        &mut self,
        metric: super::metrics::SearchPerformanceMetrics,
    ) {
        if let Some(ref mut metrics) = self.metrics {
            metrics.add_metric(metric);
        }
    }

    /// Record network success
    pub fn record_network_success(&mut self, latency: std::time::Duration) {
        if let Some(ref mut monitor) = self.network_monitor {
            monitor.record_success(latency);
        }
    }

    /// Record network failure
    pub fn record_network_failure(&mut self) {
        if let Some(ref mut monitor) = self.network_monitor {
            monitor.record_failure();
        }
    }

    /// Enhanced strategy determination using metrics if available
    pub fn determine_strategy_enhanced(
        &self,
        query: &str,
        data_completeness: f32,
        fields: &[SearchField],
        network_available: bool,
    ) -> SearchStrategy {
        let is_complex = Self::is_complex_query(query, fields);

        // If we have metrics and calibration, use enhanced decision
        if let Some(ref metrics) = self.metrics {
            // Check recent failures
            if metrics.has_recent_failures(SearchStrategy::Server, 0.5) {
                // Server is failing, prefer client
                return SearchStrategy::Client;
            }

            // Use calibration if available
            if let Some(ref calibration) = self.calibration {
                // If calibration strongly prefers one strategy, use it
                if let Some(client_ms) = calibration.client_baseline_ms
                    && let Some(server_ms) = calibration.server_baseline_ms
                {
                    // Strong preference based on 3x performance difference
                    if client_ms * 3 < server_ms {
                        return SearchStrategy::Client;
                    } else if server_ms * 3 < client_ms {
                        return SearchStrategy::Server;
                    }
                }
            }

            // Check network quality
            if let Some(ref monitor) = self.network_monitor
                && monitor.should_prefer_client()
            {
                return SearchStrategy::Client;
            }

            // Use historical performance data
            let client_avg =
                metrics.get_average_execution_time(SearchStrategy::Client);
            let server_avg =
                metrics.get_average_execution_time(SearchStrategy::Server);

            match (client_avg, server_avg) {
                (Some(client), Some(server)) => {
                    // Prefer faster strategy with 20% margin
                    if client.as_millis() * 120 < server.as_millis() * 100 {
                        SearchStrategy::Client
                    } else if server.as_millis() * 120
                        < client.as_millis() * 100
                    {
                        SearchStrategy::Server
                    } else {
                        SearchStrategy::Hybrid
                    }
                }
                _ => {
                    // Fall back to simple heuristics
                    Self::determine_strategy(
                        query,
                        data_completeness,
                        is_complex,
                        network_available,
                    )
                }
            }
        } else {
            // Use simple heuristics
            Self::determine_strategy(
                query,
                data_completeness,
                is_complex,
                network_available,
            )
        }
    }

    /// Simple strategy determination (backward compatible)
    pub fn determine_strategy(
        query: &str,
        data_completeness: f32,
        is_complex_query: bool,
        network_available: bool,
    ) -> SearchStrategy {
        // Simple heuristics for now
        if query.len() < 3 {
            // Short queries are fast on client
            SearchStrategy::Client
        } else if !network_available {
            // No network, must use client
            SearchStrategy::Client
        } else if is_complex_query {
            // Complex queries need server
            SearchStrategy::Server
        } else if data_completeness > 0.8 {
            // Good cache coverage, use client
            SearchStrategy::Client
        } else {
            // Mixed scenario, use hybrid
            SearchStrategy::Hybrid
        }
    }

    /// Check if a query is complex (needs server processing)
    pub fn is_complex_query(query: &str, fields: &[SearchField]) -> bool {
        // Complex if searching multiple fields or using special operators
        fields.len() > 1
            || fields.contains(&SearchField::Cast)
            || fields.contains(&SearchField::Crew)
            || query.contains("AND")
            || query.contains("OR")
            || query.contains("\"")
    }
}

/// Display only server-returned hard requirements; never parse semantic intent here.
pub fn describe_discovery_filters(
    filters: &ferrex_core::api::types::lab::HardFilters,
) -> Vec<String> {
    let mut labels = Vec::new();
    match (filters.min_year, filters.max_year) {
        (Some(min), Some(max)) => labels.push(format!("Released {min}–{max}")),
        (Some(min), None) => labels.push(format!("Released from {min}")),
        (None, Some(max)) => labels.push(format!("Released through {max}")),
        _ => {}
    }
    if !filters.genres_all.is_empty() {
        labels.push(filters.genres_all.join(" + "));
    }
    if !filters.genres_any.is_empty() {
        labels.push(filters.genres_any.join(" or "));
    }
    if let Some(minutes) = filters.max_runtime_minutes {
        labels.push(format!("Up to {minutes} min"));
    }
    if !filters.media_kinds.is_empty() {
        labels.push(
            filters
                .media_kinds
                .iter()
                .map(|kind| format!("{kind:?}"))
                .collect::<Vec<_>>()
                .join(" / "),
        );
    }
    labels
}
