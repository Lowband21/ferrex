package com.ferrex.android.navigation

import android.os.Bundle
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.lifecycle.SavedStateHandle
import androidx.lifecycle.ViewModel
import androidx.lifecycle.viewModelScope
import com.ferrex.android.core.auth.SessionState
import com.ferrex.android.core.browse.*
import com.ferrex.android.core.contentaccess.ContentAccessState
import com.ferrex.android.core.collections.*
import kotlinx.coroutines.flow.first
import com.ferrex.android.core.detail.DetailCache
import com.ferrex.android.core.detail.DetailLoadResult
import com.ferrex.android.core.library.*
import com.ferrex.android.core.playback.MediaRoutePersistence
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.Job
import kotlinx.coroutines.currentCoroutineContext
import kotlinx.coroutines.ensureActive
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.combine
import kotlinx.coroutines.launch

/** Activity-retained presentation owner. It has no command, auth-write or player dependencies. */
class PhoneShellViewModel internal constructor(
    private val savedState: SavedStateHandle,
    private val sessions: StateFlow<SessionState>,
    private val authorities: StateFlow<ContentAccessState>,
    private val resolve: suspend (RouteRestoreBinding, PhoneShellRestoreEnvelope) -> PhoneShellRestoreEnvelope?,
    private val layoutPreferences: LayoutPreferenceRepository? = null,
    searchRepository: com.ferrex.android.core.search.MediaSearchRepository? = null,
    private val now: () -> Long = System::currentTimeMillis,
) : ViewModel() {
    internal var state by mutableStateOf<PhoneShellRestoreEnvelope?>(null)
        private set
    internal var resolving by mutableStateOf(false)
        private set
    internal var detailVisit by mutableStateOf(Any())
        private set
    private var pending = PhoneShellRestoreEnvelope.decode(savedState[PhoneShellRestoreEnvelope.KEY])
    private var binding: RouteRestoreBinding? = null
    private var revision = 0L
    private var readJob: Job? = null
    private var closed = false
    private var layoutState by mutableStateOf(LayoutPreferenceState())
    internal var admissionGeneration by mutableStateOf(0L)
        private set
    internal var collectionsPending by mutableStateOf(false)
        private set
    internal val retainedSearch = searchRepository?.let { repository ->
        com.ferrex.android.core.search.PhoneSearchController(viewModelScope, repository, reviewedDiscovery = true) { captured ->
            accepts(captured.route) && com.ferrex.android.core.contentaccess.ContentAccessAuthority.isCurrent(captured.scope)
        }
    }

    /** The envelope after the last scroll frame, not yet written to [savedState]. */
    private var unsavedScroll: PhoneShellRestoreEnvelope? = null

    init {
        layoutPreferences?.let { repository -> viewModelScope.launch { repository.state.collect { layoutState = it } } }
        if (pending == null) savedState.remove<String>(PhoneShellRestoreEnvelope.KEY)
        // Scroll frames stay off the bridge: their envelope is written when the system saves state.
        savedState.setSavedStateProvider(SCROLL_FLUSH_KEY) { flushScroll(); Bundle() }
        viewModelScope.launch {
            combine(sessions, authorities) { session, authority -> session to authority }
                .collect { (session, authority) -> bind(session, authority) }
        }
    }

    private fun currentBinding() = RouteRestoreBinding.current(sessions.value, authorities.value, now())
    internal val hasPendingRestore: Boolean get() = state != pending
    internal fun isAdmitted(): Boolean = !closed && state != null && binding != null && binding == currentBinding()

    internal fun actionBinding(): RouteRestoreBinding? = binding?.takeIf { isAdmitted() }
    internal fun accepts(expected: RouteRestoreBinding?): Boolean = expected != null && expected == binding && isAdmitted()
    internal fun dispatch(expected: RouteRestoreBinding?, action: () -> Unit) {
        if (accepts(expected)) action()
    }

    private fun bind(session: SessionState, authority: ContentAccessState) {
        val next = RouteRestoreBinding.current(session, authority, now())
        if (next != null && next == binding) return
        revision++
        admissionGeneration++
        readJob?.cancel()
        if (!hasPendingRestore) pending = state ?: pending
        state = null
        detailVisit = Any()
        retainedSearch?.invalidate()
        binding = next
        resolving = false
        val authenticated = session as? SessionState.Authenticated
        if (session !is SessionState.Loading && authenticated == null ||
            authenticated != null && pending?.identity?.matches(authenticated) == false ||
            next != null && pending?.identity?.let { it != next.identity } == true) {
            pending = null
            unsavedScroll = null
            savedState.remove<String>(PhoneShellRestoreEnvelope.KEY)
        }
        if (next == null) return
        val candidate = pending
        collectionsPending = candidate?.collections?.isNotEmpty() == true
        if (candidate == null) {
            publish(PhoneShellRestoreEnvelope(next.identity))
            return
        }
        resolvePending(next, candidate)
    }

    internal fun retryAdmission() {
        val captured = binding ?: return
        if (captured != currentBinding()) return
        pending?.let { resolvePending(captured, it) }
    }

    private fun resolvePending(captured: RouteRestoreBinding, candidate: PhoneShellRestoreEnvelope) {
        val request = ++revision
        readJob?.cancel()
        resolving = true
        readJob = viewModelScope.launch {
            val resolved = try {
                resolve(captured, candidate)
            } catch (_: CancellationException) {
                // A shared read can be cancelled by its initiating caller while this owner is active.
                // Owner cancellation still propagates; the request/binding fences below guard recovery.
                currentCoroutineContext().ensureActive()
                null
            } catch (_: Exception) {
                null
            }
            if (request != revision || captured != currentBinding() || captured != binding) return@launch
            resolving = false
            if (resolved != null && resolved.identity == captured.identity) {
                collectionsPending = resolved.collections.isNotEmpty()
                // Migration restores the captured mode of the admitted visit, never a durable choice.
                val visits = resolved.layoutVisits.ifEmpty {
                    listOf(PhoneLayoutVisit("browse:${resolved.browseVisit}", LayoutView.Browse, LayoutChoice.valueOf(resolved.browseLayout)),
                        PhoneLayoutVisit("collection:${resolved.collections.lastOrNull()?.navigationId ?: resolved.collectionDirectoryVisit}",
                            LayoutView.Collections, LayoutChoice.valueOf(resolved.collectionLayout)))
                }
                publish(resolved.copy(layoutVisits = visits))
                admissionGeneration++
            } else {
                // Existing Home recovery remains usable. Keep the quarantined candidate for Retry.
                state = PhoneShellRestoreEnvelope(captured.identity)
            }
        }
    }

    /**
     * A scroll frame only moves a viewport the envelope already records, so the envelope stays
     * within its bounds and is neither bounded nor encoded through Rust per frame.
     */
    private fun publish(value: PhoneShellRestoreEnvelope, scrollFrame: Boolean = false) {
        val bounded = if (scrollFrame) value else value.bounded()
        if (state == null || state?.detail != bounded.detail || state?.destination != bounded.destination) detailVisit = Any()
        state = bounded
        pending = bounded
        if (scrollFrame) {
            unsavedScroll = bounded
        } else {
            unsavedScroll = null
            savedState[PhoneShellRestoreEnvelope.KEY] = PhoneShellRestoreEnvelope.encode(bounded)
        }
    }

    private fun flushScroll() {
        val unsaved = unsavedScroll ?: return
        unsavedScroll = null
        savedState[PhoneShellRestoreEnvelope.KEY] = PhoneShellRestoreEnvelope.encode(unsaved)
    }

    internal fun change(update: (PhoneShellRestoreEnvelope) -> PhoneShellRestoreEnvelope) = applyChange(false, update)

    private fun applyChange(scrollFrame: Boolean, update: (PhoneShellRestoreEnvelope) -> PhoneShellRestoreEnvelope) {
        if (!isAdmitted()) return
        revision++
        readJob?.cancel()
        resolving = false
        val before = state!!
        var after = update(before)
        if (before.destination != after.destination) {
            after = after.copy(detailCallers = emptyList())
            if (after.selectedDestination == PhoneShellDestination.Libraries) after = after.copy(browseVisit = java.util.UUID.randomUUID().toString())
            if (after.selectedDestination == PhoneShellDestination.Collections) after = after.copy(collectionDirectoryVisit = java.util.UUID.randomUUID().toString())
        }
        publish(after, scrollFrame)
    }

    internal fun layoutMode(view: LayoutView, key: String): LayoutChoice {
        if (view == LayoutView.Browse) state?.selectedView?.layout?.let { return LayoutChoice.valueOf(it) }
        state?.layoutVisits?.lastOrNull { it.view == view && it.key == key }?.let { return it.mode }
        val choices = layoutState.takeIf { it.binding == actionBinding() && it.binding != null }?.choices
        return choices?.mode(view) ?: LayoutChoices().mode(view)
    }

    internal fun recordLayoutVisit(expected: RouteRestoreBinding?, generation: Long, view: LayoutView, key: String, mode: LayoutChoice) {
        if (!accepts(expected) || admissionGeneration != generation || key.length !in 1..8192 ||
            state?.layoutVisits?.any { it.view == view && it.key == key } == true) return
        change { it.copy(layoutVisits = it.layoutVisits + PhoneLayoutVisit(key, view, mode)) }
    }

    internal fun selectLayout(expected: RouteRestoreBinding?, generation: Long, view: LayoutView, key: String, mode: LayoutChoice): Boolean {
        if (!accepts(expected) || admissionGeneration != generation || expected == null) return false
        val value = state ?: return false
        val activeKey = when (view) {
            LayoutView.Browse -> "browse:${value.browseVisit}"
            LayoutView.Collections -> "collection:${value.collections.lastOrNull()?.navigationId ?: value.collectionDirectoryVisit}"
            LayoutView.Channels -> return false
        }
        if (key != activeKey) return false
        if (layoutPreferences != null && !layoutPreferences.select(expected, view, mode)) return false
        change { old -> old.copy(
            browseLayout = if (view == LayoutView.Browse) mode.name else old.browseLayout,
            collectionLayout = if (view == LayoutView.Collections) mode.name else old.collectionLayout,
            layoutVisits = old.layoutVisits.filterNot { it.view == view && it.key == key } + PhoneLayoutVisit(key, view, mode),
        ).let { if (view == LayoutView.Browse) it.updateLibraryView(it.selectedTab) { library -> library.copy(layout = mode.name) } else it } }
        return true
    }

    internal fun selectDetail(route: MediaRouteArgs?) {
        val captured = binding ?: return
        if (route != null && (route.libraryId !in captured.permittedLibraries || MediaRoutePersistence.encode(route).length > 8192)) return
        change { it.copy(detail = route?.let(MediaRoutePersistence::encode), detailCallers = emptyList()) }
    }

    internal fun openNestedDetail(route: MediaRouteArgs) {
        val captured = binding ?: return
        if (route.libraryId !in captured.permittedLibraries || MediaRoutePersistence.encode(route).length > 8192) return
        change { old -> if (old.detailRoute == route) old else old.copy(
            detail = MediaRoutePersistence.encode(route), detailCallers = (old.detailCallers + listOfNotNull(old.detail)).takeLast(8)) }
    }

    internal fun backFromDetail() {
        val captured = binding ?: return
        change { old ->
            val callers = old.detailCallers.filter { MediaRoutePersistence.decode(it)?.libraryId in captured.permittedLibraries }
            old.copy(detail = callers.lastOrNull(), detailCallers = callers.dropLast(1))
        }
    }

    internal fun selectLibrary(id: String?, tab: HomeLibraryTab) {
        if (id != null && (id.length !in 1..2048 || id !in (binding?.permittedLibraries ?: emptySet()))) return
        change { if (tab == HomeLibraryTab.Movies) it.copy(movieLibraryId = id, tab = tab.name) else it.copy(seriesLibraryId = id, tab = tab.name) }
    }

    internal fun recordCollections(frames: List<PhoneCollectionFrame>) {
        if (!collectionsPending && !hasPendingRestore && state?.collections != frames) change { it.copy(collections = frames) }
    }

    /** A view may detach while these read-only controller jobs continue. No failure acknowledges saved frames. */
    internal suspend fun restoreCollections(controller: CollectionSaveController): Boolean {
        val captured = actionBinding() ?: return false
        if (hasPendingRestore) return false
        val generation = admissionGeneration
        val frames = state!!.collections
        fun current() = accepts(captured) && admissionGeneration == generation
        if (frames.isEmpty()) {
            collectionsPending = false
            return true
        }
        if (!collectionsPending) return true
        val expected = CollectionAuthority(captured.identity.serverUrl, captured.identity.accountId,
            captured.sessionKey, captured.grantKey, captured.epoch)
        controller.state.first { it.authority == expected }
        var directory: List<CollectionSummary>? = null
        for ((index, frame) in frames.withIndex()) {
            if (!current() || controller.state.value.authority != expected) return false
            val existing = (controller.state.value.inspectionParents + listOfNotNull(controller.state.value.inspection)).getOrNull(index)
            if (existing != null) {
                if (existing.collectionId != frame.collectionId || existing.caller.surfaceKey != frame.callerDestination ||
                    existing.caller.route?.let(MediaRoutePersistence::encode) != frame.callerDetail) return false
                if (existing.snapshot != null && !existing.loading) continue
                if (index != frames.lastIndex) return false
                if (!existing.loading) controller.refreshInspection()
            } else {
                if (directory == null) {
                    controller.loadDirectory()
                    val read = controller.state.first {
                        it.authority != expected || !it.directoryLoading && it.directoryError == null
                    }
                    if (!current() || read.authority != expected) return false
                    directory = read.destinations
                }
                val entry = directory.firstOrNull { it.identity.id == frame.collectionId } ?: return false
                controller.inspect(frame.collectionId, entry.title,
                    CollectionCaller(frame.callerDetail?.let(MediaRoutePersistence::decode), frame.callerDestination))
            }
            // A transient error stays pending. Existing Retry/Refresh may complete this same read path.
            val read = controller.state.first {
                it.authority != expected || it.inspection?.snapshot != null && it.inspection?.loading == false
            }
            if (!current() || read.authority != expected || read.inspection?.collectionId != frame.collectionId) return false
        }
        if (!current()) return false
        val restored = controller.state.value.inspectionParents + listOfNotNull(controller.state.value.inspection)
        if (restored.size != frames.size || restored.any { it.snapshot == null || it.loading }) return false
        val replacements = frames.zip(restored).associate { (old, fresh) -> "collection:${old.navigationId}" to "collection:${fresh.navigationId}" }
        val value = state!!
        collectionsPending = false
        publish(value.copy(
            collections = restored.map { PhoneCollectionFrame(it.collectionId, it.navigationId,
                it.caller.route?.let(MediaRoutePersistence::encode), it.caller.surfaceKey) },
            viewports = value.viewports.map { anchor -> anchor.copy(key = replacements.entries.firstOrNull { anchor.key == it.key || anchor.key.startsWith(it.key + ":") }?.let { it.value + anchor.key.removePrefix(it.key) } ?: anchor.key) },
            layoutVisits = value.layoutVisits.map { visit -> visit.copy(key = replacements[visit.key] ?: visit.key) },
        ))
        return true
    }

    internal fun viewport(key: String): PhoneViewport? = state?.viewports?.lastOrNull { it.key == key }
    internal fun recordViewport(anchor: PhoneViewport) {
        if (hasPendingRestore || collectionsPending && anchor.key.startsWith("collection:") || anchor.index < 0 || anchor.offset < 0 || anchor.key.length !in 1..8192 ||
            (anchor.itemId != null && anchor.itemId.length !in 1..2048) || viewport(anchor.key) == anchor) return
        // A new key is a discrete change; moving a recorded one is a scroll frame.
        applyChange(scrollFrame = viewport(anchor.key) != null) {
            it.copy(viewports = it.viewports.filterNot { old -> old.key == anchor.key } + anchor)
        }
    }

    override fun onCleared() {
        closed = true
        revision++
        binding = null
        readJob?.cancel()
        retainedSearch?.close()
        super.onCleared()
    }

    internal companion object {
        private const val SCROLL_FLUSH_KEY = PhoneShellRestoreEnvelope.KEY + ".scroll"

        /** Only existing authorized library reads; no operation replay or playback preparation. */
        fun resolver(repository: LibraryRepository): suspend (RouteRestoreBinding, PhoneShellRestoreEnvelope) -> PhoneShellRestoreEnvelope? = resolve@{ binding, candidate ->
            val scope = ServerCacheScope.from(binding.identity.serverUrl, binding.identity.accountId)
            if (scope.authorizationKey != binding.grantKey || scope.authorizationEpoch != binding.epoch) null else {
                val loaded = repository.refreshLibraries(scope, candidate.selectedLibraryId, syncSelected = false)
                val failed = loaded.freshness is LibraryFreshness.ErrorRetryable ||
                    loaded.freshness is LibraryFreshness.CorruptRebuilding || loaded.freshness is LibraryFreshness.Syncing
                if (failed) null else {
                    val allowed = loaded.libraries.filter { it.id in binding.permittedLibraries }
                    val movie = candidate.movieLibraryId?.takeIf { id -> allowed.any { it.id == id && it.kind == LibraryKind.Movies } }
                    val series = candidate.seriesLibraryId?.takeIf { id -> allowed.any { it.id == id && it.kind == LibraryKind.Series } }
                    val detail = candidate.detailRoute?.takeIf { it.libraryId in binding.permittedLibraries }
                    val detailCallers = candidate.detailCallers.mapNotNull(MediaRoutePersistence::decode).filter { it.libraryId in binding.permittedLibraries }
                    val callers = detailCallers + candidate.collections.mapNotNull { it.callerDetail?.let(MediaRoutePersistence::decode) }
                    val required = setOfNotNull(if (candidate.selectedTab == HomeLibraryTab.Movies) movie else null, detail?.libraryId) + callers.mapNotNull { it.libraryId }
                    if (required.any { it in binding.permittedLibraries && allowed.none { library -> library.id == it } }) return@resolve null
                    for (library in allowed.filter { it.id in required }) {
                        val synced = when (library.kind) {
                            LibraryKind.Movies -> repository.syncMovieLibrary(scope, library, allowed)
                            LibraryKind.Series -> continue // Restore the permitted route; its visible detail hydrates only that series bundle.
                            LibraryKind.Unknown -> return@resolve null
                        }
                        // An empty/partial offline cache cannot prove deletion. Only complete fresh media can.
                        if (synced.scope != scope || synced.selectedLibraryId != library.id ||
                            synced.freshness !is LibraryFreshness.Fresh && synced.freshness !is LibraryFreshness.Empty) return@resolve null
                    }
                    val resolved = detail?.takeIf { it.mediaType != BrowseMediaType.Movie || DetailCache.resolve(repository.state.value, it) !is DetailLoadResult.Missing }
                    candidate.copy(
                        movieLibraryId = movie,
                        seriesLibraryId = series,
                        detail = resolved?.let(MediaRoutePersistence::encode),
                        detailCallers = if (resolved == null) emptyList() else detailCallers.filter {
                            allowed.any { library -> library.id == it.libraryId } &&
                                (it.mediaType != BrowseMediaType.Movie || DetailCache.resolve(repository.state.value, it) !is DetailLoadResult.Missing)
                        }.map(MediaRoutePersistence::encode),
                        collections = candidate.collections.map { frame ->
                            val caller = frame.callerDetail?.let(MediaRoutePersistence::decode)
                            frame.copy(callerDetail = caller?.takeIf {
                                it.libraryId in binding.permittedLibraries && (it.mediaType != BrowseMediaType.Movie || DetailCache.resolve(repository.state.value, it) !is DetailLoadResult.Missing)
                            }?.let(MediaRoutePersistence::encode))
                        },
                        libraries = candidate.libraries.filter { entry -> allowed.any { it.id == entry.libraryId } },
                        // Permission changes must not retain old protected item anchors.
                        viewports = candidate.viewports.filter { anchor ->
                            if (!anchor.key.startsWith("library:")) true else {
                                val parts = anchor.key.split(':')
                                if (parts.getOrNull(1) in setOf("Movies", "Series"))
                                    allowed.any { it.kind.name == parts[1] && it.id == parts.getOrNull(2) }
                                else parts.size == 6 && parts.subList(1, 3).all { id -> id == "null" || allowed.any { it.id == id } }
                            }
                        },
                    ).withConcreteLibraries(allowed)
                }
            }
        }
    }
}
