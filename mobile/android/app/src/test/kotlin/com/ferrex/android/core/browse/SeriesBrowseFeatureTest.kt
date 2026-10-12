package com.ferrex.android.core.browse

import com.ferrex.android.core.api.ApiResult
import com.ferrex.android.core.collections.*
import com.ferrex.android.core.detail.DetailLoadResult
import com.ferrex.android.core.library.*
import kotlinx.coroutines.test.runTest
import kotlinx.serialization.json.*
import org.junit.Assert.*
import org.junit.Test

class SeriesBrowseFeatureTest {
    @Test fun cold414SeriesBrowseUsesOnlyScopedIdentitiesAndVisibleSummariesWithoutArchiveCoverage() = runTest {
        val binding = indexBinding()
        val transport = FakeScopedIndexTransport(binding)
        transport.read = { b, request ->
            val movie = indexResponse(b, request, (1..414).toList())
            LibraryIndexResult.Success(movie.copy(items = movie.items.map { it.copy(media_id = CollectionMediaId("series", it.media_id.id)) },
                movies = emptyList(), series = (0 until 414).toList(),
                counts = LibraryPartitionCounts(LibraryPartitionCount(0, 0), LibraryPartitionCount(414, 414)),
                normalized_query = JsonObject(movie.normalized_query!! + ("filters" to JsonObject(movie.normalized_query.getValue("filters").jsonObject + ("media_type" to JsonPrimitive("series")))))))
        }
        val summaryReads = mutableListOf<List<CollectionMediaId>>()
        val resolver = object : CollectionOccurrenceResolver {
            override suspend fun resolve(authority: CollectionAuthority, id: CollectionMediaId): ApiResult<DetailLoadResult> = error("Browse must not fetch full references or episode bundles")
            override suspend fun resolveCards(authority: CollectionAuthority, ids: List<CollectionMediaId>): ApiResult<List<CollectionCardSummary>> {
                summaryReads += ids
                return ApiResult.Success(ids.map { CollectionCardSummary(it, INDEX039_LIBRARY, CardSummaryFacts("Canonical ${it.id}", 2016, "Retained synopsis", INDEX_ACCOUNT, INDEX_SERVER)) })
            }
        }
        val feature = SeriesBrowseFeature(transport, resolver)
        try {
            feature.load(binding, LibraryInfo(INDEX039_LIBRARY, "Series", LibraryKind.Series), SeriesSortMode.TitleAsc, SeriesFilterMode.All)
            val order = feature.state.value.order!!
            assertEquals(414, order.items.size)
            assertEquals("series", transport.requests.single().filters.media_type)
            feature.loadVisible(order, emptyList())
            assertEquals(24, summaryReads.single().size)
            val first = seriesIndexCards(order, feature.currentSummaries(order).cards, null, null)
            assertEquals(414, first.size)
            assertNotNull(first.first().imageKey)
            assertEquals("Loading series…", first.last().title)
            val lastKey = first.last().stableKey
            feature.loadVisible(order, listOf(lastKey))
            assertTrue(summaryReads.all { it.size <= 50 })
            assertTrue(summaryReads.flatten().distinct().size < 50)
            val last = seriesIndexCards(order, feature.currentSummaries(order).cards, null, null).last()
            assertEquals(lastKey, last.stableKey)
            assertEquals(indexMovie(414), last.route.mediaId)
            assertNotNull(last.imageKey)
            assertEquals(order, feature.state.value.order) // Card hydration cannot change membership/order or the Back anchor.
        } finally { feature.close() }
    }
}
