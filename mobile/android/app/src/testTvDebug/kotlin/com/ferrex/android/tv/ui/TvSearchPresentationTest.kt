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
}
