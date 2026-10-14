package com.ferrex.android.tv.ui

import android.app.Application
import androidx.compose.foundation.lazy.LazyListState
import com.ferrex.android.core.library.ServerCacheScope
import com.ferrex.android.core.search.*
import com.ferrex.android.tv.ui.search.tvSearchPresentation
import com.ferrex.android.ui.search.*
import org.junit.Assert.*
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config

@RunWith(RobolectricTestRunner::class)
@Config(manifest = Config.NONE, application = Application::class, sdk = [28])
class TvSearchPresentationTest {
    @Test fun adapterKeepsOwnerViewportAdmittedRowsAndTypedCursor() {
        val row = SearchResultRow.Resolved(SearchMediaId(SearchMediaType.Movie, "movie"), "Arrival", "2016", "library",
            null, null, SearchDetailTarget(SearchMediaType.Movie, "movie", "library"))
        val extra = row.copy(sourceId = SearchMediaId(SearchMediaType.Movie, "other"), title = "Not in admitted tab")
        val admitted = PhoneSearchRow("search:owner:movie", row, null)
        val list = LazyListState(7, 19)
        var opened: String? = null; var visible: List<String>? = null; var loads = 0
        val state = PhoneSearchState(identityKey = "bound", generation = 4, query = "Arrival", phase = PhoneSearchPhase.Ready,
            rows = listOf(admitted), outcome = MediaSearchOutcome.Results("Arrival", listOf(row, extra), false, "typed-cursor"),
            nextCursor = "typed-cursor", canLoadMore = true, canRetry = true)
        val actions = PhoneSearchActions({}, {}, {}, {}, {}, { loads++ }, {}, {}, {}, { opened = it }, { visible = it })
        val shared = PhoneSearchPresentation(state, actions, list,
            PhoneSearchArtwork("bound", ServerCacheScope.from("https://fixture.invalid", "viewer"), null) { null })
        val tv = tvSearchPresentation(shared)
        assertSame(list, tv.list)
        assertEquals(7, tv.list.firstVisibleItemIndex); assertEquals(19, tv.list.firstVisibleItemScrollOffset)
        assertEquals(listOf(row), (tv.uiState as TvSearchUiState.Loaded).outcome.let { it as MediaSearchOutcome.Results }.rows)
        assertEquals(admitted.key, tv.rowKey(row))
        tv.actions.open(row.target); assertEquals(admitted.key, opened)
        tv.actions.visibleRows(listOf(admitted.key)); assertEquals(listOf(admitted.key), visible)
        tv.actions.loadMore("obsolete-cursor"); assertEquals(0, loads)
        tv.actions.loadMore("typed-cursor"); assertEquals(1, loads)
    }
    @Test fun sameEpisodeInDirectAndGroupedContextKeepsExactOwnerRowsAndCaller() {
        val direct = SearchResultRow.Resolved(SearchMediaId(SearchMediaType.Episode, "episode"), "Pilot", "S01 E01", "library",
            null, null, SearchDetailTarget(SearchMediaType.Episode, "episode", "library"))
        val grouped = direct.copy(groupId = "series-context", isEpisodeMatch = true)
        // These are distinct admitted contexts in the shared controller's key contract.
        val a = PhoneSearchRow("search:owner:direct", direct, null)
        val b = PhoneSearchRow("search:owner:grouped", grouped, null)
        var opened: String? = null
        val state = PhoneSearchState(identityKey = "bound", generation = 4, query = "Pilot", phase = PhoneSearchPhase.Ready,
            resultTab = PhoneSearchResultTab.Series, rows = listOf(a, b),
            outcome = MediaSearchOutcome.Results("Pilot", listOf(direct, grouped), false, null))
        val actions = PhoneSearchActions({}, {}, {}, {}, {}, {}, {}, {}, {}, { opened = it }, {})
        val tv = tvSearchPresentation(PhoneSearchPresentation(state, actions, LazyListState(),
            PhoneSearchArtwork("bound", ServerCacheScope.from("https://fixture.invalid", "viewer"), null) { null }))
        assertEquals(direct.searchStableKey(), grouped.searchStableKey())
        assertEquals(listOf(a.key, b.key), tv.rows.map(tv.rowKey))
        assertSame(a, tv.materialRow(direct)); assertSame(b, tv.materialRow(grouped))
        tv.actions.openRow!!.invoke(grouped); assertEquals(b.key, opened)
        tv.actions.openRow!!.invoke(direct); assertEquals(a.key, opened)
        opened = null
        tv.actions.open(direct.target); assertNull(opened) // A bare target cannot choose its caller context.
        tv.actions.openRow!!.invoke(grouped.copy(groupId = "not-admitted")); assertNull(opened)
    }

}
