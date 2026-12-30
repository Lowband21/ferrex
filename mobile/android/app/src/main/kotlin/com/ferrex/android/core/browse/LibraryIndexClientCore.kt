package com.ferrex.android.core.browse

import com.ferrex.android.core.collections.CollectionMediaId
import com.ferrex.connectivity.CatalogFilterMode
import com.ferrex.connectivity.CatalogIndexAnswerException
import com.ferrex.connectivity.CatalogIndexCapabilities
import com.ferrex.connectivity.CatalogIndexHandle
import com.ferrex.connectivity.CatalogIndexItem
import com.ferrex.connectivity.CatalogIndexQuery
import com.ferrex.connectivity.CatalogIndexRequest
import com.ferrex.connectivity.CatalogIndexRequestException
import com.ferrex.connectivity.CatalogIndexScope
import com.ferrex.connectivity.CatalogIndexStamp
import com.ferrex.connectivity.CatalogMediaKind
import com.ferrex.connectivity.CatalogRange
import com.ferrex.connectivity.CatalogSort
import com.ferrex.connectivity.CatalogSortOrder
import com.ferrex.connectivity.CatalogWatchStatus
import com.ferrex.connectivity.ResponseException
import com.ferrex.connectivity.decodeCatalogIndexCapabilities
import java.util.UUID

/*
 * The library catalog index through ferrex-client-core. This file is the only one that touches the generated
 * bindings for the index: client-core decodes the capabilities, builds the request and checks its answer, and what
 * leaves here is plain Kotlin. A read crosses once to build its request (from LibraryIndexController, on its caller's
 * dispatcher, once per applied query), then on the transport's decoding dispatcher once to rebuild it, once for the
 * answer, once for the group boundaries and once per window of at most 256 keys (100,000 keys are 391 windows). No Browse, card or composition path
 * crosses it.
 */

private const val WINDOW = 256u
private const val NOT_UNDERSTOOD = "Library index response was not understood"
private const val LIBRARY_INDEX_UNAVAILABLE = "Couldn’t load library information. Try again or go back."

/** An index request built in client-core; the transport POSTs [body] to [path]. */
internal class LibraryCatalogRequest private constructor(
    val requestId: String,
    /** The library of a scoped read; null for every library the session may read. */
    val libraryId: String?,
    /** The kind asked for; null for both on an all-libraries read. */
    val kind: BrowseMediaType?,
    /** The canonical query. */
    val query: LibraryBrowseQuery,
    val expected: LibraryIndexStamp?,
    private val libraries: List<String>,
    private val capabilities: LibraryIndexCapabilities,
    val path: String,
    val body: ByteArray,
) {
    /** The same request in Rust again. Nothing native outlives a call, so none is held across the network read. */
    fun <T> native(block: (CatalogIndexRequest) -> T): T =
        nativeRequest(requestId, libraryId, kind, query, expected, libraries, capabilities).use(block)

    companion object {
        /** One library's index, which the caller has checked the session may read. */
        fun create(library: String, kind: BrowseMediaType, query: LibraryBrowseQuery, capabilities: LibraryIndexCapabilities,
                   requestId: String = UUID.randomUUID().toString()): LibraryIndexResult<LibraryCatalogRequest> =
            build(requestId, library, kind, query, null, emptyList(), capabilities)

        /** The index over every library the session may read ([libraries], as its content access names them). */
        fun forCollection(query: LibraryBrowseQuery, mediaType: BrowseMediaType?, libraries: Set<String>,
                          capabilities: LibraryIndexCapabilities, expected: LibraryIndexStamp? = null,
                          requestId: String = UUID.randomUUID().toString()): LibraryIndexResult<LibraryCatalogRequest> =
            build(requestId, null, mediaType, query, expected, libraries.toList(), capabilities)

        private fun build(requestId: String, library: String?, kind: BrowseMediaType?, query: LibraryBrowseQuery,
                          expected: LibraryIndexStamp?, libraries: List<String>,
                          capabilities: LibraryIndexCapabilities): LibraryIndexResult<LibraryCatalogRequest> {
            val label = if (library == null) "Collection view" else "Library"
            if (kind !in setOf(null, BrowseMediaType.Movie, BrowseMediaType.Series) || (library != null && kind == null))
                return LibraryIndexResult.Unsupported("This server cannot read a $label index of that kind")
            val canonical = try { query.canonical() } catch (_: Exception) {
                return LibraryIndexResult.Failure("$label query bounds are invalid; request not submitted")
            }
            return try {
                nativeRequest(requestId, library, kind, canonical, expected, libraries, capabilities).use { native ->
                    LibraryIndexResult.Success(LibraryCatalogRequest(requestId, library, kind, canonical, expected, libraries,
                        capabilities, native.path(), native.body()))
                }
            } catch (_: CatalogIndexRequestException.Unsupported) {
                LibraryIndexResult.Unsupported(if (library == null) "This server cannot apply the complete collection view query"
                    else "This server cannot apply the complete library query")
            } catch (_: CatalogIndexRequestException.InvalidId) {
                // A library or expected-stamp ID that is not a UUID: refused before sending now, with the message the
                // answer's check gave it when such a request was still sent.
                mismatch(library)
            } catch (_: CatalogIndexRequestException) {
                LibraryIndexResult.Failure("$label query bounds are invalid; request not submitted")
            }
        }
    }
}

