package com.ferrex.android.core.browse

import com.ferrex.android.core.image.BackdropImageSize
import com.ferrex.android.core.collections.CollectionViewQueryIndex
import com.ferrex.android.core.collections.CollectionViewQueryReader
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
    private val nanoClock: () -> Long = System::nanoTime,
) : CollectionViewQueryReader {
    private val lock = Any()
    private var generation = 0L
    private var closed = false
    /**
     * Last successful capability negotiation for one binding, so a query change costs one request instead of two.
     * Capabilities are still validated against every query and response; the entry only skips the round trip. It is
     * dropped on close, binding change, any unsuccessful capability/read/validation outcome and after [CAPABILITY_TTL_NANOS].
     * Guarded by [lock].
     */
    private class CachedCapabilities(val binding: LibraryIndexBinding, val value: LibraryIndexCapabilities, val fetchedAt: Long)
    private var cachedCapabilities: CachedCapabilities? = null
    fun invalidate() = synchronized(lock) { generation++ }
    fun close() = synchronized(lock) { closed = true; generation++; cachedCapabilities = null }
    private fun forgetCapabilities() = synchronized(lock) { cachedCapabilities = null }
    private fun storeCapabilities(binding: LibraryIndexBinding, result: LibraryIndexResult<LibraryIndexCapabilities>) = synchronized(lock) {
        cachedCapabilities = if (result is LibraryIndexResult.Success && !closed) CachedCapabilities(binding, result.value, nanoClock()) else null
    }
    private suspend fun negotiated(binding: LibraryIndexBinding): LibraryIndexResult<LibraryIndexCapabilities> {
        synchronized(lock) {
            val cached = cachedCapabilities
            if (cached != null) {
                if (cached.binding == binding && nanoClock() - cached.fetchedAt < CAPABILITY_TTL_NANOS) return LibraryIndexResult.Success(cached.value)
                cachedCapabilities = null
            }
        }
        return transport.capabilities(binding).also { storeCapabilities(binding, it) }
    }
    fun admitted(order: ResolvedLibraryMovieOrder) = synchronized(lock) { !closed && order.generation == generation && transport.isCurrent(order.binding) }
    fun admitted(order: ResolvedLibrarySeriesIndex) = synchronized(lock) { !closed && order.generation == generation && transport.isCurrent(order.binding) }
    fun admitted(order: ResolvedLibraryQueryIndex) = synchronized(lock) { !closed && order.generation == generation && transport.isCurrent(order.binding) }
    override fun isCurrent(binding: LibraryIndexBinding) = synchronized(lock) { !closed && transport.isCurrent(binding) }
    override fun admitted(index: CollectionViewQueryIndex) = synchronized(lock) { !closed && index.generation == generation && transport.isCurrent(index.binding) }
    /** Always a real negotiation; it refreshes the cached entry used by [load] and [loadAllForCollection]. */
    override suspend fun capabilities(binding: LibraryIndexBinding): LibraryIndexResult<LibraryIndexCapabilities> =
        collectionCapabilities(binding) { transport.capabilities(binding).also { storeCapabilities(binding, it) } }

    private suspend inline fun collectionCapabilities(binding: LibraryIndexBinding,
        fetch: () -> LibraryIndexResult<LibraryIndexCapabilities>): LibraryIndexResult<LibraryIndexCapabilities> {
        if (!isCurrent(binding)) return LibraryIndexResult.Failure("Collection view capability authority changed")
        val result = fetch()
        if (!isCurrent(binding)) return LibraryIndexResult.Failure("Collection view capability authority changed")
        return result
    }
    override suspend fun read(binding: LibraryIndexBinding, query: LibraryBrowseQuery, mediaType: BrowseMediaType?) =
        loadAllForCollection(binding, query, mediaType)

    suspend fun loadAllForCollection(binding: LibraryIndexBinding, query: LibraryBrowseQuery,
                                    mediaType: BrowseMediaType?): LibraryIndexResult<CollectionViewQueryIndex> {
        val token = synchronized(lock) { if (closed) return LibraryIndexResult.Failure("Collection view reader is closed") else ++generation }
        fun current() = synchronized(lock) { !closed && generation == token && transport.isCurrent(binding) }
        fun changed() = LibraryIndexResult.Failure("Collection view query authority or generation changed")
        if (!current()) return changed()
        if (mediaType !in setOf(null, BrowseMediaType.Movie, BrowseMediaType.Series))
            return LibraryIndexResult.Unsupported("This server cannot filter Season or Episode collection occurrences")
        val canonical = try { query.canonical() } catch (_: Exception) {
            return LibraryIndexResult.Failure("Collection view query bounds are invalid; request not submitted")
        }
        val capability = collectionCapabilities(binding) { negotiated(binding) }
        if (!current()) return changed()
        if (capability !is LibraryIndexResult.Success) { forgetCapabilities(); return capability.failureOnly() }
        if (!capability.value.supportsAllForCollection(canonical)) {
            forgetCapabilities(); return LibraryIndexResult.Unsupported("This server cannot apply the complete collection view query")
        }
        val request = when (val built = LibraryCatalogRequest.forCollection(canonical, mediaType, binding.route.permittedLibraries, capability.value)) {
            is LibraryIndexResult.Success -> built.value
            else -> { forgetCapabilities(); return built.failureOnly() }
        }
        val read = transport.read(binding, request)
        if (!current()) return changed()
        if (read !is LibraryIndexResult.Success) { forgetCapabilities(); return read.failureOnly() }
        val result = if (read.value.belongsTo(binding)) LibraryIndexResult.Success(CollectionViewQueryIndex(binding, canonical,
            mediaType, read.value.stamp, read.value.items, true, token, capability.value))
        else LibraryIndexResult.Failure("Collection view index query, identity, scope or completeness did not match")
        if (result !is LibraryIndexResult.Success) forgetCapabilities()
        return synchronized(lock) { if (current()) result else changed() }
    }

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
        val capability = negotiated(binding)
        if (!current()) return null
        if (capability !is LibraryIndexResult.Success) { forgetCapabilities(); return capability.failureOnly() }
        onCapabilities(capability.value)
        if (!current()) return null
        if (!capability.value.supports(canonical)) {
            forgetCapabilities(); return LibraryIndexResult.Unsupported("This server cannot apply the complete library query")
        }
        val request = when (val built = LibraryCatalogRequest.create(library.id, kind, canonical, capability.value)) {
            is LibraryIndexResult.Success -> built.value
            else -> { forgetCapabilities(); return built.failureOnly() }
        }
        val read = transport.read(binding, request)
        if (!current()) return null
        if (read !is LibraryIndexResult.Success) { forgetCapabilities(); return read.failureOnly() }
        val result = if (read.value.belongsTo(binding)) LibraryIndexResult.Success(ResolvedLibraryQueryIndex(binding, library, canonical,
            capability.value, read.value.stamp, read.value.items,
            if (kind == BrowseMediaType.Movie) read.value.counts.movies else read.value.counts.series, token, read.value.sortGroups))
        else LibraryIndexResult.Failure("Library index query, identity, scope or completeness did not match")
        if (result !is LibraryIndexResult.Success) forgetCapabilities()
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

private const val CAPABILITY_TTL_NANOS = 5L * 60 * 1_000_000_000

private fun <T> LibraryIndexResult<T>.failureOnly(): LibraryIndexResult<Nothing> = when (this) {
    is LibraryIndexResult.Success -> error("Expected unsuccessful result")
    is LibraryIndexResult.Unsupported -> this
    is LibraryIndexResult.Failure -> this
    is LibraryIndexResult.Preparing -> this
    is LibraryIndexResult.Incomplete -> this
}
