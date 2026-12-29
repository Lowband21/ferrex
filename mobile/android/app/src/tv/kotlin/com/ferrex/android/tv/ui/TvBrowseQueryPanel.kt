package com.ferrex.android.tv.ui

import com.ferrex.android.ui.components.FerrexFeedback
import com.ferrex.android.ui.components.FeedbackKind
import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.gestures.scrollBy
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.LazyListState
import androidx.compose.foundation.lazy.itemsIndexed
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.SideEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.runtime.withFrameNanos
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.drawWithContent
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.input.key.Key
import androidx.compose.ui.input.key.KeyEventType
import androidx.compose.ui.input.key.key
import androidx.compose.ui.input.key.onPreviewKeyEvent
import androidx.compose.ui.input.key.type
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.platform.LocalSoftwareKeyboardController
import androidx.compose.ui.platform.LocalView
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.selected
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.compose.ui.window.DialogProperties
import androidx.compose.ui.window.DialogWindowProvider
import com.ferrex.android.core.browse.BrowseDraftInputIntent
import com.ferrex.android.core.browse.BrowseInputField
import com.ferrex.android.core.browse.BrowseSortDirection
import com.ferrex.android.core.browse.BrowseWatchChoice
import com.ferrex.android.core.browse.LibraryBrowseControlsCallbacks
import com.ferrex.android.core.browse.LibraryBrowseControlsState
import com.ferrex.android.core.library.LibraryKind
import com.ferrex.android.core.tvfocus.TvGridFocusPolicy
import com.ferrex.android.tv.ui.foundation.LocalTvFocusAllowed
import com.ferrex.android.tv.ui.foundation.TvFocusRestorer
import com.ferrex.android.ui.qa.FerrexQaTags
import com.ferrex.android.ui.theme.ModernBrowseTheme
import com.ferrex.android.ui.theme.ModernBrowseTypography

/** Root owns modal lifetime, request admission and exact toolbar-opener restoration. */
@Composable
internal fun TvBrowseQueryDialog(
    state: LibraryBrowseControlsState,
    callbacks: LibraryBrowseControlsCallbacks,
    focusRestorer: TvFocusRestorer,
    sessionKey: String,
    autoFocus: Boolean = true,
    surfaceKey: String = TvGridFocusPolicy.SURFACE_MOVIE_CONTROLS_PANEL,
) {
    com.ferrex.android.ui.home.BrowseQueryModalVisit(sessionKey, focusRestorer) { capturedFocus ->
        TvBrowseQueryDialogContent(state, callbacks, capturedFocus, autoFocus, surfaceKey)
    }
}

private data class QueryAction(
    val key: String,
    val label: String,
    val value: String? = null,
    val selected: Boolean? = null,
    val checkbox: Boolean = false,
    val enabled: Boolean = true,
    val reason: String? = null,
    val onSelect: () -> Unit,
)

private data class QueryRow(val key: String, val action: QueryAction? = null, val input: BrowseInputField? = null, val copy: String? = null)

/** Native focus can differ from the protected restoration target while controls rebind. */
internal class TvBrowseQueryFocus(lastFocused: String? = null, pendingFocus: String? = null) {
    var actual by mutableStateOf<String?>(null)
        private set
    var lastFocused by mutableStateOf(lastFocused)
        private set
    var pendingFocus by mutableStateOf(pendingFocus)

    fun observed(target: String): Boolean {
        actual = target
        if (pendingFocus != null && pendingFocus != target) return false
        lastFocused = target
        return true
    }

    fun page(target: String) { actual = null; pendingFocus = target }

    fun move(keys: List<String>, delta: Int): String? {
        if (keys.isEmpty()) return null
        val target = keys[(keys.indexOf(actual) + delta).coerceIn(0, keys.lastIndex)]
        pendingFocus = target
        // An explicit boundary press accepts current focus even without another focus event.
        if (actual == target) lastFocused = target
        return target
    }

    fun admittedTarget(keys: List<String>, waitingForCapabilities: Boolean): String? {
        val target = pendingFocus ?: return null
        if (target !in keys && waitingForCapabilities) return null
        return target.takeIf { it in keys } ?: keys.firstOrNull()
    }

    fun requestFinished(target: String) { if (pendingFocus == target) pendingFocus = null }

    companion object {
        val Saver = androidx.compose.runtime.saveable.Saver<TvBrowseQueryFocus, List<String?>>(
            // A delivered target becomes pending again for the recreated native view.
            save = { listOf(it.lastFocused, it.pendingFocus ?: it.lastFocused) },
            restore = { TvBrowseQueryFocus(it[0], it[1]) },
        )
    }
}