private fun nativeRequest(requestId: String, library: String?, kind: BrowseMediaType?, query: LibraryBrowseQuery,
                          expected: LibraryIndexStamp?, libraries: List<String>, capabilities: LibraryIndexCapabilities) =
    CatalogIndexRequest(requestId, when (library) {
        null -> CatalogIndexScope.AllLibraries(kind?.catalogKind(), libraries)
        else -> CatalogIndexScope.Library(library, requireNotNull(kind).catalogKind())
    }, query.catalogQuery(), capabilities.native(), expected?.native())

/**
 * A `GET /api/v1/libraries/indices/capabilities` answer, decoded by client-core. A 404 or 501 never reaches here:
 * the transport reads it as unsupported, by status.
 */
internal fun decodeLibraryIndexCapabilities(status: Int, retryAfter: String?, body: ByteArray): LibraryIndexResult<LibraryIndexCapabilities> =
    try {
        val decoded = decodeCatalogIndexCapabilities(status.toUShort(), retryAfter, body)
        LibraryIndexResult.Success(LibraryIndexCapabilities(decoded.libraryReads, decoded.allLibraryReads,
            decoded.sorts.map { it.browse() }, decoded.filterModes.map { it.browse() }, decoded.maxMembers.toInt()))
    } catch (refused: ResponseException) { refused.indexResult(status) }

/**
 * The answer to [request], decoded and checked against it by client-core (CatalogIndexHandle.decodeAnswer), its keys
 * read out window by window. What needs the session (the stamp's account, server and revisions) the caller checks.
 */
internal fun decodeLibraryIndexAnswer(request: LibraryCatalogRequest, status: Int, retryAfter: String?,
                                      body: ByteArray): LibraryIndexResult<LibraryCatalogIndex> = try {
    request.native { native ->
        CatalogIndexHandle.decodeAnswer(native, status.toUShort(), retryAfter, body).use { handle ->
            val summary = handle.summary()
            val items = ArrayList<LibraryCatalogEntry>(summary.total.toInt())
            var window = handle.window(0u, WINDOW)
            while (true) {
                // Position is local to this checked window. Missing values
                // keep their slots, including across gaps in the card cache.
                val sorts = handle.cardSorts(window.offset, WINDOW)
                window.items.forEachIndexed { index, item -> items.add(item.entry(sorts.getOrNull(index))) }
                if (!window.hasMore) break
                window = handle.window(window.offset + window.items.size.toUInt(), WINDOW)
            }
            check(items.size == summary.total.toInt())
            LibraryIndexResult.Success(LibraryCatalogIndex(summary.requestId, with(summary.stamp) {
                LibraryIndexStamp(accountId, serverId, policyRevision, corpusRevision, catalogSequence, watchSequence)
            }, items, LibraryPartitionCounts(
                LibraryPartitionCount(summary.movies.total.checkedInt(), summary.movies.matched.checkedInt()),
                LibraryPartitionCount(summary.series.total.checkedInt(), summary.series.matched.checkedInt()),
            ), handle.sortGroups().map { BrowseSortGroup(it.start.toInt(), it.label) }))
        }
    }
} catch (_: CatalogIndexAnswerException.Mismatch) {
    mismatch(request.libraryId)
} catch (unusable: CatalogIndexAnswerException.Unusable) {
    unusable.error.indexResult(status)
} catch (_: Exception) { LibraryIndexResult.Failure(NOT_UNDERSTOOD) }

