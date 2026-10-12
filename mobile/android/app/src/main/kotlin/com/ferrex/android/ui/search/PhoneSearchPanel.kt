package com.ferrex.android.ui.search

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.selection.selectableGroup
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import coil.ImageLoader
import com.ferrex.android.core.image.FerrexImagePipeline
import com.ferrex.android.core.image.ImageRepository
import com.ferrex.android.core.image.ImageRequestKey
import com.ferrex.android.core.image.ImageResolution
import com.ferrex.android.core.image.PosterOnlyIidFallback
import com.ferrex.android.core.image.TmdbImageFallbackPolicy
import com.ferrex.android.core.library.ServerCacheScope
import com.ferrex.android.core.search.MediaSearchOutcome
import com.ferrex.android.core.search.MediaSearchRepository
import com.ferrex.android.core.search.PhoneSearchResultTab
import com.ferrex.android.core.search.SearchDetailTarget
import com.ferrex.android.core.search.SearchFailureKind
import com.ferrex.android.core.search.SearchMediaType
import com.ferrex.android.core.search.SearchResultRow
import com.ferrex.android.ui.components.FerrexActionButton
import com.ferrex.android.ui.components.FerrexActionRole
import com.ferrex.android.ui.components.FerrexAsyncImage
import com.ferrex.android.ui.components.FerrexImageFallback
import com.ferrex.android.ui.components.FerrexPosterPlaceholder
import com.ferrex.android.ui.components.FerrexStatusTone
import com.ferrex.android.ui.components.rememberScopedImageLoader
import com.ferrex.android.ui.components.rememberVisibleImageResolutionState
import com.ferrex.android.ui.components.TheaterPlateDensityRole
import com.ferrex.android.ui.components.TheaterPlateText
import com.ferrex.android.ui.components.TheaterPlateTypographyRole
import com.ferrex.android.ui.home.PhoneViewSwitch
import com.ferrex.android.ui.qa.FerrexQaTags
import com.ferrex.android.ui.theme.FerrexDesignTokens
import com.ferrex.android.ui.theme.ModernBrowseTypography
import com.ferrex.android.ui.theaterplate.FerrexStageDensityFamily
import com.ferrex.android.ui.theaterplate.tokens
import kotlinx.coroutines.delay

private const val SEARCH_DEBOUNCE_MILLIS = 350L
private const val PRODUCT_COPY_ALLOWS_PUBLIC_CDN_IMAGES = false

/** Normal Search uses typed pages; only a complete terminal Discovery proposal is projected locally. */
data class PhoneSearchResultTabs(
    val selected: PhoneSearchResultTab,
    val onSelect: (PhoneSearchResultTab) -> Unit,
)

