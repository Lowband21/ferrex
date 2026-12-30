package com.ferrex.android.core.playback

import com.ferrex.android.core.browse.BrowseMediaType
import com.ferrex.android.core.detail.DetailImageSet
import com.ferrex.android.core.detail.EpisodeDetail
import com.ferrex.android.core.detail.EpisodesAvailability
import com.ferrex.android.core.detail.SeasonDetail
import com.ferrex.android.core.detail.SeriesBundleDetail
import com.ferrex.android.core.detail.SeriesDetail
import com.ferrex.android.core.library.LibraryFreshness
import com.ferrex.android.core.library.RetryClassification
import com.ferrex.android.core.playback.cut.EndedTitle
import com.ferrex.android.core.playback.cut.EpisodePlace
import com.ferrex.android.core.playback.cut.Following
import com.ferrex.android.core.playback.cut.gapBetween
import com.ferrex.presentation.core.QueueFacts
import com.ferrex.presentation.core.QueueItem
import com.ferrex.presentation.core.QueueSource
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Test

/** "Caught up" and "Series finale" are only said where nobody can be wrong about them. */
class SeriesEndTest {
    private val fresh = LibraryFreshness.Fresh(itemCount = 2, syncedAtMillis = 0)
    private fun episode(season: Int, number: Int) = EpisodeDetail("s$season-e$number", "library", "series", season, number, "Episode $number",
        null, null, null, null, "file", null, DetailImageSet())
    private fun series(status: String? = "Returning Series", inProduction: Boolean = true, available: Int? = 3, seasons: Int = 2, ofTheLast: Int = 1,
        episodes: List<EpisodeDetail> = listOf(episode(1, 1), episode(1, 2), episode(2, 1)),
        availability: EpisodesAvailability = EpisodesAvailability.Available(3)) = SeriesBundleDetail(
        SeriesDetail("series", "library", "Signal Grove", null, null, null, null, available, seasons, null, null, null, null, emptyList(), null,
            status, inProduction, null, DetailImageSet()),
        listOf(SeasonDetail("one", 1, "Season 1", null, null, 2, null, DetailImageSet()), SeasonDetail("two", 2, "Season 2", null, null, ofTheLast, null, DetailImageSet())),
        episodes.groupBy { it.seasonNumber }, availability)

    @Test fun aListIsOnlyTheWholeListWhenTheServerCountsTheSame() {
        val last = episode(2, 1)
        assertEquals(Following.Last(), series().lastAfter(last, ownOrder = false, fresh))
        // The server counts one more, or does not count. Asking it again would bring the same list.
        val ended = series("Ended", inProduction = false, available = 4)
        assertEquals(Following.Last(certain = false), ended.lastAfter(last, ownOrder = false, fresh))
        assertEquals(Following.Last(certain = false), series(available = null).lastAfter(last, ownOrder = false, fresh))
        assertNull(series(availability = EpisodesAvailability.Unavailable("Not here yet")).lastAfter(last, ownOrder = false, fresh))
        // A copy from another day.
        assertNull(series().lastAfter(last, ownOrder = false, LibraryFreshness.Syncing))
        assertNull(series().lastAfter(last, ownOrder = false, LibraryFreshness.Empty))
        // The server was asked, and one series could not be loaded: another one, or this one.
        fun without(id: String) = LibraryFreshness.SeriesCacheIncomplete("One is missing", 4, 5, listOf(id), 4, RetryClassification.Retryable)
        assertEquals(Following.Last(), series().lastAfter(last, ownOrder = false, without("another")))
        assertNull(series().lastAfter(last, ownOrder = false, without("series")))
        // This order came from the server just now, with the ticket.
        assertEquals(Following.Last(), series(available = null).lastAfter(last, ownOrder = true, LibraryFreshness.Empty))
    }

    @Test fun aFinaleIsTheLastEpisodeOfTheLastSeasonOfASeriesThatIsOver() {
        val last = episode(2, 1)
        assertEquals(Following.Last(finale = true), series("Ended", inProduction = false).lastAfter(last, ownOrder = false, fresh))
        assertEquals(Following.Last(finale = true), series("Canceled", inProduction = false).lastAfter(last, ownOrder = false, fresh))
        assertEquals(Following.Last(), series("Ended", inProduction = true).lastAfter(last, ownOrder = false, fresh))
        // There was a third season, or more of this one, and neither is here.
        assertEquals(Following.Last(), series("Ended", inProduction = false, seasons = 3).lastAfter(last, ownOrder = false, fresh))
        assertEquals(Following.Last(), series("Ended", inProduction = false, ofTheLast = 8).lastAfter(last, ownOrder = false, fresh))
    }

