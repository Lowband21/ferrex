package com.ferrex.android.navigation

import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import com.ferrex.android.core.browse.BrowseMediaType
import com.ferrex.android.core.browse.BrowseSourceSurface
import com.ferrex.android.core.browse.PhoneShellDestination
import com.ferrex.android.core.browse.MediaRouteArgs
import com.ferrex.android.core.playback.elapsedNow
import com.ferrex.presentation.core.Authority
import com.ferrex.presentation.core.BackContext
import com.ferrex.presentation.core.BackSource
import com.ferrex.presentation.core.CallerToken
import com.ferrex.presentation.core.FormFactor
import com.ferrex.presentation.core.ItemKey
import com.ferrex.presentation.core.ItemKind
import com.ferrex.presentation.core.NavDestination
import com.ferrex.presentation.core.NavEffect
import com.ferrex.presentation.core.NavEvent
import com.ferrex.presentation.core.NavFrame
import com.ferrex.presentation.core.NavResult
import com.ferrex.presentation.core.NavView
import com.ferrex.presentation.core.Now
import com.ferrex.presentation.core.RestoreState
import com.ferrex.presentation.core.Surface
import com.ferrex.presentation.core.ViewportAnchor
import com.ferrex.presentation.ffi.NavigationHandle
import com.ferrex.presentation.ffi.navigationSlot
import com.ferrex.presentation.ffi.navigationStoredFrames
import java.util.UUID

/**
 * The Android host of the shared navigation controller on the phone and TV (D17, S10). Rust owns
 * the frames, their visits and caller tokens, the frame a playback layer returns to, the Back
 * policy (D14, D15) and the stored stack (I5). This host keeps the visual half (I6): the host route
 * and title each frame shows, keyed by its FrameId, and the anchor and focus key a returning frame
 * maps onto native list and focus state.
 *
 * [step] is the only place a host steps the controller. A step's effects are carried out after
 * its view is published; an event sent while effects run is stepped after them, in order.
 */
internal class AndroidNavigation(form: FormFactor = FormFactor.PHONE, private val now: () -> Now = ::elapsedNow) {
    /** The owner's half of the effects: storage and restore reads. */
    interface Host {
        /** Read which [items] and [collections] still exist, then answer with [resolved]. */
        fun resolveRestore(op: ULong, authority: Authority, items: List<ItemKey>, collections: List<String>) {}
        /** Store [bytes] for the navigation slot; empty bytes store nothing. */
        fun persist(bytes: ByteArray) {}
    }

    var host: Host = object : Host {}

    /** The screen's half: stop or cancel the playback layer `op`. */
    var stopPlayback: (ULong) -> Unit = {}

    /** The screen's half: the frame now on top (its collection inspection follows it). */
    var restored: (NavFrame) -> Unit = {}

    /** The top frame's viewport, read only at the discrete moments an event carries it. */
    var anchorOf: () -> ViewportAnchor? = { null }

    /** The top frame's focused item (TV), read at the same discrete moments. */
    var focusOf: () -> String? = { null }

    private val handle = NavigationHandle(form)
    private val routes = LinkedHashMap<ULong, MediaRouteArgs>()
    private val titles = LinkedHashMap<ULong, String>()
    private val anchors = LinkedHashMap<ULong, ViewportAnchor>()
    private val focuses = LinkedHashMap<ULong, String>()
    private val seen = LinkedHashSet<ULong>()
    private val roots = HashMap<NavDestination, ULong>()
    private val queue = ArrayDeque<Pair<NavEvent, Opened?>>()
    private var stepping = false
    /** The frames the stored stack holds, root first (Rust's reading of the stored bytes). */
    private var stored: List<ULong> = emptyList()
    /** The playback layer the installed player belongs to: its end ends that layer only (I2). */
    private var installed: ULong? = null

    /** The host route or title of the frame an Open is about to push. */
    private data class Opened(val route: MediaRouteArgs?, val title: String?)

    private var published: NavView? by mutableStateOf(null)

    /** Counts the Restores of the frame on top: a returning frame's anchor is taken once per Restore,
     * also when the same frame returns again (a playback layer closing over it). */
    var restores: Int by mutableStateOf(0)
        private set

    /** The latest view; the first step (an unbound Bind) publishes it. */
    val view: NavView get() = published!!

    val destination: PhoneShellDestination get() = view.destination.phone
    val caller: CallerToken get() = view.caller
    val playback: ULong? get() = view.playback
    val restore: RestoreState get() = view.restore
    val detailRoute: MediaRouteArgs? get() = route(view.top)
    val belowRoute: MediaRouteArgs? get() = route(view.below)
    val collection: String? get() = (view.top.surface as? Surface.CollectionMembers)?.collection

