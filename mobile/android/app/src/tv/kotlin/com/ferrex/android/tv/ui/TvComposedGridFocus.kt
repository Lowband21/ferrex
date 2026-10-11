package com.ferrex.android.tv.ui

import androidx.compose.foundation.lazy.grid.LazyGridState
import androidx.compose.runtime.*
import androidx.compose.ui.focus.FocusRequester
import kotlinx.coroutines.flow.first

/** Observation is opt-in for the isolated native QA host; no catalog-sized focus registry. */
internal data class TvGridFocusObservation(val members: Int, val liveRequesters: Int, val indexIdentity: Int)
internal val LocalTvGridFocusObserver = compositionLocalOf<((TvGridFocusObservation) -> Unit)?> { null }

/** Only composed lazy cells register nodes. Disposed cells release them immediately. */
internal class TvComposedGridFocus {
    val nodes = mutableStateMapOf<String, FocusRequester>()
}

internal class TvGridCompositionLifetime { var attached = true }

@Composable
internal fun rememberComposedGridRequester(
    registry: TvComposedGridFocus,
    key: String,
    enabled: Boolean,
    entry: FocusRequester? = null,
): FocusRequester {
    val owned = remember(registry, key) { FocusRequester() }
    val requester = entry ?: owned
    DisposableEffect(registry, key, requester, enabled) {
        if (enabled) registry.nodes[key] = requester
        onDispose { if (registry.nodes[key] === requester) registry.nodes.remove(key) }
    }
    return requester
}

/** Scroll first, then wait for that exact lazy cell's node rather than allocating offscreen nodes. */
@Composable
internal fun RestoreComposedGridFocus(
    registry: TvComposedGridFocus,
    grid: LazyGridState,
    allowed: Boolean,
    autoFocus: Boolean,
    target: String?,
    targetIndex: Int?,
) {
    LaunchedEffect(registry, grid, allowed, autoFocus, target, targetIndex) {
        if (!allowed || !autoFocus || target == null || targetIndex == null) return@LaunchedEffect
        if (grid.layoutInfo.visibleItemsInfo.none { it.index == targetIndex }) grid.scrollToItem(targetIndex)
        val requester = snapshotFlow { registry.nodes[target] }.first { it != null }
        withFrameNanos { }
        runCatching { requester?.requestFocus() }
    }
}

@Composable
internal fun ObserveComposedGridFocus(registry: TvComposedGridFocus, members: Int, index: Any) {
    val observer = LocalTvGridFocusObserver.current ?: return
    val live = registry.nodes.size
    SideEffect { observer(TvGridFocusObservation(members, live, System.identityHashCode(index))) }
}
