package com.ferrex.android.qa

import com.ferrex.android.core.collections.CollectionMediaId
import com.ferrex.android.core.contentaccess.ContentAccessAuthority
import com.ferrex.android.core.contentaccess.ContentAccessSnapshot
import com.ferrex.android.core.library.*
import com.google.flatbuffers.FlatBufferBuilder
import ferrex.common.LibraryType
import ferrex.details.EnhancedMovieDetails
import ferrex.details.EnhancedSeriesDetails
import ferrex.details.GenreInfo
import ferrex.library.*
import ferrex.media.*
import kotlinx.serialization.json.*
import java.util.UUID
import java.time.Instant

/** Explicit short-lived grant for the isolated debug process and its two authored libraries. */
internal fun collectionSaveQaScope(serverUrl: String, userId: String, libraries: List<LibraryInfo>): ServerCacheScope {
    require(java.net.URI(serverUrl).host?.endsWith(".invalid") == true)
    val now = Instant.now()
    // As the connection host publishes a verified grant (epoch 1, the QA session's).
    ContentAccessAuthority.publish(serverUrl, userId, ContentAccessSnapshot(
        accountId = userId,
        serverId = "636f6c6c-7361-7000-8000-000000000998",
        policyRevision = 1,
        corpusRevision = 1,
        permittedLibraryIds = libraries.map { it.id },
        verifiedAt = now.toString(),
        expiresAt = now.plusSeconds(3600).toString(),
    ), epoch = 1)
    return ServerCacheScope.from(serverUrl, userId)
}

