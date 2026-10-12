package com.ferrex.android.core.browse

import com.ferrex.android.core.collections.CollectionMediaId
import com.ferrex.android.core.library.*
import com.google.flatbuffers.FlatBufferBuilder
import ferrex.library.*
import ferrex.media.*
import ferrex.details.EnhancedSeriesDetails
import kotlinx.coroutines.test.*
import kotlinx.serialization.json.*
import org.junit.Assert.*
import org.junit.Test
import java.nio.ByteBuffer
import java.util.UUID

internal fun seriesFixtureBundle(library: String, ids: List<String>): ByteArray {
    val builder = FlatBufferBuilder(1024)
    val bundles = ids.map { id ->
        val title = builder.createString("Series $id")
        val overview = builder.createString("Canonical series overview")
        val firstAired = builder.createString("2016-09-19")
        EnhancedSeriesDetails.startEnhancedSeriesDetails(builder)
        EnhancedSeriesDetails.addOverview(builder, overview)
        EnhancedSeriesDetails.addFirstAirDate(builder, firstAired)
        val details = EnhancedSeriesDetails.endEnhancedSeriesDetails(builder)
        SeriesReference.startSeriesReference(builder)
        SeriesReference.addTitle(builder, title)
        SeriesReference.addDetails(builder, details)
        SeriesReference.addLibraryId(builder, UUID.fromString(library).toFlatBufferUuid(builder))
        SeriesReference.addId(builder, UUID.fromString(id).toFlatBufferUuid(builder))
        val reference = SeriesReference.endSeriesReference(builder)
        val media = Media.createMedia(builder, MediaVariant.SeriesReference, reference)
        val items = SeriesBundleData.createItemsVector(builder, intArrayOf(media))
        SeriesBundleData.startSeriesBundleData(builder)
        SeriesBundleData.addItems(builder, items)
        SeriesBundleData.addVersion(builder, 1uL)
        SeriesBundleData.addSeriesId(builder, UUID.fromString(id).toFlatBufferUuid(builder))
        SeriesBundleData.endSeriesBundleData(builder)
    }.toIntArray()
    builder.finish(SeriesBundleFetchResponse.createSeriesBundleFetchResponse(builder, SeriesBundleFetchResponse.createBundlesVector(builder, bundles)))
    return builder.sizedByteArray()
}

@OptIn(kotlinx.coroutines.ExperimentalCoroutinesApi::class)
class SeriesCatalogIndexTest {
    private fun response(binding: LibraryIndexBinding, request: LibraryCatalogRequest, ids: List<Int>, total: Int = ids.size): LibraryCatalogResponse {
        val movie = indexResponse(binding, request, ids, total)
        val query = movie.normalized_query!!
        return movie.copy(items = ids.map { LibraryCatalogEntry(CollectionMediaId("series", indexMovie(it)), request.library_id) },
            movies = emptyList(), series = ids.indices.toList(),
            counts = LibraryPartitionCounts(LibraryPartitionCount(0, 0), LibraryPartitionCount(total, ids.size)),
            normalized_query = JsonObject(query + ("filters" to JsonObject(query.getValue("filters").jsonObject + ("media_type" to JsonPrimitive("series"))))))
    }
    private fun library(ids: List<Int> = listOf(3, 4, 5)) = CachedSeriesLibrary(LibraryInfo(INDEX039_LIBRARY, "Series", LibraryKind.Series),
        SeriesLibraryAccessor(LibraryFlatBuffers.parseSeriesPayload(ByteBuffer.wrap(seriesFixtureBundle(INDEX039_LIBRARY, ids.map(::indexMovie)))).getOrThrow()))

    @Test fun seriesControlsUseTheSelectedScopeAndServerIdentityOrderForEverySupportedSort() = runTest {
        val binding = indexBinding(); val transport = FakeScopedIndexTransport(binding)
        transport.read = { b, request -> LibraryIndexResult.Success(response(b, request, listOf(5, 3, 4))) }
        val controller = LibraryIndexController(transport, StandardTestDispatcher(testScheduler))
        for (sort in SeriesSortMode.entries) {
            val result = controller.load(binding, library(), sort, SeriesFilterMode.All, null) as LibraryIndexResult.Success
            assertEquals(listOf(5, 3, 4).map(::indexMovie), result.value.cards.map { it.route.mediaId })
            assertEquals("series", transport.requests.last().filters.media_type)
            assertEquals(sort.endpointSort, transport.requests.last().filters.sort)
            assertEquals(sort.endpointOrder, transport.requests.last().filters.order)
            assertTrue(controller.admitted(result.value))
        }
        transport.read = { b, request -> LibraryIndexResult.Success(response(b, request, listOf(4), 3)) }
        val filtered = controller.load(binding, library(), SeriesSortMode.RatingDesc, SeriesFilterMode.HighRated, null) as LibraryIndexResult.Success
        assertEquals(ScalarRange(70, 100), transport.requests.last().filters.rating_range)
        assertEquals(listOf(indexMovie(4)), filtered.value.cards.map { it.route.mediaId })
    }
    @Test fun missingAndForeignSeriesCannotBecomeAnAppliedPartialResult() = runTest {
        val binding = indexBinding(); val transport = FakeScopedIndexTransport(binding)
        val controller = LibraryIndexController(transport, StandardTestDispatcher(testScheduler))
        transport.read = { b, request -> LibraryIndexResult.Success(response(b, request, listOf(3, 6, 4))) }
        assertEquals(LibraryIndexResult.Incomplete(3, 2, 1), controller.load(binding, library(), SeriesSortMode.TitleAsc, SeriesFilterMode.All, null))
        transport.read = { b, request -> LibraryIndexResult.Success(indexResponse(b, request)) }
        assertTrue(controller.load(binding, library(), SeriesSortMode.TitleAsc, SeriesFilterMode.All, null) is LibraryIndexResult.Failure)
        transport.read = { b, request -> LibraryIndexResult.Success(response(b, request, listOf(3, 4, 5))) }
        val foreign = CachedSeriesLibrary(LibraryInfo(INDEX039_LIBRARY, "Series", LibraryKind.Series),
            SeriesLibraryAccessor(LibraryFlatBuffers.parseSeriesPayload(ByteBuffer.wrap(seriesFixtureBundle(INDEX_SERVER, listOf(3, 4, 5).map(::indexMovie)))).getOrThrow()))
        assertTrue(controller.load(binding, foreign, SeriesSortMode.TitleAsc, SeriesFilterMode.All, null) is LibraryIndexResult.Failure)
    }
}
