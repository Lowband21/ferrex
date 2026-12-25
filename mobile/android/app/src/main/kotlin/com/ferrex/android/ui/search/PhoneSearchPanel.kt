package com.ferrex.android.ui.search

import androidx.compose.foundation.layout.*
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.LazyListScope
import androidx.compose.foundation.lazy.itemsIndexed
import androidx.compose.foundation.selection.selectableGroup
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.*
import androidx.compose.foundation.relocation.BringIntoViewRequester
import androidx.compose.foundation.relocation.bringIntoViewRequester
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.focus.onFocusChanged
import androidx.compose.ui.platform.LocalFocusManager
import androidx.compose.ui.platform.LocalSoftwareKeyboardController
import androidx.compose.ui.platform.LocalWindowInfo
import androidx.compose.ui.layout.onSizeChanged
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.IntSize
import com.ferrex.android.core.search.*
import com.ferrex.android.ui.components.*
import com.ferrex.android.ui.home.PhoneViewSwitch
import com.ferrex.android.ui.qa.FerrexQaTags
import com.ferrex.android.ui.theme.FerrexDesignTokens
import com.ferrex.android.ui.theme.ModernBrowseTypography
import com.ferrex.android.ui.theaterplate.FerrexStageDensityFamily
import com.ferrex.android.ui.theaterplate.tokens
import kotlinx.coroutines.flow.collect
import kotlinx.coroutines.flow.distinctUntilChanged