@Composable
fun PhoneSearchPanel(
    scope: ServerCacheScope,
    searchRepository: MediaSearchRepository?,
    imageRepository: ImageRepository?,
    imagePipeline: FerrexImagePipeline?,
    onOpenResult: (SearchDetailTarget) -> Unit,
    modifier: Modifier = Modifier,
    onOpenDiagnostics: (() -> Unit)? = null,
    selectedLibraryId: String? = null,
    onClearSelectedCache: (() -> Unit)? = null,
    onClearAllCache: (() -> Unit)? = null,
    onChangeServer: (() -> Unit)? = null,
    onResetConnection: (() -> Unit)? = null,
    initialQuery: String = "",
    searchDebounceMillis: Long = SEARCH_DEBOUNCE_MILLIS,
    density: FerrexStageDensityFamily = FerrexStageDensityFamily.Standard,
    searchFilters: com.ferrex.android.core.search.SearchMediaFilters = com.ferrex.android.core.search.SearchMediaFilters(),
    resultTabs: PhoneSearchResultTabs? = null,
    query: String? = null,
    onQueryChange: ((String) -> Unit)? = null,
    recoveryLibraryId: String? = selectedLibraryId,
) {
    require((query == null) == (onQueryChange == null)) { "Controlled search query and callback must be supplied together" }
    var localQuery by rememberSaveable(scope.directoryName, initialQuery) { mutableStateOf(initialQuery) }
    val currentQuery = query ?: localQuery
    val changeQuery: (String) -> Unit = onQueryChange ?: { localQuery = it }
    // A result tab organizes the complete proposal; it is not a Discovery hard filter or run key.
    val discoveryFilters = searchFilters.copy(groupType = null)
    var discoveryRequested by remember(scope.directoryName, currentQuery, selectedLibraryId, discoveryFilters) { mutableStateOf(false) }
    val requestFilters = if (discoveryRequested) discoveryFilters else searchFilters
    var pageCursor by remember(scope.directoryName, currentQuery, selectedLibraryId, requestFilters) { mutableStateOf<String?>(null) }
    var accumulated by remember(scope.directoryName, currentQuery, selectedLibraryId, requestFilters) { mutableStateOf<MediaSearchOutcome.Results?>(null) }
    var retryNonce by remember(scope.directoryName) { mutableStateOf(0) }
    var uiState by remember(scope.directoryName, selectedLibraryId, requestFilters) {
        mutableStateOf<PhoneSearchUiState>(
            if (currentQuery.trim().length >= 2) PhoneSearchUiState.Loading(currentQuery.trim()) else PhoneSearchUiState.Idle,
        )
    }
    val typographyDensity = density.toSearchTypographyDensity()

    LaunchedEffect(searchRepository, scope.directoryName, currentQuery, retryNonce, searchDebounceMillis, pageCursor, discoveryRequested, selectedLibraryId, requestFilters) {
        val trimmed = currentQuery.trim()
        if (searchRepository == null) {
            uiState = PhoneSearchUiState.Unavailable
            return@LaunchedEffect
        }
        if (trimmed.isEmpty()) {
            uiState = PhoneSearchUiState.Idle
            return@LaunchedEffect
        }
        if (trimmed.length < 2) {
            uiState = PhoneSearchUiState.KeepTyping
            return@LaunchedEffect
        }
        if (!discoveryRequested && searchDebounceMillis > 0L) {
            delay(searchDebounceMillis)
        }
        if (pageCursor == null) uiState = PhoneSearchUiState.Loading(trimmed)
        if (selectedLibraryId != null && requestFilters.libraryIds.isNotEmpty() && selectedLibraryId !in requestFilters.libraryIds) {
            uiState = PhoneSearchUiState.Loaded(MediaSearchOutcome.Failure(trimmed, com.ferrex.android.core.search.SearchFailureKind.InvalidResponse, "The selected library does not match the active library filter. Adjust the filters and retry.", false))
            return@LaunchedEffect
        }
        val activeFilters = requestFilters.copy(libraryIds = selectedLibraryId?.let { listOf(it) } ?: requestFilters.libraryIds)
        val outcome = if (discoveryRequested) searchRepository.discover(scope, trimmed, activeFilters) else searchRepository.search(scope, trimmed, cursor = pageCursor, filters = activeFilters)
        val combined = if (outcome is MediaSearchOutcome.Results && pageCursor != null && accumulated != null) {
            outcome.copy(rows = accumulated!!.rows + outcome.rows)
        } else outcome
        if (combined is MediaSearchOutcome.Results) accumulated = combined
        uiState = PhoneSearchUiState.Loaded(combined)
    }

    val loadedOutcome = (uiState as? PhoneSearchUiState.Loaded)?.outcome
    val selectedTab = resultTabs?.selected
    val displayOutcome = remember(loadedOutcome, discoveryRequested, selectedTab) {
        // discover() returns all terminal choices with coverage and no cursor. Keep the full
        // outcome retained; never apply this projection to a paginated normal Search response.
        if (discoveryRequested && selectedTab != null && loadedOutcome is MediaSearchOutcome.Results &&
            loadedOutcome.discoveryCoverage != null && loadedOutcome.nextCursor == null) {
            val type = when (selectedTab) {
                PhoneSearchResultTab.Movies -> SearchMediaType.Movie
                PhoneSearchResultTab.Series -> SearchMediaType.Series
            }
            loadedOutcome.copy(rows = loadedOutcome.rows.filter { it.sourceId.type == type })
        } else loadedOutcome
    }
    val rows = (displayOutcome as? MediaSearchOutcome.Results)?.rows.orEmpty()
    val visibleKeys = remember(rows) {
        rows.filterIsInstance<SearchResultRow.Resolved>()
            .mapNotNull { it.imageKey }
            .distinct()
    }
    val imageLoader = rememberScopedImageLoader(imagePipeline, scope)
    val resolutions = rememberVisibleImageResolutionState(
        scope = scope,
        imageRepository = imageRepository,
        visibleKeys = visibleKeys,
    ).resolutions

    fun retrySearch() {
        discoveryRequested = false
        retryNonce += 1
    }

    Column(
        modifier = modifier
            .fillMaxWidth()
            .testTag(FerrexQaTags.Phone.SearchPanel),
        verticalArrangement = Arrangement.spacedBy(density.tokens().surfaceGap),
    ) {
        Column(
            modifier = Modifier
                .fillMaxWidth()
                .testTag(FerrexQaTags.Phone.SearchHeader)
                .semantics { contentDescription = "Flat search query section with query field and clear action" },
            verticalArrangement = Arrangement.spacedBy(density.tokens().surfaceGap),
        ) {
            TheaterPlateText(
                text = "Search available media",
                role = TheaterPlateTypographyRole.SectionTitle,
                densityRole = typographyDensity,
                maxLines = 2,
            )
            TheaterPlateText(
                text = "Search titles, matching episodes, and credited people across your available libraries.",
                role = TheaterPlateTypographyRole.StatusCopy,
                densityRole = typographyDensity,
                maxLines = 3,
            )
            Column(Modifier.fillMaxWidth()) {
                OutlinedTextField(
                    modifier = Modifier
                        .fillMaxWidth()
                        .testTag(FerrexQaTags.Phone.SearchField)
                        .semantics { contentDescription = "Search media query field" },
                    value = currentQuery,
                    onValueChange = changeQuery,
                    label = { Text("Movies, shows, seasons, episodes…") },
                    singleLine = true,
                    enabled = searchRepository != null,
                )
                resultTabs?.let { tabs ->
                    ModernBrowseTypography {
                        Row(Modifier.fillMaxWidth().selectableGroup().testTag("phone-search-result-tabs")) {
                            PhoneSearchResultTab.entries.forEach { tab ->
                                PhoneViewSwitch(tab.label, tabs.selected == tab) {
                                    if (tabs.selected != tab) tabs.onSelect(tab)
                                }
                            }
                        }
                    }
                }
            }
            FerrexActionButton(
                label = if (discoveryRequested && uiState is PhoneSearchUiState.Loading) "Cancel Discover" else "Discover",
                role = FerrexActionRole.Secondary,
                onClick = { pageCursor = null; if (discoveryRequested && uiState is PhoneSearchUiState.Loading) discoveryRequested = false else { discoveryRequested = true; retryNonce += 1 } },
                enabled = searchRepository != null && currentQuery.trim().length >= 2,
                modifier = Modifier.fillMaxWidth(),
                testTag = FerrexQaTags.Phone.searchAction("discover"),
                contentDescription = "Explicitly discover themes and similar works; watch history is off",
            )
            if (currentQuery.isNotEmpty()) {
                FerrexActionButton(
                    label = "Clear search",
                    role = FerrexActionRole.Secondary,
                    onClick = {
                        changeQuery("")
                        uiState = PhoneSearchUiState.Idle
                    },
                    modifier = Modifier.fillMaxWidth(),
                    testTag = FerrexQaTags.Phone.searchAction("clear"),
                    contentDescription = "Clear search query",
                )
            }
        }
        when (val state = uiState) {
            PhoneSearchUiState.Idle -> SearchCopy("Enter at least two characters to search the current server.", density)
            PhoneSearchUiState.KeepTyping -> SearchCopy("Keep typing to start search.", density)
            PhoneSearchUiState.Unavailable -> SearchCopy("Search is unavailable until the protected API client is ready.", density, error = true)
            is PhoneSearchUiState.Loading -> SearchLoading(state.query, density)
            is PhoneSearchUiState.Loaded -> SearchOutcomeContent(
                outcome = displayOutcome ?: state.outcome,
                imageLoader = imageLoader,
                scope = scope,
                density = density,
                onOpenResult = onOpenResult,
                onRetry = { pageCursor = null; retrySearch() },
                onRerunDiscovery = { pageCursor = null; discoveryRequested = true; retryNonce += 1 },
                onLoadMore = { pageCursor = it },
                onClear = {
                    changeQuery("")
                    uiState = PhoneSearchUiState.Idle
                },
                resolveImage = { key -> resolutions[key] },
                onOpenDiagnostics = onOpenDiagnostics,
                selectedLibraryId = recoveryLibraryId,
                onClearSelectedCache = onClearSelectedCache,
                onClearAllCache = onClearAllCache,
                onChangeServer = onChangeServer,
                onResetConnection = onResetConnection,
            )
        }
    }
}

