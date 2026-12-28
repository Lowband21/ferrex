package com.ferrex.android.ui.player

import com.ferrex.android.core.browse.BrowseMediaType
import com.ferrex.android.core.detail.StoryReturnPoint
import com.ferrex.android.core.playback.PlaybackRouteContract
import org.junit.Assert.*
import org.junit.Test

class StoryReturnTicketTest {
    private val old = PlaybackRouteContract("file3", "episode3", BrowseMediaType.Episode, 1160.125, false, "series")
    private val selected = old.copy(targetMediaId = "file2", logicalMediaId = "episode2", startPositionSeconds = 250.0)
    private fun ticket() = StoryReturnTicket(13, selected, StoryReturnPoint(old, "S2 E3", 1_160_125))

    @Test fun theFullOriginalPositionIsAvailableThroughoutOneViewing() {
        val item = ticket()
        assertTrue(item.current(13, selected, true))
        assertFalse(item.request())
        item.ready()
        assertEquals("S2 E3 · 19:20", item.position)
        assertEquals(1160.125, requireNotNull(item.previous.route.startPositionSeconds), .0001)
        item.ready()
        assertTrue(item.current(13, selected, true))
        assertTrue(item.request())
        assertFalse(item.request())
    }

    @Test fun revokedAccessAnotherLaunchAndAnotherTitleCannotReuseTheOfferEvenDuringAdmission() {
        val item = ticket()
        item.ready()
        assertTrue(item.request())
        assertFalse(item.request())
        assertTrue(item.current(13, selected, true))
        assertFalse(item.current(13, selected, false))
        assertFalse(item.current(14, selected, true))
        assertFalse(item.current(13, old, true))
        assertFalse(item.current(13, null, true))
        item.retry()
        assertTrue(item.failed)
        assertFalse(item.pending)
        assertTrue(item.current(13, selected, true))
        assertTrue(item.request())
        assertFalse(item.request())
    }

    @Test fun aMovieNamesOnlyItsOldTime() {
        val movie = old.copy(mediaType = BrowseMediaType.Movie)
        val item = StoryReturnTicket(1, movie.copy(startOver = true), StoryReturnPoint(movie, null, 1_160_125))
        assertEquals("19:20", item.position)
    }
}
