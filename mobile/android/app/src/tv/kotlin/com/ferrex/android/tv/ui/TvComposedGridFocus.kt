package com.ferrex.android.tv.ui

import androidx.compose.foundation.lazy.grid.LazyGridState
import androidx.compose.runtime.*
import androidx.compose.ui.focus.FocusRequester
import com.ferrex.android.core.tvfocus.TvFocusKey
import com.ferrex.android.core.tvfocus.TvGridFocusPolicy
import com.ferrex.android.tv.ui.foundation.TvFocusRestorer
import kotlinx.coroutines.flow.first

/** Observation is opt-in for the isolated native QA host; no catalog-sized focus registry. */
internal data class TvGridFocusObservation(val members: Int, val liveRequesters: Int, val indexIdentity: Int)
internal val LocalTvGridFocusObserver = compositionLocalOf<((TvGridFocusObservation) -> Unit)?> { null }

/** Only composed lazy cells register nodes. Disposed cells release them immediately. */
internal class TvComposedGridFocus {
    val nodes = mutableStateMapOf<String, FocusRequester>()
}

internal class TvGridCompositionLifetime { var attached = true }

/** The final guard also covers input/disposal between attachment and the next frame. */
internal suspend fun <T : Any> awaitTvGridFocus(
    targetIndex: Int,
    isCurrent: () -> Boolean,
    isVisible: (Int) -> Boolean,
    scrollTo: suspend (Int) -> Unit,
    awaitRequester: suspend () -> T,
    awaitFrame: suspend () -> Unit,
    requestFocus: (T) -> Unit,
) {
    if (!isCurrent()) return
    if (!isVisible(targetIndex)) scrollTo(targetIndex)
    if (!isCurrent()) return
    val requester = awaitRequester()
    awaitFrame()
    if (isCurrent()) requestFocus(requester)
}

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
    restorer: TvFocusRestorer,
) {
    val pending = restorer.gridRestorationPending
    val pendingRecovery = restorer.pendingGridRecovery
    val currentAllowed by rememberUpdatedState(allowed)
    val currentAutoFocus by rememberUpdatedState(autoFocus)
    LaunchedEffect(registry, grid, allowed, autoFocus, target, targetIndex, restorer, pending, pendingRecovery) {
        if (!allowed || !autoFocus || target == null || targetIndex == null) return@LaunchedEffect
        val key = TvFocusKey(restorer.screen, TvGridFocusPolicy.SURFACE_CARDS, target)
        val entry = restorer.expectGridFocus(key)
        val recovery = if (entry == null) restorer.expectRecoveryFocus(key) else null
        if (entry == null && recovery == null) return@LaunchedEffect
        awaitTvGridFocus(
            targetIndex = targetIndex,
            isCurrent = { currentAllowed && currentAutoFocus &&
                ((entry != null && restorer.acceptsGridFocus(entry, key)) ||
                    (recovery != null && restorer.acceptsRecoveryFocus(recovery, key))) },
            isVisible = { index -> grid.layoutInfo.visibleItemsInfo.any { it.index == index } },
            scrollTo = { grid.scrollToItem(it) },
            awaitRequester = { snapshotFlow { registry.nodes[target] }.first { it != null }!! },
            awaitFrame = { withFrameNanos { } },
            requestFocus = { requester -> runCatching { requester.requestFocus() } },
        )
    }
}

/**
 * Reads the derived entry [target] in this small restart scope. Every in-grid D-pad move records
 * focus, so reading it here re-keys only the restore effect instead of recomposing the grid body.
 */
@Composable
internal fun RestoreDerivedGridFocus(
    registry: TvComposedGridFocus,
    grid: LazyGridState,
    allowed: Boolean,
    autoFocus: Boolean,
    target: State<String?>,
    targetIndex: (String?) -> Int?,
    restorer: TvFocusRestorer,
) {
    val key = target.value
    RestoreComposedGridFocus(registry, grid, allowed, autoFocus, key, targetIndex(key), restorer)
}

@Composable
internal fun ObserveComposedGridFocus(registry: TvComposedGridFocus, members: Int, index: Any) {
    val observer = LocalTvGridFocusObserver.current ?: return
    val live = registry.nodes.size
    SideEffect { observer(TvGridFocusObservation(members, live, System.identityHashCode(index))) }
}
