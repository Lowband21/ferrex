package com.ferrex.android.ui.home

import androidx.compose.runtime.*
import com.ferrex.android.core.browse.*
import com.ferrex.android.core.collections.*
import com.ferrex.android.core.image.BackdropImageSize
import com.ferrex.android.core.library.*
import com.ferrex.android.ui.components.RereadAfterOutage
import kotlinx.coroutines.CoroutineDispatcher
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch

internal data class PhoneBrowseQueryBinding(
    val controls: LibraryBrowseControls?,
    val state: LibraryBrowseControlsState,
    val admittedOrder: ResolvedLibraryQueryIndex?,
    val cards: List<LibraryMediaCard>,
    val summaries: MediaCardState,
    val loadVisible: suspend (List<String>) -> Unit,
)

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
    queryDispatcher: CoroutineDispatcher = Dispatchers.Default,
    retain: (LibraryIndexBinding, LibraryInfo, LibraryBrowseSelection) -> Unit,
): PhoneBrowseQueryBinding {
    val liveResolver by rememberUpdatedState(resolver)
    val liveSelection by rememberUpdatedState(selection)
    val liveRetain by rememberUpdatedState(retain)
    val index = remember(transport, binding?.route?.sessionKey, queryDispatcher) { transport?.let { LibraryIndexController(it, queryDispatcher) } }
    val controls = remember(transport, index) {
        if (transport == null || index == null) null else LibraryBrowseControls(transport, index,
            prepare = {
                if (liveResolver == null) LibraryIndexResult.Failure("Browse summaries are unavailable in this build")
                else LibraryIndexResult.Success(Unit)
            }, retain = { b, l, value -> liveRetain(b, l, value) })
    }
    DisposableEffect(controls) { onDispose { controls?.close() } }
    val empty = remember { mutableStateOf(LibraryBrowseControlsState()) }
    val observed by controls?.state?.collectAsState() ?: empty
    LaunchedEffect(controls, binding, library) {
        controls?.bind(binding, library, liveSelection)
    }
    LaunchedEffect(controls, binding, library, online, visible, resolver) {
        if (visible && online && binding != null && library != null && controls?.state?.value?.library == library)
        {
            val existing = controls?.state?.value?.order
            val reusable = existing != null && controls?.admitted(existing) == true && existing.binding == binding && existing.library == library
            if (!reusable) controls?.refreshApplied()
        }
    }
    val order = observed.order?.takeIf {
        online && it.binding == binding && it.library == library && controls?.admitted(it) == true
    }
    val summaries = remember(resolver, controls) {
        resolver?.let { source -> MediaCardSummaryController(source) { captured ->
            controls?.state?.value?.order?.let { current -> controls.admitted(current) && phoneQueryCardBinding(current) == captured } == true
        } }
    }
    DisposableEffect(summaries) { onDispose { summaries?.close() } }
    val emptySummaries = remember { mutableStateOf(MediaCardState()) }
    val observedSummaries by summaries?.state?.collectAsState() ?: emptySummaries
    val cardBinding = order?.let(::phoneQueryCardBinding)
    LaunchedEffect(summaries, cardBinding) { summaries?.bind(cardBinding) }
    val currentSummaries = observedSummaries.takeIf { cardBinding != null && it.binding == cardBinding } ?: MediaCardState()
    val scope = rememberCoroutineScope()
    RereadAfterOutage { if (observed.error != null || currentSummaries.error != null) scope.launch { controls?.refreshApplied() } }
    // Each viewport batch publishes a new summary map; the overlay rebuilds only the positions whose summary changed
    // and recomputes every card when the order, caches, cache scope or backdrop size change.
    val cardOverlay = remember { LibraryIndexCardOverlay() }
    val cards = remember(order, currentSummaries.cards, movieCache, seriesCache, cacheScope, backdropSize) {
        cardOverlay.cards(order, currentSummaries.cards, movieCache, seriesCache, cacheScope, backdropSize)
    }
    val viewport = remember(order) { BrowseViewportIndex(order?.items.orEmpty(), ::libraryEntryKey) }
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
            val demand = viewport.window(keys).sortedBy { if (libraryEntryKey(it) in keys) 0 else 1 }.map { it.media_id }
            summaries?.load(cardBinding, demand)
        }
    }
}

private fun phoneQueryCardBinding(order: ResolvedLibraryQueryIndex) = MediaCardBinding(
    CollectionAuthority(order.binding.origin, order.binding.route.identity.accountId, order.binding.route.sessionKey,
        order.binding.route.grantKey, order.binding.route.epoch), "library:${order.library.id}:${order.query.identityKey}:${order.generation}", order.stamp.catalog_sequence)
