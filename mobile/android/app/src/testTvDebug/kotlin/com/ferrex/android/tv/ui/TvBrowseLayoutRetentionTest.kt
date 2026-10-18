package com.ferrex.android.tv.ui

import android.app.Application
import com.ferrex.android.core.browse.*
import com.ferrex.android.core.tvfocus.TvGridFocusPolicy
import com.ferrex.android.tv.ui.foundation.TvBrowseLayoutRetention
import com.ferrex.android.tv.ui.foundation.TvBrowseQuery
import org.junit.Assert.*
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config

@RunWith(RobolectricTestRunner::class)
@Config(manifest = Config.NONE, application = Application::class, sdk = [28])
class TvBrowseLayoutRetentionTest {
    private val cards = (0 until 100).map { id -> LibraryMediaCard("movie:$id", "$id", "", "Movies",
        MediaRouteArgs(BrowseMediaType.Movie, "$id", "library", BrowseSourceSurface.LibraryGrid), null, null, null) }
    private val index = TvBrowseGridIndex(cards)
    private fun query(library: String) = TvBrowseQuery("Movies", library, "TitleAsc", "All")

    @Test fun firstAppliedQueryEntersAtItsOpenerWithoutChangingOtherQueryHistory() {
        val retained = TvBrowseLayoutRetention()
        val ascending = query("A")
        val previous = retained.layout(ascending, BrowseViewMode.Posters, index)
        previous.focus.record(TvGridFocusPolicy.SURFACE_CARDS, cards[80].stableKey)
        val descending = ascending.copy(sort = "TitleDesc")

        // Apply acknowledges the new query before its first toolbar composition/entry.
        retained.restoreOpener(descending, BrowseViewMode.Posters, index)
        val applied = retained.layout(descending, BrowseViewMode.Posters, index)
        val entry = applied.focus.beginEntry()
        assertEquals("sort-filter", entry.history.lastTarget(applied.focus.screen)?.item)
        assertEquals(TvGridFocusPolicy.SURFACE_TOP_CONTROLS, entry.history.lastTarget(applied.focus.screen)?.surface)
        assertEquals(cards[80].stableKey, previous.focus.state.lastTarget(previous.focus.screen)?.item)
        val unrelated = retained.layout(query("B"), BrowseViewMode.Posters, index)
        assertNull(unrelated.focus.state.lastTarget(unrelated.focus.screen))
    }

    @Test fun choiceInAnotherQueryAppliesOnReturnWithoutDiscardingEitherLayoutPair() {
        val retained = TvBrowseLayoutRetention()
        val a = query("A"); val b = query("B")
        val aPosters = retained.layout(a, BrowseViewMode.Posters, index)
        aPosters.focus.record(TvGridFocusPolicy.SURFACE_CARDS, cards[80].stableKey)
        val bPosters = retained.layout(b, BrowseViewMode.Posters, index)
        retained.select(b, BrowseViewMode.Posters, BrowseViewMode.Wide, index, 2)
        assertEquals(BrowseViewMode.Wide, retained.mode(BrowseViewMode.Posters, 1))
        val aWide = retained.layout(a, retained.mode(BrowseViewMode.Wide, 2), index)
        assertEquals(80, aWide.grid.firstVisibleItemIndex)
        assertEquals(0, aWide.grid.firstVisibleItemScrollOffset)
        aWide.focus.record(TvGridFocusPolicy.SURFACE_CARDS, "${cards[25].stableKey}:play")
        retained.select(a, BrowseViewMode.Wide, BrowseViewMode.Posters, index, 3)
        assertSame(aPosters, retained.layout(a, BrowseViewMode.Posters, index))
        assertEquals(cards[80].stableKey, aPosters.focus.state.rememberedTarget(aPosters.focus.screen, TvGridFocusPolicy.SURFACE_CARDS)?.item)
        assertEquals(BrowseViewMode.Posters, retained.mode(BrowseViewMode.Wide, 2))
        assertSame(bPosters, retained.layout(b, retained.mode(BrowseViewMode.Posters, 3), index))
        assertSame(aWide, retained.layout(a, BrowseViewMode.Wide, index))
        assertEquals("${cards[25].stableKey}:play", aWide.focus.state.rememberedTarget(aWide.focus.screen, TvGridFocusPolicy.SURFACE_CARDS)?.item)
    }

    @Test fun pendingChoiceBridgesOldReadButCannotOverrideANewerGlobalPreference() {
        val retained = TvBrowseLayoutRetention()
        retained.select(query("A"), BrowseViewMode.Posters, BrowseViewMode.Wide, index, 12)
        assertEquals(BrowseViewMode.Wide, retained.mode(BrowseViewMode.Posters, 11))
        assertEquals(BrowseViewMode.Wide, retained.mode(BrowseViewMode.Wide, 12))
        assertEquals(BrowseViewMode.Posters, retained.mode(BrowseViewMode.Posters, 13))
        assertEquals(BrowseViewMode.Posters, TvBrowseLayoutRetention().mode(BrowseViewMode.Posters, 13))
    }

    @Test fun lruEvictsQueryPairsWithoutTurningTheirHistoryIntoAGlobalChoice() {
        val retained = TvBrowseLayoutRetention(2)
        val a = query("A"); val b = query("B"); val c = query("C")
        val aPair = retained.layout(a, BrowseViewMode.Posters, index)
        val bPair = retained.layout(b, BrowseViewMode.Posters, index)
        retained.layout(a, BrowseViewMode.Posters, index)
        retained.layout(c, BrowseViewMode.Wide, index)
        assertSame(aPair, retained.layout(a, BrowseViewMode.Posters, index))
        val replacement = retained.layout(b, BrowseViewMode.Posters, index)
        assertNotSame(bPair, replacement)
        assertNotEquals(bPair.focus.screen, replacement.focus.screen)
        assertEquals(BrowseViewMode.Wide, retained.mode(BrowseViewMode.Wide, 20))
    }
}
