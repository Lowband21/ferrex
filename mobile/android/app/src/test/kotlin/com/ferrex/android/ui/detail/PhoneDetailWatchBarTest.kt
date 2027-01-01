package com.ferrex.android.ui.detail

import android.app.Application
import androidx.compose.material3.LocalContentColor
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.mutableStateOf
import androidx.compose.ui.semantics.SemanticsActions
import androidx.compose.ui.semantics.SemanticsProperties
import androidx.compose.ui.semantics.getOrNull
import com.ferrex.android.core.api.PlaysFrom
import com.ferrex.android.core.auth.AuthenticatedConnectionUi
import com.ferrex.android.core.detail.DetailLoadResult
import com.ferrex.android.core.detail.SampleDetails
import com.ferrex.android.core.library.LibraryFreshness
import com.ferrex.android.core.library.RetryClassification
import com.ferrex.android.core.playback.PlaybackRouteContract
import com.ferrex.android.core.watch.BulkWatchScope
import com.ferrex.android.core.watch.WatchRepositoryState
import com.ferrex.android.ui.components.FerrexFeedbackHost
import com.ferrex.android.ui.RenderedScreen
import com.ferrex.android.ui.RenderedScreen.Companion.label
import com.ferrex.android.ui.theme.FerrexTheme
import com.ferrex.android.ui.theme.ModernBrowseTheme
import com.ferrex.android.ui.watch.BulkWatchActions
import com.ferrex.android.ui.watch.LocalBulkWatchActions
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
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
    private var watch = sample.watching()
    private val watchLoading = mutableStateOf(false)
    private var following: FollowingCheck? = null
    private val freshness = mutableStateOf<LibraryFreshness?>(null)
    private val connection = mutableStateOf(AuthenticatedConnectionUi(true, false, false, "", "", "Retry", false, true, null))
    private val playsFrom = mutableStateOf<PlaysFrom?>(null)
    private var retries = 0
    private val catchUp = mutableListOf<PlaybackRouteContract>()
    private val played = mutableListOf<PlaybackRouteContract>()
    private val marked = mutableListOf<Pair<BulkWatchScope, Boolean>>()

    private fun visit(result: DetailLoadResult, steps: RenderedScreen.() -> Unit) =
        RenderedScreen(1080, 2340, television = false) { FerrexFeedbackHost { Page(result) } }.use(steps)

    @Test(timeout = 120_000) fun refreshingCachedDetailsStaysQuietUntilARealFailure() = visit(sample.movie()) {
        freshness.value = LibraryFreshness.Empty
        settle()
        assertFalse(visible("Details unavailable"))
        assertNull(says("feedback.dismiss"))
        repeat(2) {
            freshness.value = LibraryFreshness.Syncing
            settle()
            assertFalse(visible("Syncing library cache"))
            assertNull(says("feedback.dismiss"))
            assertNull(says("feedback.review"))
            freshness.value = LibraryFreshness.Fresh(26, 0L)
            settle()
        }
        freshness.value = LibraryFreshness.ErrorRetryable("Unavailable", RetryClassification.Retryable)
        settle()
        assertTrue(visible("Couldn't update details"))
        assertStarts("Retry", says("feedback.action.0"))
    }

    @Test(timeout = 120_000) fun aConnectionRetryDoesNotAlsoAnnounceTheStaleCacheOrMissingProgress() {
        watch = WatchRepositoryState()
        freshness.value = LibraryFreshness.StaleOffline("offline", 1, 0L)
        connection.value = AuthenticatedConnectionUi(false, false, true, "Offline", "Waiting", "Retry", true, false, "Paused", retryScheduled = true)
        visit(sample.series()) {
            repeat(3) {
                connection.value = connection.value.copy(checking = !connection.value.checking)
                settle()
                assertNull(says("feedback.dismiss"))
                assertNull(says("feedback.review"))
                assertFalse(visible("Offline details"))
            }
            connection.value = connection.value.copy(checking = false, retryScheduled = false)
            settle()
            assertTrue(visible("Offline"))
            assertFalse(visible("Offline details"))
        }
    }

    @Test(timeout = 120_000) fun automaticFollowingReadsLeavePlaybackAloneAndCanBeCheckedFromMore() {
        val check = FollowingCheck()
        following = check
        visit(sample.series()) {
            fun playbackBounds() = nodes().single {
                it.config.getOrNull(SemanticsProperties.TestTag) == "phone-detail-playback"
            }.boundsInRoot
            val before = playbackBounds()
            assertEquals(1, check.checks)
            resumeVisit()
            check.fail()
            settle()
            assertEquals(2, check.checks)
            assertNull(says("feedback.dismiss"))
            assertNull(says("feedback.review"))
            check.fail()
            settle()
            assertNull(says("feedback.dismiss"))
            assertNull(says("feedback.review"))
            assertStarts("Resume S2 E3", says("phone-detail-playback"))
            assertEquals(before, playbackBounds())
            picture("phone-series-following-unavailable")
            choose("phone-detail-more", "Check Following")
            assertEquals(3, check.checks)
            assertEquals(0, check.writes)
            assertNull(says("feedback.dismiss"))
            check.succeed()
            settle()
            assertEquals(before, playbackBounds())
            choose("phone-detail-more", "Follow")
            assertEquals(1, check.writes)
            assertTrue(visible("Couldn’t follow this series. This channel is no longer available."))
            tap("feedback.dismiss")
            resumeVisit()
            assertEquals(4, check.checks)
            assertNull(says("feedback.dismiss"))
            assertTrue(played.isEmpty())
        }
    }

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

    private fun RenderedScreen.choose(menu: String, label: String, absent: String? = null) {
        tap(menu)
        val popup = popupNodes()
        if (absent != null) assertFalse(popup.any { it.label().startsWith(absent) })
        val item = popup.single { it.label().startsWith(label) }
        assertNull(item.config.getOrNull(SemanticsProperties.Disabled))
        assertTrue(requireNotNull(item.config[SemanticsActions.OnClick].action).invoke())
        settle()
    }

    @Test(timeout = 120_000) fun oneSeriesBarAndSeparateSeasonOptions() = visit(sample.series()) {
        picture("phone-series")
        val resume = "Resume S2 E3 · 18:24"
        assertStarts(resume, says("phone-detail-playback"))
        assertEquals(1, nodes().count { node ->
            node.config.getOrNull(SemanticsProperties.Text).orEmpty().any { it.text == resume }
        })
        assertFalse("a narrow phone names what it plays in full", cut("phone-detail-playback"))
        assertNull(says("phone-season-playback"))
        assertNull(says("phone-season-watch"))
        assertEquals("Season 2 options", says("phone-season-more"))
        assertStarts("Mark series watched", says("phone-detail-watch"))
        tap("phone-detail-playback")
        choose("phone-season-more", "Start season over", absent = "Resume")
        choose("phone-detail-more", "Start series over", absent = "Mark season")
        assertEquals(listOf(sample.episodeId(2, 3), sample.episodeId(2, 1), sample.episodeId(1, 1)), played.map { it.logicalMediaId })
        assertEquals(listOf(false, true, true), played.map { it.startOver })
        tap("phone-detail-watch")
        choose("phone-detail-more", "Mark series unwatched")
        choose("phone-season-more", "Mark season watched", absent = "Mark series")
        choose("phone-season-more", "Mark season unwatched")
        val series = BulkWatchScope.Series(SampleDetails.SERIES)
        val season = BulkWatchScope.Season(sample.season(2))
        assertEquals(listOf(series to true, series to false, season to true, season to false), marked)
        val episodePlay = "phone-episode-play-${sample.episodeId(2, 3)}"
        assertEquals(resume, says(episodePlay))
        tap(episodePlay)
        assertEquals(sample.episodeId(2, 3), played.last().logicalMediaId)
        assertEquals(1104.0, requireNotNull(played.last().startPositionSeconds), .001)
    }

    @Test(timeout = 120_000) fun specialsKeepTheirOwnPlayAndWatchTargets() {
        val result = sample.series() as DetailLoadResult.Series
        visit(result.copy(route = result.route.copy(selectedSeasonId = sample.season(0)))) {
            assertStarts("Resume S2 E3 · 18:24", says("phone-detail-playback"))
            assertEquals("Specials options", says("phone-season-more"))
            choose("phone-season-more", "Play S0 E1")
            choose("phone-season-more", "Mark season watched")
            assertEquals(sample.episodeId(0, 1), played.single().logicalMediaId)
            assertEquals(BulkWatchScope.Season(sample.season(0)) to true, marked.single())
        }
    }

    @Test(timeout = 120_000) fun oneSeasonStillNamesTheScopeOfItsMenu() {
        val result = sample.series() as DetailLoadResult.Series
        val season = result.detail.seasons.single { it.seasonNumber == 2 }
        val single = result.detail.copy(seasons = listOf(season), episodesBySeason = result.detail.episodesBySeason.filterKeys { it == 2 })
        visit(result.copy(detail = single)) {
            picture("phone-series-single")
            assertStarts("Resume S2 E3", says("phone-detail-playback"))
            assertEquals("Season 2 options", says("phone-season-more"))
            choose("phone-season-more", "Mark season watched", absent = "Resume")
            assertEquals(BulkWatchScope.Season(season.id) to true, marked.single())
        }
    }

    @Test(timeout = 120_000) fun missingSeasonCountsCanBeRetriedWithoutRepeatingThePageRetry() {
        val show = watch.series.getValue(SampleDetails.SHOW)
        watch = watch.copy(series = mapOf(SampleDetails.SHOW to show.copy(seasons = show.seasons - 2)))
        visit(sample.series()) {
            choose("phone-season-more", "Retry watch state")
            assertEquals(1, retries)
            assertTrue(marked.isEmpty())
            assertTrue(played.isEmpty())
        }
        watch = WatchRepositoryState()
        watchLoading.value = true
        visit(sample.series()) {
            assertNull(says("phone-season-more"))
            assertNull(says("feedback.review"))
            assertNull(says("feedback.dismiss"))
            watchLoading.value = false
            settle()
            assertNull(says("feedback.dismiss"))
            assertNull(says("feedback.action.0"))
            tap("feedback.review")
            assertStarts("Retry", says("feedback.action.0"))
            tap("feedback.action.0")
            assertEquals(2, retries)
        }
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
        watch = WatchRepositoryState()
        visit(sample.series()) {
            assertNull(says("phone-detail-catch-up"))
            if (says("phone-detail-more") != null) {
                tap("phone-detail-more")
                assertFalse(popupNodes().any { it.label().startsWith("Catch me up") })
            }
        }
        visit(sample.episodePage()) {
            choose("phone-detail-more", "Catch me up")
            assertEquals(sample.episodeId(2, 3), catchUp.single().logicalMediaId)
            assertTrue(catchUp.single().startOver)
            assertTrue(played.isEmpty())
            assertTrue(marked.isEmpty())
        }
    }

    @Test(timeout = 120_000) fun findMyPlaceOnlyReadsOnTapAndAFailedReadLeavesResumeAlone() {
        val page = sample.movie()
        val movie = page.copy(detail = page.detail.copy(fileId = "10000000-0000-4000-8000-000000000001"))
        visit(movie) {
            assertNull(says("phone-detail-find-place"))
            tap("phone-detail-more")
            assertFalse(popupNodes().any { it.label().startsWith("Find my place") })
        }
        var reads = 0
        places = StoryPlaceHost("visit", null, { reads++; null }, { true }, { route, _ -> played += route })
        offerStory = true
        visit(movie) {
            assertEquals(0, reads)
            assertStarts("Resume · 42:00", says("phone-detail-playback"))
            assertNull(says("phone-detail-catch-up"))
            assertNull(says("phone-detail-find-place"))
            assertFalse(cut("phone-detail-playback"))
            picture("story-phone-detail")
            tap("phone-detail-more")
            assertEquals(0, reads)
            val menu = popupNodes("story-phone-more")
            assertEquals(1, menu.count { it.label() == "Catch me up" })
            val tool = menu.single { it.label() == "Find my place" }
            assertTrue(tool.boundsInRoot.bottom <= menu.single { it.label() == "Clear progress" }.boundsInRoot.top)
            assertTrue(requireNotNull(tool.config[SemanticsActions.OnClick].action).invoke())
            settle()
            assertEquals("Try again", says("place:primary"))
            assertTrue(visible("Use silent previews to find the last moment you remember."))
            assertTrue(visible("Couldn’t load this moment. Your playback hasn’t moved."))
            tap("place:cancel")
            assertEquals(1, reads)
            assertStarts("Resume · 42:00", says("phone-detail-playback"))
            assertTrue(played.isEmpty())
            assertTrue(catchUp.isEmpty())
            assertTrue(marked.isEmpty())
        }
    }

    @Test(timeout = 120_000) fun findMyPlaceUsesTheTitleMenuAndLeavesTheSeasonAndEpisodeControlsAlone() {
        val series = sample.series() as DetailLoadResult.Series
        val episodes = series.detail.episodesBySeason.mapValues { (_, rows) ->
            rows.map { it.copy(fileId = it.id.replaceFirst("44444444", "55555555")) }
        }
        val page = series.copy(detail = series.detail.copy(episodesBySeason = episodes))
        val requests = mutableListOf<PlaybackRouteContract>()
        places = StoryPlaceHost("visit", null, { requests += it; null }, { true }, { route, _ -> played += route })
        offerStory = true
        visit(page) {
            assertStarts("Resume S2 E3 · 18:24", says("phone-detail-playback"))
            assertFalse(cut("phone-detail-playback"))
            assertNull(says("phone-detail-find-place"))
            assertNull(says("phone-detail-catch-up"))
            picture("story-series-detail")
            tap("phone-season-more")
            assertFalse(popupNodes().any {
                it.label().startsWith("Find my place") || it.label().startsWith("Catch me up")
            })
        }
        assertTrue(requests.isEmpty())
        visit(page) {
            tap("phone-detail-more")
            val menu = popupNodes("story-series-more")
            assertTrue(requests.isEmpty())
            assertTrue(menu.any { it.label() == "Catch me up" })
            val tool = menu.single { it.label() == "Find my place" }
            assertTrue(requireNotNull(tool.config[SemanticsActions.OnClick].action).invoke())
            settle()
            assertTrue(visible("Use silent previews to find the last moment you remember."))
            tap("place:cancel")
            assertStarts("Resume S2 E3 · 18:24", says("phone-detail-playback"))
        }
        assertEquals(sample.episodeId(2, 3), requests.single().logicalMediaId)
        assertTrue(played.isEmpty())
        assertTrue(catchUp.isEmpty())
        assertTrue(marked.isEmpty())
    }

    @Test(timeout = 120_000) fun catchUpIsSeparateFromPlayAndUsesTheDisplayedResumeContract() {
        offerStory = true
        var visits = 0
        connections = { visits++ }
        val titles = listOf(sample.movie(), sample.series(), sample.episodePage())
        for ((index, result) in titles.withIndex()) {
            visit(result) {
                assertNull(says("phone-detail-catch-up"))
                tap("phone-detail-connection-art")
                assertEquals(index + 1, visits)
                assertEquals(index, catchUp.size)
                assertEquals(index, played.size)
                choose("phone-detail-more", "Catch me up")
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

    /** It is the last line beside the poster, and it says everything also where it needs more than one line. */
    @Test(timeout = 120_000) fun whichSourcePlaysATitleStandsUnderItsGenres() {
        fun RenderedScreen.top(tag: String) = nodes().single { it.config.getOrNull(SemanticsProperties.TestTag) == tag }.boundsInRoot.top
        // Long names run onto another line instead of ending in dots.
        fun RenderedScreen.isWhole(words: String) = textLayouts().single { it.layoutInput.text.text == words }
            .let { text -> !text.didOverflowHeight && (0 until text.lineCount).none(text::isLineEllipsized) }
        for ((name, page) in listOf("film" to sample.movie(), "series" to sample.series(), "episode" to sample.episodePage())) visit(page) {
            val title = top("phone-detail-title")
            assertNull("it plays from this server", says("phone-detail-plays-from"))
            playsFrom.value = PlaysFrom("From North TV")
            settle()
            assertEquals("From North TV", says("phone-detail-plays-from"))
            val before = if (name == "episode") "phone-detail-metadata" else "phone-detail-genres"
            assertTrue(top("phone-detail-plays-from") > top(before))
            assertEquals("what stands above it stays", title, top("phone-detail-title"))
            picture("source-$name")
            val long = "North TV and Grandma's old living room server do not answer"
            playsFrom.value = PlaysFrom(long, isAway = true)
            settle()
            assertTrue(isWhole(long))
            assertStarts(if (name == "film") "Resume" else "Resume S2 E3", says("phone-detail-playback"))
            picture("source-$name-away-long")
            playsFrom.value = PlaysFrom("North TV does not answer", isAway = true)
            settle()
            picture("source-$name-away")
            playsFrom.value = PlaysFrom()
            settle()
            assertNull(says("phone-detail-plays-from"))
        }
    }

    private fun assertStarts(expected: String, actual: String?) = assertTrue("expected $expected, not $actual", actual?.startsWith(expected) == true)

    @Composable
    private fun Page(result: DetailLoadResult) = FerrexTheme {
        // The app's own surface colours its text; here the page stands alone.
        CompositionLocalProvider(LocalContentColor provides ModernBrowseTheme.Text, LocalBulkWatchActions provides BulkWatchActions(null, true) { scope, watched -> marked += scope to watched }) {
            PhoneDetailScreen(
                detailResult = result, watchState = watch, libraryFreshness = freshness.value,
                watchLoading = watchLoading.value, seriesFollow = following?.control(result), playsFrom = playsFrom.value,
                imageResolutions = sample.art, imageLoaderAvailable = true,
                imageLoader = sample.loader, scope = sample.scope, preparedPlaybackContract = null,
                connectionStatus = connection.value, actionNotice = null,
                onBack = {}, onRetryConnection = {}, onRetryCacheSync = {}, onClearSelectedCache = {}, onClearAllCache = {}, onChangeServer = {},
                onResetConnection = {}, onRetryWatch = { retries++ }, onRetryEpisodes = {}, onClearProgress = {}, onMarkMovieWatched = { _, _ -> },
                onMarkEpisodeWatched = { _, _ -> }, onMarkSeriesWatched = { _, _ -> }, onPlaybackContract = { played += it },
                onCatchUp = if (offerStory) ({ catchUp += it }) else null,
                placeHost = places,
                onSave = if (result is DetailLoadResult.Episode) null else ({ saves++; Unit }), callerLabel = "library",
                onConnections = connections,
            )
        }
    }
}
