package com.ferrex.android.ui.player.cut

import com.ferrex.android.core.browse.BrowseMediaType
import com.ferrex.android.core.playback.PlaybackRouteContract
import com.ferrex.android.core.playback.cut.ChosenTracks
import com.ferrex.android.core.playback.cut.CutEnding
import com.ferrex.android.core.playback.cut.EndedTitle
import com.ferrex.android.core.playback.cut.EpisodePlace
import com.ferrex.android.core.playback.cut.Following
import org.junit.Assert.assertEquals
import org.junit.Test

/** The screen names an episode that nobody has seen by its number alone, and says no more than it knows. */
class CutWordsTest {
    private fun route(file: String) = PlaybackRouteContract(file, file, BrowseMediaType.Episode, 0.0, true, "source")
    private fun words(place: EpisodePlace?, following: Following, title: String = "The Crossing", series: String? = "Signal Grove") =
        CutWords(CutEnding(1, route("ended"), EndedTitle(title, series, place, following), 1_440_000, emptyList(), ChosenTracks(null, null), sameLogin = { true }))

    private fun next(season: Int, episode: Int, waits: Boolean = false, gap: IntRange? = null, shared: IntRange? = null) =
        Following.Episode(route("next"), EpisodePlace(season, episode), waits, gap, shared)

    @Test fun theNextEpisodeIsANumber() {
        val same = words(EpisodePlace(1, 3), next(1, 4))
        assertEquals(listOf("Episode 4", "Play episode 4", "Resume episode 4", "Opening episode 4…", "Pause episode 4 here", "Signal Grove", "Back to episode 3’s ending"),
            listOf(same.card, same.playNumber, same.resume, same.opening, same.pause, same.beforePlaying, same.back))
        val season = words(EpisodePlace(1, 8), next(2, 1))
        assertEquals(listOf("Season 2 · Episode 1", "Play S2 E1", "Next season", "Back to S1 E8’s ending"),
            listOf(season.card, season.playNumber, season.beforePlaying, season.back))
    }

    @Test fun aSpecialIsNoSeason() {
        val into = words(EpisodePlace(1, 3), next(0, 2))
        assertEquals(listOf("Special 2", "Play special 2", "Signal Grove"), listOf(into.card, into.playNumber, into.beforePlaying))
        val from = words(EpisodePlace(0, 2), next(1, 4))
        assertEquals(listOf("Season 1 · Episode 4", "Signal Grove", "Back to special 2’s ending"), listOf(from.card, from.beforePlaying, from.back))
        assertEquals("Signal Grove · Special 2", words(EpisodePlace(0, 2), Following.Last(certain = false)).context)
    }

    @Test fun anOrderThatPausesSaysWhy() {
        val at = EpisodePlace(1, 4)
        assertEquals("Episode 5 isn’t here", words(at, next(1, 6, waits = true, gap = 5..5)).beforePlaying)
        assertEquals("Episodes 5–7 aren’t here", words(at, next(1, 8, waits = true, gap = 5..7)).beforePlaying)
        assertEquals("Episode 5 was in the same file", words(at, next(1, 6, shared = 5..5)).beforePlaying)
        assertEquals("Episodes 5–6 were in the same file", words(at, next(1, 7, waits = true, shared = 5..6)).beforePlaying)
        assertEquals("This order pauses here", words(at, next(1, 5, waits = true)).beforePlaying)
    }

    @Test fun onlyWhatIsKnownIsSaid() {
        val at = EpisodePlace(1, 8)
        assertEquals("Signal Grove · S1 E8 · Series finale", words(at, Following.Last(finale = true)).context)
        assertEquals("Signal Grove · S1 E8 · Caught up", words(at, Following.Last()).context)
        assertEquals("Signal Grove · S1 E8", words(at, Following.Last(certain = false)).context)
        assertEquals("", words(at, Following.Last(certain = false)).lookup(running = false))
        val lost = words(null, Following.Unknown, title = "", series = null)
        assertEquals(listOf("", "Finished.", "Opening…", "Couldn’t load the next episode", "Checking for the next episode…"),
            listOf(lost.context, lost.finished, lost.opening, lost.lookup(running = false), lost.lookup(running = true)))
    }
}
