package com.ferrex.android.core.detail

import android.app.Application
import com.ferrex.android.core.watch.WatchMediaProgress
import com.ferrex.android.core.watch.WatchRepositoryState
import com.ferrex.android.ui.qa.FerrexVisualQaFixtures
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotEquals
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config

/**
 * The detail surface's DetailPage controller (D17, I2), as TvMediaDetailScreen steps it: the page
 * the host renders is shown to Rust, and a tap is carried out only when Rust returns its effect for
 * the revision it was shown at. A tap on a view that has since changed, or on a disabled action,
 * yields nothing.
 */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [28], application = Application::class)
class DetailPageSessionTest {
    private val movie = FerrexVisualQaFixtures.movieDetailResult
    private fun page(positionSeconds: Double?, network: Boolean = true) = DetailPageMapper.toPage(movie,
        WatchRepositoryState(media = positionSeconds?.let { mapOf(movie.detail.id to WatchMediaProgress(movie.detail.id,
            positionSeconds = it, durationSeconds = 6000.0, isCompleted = false)) }.orEmpty()),
        networkActionsEnabled = network, networkActionMessage = if (network) null else "Offline right now.")

    @Test fun aTapOnTheShownViewIsCarriedOutAndATapOnAStaleViewIsDropped() {
        val session = DetailPageSession()
        val fresh = page(null)
        val shown = session.show(requireNotNull(fresh.detailFacts))
        assertEquals("the same facts step nothing", shown, session.show(requireNotNull(fresh.detailFacts)))
        val play = fresh.actions.first { it.kind == DetailPageActionKind.Play }
        assertTrue(session.activate(shown, play))

        // Progress arrives: the page now offers Resume, and the old view's Play is stale.
        val resumable = page(1200.0)
        val next = session.show(requireNotNull(resumable.detailFacts))
        assertNotEquals(shown, next)
        assertFalse("a tap on the stale view does nothing (I2)", session.activate(shown, play))
        val resume = resumable.actions.first { it.kind == DetailPageActionKind.Resume }
        assertTrue(session.activate(next, resume))
        assertFalse("an action the view does not show does nothing", session.activate(next, play))
    }

    @Test fun onlyADedicatedLaterEpisodeCanOfferARecapWithoutOrdinaryProgress() {
        val sample = SampleDetails()
        fun offered(loaded: DetailLoadResult, watch: WatchRepositoryState = WatchRepositoryState()) =
            DetailPageMapper.toPage(loaded, watch).storyCatchUp(loaded)
        val episode = sample.episodePage()
        val resume = requireNotNull(offered(episode))
        assertEquals(DetailPageActionKind.Play, resume.kind)
        assertEquals(sample.episodeId(2, 3), resume.playbackContract?.logicalMediaId)
        assertEquals(true, resume.playbackContract?.startOver)
        assertEquals(null, offered(sample.movie()))
        assertEquals(null, offered(sample.series()))
        val invalid = listOf(sample.episode(0, 2), sample.episode(2, 4), sample.episode(2, 2).copy(fileId = null),
            sample.episode(2, 2).copy(seriesId = "other"), sample.episode(2, 2).copy(libraryId = "other"),
            sample.episode(2, 2).copy(fileId = episode.detail.fileId))
        assertEquals(null, offered(episode.copy(siblingEpisodes = invalid)))
        val first = sample.episode(2, 1)
        val opener = episode.copy(route = episode.route.copy(mediaId = first.id), detail = first)
        assertEquals(null, offered(opener))
        assertEquals(first.id, offered(opener.copy(earlierSeasonAvailable = true))?.playbackContract?.logicalMediaId)

        val watching = sample.watching()
        val series = watching.series.getValue(SampleDetails.SHOW)
        val next = series.copy(nextEpisode = requireNotNull(series.nextEpisode).copy(reason = "next_unwatched"))
        val progress = watching.copy(media = emptyMap(), series = mapOf(SampleDetails.SHOW to next))
        assertEquals(sample.episodeId(2, 3), offered(sample.series(), progress)?.playbackContract?.logicalMediaId)
    }

    @Test fun storyOnlyUsesAnApplicableDisplayedRevisitableResume() {
        val session = DetailPageSession()
        assertEquals(null, page(null).storyCatchUp())
        assertEquals(null, page(1.0).storyCatchUp())
        val returning = page(1200.0)
        val recap = requireNotNull(returning.storyCatchUp())
        assertEquals(DetailPageActionKind.Resume, recap.kind)
        assertEquals(1200.0, recap.playbackContract?.startPositionSeconds)
        val before = session.show(requireNotNull(returning.detailFacts))
        assertTrue(session.activate(before, recap))
        val offline = page(1200.0, network = false)
        val revision = session.show(requireNotNull(offline.detailFacts))
        assertFalse(session.activate(before, recap))
        offline.storyCatchUp()?.let {
            assertFalse(it.enabled)
            assertFalse(it.disabledReason.isNullOrBlank())
            assertFalse(session.activate(revision, it))
        }
    }

    @Test fun aDisabledActionYieldsNothing() {
        val session = DetailPageSession()
        val offline = page(1200.0, network = false)
        val revision = session.show(requireNotNull(offline.detailFacts))
        val resume = offline.actions.first { it.kind == DetailPageActionKind.Resume }
        assertFalse(resume.enabled)
        assertFalse(session.activate(revision, resume))
    }

    /** A missing title's recovery actions are the controller's too: each tap yields its effect. */
    @Test fun recoveryTapsOnAMissingTitleAreCarriedOut() {
        val route = movie.route
        val missing = DetailPageMapper.toPage(DetailLoadResult.Missing(route, "Details unavailable", "Movie not found in the selected cache.", route.libraryId))
        val session = DetailPageSession()
        val revision = session.show(requireNotNull(missing.detailFacts))
        val kinds = missing.recovery.actions.map { it.kind }
        assertTrue(DetailPageActionKind.Back in kinds && DetailPageActionKind.RetryCache in kinds)
        missing.recovery.actions.forEach { assertTrue("${it.kind} is carried out", session.activate(revision, it)) }
    }
}