/**
 * A refusal or an unreadable success, as Android reported it before client-core: the preparing answer is a retry
 * after its delay, an unreadable success is "not understood", and any other refusal is a message chosen by its HTTP
 * status. client-core's codes and classes are not branched on yet.
 */
private fun ResponseException.indexResult(status: Int): LibraryIndexResult<Nothing> = when {
    this is ResponseException.Preparing -> LibraryIndexResult.Preparing(retryAfterSeconds.toLong())
    status in 200..299 -> LibraryIndexResult.Failure(NOT_UNDERSTOOD)
    status == 503 -> LibraryIndexResult.Failure(LIBRARY_INDEX_UNAVAILABLE)
    else -> LibraryIndexResult.Failure("Library index request returned HTTP $status")
}

/** An answer that does not fit its request, or an ID that is not a UUID, worded as Android worded it before client-core. */
private fun mismatch(library: String?) = LibraryIndexResult.Failure(
    if (library == null) "Collection view index query, identity, scope or completeness did not match"
    else "Library index query, identity, scope or completeness did not match")

private fun ULong.checkedInt(): Int { check(this <= Int.MAX_VALUE.toULong()); return toInt() }

private fun CatalogIndexItem.entry(sort: com.ferrex.connectivity.CatalogCardSort?) = LibraryCatalogEntry(CollectionMediaId(when (kind) {
    CatalogMediaKind.MOVIE -> "movie"
    CatalogMediaKind.SERIES -> "series"
}, mediaId), libraryId, sort)

private fun BrowseMediaType.catalogKind(): CatalogMediaKind = when (this) {
    BrowseMediaType.Movie -> CatalogMediaKind.MOVIE
    BrowseMediaType.Series -> CatalogMediaKind.SERIES
    else -> error("an index lists movies and series only")
}

private fun LibraryIndexStamp.native() =
    CatalogIndexStamp(account_id, server_id, policy_revision, corpus_revision, catalog_sequence, watch_sequence)

private fun LibraryIndexCapabilities.native() = CatalogIndexCapabilities(libraryReads, allLibraryReads,
    sorts.map { it.catalog() }, filterModes.map { it.catalog() }, maxMembers.toUInt())

private fun LibraryBrowseQuery.catalogQuery(): CatalogIndexQuery {
    fun ScalarRange?.range() = this?.let {
        require(it.min in 0..0xffff && it.max in 0..0xffff)
        CatalogRange(it.min.toUShort(), it.max.toUShort())
    }
    return CatalogIndexQuery(sort.catalog(), when (direction) {
        BrowseSortDirection.Ascending -> CatalogSortOrder.ASCENDING
        BrowseSortDirection.Descending -> CatalogSortOrder.DESCENDING
    }, genres, contentRatings, yearRange.range(), ratingRange.range(), resolutionRange.range(), when (val status = watchStatus) {
        null -> null
        BrowseWatchStatus.Unwatched -> CatalogWatchStatus.Unwatched
        BrowseWatchStatus.InProgress -> CatalogWatchStatus.InProgress
        BrowseWatchStatus.Completed -> CatalogWatchStatus.Completed
        is BrowseWatchStatus.RecentlyWatched -> { require(status.days > 0); CatalogWatchStatus.RecentlyWatched(status.days.toUInt()) }
    }, search)
}

