package com.ferrex.android.tv.ui

import com.ferrex.android.core.browse.CollectionViewMode
import com.ferrex.android.core.collections.CollectionAuthority
import com.ferrex.android.tv.ui.channels.TvCollectionLayoutState
import com.ferrex.android.tv.ui.channels.TvCurationViewModel
import com.ferrex.android.tv.ui.foundation.TvFocusRestorer
import androidx.compose.foundation.lazy.grid.LazyGridState
import org.junit.Assert.*
import org.junit.Test

class TvCurationRetentionTest {
    private val authority = CollectionAuthority("http://server", "viewer", "login", "grant", 7)

    @Test fun reorderedDirectoryKeepsItsCallerIndependentOfPreviewMemberFocus() {
        val owner = TvCurationViewModel()
        val views = owner.collections(authority)
        views.directoryFocus.record("directory", "destination:b")
        val member = TvCollectionLayoutState(TvFocusRestorer("preview:b"), LazyGridState(12, 28))
        member.focus.record("grid-cards", "episode:7:play")
        views.layouts.put(authority, "preview:b", CollectionViewMode.Wide, member)
        val recreated = owner.collections(authority)
        assertEquals("destination:b", recreated.directoryFocus.restoreItem("directory", listOf("destination:b", "destination:a"), "destination:a"))
        assertSame(member, recreated.layouts.get(authority, "preview:b", CollectionViewMode.Wide))
        assertEquals(12, member.grid.firstVisibleItemIndex)
        assertEquals(28, member.grid.firstVisibleItemScrollOffset)
    }

    @Test fun replacementGrantCannotRestorePreviousViewerFocusOrMemberPosition() {
        val owner = TvCurationViewModel()
        val previous = owner.collections(authority)
        previous.directoryFocus.record("directory", "private-collection")
        previous.layouts.put(authority, "preview:private", CollectionViewMode.Wide,
            TvCollectionLayoutState(TvFocusRestorer("private"), LazyGridState(5, 18)))
        val replacement = authority.copy(contentAccessEpoch = 8)
        val next = owner.collections(replacement)
        assertNotSame(previous, next)
        assertNull(next.directoryFocus.state.lastTarget(next.directoryFocus.screen))
        assertNull(next.layouts.get(replacement, "preview:private", CollectionViewMode.Wide))
        assertNotSame(next, owner.collections(null))
    }
}
