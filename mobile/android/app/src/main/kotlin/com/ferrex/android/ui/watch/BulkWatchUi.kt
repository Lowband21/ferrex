package com.ferrex.android.ui.watch

import com.ferrex.android.ui.components.FerrexFeedback
import com.ferrex.android.ui.components.FeedbackKind
import com.ferrex.android.ui.components.FerrexStatusAction
import androidx.activity.compose.BackHandler
import androidx.compose.foundation.layout.*
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Modifier
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.semantics.selected
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.dp
import com.ferrex.android.core.browse.BrowseMediaType
import com.ferrex.android.core.browse.MediaRouteArgs
import com.ferrex.android.core.companion.wire.MediaId
import com.ferrex.android.core.companion.wire.WireUuid
import com.ferrex.android.core.detail.*
import com.ferrex.android.core.watch.*
import com.ferrex.presentation.core.WatchScopeKind
import com.ferrex.presentation.ffi.*
import kotlinx.coroutines.launch

@Stable
internal class PhoneWatchSelection {
    private val owner = SelectionHandle()
    var keys by mutableStateOf(emptyList<String>()); private set
    var limitReached by mutableStateOf(false); private set
    private val routes = mutableMapOf<String, MediaRouteArgs>()
    var revision = 0L; private set
    private var contextKey: String? = null
    val active get() = keys.isNotEmpty()
    fun key(route: MediaRouteArgs) = "${route.mediaType}:${route.mediaId}"
    fun selected(route: MediaRouteArgs) = key(route) in keys
    fun clear() { revision++; keys = owner.clear().keys; routes.clear(); limitReached = false }
    fun context(value: String) { if(contextKey != value) { revision++; contextKey=value }; keys = owner.setContext(value).keys; if (keys.isEmpty()) routes.clear() }
    fun toggle(route: MediaRouteArgs) {
        revision++
        // Touch has no range gesture: only the activated key crosses the bridge.
        // The owner retains earlier selections; a large grid is never serialized.
        routes[key(route)]=route
        val next = owner.activate(key(route),listOf(key(route)),true,false)
        keys = next.keys; limitReached = next.limitReached
        routes.keys.retainAll(keys.toSet())
    }
    suspend fun resolve(resolve: suspend (MediaRouteArgs) -> DetailLoadResult, stillCurrent: () -> Boolean = { true }): List<MediaId> {
        val expected = revision
        fun current() = revision == expected && stillCurrent()
        check(current()) { "Selection changed. Select the items again." }
        val selected = keys.map { requireNotNull(routes[it]) }
        val ids = linkedSetOf<MediaId>()
        fun add(id: MediaId) {
            check(ids.size < 500 || id in ids) { "Select at most 500 playable items. Mark a whole series from its detail page." }
            ids.add(id)
        }
        for (route in selected) {
            check(current()) { "Selection changed. Select the items again." }
            when (route.mediaType) {
                BrowseMediaType.Movie -> add(MediaId(MediaId.Kind.Movie,WireUuid(route.mediaId)))
                BrowseMediaType.Episode -> add(MediaId(MediaId.Kind.Episode,WireUuid(route.mediaId)))
                BrowseMediaType.Series -> {
                    val detail = resolve(route) as? DetailLoadResult.Series ?: error("Couldn’t load the selected series. Retry this action.")
                    check(current()) { "Selection changed. Select the items again." }
                    check(detail.route.mediaId == route.mediaId && detail.route.libraryId == route.libraryId && detail.detail.episodesAvailability is EpisodesAvailability.Available) {
                        "Couldn’t load the selected series' episodes. Retry this action."
                    }
                    for (episode in detail.detail.episodes) if (episode.seasonNumber > 0 && episode.fileId != null)
                        add(MediaId(MediaId.Kind.Episode,WireUuid(episode.id)))
                }
                BrowseMediaType.Season -> {
                    val detail = resolve(route) as? DetailLoadResult.Season ?: error("Couldn’t load the selected season. Retry this action.")
                    check(current() && detail.route.mediaId == route.mediaId && detail.route.libraryId == route.libraryId) { "Selection changed. Select the items again." }
                    for (episode in detail.episodes) if (episode.fileId != null) add(MediaId(MediaId.Kind.Episode,WireUuid(episode.id)))
                }
                else -> error("This selection cannot be marked watched.")
            }
        }
        check(current()) { "Selection changed. Select the items again." }
        check(ids.isNotEmpty()) { "No available items in this selection." }
        return ids.toList()
    }
    suspend fun request(controller: BulkWatchController, watched: Boolean, resolve: suspend (MediaRouteArgs) -> DetailLoadResult, stillCurrent: () -> Boolean) {
        val expected=revision
        val current = { revision == expected && stillCurrent() }
        val ids=resolve(resolve,current)
        if(current()) controller.request(BulkWatchScope.Items(ids),watched,current)
    }

}
internal data class BulkWatchActions(val selection: PhoneWatchSelection?, val available: Boolean, val request: (BulkWatchScope,Boolean) -> Unit)
internal val LocalBulkWatchActions = staticCompositionLocalOf<BulkWatchActions?> { null }

