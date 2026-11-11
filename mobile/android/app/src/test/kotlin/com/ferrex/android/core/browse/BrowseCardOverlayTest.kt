package com.ferrex.android.core.browse

import com.ferrex.android.core.contentaccess.lapse

import com.ferrex.android.core.collections.CardSummaryFacts
import com.ferrex.android.core.collections.CollectionCardSummary
import com.ferrex.android.core.collections.CollectionMediaId
import com.ferrex.android.core.contentaccess.ContentAccessAuthority
import com.ferrex.android.core.contentaccess.verifiedTestScope
import com.ferrex.android.core.image.BackdropImageSize
import com.ferrex.android.core.library.*
import org.junit.After
import org.junit.Assert.*
import org.junit.Test

/** The overlay must equal the full movieIndexCards/seriesIndexCards rebuild after every summary batch. */
class BrowseCardOverlayTest {
    private val scope = verifiedTestScope("http://server", INDEX_ACCOUNT, listOf(INDEX039_LIBRARY))
    private val binding = indexBinding().let { b -> b.copy(route = b.route.copy(
        grantKey = requireNotNull(scope.authorizationKey), epoch = scope.authorizationEpoch)) }
    private val cache = index039Library()
    private val other = "660a93a4-1098-54e1-a98b-a2a34a4c19be"

    @After fun revokeFixtureAuthority() { ContentAccessAuthority.lapse() }

    private fun order(library: LibraryInfo, items: List<LibraryCatalogEntry>) = ResolvedLibraryQueryIndex(binding, library,
        LibraryBrowseQuery(), indexCapabilities(), LibraryIndexStamp(INDEX_ACCOUNT, INDEX_SERVER, 1, 1, 4, 2), items,
        LibraryPartitionCount(items.size, items.size), 1)

    /** Cached fixture movies first (archive fast path), then identities only summaries can describe. */
    private fun movieItems(count: Int): List<LibraryCatalogEntry> {
        val cached = (0 until cache.accessor.movieCount).map { cache.accessor.movieAt(it)!!.id.toUuidString() }
        val ids = (cached + (1..count).map { indexMovie(10_000 + it) }).take(count)
        return ids.map { LibraryCatalogEntry(CollectionMediaId("movie", it), INDEX039_LIBRARY) }
    }

    private fun summary(entry: LibraryCatalogEntry, variant: Int): CollectionCardSummary = when (variant % 5) {
        // Another library's summary for this identity must not decorate this position.
        3 -> CollectionCardSummary(entry.media_id, other, CardSummaryFacts("Foreign $variant"))
        // A resolved identity without facts renders as unavailable, not loading.
        4 -> CollectionCardSummary(entry.media_id, entry.library_id, null)
        else -> CollectionCardSummary(entry.media_id, entry.library_id, CardSummaryFacts("Title $variant ${entry.media_id.id}", 2000 + variant,
            poster_iid = INDEX_ACCOUNT, backdrop_iid = INDEX_SERVER))
    }

    /** Same retention as MediaCardSummaryController: insertion order, oldest evicted beyond 256 entries. */
    private fun publish(previous: Map<CollectionMediaId, CollectionCardSummary>, batch: List<CollectionCardSummary>) =
        LinkedHashMap(previous).also { retained ->
            batch.forEach { retained[it.media_id] = it }
            while (retained.size > 256) retained.remove(retained.keys.first())
        }

    private fun expectedMovies(order: ResolvedLibraryQueryIndex, summaries: Map<CollectionMediaId, CollectionCardSummary>, size: BackdropImageSize?) =
        movieIndexCards(order.library, order.items, summaries, cache.takeIf { order.binding.matchesCache(scope) }, size)

    @Test fun movieOverlayMatchesFullRebuildAcrossBatchesReplacementAndEviction() {
        val library = cache.library
        val items = movieItems(700); val order = order(library, items)
        var calls = 0
        val overlay = LibraryIndexCardOverlay(movieCard = { l, e, s, c, b -> calls++; movieIndexCard(l, e, s, c, b) })
        var summaries: Map<CollectionMediaId, CollectionCardSummary> = emptyMap()
        var previous = overlay.cards(order, summaries, cache, null, scope, BackdropImageSize.W780)
        assertEquals(expectedMovies(order, summaries, BackdropImageSize.W780), previous)
        assertEquals(items.size, calls)
        assertTrue(previous.any { it.title == "Loading movie…" } && previous.any { it.title != "Loading movie…" })
        for (batch in 0 until 12) {
            // 50 new identities per viewport, plus a replaced summary for one identity already retained.
            val fresh = items.subList(batch * 50, batch * 50 + 50).mapIndexed { i, entry -> summary(entry, batch + i) }
            val replaced = summaries.keys.lastOrNull()?.let { id -> listOf(summary(items.first { it.media_id == id }, batch + 7)) }.orEmpty()
            val next = publish(summaries, fresh + replaced)
            val changed = (next.keys + summaries.keys).filter { next[it] != summaries[it] }.toSet()
            calls = 0
            val cards = overlay.cards(order, next, cache, null, scope, BackdropImageSize.W780)
            assertEquals(expectedMovies(order, next, BackdropImageSize.W780), cards)
            assertEquals(changed.size, calls)
            items.indices.filter { items[it].media_id !in changed }.forEach { assertSame(previous[it], cards[it]) }
            summaries = next; previous = cards
        }
        assertEquals(256, summaries.size) // 600 published identities: eviction removed the oldest 344.
        assertTrue(previous.any { it.title == "Movie unavailable" })
        // An equal but new map instance changes nothing.
        calls = 0
        assertSame(previous, overlay.cards(order, LinkedHashMap(summaries), cache, null, scope, BackdropImageSize.W780))
        assertEquals(0, calls)
    }

