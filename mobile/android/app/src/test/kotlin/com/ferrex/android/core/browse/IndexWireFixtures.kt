@file:UseSerializers(LibraryCatalogEntryWire::class, LibraryPartitionCountWire::class, LibraryPartitionCountsWire::class)

package com.ferrex.android.core.browse

import com.ferrex.android.core.collections.CollectionBrowseObservation
import com.ferrex.android.core.collections.CollectionMediaId
import kotlinx.serialization.KSerializer
import kotlinx.serialization.Serializable
import kotlinx.serialization.UseSerializers
import kotlinx.serialization.encodeToString
import kotlinx.serialization.encoding.Decoder
import kotlinx.serialization.encoding.Encoder
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.decodeFromJsonElement
import kotlinx.serialization.json.jsonObject
import kotlinx.serialization.json.jsonPrimitive

/*
 * The index's wire bodies as the tests render them. Production no longer has a Kotlin form of these answers:
 * ferrex-client-core decodes them (LibraryIndexClientCore.kt), so each fake transport serves these renderings through
 * the same decode the OkHttp transport uses.
 */

/** A `POST /api/v1/libraries/indices/all` answer as the server renders it. */
@Serializable internal data class LibraryCatalogResponse(
    val schema_version: Int, val request_id: String, val stamp: LibraryIndexStamp,
    val items: List<LibraryCatalogEntry>, val movies: List<Int>, val series: List<Int>,
    val counts: LibraryPartitionCounts, val complete: Boolean,
    val normalized_query: JsonObject? = null,
    val observation: CollectionBrowseObservation? = null,
    val sort_values: List<Long?> = emptyList(),
)

/** A `GET /api/v1/libraries/indices/capabilities` answer as the server renders it. */
@Serializable internal data class LibraryIndexCapabilitiesWire(
    val schema_version: Int = 1,
    val all_libraries_v1: Boolean = true,
    val library_scoped_indices_v1: Boolean = true,
    val supported_sorts: List<String> = listOf("title", "release_date", "date_added", "rating"),
    val supported_filter_modes: List<String> = listOf("media_type", "rating_range"),
    val max_members: Long = 100000,
)

internal fun indexBody(data: String): ByteArray = "{\"status\":\"success\",\"data\":$data}".encodeToByteArray()
internal fun indexBody(response: LibraryCatalogResponse): ByteArray = indexBody(indexJson.encodeToString(response))
internal fun indexBody(capabilities: LibraryIndexCapabilitiesWire): ByteArray = indexBody(indexJson.encodeToString(capabilities))

/** The answer as client-core admits it for [request]: a fake transport's read. */
internal fun LibraryIndexResult<LibraryCatalogResponse>.decodedFor(request: LibraryCatalogRequest): LibraryIndexResult<LibraryCatalogIndex> =
    when (this) {
        is LibraryIndexResult.Success -> decodeLibraryIndexAnswer(request, 200, null, indexBody(value))
        is LibraryIndexResult.Failure -> this
        is LibraryIndexResult.Unsupported -> this
        is LibraryIndexResult.Preparing -> this
        is LibraryIndexResult.Incomplete -> this
    }

/** The request body client-core built, as the server reads it. */
internal val LibraryCatalogRequest.wire: JsonObject get() = indexJson.parseToJsonElement(body.decodeToString()).jsonObject
internal val LibraryCatalogRequest.filters: MovieFilterIndicesRequest
    get() = indexJson.decodeFromJsonElement(wire.getValue("filters"))
internal val LibraryCatalogRequest.request_id: String get() = requestId
internal val LibraryCatalogRequest.library_id: String? get() = libraryId

/** The query a request body asks for, canonical. */
internal fun MovieFilterIndicesRequest.query() = LibraryBrowseQuery(BrowseSortField.entries.first { it.wire == sort },
    BrowseSortDirection.entries.first { it.wire == order }, genres, year_range, rating_range, resolution_range, watch_status, search, content_ratings).canonical()

/**
 * The server's answer to the scoped request body [wire]: movies [ids] of its library, with the normalized query a
 * movie read echoes. (A series request gets a movie answer too; series tests convert it.)
 */
internal fun indexResponse(binding: LibraryIndexBinding, wire: JsonObject, ids: List<Int> = listOf(3, 5, 4), total: Int = 3): LibraryCatalogResponse {
    val library = wire.getValue("library_id").jsonPrimitive.content
    val filters = indexJson.decodeFromJsonElement<MovieFilterIndicesRequest>(wire.getValue("filters"))
    return LibraryCatalogResponse(1, wire.getValue("request_id").jsonPrimitive.content,
        LibraryIndexStamp(binding.route.identity.accountId, binding.route.identity.serverId, binding.policy, binding.corpus, 4, 2),
        ids.map { LibraryCatalogEntry(CollectionMediaId("movie", indexMovie(it)), library) },
        ids.indices.toList(), emptyList(), LibraryPartitionCounts(LibraryPartitionCount(total, ids.size), LibraryPartitionCount(0, 0)), true,
        filters.query().normalizedQuery(library, BrowseMediaType.Movie))
}

@Serializable private class EntryWire(val media_id: CollectionMediaId, val library_id: String)
@Serializable private class CountWire(val total: Int, val matched: Int)
@Serializable private class CountsWire(val movies: CountWire, val series: CountWire)

internal object LibraryCatalogEntryWire : KSerializer<LibraryCatalogEntry> {
    override val descriptor = EntryWire.serializer().descriptor
    override fun serialize(encoder: Encoder, value: LibraryCatalogEntry) =
        encoder.encodeSerializableValue(EntryWire.serializer(), EntryWire(value.media_id, value.library_id))
    override fun deserialize(decoder: Decoder) =
        decoder.decodeSerializableValue(EntryWire.serializer()).let { LibraryCatalogEntry(it.media_id, it.library_id) }
}

internal object LibraryPartitionCountWire : KSerializer<LibraryPartitionCount> {
    override val descriptor = CountWire.serializer().descriptor
    override fun serialize(encoder: Encoder, value: LibraryPartitionCount) =
        encoder.encodeSerializableValue(CountWire.serializer(), CountWire(value.total, value.matched))
    override fun deserialize(decoder: Decoder) =
        decoder.decodeSerializableValue(CountWire.serializer()).let { LibraryPartitionCount(it.total, it.matched) }
}

internal object LibraryPartitionCountsWire : KSerializer<LibraryPartitionCounts> {
    override val descriptor = CountsWire.serializer().descriptor
    override fun serialize(encoder: Encoder, value: LibraryPartitionCounts) = encoder.encodeSerializableValue(CountsWire.serializer(),
        CountsWire(CountWire(value.movies.total, value.movies.matched), CountWire(value.series.total, value.series.matched)))
    override fun deserialize(decoder: Decoder) = decoder.decodeSerializableValue(CountsWire.serializer()).let {
        LibraryPartitionCounts(LibraryPartitionCount(it.movies.total, it.movies.matched), LibraryPartitionCount(it.series.total, it.series.matched))
    }
}
