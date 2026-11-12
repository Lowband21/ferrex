package com.ferrex.android.ui.watch

import androidx.activity.compose.BackHandler
import androidx.compose.foundation.layout.*
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Modifier
import androidx.compose.ui.Alignment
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
    val active get() = keys.isNotEmpty()
    fun key(route: MediaRouteArgs) = "${route.mediaType}:${route.mediaId}"
    fun selected(route: MediaRouteArgs) = key(route) in keys
    fun clear() { keys = owner.clear().keys; routes.clear(); limitReached = false }
    fun context(value: String) { keys = owner.setContext(value).keys; if (keys.isEmpty()) routes.clear() }
    fun toggle(route: MediaRouteArgs) {
        // Touch has no range gesture: only the activated key crosses the bridge.
        // The owner retains earlier selections; a large grid is never serialized.
        routes[key(route)]=route
        val next = owner.activate(key(route),listOf(key(route)),true,false)
        keys = next.keys; limitReached = next.limitReached
        routes.keys.retainAll(keys.toSet())
    }
    fun resolve(resolve: (MediaRouteArgs) -> DetailLoadResult): List<MediaId> {
        fun episode(e: EpisodeDetail) = MediaId(MediaId.Kind.Episode,WireUuid(e.id))
        return keys.asSequence().flatMap { key ->
            val route = requireNotNull(routes[key])
            (when (route.mediaType) {
                BrowseMediaType.Movie -> listOf(MediaId(MediaId.Kind.Movie,WireUuid(route.mediaId)))
                BrowseMediaType.Episode -> listOf(MediaId(MediaId.Kind.Episode,WireUuid(route.mediaId)))
                BrowseMediaType.Series -> {
                    val detail = resolve(route) as? DetailLoadResult.Series ?: error("Load the selected series' episodes before marking it.")
                    check(detail.detail.episodesAvailability is EpisodesAvailability.Available) { "Reload episodes before marking this selection." }
                    detail.detail.episodes.filter { it.seasonNumber > 0 && it.fileId != null }.map(::episode)
                }
                BrowseMediaType.Season -> {
                    val detail = resolve(route) as? DetailLoadResult.Season ?: error("Reload the selected season's episodes.")
                    detail.episodes.filter { it.fileId != null }.map(::episode)
                }
                else -> emptyList()
            }).asSequence()
        }.distinct().take(501).toList().also { check(it.isNotEmpty()) { "No available items in this selection." }; check(it.size <= 500) { "Select at most 500 playable items. Mark a whole series from its detail page." } }
    }
}
internal data class BulkWatchActions(val selection: PhoneWatchSelection?, val request: (BulkWatchScope,Boolean) -> Unit)
internal val LocalBulkWatchActions = staticCompositionLocalOf<BulkWatchActions?> { null }

@OptIn(ExperimentalLayoutApi::class)
@Composable
internal fun PhoneWatchHost(controller: BulkWatchController?, context: String, resolve: (MediaRouteArgs) -> DetailLoadResult,
    stillCurrent: () -> Boolean, content: @Composable () -> Unit) {
    val selection = remember(controller) { PhoneWatchSelection() }
    LaunchedEffect(context) { selection.context(context) }
    val scope = rememberCoroutineScope()
    var selectionError by remember { mutableStateOf<String?>(null) }
    val operation = controller?.state?.collectAsState()?.value
    val blocked = operation?.busy == true || operation?.phase == BulkWatchState.Phase.Unknown
    val request: (BulkWatchScope,Boolean) -> Unit = { target,watched -> scope.launch { controller?.request(target,watched,stillCurrent) } }
    CompositionLocalProvider(LocalBulkWatchActions provides BulkWatchActions(selection,request)) {
        Column(Modifier.fillMaxSize()) {
            Box(Modifier.weight(1f)) { content() }
            if (selection.active) Surface(tonalElevation = 3.dp) {
                Column(Modifier.fillMaxWidth().padding(8.dp)) {
                    Text("${selection.keys.size} selected")
                    if (selection.limitReached) Text("Select at most 500 items.")
                    selectionError?.let { Text(it) }
                    FlowRow(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                        listOf(true,false).forEach { watched -> TextButton(onClick = {
                            runCatching { selection.resolve(resolve) }.onSuccess { request(BulkWatchScope.Items(it),watched); selectionError=null }
                                .onFailure { selectionError=it.message }
                        }, enabled=controller!=null && !blocked) { Text(bulkWatchActionLabel(WatchScopeKind.ITEMS,watched)) } }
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
        TextButton(onClick = { hidden=false }) { Text("Watch update unconfirmed · Retry") }; return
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
