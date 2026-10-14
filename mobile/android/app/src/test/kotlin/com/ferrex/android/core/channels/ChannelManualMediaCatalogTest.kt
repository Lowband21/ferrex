package com.ferrex.android.core.channels

import com.ferrex.android.core.api.ApiResult
import com.ferrex.android.core.collections.*
import com.ferrex.android.core.contentaccess.verifiedTestScope
import com.ferrex.android.core.image.BrowseImageCategory
import com.ferrex.android.core.library.*
import com.google.flatbuffers.FlatBufferBuilder
import ferrex.details.EpisodeDetails
import ferrex.library.MediaBatchData
import ferrex.library.SeriesBundleData
import ferrex.media.*
import java.nio.ByteBuffer
import java.util.UUID
import kotlinx.coroutines.test.*
import org.junit.Assert.*
import org.junit.Test

private fun manualMovieCache(): MovieLibraryAccessor {
    val b = FlatBufferBuilder(1024)
    val rows = listOf(Triple(CH_MEDIA, CH_CHANNEL, "A Movie"), Triple(CH_OPERATION, CH_CHANNEL, "B Movie"), Triple(CH_VIEWING, CH_SESSION, "Restricted"))
    val media = rows.map { (id, library, title) ->
        val text = b.createString(title); MovieReference.startMovieReference(b)
        MovieReference.addTitle(b, text); MovieReference.addLibraryId(b, UUID.fromString(library).toFlatBufferUuid(b))
        MovieReference.addId(b, UUID.fromString(id).toFlatBufferUuid(b))
        Media.createMedia(b, MediaVariant.MovieReference, MovieReference.endMovieReference(b))
    }.toIntArray()
    val items = MediaBatchData.createItemsVector(b, media); b.finish(MediaBatchData.createMediaBatchData(b, 0u, 1uL, items))
    return MovieLibraryAccessor(LibraryFlatBuffers.parseMoviePayload(ByteBuffer.wrap(b.sizedByteArray()), 0).getOrThrow())
}
private fun manualEpisodeCache(): SeriesLibraryAccessor {
    val b = FlatBufferBuilder(1024); val title = b.createString("Distant City")
    SeriesReference.startSeriesReference(b); SeriesReference.addTitle(b, title)
    SeriesReference.addLibraryId(b, UUID.fromString(CH_SOURCE).toFlatBufferUuid(b)); SeriesReference.addId(b, UUID.fromString(CH_TURN).toFlatBufferUuid(b))
    val series = Media.createMedia(b, MediaVariant.SeriesReference, SeriesReference.endSeriesReference(b))
    val name = b.createString("The Arrival"); EpisodeDetails.startEpisodeDetails(b); EpisodeDetails.addName(b, name)
    EpisodeDetails.addPrimaryStillIid(b, UUID.fromString(CH_OPERATION).toFlatBufferUuid(b)); val details = EpisodeDetails.endEpisodeDetails(b)
    EpisodeReference.startEpisodeReference(b); EpisodeReference.addDetails(b, details)
    EpisodeReference.addLibraryId(b, UUID.fromString(CH_SOURCE).toFlatBufferUuid(b)); EpisodeReference.addId(b, UUID.fromString(CH_OCCURRENCE).toFlatBufferUuid(b))
    EpisodeReference.addSeriesId(b, UUID.fromString(CH_TURN).toFlatBufferUuid(b)); EpisodeReference.addSeasonId(b, UUID.fromString(CH_VIEWING).toFlatBufferUuid(b))
    EpisodeReference.addSeasonNumber(b, 2.toUShort()); EpisodeReference.addEpisodeNumber(b, 4.toUShort())
    val episode = Media.createMedia(b, MediaVariant.EpisodeReference, EpisodeReference.endEpisodeReference(b))
    val items = SeriesBundleData.createItemsVector(b, intArrayOf(series, episode)); SeriesBundleData.startSeriesBundleData(b)
    SeriesBundleData.addSeriesId(b, UUID.fromString(CH_TURN).toFlatBufferUuid(b)); SeriesBundleData.addVersion(b, 1uL); SeriesBundleData.addItems(b, items)
    b.finish(SeriesBundleData.endSeriesBundleData(b))
    return SeriesLibraryAccessor(LibraryFlatBuffers.parseSeriesPayload(ByteBuffer.wrap(b.sizedByteArray()), CH_TURN).getOrThrow())
}
@OptIn(kotlinx.coroutines.ExperimentalCoroutinesApi::class)
class ChannelManualMediaCatalogTest {
    @Test fun realCachedMovieAndEpisodeReadsRetainIdentityAndRejectOtherLibrariesOrChangedGrant() = runTest {
        val original = channelBinding(); val scope = verifiedTestScope(original.origin, original.route.identity.accountId, listOf(CH_CHANNEL, CH_SOURCE))
        val binding = original.copy(route = original.route.copy(grantKey = scope.authorizationKey!!, epoch = scope.authorizationEpoch,
            permittedLibraries = setOf(CH_CHANNEL, CH_SOURCE)))
        val movies = LibraryInfo(CH_CHANNEL, "Movies", LibraryKind.Movies); val series = LibraryInfo(CH_SOURCE, "Series", LibraryKind.Series)
        var state = LibraryRepositoryState(scope, listOf(movies, series), movieLibraries = listOf(CachedMovieLibrary(movies, manualMovieCache())),
            seriesLibraries = listOf(CachedSeriesLibrary(series, manualEpisodeCache())))
        var current = true; var reads = 0; var replaceDuringRead = false
        val collections = object : CollectionTransport {
            override suspend fun directory(authority: CollectionAuthority): ApiResult<List<CollectionSummary>> = error("no directory fetch")
            override suspend fun destinations(authority: CollectionAuthority) = directory(authority)
            override suspend fun snapshot(authority: CollectionAuthority, collectionId: String): ApiResult<CollectionSnapshot> = error("no membership read")
            override suspend fun add(authority: CollectionAuthority, collectionId: String, request: CollectionAddRequest): ApiResult<CollectionAddResponse> = error("no write")
            override suspend fun remove(authority: CollectionAuthority, collectionId: String, request: CollectionRemoveRequest): ApiResult<CollectionRemoveResponse> = error("no write")
        }
        val reader = ReadOnlyChannelSources(collections, { reads++; if (replaceDuringRead) current = false; state }, { current }, StandardTestDispatcher(testScheduler))
        val query = ChannelManualMediaQuery(ChannelManualMediaKind.Movies, CH_CHANNEL, limit = 1)
        val first = reader.readManualMedia(binding, query) as ChannelResult.Success
        assertEquals(2, first.value.matchingCount); assertEquals(1, first.value.nextOffset)
        assertEquals(CollectionMediaId("movie", CH_MEDIA), first.value.items.single().mediaId)
        assertEquals(ChannelSourceCoverage.CachedOnly, first.value.coverage)
        val second = reader.readManualMedia(binding, query.copy(offset = 1)) as ChannelResult.Success
        assertEquals("B Movie", second.value.items.single().title); assertNull(second.value.nextOffset)
        assertTrue((reader.readManualMedia(binding, query.copy(text = "Restricted")) as ChannelResult.Success).value.items.isEmpty())
        val episodes = reader.readManualMedia(binding, ChannelManualMediaQuery(ChannelManualMediaKind.Episodes, CH_SOURCE, CH_TURN)) as ChannelResult.Success
        val item = episodes.value.items.single()
        assertEquals(CollectionMediaId("episode", CH_OCCURRENCE), item.mediaId); assertEquals("The Arrival", item.title)
        assertEquals("Distant City", item.seriesTitle); assertEquals(2, item.seasonNumber); assertEquals(4, item.episodeNumber)
        val image = item.imageKey!!
        assertEquals(BrowseImageCategory.Episode, image.category); assertEquals(CH_OPERATION, image.iid)
        val before = reads
        assertTrue(reader.readManualMedia(binding, query.copy(libraryId = CH_SESSION)) is ChannelResult.Failure); assertEquals(before, reads)
        state = state.copy(scope = verifiedTestScope(original.origin, original.route.identity.accountId, listOf(CH_CHANNEL)))
        assertTrue(reader.readManualMedia(binding, query) is ChannelResult.Failure) // Old memo cannot survive changed grant metadata.
        state = state.copy(scope = scope); replaceDuringRead = true
        assertTrue(reader.readManualMedia(binding, query) is ChannelResult.Failure)
    }
}
