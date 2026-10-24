package com.ferrex.android.tv.ui

import androidx.compose.runtime.derivedStateOf
import androidx.compose.runtime.snapshots.Snapshot
import com.ferrex.android.core.browse.BrowseMediaType
import com.ferrex.android.core.browse.BrowseSourceSurface
import com.ferrex.android.core.browse.BrowseViewMode
import com.ferrex.android.core.browse.LibraryMediaCard
import com.ferrex.android.core.browse.MediaRouteArgs
import com.ferrex.android.core.tvfocus.TvFocusKey
import com.ferrex.android.core.tvfocus.TvFocusRestoreState
import com.ferrex.android.core.tvfocus.TvGridFocusPolicy
import com.ferrex.android.tv.ui.foundation.TvFocusRestorer
import org.junit.Assert.*
import org.junit.Test

/** Toolbar D-pad down and grid entry restore share one target; the grid reads it only through derived state. */
class TvGridCellFocusTargetTest {
    private val screen = TvGridFocusPolicy.SCREEN_GRID
    private val cards = TvGridFocusPolicy.SURFACE_CARDS
    private val toolbar = TvGridFocusPolicy.SURFACE_TOP_CONTROLS
    private val first = card("first")
    private val second = card("second")
    private val third = card("third")
    private val index = TvBrowseGridIndex(listOf(first, second, third))

    @Test fun withoutRememberedCardEntryIsTheFirstCardAndWidePrefersItsPlay() {
        val none = TvFocusRestoreState().record(TvFocusKey(screen, toolbar, "sort-filter"))
        assertEquals("${first.stableKey}:play", tvBrowseEntryTarget(index, none, screen, BrowseViewMode.Wide) { true })
        assertEquals(first.stableKey, tvBrowseEntryTarget(index, none, screen, BrowseViewMode.Wide) { false })
        assertEquals(first.stableKey, tvBrowseEntryTarget(index, none, screen, BrowseViewMode.Posters) { error("Posters never play") })
        assertNull(tvBrowseEntryTarget(TvBrowseGridIndex(emptyList()), none, screen, BrowseViewMode.Wide) { true })
    }

    @Test fun lastFocusedCardActionIsKeptAcrossToolbarVisits() {
        val details = TvFocusRestoreState().record(TvFocusKey(screen, cards, second.stableKey))
            .record(TvFocusKey(screen, toolbar, "library"))
        assertEquals(second.stableKey, tvBrowseEntryTarget(index, details, screen, BrowseViewMode.Wide) { true })
        val play = details.record(TvFocusKey(screen, cards, "${third.stableKey}:play")).record(TvFocusKey(screen, toolbar, "library"))
        assertEquals("${third.stableKey}:play", tvBrowseEntryTarget(index, play, screen, BrowseViewMode.Wide) { true })
        assertEquals(third.stableKey, tvBrowseEntryTarget(index, play, screen, BrowseViewMode.Posters) { true })
        // Another screen's history never leaks into this grid's entry.
        val foreign = TvFocusRestoreState().record(TvFocusKey("collection:other", cards, third.stableKey))
        assertEquals(first.stableKey, tvBrowseEntryTarget(index, foreign, screen, BrowseViewMode.Posters) { false })
    }

    @Test fun derivedEntryTargetHoldsCapturedHistoryWhilePendingThenFollowsFocus() {
        val restorer = TvFocusRestorer(screen, TvFocusRestoreState().record(TvFocusKey(screen, cards, "${second.stableKey}:play")))
        val target = derivedStateOf {
            tvBrowseEntryTarget(index, restorer.restorationState, restorer.screen, BrowseViewMode.Wide) { true }
        }
        assertEquals("${second.stableKey}:play", target.value)
        Snapshot.withMutableSnapshot {
            restorer.beginEntry()
            // Automatic focus on another cell cannot replace the pending entry's captured target.
            restorer.record(cards, third.stableKey)
        }
        assertTrue(restorer.gridRestorationPending)
        assertEquals("${second.stableKey}:play", target.value)
        Snapshot.withMutableSnapshot { restorer.cancelPendingEntry() }
        assertEquals(third.stableKey, target.value)
    }

    @Test fun derivedReadsObserveEntryBeginAndEndWithoutAnyHistoryChange() {
        val restorer = TvFocusRestorer(screen)
        val pending = derivedStateOf { restorer.gridRestorationPending }
        val entry = derivedStateOf { restorer.currentFocusEntry }
        assertFalse(pending.value)
        assertNull(entry.value)
        val owner = Snapshot.withMutableSnapshot { restorer.beginEntry() }
        assertTrue(pending.value)
        assertSame(owner, entry.value)
        Snapshot.withMutableSnapshot { restorer.endEntry(owner) }
        assertFalse(pending.value)
        assertNull(entry.value)
    }

    private fun card(id: String) = LibraryMediaCard(
        stableKey = "movie:$id",
        title = id,
        subtitle = "",
        libraryName = "Movies",
        route = MediaRouteArgs(BrowseMediaType.Movie, id, "library", BrowseSourceSurface.LibraryGrid),
        imageKey = null,
        publicFallbackPath = null,
        releaseDate = null,
    )
}
