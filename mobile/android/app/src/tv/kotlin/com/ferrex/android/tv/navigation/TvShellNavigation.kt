package com.ferrex.android.tv.navigation

import android.os.Bundle
import androidx.lifecycle.SavedStateHandle
import androidx.lifecycle.ViewModel
import androidx.lifecycle.viewModelScope
import com.ferrex.android.core.auth.SessionState
import com.ferrex.android.core.browse.MediaRouteArgs
import com.ferrex.android.core.contentaccess.ContentAccessState
import com.ferrex.android.core.library.LibraryRepository
import com.ferrex.android.core.playback.MediaRoutePersistence
import com.ferrex.android.navigation.AndroidNavigation
import com.ferrex.android.navigation.NavigationAuthorityMint
import com.ferrex.android.navigation.RouteRestoreBinding
import com.ferrex.android.navigation.missingRestoreItems
import com.ferrex.android.navigation.restoreLibraries
import com.ferrex.android.tv.ui.TvDetailVisitRetention
import com.ferrex.android.tv.ui.TvHomeChild
import com.ferrex.presentation.core.Authority
import com.ferrex.presentation.core.BackSource
import com.ferrex.presentation.core.FormFactor
import com.ferrex.presentation.core.ItemKey
import com.ferrex.presentation.core.NavDestination
import com.ferrex.presentation.core.NavFrame
import com.ferrex.presentation.core.NavResult
import com.ferrex.presentation.core.Surface
import com.ferrex.presentation.core.ViewportAnchor
import java.util.Base64
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.Job
import kotlinx.coroutines.currentCoroutineContext
import kotlinx.coroutines.ensureActive
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.combine
import kotlinx.coroutines.launch

/**
 * Activity-retained owner of the TV shell's navigation (D17, S10): the shared Rust controller with
 * the TV form factor ([navigation]). It binds the authority after every session or grant change,
 * delivers the stored stack once per account and server, stores the controller's bytes (I5) and
 * carries out its restore reads.
 *
 * TvHomeScreen renders [child] and maps each frame's anchor and focus key onto native state (I6):
 * [details] is that mapping for detail frames, and the screen supplies the roots' own anchors.
 */
