//! Server-backed search with self-contained cards. Library sync is optional.
use crate::{
    error::SearchError,
    metrics::SearchPerformanceMetrics,
    presentation::{SearchMatchPresentation, SearchResultSection},
    types::{SearchPage, SearchResponse, SearchStrategy},
};
use ferrex_core::{
    api::types::search::{
        GlobalSearchCard, GlobalSearchGroupType, GlobalSearchMatch,
        GlobalSearchRequest,
    },
    query::types::SearchField,
};
use ferrex_model::LibraryId;
use ferrex_player_api::services::api::ApiService;
use ferrex_player_foundation::repository::RepositoryError;
use ferrex_player_repository::{Accessor, ReadOnly};
use std::{sync::Arc, time::Instant};

#[derive(Debug)]
pub struct SearchService {
    api_service: Option<Arc<dyn ApiService>>,
}
impl SearchService {
    pub fn new(
        api_service: Option<Arc<dyn ApiService>>,
        _repo_accessor: Option<Arc<Accessor<ReadOnly>>>,
    ) -> Self {
        Self { api_service }
    }
    pub async fn start_discovery(
        &self,
        prompt: &str,
        library_id: Option<LibraryId>,
        filters: ferrex_core::query::types::MediaFilters,
        target_count: usize,
    ) -> Result<
        ferrex_core::api::types::semantic_discovery::DiscoveryStartResponse,
        SearchError,
    > {
        let api = self.api_service.as_ref().ok_or_else(|| {
            SearchError::Server(
                "Connect to a server to build a collection.".into(),
            )
        })?;
        let filters = effective_filters(filters, library_id)?;
        let hard_filters = discovery_filters(&filters)?;
        if !(1..=10_000).contains(&target_count) {
            return Err(SearchError::Server(
                "Choose between 1 and 10,000 titles for the draft.".into(),
            ));
        }
        api.start_discovery(
            ferrex_core::api::types::semantic_discovery::DiscoveryRequest {
                pipeline: Default::default(),
                request_id: uuid::Uuid::now_v7(),
                prompt: prompt.into(),
                library_ids: filters
                    .library_ids
                    .iter()
                    .copied()
                    .map(LibraryId)
                    .collect(),
                filters: hard_filters,
                reference_media_ids: Vec::new(),
                pinned_media_ids: Vec::new(),
                target_count,
                use_watch_history: false,
                language: None,
            },
        )
        .await
        .map_err(|error| {
            SearchError::Server(format!("Couldn’t start the draft. {error}"))
        })
    }
    pub async fn read_discovery(
        &self,
        id: uuid::Uuid,
    ) -> Result<
        ferrex_core::api::types::semantic_discovery::DiscoveryRunRecord,
        SearchError,
    > {
        self.api_service.as_ref().ok_or_else(||SearchError::Server("Reconnect to check the draft.".into()))?.read_discovery(id).await.map_err(|error|SearchError::Server(format!("Couldn’t check the draft. {error}. Reconnect and try again.")))
    }
    pub async fn cancel_discovery(
        &self,
        id: uuid::Uuid,
    ) -> Result<(), SearchError> {
        self.api_service
            .as_ref()
            .ok_or_else(|| {
                SearchError::Server("Reconnect to cancel this draft.".into())
            })?
            .cancel_discovery(id)
            .await
            .map_err(|error| {
                SearchError::Server(format!(
                    "Couldn’t confirm cancellation. {error}"
                ))
            })
    }
    pub fn discovery_results(
        proposal: &ferrex_core::api::types::semantic_discovery::DiscoveryProposal,
    ) -> Vec<SearchResponse> {
        proposal
            .choices
            .iter()
            .map(|choice| {
                let mut result = if let Some(card) = choice.card.clone() {
                    let group = card.id.clone();
                    convert_card(card, None, group, false)
                } else {
                    SearchResponse {
                        media_ref: None,
                        title: choice.title.clone(),
                        subtitle: Some("Details unavailable".into()),
                        year: None,
                        poster_url: None,
                        match_label: String::new(),
                        search_match: None,
                        group_id: choice.media_id.as_uuid().to_string(),
                        is_episode_match: false,
                        discovery_facts: Vec::new(),
                        discovery_interpretation: None,
                        discovery_selection_rationale: None,
                        match_field: SearchField::Title,
                        library_id: None,
                    }
                };
                result.match_label = "Draft pick".into();
                result.discovery_facts = choice.facts.clone();
                result.discovery_interpretation =
                    crate::types::supports_discovery_contract(proposal)
                        .then(|| choice.interpretation.clone());
                result.discovery_selection_rationale =
                    crate::types::supports_discovery_contract(proposal)
                        .then(|| choice.selection_rationale.clone())
                        .flatten()
                        .filter(crate::types::supports_selection_rationale);
                result
            })
            .collect()
    }
    /// Project an authorized stored candidate through the same hydrated card
    /// path as the main picks. This does not grant reviewed membership.
    pub fn considered_result(
        candidate: &ferrex_core::api::types::semantic_discovery::DiscoveryConsideredCandidate,
    ) -> SearchResponse {
        let group = format!("considered:{}", candidate.media_id);
        let mut result = if let Some(card) = candidate.card.clone() {
            convert_card(card, None, group, false)
        } else {
            SearchResponse {
                media_ref: None,
                title: candidate.title.clone(),
                subtitle: Some("Details unavailable".into()),
                year: candidate.year,
                poster_url: None,
                match_label: String::new(),
                search_match: None,
                group_id: group,
                is_episode_match: false,
                discovery_facts: Vec::new(),
                discovery_interpretation: None,
                discovery_selection_rationale: None,
                match_field: SearchField::Title,
                library_id: None,
            }
        };
        result.match_label = "Classified alternative".into();
        result
    }
    pub fn has_network(&self) -> bool {
        self.api_service.is_some()
    }
    pub async fn search(
        &self,
        query: &str,
        fields: &[SearchField],
        _strategy: SearchStrategy,
        library_id: Option<LibraryId>,
        fuzzy: bool,
    ) -> Result<Vec<SearchResponse>, SearchError> {
        self.search_page_with_filters(
            query,
            fields,
            library_id,
            Default::default(),
            fuzzy,
            50,
            None,
        )
        .await
        .map(|page| page.results)
    }
    pub async fn search_page(
        &self,
        query: &str,
        fields: &[SearchField],
        library_id: Option<LibraryId>,
        page_size: usize,
        cursor: Option<String>,
    ) -> Result<SearchPage, SearchError> {
        self.search_page_with_filters(
            query,
            fields,
            library_id,
            Default::default(),
            true,
            page_size,
            cursor,
        )
        .await
    }
    pub async fn search_page_with_filters(
        &self,
        query: &str,
        fields: &[SearchField],
        library_id: Option<LibraryId>,
        filters: ferrex_core::query::types::MediaFilters,
        fuzzy: bool,
        page_size: usize,
        cursor: Option<String>,
    ) -> Result<SearchPage, SearchError> {
        self.search_page_for_group(
            query, fields, library_id, filters, fuzzy, page_size, cursor, None,
        )
        .await
    }