@OptIn(ExperimentalLayoutApi::class)
@Composable
internal fun PhoneWatchHost(controller: BulkWatchController?, available: Boolean, context: String, resolve: suspend (MediaRouteArgs) -> DetailLoadResult,
    stillCurrent: () -> Boolean, content: @Composable () -> Unit) {
    val selection = remember(controller) { PhoneWatchSelection() }
    LaunchedEffect(context) { selection.context(context) }
    val scope = rememberCoroutineScope()
    val latestContext by rememberUpdatedState(context)
    var resolvingSelection by remember { mutableStateOf(false) }
    var selectionError by remember { mutableStateOf<String?>(null) }
    val operation = controller?.state?.collectAsState()?.value
    val blocked = resolvingSelection || operation?.busy == true || operation?.phase == BulkWatchState.Phase.Unknown
    val request: (BulkWatchScope,Boolean) -> Unit = { target,watched -> scope.launch { controller?.request(target,watched,stillCurrent) } }
    CompositionLocalProvider(LocalBulkWatchActions provides BulkWatchActions(selection,available,request)) {
        Column(Modifier.fillMaxSize()) {
            Box(Modifier.weight(1f)) { content() }
            if (selection.active) Surface(tonalElevation = 3.dp) {
                Column(Modifier.fillMaxWidth().padding(8.dp)) {
                    Text("${selection.keys.size} selected")
                    if (selection.limitReached) FerrexFeedback("Select at most 500 items.", kind = FeedbackKind.WarningToast)
                    if (!available) FerrexFeedback("Bulk watch actions aren’t available on this server.", kind = FeedbackKind.WarningToast)
                    if (resolvingSelection) FerrexFeedback("Checking selected episodes…", kind = FeedbackKind.Progress)
                    selectionError?.let { FerrexFeedback("Couldn’t check your selection", it, onDismiss = { selectionError = null }) }
                    FlowRow(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                        listOf(true,false).forEach { watched -> TextButton(onClick = {
                            val expected=selection.revision
                            val pressedContext=context
                            scope.launch {
                                resolvingSelection=true;selectionError=null
                                try { controller?.let { selection.request(it,watched,resolve) { stillCurrent() && latestContext==pressedContext } } }
                                catch(cancelled: kotlinx.coroutines.CancellationException) { throw cancelled }
                                catch(error: Exception) { if(selection.revision==expected && latestContext==pressedContext) selectionError=error.message }
                                finally { resolvingSelection=false }
                            }
                        }, enabled=controller!=null && available && !blocked) { Text(bulkWatchActionLabel(WatchScopeKind.ITEMS,watched)) } }
                        TextButton(onClick = { selection.clear(); selectionError=null }) { Text("Clear") }
                    }
                }
            }
        }
        BackHandler(enabled=selection.active) { selection.clear() }
        BulkWatchDialog(controller,stillCurrent,onCommitted={selection.clear()})
    }
}