@Composable
private fun TvBrowseQueryDialogContent(
    state: LibraryBrowseControlsState,
    callbacks: LibraryBrowseControlsCallbacks,
    focusRestorer: TvFocusRestorer,
    autoFocus: Boolean,
    surfaceKey: String,
) {
    var page by rememberSaveable { mutableStateOf(TvBrowseQueryPage.Overview) }
    val focus = rememberSaveable(saver = TvBrowseQueryFocus.Saver) {
        TvBrowseQueryFocus(pendingFocus = if (autoFocus) "sort" else null)
    }
    val kind = state.library?.kind
    val sortFields = tvBrowseSortFields.filter { kind?.let(it::visibleFor) == true }
    fun show(next: TvBrowseQueryPage, target: String = when (next) {
        TvBrowseQueryPage.Sort -> "sort-${state.draft.sort.name}"
        TvBrowseQueryPage.Direction -> "direction-${state.draft.direction.name}"
        TvBrowseQueryPage.Watch -> "watch-${state.inputs.watch.name}"
        TvBrowseQueryPage.ContentRatings -> "parental-" + state.ratingChoices.first()
        TvBrowseQueryPage.Genres -> state.genreChoices.firstOrNull()?.let { "genre-${it.name}" } ?: "disclosure-back"
        else -> next.inputFields().firstOrNull()?.let { "input-${it.name}" } ?: "sort"
    }) { page = next; focus.page(target) }
    fun back() {
        if (page == TvBrowseQueryPage.Overview) callbacks.onCancel()
        else show(TvBrowseQueryPage.Overview, page.overviewKey)
    }
    val overviewPages = listOf(TvBrowseQueryPage.Sort, TvBrowseQueryPage.Direction, TvBrowseQueryPage.ContentRatings, TvBrowseQueryPage.Genres,
        TvBrowseQueryPage.Year, TvBrowseQueryPage.Rating, TvBrowseQueryPage.Resolution, TvBrowseQueryPage.Watch, TvBrowseQueryPage.Search)
    val pageEnabled = page.filter?.let { it in state.allowedFilterFields } ?: true
    val rows = buildList {
        fun action(action: QueryAction) { add(QueryRow(action.key, action = action)) }
        when (page) {
            TvBrowseQueryPage.Overview -> overviewPages.forEach { next ->
                val reason = next.filter?.let { state.unsupportedFilterReasons[it] }
                    ?: if (next.filter == null && state.allowedSortFields.isEmpty()) "No supported sort is available" else null
                action(QueryAction(next.overviewKey, next.title(kind), if (reason == null) next.summary(state) else "Unavailable",
                    enabled = reason == null, reason = reason, onSelect = { show(next) }))
            }
            TvBrowseQueryPage.Sort -> sortFields.forEach { field ->
                action(QueryAction("sort-${field.name}", field.tvLabel(kind), selected = state.draft.sort == field,
                    enabled = field in state.allowedSortFields, reason = state.unsupportedSortReasons[field], onSelect = {
                        callbacks.onDraftChange(state.draft.withSelectedSort(field)); show(TvBrowseQueryPage.Overview, "sort")
                    }))
            }
            TvBrowseQueryPage.Direction -> BrowseSortDirection.entries.sortedBy { it != state.draft.sort.defaultDirection }.forEach { direction ->
                action(QueryAction("direction-${direction.name}", state.draft.sort.directionSummary(direction), selected = state.draft.direction == direction,
                    enabled = state.allowedSortFields.isNotEmpty(), onSelect = {
                        callbacks.onDraftChange(state.draft.copy(direction = direction)); show(TvBrowseQueryPage.Overview, "direction")
                    }))
            }
            TvBrowseQueryPage.ContentRatings -> state.ratingChoices.forEach { label ->
                action(QueryAction("parental-" + label, label, selected = label in state.draft.contentRatings, checkbox = true,
                    enabled = pageEnabled, onSelect = { callbacks.onDraftChange(state.draft.toggleContentRating(label)) }))
            }
            TvBrowseQueryPage.Genres -> state.genreChoices.forEach { genre ->
                val selected = genre.queryName in state.draft.genres
                action(QueryAction("genre-${genre.name}", genre.apiName, selected = selected, checkbox = true,
                    enabled = pageEnabled, onSelect = {
                        callbacks.onDraftChange(state.draft.copy(genres = if (selected) state.draft.genres - genre.queryName else state.draft.genres + genre.queryName))
                    }))
            }
            TvBrowseQueryPage.Watch -> BrowseWatchChoice.entries.forEach { choice ->
                action(QueryAction("watch-${choice.name}", choice.tvLabel(), selected = state.inputs.watch == choice,
                    enabled = pageEnabled, onSelect = {
                        callbacks.onInput(BrowseDraftInputIntent.Watch(choice))
                        if (choice == BrowseWatchChoice.RecentlyWatched) show(TvBrowseQueryPage.Days)
                        else show(TvBrowseQueryPage.Overview, "watch")
                    }))
            }
            else -> {
                add(QueryRow("editor-copy", copy = page.editorCopy(kind)))
                page.inputFields().forEach { add(QueryRow("input-${it.name}", input = it)) }
            }
        }
        page.filter?.let { state.unsupportedFilterReasons[it] }?.let { add(QueryRow("unsupported", copy = it)) }
    }
    val footer = if (page == TvBrowseQueryPage.Overview) listOf(
        QueryAction("clear-filters", "Clear filters", onSelect = callbacks.onClearFilters),
        QueryAction("cancel", "Cancel", onSelect = callbacks.onCancel),
        QueryAction("apply", "Apply", enabled = state.canApply, onSelect = callbacks.onApply),
    ) else buildList {
        if (page.inputFields().isNotEmpty()) add(QueryAction("any", "Any", onSelect = {
            if (page == TvBrowseQueryPage.Days) callbacks.onInput(BrowseDraftInputIntent.Watch(BrowseWatchChoice.Any))
            else page.inputFields().forEach { callbacks.onInput(BrowseDraftInputIntent.Text(it, "")) }
            back()
        }))
        add(QueryAction("back", "Back", onSelect = ::back))
        if (page == TvBrowseQueryPage.ContentRatings || page == TvBrowseQueryPage.Genres || page.inputFields().isNotEmpty()) add(QueryAction("done", "Done",
            enabled = page.inputFields().none { it in state.inputErrors }, onSelect = ::back))
    }
    val headerKeys = if (page == TvBrowseQueryPage.Overview) emptyList() else listOf("disclosure-back")
    val bodyKeys = rows.filter { it.action != null || it.input != null }.map { it.key }
    val allKeys = headerKeys + bodyKeys + footer.map { it.key }
    // This finite control list is independent of catalog size (at most 18 genre choices).
    val requesters = remember(allKeys) { allKeys.associateWith { FocusRequester() } }
    val bodyEnabled = rows.filter { it.action?.enabled == true || it.input != null && pageEnabled }.map { it.key }
    val navigationKeys = headerKeys + bodyEnabled + footer.filter { it.enabled }.map { it.key }
    val listState = rememberSaveable(page, saver = LazyListState.Saver) { LazyListState() }
    val gutter = with(LocalDensity.current) { 4.5.dp.toPx() }
    fun focused(target: String) {
        if (focus.observed(target)) focusRestorer.record(surfaceKey, target)
    }
    fun move(delta: Int) {
        val target = focus.move(navigationKeys, delta) ?: return
        if (focus.actual == target) focusRestorer.record(surfaceKey, target)
    }
    TvScaledDialog(onDismissRequest = ::back, properties = DialogProperties(usePlatformDefaultWidth = false)) {
        if (state.loading) FerrexFeedback("Updating Browse…", kind = FeedbackKind.Progress)
        state.error?.let { FerrexFeedback("Browse", it, FeedbackKind.WarningToast) }
        state.draftError?.takeUnless { message -> page.inputFields().any { state.inputErrors[it] == message } }
            ?.let { FerrexFeedback(it, kind = FeedbackKind.WarningToast) }
        val keyboard = LocalSoftwareKeyboardController.current
        val dialogWindow = (LocalView.current.parent as? DialogWindowProvider)?.window
        SideEffect { dialogWindow?.setDimAmount(.5f) }
        CompositionLocalProvider(LocalTvFocusAllowed provides true) {
            ModernBrowseTypography {
                LaunchedEffect(autoFocus) {
                    if (autoFocus && focus.pendingFocus == null) focus.pendingFocus = focus.lastFocused ?: navigationKeys.firstOrNull()
                }
                LaunchedEffect(navigationKeys, state.loading, state.capabilities, state.error) {
                    if (!state.loading && (state.capabilities != null || state.error != null) &&
                        focus.pendingFocus == null && focus.lastFocused != null && focus.lastFocused !in navigationKeys) {
                        focus.pendingFocus = if (focus.lastFocused == "apply" && "cancel" in navigationKeys) "cancel" else navigationKeys.firstOrNull()
                    }
                }
                LaunchedEffect(page, focus.pendingFocus, requesters, navigationKeys, state.loading, state.capabilities, state.error) {
                    val target = focus.pendingFocus ?: return@LaunchedEffect
                    // Recreation rebinds the existing controls asynchronously. Do not replace
                    // the saved target with the first button while capabilities are pending.
                    val admittedTarget = focus.admittedTarget(navigationKeys,
                        state.loading || state.capabilities == null && state.error == null) ?: return@LaunchedEffect
                    val index = rows.indexOfFirst { it.key == admittedTarget }
                    if (index >= 0) {
                        val visible = listState.layoutInfo.visibleItemsInfo.firstOrNull { it.key == admittedTarget }
                        if (visible == null) listState.scrollToItem(index)
                        else {
                            val top = listState.layoutInfo.viewportStartOffset + gutter
                            val bottom = listState.layoutInfo.viewportEndOffset - gutter
                            if (visible.offset < top) listState.scrollBy(visible.offset - top)
                            else if (visible.size <= bottom - top && visible.offset + visible.size > bottom) {
                                listState.scrollBy(visible.offset + visible.size - bottom)
                            }
                        }
                    }
                    withFrameNanos { }
                    runCatching { requesters[admittedTarget]?.requestFocus() }
                    focus.requestFinished(target)
                }
                Surface(color = ModernBrowseTheme.Drawer, shape = RoundedCornerShape(4.dp),
                    border = BorderStroke(1.dp, ModernBrowseTheme.CardLine),
                    modifier = Modifier.width(420.dp).height(456.dp).testTag(FerrexQaTags.Tv.surface(surfaceKey))) {
                    Column(Modifier.padding(16.dp).onPreviewKeyEvent { event ->
                        if (event.type != KeyEventType.KeyDown) false
                        else when (event.key) {
                            Key.DirectionUp -> { move(-1); true }
                            Key.DirectionDown -> { move(1); true }
                            Key.DirectionLeft, Key.DirectionRight -> {
                                if (focus.actual?.startsWith("input-") == true) false
                                else { move(if (event.key == Key.DirectionLeft) -1 else 1); true }
                            }
                            else -> false
                        }
                    }) {
                        Row(Modifier.fillMaxWidth().heightIn(min = 46.dp).padding(horizontal = 5.dp),
                            horizontalArrangement = Arrangement.spacedBy(10.dp)) {
                            if (page != TvBrowseQueryPage.Overview) TvCompactButton("‹", { keyboard?.hide(); back() }, Modifier.width(28.dp),
                                focusRequester = requesters["disclosure-back"], contentDescription = "Back to Sort & filter",
                                testTag = FerrexQaTags.Tv.action(surfaceKey, "disclosure-back"), onFocused = { focused("disclosure-back") }) {
                                Text("‹", fontSize = 25.sp, lineHeight = 24.sp)
                            }
                            Column {
                                Text(page.title(kind), fontFamily = ModernBrowseTheme.FontFamily, fontWeight = FontWeight.SemiBold,
                                    fontSize = 16.sp, lineHeight = 21.sp, color = ModernBrowseTheme.Text)
                                TvCompactText(when (page) {
                                    TvBrowseQueryPage.Overview -> "${if (kind == LibraryKind.Series) "Series" else "Movies"} · Changes apply together"
                                    TvBrowseQueryPage.Sort -> "${if (kind == LibraryKind.Series) "Series" else "Movies"} · ${sortFields.size} choices"
                                    TvBrowseQueryPage.ContentRatings -> "Match any selected parental rating"
                                    TvBrowseQueryPage.Genres -> "Match any selected genre"
                                    else -> "Changes apply together"
                                }, modifier = Modifier.padding(top = 2.dp), maxLines = 2)
                            }
                        }
                        LazyColumn(state = listState, modifier = Modifier.weight(1f).fillMaxWidth(),
                            contentPadding = PaddingValues(horizontal = 5.dp, vertical = 4.5.dp),
                            verticalArrangement = Arrangement.spacedBy(if (page == TvBrowseQueryPage.Overview) 7.dp else 8.dp)) {
                            itemsIndexed(rows, key = { _, row -> row.key }) { _, row ->
                                when {
                                    row.action != null -> QueryChoice(row.action, requesters.getValue(row.key), surfaceKey) { focused(row.key) }
                                    row.input != null -> TvBrowseQueryInput(row.input, page, state, pageEnabled,
                                        requesters.getValue(row.key), FerrexQaTags.Tv.action(surfaceKey, row.key), callbacks.onInput,
                                        onFocused = { focused(row.key) }, onNext = { move(1) }, onDone = {
                                            keyboard?.hide()
                                            focus.pendingFocus = page.inputFields().firstOrNull { it in state.inputErrors }
                                                ?.let { "input-${it.name}" } ?: "done"
                                        })
                                    else -> TvCompactText(row.copy.orEmpty(), color = if (row.key.endsWith("error")) ModernBrowseTheme.Copper else ModernBrowseTheme.Muted)
                                }
                            }
                        }
                        HorizontalDivider(color = ModernBrowseTheme.CardLine)
                        Row(Modifier.fillMaxWidth().heightIn(min = 57.dp).padding(start = 5.dp, end = 5.dp, top = 9.dp),
                            horizontalArrangement = Arrangement.spacedBy(12.dp), verticalAlignment = Alignment.CenterVertically) {
                            footer.forEachIndexed { index, action ->
                                TvCompactButton(action.label, { keyboard?.hide(); action.onSelect() }, enabled = action.enabled,
                                    focusRequester = requesters[action.key], testTag = FerrexQaTags.Tv.action(surfaceKey, action.key),
                                    onFocused = { focused(action.key) },
                                    containerColor = when (action.key) {
                                        "clear-filters", "any" -> Color.Transparent
                                        else -> ModernBrowseTheme.DetailsAction
                                    })
                                if (index == 0 && action.key in listOf("clear-filters", "any")) Spacer(Modifier.weight(1f))
                            }
                        }
                    }
                }
            }
        }
    }
}

