package com.ferrex.android.tv.ui.foundation

import androidx.compose.foundation.lazy.grid.LazyGridState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import com.ferrex.android.core.browse.BrowseViewMode
import com.ferrex.android.core.tvfocus.TvFocusKey
import com.ferrex.android.core.tvfocus.TvGridFocusPolicy
import com.ferrex.android.tv.ui.TvBrowseGridIndex

/** Actual displayed controls, not a pending requested sort/filter or another tab's library. */
internal data class TvBrowseQuery(val tab: String, val library: String?, val sort: String, val filter: String)
internal data class TvBrowseLayoutState(val focus: TvFocusRestorer, val grid: LazyGridState)

/** Transient root-lifetime state; its owner replaces the entire instance on authority changes. */
internal class TvBrowseLayoutRetention(private val maxQueries: Int = 16) {
    private class Visit(val id: Long) {
        var lastLayout: BrowseViewMode? = null // Anchor source only; never a query-specific choice.
        val layouts = mutableMapOf<BrowseViewMode, TvBrowseLayoutState>()
    }
    private data class Intent(val mode: BrowseViewMode, val revision: Long?)
    private val visits = LinkedHashMap<TvBrowseQuery, Visit>(maxQueries + 1, .75f, true)
    private var nextVisit = 0L
    private var pending by mutableStateOf<Intent?>(null)
    init { require(maxQueries > 0) }

    private fun visit(query: TvBrowseQuery): Visit {
        val value = visits.getOrPut(query) { Visit(++nextVisit) }
        while (visits.size > maxQueries) visits.remove(visits.keys.first())
        return value
    }

    fun mode(fallback: BrowseViewMode, preferenceRevision: Long? = null): BrowseViewMode {
        val intent = pending ?: return fallback
        // One Browse choice across all queries; a collected newer preference supersedes pending intent.
        return if (intent.revision == null || preferenceRevision == null || preferenceRevision < intent.revision)
            intent.mode else fallback
    }

    fun layout(query: TvBrowseQuery, mode: BrowseViewMode, index: TvBrowseGridIndex): TvBrowseLayoutState {
        val visit = visit(query)
        val retained = visit.layouts.getOrPut(mode) {
            val previous = visit.lastLayout?.let(visit.layouts::get)
            val screen = "${TvGridFocusPolicy.SCREEN_GRID}:${visit.id}:${mode.name}"
            if (previous == null) return@getOrPut TvBrowseLayoutState(TvFocusRestorer(screen), LazyGridState())
            val remembered = previous.focus.state.rememberedTarget(previous.focus.screen, TvGridFocusPolicy.SURFACE_CARDS)?.item
            val anchor = index.indexForAction(remembered)
                ?: previous.grid.firstVisibleItemIndex.coerceIn(0, (index.items.size - 1).coerceAtLeast(0))
            var seed = previous.focus.state.forScreen(previous.focus.screen, screen)
            if (mode == BrowseViewMode.Posters && remembered?.endsWith(":play") == true) {
                val last = seed.lastTarget(screen)
                seed = seed.record(TvFocusKey(screen, TvGridFocusPolicy.SURFACE_CARDS, remembered.removeSuffix(":play")))
                if (last != null && last.surface != TvGridFocusPolicy.SURFACE_CARDS) seed = seed.record(last)
            }
            // Carry identity into the new geometry; pixels belong only to an already visited mode.
            TvBrowseLayoutState(TvFocusRestorer(screen, seed), LazyGridState(anchor, 0))
        }
        visit.lastLayout = mode
        return retained
    }

    fun select(query: TvBrowseQuery, from: BrowseViewMode, next: BrowseViewMode, index: TvBrowseGridIndex,
        intentRevision: Long? = null) {
        if (next == from) return
        layout(query, from, index)
        val current = layout(query, next, index)
        current.focus.record(TvGridFocusPolicy.SURFACE_TOP_CONTROLS,
            if (next == BrowseViewMode.Wide) "browse-wide" else "browse-posters")
        pending = Intent(next, intentRevision)
    }

    /** A modal close targets its acknowledged query, before that scope's first focus entry. */
    fun restoreOpener(query: TvBrowseQuery, mode: BrowseViewMode, index: TvBrowseGridIndex) {
        val target = layout(query, mode, index).focus
        target.cancelPendingFocusForNavigation()
        target.record(TvGridFocusPolicy.SURFACE_TOP_CONTROLS, "sort-filter")
    }

    companion object {
        fun saver(authority: String) = androidx.compose.runtime.saveable.Saver<TvBrowseLayoutRetention, android.os.Bundle>(save = { retained ->
            android.os.Bundle().apply {
                putString("authority", authority)
                putLong("next", retained.nextVisit)
                retained.visits.entries.forEachIndexed { i, (query, visit) ->
                    putBundle("visit:$i", android.os.Bundle().apply {
                        putStringArray("query", arrayOf(query.tab, query.library, query.sort, query.filter))
                        putLong("id", visit.id); putString("last", visit.lastLayout?.name)
                        visit.layouts.forEach { (mode, layout) ->
                            putBundle(mode.name, android.os.Bundle().apply {
                                putInt("index", layout.grid.firstVisibleItemIndex)
                                putInt("offset", layout.grid.firstVisibleItemScrollOffset)
                                val target = layout.focus.restorationState.lastTarget(layout.focus.screen)
                                putString("surface", target?.surface); putString("item", target?.item)
                            })
                        }
                    })
                }
            }
        }, restore = { saved ->
            if (saved.getString("authority") != authority) null else TvBrowseLayoutRetention().apply {
                nextVisit = saved.getLong("next")
                saved.keySet().filter { it.startsWith("visit:") }.sorted().take(maxQueries).forEach { key ->
                    val bundle = saved.getBundle(key) ?: return@forEach
                    val q = bundle.getStringArray("query")?.takeIf { it.size == 4 } ?: return@forEach
                    val query = TvBrowseQuery(q[0] ?: return@forEach, q[1], q[2] ?: return@forEach, q[3] ?: return@forEach)
                    visits[query] = Visit(bundle.getLong("id")).apply {
                        lastLayout = BrowseViewMode.entries.firstOrNull { it.name == bundle.getString("last") }
                        BrowseViewMode.entries.forEach { mode -> bundle.getBundle(mode.name)?.let { b ->
                            val focus = TvFocusRestorer("${TvGridFocusPolicy.SCREEN_GRID}:$id:${mode.name}")
                            val surface = b.getString("surface"); val item = b.getString("item")
                            if (surface != null && item != null) focus.record(surface, item)
                            layouts[mode] = TvBrowseLayoutState(focus, LazyGridState(b.getInt("index").coerceAtLeast(0), b.getInt("offset").coerceAtLeast(0)))
                        } }
                    }
                }
            }
        })
    }

}
