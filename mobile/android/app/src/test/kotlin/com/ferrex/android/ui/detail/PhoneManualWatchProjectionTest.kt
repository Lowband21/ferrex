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
        assertEquals(DetailPageActionKind.MarkWatched, projected.action.kind)
        assertEquals(true, projected.action.targetWatched)
        assertTrue(projected.action.enabled)
        val later = first.copy(item = item.copy(isWatched = true, revision = 8), markWatched = null,
            markUnwatched = { newer++; CompletableDeferred(ManualWatchOutcome.Unavailable("newer")) })
        assertEquals(DetailPageActionKind.MarkUnwatched, phoneDetailManualWatch(page, later, true, true)?.action?.kind)
        requireNotNull(projected.dispatch).invoke().await()
        assertEquals(1, original); assertEquals(0, newer)
        val unknown = first.copy(item = null)
        assertFalse(requireNotNull(phoneDetailManualWatch(page, unknown, true, true)).action.enabled)
        assertNull(phoneDetailManualWatch(DetailPageMapper.toPage(FerrexVisualQaFixtures.seriesDetailResult), first, true, true))
    }
}