private fun BrowseSortField.catalog(): CatalogSort = when (this) {
    BrowseSortField.Title -> CatalogSort.TITLE
    BrowseSortField.DateAdded -> CatalogSort.DATE_ADDED
    BrowseSortField.CreatedAt -> CatalogSort.CREATED_AT
    BrowseSortField.ReleaseDate -> CatalogSort.RELEASE_DATE
    BrowseSortField.LastWatched -> CatalogSort.LAST_WATCHED
    BrowseSortField.Rating -> CatalogSort.RATING
    BrowseSortField.Runtime -> CatalogSort.RUNTIME
    BrowseSortField.Popularity -> CatalogSort.POPULARITY
    BrowseSortField.Bitrate -> CatalogSort.BITRATE
    BrowseSortField.FileSize -> CatalogSort.FILE_SIZE
    BrowseSortField.ContentRating -> CatalogSort.CONTENT_RATING
    BrowseSortField.Resolution -> CatalogSort.RESOLUTION
}

private fun CatalogSort.browse(): BrowseSortField = when (this) {
    CatalogSort.TITLE -> BrowseSortField.Title
    CatalogSort.DATE_ADDED -> BrowseSortField.DateAdded
    CatalogSort.CREATED_AT -> BrowseSortField.CreatedAt
    CatalogSort.RELEASE_DATE -> BrowseSortField.ReleaseDate
    CatalogSort.LAST_WATCHED -> BrowseSortField.LastWatched
    CatalogSort.RATING -> BrowseSortField.Rating
    CatalogSort.RUNTIME -> BrowseSortField.Runtime
    CatalogSort.POPULARITY -> BrowseSortField.Popularity
    CatalogSort.BITRATE -> BrowseSortField.Bitrate
    CatalogSort.FILE_SIZE -> BrowseSortField.FileSize
    CatalogSort.CONTENT_RATING -> BrowseSortField.ContentRating
    CatalogSort.RESOLUTION -> BrowseSortField.Resolution
}

private fun BrowseFilterField.catalog(): CatalogFilterMode = when (this) {
    BrowseFilterField.MediaType -> CatalogFilterMode.MEDIA_TYPE
    BrowseFilterField.ContentRatings -> CatalogFilterMode.CONTENT_RATINGS_ANY
    BrowseFilterField.Genres -> CatalogFilterMode.GENRES_ANY
    BrowseFilterField.Year -> CatalogFilterMode.YEAR_RANGE
    BrowseFilterField.Rating -> CatalogFilterMode.RATING_RANGE
    BrowseFilterField.Resolution -> CatalogFilterMode.RESOLUTION_RANGE
    BrowseFilterField.WatchStatus -> CatalogFilterMode.WATCH_STATUS
    BrowseFilterField.Search -> CatalogFilterMode.TITLE_OVERVIEW_SEARCH
}

private fun CatalogFilterMode.browse(): BrowseFilterField = when (this) {
    CatalogFilterMode.MEDIA_TYPE -> BrowseFilterField.MediaType
    CatalogFilterMode.CONTENT_RATINGS_ANY -> BrowseFilterField.ContentRatings
    CatalogFilterMode.GENRES_ANY -> BrowseFilterField.Genres
    CatalogFilterMode.YEAR_RANGE -> BrowseFilterField.Year
    CatalogFilterMode.RATING_RANGE -> BrowseFilterField.Rating
    CatalogFilterMode.RESOLUTION_RANGE -> BrowseFilterField.Resolution
    CatalogFilterMode.WATCH_STATUS -> BrowseFilterField.WatchStatus
    CatalogFilterMode.TITLE_OVERVIEW_SEARCH -> BrowseFilterField.Search
}