@Composable
internal fun BulkWatchDialog(controller: BulkWatchController?, stillCurrent: () -> Boolean = { true }, onCommitted: () -> Unit = {}) {
    if (controller == null) return
    val state by controller.state.collectAsState()
    val scope = rememberCoroutineScope()
    var hidden by remember(controller) { mutableStateOf(false) }
    val cancelFocus = remember { FocusRequester() }
    LaunchedEffect(state.phase) { hidden=false; if (state.phase==BulkWatchState.Phase.Result) onCommitted() }
    LaunchedEffect(state.phase) { if(state.phase==BulkWatchState.Phase.Confirm) cancelFocus.requestFocus() }
    if (state.phase==BulkWatchState.Phase.Idle) return
    if (hidden && state.phase==BulkWatchState.Phase.Unknown) {
        FerrexFeedback("Watch update unconfirmed", kind = FeedbackKind.WarningToast,
            action = FerrexStatusAction("Review update") { hidden = false })
        return
    }
    if (hidden) return
    val preview = state.preview
    val receipt = state.receipt
    val copy = if (preview!=null && receipt!=null) bulkWatchConfirmation(when(preview.scope) {
        is BulkWatchScope.Series -> WatchScopeKind.SERIES
        is BulkWatchScope.Season -> WatchScopeKind.SEASON
        is BulkWatchScope.Items -> WatchScopeKind.ITEMS
    },preview.watched,receipt.resolved.toUInt(),receipt.changed.toUInt()) else null
    AlertDialog(onDismissRequest = { if (!state.busy) { if(state.phase==BulkWatchState.Phase.Unknown) hidden=true else controller.dismiss() } },
        title = { Text(when(state.phase) {
            BulkWatchState.Phase.Confirm -> copy?.title.orEmpty()
            BulkWatchState.Phase.Resolving -> "Checking available items…"
            BulkWatchState.Phase.Sending -> "Updating watch state…"
            BulkWatchState.Phase.Result -> "Watch state updated"
            BulkWatchState.Phase.Unknown -> "Watch update unconfirmed"
            BulkWatchState.Phase.Retryable -> "Watch state is busy"
            else -> "Could not update watch state"
        }) },
        text = { Text(when(state.phase) {
            BulkWatchState.Phase.Confirm -> copy?.message.orEmpty()
            BulkWatchState.Phase.Result -> receipt?.let { bulkWatchResultCopy(state.command?.watched==true,it.changed.toUInt(),it.unchanged.toUInt()) }.orEmpty()
            else -> state.message.orEmpty()
        }) },
        confirmButton = { when(state.phase) {
            BulkWatchState.Phase.Confirm -> TextButton(onClick={scope.launch {controller.confirm(stillCurrent)}}) { Text(copy?.confirmLabel.orEmpty()) }
            BulkWatchState.Phase.Unknown, BulkWatchState.Phase.Retryable -> TextButton(onClick={scope.launch {controller.retry(stillCurrent)}}) { Text("Retry same action") }
            BulkWatchState.Phase.Sending, BulkWatchState.Phase.Resolving -> CircularProgressIndicator()
            else -> TextButton(onClick=controller::dismiss) { Text("Close") }
        } },
        dismissButton = { if(!state.busy) TextButton(modifier=Modifier.focusRequester(cancelFocus),onClick={if(state.phase==BulkWatchState.Phase.Unknown) hidden=true else controller.dismiss()}) { Text(if(state.phase==BulkWatchState.Phase.Confirm) "Cancel" else "Close") } },
    )
}

internal fun aggregateScope(page: DetailPageModel): BulkWatchScope? = page.route?.mediaId?.let { id -> when(page.kind) {
    DetailPageKind.Series -> BulkWatchScope.Series(id)
    DetailPageKind.Season -> BulkWatchScope.Season(id)
    else -> null
} }

/** Resolve only a selected aggregate, reusing current-authority retained metadata when complete. */
internal suspend fun resolvePhoneWatchDetail(
    target: MediaRouteArgs,
    retained: List<DetailLoadResult>,
    resolver: com.ferrex.android.core.collections.CollectionOccurrenceResolver?,
    authority: com.ferrex.android.core.collections.CollectionAuthority,
    permitted: (String) -> Boolean,
    stillCurrent: () -> Boolean,
): DetailLoadResult {
    fun matches(result: DetailLoadResult) = result.route.mediaType == target.mediaType && result.route.mediaId == target.mediaId &&
        result.route.libraryId == target.libraryId && result.route.libraryId?.let(permitted) == true &&
        result !is DetailLoadResult.Missing && (result !is DetailLoadResult.Series || result.detail.episodesAvailability is EpisodesAvailability.Available)
    check(stillCurrent() && target.libraryId?.let(permitted)==true) { "Watch access changed. Reload and try again." }
    retained.firstOrNull(::matches)?.let { return it }
    val result = resolver?.resolve(authority,com.ferrex.android.core.collections.CollectionMediaId(target.mediaType.routeValue,target.mediaId))
    check(stillCurrent()) { "Watch access changed. Reload and try again." }
    val detail=(result as? com.ferrex.android.core.api.ApiResult.Success)?.data
    check(detail!=null && matches(detail)) { "Couldn’t load the selected episodes. Retry this action." }
    return detail
}