@OptIn(ExperimentalUnsignedTypes::class)
internal class CollectionSaveQaLibrary(private val rows: List<JsonObject>, private val libraries: List<LibraryInfo>) : LibrarySyncTransport {
    override suspend fun fetchLibraries() = LibrarySyncResult.Success(libraryBytes())
    override suspend fun syncMovieBatches(libraryId: String, cachedVersions: Map<Int, Long>) = LibrarySyncResult.Success(MovieBatchSyncPlan(if (cachedVersions[1] == 1L) emptyList() else listOf(1), emptyList(), mapOf(1 to 1L)))
    override suspend fun fetchMovieBatch(libraryId: String, batchId: Int) = LibrarySyncResult.Success(movieBytes())
    override suspend fun syncSeriesBundles(libraryId: String, cachedVersions: Map<String, Long>): LibrarySyncResult<SeriesBundleSyncPlan> {
        val ids = rows.filter { it.kind() == "series" }.map { mediaId(it).id }
        return LibrarySyncResult.Success(SeriesBundleSyncPlan(ids.filter { cachedVersions[it] != 1L }, emptyList(), ids.associateWith { 1L }))
    }
    override suspend fun fetchSeriesBundles(libraryId: String, seriesIds: List<String>) = LibrarySyncResult.Success(seriesBytes(seriesIds))
    private fun libraryBytes(): ByteArray {
        val b = FlatBufferBuilder(512)
        val offsets = libraries.map { info ->
            val name = b.createString(info.name)
            Library.startLibrary(b); Library.addName(b, name)
            Library.addLibraryType(b, if (info.kind == LibraryKind.Movies) LibraryType.Movies else LibraryType.Series)
            Library.addId(b, UUID.fromString(info.id).toFlatBufferUuid(b)); Library.endLibrary(b)
        }.toIntArray()
        b.finish(LibraryList.createLibraryList(b, LibraryList.createItemsVector(b, offsets)))
        return b.sizedByteArray()
    }
    private fun movieBytes(): ByteArray {
        val b = FlatBufferBuilder(8192)
        val offsets = rows.filter { it.kind() == "movie" }.map { row ->
            val title = b.createString(row.text("title"))
            val overview = b.createString(row.text("overview"))
            val year = b.createString(row.text("year"))
            val genres = EnhancedMovieDetails.createGenresVector(b, row.getValue("genres").jsonArray.map { GenreInfo.createGenreInfo(b, 0uL, b.createString(it.jsonPrimitive.content)) }.toIntArray())
            EnhancedMovieDetails.startEnhancedMovieDetails(b)
            EnhancedMovieDetails.addTitle(b, title); EnhancedMovieDetails.addOverview(b, overview)
            EnhancedMovieDetails.addReleaseDate(b, year); EnhancedMovieDetails.addGenres(b, genres)
            row["runtime_minutes"]?.jsonPrimitive?.intOrNull?.let { EnhancedMovieDetails.addRuntime(b, it.toUInt()) }
            EnhancedMovieDetails.addPrimaryPosterIid(b, UUID.fromString(posterId(row)).toFlatBufferUuid(b))
            val details = EnhancedMovieDetails.endEnhancedMovieDetails(b)
            MovieReference.startMovieReference(b)
            MovieReference.addTitle(b, title); MovieReference.addDetails(b, details); MovieReference.addBatchId(b, 1u)
            MovieReference.addLibraryId(b, UUID.fromString(libraries.first().id).toFlatBufferUuid(b))
            MovieReference.addId(b, UUID.fromString(mediaId(row).id).toFlatBufferUuid(b))
            Media.createMedia(b, MediaVariant.MovieReference, MovieReference.endMovieReference(b))
        }.toIntArray()
        val batch = MediaBatchData.createMediaBatchData(b, 1u, 1uL, MediaBatchData.createItemsVector(b, offsets))
        b.finish(BatchFetchResponse.createBatchFetchResponse(b, BatchFetchResponse.createBatchesVector(b, intArrayOf(batch))))
        return b.sizedByteArray()
    }
    private fun seriesBytes(seriesIds: List<String>): ByteArray {
        val b = FlatBufferBuilder(8192)
        val bundles = rows.filter { it.kind() == "series" && mediaId(it).id in seriesIds }.map { row ->
            val title = b.createString(row.text("title"))
            val overview = b.createString(row.text("overview"))
            val year = b.createString(row.text("year"))
            val genres = EnhancedSeriesDetails.createGenresVector(b, row.getValue("genres").jsonArray.map { GenreInfo.createGenreInfo(b, 0uL, b.createString(it.jsonPrimitive.content)) }.toIntArray())
            EnhancedSeriesDetails.startEnhancedSeriesDetails(b)
            EnhancedSeriesDetails.addName(b, title); EnhancedSeriesDetails.addOverview(b, overview)
            EnhancedSeriesDetails.addFirstAirDate(b, year); EnhancedSeriesDetails.addGenres(b, genres)
            EnhancedSeriesDetails.addPrimaryPosterIid(b, UUID.fromString(posterId(row)).toFlatBufferUuid(b))
            val details = EnhancedSeriesDetails.endEnhancedSeriesDetails(b)
            SeriesReference.startSeriesReference(b); SeriesReference.addTitle(b, title); SeriesReference.addDetails(b, details)
            SeriesReference.addLibraryId(b, UUID.fromString(libraries.last().id).toFlatBufferUuid(b))
            SeriesReference.addId(b, UUID.fromString(mediaId(row).id).toFlatBufferUuid(b))
            val media = Media.createMedia(b, MediaVariant.SeriesReference, SeriesReference.endSeriesReference(b))
            val items = SeriesBundleData.createItemsVector(b, intArrayOf(media))
            SeriesBundleData.startSeriesBundleData(b); SeriesBundleData.addVersion(b, 1uL); SeriesBundleData.addItems(b, items)
            SeriesBundleData.addSeriesId(b, UUID.fromString(mediaId(row).id).toFlatBufferUuid(b))
            SeriesBundleData.endSeriesBundleData(b)
        }.toIntArray()
        b.finish(SeriesBundleFetchResponse.createSeriesBundleFetchResponse(b, SeriesBundleFetchResponse.createBundlesVector(b, bundles)))
        return b.sizedByteArray()
    }
    companion object {
        private fun JsonObject.text(key: String) = getValue(key).jsonPrimitive.content
        private fun JsonObject.kind() = text("kind")
        private fun number(row: JsonObject) = row.text("study_ref").substringAfter('-').toInt() + if (row.kind() == "series") 100 else 0
        fun mediaId(row: JsonObject) = CollectionMediaId(row.kind(), "636f6c6c-7361-7000-8000-${number(row).toString().padStart(12, '0')}")
        fun posterId(row: JsonObject) = "636f6c6c-6172-7000-8000-${number(row).toString().padStart(12, '0')}"
    }
}
