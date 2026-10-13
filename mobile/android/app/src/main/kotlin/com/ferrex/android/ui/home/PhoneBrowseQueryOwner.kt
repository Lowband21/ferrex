package com.ferrex.android.ui.home

import androidx.compose.runtime.*
import com.ferrex.android.core.browse.*
import com.ferrex.android.core.collections.*
import com.ferrex.android.core.image.BackdropImageSize
import com.ferrex.android.core.library.*
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext

internal data class PhoneBrowseQueryBinding(
    val controls: LibraryBrowseControls?,
    val state: LibraryBrowseControlsState,
    val admittedOrder: ResolvedLibraryQueryIndex?,
    val cards: List<LibraryMediaCard>,
    val summaries: MediaCardState,
    val loadVisible: suspend (List<String>) -> Unit,
)

private data class PreparedPhoneMovieQuery(val order: ResolvedLibraryQueryIndex, val cache: CachedMovieLibrary,
    val cards: List<LibraryMediaCard>, val backdropSize: BackdropImageSize?)

/** Root lifetime, query admission and hydration; no editor or other leaf owns these jobs. */
@Composable
internal fun rememberPhoneBrowseQuery(
    transport: LibraryIndexTransport?,
    resolver: CollectionOccurrenceResolver?,
    binding: LibraryIndexBinding?,
    library: LibraryInfo?,
    selection: LibraryBrowseSelection,
    movieCache: CachedMovieLibrary?,
    seriesCache: CachedSeriesLibrary?,
    cacheScope: ServerCacheScope?,
    backdropSize: BackdropImageSize?,
    online: Boolean,
    visible: Boolean,
    retain: (LibraryIndexBinding, LibraryInfo, LibraryBrowseSelection) -> Unit,
): PhoneBrowseQueryBinding {
    val liveResolver by rememberUpdatedState(resolver)
    val liveBinding by rememberUpdatedState(binding)
    val liveMovieCache by rememberUpdatedState(movieCache)
    val liveCacheScope by rememberUpdatedState(cacheScope)
    val liveBackdropSize by rememberUpdatedState(backdropSize)
    val liveSelection by rememberUpdatedState(selection)
    val liveRetain by rememberUpdatedState(retain)
    var preparedMovie by remember(transport, binding?.route?.sessionKey) { mutableStateOf<PreparedPhoneMovieQuery?>(null) }
    val index = remember(transport, binding?.route?.sessionKey) { transport?.let { LibraryIndexController(it) } }
    val controls = remember(transport, index) {
        if (transport == null || index == null) null else LibraryBrowseControls(transport, index,
            prepare = { order ->
                if (order.library.kind == LibraryKind.Movies) {
                    val cache = liveMovieCache
                    if (cache == null || cache.library.id != order.library.id || !order.binding.matchesCache(liveCacheScope)) {
                        LibraryIndexResult.Failure("Movie catalog is not ready for this query. Retry the selected library.")
                    } else {
                        val size = liveBackdropSize
                        val result = withContext(Dispatchers.Default) { resolveLibraryMovieCards(order.items, cache, size) }
                        if (!index.admitted(order) || liveBinding != order.binding || liveMovieCache?.accessor !== cache.accessor ||
                            !order.binding.matchesCache(liveCacheScope)) LibraryIndexResult.Failure("Movie query was superseded")
                        else when (result) {
                            is LibraryIndexResult.Success -> {
                                preparedMovie = PreparedPhoneMovieQuery(order, cache, result.value, size)
                                LibraryIndexResult.Success(Unit)
                            }
                            is LibraryIndexResult.Failure -> result
                            is LibraryIndexResult.Unsupported -> result
                            is LibraryIndexResult.Preparing -> result
                            is LibraryIndexResult.Incomplete -> result
                        }
                    }
                } else if (liveResolver == null) LibraryIndexResult.Failure("Series summaries are unavailable in this build")
                else LibraryIndexResult.Success(Unit)
            }, retain = { b, l, value -> liveRetain(b, l, value) })
    }
    DisposableEffect(controls) { onDispose { controls?.close() } }
    val empty = remember { mutableStateOf(LibraryBrowseControlsState()) }
    val observed by controls?.state?.collectAsState() ?: empty
    LaunchedEffect(controls, binding, library) {
        controls?.bind(binding, library, liveSelection)
        preparedMovie = null
    }
    LaunchedEffect(controls, binding, library, online, visible, movieCache?.accessor, cacheScope, backdropSize, resolver) {
        if (visible && online && binding != null && library != null && controls?.state?.value?.library == library &&
            (library.kind != LibraryKind.Movies || movieCache != null && binding.matchesCache(cacheScope)))
        {
            val existing = controls?.state?.value?.order
            val reusable = existing != null && controls?.admitted(existing) == true && existing.binding == binding && existing.library == library &&
                (library.kind != LibraryKind.Movies || preparedMovie?.let { it.order == existing && it.cache.accessor === movieCache?.accessor && it.backdropSize == backdropSize } == true)
            if (!reusable) controls?.refreshApplied()
        }
    }
    val order = observed.order?.takeIf {
        online && it.binding == binding && it.library == library && controls?.admitted(it) == true &&
            (it.library.kind != LibraryKind.Movies || preparedMovie?.let { prepared ->
                prepared.order == it && prepared.cache.accessor === movieCache?.accessor && prepared.backdropSize == backdropSize && it.binding.matchesCache(cacheScope)
            } == true)
    }
    val summaries = remember(resolver, controls) {
        resolver?.let { source -> MediaCardSummaryController(source) { captured ->
            controls?.state?.value?.order?.let { current -> controls.admitted(current) && phoneQueryCardBinding(current) == captured } == true
        } }
    }
    DisposableEffect(summaries) { onDispose { summaries?.close() } }
    val emptySummaries = remember { mutableStateOf(MediaCardState()) }
    val observedSummaries by summaries?.state?.collectAsState() ?: emptySummaries
    val cardBinding = order?.takeIf { it.library.kind == LibraryKind.Series }?.let(::phoneQueryCardBinding)
    LaunchedEffect(summaries, cardBinding) { summaries?.bind(cardBinding) }
    val currentSummaries = observedSummaries.takeIf { cardBinding != null && it.binding == cardBinding } ?: MediaCardState()
    val cards = remember(order, preparedMovie, currentSummaries.cards, seriesCache, backdropSize) {
        when (order?.library?.kind) {
            LibraryKind.Movies -> preparedMovie?.cards.orEmpty()
            LibraryKind.Series -> seriesIndexCards(order.library, order.items, currentSummaries.cards, seriesCache?.takeIf { order.binding.matchesCache(cacheScope) }, backdropSize)
            else -> emptyList()
        }
    }
    val viewport = remember(order) { BrowseViewportIndex(order?.items.orEmpty(), ::seriesEntryKey) }
    val rawErrors = selection.inputs?.parse(selection.draft)?.errors.orEmpty()
    val bound = binding != null && library != null && controls?.isBound(binding, library.id) == true
    val display = when {
        bound && online -> observed
        bound -> observed.copy(capabilities = null, order = null, error = "Browse needs a current connection")
        else -> LibraryBrowseControlsState(library = library, selection = selection,
            draftError = rawErrors.values.firstOrNull(), inputErrors = rawErrors,
            error = if (transport == null) "Library query service is unavailable" else "Browse needs a current connection and grant")
    }
    return PhoneBrowseQueryBinding(controls, display, order, cards, currentSummaries) { keys ->
        if (visible && order != null && cardBinding != null && controls?.admitted(order) == true) {
            val demand = viewport.window(keys).sortedBy { if (seriesEntryKey(it) in keys) 0 else 1 }.map { it.media_id }
            summaries?.load(cardBinding, demand)
        }
    }
}

private fun phoneQueryCardBinding(order: ResolvedLibraryQueryIndex) = MediaCardBinding(
    CollectionAuthority(order.binding.origin, order.binding.route.identity.accountId, order.binding.route.sessionKey,
        order.binding.route.grantKey, order.binding.route.epoch), "library:${order.library.id}:${order.query.identityKey}:${order.generation}", order.stamp.catalog_sequence)