@Composable
private fun SearchOutcomeContent(
    outcome: MediaSearchOutcome,
    imageLoader: ImageLoader?,
    scope: ServerCacheScope,
    density: FerrexStageDensityFamily,
    onOpenResult: (SearchDetailTarget) -> Unit,
    onRetry: () -> Unit,
    onRerunDiscovery: () -> Unit,
    onLoadMore: (String) -> Unit,
    onClear: () -> Unit,
    resolveImage: (ImageRequestKey) -> ImageResolution?,
    onOpenDiagnostics: (() -> Unit)?,
    selectedLibraryId: String?,
    onClearSelectedCache: (() -> Unit)?,
    onClearAllCache: (() -> Unit)?,
    onChangeServer: (() -> Unit)?,
    onResetConnection: (() -> Unit)?,
) {
    when (outcome) {
        MediaSearchOutcome.Idle -> SearchCopy("Enter at least two characters to search the current server.", density)
        is MediaSearchOutcome.NoResults -> {
            SearchStatusCard(
                title = "No results",
                body = "No available media matched “${outcome.query}”. Try a title, episode number, or person name.",
                density = density,
            )
            SearchActionRow(
                onRetry = onRetry,
                onClear = onClear,
                density = density,
                selectedLibraryId = selectedLibraryId,
                onClearSelectedCache = onClearSelectedCache,
                onClearAllCache = onClearAllCache,
                onChangeServer = onChangeServer,
                onResetConnection = onResetConnection,
                onOpenDiagnostics = onOpenDiagnostics,
            )
        }
        is MediaSearchOutcome.Failure -> {
            val title = when (outcome.kind) {
                SearchFailureKind.NetworkOffline -> "Search is offline"
                SearchFailureKind.Http -> "Search HTTP error"
                SearchFailureKind.Server -> "Server search error"
                SearchFailureKind.InvalidResponse -> "Search response changed"
            }
            SearchStatusCard(title = title, body = outcome.message, tone = FerrexStatusTone.Error, density = density)
            SearchActionRow(
                onRetry = onRetry,
                onClear = onClear,
                retryEnabled = outcome.retryable,
                onOpenDiagnostics = onOpenDiagnostics,
                density = density,
                selectedLibraryId = selectedLibraryId,
                onClearSelectedCache = onClearSelectedCache,
                onClearAllCache = onClearAllCache,
                onChangeServer = onChangeServer,
                onResetConnection = onResetConnection,
            )
        }
        is MediaSearchOutcome.Results -> {
            outcome.discoveryCoverage?.let { SearchCopy("Discovery: $it", density) }
            outcome.discoveryRequirements?.let { SearchCopy(it, density) }
            outcome.discoveryNotices.forEach { SearchCopy(it, density) }
            outcome.discoveryExplanationNotice?.let { notice ->
                SearchCopy(notice, density)
                FerrexActionButton(
                    label = "Run Discover again",
                    role = FerrexActionRole.Secondary,
                    onClick = onRerunDiscovery,
                    testTag = FerrexQaTags.Phone.searchAction("rerun-discovery"),
                    contentDescription = "Start a new Discover request for current catalog evidence",
                )
            }
            if (outcome.staleCache) {
                SearchStatusCard(
                    title = "Cache needs retry",
                    body = "Resolved rows use the current scoped cache. Cache misses stay visible and can be repaired with Retry sync.",
                    tone = FerrexStatusTone.StaleOffline,
                    density = density,
                )
            }
            if (imageLoader == null && outcome.rows.any { it is SearchResultRow.Resolved && it.imageKey != null }) {
                SearchStatusCard(
                    title = "Images unavailable",
                    body = "The image pipeline is unavailable; search keeps poster slots visible with placeholders instead of dropping results.",
                    tone = FerrexStatusTone.StaleOffline,
                    density = density,
                )
            }
            Column(
                modifier = Modifier
                    .fillMaxWidth()
                    .testTag(FerrexQaTags.Phone.SearchResults)
                    .semantics { contentDescription = "Grouped search results section with ${outcome.rows.size} row${if (outcome.rows.size == 1) "" else "s"}" },
                verticalArrangement = Arrangement.spacedBy(density.tokens().surfaceGap),
            ) {
                TheaterPlateText(
                    text = "Search results",
                    role = TheaterPlateTypographyRole.SectionTitle,
                    densityRole = density.toSearchTypographyDensity(),
                )
                outcome.rows.forEach { row ->
                    when (row) {
                        is SearchResultRow.Resolved -> ResolvedSearchRow(
                            row = row,
                            discoveryInterpretation = outcome.interpretationFor(row),
                            resolution = row.imageKey?.let(resolveImage),
                            scope = scope,
                            imageLoader = imageLoader,
                            density = density,
                            onOpenResult = onOpenResult,
                        )
                        is SearchResultRow.CacheMiss -> CacheMissRow(
                            row = row,
                            onRetry = onRetry,
                            onClear = onClear,
                            onOpenDiagnostics = onOpenDiagnostics,
                            density = density,
                            selectedLibraryId = selectedLibraryId,
                            onClearSelectedCache = onClearSelectedCache,
                            onClearAllCache = onClearAllCache,
                            onChangeServer = onChangeServer,
                            onResetConnection = onResetConnection,
                        )
                    }
                }
                outcome.nextCursor?.let { cursor ->
                    FerrexActionButton(label = "Load more results", role = FerrexActionRole.Secondary, onClick = { onLoadMore(cursor) }, modifier = Modifier.fillMaxWidth())
                }
            }
        }
    }
}