class TvShellNavigation internal constructor(
    private val savedState: SavedStateHandle,
    private val sessions: StateFlow<SessionState>,
    private val authorities: StateFlow<ContentAccessState>,
    private val resolve: suspend (RouteRestoreBinding, List<Pair<ItemKey, MediaRouteArgs>>) -> List<ItemKey>?,
    private val now: () -> Long = System::currentTimeMillis,
) : ViewModel() {
    internal val navigation = AndroidNavigation(FormFactor.TV)
    internal val details = TvDetailVisitRetention()
    private val mint = NavigationAuthorityMint()
    private var binding: RouteRestoreBinding? = null
    private var authority: Authority? = null
    private var readJob: Job? = null
    private var closed = false

    /** The screen's half of a Restore: its collection inspection and play reads follow the top frame. */
    internal var screenRestored: (NavFrame) -> Unit = {}
    /** A returning root frame's anchor and focus key (NavEffect.Restore), for the screen to map onto
     * that root's native grid, scroll and focus state (I6); both are none for a fresh visit. */
    internal var rootRestored: (NavFrame, ViewportAnchor?, String?) -> Unit = { _, _, _ -> }
    /** A root frame's viewport and focused item, read only inside the events that carry them. */
    internal var rootAnchorOf: () -> ViewportAnchor? = { null }
    internal var rootFocusOf: () -> String? = { null }

    /** The rails stored beside the stack, held until the stack they were stored with is admitted. */
    private var storedRails: Bundle? = null

    init {
        storedRails = savedState.get<Bundle>(RAILS_KEY)
        navigation.host = object : AndroidNavigation.Host {
            override fun persist(bytes: ByteArray) {
                if (bytes.isEmpty()) {
                    savedState.remove<String>(NAVIGATION_KEY)
                    savedState.remove<Bundle>(ROUTES_KEY)
                    savedState.remove<Bundle>(RAILS_KEY)
                    storedRails = null
                } else {
                    savedState[NAVIGATION_KEY] = Base64.getEncoder().encodeToString(bytes)
                    // Stored rails return only to frames of the stack now stored: an admitted stack's,
                    // never frames of a refused or abandoned one that a new frame's identity could match.
                    storedRails?.let { details.restoreRails(it, navigation.storedFrames.toSet()) }
                    storedRails = null
                    // The host route each stored frame showed; a frame without one derives its route.
                    savedState[ROUTES_KEY] = Bundle().apply {
                        navigation.frameRoutes().forEach { (frame, route) ->
                            putString(frame.toString(), MediaRoutePersistence.encode(route))
                        }
                    }
                }
            }
            override fun resolveRestore(op: ULong, authority: Authority, items: List<ItemKey>, collections: List<String>) =
                read(op, items)
        }
        navigation.restored = { frame ->
            val anchor = navigation.takeAnchor(frame.id)
            val focus = navigation.takeFocus(frame.id)
            if (frame.surface is Surface.Detail) details.restore(frame.id, anchor, focus) else rootRestored(frame, anchor, focus)
            screenRestored(frame)
        }
        navigation.anchorOf = { child.let { if (it is TvHomeChild.Detail) details.anchor(it.frame) else rootAnchorOf() } }
        navigation.focusOf = { child.let { if (it is TvHomeChild.Detail) details.focusKey(it.frame) else rootFocusOf() } }
        // The top frame's anchor and focus cross as one Observe when the system saves state.
        savedState.setSavedStateProvider(RAILS_KEY) {
            if (!closed && binding != null) navigation.observe()
            storedRails ?: details.saveRails(navigation.storedFrames)
        }
        viewModelScope.launch {
            combine(sessions, authorities) { session, access -> session to access }
                .collect { (session, access) -> bind(session, access) }
        }
    }

    /** The child the top frame shows; none at the Home root. */
    internal val child: TvHomeChild? get() = childOf(navigation.view.top)

    /** `val childScreen by shell` reads the live top frame, also inside later callbacks. */
    internal operator fun getValue(owner: Any?, property: kotlin.reflect.KProperty<*>): TvHomeChild? = child

    internal fun childOf(top: NavFrame): TvHomeChild? = when (top.surface) {
        is Surface.Detail -> navigation.route(top)?.let { TvHomeChild.Detail(it, top.id) }
        is Surface.CollectionMembers -> TvHomeChild.Collections
        else -> when (top.destination) {
            NavDestination.HOME -> null
            NavDestination.LIBRARIES -> TvHomeChild.Grid
            NavDestination.SEARCH -> TvHomeChild.Search
            NavDestination.COLLECTIONS -> TvHomeChild.Collections
            NavDestination.CHANNELS -> TvHomeChild.Channels
            NavDestination.ACCOUNT -> TvHomeChild.Account
        }
    }

    private fun bind(session: SessionState, access: ContentAccessState) {
        val next = RouteRestoreBinding.current(session, access, now())
        if (next != null && next == binding) return
        readJob?.cancel()
        binding = next
        if (next == null) {
            // Signing out drops the stack and its stored bytes; a lapsed grant only pauses.
            if (session !is SessionState.Loading && session !is SessionState.Authenticated) {
                authority = null
                navigation.bind(null)
            }
            return
        }
        val bound = mint.authorityOf(next)
        val identity = authority?.let { it.account == bound.account && it.server == bound.server } == true
        authority = bound
        navigation.bind(bound)
        navigation.permitted(next.permittedLibraries.toList())
        if (identity) return
        // The stored stack is delivered once per account and server; its reads admit it.
        savedState.get<Bundle>(ROUTES_KEY)?.let { stored ->
            navigation.adoptRoutes(stored.keySet().mapNotNull { key ->
                val frame = key.toULongOrNull() ?: return@mapNotNull null
                stored.getString(key)?.let(MediaRoutePersistence::decode)?.let { frame to it }
            }.toMap())
        }
        val stored = savedState.get<String>(NAVIGATION_KEY)?.takeIf { it.length <= MAX_STORED_TEXT }
            ?.let { runCatching { Base64.getDecoder().decode(it) }.getOrNull() } ?: ByteArray(0)
        navigation.restoreStored(stored)
    }

    /** Back from the TV shell, after its host layers closed: the shared rule decides (D14). */
    internal fun back(source: BackSource) = navigation.back(source)

    /** Read a failed restore again (the controller ignores it otherwise). */
    internal fun retryRestore() {
        if (binding != null) navigation.retryRestore()
    }

    /** Carries out ResolveRestore: the host's reads, answered by one Effect step (I2 in Rust). */
    private fun read(op: ULong, items: List<ItemKey>) {
        val captured = binding ?: return
        val routes = items.map { item -> item to navigation.routeOf(item) }
        readJob?.cancel()
        readJob = viewModelScope.launch {
            val missing = try {
                resolve(captured, routes)
            } catch (_: CancellationException) {
                currentCoroutineContext().ensureActive()
                null
            } catch (_: Exception) {
                null
            }
            if (!closed) navigation.resolved(op, missing?.let { NavResult.Resolved(it, emptyList()) } ?: NavResult.Failed)
        }
    }

    override fun onCleared() {
        closed = true
        binding = null
        readJob?.cancel()
        super.onCleared()
    }

    internal companion object {
        /** The navigation controller's stored stack, as Base64 text (I5). */
        const val NAVIGATION_KEY = "ferrex.tv.navigation.v1"
        private const val ROUTES_KEY = "ferrex.tv.navigation.routes.v1"
        private const val RAILS_KEY = "ferrex.tv.navigation.rails.v1"
        private const val MAX_STORED_TEXT = (64 * 1024 / 3 + 1) * 4

        /** Restore reads over the existing library repository; null when there is none. */
        fun resolver(repository: LibraryRepository?): suspend (RouteRestoreBinding, List<Pair<ItemKey, MediaRouteArgs>>) -> List<ItemKey>? = { binding, routes ->
            repository?.let { libraries ->
                restoreLibraries(libraries, binding, null)?.let { allowed -> missingRestoreItems(libraries, binding, allowed, routes) }
            }
        }
    }
}