    /** Whether an action taken under [token] still acts on the frame on top, with nothing playing. */
    fun isCurrent(token: CallerToken): Boolean = view.caller == token && view.playback == null

    fun route(frame: NavFrame?): MediaRouteArgs? {
        val item = (frame?.surface as? Surface.Detail)?.item ?: return null
        val route = routes[frame.id] ?: item.route(frame.destination)
        val selection = com.ferrex.presentation.ffi.seriesSelection(frame)
        return if (selection != null && item.kind == ItemKind.SERIES) route.copy(
            mediaType = BrowseMediaType.Series, mediaId = item.media,
            selectedSeasonId = selection.season, selectedEpisodeId = selection.episode,
            navigateUp = false, replaceEpisode = false,
        ) else route
    }

    fun title(frame: NavFrame?): String? = frame?.let { titles[it.id] }

    /** The host route a restore read uses for [item]: the one its frame showed, if known. */
    fun routeOf(item: ItemKey): MediaRouteArgs =
        routes.values.lastOrNull { it.itemKey() == item } ?: item.route(NavDestination.LIBRARIES)

    /** The collection frame on top, if any. */
    fun collectionFrame(): ULong? = view.top.id.takeIf { view.top.surface is Surface.CollectionMembers }

    /** The latest visit of [destination]'s root, for host state kept per visit (layout choices). */
    fun rootVisit(destination: PhoneShellDestination): ULong? = rootVisit(destination.nav)
    fun rootVisit(destination: NavDestination): ULong? = roots[destination]

    /** The anchor a returning frame left with, once; none for a fresh visit. */
    fun takeAnchor(frame: ULong): ViewportAnchor? = anchors.remove(frame)

    /** The focus key a returning frame left with, once; none for a fresh visit. */
    fun takeFocus(frame: ULong): String? = focuses.remove(frame)

    /** The frames the stored stack holds, root first; host state stored per frame is kept for these. */
    val storedFrames: List<ULong> get() = stored

    /** The host routes of the stored frames, root first: a frame still stored keeps its route however
     * many frames were opened and closed above it. */
    fun frameRoutes(): Map<ULong, MediaRouteArgs> = stored.mapNotNull { frame -> routes[frame]?.let { frame to it } }.toMap()

    fun adoptRoutes(stored: Map<ULong, MediaRouteArgs>) {
        stored.forEach { (frame, route) -> remember(routes, frame, route) }
    }

    fun bind(authority: Authority?) = step(NavEvent.Bind(authority))
    fun permitted(libraries: List<String>) = step(NavEvent.Permitted(libraries.filter(::isUuid).distinct().take(MAX_LIBRARIES)))
    fun restoreStored(bytes: ByteArray) {
        stored = navigationStoredFrames(bytes)
        step(NavEvent.Restored(navigationSlot(), bytes))
    }
    fun retryRestore() = step(NavEvent.RetryRestore)
    fun resolved(op: ULong, result: NavResult) = step(NavEvent.Effect(op, result))
    fun observe() = step(NavEvent.Observe(view.caller, anchorOf(), focusOf()))
    fun expire(frame: ULong) = step(NavEvent.Expire(frame))
    fun playbackEnded(op: ULong) = step(NavEvent.PlaybackEnded(op))
    fun home() = step(NavEvent.Home(anchorOf(), focusOf()))
    fun back(source: BackSource) = step(NavEvent.Back(source, BackContext(diagnostics = false, recovery = false), anchorOf(), focusOf()))

    fun selectDestination(value: PhoneShellDestination) = selectDestination(value.nav)
    fun selectDestination(destination: NavDestination) =
        step(NavEvent.SelectDestination(destination, anchorOf(), focusOf()))

