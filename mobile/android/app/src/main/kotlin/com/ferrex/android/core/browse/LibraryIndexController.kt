package com.ferrex.android.core.browse

import com.ferrex.android.core.image.BackdropImageSize
import com.ferrex.android.core.library.CachedMovieLibrary
import com.ferrex.android.core.library.CachedSeriesLibrary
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
    fun admitted(order: ResolvedLibrarySeriesOrder) = synchronized(lock) { !closed && order.generation == generation && transport.isCurrent(order.binding) }

    suspend fun load(binding: LibraryIndexBinding, library: CachedSeriesLibrary,
                     sort: SeriesSortMode, filter: SeriesFilterMode, backdropSize: BackdropImageSize?): LibraryIndexResult<ResolvedLibrarySeriesOrder>? {
        val token = synchronized(lock) { if (closed) return null else ++generation }
        fun current() = synchronized(lock) { !closed && generation == token && transport.isCurrent(binding) }
        if (!current()) return null
        if (library.library.kind != LibraryKind.Series || library.library.id !in binding.route.permittedLibraries)
            return LibraryIndexResult.Failure("Series library is outside the current grant")
        val capability = transport.capabilities(binding)
        if (!current()) return null
        if (capability !is LibraryIndexResult.Success) return capability.failureOnly()
        if (!capability.value.supports(sort, filter)) return LibraryIndexResult.Unsupported("This server cannot apply series sorting and filters")
        val request = LibraryCatalogRequest.create(library.library.id, sort, filter)
        val read = transport.read(binding, request)
        if (!current()) return null
        if (read !is LibraryIndexResult.Success) return read.failureOnly()
        val result = withContext(dispatcher) {
            try {
                read.value.validate(binding, request, capability.value.max_members)
                resolveLibrarySeriesOrder(read.value, binding, library, sort, filter, backdropSize)
            } catch (_: Exception) { LibraryIndexResult.Failure("Series index identity, scope or completeness did not match") }
        }
        return synchronized(lock) {
            if (!current()) null else when (result) {
                is LibraryIndexResult.Success -> LibraryIndexResult.Success(result.value.copy(generation = token))
                else -> result
            }
        }
    }

    suspend fun load(binding: LibraryIndexBinding, library: CachedMovieLibrary,
                     sort: MovieSortMode, filter: MovieFilterMode, backdropSize: BackdropImageSize?): LibraryIndexResult<ResolvedLibraryMovieOrder>? {
        val token = synchronized(lock) { if (closed) return null else ++generation }
        fun current() = synchronized(lock) { !closed && generation == token && transport.isCurrent(binding) }
        if (!current()) return null
        if (library.library.kind != LibraryKind.Movies || library.library.id !in binding.route.permittedLibraries)
            return LibraryIndexResult.Failure("Movie library is outside the current grant")
        val capability = transport.capabilities(binding)
        if (!current()) return null
        if (capability !is LibraryIndexResult.Success) return capability.failureOnly()
        if (!capability.value.supports(sort, filter)) return LibraryIndexResult.Unsupported("This server cannot apply movie sorting and filters")
        val request = LibraryCatalogRequest.create(library.library.id, sort, filter)
        val read = transport.read(binding, request)
        if (!current()) return null
        if (read !is LibraryIndexResult.Success) return read.failureOnly()
        val result = withContext(dispatcher) {
            try {
                read.value.validate(binding, request, capability.value.max_members)
                resolveLibraryMovieOrder(read.value, binding, library, sort, filter, backdropSize)
            } catch (_: Exception) { LibraryIndexResult.Failure("Movie index identity, scope or completeness did not match") }
        }
        return synchronized(lock) {
            if (!current()) null else when (result) {
                is LibraryIndexResult.Success -> LibraryIndexResult.Success(result.value.copy(generation = token))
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
