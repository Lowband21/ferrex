package com.ferrex.android.ui.search

import androidx.compose.foundation.layout.*
import androidx.compose.foundation.clickable
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.LazyListScope
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.lazy.itemsIndexed
import androidx.compose.foundation.selection.selectableGroup
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.*
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.foundation.relocation.BringIntoViewRequester
import androidx.compose.foundation.relocation.bringIntoViewRequester
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.focus.onFocusChanged
import androidx.compose.ui.platform.LocalFocusManager
import androidx.compose.ui.platform.LocalConfiguration
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.platform.LocalSoftwareKeyboardController
import androidx.compose.ui.platform.LocalWindowInfo
import androidx.compose.ui.layout.onSizeChanged
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.semantics.Role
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
    showDiscovery: Boolean = true,
    compactEditing: Boolean = false,
    compactRefinement: Boolean = false,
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
    val considered = state.mode == PhoneSearchMode.Discovery && state.review?.consideredOpen == true
    val queryEnabled = !considered && state.phase != PhoneSearchPhase.Unavailable && state.review?.pending != true &&
        state.review?.busy != true && !presentation.proposalSave.busy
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
    var scanDetailsOpen by rememberSaveable(state.identityKey, state.generation,
        state.review?.visitId, state.review?.record?.current?.requestId) { mutableStateOf(false) }
    if (considered) {
        PhoneDiscoveryConsideredPanel(rendered, modifier, density)
        return
    }
    androidx.activity.compose.BackHandler(enabled = state.mode == PhoneSearchMode.Discovery &&
        state.review?.let { !it.pending && (it.record?.draft != null || it.record?.saveTitle != null) } == true &&
        !presentation.proposalSave.busy) {
        if (state.review?.record?.draft != null) presentation.actions.onCancelRefinement() else presentation.actions.onCancelSave()
    }
    ModernBrowseTypography {
        MaterialTheme(colorScheme = MaterialTheme.colorScheme.copy(secondary = MaterialTheme.colorScheme.primary)) {
            LazyColumn(
                state = presentation.listState,
                modifier = modifier.fillMaxSize().testTag(FerrexQaTags.Phone.SearchPanel)
                    .onSizeChanged { queryViewport = it },
                contentPadding = PaddingValues(horizontal = 16.dp,
                    vertical = if (compactEditing || compactRefinement) 0.dp else PhoneSearchListVerticalPadding),
                verticalArrangement = Arrangement.spacedBy(density.tokens().surfaceGap),
            ) {
                leadingContent()
                item(key = "search:query", contentType = "query") {
                    Column(
                        Modifier.fillMaxWidth().testTag(FerrexQaTags.Phone.SearchHeader),
                        verticalArrangement = Arrangement.spacedBy(density.tokens().surfaceGap),
                    ) {
                        SearchQueryField(queryInput, queryEnabled, actions.onQueryChange, compactEditing, queryViewport)
                    }
                }
                item(key = "search:tabs", contentType = "tabs") {
                    ModernBrowseTypography {
                        Row(Modifier.fillMaxWidth().selectableGroup().testTag("phone-search-result-tabs")) {
                            PhoneSearchResultTab.entries.forEach { tab ->
                                PhoneViewSwitch(tab.label, state.resultTab == tab) {
                                    if (state.resultTab != tab) actions.onResultTab(tab)
                                }
                            }
                        }
                    }
                }
                item(key = "search:actions", contentType = "actions") {
                    FlowRow(horizontalArrangement = Arrangement.spacedBy(FerrexDesignTokens.Space.Sm),
                        verticalArrangement = Arrangement.spacedBy(FerrexDesignTokens.Space.Xs)) {
                        if (showDiscovery) FerrexActionButton(
                            label = when {
                                state.canCancelDiscovery -> "Cancel Discover"
                                state.canRerunDiscovery -> "Run Discover again"
                                else -> "Discover"
                            },
                            role = FerrexActionRole.Secondary,
                            onClick = when {
                                state.canCancelDiscovery -> actions.onCancelDiscovery
                                state.canRerunDiscovery -> actions.onRerunDiscovery
                                else -> actions.onDiscover
                            },
                            enabled = (state.canCancelDiscovery || state.canRerunDiscovery || state.canDiscover) && !presentation.proposalSave.busy,
                            testTag = FerrexQaTags.Phone.searchAction("discover"),
                            contentDescription = "Explicit Discover action; watch history is off",
                        )
                        if (state.query.isNotEmpty()) FerrexActionButton(
                            label = "Clear", role = FerrexActionRole.Secondary,
                            onClick = actions.onClear,
                            enabled = state.review?.pending != true && state.review?.busy != true && !presentation.proposalSave.busy,
                            testTag = FerrexQaTags.Phone.searchAction("clear"),
                        )
                    }
                }
                if (state.mode == PhoneSearchMode.Discovery || state.review?.record != null || state.review?.message != null) item(key = "search:discovery-review", contentType = "review") {
                    PhoneDiscoveryReview(rendered, queryViewport, compactRefinement)
                }
                if (state.mode == PhoneSearchMode.Discovery && state.review?.record?.saveTitle != null) {
                    discoverySaveMembers(rendered)
                } else {
                item(key = "search:status", contentType = "status") {
                    when (state.phase) {
                        PhoneSearchPhase.Idle -> SearchCopy("Enter at least two characters to search the current server.", density)
                        PhoneSearchPhase.KeepTyping -> SearchCopy("Keep typing to start search.", density)
                        PhoneSearchPhase.Unavailable -> SearchCopy("Search is unavailable until the protected connection is ready.", density, error = true)
                        PhoneSearchPhase.LoadingFirst -> if (state.mode == PhoneSearchMode.Search) SearchLoading(state.query, density)
                        PhoneSearchPhase.Ready -> when (val outcome = state.outcome) {
                            is MediaSearchOutcome.NoResults -> SearchStatusCard("No results", "No available media matched “${outcome.query}”. Try a title, episode number, or person name.", density)
                            is MediaSearchOutcome.Failure -> SearchStatusCard(
                                title = when (outcome.kind) {
                                    SearchFailureKind.NetworkOffline -> "Search is offline"
                                    SearchFailureKind.Http -> "Search HTTP error"
                                    SearchFailureKind.Server -> "Server search error"
                                    SearchFailureKind.InvalidResponse -> "Search response changed"
                                }, body = outcome.message, density = density, tone = FerrexStatusTone.Error)
                            is MediaSearchOutcome.Results -> if (state.rows.isEmpty()) SearchCopy(
                                "No ${state.resultTab.label.lowercase()} in these results.", density)
                            else -> Unit
                        }
                    }
                }
                val outcome = state.outcome as? MediaSearchOutcome.Results
                outcome?.discoveryCoverage?.let { suppliedCoverage ->
                    item(key = "search:notice:coverage", contentType = "notice") {
                        val coverage = state.review?.record?.current?.record?.proposal?.coverage
                        Column {
                            val partial = coverage?.complete == false || outcome.discoveryNotices.any { it.startsWith("Partial coverage:") }
                            val summary = coverage?.let {
                                listOfNotNull(if (partial) "Partial coverage" else null, "${it.candidateWorks} considered").joinToString(" · ")
                            } ?: suppliedCoverage
                            TheaterPlateText(summary, TheaterPlateTypographyRole.RailSubtitle,
                                densityRole = density.toSearchTypographyDensity())
                            TextButton({ scanDetailsOpen = true }, modifier = Modifier.testTag("phone-discovery-scan-sources")
                                .semantics { contentDescription = "Show full scan counts, coverage limits and model sources" }) {
                                Text("Scan and sources")
                            }
                        }
                    }
                }
                outcome?.discoveryRequirements?.let { item(key = "search:notice:requirements", contentType = "notice") { SearchCopy(it, density, maxLines = Int.MAX_VALUE) } }
                outcome?.discoveryNotices?.forEachIndexed { index, notice ->
                    // Keep every existing semantic anchor, including folded diagnostic items.
                    item(key = "search:notice:discovery:$index:$notice", contentType = "notice") {
                        if (outcome.discoveryCoverage == null || !notice.isFoldableDiscoveryDiagnostic()) {
                            SearchCopy(notice, density, maxLines = Int.MAX_VALUE)
                        }
                    }
                }
                outcome?.discoveryExplanationNotice?.let { item(key = "search:notice:explanation", contentType = "notice") { SearchCopy(it, density) } }
                if (outcome?.staleCache == true) item(key = "search:notice:stale", contentType = "notice") {
                    SearchStatusCard("Cache needs retry", "Cache misses stay visible and can be repaired with Retry sync.", density, FerrexStatusTone.StaleOffline)
                }
                itemsIndexed(state.rows, key = { _, entry -> entry.key }, contentType = { _, entry -> if (entry.row is SearchResultRow.Resolved) "result" else "cache-miss" }) { index, entry ->
                    Column(verticalArrangement = Arrangement.spacedBy(density.tokens().surfaceGap)) {
                    val section = (entry.row as? SearchResultRow.Resolved)?.searchSection
                    val previous = (state.rows.getOrNull(index - 1)?.row as? SearchResultRow.Resolved)?.searchSection
                    if (state.mode == PhoneSearchMode.Search && section != null && section != previous) {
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
                if (state.mode == PhoneSearchMode.Discovery && state.review != null) item(key = "search:discovery-excluded", contentType = "review") {
                    PhoneDiscoveryExclusions(rendered)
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
                }
                trailingContent()
            }
            if (scanDetailsOpen) (state.outcome as? MediaSearchOutcome.Results)?.let { outcome ->
                DiscoveryDisclosure("Scan and sources", { scanDetailsOpen = false }) {
                    outcome.discoveryCoverage?.let { DiscoveryDetailText("Scan coverage", it, density) }
                    outcome.discoveryRequirements?.let { DiscoveryDetailText("Hard requirements", it, density) }
                    outcome.discoveryNotices.forEach { DiscoveryDetailCopy(it, density) }
                    outcome.discoveryExplanationNotice?.let { DiscoveryDetailCopy(it, density) }
                }
            }
        }
    }
}

@OptIn(ExperimentalLayoutApi::class, androidx.compose.foundation.ExperimentalFoundationApi::class)
@Composable
private fun SearchQueryField(input: PhoneSearchQueryInput, enabled: Boolean, onQuery: (String) -> Unit,
    compactEditing: Boolean, viewport: IntSize) {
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
        label = if (compactEditing) null else ({ Text("Search") }),
        leadingIcon = if (compactEditing) ({ BrowseIcon("search") }) else null,
        placeholder = { Text("Titles, episodes, people…") },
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
internal fun ResolvedSearchRow(entry: PhoneSearchRow, presentation: PhoneSearchPresentation, density: FerrexStageDensityFamily, actionLabel: String) {
    val row = entry.row as SearchResultRow.Resolved
    val artwork = rememberPhoneSearchRowArtwork(presentation.artwork, entry)
    val typographyDensity = density.toSearchTypographyDensity()
    val reviewed = presentation.state.mode == PhoneSearchMode.Discovery && presentation.state.review?.record?.current != null
    val discovery = presentation.state.mode == PhoneSearchMode.Discovery
    val candidateStatus = presentation.state.review?.consideredOpen == true
    val rationale = admittedRationale(entry, presentation)
    var detailsOpen by rememberSaveable(presentation.state.identityKey, presentation.state.generation,
        presentation.state.review?.visitId, presentation.state.review?.record?.current?.requestId, entry.key) { mutableStateOf(false) }
    val open = Modifier
        .clickable(role = Role.Button, onClickLabel = "$actionLabel ${row.title}") {
            presentation.actions.onOpenRow(entry.key)
        }.testTag(FerrexQaTags.Phone.searchResult(entry.key))
    PhoneSearchResultMaterial(artwork, Modifier.fillMaxWidth().then(if (reviewed) Modifier else open)) {
        Column {
        if (discovery) BoxWithConstraints(Modifier.fillMaxWidth()) {
            val fullWidthExplanation = maxWidth < 360.dp || LocalDensity.current.fontScale >= 1.3f
            val posterWidth = when {
                maxWidth < 320.dp -> 88.dp
                maxWidth >= 600.dp -> 112.dp
                else -> 96.dp
            }
            Column(Modifier.padding(FerrexDesignTokens.Space.Sm)) {
                Row(Modifier.fillMaxWidth().then(if (reviewed) open else Modifier),
                    horizontalArrangement = Arrangement.spacedBy(density.tokens().surfaceGap),
                    verticalAlignment = Alignment.Top,
                ) {
                    PhoneSearchResultArtwork(artwork, row.title, Modifier.width(posterWidth))
                    Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(FerrexDesignTokens.Space.Xs)) {
                        TheaterPlateText(row.title, TheaterPlateTypographyRole.RailTitle,
                            densityRole = typographyDensity, maxLines = 2, overflow = TextOverflow.Ellipsis)
                        TheaterPlateText(row.subtitle, TheaterPlateTypographyRole.RailSubtitle,
                            densityRole = typographyDensity, maxLines = 2, overflow = TextOverflow.Ellipsis)
                        if (!fullWidthExplanation) DiscoveryInterpretation(entry.interpretation, rationale, density, candidateStatus)
                    }
                    Text(if (actionLabel == "Add") "+" else "›", color = MaterialTheme.colorScheme.onSurfaceVariant,
                        style = MaterialTheme.typography.headlineSmall, modifier = Modifier.padding(horizontal = 4.dp))
                }
                if (fullWidthExplanation) DiscoveryInterpretation(entry.interpretation, rationale, density, candidateStatus)
            }
        } else {
        Row(Modifier.fillMaxWidth().then(if (reviewed) open else Modifier).padding(FerrexDesignTokens.Space.Sm),
            horizontalArrangement = Arrangement.spacedBy(density.tokens().surfaceGap),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            PhoneSearchResultArtwork(artwork, row.title, Modifier.width(76.dp))
            Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(FerrexDesignTokens.Space.Xs)) {
                TheaterPlateText(searchTitleHighlight(row, presentation.state.query, MaterialTheme.colorScheme.primary), TheaterPlateTypographyRole.RailTitle,
                    densityRole = typographyDensity, maxLines = 2, overflow = TextOverflow.Ellipsis)
                TheaterPlateText(row.subtitle, TheaterPlateTypographyRole.RailSubtitle,
                    densityRole = typographyDensity, maxLines = 2, overflow = TextOverflow.Ellipsis)
                if (row.discoveryFacts.isNotEmpty()) TheaterPlateText("Catalog facts: ${row.discoveryFacts.joinToString(" • ")}",
                    TheaterPlateTypographyRole.RailSubtitle, densityRole = typographyDensity, maxLines = 8)
                entry.interpretation?.let { TheaterPlateText(it, TheaterPlateTypographyRole.RailSubtitle, densityRole = typographyDensity, maxLines = Int.MAX_VALUE) }
            }
            Text(if (actionLabel == "Add") "+" else "›", color = MaterialTheme.colorScheme.onSurfaceVariant,
                style = MaterialTheme.typography.headlineSmall, modifier = Modifier.padding(horizontal = 8.dp))
        }
        }
        rationale?.caveat?.takeIf { it.isNotBlank() }?.let {
            TheaterPlateText("Model caveat: $it", TheaterPlateTypographyRole.RailSubtitle,
                modifier = Modifier.padding(horizontal = FerrexDesignTokens.Space.Sm),
                densityRole = typographyDensity, maxLines = Int.MAX_VALUE)
        }
        if (reviewed) PhoneDiscoveryRowActions(entry, presentation)
        if (discovery) TextButton({ detailsOpen = true }, modifier = Modifier.padding(horizontal = 4.dp)
            .testTag("phone-discovery-explanation:${entry.key}")
            .semantics { contentDescription = if (candidateStatus) "Facts and candidate status for ${row.title}" else "Facts and model explanation for ${row.title}" }) {
            Text("Facts and explanation")
        }
        }
    }
    if (detailsOpen) DiscoveryDisclosure(row.title, { detailsOpen = false }) {
        DiscoveryDetailText("Catalog facts", row.discoveryFacts.takeIf { it.isNotEmpty() }?.joinToString("\n")
            ?: "No catalog facts supplied.", density)
        DiscoveryDetailText(if (candidateStatus) "Candidate status" else "Model interpretation", rationale?.text ?: entry.interpretation
            ?: "No supported model explanation is available for this title.", density)
        DiscoveryDetailText("Explanation basis", rationale?.basis?.takeIf { it.isNotEmpty() }?.joinToString("\n") {
            when (it) {
                "model_knowledge" -> "Model knowledge"
                "catalog_evidence" -> "Catalog evidence"
                else -> it
            }
        } ?: "Separate source details are unavailable for this explanation.", density)
        rationale?.caveat?.takeIf { it.isNotBlank() }?.let { DiscoveryDetailText("Model caveat", it, density) }
    }
}

/** Never split an unsupported, stale or unstructured interpretation into apparent catalog facts. */
private fun admittedRationale(entry: PhoneSearchRow, presentation: PhoneSearchPresentation): DiscoverySelectionRationale? {
    val interpretation = entry.interpretation?.takeIf { it.isNotBlank() } ?: return null
    val row = entry.row as? SearchResultRow.Resolved ?: return null
    val outcome = presentation.state.outcome as? MediaSearchOutcome.Results ?: return null
    if (!outcome.discoveryCurrentExplanationSupported || outcome.interpretationFor(row) != interpretation) return null
    val proposal = presentation.state.review?.record?.current?.record?.proposal?.takeIf { it.supportsCurrentExplanation } ?: return null
    return proposal.choices.firstOrNull { it.mediaId == row.sourceId }?.selectionRationale
        ?.takeIf { it.displayText() == interpretation }
}

@Composable
private fun DiscoveryInterpretation(interpretation: String?, rationale: DiscoverySelectionRationale?, density: FerrexStageDensityFamily, candidateStatus: Boolean) {
    if (rationale != null) {
        TheaterPlateText("Model: ${rationale.text}", TheaterPlateTypographyRole.RailSubtitle,
            densityRole = density.toSearchTypographyDensity(), maxLines = 3, overflow = TextOverflow.Ellipsis)
        if ("model_knowledge" in rationale.basis) TheaterPlateText("Includes model knowledge", TheaterPlateTypographyRole.RailSubtitle,
            densityRole = density.toSearchTypographyDensity())
    } else interpretation?.let {
        // Legacy copy has no separately admitted caveat. Keep all of it visible.
        TheaterPlateText(if (candidateStatus || it.startsWith("Model interpretation:")) it else "Model interpretation: $it",
            TheaterPlateTypographyRole.RailSubtitle, densityRole = density.toSearchTypographyDensity(), maxLines = Int.MAX_VALUE)
    }
}

// Notice transport has no severity field. Fold only these exact diagnostic formats;
// unknown copy and warnings stay visible, including final-model failure and pick shortfall.
private val discoveryScanDiagnostic = Regex("""\d+ works scanned; \d+ passed hard filters; \d+ persisted candidates, \d+ classified and \d+ inspected by the final model\. Unresolved candidates remain available under Also considered""")
private val discoveryBacklogDiagnostic = Regex("""Partial coverage: \d+ eligible candidates await evaluation; \d+ identities await catalog membership\. This operation admits at most \d+ new candidates within the explicit evaluation allowance""")
private const val discoveryModelDiagnostic = "Recommendations and caveats are model-authored. Jev estimates are uncalibrated advice; stored alternatives remain available under Also considered"

private fun String.isFoldableDiscoveryDiagnostic(): Boolean = discoveryScanDiagnostic.matches(this) ||
    discoveryBacklogDiagnostic.matches(this) || this == discoveryModelDiagnostic

@Composable
private fun DiscoveryDisclosure(title: String, onDismiss: () -> Unit,
    content: @Composable ColumnScope.() -> Unit) {
    AlertDialog(
        onDismissRequest = onDismiss,
        title = { Text(title) },
        text = {
            Column(Modifier.heightIn(max = (LocalConfiguration.current.screenHeightDp * .55f).dp)
                .verticalScroll(rememberScrollState()), verticalArrangement = Arrangement.spacedBy(12.dp), content = content)
        },
        confirmButton = { TextButton(onDismiss) { Text("Close") } },
    )
}

@Composable
private fun DiscoveryDetailText(label: String, copy: String, density: FerrexStageDensityFamily) {
    Column(verticalArrangement = Arrangement.spacedBy(4.dp)) {
        TheaterPlateText(label, TheaterPlateTypographyRole.RailTitle, densityRole = density.toSearchTypographyDensity())
        DiscoveryDetailCopy(copy, density)
    }
}

@Composable
private fun DiscoveryDetailCopy(copy: String, density: FerrexStageDensityFamily) {
    TheaterPlateText(copy, TheaterPlateTypographyRole.RailSubtitle, densityRole = density.toSearchTypographyDensity(), maxLines = Int.MAX_VALUE)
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
private fun SearchCopy(message: String, density: FerrexStageDensityFamily, error: Boolean = false, maxLines: Int = 3) {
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
