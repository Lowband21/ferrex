package com.ferrex.android.core.browse

import com.ferrex.android.core.image.BackdropImageSize
import com.ferrex.android.core.library.CachedMovieLibrary
import com.ferrex.android.core.library.LibraryInfo
import com.ferrex.android.core.library.LibraryKind
import kotlinx.coroutines.CoroutineDispatcher
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext

/** The view owns its lifetime. Every load replaces the prior request and cache generation. */
internal class LibraryIndexController(
    private val transport: LibraryIndexTransport,
    private val dispatcher: CoroutineDispatcher = Dispatchers.Default,
) {
    private val lock = Any()
    private var generation = 0L
    private var closed = false
    fun invalidate() = synchronized(lock) { generation++ }
    fun close() = synchronized(lock) { closed = true; generation++ }
    fun admitted(order: ResolvedLibraryMovieOrder) = synchronized(lock) { !closed && order.generation == generation && transport.isCurrent(order.binding) }
    fun admitted(order: ResolvedLibrarySeriesIndex) = synchronized(lock) { !closed && order.generation == generation && transport.isCurrent(order.binding) }
    fun admitted(order: ResolvedLibraryQueryIndex) = synchronized(lock) { !closed && order.generation == generation && transport.isCurrent(order.binding) }

    suspend fun load(binding: LibraryIndexBinding, library: LibraryInfo, query: LibraryBrowseQuery,
                     onCapabilities: (LibraryIndexCapabilities) -> Unit = {}): LibraryIndexResult<ResolvedLibraryQueryIndex>? {
        val token = synchronized(lock) { if (closed) return null else ++generation }
        fun current() = synchronized(lock) { !closed && generation == token && transport.isCurrent(binding) }
        if (!current()) return null
        val kind = when (library.kind) {
            LibraryKind.Movies -> BrowseMediaType.Movie
            LibraryKind.Series -> BrowseMediaType.Series
            else -> return LibraryIndexResult.Failure("Library kind cannot use scoped Browse queries")
        }
        if (library.id !in binding.route.permittedLibraries)
            return LibraryIndexResult.Failure("Library is outside the current grant")
        val canonical = try { query.canonical() } catch (_: Exception) {
            return LibraryIndexResult.Failure("Library query bounds are invalid; request not submitted")
        }
        val capability = transport.capabilities(binding)
        if (!current()) return null
        if (capability !is LibraryIndexResult.Success) return capability.failureOnly()
        onCapabilities(capability.value)
        if (!current()) return null
        if (!capability.value.supports(canonical)) return LibraryIndexResult.Unsupported("This server cannot apply the complete library query")
        val request = LibraryCatalogRequest.create(library.id, kind, canonical)
        val read = transport.read(binding, request)
        if (!current()) return null
        if (read !is LibraryIndexResult.Success) return read.failureOnly()
        val result = withContext(dispatcher) {
            try {
                read.value.validate(binding, request, capability.value.max_members)
                LibraryIndexResult.Success(ResolvedLibraryQueryIndex(binding, library, canonical, capability.value,
                    read.value.stamp, read.value.items, if (kind == BrowseMediaType.Movie) read.value.counts.movies else read.value.counts.series, token))
            } catch (_: Exception) { LibraryIndexResult.Failure("Library index query, identity, scope or completeness did not match") }
        }
        return synchronized(lock) {
            if (!current()) null else result
        }
    }

    suspend fun load(binding: LibraryIndexBinding, library: LibraryInfo,
                     sort: SeriesSortMode, filter: SeriesFilterMode, backdropSize: BackdropImageSize?): LibraryIndexResult<ResolvedLibrarySeriesIndex>? {
        if (library.kind != LibraryKind.Series) { invalidate(); return LibraryIndexResult.Failure("Expected a Series library") }
        val result = load(binding, library, LibraryBrowseQuery.from(sort, filter)) ?: return null
        if (result !is LibraryIndexResult.Success) return result.failureOnly()
        val index = result.value
        return synchronized(lock) {
            if (!admitted(index)) null else LibraryIndexResult.Success(ResolvedLibrarySeriesIndex(binding, library,
                sort, filter, index.stamp, index.items, index.generation))
        }
    }

    suspend fun load(binding: LibraryIndexBinding, library: CachedMovieLibrary,
                     sort: MovieSortMode, filter: MovieFilterMode, backdropSize: BackdropImageSize?): LibraryIndexResult<ResolvedLibraryMovieOrder>? {
        if (library.library.kind != LibraryKind.Movies) { invalidate(); return LibraryIndexResult.Failure("Expected a Movie library") }
        val read = load(binding, library.library, LibraryBrowseQuery.from(sort, filter)) ?: return null
        if (read !is LibraryIndexResult.Success) return read.failureOnly()
        val index = read.value
        val result = withContext(dispatcher) {
            try {
                resolveLibraryMovieOrder(index.items, binding, library, sort, filter, index.stamp, backdropSize)
            } catch (_: Exception) { LibraryIndexResult.Failure("Movie index identity, scope or completeness did not match") }
        }
        return synchronized(lock) {
            if (!admitted(index)) null else when (result) {
                is LibraryIndexResult.Success -> LibraryIndexResult.Success(result.value.copy(generation = index.generation))
                else -> result
            }
        }
    }
}

private fun <T> LibraryIndexResult<T>.failureOnly(): LibraryIndexResult<Nothing> = when (this) {
    is LibraryIndexResult.Success -> error("Expected unsuccessful result")
    is LibraryIndexResult.Unsupported -> this
    is LibraryIndexResult.Failure -> this
    is LibraryIndexResult.Preparing -> this
    is LibraryIndexResult.Incomplete -> this
}
