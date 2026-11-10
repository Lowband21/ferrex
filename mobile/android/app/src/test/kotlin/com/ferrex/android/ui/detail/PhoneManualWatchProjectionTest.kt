package com.ferrex.android.ui.detail

import com.ferrex.android.core.companion.wire.*
import com.ferrex.android.core.detail.*
import com.ferrex.android.core.watch.*
import com.ferrex.android.ui.qa.FerrexVisualQaFixtures
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.runBlocking
import org.junit.Assert.*
import org.junit.Test

class PhoneManualWatchProjectionTest {
    @Test fun ordinaryCompletionCannotChooseGlobalActionAndOldProjectionRetainsItsCallback() = runBlocking {
        val fixture = FerrexVisualQaFixtures.movieDetailResult
        val logicalId = "10000000-0000-0000-0000-000000000001"
        val detail = fixture.copy(route = fixture.route.copy(mediaId = logicalId), detail = fixture.detail.copy(id = logicalId))
        val target = requireNotNull(phoneManualWatchTarget(detail))
        val page = DetailPageMapper.toPage(detail, WatchRepositoryState(media = mapOf(target.id.value to
            WatchMediaProgress(target.id.value, positionSeconds = 1200.0, durationSeconds = 1200.0, isCompleted = true))))
        assertTrue(page.actions.any { it.kind == DetailPageActionKind.MarkUnwatched })
        var original = 0; var newer = 0
        val item = GlobalWatchItem(target, CanonicalMediaKey.Movie(CanonicalProvider.Tmdb, 74500), false, 4, 7, null)
        val first = GlobalWatchPresentation(target, item, false, null, null,
            { original++; CompletableDeferred(ManualWatchOutcome.Unavailable("original")) }, null, null, null)
        val projected = requireNotNull(phoneDetailManualWatch(page, first, true, true))
        val toggle = projected.actions.single().first
        assertEquals(DetailPageActionKind.MarkWatched, toggle.kind)
        assertEquals("Mark watched", toggle.label)
        assertEquals(true, toggle.targetWatched)
        assertTrue(toggle.enabled)
        val later = first.copy(item = item.copy(isWatched = true, revision = 8), markWatched = null,
            markUnwatched = { newer++; CompletableDeferred(ManualWatchOutcome.Unavailable("newer")) })
        assertEquals(DetailPageActionKind.MarkUnwatched, phoneDetailManualWatch(page, later, true, true)?.actions?.single()?.first?.kind)
        requireNotNull(projected.dispatch(toggle)).invoke().await()
        assertEquals(1, original); assertEquals(0, newer)
        // An unknown record offers no toggle: its direction is unknown.
        assertTrue(requireNotNull(phoneDetailManualWatch(page, first.copy(item = null), true, true)).actions.isEmpty())
        assertNull(phoneDetailManualWatch(DetailPageMapper.toPage(FerrexVisualQaFixtures.seriesDetailResult), first, true, true))
    }

    /**
     * D11 on the phone: Undo last comes from the shared action set when the server supports it, a
     * pending write keeps the toggle as a disabled "Updating…" with Rust's reason, and an unknown
     * result offers Rust's Retry watch action, which recovers the original command.
     */
    @Test fun undoPendingAndRetryComeFromTheSharedActionSet() = runBlocking {
        val fixture = FerrexVisualQaFixtures.movieDetailResult
        val logicalId = "10000000-0000-0000-0000-000000000001"
        val detail = fixture.copy(route = fixture.route.copy(mediaId = logicalId), detail = fixture.detail.copy(id = logicalId))
        val target = requireNotNull(phoneManualWatchTarget(detail))
        val page = DetailPageMapper.toPage(detail)
        val item = GlobalWatchItem(target, CanonicalMediaKey.Movie(CanonicalProvider.Tmdb, 74500), true, 4, 7, null)
        var undone = 0; var recovered = 0
        val presentation = GlobalWatchPresentation(target, item, false, null, null, null,
            { CompletableDeferred(ManualWatchOutcome.Unavailable("unwatched")) },
            { undone++; CompletableDeferred(ManualWatchOutcome.Unavailable("undo")) }, null)
        val manual = requireNotNull(phoneDetailManualWatch(page, presentation, true, true))
        assertEquals(listOf("Mark unwatched", "Undo last watch action"), manual.actions.map { it.first.label })
        val undo = manual.actions.last().first
        assertEquals(DetailPageActionKind.UndoWatch, undo.kind)
        requireNotNull(manual.dispatch(undo)).invoke().await()
        assertEquals(1, undone)

        val sending = presentation.copy(operation = ManualWatchStatus(null, ManualWatchPhase.Sending))
        val pending = requireNotNull(phoneDetailManualWatch(page, sending, true, true)).actions
        assertEquals("Updating…", pending.first().first.label)
        assertFalse(pending.first().first.enabled)
        assertEquals("Watch-state update is already in progress.", pending.first().first.disabledReason)
        assertTrue(pending.none { it.first.enabled })

        val unknown = presentation.copy(operation = ManualWatchStatus(WireUuid("20000000-0000-0000-0000-000000000002"), ManualWatchPhase.RecoveryRequired),
            recover = { recovered++; CompletableDeferred(ManualWatchOutcome.Unavailable("recover")) })
        val retry = requireNotNull(phoneDetailManualWatch(page, unknown, true, true)).let { it to it.actions.first { (action, _) -> action.label == "Retry watch action" }.first }
        requireNotNull(retry.first.dispatch(retry.second)).invoke().await()
        assertEquals(1, recovered)

        val offline = requireNotNull(phoneDetailManualWatch(page, presentation, false, true, "Offline right now.")).actions
        assertTrue(offline.none { it.first.enabled })
        assertEquals("Offline right now.", offline.first().first.disabledReason)
    }
}