@Composable
private fun ResolvedSearchRow(
    row: SearchResultRow.Resolved,
    discoveryInterpretation: String?,
    resolution: ImageResolution?,
    scope: ServerCacheScope,
    imageLoader: ImageLoader?,
    density: FerrexStageDensityFamily,
    onOpenResult: (SearchDetailTarget) -> Unit,
) {
    val typographyDensity = density.toSearchTypographyDensity()
    val resultTag = FerrexQaTags.Phone.searchResult("${row.sourceId.type.routeSegment}-${row.sourceId.id}")
    Row(
        modifier = Modifier
            .fillMaxWidth()
            .testTag(resultTag)
            .semantics { contentDescription = "Search result ${row.title}. ${row.subtitle}. Action: Open." },
        horizontalArrangement = Arrangement.spacedBy(density.tokens().surfaceGap),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        val imageKey = row.imageKey
        if (imageLoader != null && imageKey != null) {
            Box(modifier = Modifier.width(76.dp)) {
                FerrexAsyncImage(
                    resolution = resolution,
                    imageLoader = imageLoader,
                    contentDescription = row.title,
                    category = imageKey.category,
                    fallback = if (resolution !is ImageResolution.Ready) {
                        row.runtimeFallback(scope.canonicalServerUrl)
                    } else {
                        null
                    },
                )
            }
        } else {
            FerrexPosterPlaceholder(
                label = if (imageKey == null) "No poster" else "Images unavailable",
                modifier = Modifier.width(76.dp),
            )
        }
        Column(
            modifier = Modifier.weight(1f),
            verticalArrangement = Arrangement.spacedBy(FerrexDesignTokens.Space.Xs),
        ) {
            TheaterPlateText(
                text = row.sourceId.type.jsonVariant,
                role = TheaterPlateTypographyRole.Metadata,
                densityRole = typographyDensity,
                color = MaterialTheme.colorScheme.primary,
            )
            TheaterPlateText(
                text = row.title,
                role = TheaterPlateTypographyRole.RailTitle,
                densityRole = typographyDensity,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
            )
            TheaterPlateText(
                text = row.subtitle,
                role = TheaterPlateTypographyRole.RailSubtitle,
                densityRole = typographyDensity,
                maxLines = 2,
                overflow = TextOverflow.Ellipsis,
            )
            if (row.discoveryFacts.isNotEmpty()) {
                TheaterPlateText(text = "Catalog facts: ${row.discoveryFacts.joinToString(" • ")}", role = TheaterPlateTypographyRole.RailSubtitle, densityRole = typographyDensity, maxLines = 8)
            }
            if (discoveryInterpretation != null) {
                TheaterPlateText(text = discoveryInterpretation, role = TheaterPlateTypographyRole.RailSubtitle, densityRole = typographyDensity, maxLines = 8)
            }
            TheaterPlateText(
                text = "Image ${resolution?.label ?: "queued"}",
                role = TheaterPlateTypographyRole.Metadata,
                densityRole = typographyDensity,
                maxLines = 1,
            )
        }
        FerrexActionButton(
            label = "Open",
            role = FerrexActionRole.Primary,
            onClick = { onOpenResult(row.target) },
            modifier = Modifier.width(92.dp),
            testTag = FerrexQaTags.Phone.searchAction("open-${row.sourceId.type.routeSegment}-${row.sourceId.id}"),
            contentDescription = "Open ${row.title}",
        )
    }
}

