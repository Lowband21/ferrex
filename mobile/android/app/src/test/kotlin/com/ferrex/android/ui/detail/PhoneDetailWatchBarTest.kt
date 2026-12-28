package com.ferrex.android.ui.detail

import android.app.Application
import androidx.compose.material3.LocalContentColor
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import com.ferrex.android.core.auth.AuthenticatedConnectionUi
import com.ferrex.android.core.detail.DetailLoadResult
import com.ferrex.android.core.detail.SampleDetails
import com.ferrex.android.core.playback.PlaybackRouteContract
import com.ferrex.android.core.watch.BulkWatchScope
import com.ferrex.android.ui.RenderedScreen
import com.ferrex.android.ui.theme.FerrexTheme
import com.ferrex.android.ui.theme.ModernBrowseTheme
import com.ferrex.android.ui.watch.BulkWatchActions
import com.ferrex.android.ui.watch.LocalBulkWatchActions
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode
import org.robolectric.annotation.LooperMode

/** The production phone page's watch controls, tapped. */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [28], application = Application::class, qualifiers = "w360dp-h780dp-xxhdpi")
@GraphicsMode(GraphicsMode.Mode.NATIVE)
@LooperMode(LooperMode.Mode.PAUSED)
class PhoneDetailWatchBarTest {
    private val sample = SampleDetails()
    private var saves = 0
    private var connections: (() -> Unit)? = null
    private var offerStory = false
    private var places: StoryPlaceHost? = null
    private var fresh = false
    private val catchUp = mutableListOf<PlaybackRouteContract>()
    private val played = mutableListOf<PlaybackRouteContract>()
    private val marked = mutableListOf<Pair<BulkWatchScope, Boolean>>()

    private fun visit(result: DetailLoadResult, steps: RenderedScreen.() -> Unit) =
        RenderedScreen(1080, 2340, television = false) { Page(result) }.use(steps)

    @Test(timeout = 120_000) fun theBarePosterOpensConnectionsWithoutPlayingOrSaving() {
        var visits = 0
        connections = { visits++ }
        visit(sample.movie()) {
            picture("design-phone-detail")
            assertNull(says("phone-detail-connections"))
            tap("phone-detail-connection-art")
            assertEquals(1, visits)
            assertStarts("Resume · 42:00", says("phone-detail-playback"))
            assertTrue(played.isEmpty())
            assertEquals(0, saves)
        }
    }

    /** A series and the season shown under it have the same controls in the same places, each acting on its own. */
    @Test(timeout = 120_000) fun aSeriesAndItsSeasonHaveTheSameBar() = visit(sample.series()) {
        picture("phone-series")
        for (row in listOf("phone-detail", "phone-season")) {
            assertStarts("Resume S2 E3 · 18:24", says("$row-playback"))
            assertFalse("a narrow phone names what it plays in full", cut("$row-playback"))
            assertNotNull("everything else waits in one menu", says("$row-more"))
        }
        assertStarts("Mark series watched", says("phone-detail-watch"))
        assertStarts("Mark season watched", says("phone-season-watch"))
        tap("phone-season-watch"); tap("phone-detail-watch")
        assertEquals(listOf(BulkWatchScope.Season(sample.season(2)), BulkWatchScope.Series(SampleDetails.SERIES)).map { it to true }, marked)
        tap("phone-season-playback"); tap("phone-detail-playback")
        assertEquals(List(2) { sample.episodeId(2, 3) }, played.map { it.logicalMediaId })
    }

    /** A movie's bar plays and saves in one tap; an episode, which is not saved on its own, offers no Save. */
    @Test(timeout = 120_000) fun saveIsOnlyWhereSomethingCanBeSaved() {
        visit(sample.movie()) {
            picture("phone-movie")
            assertStarts("Resume · 42:00", says("phone-detail-playback"))
            tap("detail-save")
            assertEquals(1, saves)
        }
        visit(sample.episodePage()) {
            picture("phone-episode")
            assertStarts("Resume S2 E3 · 18:24", says("phone-detail-playback"))
            assertNull(says("detail-save"))
        }
    }

