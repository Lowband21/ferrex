package com.ferrex.android.qa

import androidx.compose.foundation.lazy.grid.LazyGridState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import com.ferrex.android.core.browse.CollectionLayoutAnchor
import com.ferrex.android.core.browse.CollectionLayoutRetention
import com.ferrex.android.core.browse.CollectionViewMode
import com.ferrex.android.core.collections.CollectionAuthority
import com.ferrex.android.core.tvfocus.TvFocusKey
import com.ferrex.android.core.tvfocus.TvFocusRestoreState
import com.ferrex.android.core.tvfocus.TvGridFocusPolicy
import com.ferrex.android.tv.ui.foundation.TvFocusRestorer

internal data class TvCompactQaCollectionLayout(val focus: TvFocusRestorer, val grid: LazyGridState)

/** Authored one-visit adapter using the shared retention/anchor policies, without a session/controller. */
internal class TvCompactQaCollectionLayouts(
    private val authority: CollectionAuthority,
    private val visit: String,
    initial: CollectionViewMode,
    initialItem: String?,
) {
    private val retained = CollectionLayoutRetention<TvCompactQaCollectionLayout>(authority)
    var mode by mutableStateOf(initial)
        private set
    val current: TvCompactQaCollectionLayout get() = checkNotNull(retained.get(authority, visit, mode))

    init {
        val screen = screen(initial)
        val seed = initialItem?.let { TvFocusRestoreState().record(TvFocusKey(screen, TvGridFocusPolicy.SURFACE_CARDS, it)) }
            ?: TvFocusRestoreState()
        // The viewport deliberately starts at 0; production restoration performs any far scroll.
        check(retained.put(authority, visit, initial, TvCompactQaCollectionLayout(TvFocusRestorer(screen, seed), LazyGridState())))
    }

    fun select(next: CollectionViewMode, occurrenceKeys: List<String>) {
        if (next == mode) return
        val previous = current
        if (retained.get(authority, visit, next) == null) {
            val focused = previous.focus.state.rememberedTarget(previous.focus.screen, TvGridFocusPolicy.SURFACE_CARDS)?.item?.removeSuffix(":play")
            val first = occurrenceKeys.getOrNull(previous.grid.firstVisibleItemIndex)
            val anchor = CollectionLayoutAnchor(focused ?: first, previous.grid.firstVisibleItemIndex, previous.grid.firstVisibleItemScrollOffset)
                .forUnvisitedLayout(occurrenceKeys)
            val nextScreen = screen(next)
            val nextFocus = TvFocusRestorer(nextScreen, previous.focus.state.forScreen(previous.focus.screen, nextScreen))
            check(retained.put(authority, visit, next, TvCompactQaCollectionLayout(nextFocus, LazyGridState(anchor?.index ?: 0, anchor?.offset ?: 0))))
        }
        mode = next
    }

    private fun screen(mode: CollectionViewMode) = "collection:qa-fixture:$visit:${mode.name}"
}