@Composable
private fun CacheMissRow(
    row: SearchResultRow.CacheMiss,
    onRetry: () -> Unit,
    onClear: () -> Unit,
    onOpenDiagnostics: (() -> Unit)?,
    density: FerrexStageDensityFamily,
    selectedLibraryId: String?,
    onClearSelectedCache: (() -> Unit)?,
    onClearAllCache: (() -> Unit)?,
    onChangeServer: (() -> Unit)?,
    onResetConnection: (() -> Unit)?,
) {
    SearchStatusCard(
        title = row.title,
        body = buildString {
            append(row.message)
            if (row.attemptedLibraryIds.isNotEmpty()) {
                append(" Attempted ")
                append(row.attemptedLibraryIds.size)
                append(" cached library root(s).")
            }
        },
        tone = FerrexStatusTone.Error,
        density = density,
        testTag = FerrexQaTags.Phone.searchResult("cache-miss-${row.sourceId.type.routeSegment}-${row.sourceId.id}"),
    )
    SearchActionRow(
        onRetry = onRetry,
        onClear = onClear,
        retryEnabled = row.retryable,
        onOpenDiagnostics = onOpenDiagnostics,
        density = density,
        selectedLibraryId = selectedLibraryId,
        onClearSelectedCache = onClearSelectedCache,
        onClearAllCache = onClearAllCache,
        onChangeServer = onChangeServer,
        onResetConnection = onResetConnection,
    )
}

