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
import com.ferrex.presentation.core.Authority
import com.ferrex.presentation.core.ItemKey
import com.ferrex.presentation.core.NavResult
import com.ferrex.presentation.core.RestoreState
import java.util.Base64

/**
 * The routes a restore read checks, with the host route each stored frame showed: [items] names
 * the navigation controller's detail items, each with the route this host uses to read it.
 */
internal data class PhoneRestoreRequest(val shell: PhoneShellRestoreEnvelope, val items: List<Pair<ItemKey, MediaRouteArgs>>)

/** A finished restore read: the shell state it admits and the detail items that no longer exist. */
internal data class PhoneRestoreRead(val shell: PhoneShellRestoreEnvelope, val missing: List<ItemKey>)

/**
 * Activity-retained presentation owner. It has no command, auth-write or player dependencies.
 *
 * It hosts the shared navigation controller ([navigation]) for the phone shell: it binds the
 * authority, delivers the stored stack once per account and server, stores the controller's bytes
 * (I5), and carries out its restore reads. The non-navigation shell state (library selections,
 * viewports, layout visits, the search draft) stays a Rust-validated envelope (Phase 2 browse
 * controls) admitted by the same reads.
 */
class PhoneShellViewModel internal constructor(
    private val savedState: SavedStateHandle,
    private val sessions: StateFlow<SessionState>,
    private val authorities: StateFlow<ContentAccessState>,
    private val resolve: suspend (RouteRestoreBinding, PhoneRestoreRequest) -> PhoneRestoreRead?,
    private val layoutPreferences: LayoutPreferenceRepository? = null,
    searchRepository: com.ferrex.android.core.search.MediaSearchRepository? = null,
    private val now: () -> Long = System::currentTimeMillis,
) : ViewModel() {
    internal var state by mutableStateOf<PhoneShellRestoreEnvelope?>(null)
        private set
    internal val navigation = PhoneNavigation()
    private var pending = PhoneShellRestoreEnvelope.decode(savedState[PhoneShellRestoreEnvelope.KEY])
    private var binding: RouteRestoreBinding? = null
    private var authority: Authority? = null
    private var sessionEpoch: Pair<String, String>? = null
    private var corpus: Pair<String, Long>? = null
    private var epoch = 0uL
    private var corpusRevision = 0uL
    private var readJob: Job? = null
    private var closed = false
    private var layoutState by mutableStateOf(LayoutPreferenceState())
    internal var admissionGeneration by mutableStateOf(0L)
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
        navigation.host = object : PhoneNavigation.Host {
            override fun persist(bytes: ByteArray) {
                if (bytes.isEmpty()) savedState.remove<String>(NAVIGATION_KEY)
                else savedState[NAVIGATION_KEY] = Base64.getEncoder().encodeToString(bytes)
                state?.let { save(it) }
            }
            override fun resolveRestore(op: ULong, authority: Authority, items: List<ItemKey>, collections: List<String>) =
                read(op, items)
        }
        // Scroll frames stay off the bridge: their envelope is written, and the top frame's anchor
        // crosses as one Observe, when the system saves state.
        savedState.setSavedStateProvider(SCROLL_FLUSH_KEY) {
            flushScroll()
            if (isAdmitted()) navigation.observe()
            Bundle()
        }
        viewModelScope.launch {
            combine(sessions, authorities) { session, authority -> session to authority }
                .collect { (session, authority) -> bind(session, authority) }
        }
    }

    private fun currentBinding() = RouteRestoreBinding.current(sessions.value, authorities.value, now())
    internal val hasPendingRestore: Boolean get() = state == null || navigation.restore != RestoreState.IDLE
    internal fun isAdmitted(): Boolean = !closed && state != null && binding != null && binding == currentBinding()

    internal fun actionBinding(): RouteRestoreBinding? = binding?.takeIf { isAdmitted() }
    internal fun accepts(expected: RouteRestoreBinding?): Boolean = expected != null && expected == binding && isAdmitted()
    internal fun dispatch(expected: RouteRestoreBinding?, action: () -> Unit) {
        if (accepts(expected)) action()
    }

    /**
     * The controller's authority (D17): the account, the server with its identity, a session epoch
     * minted here for each login or session, and a corpus revision for each grant or policy change.
     */
    private fun authorityOf(next: RouteRestoreBinding): Authority {
        val session = next.sessionKey to next.identity.loginGeneration
        if (session != sessionEpoch) { sessionEpoch = session; epoch++ }
        val grant = next.grantKey to next.epoch
        if (grant != corpus) { corpus = grant; corpusRevision++ }
        return Authority(next.identity.accountId, next.identity.serverUrl + "#" + next.identity.serverId, epoch, corpusRevision)
    }

    private fun bind(session: SessionState, access: ContentAccessState) {
        val next = RouteRestoreBinding.current(session, access, now())
        if (next != null && next == binding) return
        admissionGeneration++
        readJob?.cancel()
        retainedSearch?.invalidate()
        binding = next
        val authenticated = session as? SessionState.Authenticated
        val signedOut = session !is SessionState.Loading && authenticated == null
        if (signedOut || authenticated != null && pending?.identity?.matches(authenticated) == false ||
            next != null && pending?.identity?.let { it != next.identity } == true) {
            pending = null
            unsavedScroll = null
            savedState.remove<String>(PhoneShellRestoreEnvelope.KEY)
        }
        if (next == null) {
            // Signing out drops the stack and its stored bytes; a lapsed grant only pauses actions.
            if (signedOut) {
                authority = null
                navigation.bind(null)
            }
            if (!signedOut && state != null) pending = state
            state = null
            return
        }
        val bound = authorityOf(next)
        val identity = authority?.let { it.account == bound.account && it.server == bound.server } == true
        authority = bound
        navigation.bind(bound)
        navigation.permitted(next.permittedLibraries.toList())
        if (identity && pending != null && state == null && navigation.restore == RestoreState.IDLE) {
            // The same account and server after a lapsed grant: its shell state comes back as it was.
            publish(pending!!)
            return
        }
        if (identity) return
        // The stored stack is delivered once per account and server; its reads admit the shell too.
        state = null
        pending?.frameRoutes?.let { stored ->
            navigation.adoptRoutes(stored.mapNotNull { frame -> MediaRoutePersistence.decode(frame.route)?.let { frame.frame.toULong() to it } }.toMap())
        }
        val stored = savedState.get<String>(NAVIGATION_KEY)?.takeIf { it.length <= MAX_STORED_TEXT }
            ?.let { runCatching { Base64.getDecoder().decode(it) }.getOrNull() } ?: ByteArray(0)
        navigation.restoreStored(stored)
        if (navigation.restore == RestoreState.IDLE) {
            // Nothing stored for this account and server: the shell starts fresh with the stack.
            pending = null
            publish(PhoneShellRestoreEnvelope(next.identity))
        }
    }

    /** Retry a stored stack's reads after they failed (the controller ignores it otherwise). */
    internal fun retryAdmission() {
        if (binding != null && binding == currentBinding()) navigation.retryRestore()
    }

    /** Carries out ResolveRestore: the host's reads, answered by one Effect step (I2 in Rust). */
    private fun read(op: ULong, items: List<ItemKey>) {
        val captured = binding ?: return
        val candidate = navigation.restore == RestoreState.RESOLVING
        val shell = (if (candidate) pending else state) ?: PhoneShellRestoreEnvelope(captured.identity)
        val routes = items.map { item -> item to (navigation.routeOf(item)) }
        readJob?.cancel()
        readJob = viewModelScope.launch {
            val read = try {
                resolve(captured, PhoneRestoreRequest(shell, routes))
            } catch (_: CancellationException) {
                // A shared read can be cancelled by its initiating caller while this owner is active.
                currentCoroutineContext().ensureActive()
                null
            } catch (_: Exception) {
                null
            }
            if (closed) return@launch
            navigation.resolved(op, read?.let { NavResult.Resolved(it.missing, emptyList()) } ?: NavResult.Failed)
            if (!candidate || captured != binding) return@launch
            when (navigation.restore) {
                RestoreState.IDLE -> if (read != null && read.shell.identity == captured.identity) {
                    pending = read.shell
                    publish(read.shell)
                    admissionGeneration++
                }
                // Home stays usable; the stored stack waits for Retry.
                RestoreState.FAILED -> if (state == null) state = PhoneShellRestoreEnvelope(captured.identity)
                RestoreState.RESOLVING -> Unit
            }
        }
    }

    /**
     * A scroll frame only moves a viewport the envelope already records, so the envelope stays
     * within its bounds and is neither bounded nor encoded through Rust per frame.
     */
    private fun publish(value: PhoneShellRestoreEnvelope, scrollFrame: Boolean = false) {
        val bounded = if (scrollFrame) value else value.bounded()
        state = bounded
        pending = bounded
        if (scrollFrame) unsavedScroll = bounded else save(bounded)
    }

    /** The shell envelope with the host routes of the frames this process opened. */
    private fun save(value: PhoneShellRestoreEnvelope) {
        unsavedScroll = null
        val routes = navigation.frameRoutes().map { (frame, route) -> PhoneFrameRoute(frame.toLong(), MediaRoutePersistence.encode(route)) }
        savedState[PhoneShellRestoreEnvelope.KEY] = PhoneShellRestoreEnvelope.encode(value.copy(frameRoutes = routes))
    }

    private fun flushScroll() {
        val unsaved = unsavedScroll ?: return
        save(unsaved)
    }

    internal fun change(update: (PhoneShellRestoreEnvelope) -> PhoneShellRestoreEnvelope) = applyChange(false, update)

    private fun applyChange(scrollFrame: Boolean, update: (PhoneShellRestoreEnvelope) -> PhoneShellRestoreEnvelope) {
        if (!isAdmitted()) return
        publish(update(state!!), scrollFrame)
    }

    /** The layout-visit key of the browse root's current visit (a Rust VisitId). */
    internal fun browseVisitKey(): String = "browse:" + (navigation.rootVisit(PhoneShellDestination.Libraries) ?: 0uL)

    /** The layout-visit key of the collection on top (its FrameId), or of the directory's visit. */
    internal fun collectionVisitKey(): String = navigation.collectionFrame()?.let { "collection:frame:$it" }
        ?: ("collection:directory:" + (navigation.rootVisit(PhoneShellDestination.Collections) ?: 0uL))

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
            LayoutView.Browse -> browseVisitKey()
            LayoutView.Collections -> collectionVisitKey()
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

    /** Whether [route] may open here: its library is permitted and its host route is bounded. */
    internal fun admits(route: MediaRouteArgs): Boolean {
        val captured = binding ?: return false
        return route.libraryId in captured.permittedLibraries && MediaRoutePersistence.encode(route).length <= 8192
    }

    internal fun selectLibrary(id: String?, tab: HomeLibraryTab) {
        if (id != null && (id.length !in 1..2048 || id !in (binding?.permittedLibraries ?: emptySet()))) return
        change { if (tab == HomeLibraryTab.Movies) it.copy(movieLibraryId = id, tab = tab.name) else it.copy(seriesLibraryId = id, tab = tab.name) }
    }

    internal fun viewport(key: String): PhoneViewport? = state?.viewports?.lastOrNull { it.key == key }
    internal fun recordViewport(anchor: PhoneViewport) {
        if (hasPendingRestore || anchor.index < 0 || anchor.offset < 0 || anchor.key.length !in 1..8192 ||
            (anchor.itemId != null && anchor.itemId.length !in 1..2048) || viewport(anchor.key) == anchor) return
        // A new key is a discrete change; moving a recorded one is a scroll frame.
        applyChange(scrollFrame = viewport(anchor.key) != null) {
            it.copy(viewports = it.viewports.filterNot { old -> old.key == anchor.key } + anchor)
        }
    }

    override fun onCleared() {
        closed = true
        binding = null
        readJob?.cancel()
        retainedSearch?.close()
        super.onCleared()
    }

    internal companion object {
        private const val SCROLL_FLUSH_KEY = PhoneShellRestoreEnvelope.KEY + ".scroll"
        /** The navigation controller's stored stack, as Base64 text (I5). */
        const val NAVIGATION_KEY = "ferrex.phone.navigation.v1"
        private const val MAX_STORED_TEXT = (64 * 1024 / 3 + 1) * 4

        /**
         * Carries out a restore read with existing authorized library reads only; no operation
         * replay or playback preparation. Null when a read failed: nothing can be concluded.
         */
        fun resolver(repository: LibraryRepository): suspend (RouteRestoreBinding, PhoneRestoreRequest) -> PhoneRestoreRead? = resolve@{ binding, request ->
            val candidate = request.shell
            val scope = ServerCacheScope.from(binding.identity.serverUrl, binding.identity.accountId)
            if (scope.authorizationKey != binding.grantKey || scope.authorizationEpoch != binding.epoch) return@resolve null
            val loaded = repository.refreshLibraries(scope, candidate.selectedLibraryId, syncSelected = false)
            val failed = loaded.freshness is LibraryFreshness.ErrorRetryable ||
                loaded.freshness is LibraryFreshness.CorruptRebuilding || loaded.freshness is LibraryFreshness.Syncing
            if (failed) return@resolve null
            val allowed = loaded.libraries.filter { it.id in binding.permittedLibraries }
            val movie = candidate.movieLibraryId?.takeIf { id -> allowed.any { it.id == id && it.kind == LibraryKind.Movies } }
            val series = candidate.seriesLibraryId?.takeIf { id -> allowed.any { it.id == id && it.kind == LibraryKind.Series } }
            val routes = request.items
            val required = setOfNotNull(if (candidate.selectedTab == HomeLibraryTab.Movies) movie else null) +
                routes.mapNotNull { it.second.libraryId?.takeIf { id -> id in binding.permittedLibraries } }
            if (required.any { allowed.none { library -> library.id == it } }) return@resolve null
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
            val missing = routes.filter { (_, route) ->
                route.libraryId !in binding.permittedLibraries || allowed.none { it.id == route.libraryId } ||
                    route.mediaType == BrowseMediaType.Movie && DetailCache.resolve(repository.state.value, route) is DetailLoadResult.Missing
            }.map { it.first }
            PhoneRestoreRead(candidate.copy(
                movieLibraryId = movie,
                seriesLibraryId = series,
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
            ).withConcreteLibraries(allowed), missing)
        }
    }
}
