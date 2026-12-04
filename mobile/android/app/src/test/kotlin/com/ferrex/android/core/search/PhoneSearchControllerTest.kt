package com.ferrex.android.core.search

import com.ferrex.android.core.image.BrowseImageCategory
import com.ferrex.android.core.image.ImageRequestKey
import com.ferrex.android.core.library.ServerCacheScope
import com.ferrex.android.navigation.RouteRestoreBinding
import com.ferrex.android.navigation.RouteRestoreIdentity
import kotlinx.coroutines.*
import kotlinx.coroutines.test.*
import org.junit.Assert.*
import org.junit.Test

@OptIn(ExperimentalCoroutinesApi::class)
class PhoneSearchControllerTest {
    private val scope = ServerCacheScope.from("http://search-owner.test", "owner")
    private val binding = PhoneSearchBinding(scope, RouteRestoreBinding(RouteRestoreIdentity(scope.canonicalServerUrl, "owner", "login", "server"),
        "session", "grant", 1, setOf("library")))

    @Test fun approachingTheEndPrefetchesOnceAndFailuresWaitForExplicitRetry() = runTest {
        val cursors = mutableListOf<String?>()
        var attempts = 0
        val owner = owner(search = { _, q, cursor, _ ->
            cursors += cursor
            if (cursor == null) result(q, *(0..7).map { row("row-$it") }.toTypedArray(), cursor = "next")
            else if (attempts++ == 0) MediaSearchOutcome.Failure(q, SearchFailureKind.NetworkOffline, "offline", true)
            else result(q, row("last"))
        })
        bind(owner, "Signal"); runCurrent()
        val keys = owner.state.value.rows.map { it.key }
        owner.visibleRows(keys.take(2)); runCurrent()
        assertEquals(1, cursors.size)
        owner.visibleRows(keys.takeLast(2)); owner.visibleRows(keys.takeLast(2)); runCurrent()
        assertEquals(listOf(null, "next"), cursors)
        assertEquals(8, owner.state.value.rows.size)
        owner.visibleRows(keys.takeLast(2)); runCurrent()
        assertEquals(2, cursors.size)
        owner.retry(); runCurrent()
        assertEquals(listOf(null, "next", "next"), cursors)
        assertEquals(9, owner.state.value.rows.size)
        assertNull(owner.state.value.appendError)
        owner.close()
    }