    /// Select parent groups before paging, independently of matching-item filters.
    pub async fn search_page_for_group(
        &self,
        query: &str,
        fields: &[SearchField],
        library_id: Option<LibraryId>,
        filters: ferrex_core::query::types::MediaFilters,
        fuzzy: bool,
        page_size: usize,
        cursor: Option<String>,
        group_type: Option<GlobalSearchGroupType>,
    ) -> Result<SearchPage, SearchError> {
        let service = self.api_service.as_ref().ok_or_else(|| {
            SearchError::Server(
                "Connect to a server to search your catalog".into(),
            )
        })?;
        let mut request = GlobalSearchRequest::new(query);
        request.fields = fields.to_vec();
        request.fuzzy = fuzzy;
        request.filters = effective_filters(filters, library_id)?;
        request.page_size = page_size;
        let further = cursor.is_some();
        request.cursor = cursor;
        request.group_type = group_type;
        let page = service.global_search(request).await.map_err(|error| {
            match error {
                RepositoryError::HttpStatus {
                    status: 400 | 409, ..
                } if further => SearchError::Outdated,
                error => SearchError::Server(format!(
                    "Search failed: {error}. Check the connection and retry."
                )),
            }
        })?;
        if let Some(kind) = group_type {
            let valid = page.group_type == Some(kind)
                && page.groups.iter().all(|group| {
                    matches!(
                        (kind, group.card.media_id),
                        (
                            GlobalSearchGroupType::Movie,
                            ferrex_model::MediaID::Movie(_)
                        ) | (
                            GlobalSearchGroupType::Series,
                            ferrex_model::MediaID::Series(_)
                        )
                    )
                });
            if !valid {
                return Err(SearchError::Server("The server did not preserve the selected result type. Update the server and retry.".into()));
            }
        }
        let mut results = Vec::new();
        for group in page.groups {
            let section = group
                .primary_match
                .iter()
                .chain(group.episodes.iter().map(|episode| &episode.matched))
                .map(SearchResultSection::for_match)
                .min()
                .unwrap_or(SearchResultSection::Other);
            let group_id = group.id;
            let episode_count = group.total_matching_episodes;
            let mut parent = convert_search_card(
                group.card,
                group.primary_match,
                group_id.clone(),
                false,
                section,
            );
            if episode_count > 0 {
                parent.subtitle = Some(format!(
                    "{} · {}{} matching episode{}",
                    parent.subtitle.as_deref().unwrap_or("Series"),
                    if group.episodes.len() < episode_count {
                        format!("{} of ", group.episodes.len())
                    } else {
                        String::new()
                    },
                    episode_count,
                    if episode_count == 1 { "" } else { "s" }
                ));
            }
            results.push(parent);
            for episode in group.episodes {
                results.push(convert_search_card(
                    episode.card,
                    Some(episode.matched),
                    group_id.clone(),
                    true,
                    section,
                ));
            }
        }
        Ok(SearchPage {
            results,
            total_groups: page.total_groups,
            next_cursor: page.next_cursor,
            policy_revision: page.policy_revision,
        })
    }
    pub async fn search_with_metrics(
        &self,
        query: &str,
        fields: &[SearchField],
        strategy: SearchStrategy,
        library_id: Option<LibraryId>,
        fuzzy: bool,
    ) -> (
        Result<Vec<SearchResponse>, SearchError>,
        SearchPerformanceMetrics,
    ) {
        let start = Instant::now();
        let result = self
            .search(query, fields, strategy, library_id, fuzzy)
            .await;
        let metric = SearchPerformanceMetrics {
            strategy,
            query_length: query.len(),
            field_count: fields.len(),
            execution_time: start.elapsed(),
            result_count: result.as_ref().map_or(0, Vec::len),
            success: result.is_ok(),
            network_latency: None,
            timestamp: start,
        };
        (result, metric)
    }
}
fn convert_search_card(
    card: GlobalSearchCard,
    matched: Option<GlobalSearchMatch>,
    group_id: String,
    child: bool,
    section: SearchResultSection,
) -> SearchResponse {
    let highlight_title = matched.as_ref().is_some_and(|m| {
        m.field == SearchField::Title
            && m.tier != ferrex_core::api::types::search::GlobalSearchMatchTier::StrongFuzzy
    });
    let mut result = convert_card(card, matched, group_id, child);
    result.search_match = Some(SearchMatchPresentation {
        section,
        highlight_title,
    });
    result
}
fn convert_card(
    card: GlobalSearchCard,
    matched: Option<GlobalSearchMatch>,
    group_id: String,
    is_episode_match: bool,
) -> SearchResponse {
    let label = matched.as_ref().map_or_else(|| "Matching episodes".into(), |m| format!("{} · {}", match m.tier { ferrex_core::api::types::search::GlobalSearchMatchTier::Exact => "Exact", ferrex_core::api::types::search::GlobalSearchMatchTier::Prefix => "Prefix", ferrex_core::api::types::search::GlobalSearchMatchTier::FullToken => "All words", ferrex_core::api::types::search::GlobalSearchMatchTier::StrongFuzzy => "Close title" }, m.label));
    SearchResponse {
        media_ref: Some(card.media),
        title: card.title,
        subtitle: card.subtitle,
        year: card.year.map(i32::from),
        poster_url: card.poster_path,
        match_label: label,
        search_match: None,
        match_field: matched.map_or(SearchField::Title, |m| m.field),
        library_id: Some(card.library_id),
        group_id,
        is_episode_match,
        discovery_facts: Vec::new(),
        discovery_interpretation: None,
        discovery_selection_rationale: None,
    }
}