    /** Opens [route]'s detail over the frame [caller] names; a stale caller opens nothing (I2). */
    fun openDetail(caller: CallerToken, route: MediaRouteArgs): Boolean {
        if (view.caller != caller) return false
        val item = route.itemKey() ?: return false
        val series = route.seriesId ?: route.mediaId.takeIf { route.mediaType == BrowseMediaType.Series }
        val season = route.selectedSeasonId
        if (series != null && season != null && isUuid(series) && isUuid(season) &&
            (route.mediaType != BrowseMediaType.Episode || route.replaceEpisode)) {
            val mode = when {
                route.replaceEpisode -> com.ferrex.presentation.core.SeriesNavigation.SIBLING
                route.navigateUp -> com.ferrex.presentation.core.SeriesNavigation.PARENT
                else -> com.ferrex.presentation.core.SeriesNavigation.OPEN
            }
            step(NavEvent.SeriesNavigate(caller, ItemKey(ItemKind.SERIES, series, null, item.library),
                com.ferrex.presentation.core.SeriesSelection(season, route.selectedEpisodeId), mode),
                Opened(if (mode == com.ferrex.presentation.core.SeriesNavigation.SIBLING) route else route.copy(mediaType = BrowseMediaType.Series, mediaId = series), null))
            return view.caller != caller || route.selectedSeasonId == com.ferrex.presentation.ffi.seriesSelection(view.top)?.season
        }
        if (route.mediaType == BrowseMediaType.Episode && series != null && season != null &&
            (view.top.surface as? Surface.Detail)?.item?.kind == ItemKind.SERIES) {
            step(NavEvent.SeriesNavigate(caller, ItemKey(ItemKind.SERIES, series, null, item.library),
                com.ferrex.presentation.core.SeriesSelection(season, route.mediaId), com.ferrex.presentation.core.SeriesNavigation.OPEN))
        }
        return open(view.caller.takeIf { it.frame == caller.frame } ?: caller, Surface.Detail(item), null, Opened(route, null))
    }

    /** Return from ordinary auto-advance to the last played episode's series/season. */
    fun returnToSeries(seriesId: String, seasonId: String, episodeId: String, libraryId: String?) {
        openDetail(caller, MediaRouteArgs(BrowseMediaType.Series, seriesId, libraryId,
            detailRoute?.sourceSurface ?: BrowseSourceSurface.HomeShelf, seriesId, seasonId, episodeId, navigateUp = true))
    }

    fun returnToSeriesFrom(caller: CallerToken, layer: ULong?, seriesId: String, seasonId: String, episodeId: String, libraryId: String?): Boolean {
        if (view.caller != caller || view.playback != layer) return false
        returnToSeries(seriesId, seasonId, episodeId, libraryId)
        return true
    }

    /** Opens a collection's members under Collections, over the frame [caller] names. */
    fun openCollection(caller: CallerToken, collectionId: String, title: String): Boolean {
        if (!isUuid(collectionId)) return false
        return open(caller, Surface.CollectionMembers(collectionId), NavDestination.COLLECTIONS, Opened(null, title))
    }

    /** Playback admitted from the frame [caller] names (D15); the open layer, or none if late. */
    fun playStarted(caller: CallerToken): ULong? {
        step(NavEvent.PlayStarted(caller, anchorOf(), focusOf()))
        return view.playback
    }

    /** A player was installed under [layer] (the one its Play opened); its end ends that layer. */
    fun playbackInstalled(layer: ULong) {
        installed = layer
    }

    /** A player was installed without a Play here (a channel start): the open layer, or a new one over
     * the frame on top, is the one it belongs to. */
    fun playbackInstalledHere() {
        if (installed == null || installed != view.playback) installed = view.playback ?: playStarted(caller)
    }

    /** The layer the installed player belongs to; a host reads it when the player ends. */
    val installedLayer: ULong? get() = installed

    /** The player installed under [layer] ended: that layer ends, never a newer one (Rust drops the end
     * of a layer that is no longer open). */
    fun installedPlaybackEnded(layer: ULong) {
        playbackEnded(layer)
        if (installed == layer) installed = null
    }

    private fun open(caller: CallerToken, surface: Surface, destination: NavDestination?, opened: Opened): Boolean {
        val before = view.top.id
        step(NavEvent.Open(caller, surface, destination, anchorOf(), focusOf()), opened)
        return view.top.id != before && view.top.surface == surface
    }

