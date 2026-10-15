package com.ferrex.android.tv.ui

import androidx.compose.foundation.lazy.LazyListState
import androidx.compose.runtime.*
import com.ferrex.android.core.home.*
import com.ferrex.android.core.watch.ContinueWatchingStatus
import kotlinx.coroutines.flow.first

/** Retained above Home/Details/player; authority scope replacement gets a fresh rail set. */
@Composable
internal fun rememberTvHomeRailStates(scope: Any): MutableMap<String, LazyListState> =
    remember(scope) { mutableMapOf() }

/** Only actually rendered focusable surfaces may receive the retained entry. */
internal fun tvHomePreferredSurface(home: HomeFeatureState, last: String?, connectionVisible: Boolean,
    rowOpeningBound: Boolean, additionalSurfaces: Set<String> = emptySet()): String? {
    val status = home.status != HomeStatus.Ready || home.rows.isEmpty()
    val available = buildList {
        home.rows.forEach { row ->
            if (row.surfaceKey in additionalSurfaces) add(row.surfaceKey)
            if (row.items.isNotEmpty() || (row.kind == HomeRowKind.ContinueWatching &&
                    row.continueState.status.let { it == ContinueWatchingStatus.Empty || it is ContinueWatchingStatus.ErrorRetryable }))
                add(row.surfaceKey)
            if (row.kind != HomeRowKind.ContinueWatching && row.destination is HomeRowDestination.Collection && rowOpeningBound)
                add(homeRowHeaderSurface(row.surfaceKey))
        }
        if (status) add("home-service-status")
        if (connectionVisible) add("home-connection")
    }
    if (last in available) return last
    return home.rows.firstOrNull { it.kind == HomeRowKind.ContinueWatching && it.items.isNotEmpty() }?.surfaceKey
        ?: available.firstOrNull()
}

/** Recomposition/visibility owns reveal-before-focus; functions are the existing lazy/UI operations. */
@Composable
internal fun RestoreTvHomeRailFocus(owner: Any, keys: List<String>, target: String?, active: Boolean,
    visibleKeys: () -> List<String>, reveal: suspend (Int) -> Unit, request: (String) -> Boolean,
    layoutReady: (() -> Boolean)? = null) {
    val currentVisible by rememberUpdatedState(visibleKeys)
    val currentLayoutReady by rememberUpdatedState(layoutReady)
    val currentReveal by rememberUpdatedState(reveal)
    val currentRequest by rememberUpdatedState(request)
    LaunchedEffect(owner, keys, target, active) {
        if (!active || target == null || target !in keys) return@LaunchedEffect
        // Some controlled rails can lay out only non-actionable cards before the retained target.
        // Existing all-focusable rails keep their admitted-visible-key readiness by default.
        val visible = snapshotFlow { currentVisible() to currentLayoutReady?.invoke() }
            .first { (observed, ready) -> ready ?: observed.any { it in keys } }.first
        if (target !in visible) {
            currentReveal(keys.indexOf(target))
            snapshotFlow { currentVisible() }.first { target in it }
        }
        withFrameNanos { }
        currentRequest(target)
    }
}
