package com.ferrex.android.tv.ui

import androidx.compose.foundation.lazy.LazyListState
import androidx.compose.runtime.*
import com.ferrex.android.core.home.*
import com.ferrex.android.core.watch.ContinueWatchingStatus
import kotlinx.coroutines.flow.first
import com.ferrex.android.core.tvfocus.TvFocusKey
import com.ferrex.android.tv.ui.foundation.TvFocusRestorer

internal const val TvHomeHeaderSurface = "home-header"
internal val TvHomeHeaderItems = listOf("home", "browse", "collections", "channels", "search", "account", "more")
internal fun tvHomeHeaderKeys(channelsEnabled: Boolean): List<String> =
    TvHomeHeaderItems.filter { it != "channels" || channelsEnabled }

/** Physical header binding; the retained Home focus owner remains the sole history. */
internal suspend fun requestTvHomeHeaderFocus(
    focus: TvFocusRestorer,
    expected: TvFocusKey,
    availableKeys: () -> List<String>,
    current: () -> Boolean,
    attached: suspend () -> Unit,
    request: (String) -> Boolean,
): Boolean {
    if (expected.screen != focus.screen || expected.surface != TvHomeHeaderSurface) return false
    val entry = focus.currentFocusEntry?.takeIf { it.pending }
    attached()
    if (!current() || focus.restorationState.lastTarget(focus.screen) != expected) return false
    if (entry != null && (focus.currentFocusEntry !== entry || !entry.pending)) return false
    val keys = availableKeys()
    if (keys.isEmpty()) return false
    val item = focus.restoreItem(TvHomeHeaderSurface, keys, if ("home" in keys) "home" else keys.first())
    entry?.expect(TvFocusKey(focus.screen, TvHomeHeaderSurface, item))
    return request(item)
}

/** Retained above Home/Details/player; authority scope replacement gets a fresh rail set. */
@Composable
internal fun rememberTvHomeRailStates(scope: Any): MutableMap<String, LazyListState> =
    remember(scope) { mutableMapOf() }

/** Only actually rendered focusable surfaces may receive the retained entry. */
internal fun tvHomePreferredSurface(home: HomeFeatureState, last: String?, connectionVisible: Boolean,
    rowOpeningBound: Boolean, additionalSurfaces: Set<String> = emptySet(), headerAvailable: Boolean = false): String? {
    if (headerAvailable && last == TvHomeHeaderSurface) return TvHomeHeaderSurface
    val status = home.status != HomeStatus.Ready || home.rows.isEmpty()
    val available = buildList {
        home.rows.forEach { row ->
            if (row.surfaceKey in additionalSurfaces) add(row.surfaceKey)
            if (row.items.isNotEmpty() || (row.kind == HomeRowKind.ContinueWatching &&
                    row.continueState.status.let { it == ContinueWatchingStatus.Empty || it is ContinueWatchingStatus.ErrorRetryable }))
                add(row.surfaceKey)
            if (row.kind != HomeRowKind.Channels && (row.subtitle.isNotBlank() ||
                row.kind != HomeRowKind.ContinueWatching && row.destination is HomeRowDestination.Collection && rowOpeningBound))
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

/** Home keeps only stable focus identities and viewport positions across recreation. */
internal class TvHomeVisitRetention {
    val focus = com.ferrex.android.tv.ui.foundation.TvFocusRestorer(com.ferrex.android.core.tvfocus.TvHomeFocusPolicy.SCREEN_HOME)
    var scroll = androidx.compose.foundation.ScrollState(0)
    val rails = mutableMapOf<String, LazyListState>()

    companion object {
        fun saver(authority: String) = androidx.compose.runtime.saveable.Saver<TvHomeVisitRetention, android.os.Bundle>(save = { visit ->
            android.os.Bundle().apply {
                putString("authority", authority)
                val target = visit.focus.restorationState.lastTarget(visit.focus.screen)
                putString("surface", target?.surface); putString("item", target?.item)
                putInt("scroll", visit.scroll.value)
                putBundle("rails", android.os.Bundle().apply {
                    visit.rails.entries.take(32).forEach { (key, state) ->
                        putIntArray(key, intArrayOf(state.firstVisibleItemIndex, state.firstVisibleItemScrollOffset))
                    }
                })
            }
        }, restore = { saved ->
            if (saved.getString("authority") != authority) null else TvHomeVisitRetention().apply {
                val surface = saved.getString("surface"); val item = saved.getString("item")
                if (surface != null && item != null) focus.record(surface, item)
                scroll = androidx.compose.foundation.ScrollState(saved.getInt("scroll").coerceAtLeast(0))
                saved.getBundle("rails")?.let { rows -> rows.keySet().forEach { key ->
                    rows.getIntArray(key)?.takeIf { it.size == 2 }?.let {
                        rails[key] = LazyListState(it[0].coerceAtLeast(0), it[1].coerceAtLeast(0))
                    }
                } }
            }
        })
    }
}