    /** The host's one navigation step site. */
    private fun step(event: NavEvent, opened: Opened? = null) {
        if (stepping) {
            queue.addLast(event to opened)
            return
        }
        stepping = true
        try {
            var next: Pair<NavEvent, Opened?>? = event to opened
            while (next != null) {
                val (current, pushed) = next
                val known = seen.toSet()
                val admitting = current is NavEvent.Effect
                val step = handle.step(current, now())
                step.view?.let { published ->
                    this.published = published
                    // The frame an Open pushed shows the host route it was opened with.
                    if (pushed != null && (published.top.id !in known || current is NavEvent.SeriesNavigate)) {
                        pushed.route?.let { remember(routes, published.top.id, it) }
                        pushed.title?.let { remember(titles, published.top.id, it) }
                    }
                    listOfNotNull(published.top, published.below).forEach { frame ->
                        if (seen.add(frame.id)) trim(seen)
                        if (frame.surface == Surface.Root) roots[frame.destination] = frame.visit
                    }
                }
                for (effect in step.effects) when (effect) {
                    is NavEffect.Restore -> {
                        // A fresh root visit keeps the host's own browse memory; any other frame
                        // carrying an anchor is returning, also one restored below the top.
                        val returning = effect.frame in known || admitting || view.top.surface != Surface.Root
                        val anchor = effect.anchor?.takeIf { returning }
                        if (anchor != null) remember(anchors, effect.frame, anchor) else anchors.remove(effect.frame)
                        val focus = effect.focus?.takeIf { returning }
                        if (focus != null) remember(focuses, effect.frame, focus) else focuses.remove(effect.frame)
                        if (effect.frame == view.top.id) restores++
                        restored(view.top)
                    }
                    is NavEffect.StopPlayback -> stopPlayback(effect.op)
                    is NavEffect.ResolveRestore -> host.resolveRestore(effect.op, effect.authority, effect.items, effect.collections)
                    is NavEffect.Persist -> {
                        stored = if (effect.bytes.isEmpty()) emptyList() else navigationStoredFrames(effect.bytes)
                        host.persist(effect.bytes)
                    }
                    // Diagnostics close before Back reaches the controller; at Home the system Back exits (BackHandler is off).
                    NavEffect.CloseDiagnostics, NavEffect.ExitApp -> Unit
                }
                next = queue.removeFirstOrNull()
            }
        } finally {
            stepping = false
        }
    }

    init {
        step(NavEvent.Bind(null))
    }

    private fun <V> remember(map: LinkedHashMap<ULong, V>, frame: ULong, value: V) {
        map.remove(frame)
        map[frame] = value
        while (map.size > MAX_REMEMBERED) map.remove(map.keys.first())
    }

    private fun trim(set: LinkedHashSet<ULong>) {
        while (set.size > MAX_REMEMBERED) set.remove(set.first())
    }

    internal companion object {
        /** Frames the host remembers routes, titles and anchors for: the live stack bound, twice. */
        const val MAX_REMEMBERED = 128
        const val MAX_LIBRARIES = 256

        fun isUuid(value: String?): Boolean = value != null && runCatching { UUID.fromString(value) }.isSuccess &&
            UUID.fromString(value).toString() == value.lowercase()

        /** The route's logical identity: its kind, its media as a UUID (a host id is hashed) and library. */
        fun MediaRouteArgs.itemKey(): ItemKey? {
            val kind = when (mediaType) {
                BrowseMediaType.Movie -> ItemKind.MOVIE
                BrowseMediaType.Series -> ItemKind.SERIES
                BrowseMediaType.Season -> ItemKind.SEASON
                BrowseMediaType.Episode -> ItemKind.EPISODE
                BrowseMediaType.Unknown -> return null
            }
            val media = mediaId.lowercase().takeIf(::isUuid) ?: UUID.nameUUIDFromBytes(mediaId.toByteArray()).toString()
            return ItemKey(kind, media, null, libraryId?.lowercase()?.takeIf(::isUuid))
        }

        /** A stored frame's route when this process never opened it: its source follows the frame's destination. */
        private fun ItemKey.route(destination: NavDestination): MediaRouteArgs = MediaRouteArgs(
            when (kind) {
                ItemKind.MOVIE -> BrowseMediaType.Movie
                ItemKind.SERIES -> BrowseMediaType.Series
                ItemKind.SEASON -> BrowseMediaType.Season
                ItemKind.EPISODE -> BrowseMediaType.Episode
            },
            media, library,
            when (destination) {
                NavDestination.HOME -> BrowseSourceSurface.HomeShelf
                NavDestination.SEARCH -> BrowseSourceSurface.Search
                else -> BrowseSourceSurface.LibraryGrid
            },
        )

        val PhoneShellDestination.nav: NavDestination get() = when (this) {
            PhoneShellDestination.Home -> NavDestination.HOME
            PhoneShellDestination.Libraries -> NavDestination.LIBRARIES
            PhoneShellDestination.Search -> NavDestination.SEARCH
            PhoneShellDestination.Collections -> NavDestination.COLLECTIONS
            PhoneShellDestination.Channels -> NavDestination.CHANNELS
            PhoneShellDestination.AccountServer -> NavDestination.ACCOUNT
        }

        val NavDestination.phone: PhoneShellDestination get() = when (this) {
            NavDestination.HOME -> PhoneShellDestination.Home
            NavDestination.LIBRARIES -> PhoneShellDestination.Libraries
            NavDestination.SEARCH -> PhoneShellDestination.Search
            NavDestination.COLLECTIONS -> PhoneShellDestination.Collections
            NavDestination.CHANNELS -> PhoneShellDestination.Channels
            NavDestination.ACCOUNT -> PhoneShellDestination.AccountServer
        }
    }
}