    @Test(timeout = 120_000) fun aLaterEpisodeCanStartColdButTheSeriesNeverAssumesPastViewing() {
        offerStory = true
        fresh = true
        visit(sample.series()) { assertNull(says("phone-detail-catch-up")) }
        visit(sample.episodePage()) {
            tap("phone-detail-catch-up")
            assertEquals(sample.episodeId(2, 3), catchUp.single().logicalMediaId)
            assertTrue(catchUp.single().startOver)
            assertTrue(played.isEmpty())
            assertTrue(marked.isEmpty())
        }
    }

    @Test(timeout = 120_000) fun findMyPlaceOnlyReadsOnTapAndAFailedReadLeavesResumeAlone() {
        val page = sample.movie()
        val movie = page.copy(detail = page.detail.copy(fileId = "10000000-0000-4000-8000-000000000001"))
        visit(movie) { assertNull(says("phone-detail-find-place")) }
        var reads = 0
        places = StoryPlaceHost("visit", null, { reads++; null }, { true }, { route, _ -> played += route })
        offerStory = true
        visit(movie) {
            assertEquals(0, reads)
            assertStarts("Resume · 42:00", says("phone-detail-playback"))
            assertStarts("Catch me up", says("phone-detail-catch-up"))
            assertEquals("Find my place", says("phone-detail-find-place"))
            assertFalse(cut("phone-detail-find-place"))
            tap("phone-detail-find-place")
            assertEquals("Try again", says("place:primary"))
            assertTrue(visible("Preview unavailable"))
            tap("place:cancel")
            assertEquals(1, reads)
            assertStarts("Resume · 42:00", says("phone-detail-playback"))
            assertTrue(played.isEmpty())
            assertTrue(catchUp.isEmpty())
            assertTrue(marked.isEmpty())
        }
    }

    @Test(timeout = 120_000) fun catchUpIsSeparateFromPlayAndUsesTheDisplayedResumeContract() {
        offerStory = true
        var visits = 0
        connections = { visits++ }
        val titles = listOf(sample.movie(), sample.series(), sample.episodePage())
        for ((index, result) in titles.withIndex()) {
            visit(result) {
                assertStarts("Catch me up", says("phone-detail-catch-up"))
                tap("phone-detail-connection-art")
                assertEquals(index + 1, visits)
                assertEquals(index, catchUp.size)
                assertEquals(index, played.size)
                tap("phone-detail-catch-up")
                assertEquals(index + 1, catchUp.size)
                assertEquals(index, played.size)
                tap("phone-detail-playback")
                assertEquals(played.last(), catchUp.last())
                assertEquals(index + 1, visits)
            }
        }
        assertEquals(listOf(SampleDetails.MOVIE, sample.episodeId(2, 3), sample.episodeId(2, 3)),
            catchUp.map { it.logicalMediaId })
        assertTrue(marked.isEmpty())
    }

    private fun assertStarts(expected: String, actual: String?) = assertTrue("expected $expected, not $actual", actual?.startsWith(expected) == true)

    @Composable
    private fun Page(result: DetailLoadResult) = FerrexTheme {
        // The app's own surface colours its text; here the page stands alone.
        CompositionLocalProvider(LocalContentColor provides ModernBrowseTheme.Text, LocalBulkWatchActions provides BulkWatchActions(null, true) { scope, watched -> marked += scope to watched }) {
            PhoneDetailScreen(
                detailResult = result, watchState = if (fresh) com.ferrex.android.core.watch.WatchRepositoryState() else sample.watching(),
                imageResolutions = sample.art, imageLoaderAvailable = true,
                imageLoader = sample.loader, scope = sample.scope, preparedPlaybackContract = null,
                connectionStatus = AuthenticatedConnectionUi(true, false, false, "", "", "Retry", false, true, null), actionNotice = null,
                onBack = {}, onRetryConnection = {}, onRetryCacheSync = {}, onClearSelectedCache = {}, onClearAllCache = {}, onChangeServer = {},
                onResetConnection = {}, onRetryWatch = {}, onRetryEpisodes = {}, onClearProgress = {}, onMarkMovieWatched = { _, _ -> },
                onMarkEpisodeWatched = { _, _ -> }, onMarkSeriesWatched = { _, _ -> }, onPlaybackContract = { played += it },
                onCatchUp = if (offerStory) ({ catchUp += it }) else null,
                placeHost = places,
                onSave = if (result is DetailLoadResult.Episode) null else ({ saves++; Unit }), callerLabel = "library",
                onConnections = connections,
            )
        }
    }
}
