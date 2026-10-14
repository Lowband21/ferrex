package com.ferrex.android.core.collections

import com.ferrex.android.core.browse.LibraryIndexBinding
import com.ferrex.android.core.search.*
import com.ferrex.android.navigation.*
import com.ferrex.android.ui.collections.collectionAddTargetFromSearch
import org.junit.Assert.*
import org.junit.Test

class CollectionAddSourceIdentityTest {
    @Test fun seasonAndEpisodeAddUseLogicalOccurrenceRatherThanTheParentDetailsRoute() {
        val index = LibraryIndexBinding(RouteRestoreBinding(RouteRestoreIdentity("http://localhost:7777", uuid(1), "login", uuid(2)),
            "session", "grant", 3, setOf(uuid(3))), 4, 5)
        val binding = CollectionAuthoringBinding(CollectionAuthority(index.origin, uuid(1), "session", "grant", 3), index)
        for (kind in listOf(SearchMediaType.Season, SearchMediaType.Episode)) {
            val row = SearchResultRow.Resolved(SearchMediaId(kind, uuid(10)), "Actual source", "", uuid(3), null, null,
                SearchDetailTarget(SearchMediaType.Series, uuid(11), uuid(3)))
            val target = requireNotNull(collectionAddTargetFromSearch(binding, row) { true })
            assertEquals(CollectionMediaId(kind.routeSegment, uuid(10)), target.mediaId)
            assertNotEquals(row.target.mediaId, target.mediaId.id)
            assertNull(collectionAddTargetFromSearch(binding, row) { false })
            assertNull(collectionAddTargetFromSearch(binding, row.copy(libraryId = uuid(99))) { true })
        }
    }
    private fun uuid(n: Int) = "00000000-0000-4000-8000-${n.toString().padStart(12, '0')}"
}
