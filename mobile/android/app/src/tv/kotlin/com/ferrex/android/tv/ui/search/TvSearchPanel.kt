package com.ferrex.android.tv.ui.search

import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.itemsIndexed
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Text
import androidx.compose.runtime.*
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.focus.onFocusChanged
import androidx.compose.ui.input.key.*
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.platform.LocalFocusManager
import androidx.compose.ui.platform.LocalSoftwareKeyboardController
import androidx.compose.ui.focus.FocusDirection
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.TextRange
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.input.TextFieldValue
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import com.ferrex.android.core.search.*
import com.ferrex.android.core.tvfocus.TvSearchFocusPolicy
import com.ferrex.android.tv.ui.*
import com.ferrex.android.tv.ui.foundation.*
import com.ferrex.android.ui.components.*
import com.ferrex.android.ui.search.searchTitleHighlight
import com.ferrex.android.ui.theme.ModernBrowseTypography
import com.ferrex.android.ui.theme.ModernBrowseTheme
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedTextFieldDefaults
import kotlinx.coroutines.flow.distinctUntilChanged
import kotlinx.coroutines.flow.first

/** Retain the caret and D-pad return target separately from builder editing. */
@Composable
internal fun TvSearchPanel(
    presentation: TvSearchPresentation,
    focus: TvFocusRestorer,
    onDiagnostics: () -> Unit,
    contentPadding: PaddingValues = TvCompactGeometry.contentPadding,
    showHeader: Boolean = true,
    suggestions: com.ferrex.android.ui.home.CatalogSuggestions? = null,
) {
    val p = presentation
    RereadAfterOutage { if (p.canSubmit) p.actions.submit() }
    val input = remember { FocusRequester() }
    var queryFocused by remember(p.scope.directoryName) { mutableStateOf(false) }
    // Preserve the IME's text, selection and composition before asynchronous
    // search state can publish an older value between consecutive key events.
    var queryInput by rememberSaveable(p.scope.directoryName, stateSaver = TextFieldValue.Saver) {
        mutableStateOf(TextFieldValue(p.query, TextRange(p.query.length)))
    }
    LaunchedEffect(p.query, queryFocused) {
        if (!queryFocused && queryInput.text != p.query) {
            queryInput = TextFieldValue(p.query, TextRange(p.query.length))
        }
    }
    val focusManager = LocalFocusManager.current
    val keyboard = LocalSoftwareKeyboardController.current
    val density = LocalDensity.current
    val ime = WindowInsets.ime
    val allowed = LocalTvFocusAllowed.current
    val liveAllowed by rememberUpdatedState(allowed)
    val preferred = focus.state.lastTarget(focus.screen)?.surface ?: TvSearchFocusPolicy.SURFACE_FIELD
    val liveVisible by rememberUpdatedState(p.actions.visibleRows)
    LaunchedEffect(p.list, p.identity, p.generation) {
        snapshotFlow { p.list.layoutInfo.visibleItemsInfo.map { it.key.toString() } }
            .distinctUntilChanged().collect { liveVisible(it) }
    }
    val emptyResults = p.uiState is TvSearchUiState.Loaded && p.uiState.outcome is MediaSearchOutcome.Results &&
        p.rows.isEmpty() && !p.appending
    LaunchedEffect(preferred, allowed, emptyResults) {
        if (allowed && p.enabled && (preferred == TvSearchFocusPolicy.SURFACE_FIELD ||
                (emptyResults && TvSearchFocusPolicy.shouldAutoFocusRecovery(preferred)))) {
            runCatching { input.requestFocus() }
        }
    }
    ModernBrowseTypography {
    MaterialTheme(colorScheme = MaterialTheme.colorScheme.copy(background = ModernBrowseTheme.Canvas)) {
    TvFullScreenSurface(contentPadding = contentPadding) {
        Column(
            Modifier.fillMaxSize().padding(horizontal = TvCompactGeometry.pageSideInset, vertical = TvCompactGeometry.pageVerticalInset),
            verticalArrangement = Arrangement.spacedBy(12.dp),
        ) {
            if (showHeader) TvCompactText("Search", TvCompactTextRole.Heading)
            OutlinedTextField(queryInput, { value ->
                queryInput = value
                p.actions.queryChanged(value.text)
            },
                Modifier.fillMaxWidth().heightIn(min = 36.dp).focusRequester(input)
                    .onPreviewKeyEvent { event ->
                        val direction = when (event.key) { Key.DirectionDown -> FocusDirection.Next; Key.DirectionUp -> FocusDirection.Previous; else -> null }
                        if (direction == null || ime.getBottom(density) > 0) false
                        else when (event.type) { KeyEventType.KeyDown -> focusManager.moveFocus(direction); KeyEventType.KeyUp -> true; else -> false }
                    }
                    .onFocusChanged {
                        queryFocused = it.isFocused
                        if (it.isFocused) focus.record(TvSearchFocusPolicy.SURFACE_FIELD, TvSearchFocusPolicy.ITEM_QUERY)
                    },
                enabled = p.enabled, singleLine = true, label = { Text(p.typedTab?.hint ?: "Title or person") },
                colors = OutlinedTextFieldDefaults.colors(focusedBorderColor = ModernBrowseTheme.Teal,
                    unfocusedBorderColor = ModernBrowseTheme.Muted.copy(alpha = .4f), cursorColor = ModernBrowseTheme.Teal),
                textStyle = TextStyle(fontSize = 14.sp), keyboardOptions = KeyboardOptions(imeAction = ImeAction.Search),
                keyboardActions = KeyboardActions(onSearch = {
                    keyboard?.hide()
                    if (p.canSubmit) p.actions.submit()
                }))
            Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically) {
                p.typedTab?.let { tab ->
                    TvButtonRow(actions = PhoneSearchResultTab.entries.map { value ->
                        val matches = (p.uiState as? TvSearchUiState.Loaded)?.outcome as? MediaSearchOutcome.Results
                        val count = matches?.totalGroups?.takeIf { value == tab && it > 0 }
                        val label = if (count == null) value.label else "${value.label} · $count"
                        TvButtonAction("tab:${value.name}", label, TvActionRole.Cache, selected = value == tab,
                            enabled = p.enabled) { p.actions.selectTab(value) }
                    }, modifier = Modifier.weight(1f), focusRestorer = focus, surfaceKey = "search-tabs",
                        autoFocus = preferred == "search-tabs", compact = true)
                } ?: Spacer(Modifier.weight(1f))
                TvButtonRow(actions = listOf(
                    TvButtonAction("clear", "Clear", TvActionRole.Cache, enabled = p.enabled && p.query.isNotEmpty()) {
                        queryInput = TextFieldValue("")
                        p.actions.clear()
                        if (liveAllowed) {
                            focus.record(TvSearchFocusPolicy.SURFACE_FIELD, TvSearchFocusPolicy.ITEM_QUERY)
                            runCatching { input.requestFocus() }
                        }
                    },
                ), modifier = Modifier.width(104.dp),
                    focusRestorer = focus, surfaceKey = TvSearchFocusPolicy.SURFACE_ACTIONS,
                    autoFocus = preferred == TvSearchFocusPolicy.SURFACE_ACTIONS, compact = true)
            }
            if (suggestions != null) com.ferrex.android.ui.home.SuggestedMedia(suggestions) { item ->
                focus.record("catalog-suggestions", item)
            }
            when (val state = p.uiState) {
                TvSearchUiState.Idle -> TvCompactText(when (p.typedTab) {
                    PhoneSearchResultTab.Movies -> "Enter a movie title or a name. Choose Series to find episodes."
                    PhoneSearchResultTab.Series -> "Enter a show, an episode title or a name. Matching episodes appear under each series."
                    null -> "Enter a title or a cast or crew member’s name."
                })
                TvSearchUiState.KeepTyping -> TvCompactText("Enter at least two characters")
                TvSearchUiState.Unavailable -> TvCompactText("Connect to your server to search the library.")
                is TvSearchUiState.Loading -> TvCompactText("Searching…")
                is TvSearchUiState.Loaded -> if (state.outcome is MediaSearchOutcome.Results) {
                    p.appendError?.let {
                        FerrexFeedback("More results unavailable", it, FeedbackKind.WarningToast,
                            subject = p.query, action = FerrexStatusAction("Retry page", enabled = p.canSubmit, onClick = p.actions.submit))
                    }
                    if (p.appending) FerrexFeedback("Loading more…", kind = FeedbackKind.Progress)
                    ResultRows(p, focus, preferred, onDiagnostics, Modifier.weight(1f))
                } else {
                    val failure = state.outcome as? MediaSearchOutcome.Failure
                    TvCompactText(if (failure != null) "Search unavailable" else "No results for “${p.query.trim()}”", TvCompactTextRole.Section)
                    val other = if (p.typedTab == PhoneSearchResultTab.Movies) PhoneSearchResultTab.Series else PhoneSearchResultTab.Movies
                    TvCompactText(failure?.message ?: "Try another spelling or switch to ${other.label}.", maxLines = 3)
                    TvButtonRow(listOf(
                        if (failure != null) TvButtonAction("retry", "Retry", TvActionRole.Retry, enabled = p.canSubmit, onSelect = p.actions.submit)
                        else TvButtonAction("other", "Search ${other.label}", TvActionRole.Cache) { p.actions.selectTab(other) },
                        TvButtonAction("edit", "Edit search", TvActionRole.Cache) { runCatching { input.requestFocus() } },
                    ), focusRestorer = focus, surfaceKey = TvSearchFocusPolicy.SURFACE_RESULTS_RECOVERY,
                        autoFocus = TvSearchFocusPolicy.shouldAutoFocusRecovery(preferred), compact = true)
                }
            }
        }
    }
    }
    }
}