    @Test fun delayedABACannotReplaceCurrentOutcome() = runTest {
        val first = CompletableDeferred<MediaSearchOutcome>()
        var a = 0
        val owner = owner(search = { _, query, _, _ ->
            if (query == "Alpha" && a++ == 0) withContext(NonCancellable) { first.await() } else result(query, row(query))
        })
        bind(owner, "Alpha"); runCurrent()
        bind(owner, "Bravo"); runCurrent()
        bind(owner, "Alpha"); runCurrent()
        val admitted = owner.state.value
        first.complete(result("Alpha", row("stale"))); runCurrent()
        assertEquals(admitted, owner.state.value)
        assertEquals("Alpha", (owner.state.value.rows.single().row as SearchResultRow.Resolved).title)
        owner.close()
    }
    @Test fun detailsReattachmentRetainsPagesAndTypedCursor() = runTest {
        val calls = mutableListOf<Pair<String?, PhoneSearchResultTab?>>()
        val owner = owner(search = { _, q, cursor, filters ->
            calls += cursor to filters.groupType
            if (cursor == null) result(q, row("one"), cursor = "next") else result(q, row("two"))
        })
        bind(owner, "Signal"); runCurrent()
        owner.loadMore(); runCurrent()
        val pages = owner.state.value
        owner.bind(binding, "Signal", PhoneSearchResultTab.Movies, SearchMediaFilters(), false)
        bind(owner, "Signal"); runCurrent()
        assertEquals(pages, owner.state.value)
        assertEquals(2, pages.rows.size)
        assertEquals(listOf(null to PhoneSearchResultTab.Movies, "next" to PhoneSearchResultTab.Movies), calls)
        owner.close()
    }
    @Test fun typeSwitchFencesAnOldAppendAndDoesNotReuseItsCursor() = runTest {
        val append = CompletableDeferred<MediaSearchOutcome>()
        val cursors = mutableListOf<Pair<String?, PhoneSearchResultTab?>>()
        val owner = owner(search = { _, q, cursor, filters ->
            cursors += cursor to filters.groupType
            if (cursor != null) withContext(NonCancellable) { append.await() }
            else result(q, row(if (filters.groupType == PhoneSearchResultTab.Movies) "movie" else "series", type =
                if (filters.groupType == PhoneSearchResultTab.Movies) SearchMediaType.Movie else SearchMediaType.Series), cursor = "movie-next".takeIf { filters.groupType == PhoneSearchResultTab.Movies })
        })
        bind(owner, "Signal"); runCurrent(); owner.loadMore(); runCurrent()
        owner.selectTab(PhoneSearchResultTab.Series); runCurrent()
        append.complete(result("Signal", row("late"))); runCurrent()
        assertEquals(listOf(null to PhoneSearchResultTab.Movies, "movie-next" to PhoneSearchResultTab.Movies, null to PhoneSearchResultTab.Series), cursors)
        assertEquals(SearchMediaType.Series, owner.state.value.rows.single().row.sourceId.type)
        assertNull(owner.state.value.nextCursor)
        owner.close()
    }
    @Test fun appendFailurePreservesRowsAndExplicitRetryUsesTheSameCursor() = runTest {
        var appends = 0
        val cursors = mutableListOf<String?>()
        val owner = owner(search = { _, q, cursor, _ ->
            cursors += cursor
            if (cursor == null) result(q, row("one"), cursor = "next")
            else if (appends++ == 0) MediaSearchOutcome.Failure(q, SearchFailureKind.NetworkOffline, "offline", true)
            else result(q, row("two"))
        })
        bind(owner, "Signal"); runCurrent(); owner.loadMore(); runCurrent()
        assertEquals(1, owner.state.value.rows.size); assertNotNull(owner.state.value.appendError)
        runCurrent(); assertEquals(2, cursors.size)
        owner.retry(); runCurrent()
        assertEquals(listOf(null, "next", "next"), cursors)
        assertEquals(2, owner.state.value.rows.size); assertNull(owner.state.value.appendError)
        owner.close()
    }
    @Test fun repeatedEpisodeAcrossGroupsKeepsOccurrencesButDuplicatePageIsRejected() = runTest {
        var page = 0
        val episode = row("episode", SearchMediaType.Episode, "group-one")
        val owner = owner(search = { _, q, _, _ ->
            if (page++ == 0) result(q, episode, episode.copy(groupId = "group-two"), cursor = "next") else result(q, episode)
        })
        bind(owner, "Signal", PhoneSearchResultTab.Series); runCurrent()
        assertEquals(2, owner.state.value.rows.map { it.key }.distinct().size)
        owner.loadMore(); runCurrent()
        assertEquals(2, owner.state.value.rows.size)
        assertNotNull(owner.state.value.appendError)
        owner.close()
    }
    @Test fun discoveryProjectsOnlyTerminalChoicesAndNeverRestartsForTabsBackOrGenericRetry() = runTest {
        val terminal = CompletableDeferred<MediaSearchOutcome>()
        var paid = 0
        val owner = owner(search = { _, q, _, _ -> result(q, row("normal")) }, discover = { _, _, _ -> paid++; terminal.await() })
        bind(owner, "Signal"); runCurrent(); assertEquals(0, paid)
        owner.discover(); runCurrent(); owner.selectTab(PhoneSearchResultTab.Series)
        assertEquals(PhoneDiscoveryStatus.Running, owner.state.value.discoveryStatus); assertTrue(owner.state.value.rows.isEmpty())
        terminal.complete(result("Signal", row("movie"), row("series", SearchMediaType.Series)).copy(discoveryCoverage = "Complete", discoverySelectionContractVersion = 2)); runCurrent()
        assertEquals(1, owner.state.value.rows.size)
        assertEquals(2, (owner.state.value.outcome as MediaSearchOutcome.Results).rows.size)
        owner.bind(binding, "Signal", PhoneSearchResultTab.Series, SearchMediaFilters(), false)
        bind(owner, "Signal", PhoneSearchResultTab.Series); owner.retry(); owner.selectTab(PhoneSearchResultTab.Movies); runCurrent()
        assertEquals(1, paid); assertEquals("movie", (owner.state.value.rows.single().row as SearchResultRow.Resolved).title)
        owner.rerunDiscovery(); runCurrent(); assertEquals(2, paid)
        owner.close()
    }
    @Test fun discoveryCancelAndAuthorityChangeDiscardLateResultsWithoutStartingInferenceAgain() = runTest {
        val terminal = CompletableDeferred<MediaSearchOutcome>()
        var paid = 0
        var cancellations = 0
        val owner = owner(search = { _, q, _, _ -> result(q, row("normal")) }, discover = { _, _, _ ->
            paid++
            try { withContext(NonCancellable) { terminal.await() } } finally { cancellations++ }
        })
        bind(owner, "Signal"); runCurrent(); owner.discover(); runCurrent(); owner.cancelDiscovery(); runCurrent()
        assertEquals("normal", (owner.state.value.rows.single().row as SearchResultRow.Resolved).title)
        owner.bind(null, "Signal", PhoneSearchResultTab.Movies, SearchMediaFilters(), true)
        terminal.complete(result("Signal", row("late"))); runCurrent()
        assertTrue(owner.state.value.rows.isEmpty()); assertEquals(PhoneSearchPhase.Unavailable, owner.state.value.phase)
        assertEquals(1, paid); assertEquals(1, cancellations)
        owner.close()
    }
    @Test fun artworkDemandReachesLateRowsAndKeepsEveryVisibleImageWithinTheBound() {
        val rows = (0..9999).map { index -> PhoneSearchRow("row-$index", row("$index").copy(imageKey = ImageRequestKey("image-$index", BrowseImageCategory.Poster)), null) }
        val demand = PhoneSearchArtworkDemand(rows)
        val visible = (9000..9049).map { "row-$it" }
        val keys = demand.keys(visible)
        assertEquals(50, keys.size)
        assertEquals((9000..9049).map { "image-$it" }.toSet(), keys.map { it.iid }.toSet())
        assertTrue(demand.keys(listOf("stale-row")).isEmpty())
    }
    @Test fun grantRenewalKeepsDeliberateFiltersButAnotherAccountStartsWithItsOwnPresentation() = runTest {
        val filters = mutableListOf<SearchMediaFilters>()
        val owner = owner(search = { _, q, _, f -> filters += f; result(q, row("result")) })
        owner.bind(binding, "Signal", PhoneSearchResultTab.Movies, SearchMediaFilters(genres = listOf("Drama")), true); runCurrent()
        owner.invalidate()
        assertTrue(owner.state.value.rows.isEmpty())
        assertEquals(listOf("Drama"), owner.state.value.hardFilters.genres)
        owner.bind(binding.copy(route = binding.route.copy(epoch = 2)), "Signal", PhoneSearchResultTab.Movies, owner.state.value.hardFilters, true); runCurrent()
        assertEquals(listOf("Drama"), filters.last().genres)
        val other = binding.copy(scope = ServerCacheScope.from("http://search-owner.test", "another-owner"))
        owner.bind(other, "Signal", PhoneSearchResultTab.Movies, owner.state.value.hardFilters, true); runCurrent()
        assertTrue(filters.last().genres.isEmpty())
        owner.close()
    }
    @Test fun cancellingDiscoveryDuringNormalFirstPageOrAppendDoesNotRestoreADeadLoadingJob() = runTest {
        for (duringAppend in listOf(false, true)) {
            val pending = CompletableDeferred<MediaSearchOutcome>()
            var normal = 0
            var paid = 0
            val owner = owner(search = { _, q, cursor, _ ->
                normal++
                if (!duringAppend && normal == 1 || duringAppend && cursor != null) pending.await()
                else result(q, row("normal"), cursor = "next".takeIf { duringAppend })
            }, discover = { _, _, _ -> paid++; awaitCancellation() })
            bind(owner, "Signal"); runCurrent()
            if (duringAppend) { owner.loadMore(); runCurrent(); assertTrue(owner.state.value.appending) }
            owner.discover(); runCurrent(); owner.cancelDiscovery(); runCurrent()
            assertEquals(PhoneSearchPhase.Ready, owner.state.value.phase)
            assertFalse(owner.state.value.appending)
            assertEquals(1, owner.state.value.rows.size)
            assertEquals(1, paid)
            assertEquals(2, normal)
            if (duringAppend) assertTrue(owner.state.value.canLoadMore)
            owner.close()
        }
    }
    private fun TestScope.owner(
        search: suspend (ServerCacheScope, String, String?, SearchMediaFilters) -> MediaSearchOutcome,
        discover: suspend (ServerCacheScope, String, SearchMediaFilters) -> MediaSearchOutcome = { _, _, _ -> error("Inference must be explicit") },
    ) = PhoneSearchController(backgroundScope, search, discover, current = { true }, permitted = { _, _ -> true }, debounceMillis = 0)
    private fun bind(owner: PhoneSearchController, query: String, tab: PhoneSearchResultTab = PhoneSearchResultTab.Movies) =
        owner.bind(binding, query, tab, SearchMediaFilters(), true)
    private fun row(id: String, type: SearchMediaType = SearchMediaType.Movie, group: String = id) = SearchResultRow.Resolved(
        SearchMediaId(type, id), id, "", "library", null, null, SearchDetailTarget(type, id, "library"), group, type == SearchMediaType.Episode)
    private fun result(query: String, vararg rows: SearchResultRow, cursor: String? = null) = MediaSearchOutcome.Results(query, rows.toList(), false, cursor, totalGroups = 10)
}