fn effective_filters(
    mut filters: ferrex_core::query::types::MediaFilters,
    library_id: Option<LibraryId>,
) -> Result<ferrex_core::query::types::MediaFilters, SearchError> {
    if let Some(library) = library_id {
        if !filters.library_ids.is_empty()
            && !filters.library_ids.contains(&library.0)
        {
            return Err(SearchError::Server("The selected library does not match the active library filter. Adjust the filters and retry.".into()));
        }
        filters.library_ids = vec![library.0];
    }
    Ok(filters)
}

/// Convert only exact filters supported by Discovery; never silently relax one.
pub fn discovery_filters(
    filters: &ferrex_core::query::types::MediaFilters,
) -> Result<ferrex_core::api::types::lab::HardFilters, SearchError> {
    use ferrex_core::{
        api::types::lab::{HardFilters, MediaKind},
        query::types::MediaTypeFilter,
    };
    if filters.rating_range.is_some()
        || filters.resolution_range.is_some()
        || filters.watch_status.is_some()
    {
        return Err(SearchError::Server("Start a new idea without rating, resolution or watch-status filters.".into()));
    }
    let media_kinds = match filters.media_type {
        None => Vec::new(),
        Some(MediaTypeFilter::Movie) => vec![MediaKind::Movie],
        Some(MediaTypeFilter::Series) => vec![MediaKind::Series],
        Some(MediaTypeFilter::Episode | MediaTypeFilter::Season) => return Err(SearchError::Server("Collections include movies and series. Clear the episode or season filter.".into())),
    };
    Ok(HardFilters {
        media_kinds,
        genres_any: filters.genres.clone(),
        min_year: filters
            .year_range
            .as_ref()
            .map(|range| i32::from(range.min)),
        max_year: filters
            .year_range
            .as_ref()
            .map(|range| i32::from(range.max)),
        available_only: true,
        ..Default::default()
    })
}
