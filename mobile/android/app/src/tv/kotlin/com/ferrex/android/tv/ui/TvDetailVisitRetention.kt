package com.ferrex.android.tv.ui

import android.os.Bundle
import androidx.compose.foundation.ScrollState
import androidx.compose.foundation.lazy.LazyListState
import androidx.compose.runtime.saveable.Saver
import com.ferrex.android.core.browse.HomeLibraryTab
import com.ferrex.android.core.playback.MediaRoutePersistence
import com.ferrex.android.tv.ui.foundation.TvFocusRestorer

/** Only stable route identities and small viewport anchors cross activity recreation. */
internal class TvDetailVisitRetention {
    val focus = mutableMapOf<String, TvFocusRestorer>()
    val scroll = mutableMapOf<String, ScrollState>()
    val rails = mutableMapOf<String, MutableMap<String, LazyListState>>()

    companion object {
        fun saver(authority: String) = Saver<TvDetailVisitRetention, Bundle>(save = { visits ->
            Bundle().apply {
                putString("authority", authority)
                visits.focus.keys.toList().takeLast(24).forEach { key ->
                    putBundle(key, Bundle().apply {
                        val restorer = visits.focus.getValue(key)
                        val target = restorer.restorationState.lastTarget(restorer.screen)
                        putString("surface", target?.surface); putString("item", target?.item)
                        putInt("scroll", visits.scroll[key]?.value ?: 0)
                        putBundle("rails", Bundle().apply {
                            visits.rails[key]?.entries?.take(24)?.forEach { (rail, state) ->
                                putIntArray(rail, intArrayOf(state.firstVisibleItemIndex, state.firstVisibleItemScrollOffset))
                            }
                        })
                    })
                }
            }
        }, restore = { saved ->
            if (saved.getString("authority") != authority) null else TvDetailVisitRetention().apply {
                saved.keySet().filter { it != "authority" }.forEach { key ->
                    val b = saved.getBundle(key) ?: return@forEach
                    focus[key] = TvFocusRestorer("detail:$key").apply {
                        val surface = b.getString("surface"); val item = b.getString("item")
                        if (!surface.isNullOrBlank() && !item.isNullOrBlank()) record(surface, item)
                    }
                    scroll[key] = ScrollState(b.getInt("scroll").coerceAtLeast(0))
                    rails[key] = mutableMapOf<String, LazyListState>().apply {
                        val r = b.getBundle("rails") ?: Bundle()
                        r.keySet().forEach { rail -> r.getIntArray(rail)?.takeIf { it.size == 2 }?.let {
                            put(rail, LazyListState(it[0].coerceAtLeast(0), it[1].coerceAtLeast(0)))
                        } }
                    }
                }
            }
        })
    }
}

internal fun tvNavigationSaver(authority: String) = Saver<TvHomeNavigationState, Bundle>(
    save = { state -> encodeTvChild(state.current).apply { putString("authority", authority) } },
    restore = { saved -> if (saved.getString("authority") == authority) TvHomeNavigationState(decodeTvChild(saved)) else null },
)

internal fun encodeTvChild(child: TvHomeChild?): Bundle = Bundle().apply {
    putString("kind", when (child) {
        null -> "home"; TvHomeChild.Search -> "search"; TvHomeChild.Account -> "account"
        TvHomeChild.Channels -> "channels"; TvHomeChild.Collections -> "collections"
        is TvHomeChild.Grid -> "grid"; is TvHomeChild.Detail -> "detail"
    })
    if (child is TvHomeChild.Grid) putString("tab", child.tab.name)
    if (child is TvHomeChild.Detail) {
        putString("route", MediaRoutePersistence.encode(child.route)); putString("visit", child.focusScope)
        val target = child.returnTo
        val parent = when (target) {
            is TvReturnTarget.Detail -> target.parent
            is TvReturnTarget.Grid -> TvHomeChild.Grid(target.tab)
            TvReturnTarget.Search -> TvHomeChild.Search
            TvReturnTarget.Collections -> TvHomeChild.Collections
            TvReturnTarget.Channels -> TvHomeChild.Channels
            TvReturnTarget.Home -> null
        }
        putBundle("parent", encodeTvChild(parent))
    }
}

internal fun decodeTvChild(saved: Bundle): TvHomeChild? = when (saved.getString("kind")) {
    "search" -> TvHomeChild.Search; "account" -> TvHomeChild.Account
    "channels" -> TvHomeChild.Channels; "collections" -> TvHomeChild.Collections
    "grid" -> saved.getString("tab")?.let { name -> HomeLibraryTab.entries.firstOrNull { it.name == name } }?.let { TvHomeChild.Grid(it) }
    "detail" -> {
        val route = saved.getString("route")?.let(MediaRoutePersistence::decode)
        val visit = saved.getString("visit")?.takeIf { it.isNotBlank() }
        val parent = saved.getBundle("parent")?.let(::decodeTvChild)
        val target = when (parent) {
            is TvHomeChild.Detail -> TvReturnTarget.Detail(parent)
            is TvHomeChild.Grid -> TvReturnTarget.Grid(parent.tab)
            TvHomeChild.Search -> TvReturnTarget.Search
            TvHomeChild.Collections -> TvReturnTarget.Collections
            TvHomeChild.Channels -> TvReturnTarget.Channels
            else -> TvReturnTarget.Home
        }
        if (route != null && visit != null) TvHomeChild.Detail(route, target, visit) else null
    }
    else -> null
}

internal fun com.ferrex.android.core.detail.DetailLoadResult.tvWithRoute(route: com.ferrex.android.core.browse.MediaRouteArgs): com.ferrex.android.core.detail.DetailLoadResult = when (this) {
    is com.ferrex.android.core.detail.DetailLoadResult.Movie -> copy(route = route)
    is com.ferrex.android.core.detail.DetailLoadResult.Series -> copy(route = route)
    is com.ferrex.android.core.detail.DetailLoadResult.Season -> copy(route = route)
    is com.ferrex.android.core.detail.DetailLoadResult.Episode -> copy(route = route)
    is com.ferrex.android.core.detail.DetailLoadResult.Missing -> copy(route = route)
}