@Composable
private fun ResultRows(p: TvSearchPresentation, focus: TvFocusRestorer, preferred: String,
    onDiagnostics: () -> Unit, modifier: Modifier) {
    val keys = p.rows.map(p.rowKey)
    val allowed = LocalTvFocusAllowed.current
    val recoveryTarget = p.rows.firstOrNull { row ->
        val missKey = when (row) {
            is SearchResultRow.CacheMiss -> row.searchStableKey()
            is SearchResultRow.Resolved -> TvSearchFocusPolicy.cacheMissRowKey(row.sourceId.type.routeSegment, row.sourceId.id)
        }
        preferred == TvSearchFocusPolicy.cacheMissSurface(missKey)
    }?.let(p.rowKey)
    val target = recoveryTarget ?: keys.firstOrNull()?.let { focus.restoreItem(TvSearchFocusPolicy.SURFACE_RESULTS, keys, it) }
    val returningToRows = TvSearchFocusPolicy.shouldAutoFocusRecovery(preferred)
    LaunchedEffect(p.list, p.identity, p.generation, keys, target, preferred, allowed) {
        if (allowed && returningToRows && target != null) {
            // Wait for this admitted row set's layout, not a stale retained layout from another tab.
            val visible = snapshotFlow { p.list.layoutInfo.visibleItemsInfo.map { it.key.toString() } }
                .first { current -> current.any { it in keys } }
            // Preserve the exact retained offset when the caller row remains visible.
            if (target !in visible) keys.indexOf(target).takeIf { it >= 0 }?.let { p.list.scrollToItem(it) }
        }
    }
    // Lazy composition owns requesters only for currently composed rows.
    LazyColumn(modifier.tvPageTop(p.list).tvCompactFocusViewport(), state = p.list,
        contentPadding = PaddingValues(TvCompactGeometry.focusViewportInset),
        verticalArrangement = Arrangement.spacedBy(12.dp)) {
        if (p.rows.isEmpty() && !p.appending) item(key = "search:no-typed-results") {
            TvCompactText(when (p.typedTab) {
                PhoneSearchResultTab.Movies -> "No movies found. Try Series or a shorter title."
                PhoneSearchResultTab.Series -> "No series or episodes found. Try Movies or a shorter title."
                null -> "No matches in these results"
            })
        }
        itemsIndexed(p.rows, key = { _, row -> p.rowKey(row) }) { index, row ->
            Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
            val section = (row as? SearchResultRow.Resolved)?.searchSection
            val previous = (p.rows.getOrNull(index - 1) as? SearchResultRow.Resolved)?.searchSection
            if (section != null && section != previous) TvCompactText(section.label, TvCompactTextRole.Section,
                modifier = Modifier.semantics { heading() })
            val key = p.rowKey(row)
            when (row) {
                is SearchResultRow.CacheMiss -> TvSearchCacheMissRow(row, focus,
                    preferred == TvSearchFocusPolicy.cacheMissSurface(row.searchStableKey()) ||
                        (returningToRows && target == key), p.actions.submit, onDiagnostics)
                is SearchResultRow.Resolved -> {
                    val requester = remember(key) { FocusRequester() }
                    LaunchedEffect(target, preferred, allowed) {
                        if (allowed && returningToRows && target == key) runCatching { requester.requestFocus() }
                    }
                    TvFocusableSurface({ p.actions.openRow?.invoke(row) ?: p.actions.open(row.target) }, "Details for ${row.title}",
                        Modifier.fillMaxWidth().testTag("tv-controlled-search:$key"), focusRequester = requester,
                        onFocused = { focus.record(TvSearchFocusPolicy.SURFACE_RESULTS, key) }, compact = true,
                        contentPadding = PaddingValues(0.dp)) {
                        val art = p.artwork
                        val source = p.materialRow(row)
                        val prepared = if (art != null && source != null) rememberPhoneSearchRowArtwork(art, source) else null
                        val content: @Composable BoxScope.() -> Unit = {
                            Row(Modifier.fillMaxWidth().padding(10.dp), horizontalArrangement = Arrangement.spacedBy(12.dp), verticalAlignment = Alignment.CenterVertically) {
                                val episode = row.target.mediaType == SearchMediaType.Episode
                                Box(Modifier.width(if (episode) 88.dp else 44.dp).height(66.dp), contentAlignment = Alignment.Center) {
                                    if (episode && row.imageKey == null) TvCompactText("No still", TvCompactTextRole.Metadata)
                                    else if (prepared != null) PhoneSearchResultArtwork(prepared, row.title,
                                        Modifier.fillMaxWidth().aspectRatio(if (episode) 16f / 9f else 2f / 3f))
                                    else SearchResultImage(row, row.imageKey?.let(p.resolutionFor), p.imageLoader, p.scope)
                                }
                                Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(4.dp)) {
                                    TvCompactText(searchTitleHighlight(row, p.query, ModernBrowseTheme.Teal), TvCompactTextRole.Section, maxLines = 2)
                                    TvCompactText(row.subtitle.substringBefore(" • Library ").substringBefore(" • Opens series detail"), TvCompactTextRole.Metadata, maxLines = 2)
                                    if (source?.interpretation != null) TvCompactText(source.interpretation, maxLines = 2)
                                }
                                TvCompactText("Details", TvCompactTextRole.Control)
                            }
                        }
                        if (prepared != null) PhoneSearchResultMaterial(prepared, Modifier.fillMaxWidth(), content)
                        else Box(Modifier.fillMaxWidth(), content = content)
                    }
                }
            }
            }
        }
        if (p.canLoadMore && (p.uiState as? TvSearchUiState.Loaded)?.outcome is MediaSearchOutcome.Results) {
            val cursor = ((p.uiState as TvSearchUiState.Loaded).outcome as MediaSearchOutcome.Results).nextCursor
            cursor?.let { item(key = "search:load-more") {
                TvButtonRow(listOf(TvButtonAction("load-more", "Load more", TvActionRole.Retry, onSelect = { p.actions.loadMore(it) })),
                    focusRestorer = focus, surfaceKey = "search-load-more", autoFocus = false, compact = true)
            } }
        }
    }
}
