package com.ferrex.android.tv.ui

import com.ferrex.android.core.companion.wire.CanonicalMediaKey
import com.ferrex.android.core.companion.wire.CanonicalProvider
import com.ferrex.android.core.detail.DetailPageActionKind
import com.ferrex.android.core.detail.DetailPageMapper
import com.ferrex.android.core.watch.GlobalWatchItem
import com.ferrex.android.core.watch.GlobalWatchPresentation
import com.ferrex.android.core.watch.ManualWatchOutcome
import com.ferrex.android.core.watch.ManualWatchPhase
import com.ferrex.android.core.watch.ManualWatchStatus
import com.ferrex.android.core.watch.WatchMediaProgress
import com.ferrex.android.core.watch.WatchRepositoryState
import com.ferrex.android.ui.detail.phoneDetailManualWatch
import com.ferrex.android.ui.detail.phoneManualWatchTarget
import com.ferrex.android.ui.qa.FerrexVisualQaFixtures
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.runBlocking
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertSame
import org.junit.Assert.assertTrue
import org.junit.Test

/**
 * D11 on TV: a movie's watch actions come from its global watch record through the shared
 * projection, so Rust offers Undo last on TV; the record's own actions never fall back to the
 * page's watch-repository toggle, and a series keeps its page toggle.
 */
class TvDetailWatchUndoTest {
    private val fixture = FerrexVisualQaFixtures.movieDetailResult
    private val logicalId = "10000000-0000-0000-0000-000000000001"
    private val detail = fixture.copy(route = fixture.route.copy(mediaId = logicalId), detail = fixture.detail.copy(id = logicalId))
    private val target = requireNotNull(phoneManualWatchTarget(detail))
    // The ordinary record says watched, so the page's own toggle is Mark unwatched.
    private val page = DetailPageMapper.toPage(detail, WatchRepositoryState(media = mapOf(logicalId to
        WatchMediaProgress(logicalId, positionSeconds = 1200.0, durationSeconds = 1200.0, isCompleted = true))))
    private val item = GlobalWatchItem(target, CanonicalMediaKey.Movie(CanonicalProvider.Tmdb, 74500), true, 4, 7, null)

    @Test fun undoLastComesFromTheGlobalRecordAndItsActionsNeverFallBack() = runBlocking {
        var undone = 0; var unwatched = 0
        val presentation = GlobalWatchPresentation(target, item, false, null, null, null,
            { unwatched++; CompletableDeferred(ManualWatchOutcome.Unavailable("unwatched")) },
            { undone++; CompletableDeferred(ManualWatchOutcome.Unavailable("undo")) }, null)
        val manual = requireNotNull(phoneDetailManualWatch(page, presentation, true, true))
        val shown = page.withManualWatch(manual)
        val toggles = shown.actions.filter { it.kind == DetailPageActionKind.MarkUnwatched || it.kind == DetailPageActionKind.MarkWatched }
        assertSame("one toggle, the global record's", manual.actions.first().first, toggles.single())
        val undo = shown.actions.single { it.kind == DetailPageActionKind.UndoWatch }
        assertEquals("Undo last watch action", undo.label)
        assertTrue(undo.enabled)
        val dispatched = mutableListOf<suspend () -> Unit>()
        assertTrue(manual.claims(undo) { run -> dispatched += { run().await() } })
        dispatched.single().invoke()
        assertEquals(1, undone)

        // While the write is pending the toggle reads "Updating…" and claims the tap without a write.
        val sending = requireNotNull(phoneDetailManualWatch(page, presentation.copy(operation = ManualWatchStatus(null, ManualWatchPhase.Sending)), true, true))
        val updating = page.withManualWatch(sending).actions.first { it.label == "Updating…" }
        assertFalse(updating.enabled)
        var ran = 0
        assertTrue(sending.claims(updating) { ran++ })
        assertEquals(0, ran)
        assertEquals(0, unwatched)
        // The page's other actions (play, Clear progress, Retry watch state) stay the page's.
        val others = page.actions.filterNot { action -> manual.actions.any { it.first == action } }
        assertTrue(others.isNotEmpty())
        others.forEach { assertFalse(manual.claims(it) { ran++ }) }
        assertEquals(0, ran)
    }

    @Test fun aSeriesKeepsItsPageToggle() {
        val series = DetailPageMapper.toPage(FerrexVisualQaFixtures.seriesDetailResult)
        val presentation = GlobalWatchPresentation(target, item, false, null, null, null, null, null, null)
        assertEquals(series, series.withManualWatch(phoneDetailManualWatch(series, presentation, true, true)))
    }
}
