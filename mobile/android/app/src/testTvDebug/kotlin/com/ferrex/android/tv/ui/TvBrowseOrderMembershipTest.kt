package com.ferrex.android.tv.ui

import com.ferrex.android.core.browse.BrowseMediaType
import com.ferrex.android.core.browse.BrowseSourceSurface
import com.ferrex.android.core.browse.LibraryBrowseQuery
import com.ferrex.android.core.browse.LibraryCatalogEntry
import com.ferrex.android.core.browse.LibraryIndexBinding
import com.ferrex.android.core.browse.LibraryIndexCapabilities
import com.ferrex.android.core.browse.LibraryIndexStamp
import com.ferrex.android.core.browse.LibraryPartitionCount
import com.ferrex.android.core.browse.MediaRouteArgs
import com.ferrex.android.core.browse.ResolvedLibraryQueryIndex
import com.ferrex.android.core.collections.CollectionMediaId
import com.ferrex.android.core.library.LibraryInfo
import com.ferrex.android.core.library.LibraryKind
import com.ferrex.android.navigation.RouteRestoreBinding
import com.ferrex.android.navigation.RouteRestoreIdentity
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test
import kotlin.random.Random

class TvBrowseOrderMembershipTest {
    @Test fun answersExactlyLikeScanningTheAdmittedOrder() {
        val random = Random(43)
        val libraries = listOf(uuid(900), uuid(901), uuid(902))
        val ids = (0 until 40).map { uuid(it) }
        val kinds = listOf("movie", "series")
        val entries = (0 until 120).map {
            LibraryCatalogEntry(CollectionMediaId(kinds.random(random), ids.random(random)), libraries.random(random))
        }.toMutableList()
        // One media identity owned by two libraries is two distinct memberships.
        entries += LibraryCatalogEntry(CollectionMediaId("movie", uuid(77)), libraries[0])
        entries += LibraryCatalogEntry(CollectionMediaId("movie", uuid(77)), libraries[1])
        val order = order(entries)
        val membership = TvBrowseOrderMembership()
        val types = listOf(BrowseMediaType.Movie, BrowseMediaType.Series, BrowseMediaType.Episode, BrowseMediaType.Unknown)
        val probes = (0 until 2_000).map {
            MediaRouteArgs(types.random(random), (ids + uuid(77) + "not-a-uuid").random(random),
                (libraries + listOf(null, uuid(903))).random(random), BrowseSourceSurface.LibraryGrid)
        } + listOf(
            route(BrowseMediaType.Movie, uuid(77), libraries[0]), route(BrowseMediaType.Movie, uuid(77), libraries[1]),
            route(BrowseMediaType.Movie, uuid(77), libraries[2]), route(BrowseMediaType.Movie, uuid(77), null),
        )
        var matched = 0
        probes.forEach { route ->
            val scanned = order.items.any {
                it.media_id.id == route.mediaId && it.media_id.kind == route.mediaType.routeValue && it.library_id == route.libraryId
            }
            if (scanned) matched++
            assertEquals(route.toString(), scanned, membership.contains(order, route) { true })
        }
        assertTrue("probes must exercise both answers", matched in 1 until probes.size)
        assertTrue(membership.contains(order, route(BrowseMediaType.Movie, uuid(77), libraries[1])) { true })
        assertFalse(membership.contains(order, route(BrowseMediaType.Movie, uuid(77), null)) { true })
    }

    @Test fun indexesOncePerOrderInstanceAndAgainAfterASwap() {
        val items = CountingList((0 until 10_000).map { LibraryCatalogEntry(CollectionMediaId("movie", uuid(it)), LIBRARY) })
        val first = order(items)
        val membership = TvBrowseOrderMembership()
        repeat(500) { i -> assertTrue(membership.contains(first, route(BrowseMediaType.Movie, uuid(i * 7), LIBRARY)) { true }) }
        assertFalse(membership.contains(first, route(BrowseMediaType.Series, uuid(3), LIBRARY)) { true })
        assertEquals(1, items.iterations)

        // An equal order is still a different live instance, so membership is rebuilt for it.
        val swapped = first.copy()
        repeat(500) { i -> assertTrue(membership.contains(swapped, route(BrowseMediaType.Movie, uuid(i), LIBRARY)) { true }) }
        assertEquals(2, items.iterations)
    }

    @Test fun neverIndexesAnOrderThatIsNotAdmitted() {
        val items = CountingList((0 until 100).map { LibraryCatalogEntry(CollectionMediaId("movie", uuid(it)), LIBRARY) })
        val order = order(items)
        val membership = TvBrowseOrderMembership()
        var gates = 0
        repeat(20) { assertFalse(membership.contains(order, route(BrowseMediaType.Movie, uuid(1), LIBRARY)) { gates++; false }) }
        assertEquals(20, gates)
        assertEquals(0, items.iterations)
        assertTrue(membership.contains(order, route(BrowseMediaType.Movie, uuid(1), LIBRARY)) { true })
        assertEquals(1, items.iterations)
    }

    /** Counts full passes over the order, the work the membership index must not repeat per card. */
    private class CountingList<T>(private val delegate: List<T>) : AbstractList<T>() {
        var iterations = 0
        override val size: Int get() = delegate.size
        override fun get(index: Int): T = delegate[index]
        override fun iterator(): Iterator<T> { iterations++; return delegate.iterator() }
    }

    private companion object {
        val LIBRARY = uuid(900)
        fun uuid(n: Int) = "00000000-0000-4000-8000-${n.toString().padStart(12, '0')}"
        fun route(type: BrowseMediaType, id: String, library: String?) = MediaRouteArgs(type, id, library, BrowseSourceSurface.LibraryGrid)
        fun order(items: List<LibraryCatalogEntry>): ResolvedLibraryQueryIndex {
            val binding = LibraryIndexBinding(RouteRestoreBinding(RouteRestoreIdentity("http://localhost:7777", uuid(1), "login", uuid(2)),
                "session", "grant", 3, setOf(LIBRARY)), 4, 5)
            return ResolvedLibraryQueryIndex(binding, LibraryInfo(LIBRARY, "Library", LibraryKind.Movies), LibraryBrowseQuery(),
                LibraryIndexCapabilities(false, false, emptyList(), emptyList(), 0), LibraryIndexStamp(uuid(1), uuid(2), 4, 5, 8, 9), items,
                LibraryPartitionCount(items.size, items.size), 1)
        }
    }
}