/** One controlled viewport. The retained root owns every request, cursor and image demand. */
@OptIn(ExperimentalLayoutApi::class)
@Composable
internal fun PhoneSearchPanel(
    presentation: PhoneSearchPresentation,
    modifier: Modifier = Modifier,
    onOpenDiagnostics: (() -> Unit)? = null,
    selectedLibraryId: String? = null,
    onClearSelectedCache: (() -> Unit)? = null,
    onClearAllCache: (() -> Unit)? = null,
    onChangeServer: (() -> Unit)? = null,
    onResetConnection: (() -> Unit)? = null,
    density: FerrexStageDensityFamily = FerrexStageDensityFamily.Standard,
    leadingContent: LazyListScope.() -> Unit = {},
    trailingContent: LazyListScope.() -> Unit = {},
    rowActionLabel: String = "Open",
    compactEditing: Boolean = false,
) {
    val state = presentation.state
    val rowKeys = remember(state.rows) { state.rows.mapTo(HashSet()) { it.key } }
    val onVisibleRows by rememberUpdatedState(presentation.actions.onVisibleRows)
    // Both list branches publish into the same scoped, bounded artwork owner.
    LaunchedEffect(presentation.listState, state.identityKey, state.generation, rowKeys) {
        snapshotFlow {
            presentation.listState.layoutInfo.visibleItemsInfo.mapNotNull { item ->
                (item.key as? String)?.takeIf { it in rowKeys }
            }
        }.distinctUntilChanged().collect { onVisibleRows(it) }
    }
    val queryEnabled = state.phase != PhoneSearchPhase.Unavailable
    val queryInput = rememberPhoneSearchQueryInput(presentation.queryIdentity, state.query) {
        presentation.queryCurrent() && queryEnabled
    }
    var queryViewport by remember { mutableStateOf(IntSize.Zero) }
    val focusManager = LocalFocusManager.current
    val liveState by rememberUpdatedState(state)
    val actions = presentation.actions.copy(onClear = {
        if (queryInput.clear()) {
            focusManager.clearFocus()
            presentation.actions.onClear()
        }
    }, onOpenRow = { key ->
        if (presentation.opensDetail && queryInput.admitted() &&
            state.identityKey == liveState.identityKey && state.generation == liveState.generation) {
            queryInput.retire()
            focusManager.clearFocus()
        }
        presentation.actions.onOpenRow(key)
    })
    val rendered = presentation.copy(actions = actions)
    ModernBrowseTypography {
        MaterialTheme(colorScheme = MaterialTheme.colorScheme.copy(secondary = MaterialTheme.colorScheme.primary)) {
            LazyColumn(
                state = presentation.listState,
                modifier = modifier.fillMaxSize().testTag(FerrexQaTags.Phone.SearchPanel)
                    .onSizeChanged { queryViewport = it },
                contentPadding = PaddingValues(horizontal = 16.dp,
                    vertical = if (compactEditing) 0.dp else PhoneSearchListVerticalPadding),
                verticalArrangement = Arrangement.spacedBy(density.tokens().surfaceGap),
            ) {
                leadingContent()
                item(key = "search:query", contentType = "query") {
                    Column(
                        Modifier.fillMaxWidth().testTag(FerrexQaTags.Phone.SearchHeader),
                        verticalArrangement = Arrangement.spacedBy(density.tokens().surfaceGap),
                    ) {
                        SearchQueryField(queryInput, queryEnabled, actions.onQueryChange, compactEditing, queryViewport,
                            state.resultTab, actions.onClear)
                    }
                }
                item(key = "search:tabs", contentType = "tabs") {
                    ModernBrowseTypography {
                        Row(Modifier.fillMaxWidth().selectableGroup().testTag("phone-search-result-tabs")) {
                            PhoneSearchResultTab.entries.forEach { tab ->
                                PhoneViewSwitch(tab.label, state.resultTab == tab, Modifier.weight(1f)) {
                                    if (state.resultTab != tab) actions.onResultTab(tab)
                                }
                            }
                        }
                    }
                }
                item(key = "search:status", contentType = "status") {
                    when (state.phase) {
                        PhoneSearchPhase.Idle -> if (state.query.isBlank()) {
                            Column(Modifier.fillMaxWidth().padding(vertical = 20.dp), verticalArrangement = Arrangement.spacedBy(6.dp)) {
                                Text("Search your library", style = MaterialTheme.typography.titleLarge,
                                    modifier = Modifier.semantics { heading() })
                                SearchCopy(if (state.resultTab == PhoneSearchResultTab.Movies)
                                    "Enter a movie title or a cast or crew member’s name."
                                    else "Find a show, a person or an episode. Matching episodes appear under their series.", density)
                            }
                        }
                        PhoneSearchPhase.KeepTyping -> SearchCopy("Enter one more character to search.", density)
                        PhoneSearchPhase.Unavailable -> SearchCopy("Connect to the server to search your library.", density, error = true)
                        PhoneSearchPhase.LoadingFirst -> SearchLoading(state.query, density)
                        PhoneSearchPhase.Ready -> when (val outcome = state.outcome) {
                            is MediaSearchOutcome.NoResults -> {
                                val other = if (state.resultTab == PhoneSearchResultTab.Movies) PhoneSearchResultTab.Series else PhoneSearchResultTab.Movies
                                Column {
                                    SearchStatusCard("No matching ${state.resultTab.label.lowercase()}",
                                        "Check the spelling of “${outcome.query}” or try another name.", density)
                                    TextButton({ actions.onResultTab(other) }) { Text("Search ${other.label.lowercase()} instead") }
                                }
                            }
                            is MediaSearchOutcome.Failure -> SearchStatusCard(
                                title = when (outcome.kind) {
                                    SearchFailureKind.NetworkOffline -> "Search is offline"
                                    SearchFailureKind.Http -> "Search unavailable"
                                    SearchFailureKind.Server -> "The server couldn’t search"
                                    SearchFailureKind.InvalidResponse -> "Search response changed"
                                }, body = outcome.message, density = density, tone = FerrexStatusTone.Error)
                            is MediaSearchOutcome.Results -> {
                                val kind = when {
                                    state.resultTab == PhoneSearchResultTab.Series -> "series"
                                    outcome.totalGroups == 1 -> "movie"
                                    else -> "movies"
                                }
                                SearchCopy(if (state.rows.isEmpty()) "No $kind found."
                                    else "${outcome.totalGroups} matching $kind", density)
                            }
                            else -> Unit
                        }
                    }
                }
                val outcome = state.outcome as? MediaSearchOutcome.Results
                if (outcome?.staleCache == true) item(key = "search:notice:stale", contentType = "notice") {
                    SearchStatusCard("Cache needs retry", "Cache misses stay visible and can be repaired with Retry sync.", density, FerrexStatusTone.StaleOffline)
                }
                itemsIndexed(state.rows, key = { _, entry -> entry.key }, contentType = { _, entry -> if (entry.row is SearchResultRow.Resolved) "result" else "cache-miss" }) { index, entry ->
                    Column(verticalArrangement = Arrangement.spacedBy(density.tokens().surfaceGap)) {
                    val section = (entry.row as? SearchResultRow.Resolved)?.searchSection
                    val previous = (state.rows.getOrNull(index - 1)?.row as? SearchResultRow.Resolved)?.searchSection
                    if (section != null && section != previous) {
                        TheaterPlateText(section.label, TheaterPlateTypographyRole.SectionTitle,
                            modifier = Modifier.semantics { heading() }, densityRole = density.toSearchTypographyDensity())
                    }
                    when (val row = entry.row) {
                        is SearchResultRow.Resolved -> ResolvedSearchRow(entry, rendered, density, rowActionLabel)
                        is SearchResultRow.CacheMiss -> Column(verticalArrangement = Arrangement.spacedBy(density.tokens().surfaceGap)) {
                            CacheMissRow(row, state.canRetry, actions.onRetry, actions.onClear, onOpenDiagnostics,
                                density, selectedLibraryId, onClearSelectedCache, onClearAllCache, onChangeServer, onResetConnection)
                        }
                    }
                    }
                }
                state.appendError?.let { failure -> item(key = "search:append-error", contentType = "status") {
                    SearchStatusCard("More results unavailable", failure.message, density, FerrexStatusTone.Error)
                } }
                if (state.canLoadMore || state.appending || state.appendError != null) item(key = "search:more", contentType = "actions") {
                    if (state.appending) SearchLoading(state.query, density) else FerrexActionButton(
                        label = if (state.appendError != null) "Retry more results" else "Load more results",
                        role = FerrexActionRole.Secondary, onClick = if (state.appendError != null) actions.onRetry else actions.onLoadMore,
                        enabled = if (state.appendError != null) state.canRetry else state.canLoadMore, modifier = Modifier.fillMaxWidth(),
                        testTag = FerrexQaTags.Phone.searchAction("more"),
                    )
                }
                if (state.outcome is MediaSearchOutcome.Failure) {
                    item(key = "search:recovery", contentType = "actions") {
                        SearchActionRow(actions.onRetry, actions.onClear, state.canRetry, onOpenDiagnostics, density,
                            selectedLibraryId, onClearSelectedCache, onClearAllCache, onChangeServer, onResetConnection)
                    }
                }
                trailingContent()
            }
        }
    }
}

