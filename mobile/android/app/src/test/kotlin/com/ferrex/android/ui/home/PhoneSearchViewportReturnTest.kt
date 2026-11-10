package com.ferrex.android.ui.home

import com.ferrex.android.navigation.PhoneViewport
import com.ferrex.android.navigation.*
import com.ferrex.android.core.browse.*
import com.ferrex.android.core.playback.PlaybackRouteContract
import com.ferrex.android.core.search.*
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.saveable.SaverScope
import org.junit.Assert.*
import org.junit.Test

class PhoneSearchViewportReturnTest {
    @Test fun portraitHeaderRestoreCompletesWithoutWaitingForAnOffscreenLandscapeResult() {
        val saved = PhoneViewport("query:Good Old Boy:Movies", "search:query", 0, 0)
        val target = phoneSearchRestoreTarget(saved, 4,
            listOf("search:query" to 0, "search:tabs" to 1, "search:actions" to 2),
            mapOf("movie:opaque-result" to 0))
        assertEquals("Chrome restoration must finish before a later user scroll/title return", saved, target)
    }

    @Test fun nonzeroChromeAnchorDoesNotDependOnAVisiblePoster() {
        val saved = PhoneViewport("query:Good Old Boy:Movies", "search:actions", 2, 37)
        assertEquals(saved, phoneSearchRestoreTarget(saved, 4,
            listOf("search:actions" to 2), mapOf("movie:opaque-result" to 0)))
    }

    @Test fun stableResultKeyAndPixelOffsetSurviveAChangedLeadingItemCount() {
        val saved = PhoneViewport("query:12 Monkeys:Series", "series:opaque-result", 4, 83)
        val restored = phoneSearchRestoreTarget(saved, 9,
            listOf("search:notice" to 5, "series:opaque-result" to 6), mapOf("series:opaque-result" to 0))
        assertEquals(saved.copy(index = 6), restored)
    }

    @Test fun movieTitleBackUsesTheClickedNonzeroCallerInsteadOfTheOldPortraitTop() {
        val key = "query:Good Old Boy:Movies"
        var envelope = PhoneShellRestoreEnvelope(RouteRestoreIdentity("http://server", "account", "login", "server"),
            searchQuery = "Good Old Boy",
            searchResultTab = PhoneSearchResultTab.Movies.name,
            viewports = listOf(PhoneViewport(key, "search:query", 0, 0)))
        val route = com.ferrex.android.navigation.phoneRoutes({ envelope }, { change -> envelope = change(envelope) })
        route.selectDestination(PhoneShellDestination.Search)
        val click = requireNotNull(phoneSearchCaptureViewport(key, 2, 37,
            listOf("search:actions" to 2, "movie:opaque-result" to 3), setOf("movie:opaque-result")))
        // The production owner records this synchronously before its admitted open callback.
        envelope = envelope.copy(viewports = envelope.viewports.filterNot { it.key == key } + click)
        route.openDetail(MediaRouteArgs(BrowseMediaType.Movie, "opaque-movie", "library", BrowseSourceSurface.Search))
        route.navigation.back(com.ferrex.presentation.core.BackSource.EXPLICIT)
        assertEquals(PhoneShellDestination.Search, route.selectedDestination)
        assertEquals("Good Old Boy", route.searchQuery)
        assertEquals(PhoneSearchResultTab.Movies, route.selectedSearchResultTab)
        val saved = envelope.viewports.single { it.key == key }
        assertEquals(click, phoneSearchRestoreTarget(saved, 4,
            listOf("search:actions" to 2), mapOf("movie:opaque-result" to 0)))
    }

    @Test fun staleUnownedLayoutItemsCannotBecomeASearchCaller() {
        assertNull(phoneSearchCaptureViewport("search", 4, 18, listOf("detail:other" to 4), setOf("movie:owned")))
        assertNull(phoneSearchCaptureViewport("search", 4, 18, emptyList(), setOf("movie:owned")))
    }

    private fun reviewedState(): PhoneSearchState {
        val authority = DiscoveryAuthority("00000000-0000-4000-8000-000000000001", "00000000-0000-4000-8000-000000000002", 3, 4)
        val query = "Lighthearted adventures"
        val rule = DiscoveryRule(1, pipeline = DiscoveryPipelineOptions(), prompt = query, libraryIds = emptyList(),
            filters = DiscoveryHardFilters(), referenceMediaIds = emptyList(), targetCount = 8, useWatchHistory = false)
        val operation = DiscoveryOperation("00000000-0000-4000-8000-000000000010", authority,
            DiscoveryRunRecord("succeeded", proposalId = "00000000-0000-4000-8000-000000000020"), "revision-1", rule)
        return PhoneSearchState(identityKey = "search:review", generation = 8, query = query,
            mode = PhoneSearchMode.Discovery, phase = PhoneSearchPhase.Ready,
            review = DiscoveryReviewState(DiscoveryReviewPhase.Ready,
                DiscoveryReviewRecord(origin = "http://review.test", authority = authority, query = query,
                    filters = SearchMediaFilters(), current = operation), visitId = "review-visit"))
    }