@Composable
private fun SearchActionRow(
    onRetry: () -> Unit,
    onClear: () -> Unit,
    retryEnabled: Boolean = true,
    onOpenDiagnostics: (() -> Unit)? = null,
    density: FerrexStageDensityFamily,
    selectedLibraryId: String? = null,
    onClearSelectedCache: (() -> Unit)? = null,
    onClearAllCache: (() -> Unit)? = null,
    onChangeServer: (() -> Unit)? = null,
    onResetConnection: (() -> Unit)? = null,
) {
    Column(
        modifier = Modifier
            .fillMaxWidth()
            .testTag(FerrexQaTags.Phone.SearchActions),
        verticalArrangement = Arrangement.spacedBy(FerrexDesignTokens.Space.Sm),
    ) {
        FerrexActionButton(
            label = "Retry sync / search",
            role = FerrexActionRole.Retry,
            enabled = retryEnabled,
            onClick = onRetry,
            modifier = Modifier.fillMaxWidth(),
            testTag = FerrexQaTags.Phone.searchAction("retry"),
        )
        FerrexActionButton(
            label = "Clear search",
            role = FerrexActionRole.Secondary,
            onClick = onClear,
            modifier = Modifier.fillMaxWidth(),
            testTag = FerrexQaTags.Phone.searchAction("clear-results"),
        )
        onClearSelectedCache?.let {
            FerrexActionButton(
                label = "Clear selected cache",
                role = FerrexActionRole.Cache,
                enabled = selectedLibraryId != null,
                onClick = it,
                modifier = Modifier.fillMaxWidth(),
                testTag = FerrexQaTags.Phone.searchAction("clear-selected-cache"),
            )
        }
        onClearAllCache?.let {
            FerrexActionButton(
                label = "Clear all cache",
                role = FerrexActionRole.DestructiveReset,
                onClick = it,
                modifier = Modifier.fillMaxWidth(),
                testTag = FerrexQaTags.Phone.searchAction("clear-all-cache"),
            )
        }
        onChangeServer?.let {
            FerrexActionButton(
                label = "Change server",
                role = FerrexActionRole.Secondary,
                onClick = it,
                modifier = Modifier.fillMaxWidth(),
                testTag = FerrexQaTags.Phone.searchAction("change-server"),
            )
        }
        onResetConnection?.let {
            FerrexActionButton(
                label = "Reset connection",
                role = FerrexActionRole.DestructiveReset,
                onClick = it,
                modifier = Modifier.fillMaxWidth(),
                testTag = FerrexQaTags.Phone.searchAction("reset-connection"),
            )
        }
        onOpenDiagnostics?.let {
            FerrexActionButton(
                label = "Diagnostics",
                role = FerrexActionRole.Secondary,
                onClick = it,
                modifier = Modifier.fillMaxWidth(),
                testTag = FerrexQaTags.Phone.searchAction("diagnostics"),
            )
        }
    }
}