@Composable
private fun QueryChoice(action: QueryAction, requester: FocusRequester, surfaceKey: String, onFocused: () -> Unit) {
    Column(Modifier.drawWithContent {
        drawContent()
        if (action.key == "direction") drawLine(ModernBrowseTheme.CardLine,
            Offset(8.dp.toPx(), size.height + 7.dp.toPx()), Offset(size.width - 8.dp.toPx(), size.height + 7.dp.toPx()), 1.dp.toPx())
    }) {
        TvCompactButton(action.label, action.onSelect, modifier = Modifier.fillMaxWidth().semantics {
            action.selected?.let { selected = it }
        }, enabled = action.enabled, focusRequester = requester, onFocused = onFocused,
            testTag = FerrexQaTags.Tv.action(surfaceKey, action.key),
            contentDescription = listOfNotNull(action.label, action.value, action.selected?.let { if (it) "Selected" else "Not selected" }, action.reason).joinToString(", "),
            containerColor = Color.White.copy(alpha = .015f), contentColor = if (action.selected == true) ModernBrowseTheme.Teal else null) {
            if (action.selected != null) {
                Box(Modifier.width(2.dp).height(16.dp).background(if (action.selected) ModernBrowseTheme.Teal else Color.Transparent))
                Spacer(Modifier.width(8.dp))
            }
            if (action.checkbox) {
                Box(Modifier.size(14.dp).border(1.dp, ModernBrowseTheme.Muted, RoundedCornerShape(2.dp)), contentAlignment = Alignment.Center) {
                    if (action.selected == true) Box(Modifier.size(8.dp).background(ModernBrowseTheme.Teal))
                }
                Spacer(Modifier.width(8.dp))
            }
            TvCompactText(action.label, TvCompactTextRole.Control, modifier = Modifier.weight(1f), maxLines = 1,
                color = if (!action.enabled) ModernBrowseTheme.Muted.copy(alpha = .4f) else if (action.selected == true) ModernBrowseTheme.Teal else ModernBrowseTheme.Text)
            action.value?.let {
                Spacer(Modifier.width(12.dp))
                TvCompactText(it, TvCompactTextRole.Control, Modifier.weight(1f), maxLines = 1, color = ModernBrowseTheme.Muted)
                Spacer(Modifier.width(8.dp))
                TvCompactText("›", TvCompactTextRole.Control, color = ModernBrowseTheme.Muted)
            }
        }
        action.reason?.let { TvCompactText(it, modifier = Modifier.padding(horizontal = 8.dp, vertical = 4.dp)) }
    }
}