@OptIn(ExperimentalLayoutApi::class, androidx.compose.foundation.ExperimentalFoundationApi::class)
@Composable
private fun SearchQueryField(input: PhoneSearchQueryInput, enabled: Boolean, onQuery: (String) -> Unit,
    compactEditing: Boolean, viewport: IntSize, tab: PhoneSearchResultTab, onClear: () -> Unit) {
    val requester = remember { FocusRequester() }
    val bringIntoView = remember { BringIntoViewRequester() }
    val widget = remember(input) { input.beginWidget() }
    val windowFocused = LocalWindowInfo.current.isWindowFocused
    val liveWindowFocused by rememberUpdatedState(windowFocused)
    val imeVisible = WindowInsets.isImeVisible
    val keyboard = LocalSoftwareKeyboardController.current
    val focusManager = LocalFocusManager.current
    DisposableEffect(input, widget) { onDispose { input.endWidget(widget, liveWindowFocused) } }
    LaunchedEffect(input, widget, windowFocused, enabled) {
        if (!enabled || !windowFocused || !input.shouldRestore(widget)) return@LaunchedEffect
        withFrameNanos { }
        if (!input.shouldRestore(widget)) return@LaunchedEffect
        requester.requestFocus()
        withFrameNanos { }
        if (input.hasFocus(widget) && input.shouldRestore(widget)) {
            if (input.imeWanted) keyboard?.show() else keyboard?.hide()
            input.finishRestore(widget)
        }
    }
    LaunchedEffect(input, widget, windowFocused, imeVisible, input.widgetFocused, input.restorePending, compactEditing, viewport) {
        input.keyboardChanged(widget, imeVisible, windowFocused)
        if (windowFocused && input.hasFocus(widget) && !input.restorePending) bringIntoView.bringIntoView()
    }
    OutlinedTextField(
        value = input.value,
        onValueChange = { value -> if (input.change(widget, value)) onQuery(value.text) },
        modifier = Modifier.fillMaxWidth().testTag(FerrexQaTags.Phone.SearchField)
            .bringIntoViewRequester(bringIntoView).focusRequester(requester)
            .onFocusChanged { input.focusChanged(widget, it.isFocused, liveWindowFocused) }
            .semantics { contentDescription = "Search media query field" },
        label = if (compactEditing) null else ({ Text("Search ${tab.label.lowercase()}") }),
        shape = androidx.compose.foundation.shape.RoundedCornerShape(14.dp),
        leadingIcon = { BrowseIcon("search") },
        trailingIcon = if (input.value.text.isNotEmpty()) ({
            androidx.compose.material3.IconButton(onClear, enabled = enabled,
                modifier = Modifier.testTag(FerrexQaTags.Phone.searchAction("clear"))
                    .semantics { contentDescription = "Clear search" }) { BrowseIcon("close", size = 18.dp) }
        }) else null,
        placeholder = { Text(if (tab == PhoneSearchResultTab.Movies) "Movie title or person" else "Series, episode or person",
            maxLines = 1, overflow = TextOverflow.Ellipsis) },
        keyboardOptions = KeyboardOptions(imeAction = ImeAction.Search),
        keyboardActions = KeyboardActions(onSearch = {
            if (liveWindowFocused && input.hasFocus(widget) && input.retire()) {
                focusManager.clearFocus(); keyboard?.hide()
            }
        }),
        singleLine = true, enabled = enabled,
    )
}

@Composable
private fun CacheMissRow(
    row: SearchResultRow.CacheMiss,
    retryEnabled: Boolean,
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
        retryEnabled = row.retryable && retryEnabled,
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
internal fun SearchCopy(message: String, density: FerrexStageDensityFamily, error: Boolean = false, maxLines: Int = 3) {
    TheaterPlateText(
        text = message,
        role = TheaterPlateTypographyRole.StatusCopy,
        modifier = Modifier
            .fillMaxWidth()
            .semantics { contentDescription = message },
        densityRole = density.toSearchTypographyDensity(),
        color = if (error) MaterialTheme.colorScheme.error else MaterialTheme.colorScheme.onSurfaceVariant,
        maxLines = maxLines,
    )
}

internal fun FerrexStageDensityFamily.toSearchTypographyDensity(): TheaterPlateDensityRole = when (this) {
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