    @Test fun localRefinementRecreationKeepsTheCallerUntilCancelInsteadOfTheEditorViewport() {
        val visit = requireNotNull(phoneSearchRefinementVisit(reviewedState(), 7, null))
        val original = PhoneViewport(visit.viewportKey, "search:actions", 2, 37)
        val caller = PhoneSearchRefinementCaller(visit, "local-draft-1", original)
        val editor = PhoneViewport(visit.viewportKey, "search:discovery-review", 3, 731)
        assertNull("Editing is not a request to restore the caller", caller.returnViewport(visit, caller.id))
        val saverScope = object : SaverScope { override fun canBeSaved(value: Any) = true }
        val saved = with(PhoneSearchRefinementCallerSaver) { requireNotNull(saverScope.save(caller)) }
        val recreated = requireNotNull(PhoneSearchRefinementCallerSaver.restore(saved))
        val cancelled = requireNotNull(recreated.cancel(visit, caller.id))
        val savedReturn = with(PhoneSearchRefinementCallerSaver) { requireNotNull(saverScope.save(cancelled)) }
        val recreatedReturn = requireNotNull(PhoneSearchRefinementCallerSaver.restore(savedReturn))
        val restored = requireNotNull(recreatedReturn.returnViewport(visit, caller.id))
        assertNotEquals(editor, restored)
        assertEquals(original, phoneSearchRestoreTarget(restored, 12,
            listOf("search:discovery-review" to 3), mapOf("movie:caller" to 0)))
        assertNull("A repeated old Cancel cannot arm another return", cancelled.cancel(visit, caller.id))
    }

    @Test fun refinementReturnRejectsAReplacementDraftQueryTabVisitProposalOrAuthority() {
        val state = reviewedState()
        val review = requireNotNull(state.review)
        val record = requireNotNull(review.record)
        val operation = requireNotNull(record.current)
        val visit = requireNotNull(phoneSearchRefinementVisit(state, 7, null))
        val caller = PhoneSearchRefinementCaller(visit, "local-draft-1", PhoneViewport(visit.viewportKey, "search:query"))
        val cancelled = requireNotNull(caller.cancel(visit, caller.id))
        val replacement = caller.copy(id = "local-draft-2")
        assertNull(replacement.cancel(visit, caller.id))
        assertNull(replacement.copy(returning = true).returnViewport(visit, caller.id))
        fun withOperation(value: DiscoveryOperation) = state.copy(review = review.copy(record = record.copy(current = value)))
        val changed = listOf(
            state.copy(identityKey = "search:other"),
            state.copy(generation = state.generation + 1),
            state.copy(query = "A different query", review = review.copy(record = record.copy(query = "A different query"))),
            state.copy(resultTab = PhoneSearchResultTab.Series),
            state.copy(review = review.copy(visitId = "a-new-review-visit")),
            withOperation(operation.copy(requestId = "00000000-0000-4000-8000-000000000011")),
            withOperation(operation.copy(record = operation.record.copy(proposalId = "00000000-0000-4000-8000-000000000021"))),
            withOperation(operation.copy(proposalRevision = "revision-2")),
        ).map { phoneSearchRefinementVisit(it, 7, null) } + listOf(
            phoneSearchRefinementVisit(state, 8, null), phoneSearchRefinementVisit(state, 7, "a-new-selection-visit"))
        changed.forEach { newer ->
            assertNull(caller.cancel(newer, caller.id))
            assertNull(cancelled.returnViewport(newer, caller.id))
        }
        assertNull(phoneSearchRefinementVisit(state.copy(mode = PhoneSearchMode.Search), 7, null))
        assertNull(phoneSearchRefinementVisit(state.copy(query = "An unrelated Search query"), 7, null))
        assertNull(phoneSearchRefinementVisit(state.copy(hardFilters = SearchMediaFilters(genres = listOf("Drama"))), 7, null))
        val pending = DiscoveryPreparedCommand.discover(DiscoveryRequest("00000000-0000-4000-8000-000000000030", state.query, DiscoveryPipelineOptions()))
        assertNull("Continuing with a provider operation retires the local caller",
            phoneSearchRefinementVisit(state.copy(review = review.copy(record = record.copy(pending = pending))), 7, null))
    }

    @Test fun titleRefinementReturnsToItsStableRowWhenTheEditorHasScrolledEveryResultOffscreen() {
        val visit = requireNotNull(phoneSearchRefinementVisit(reviewedState(), 7, null))
        val original = PhoneViewport(visit.viewportKey, "movie:caller", 7, 83)
        val caller = PhoneSearchRefinementCaller(visit, "local-draft", original, resultLeadingIndex = 5)
        val cancelled = requireNotNull(caller.cancel(visit, caller.id))
        val saved = requireNotNull(cancelled.returnViewport(visit, caller.id))
        val editorOnly = listOf("search:discovery-review" to 3)
        // An earlier excluded result changes the ordinal, but local draft content adds no lazy item.
        val rows = mapOf("movie:caller" to 1)
        assertNull("Ordinary reattachment still waits for a rendered row", phoneSearchRestoreTarget(saved, 12, editorOnly, rows))
        assertEquals(original.copy(index = 6), phoneSearchRestoreTarget(saved, 12, editorOnly, rows, cancelled.resultLeadingIndex))
        assertEquals(original.copy(index = 8), phoneSearchRestoreTarget(saved, 12,
            listOf("movie:caller" to 8), rows, cancelled.resultLeadingIndex))
    }
}