    /** The list lacks an episode, so it is none. What is known of the one that ended still is. */
    @Test fun anEpisodeWithoutItsListKeepsItsNameAndNumber() {
        val alone = PlaybackQueueSnapshot(QueueFacts(QueueSource.ONE_OFF, "The Crossing", "it", 1u, null, null, false, upNext = null, channelNextTurn = false),
            listOf(QueueItem("it", "it", "The Crossing", "", null, null, 0uL, false, false, true)),
            places = mapOf("it" to EpisodePlace(1, 3)), series = "Signal Grove")
        assertEquals(EndedTitle("The Crossing", "Signal Grove", EpisodePlace(1, 3), Following.Unknown),
            alone.endOf(PlaybackRouteContract("file", "it", BrowseMediaType.Episode, 0.0, false, "source"), order = null))
    }

    @Test fun anEndNeitherInventsATitleNorANextEpisode() {
        fun end(type: BrowseMediaType, named: Boolean) = PlaybackQueueSnapshot(
            QueueFacts(QueueSource.ONE_OFF, "Now Playing", "it", 1u, null, null, false, upNext = null, channelNextTurn = false),
            listOf(QueueItem("it", "it", "Now Playing", "", null, null, 0uL, false, false, true)), named = named)
            .endOf(PlaybackRouteContract("file", "it", type, 0.0, false, "source"), order = null)
        assertEquals(EndedTitle("", following = Following.Unknown), end(BrowseMediaType.Episode, named = false))
        assertEquals(EndedTitle("", following = Following.Nothing), end(BrowseMediaType.Movie, named = false))
        // A film can have that name.
        assertEquals(EndedTitle("Now Playing", following = Following.Nothing), end(BrowseMediaType.Movie, named = true))
    }

    @Test fun aGapIsOnlyOneWithinASeason() {
        assertEquals(5..5, gapBetween(EpisodePlace(1, 4), EpisodePlace(1, 6)))
        assertEquals(5..7, gapBetween(EpisodePlace(1, 4), EpisodePlace(1, 8)))
        assertNull(gapBetween(EpisodePlace(1, 4), EpisodePlace(1, 5)))
        assertNull(gapBetween(EpisodePlace(1, 4), EpisodePlace(1, 2)))
        assertNull(gapBetween(EpisodePlace(1, 4), EpisodePlace(2, 6)))
        assertNull(gapBetween(EpisodePlace(0, 1), EpisodePlace(0, 3)))
        assertNull(gapBetween(null, EpisodePlace(1, 3)))
        // This order only has it in another place.
        assertNull(gapBetween(EpisodePlace(1, 1), EpisodePlace(1, 3), listOf(EpisodePlace(1, 1), EpisodePlace(1, 3), EpisodePlace(1, 2))))
        assertEquals(2..2, gapBetween(EpisodePlace(1, 1), EpisodePlace(1, 3), listOf(EpisodePlace(1, 1), EpisodePlace(1, 3), EpisodePlace(2, 2))))
    }

    /** A list that was right on Sunday knows nothing of what came on Tuesday. */
    @Test fun aListIsOnlyProofForAWhile() {
        val hour = 3_600_000L
        fun end(confirmedAt: Long?, checked: Boolean = false) = PlaybackQueueSnapshot(
            QueueFacts(QueueSource.SERIES, "Signal Grove", "it", 1u, null, null, false, upNext = null, channelNextTurn = false),
            listOf(QueueItem("it", "it", "The Crossing", "", null, null, 0uL, false, false, true)), last = Following.Last(), confirmedAtMs = confirmedAt)
            .endOf(PlaybackRouteContract("file", "it", BrowseMediaType.Episode, 0.0, false, "source"), order = null, checked, nowMs = 100 * hour)?.following
        assertEquals(Following.Last(), end(99 * hour))
        assertEquals(Following.Unknown, end(97 * hour))
        assertEquals(Following.Unknown, end(101 * hour)) // Somebody has set the clock.
        assertEquals(Following.Last(), end(97 * hour, checked = true))
        assertEquals(Following.Last(), end(null))
    }
}
