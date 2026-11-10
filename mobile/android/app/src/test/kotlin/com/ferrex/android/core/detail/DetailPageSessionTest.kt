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
