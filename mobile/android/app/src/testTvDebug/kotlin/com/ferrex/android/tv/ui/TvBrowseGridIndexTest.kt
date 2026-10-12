package com.ferrex.android.tv.ui

import com.ferrex.android.core.browse.BrowseMediaType
import com.ferrex.android.core.browse.BrowseSourceSurface
import com.ferrex.android.core.browse.BrowseViewMode
import com.ferrex.android.core.browse.LibraryMediaCard
import com.ferrex.android.core.browse.MediaRouteArgs
import org.junit.Assert.*
import org.junit.Test

class TvBrowseGridIndexTest {
    @Test fun duplicateTypedPlayRestoresItsOwnDetailsWhenModeOrAdmissionChanges() {
        val movie = card("same-id", BrowseMediaType.Movie)
        val series = card("same-id", BrowseMediaType.Series)
        val index = TvBrowseGridIndex(listOf(movie, series, movie))
        val duplicate = "${movie.stableKey}#2"

        assertEquals(2, index.indexForAction("$duplicate:play"))
        assertEquals(1, index.indexForAction(series.stableKey))
        assertEquals("$duplicate:play", index.focusTarget("$duplicate:play", BrowseViewMode.Wide) { true })
        assertEquals(duplicate, index.focusTarget("$duplicate:play", BrowseViewMode.Wide) { false })
        assertEquals(duplicate, index.focusTarget("$duplicate:play", BrowseViewMode.Posters) { error("Posters must not consult playback") })
        assertEquals(3, index.items.map { it.second.focusKey }.toSet().size)
    }

    @Test fun lateFocusLookupDoesNotEvaluatePlaybackForTheCatalog() {
        val cards = (0 until 10_000).map { card("movie-$it") }
        val index = TvBrowseGridIndex(cards)
        val target = "${cards.last().stableKey}:play"
        val evaluated = mutableListOf<String>()

        assertEquals(target, index.focusTarget(target, BrowseViewMode.Wide) { evaluated += it.stableKey; true })
        assertEquals(listOf(cards.last().stableKey), evaluated)
        assertEquals(9_999, index.indexForAction(target))
    }

    @Test fun removedTargetFallsToAnAvailableFirstCardAndEmptyHasNoTarget() {
        val first = card("first")
        val index = TvBrowseGridIndex(listOf(first))
        assertEquals(first.stableKey, index.focusTarget("movie:removed:play", BrowseViewMode.Wide) { false })
        assertNull(TvBrowseGridIndex(emptyList()).focusTarget(null, BrowseViewMode.Wide) { error("No card is available") })
    }

    private fun card(id: String, type: BrowseMediaType = BrowseMediaType.Movie) = LibraryMediaCard(
        stableKey = "${type.routeValue}:$id",
        title = id,
        subtitle = "",
        libraryName = "Movies",
        route = MediaRouteArgs(type, id, "library", BrowseSourceSurface.LibraryGrid),
        imageKey = null,
        publicFallbackPath = null,
        releaseDate = null,
    )
}