@Composable
private fun SearchLoading(query: String, density: FerrexStageDensityFamily) {
    Row(
        modifier = Modifier
            .fillMaxWidth()
            .semantics(mergeDescendants = true) { contentDescription = "Searching $query" },
        horizontalArrangement = Arrangement.spacedBy(FerrexDesignTokens.Space.Sm),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        CircularProgressIndicator()
        TheaterPlateText(
            text = "Searching “$query”…",
            role = TheaterPlateTypographyRole.StatusCopy,
            densityRole = density.toSearchTypographyDensity(),
        )
    }
}

@Composable
private fun SearchStatusCard(
    title: String,
    body: String,
    density: FerrexStageDensityFamily,
    tone: FerrexStatusTone = FerrexStatusTone.Secondary,
    testTag: String = FerrexQaTags.Phone.searchStatus(title),
) {
    Column(
        modifier = Modifier
            .fillMaxWidth()
            .testTag(testTag)
            .semantics(mergeDescendants = true) { contentDescription = "$title. $body" },
        verticalArrangement = Arrangement.spacedBy(FerrexDesignTokens.Space.Xs),
    ) {
        TheaterPlateText(
            text = title,
            role = TheaterPlateTypographyRole.StatusTitle,
            densityRole = density.toSearchTypographyDensity(),
            color = tone.searchTitleColor(),
        )
        TheaterPlateText(
            text = body,
            role = TheaterPlateTypographyRole.StatusCopy,
            densityRole = density.toSearchTypographyDensity(),
            maxLines = 4,
        )
    }
}

@Composable
private fun SearchCopy(message: String, density: FerrexStageDensityFamily, error: Boolean = false) {
    TheaterPlateText(
        text = message,
        role = TheaterPlateTypographyRole.StatusCopy,
        modifier = Modifier
            .fillMaxWidth()
            .semantics { contentDescription = message },
        densityRole = density.toSearchTypographyDensity(),
        color = if (error) MaterialTheme.colorScheme.error else MaterialTheme.colorScheme.onSurfaceVariant,
        maxLines = 3,
    )
}

private fun SearchResultRow.Resolved.runtimeFallback(serverUrl: String): FerrexImageFallback? = runtimeFallback(
    serverUrl = serverUrl,
    key = imageKey,
    publicFallbackPath = publicFallbackPath,
)

private fun runtimeFallback(
    serverUrl: String,
    key: ImageRequestKey?,
    publicFallbackPath: String?,
): FerrexImageFallback? {
    key ?: return null
    val iidUrl = PosterOnlyIidFallback.url(serverUrl, key)
    val tmdbUrl = TmdbImageFallbackPolicy.publicCdnUrl(
        publicPath = publicFallbackPath,
        category = key.category,
        backdropSize = key.backdropSize,
        productCopyAllowsPublicCdn = PRODUCT_COPY_ALLOWS_PUBLIC_CDN_IMAGES,
    )
    return when {
        iidUrl != null -> FerrexImageFallback(iidUrl, "Poster IID fallback")
        tmdbUrl != null -> FerrexImageFallback(tmdbUrl, "TMDB fallback")
        else -> null
    }
}

private fun FerrexStageDensityFamily.toSearchTypographyDensity(): TheaterPlateDensityRole = when (this) {
    FerrexStageDensityFamily.Compact -> TheaterPlateDensityRole.PhonePortrait
    FerrexStageDensityFamily.Standard -> TheaterPlateDensityRole.PhoneLandscape
    FerrexStageDensityFamily.TenFoot -> TheaterPlateDensityRole.Tv1080p
}

@Composable
private fun FerrexStatusTone.searchTitleColor() = when (this) {
    FerrexStatusTone.Error,
    FerrexStatusTone.DestructiveReset -> MaterialTheme.colorScheme.error
    FerrexStatusTone.StaleOffline -> MaterialTheme.colorScheme.tertiary
    else -> MaterialTheme.colorScheme.primary
}

private sealed interface PhoneSearchUiState {
    data object Idle : PhoneSearchUiState
    data object KeepTyping : PhoneSearchUiState
    data object Unavailable : PhoneSearchUiState
    data class Loading(val query: String) : PhoneSearchUiState
    data class Loaded(val outcome: MediaSearchOutcome) : PhoneSearchUiState
}