    @Test fun baseInputChangesRecomputeEveryPosition() {
        val items = movieItems(120); val order = order(cache.library, items)
        var calls = 0
        val overlay = LibraryIndexCardOverlay(movieCard = { l, e, s, c, b -> calls++; movieIndexCard(l, e, s, c, b) })
        val summaries = publish(emptyMap(), items.take(30).mapIndexed { i, e -> summary(e, i) })
        overlay.cards(order, emptyMap(), cache, null, scope, null)
        for ((label, run) in listOf<Pair<String, () -> List<LibraryMediaCard>>>(
            "backdrop" to { overlay.cards(order, summaries, cache, null, scope, BackdropImageSize.W1280) },
            "order copy" to { overlay.cards(order.copy(), summaries, cache, null, scope, BackdropImageSize.W1280) },
            "cache scope" to { overlay.cards(order, summaries, cache, null, null, BackdropImageSize.W1280) },
            "cache identity" to { overlay.cards(order, summaries, index039Library(), null, null, BackdropImageSize.W1280) },
        )) {
            calls = 0; run(); assertEquals(label, items.size, calls)
        }
        assertEquals(movieIndexCards(cache.library, items, summaries, null, BackdropImageSize.W1280),
            overlay.cards(order, summaries, cache, null, null, BackdropImageSize.W1280))
    }

    @Test fun duplicateMediaIdsUpdateEveryPosition() {
        val unique = movieItems(60)
        val items = unique + unique[3] + unique.take(5) + unique[3]
        val order = order(cache.library, items)
        val overlay = LibraryIndexCardOverlay()
        val first = overlay.cards(order, emptyMap(), cache, null, scope, null)
        assertEquals(expectedMovies(order, emptyMap(), null), first)
        val summaries = publish(emptyMap(), listOf(summary(unique[3], 0), summary(unique[40], 1)))
        val cards = overlay.cards(order, summaries, cache, null, scope, null)
        assertEquals(expectedMovies(order, summaries, null), cards)
        assertEquals(4, cards.count { it.title.startsWith("Title 0 ") })
        assertEquals(items.map(::libraryEntryKey), cards.map { it.stableKey })
        val evicted = overlay.cards(order, publish(emptyMap(), listOf(summary(unique[40], 1))), cache, null, scope, null)
        assertEquals(first.filterIndexed { i, _ -> items[i] == unique[3] }, evicted.filterIndexed { i, _ -> items[i] == unique[3] })
    }

    @Test fun seriesOverlayKeepsMismatchedLibraryAndPresenceFallbacks() {
        val library = LibraryInfo(INDEX039_LIBRARY, "Series", LibraryKind.Series)
        val items = (1..400).map { LibraryCatalogEntry(CollectionMediaId("series", indexMovie(it)), INDEX039_LIBRARY) }
        val order = order(library, items)
        val overlay = LibraryIndexCardOverlay()
        var summaries: Map<CollectionMediaId, CollectionCardSummary> = emptyMap()
        assertEquals(seriesIndexCards(library, items, summaries, null, null), overlay.cards(order, summaries, null, null, scope, null))
        for (batch in 0 until 7) {
            summaries = publish(summaries, items.subList(batch * 50, batch * 50 + 50).mapIndexed { i, e -> summary(e, batch + i) })
            assertEquals(seriesIndexCards(library, items, summaries, null, null), overlay.cards(order, summaries, null, null, scope, null))
        }
        val cards = overlay.cards(order, summaries, null, null, scope, null)
        assertTrue(cards.any { it.title == "Series unavailable" } && cards.any { it.title == "Loading series…" } && cards.any { it.title.startsWith("Title") })
        assertEquals(items.map(::seriesEntryKey), cards.map { it.stableKey })
    }

    @Test fun emptyOrdersAndOtherKindsHaveNoCards() {
        val overlay = LibraryIndexCardOverlay()
        assertEquals(emptyList<LibraryMediaCard>(), overlay.cards(null, emptyMap(), cache, null, scope, null))
        val empty = order(cache.library, emptyList())
        assertEquals(emptyList<LibraryMediaCard>(), overlay.cards(empty, emptyMap(), cache, null, scope, null))
        val items = movieItems(10)
        val music = order(LibraryInfo(INDEX039_LIBRARY, "Other", LibraryKind.Unknown), items)
        assertEquals(emptyList<LibraryMediaCard>(), overlay.cards(music, publish(emptyMap(), items.map { summary(it, 0) }), cache, null, scope, null))
    }
}
