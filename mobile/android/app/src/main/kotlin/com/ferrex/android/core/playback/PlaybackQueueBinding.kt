package com.ferrex.android.core.playback

import com.ferrex.android.core.browse.BrowseMediaType
import com.ferrex.android.core.playback.cut.EndedTitle
import com.ferrex.android.core.playback.cut.EpisodePlace
import com.ferrex.android.core.playback.cut.Following
import com.ferrex.android.core.playback.cut.gapBetween
import com.ferrex.presentation.core.Queue
import com.ferrex.presentation.core.QueueFacts
import com.ferrex.presentation.core.QueueItem
import com.ferrex.presentation.core.QueueSource
import com.ferrex.presentation.core.ResumePolicy
import com.ferrex.presentation.ffi.queueWindow
import com.ferrex.presentation.ffi.queueForRole
import com.ferrex.presentation.ffi.queueWindowOffset
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.coroutineScope
import kotlinx.coroutines.launch
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow

/** A projection of the current source owner; never a second playback owner. */
internal interface PlaybackQueuePort {
    val state: StateFlow<Queue?>
    fun window(offset: Int): Queue?
    fun canSubmit(control: PlaybackControl): Boolean
    fun submit(control: PlaybackControl, current: () -> Boolean, complete: (PlaybackControlResult) -> Unit): Boolean
    fun admitsChannelAction(key: String): Boolean = false
    fun artwork(): PlaybackQueueArtwork? = null
    fun returnTarget(): QueueSeriesReturn? = null
    /** What the end of [route] means. Null where another owner decides that, or nothing is known of the title. */
    fun ending(route: PlaybackRouteContract): EndedTitle? = null
    /** Asks for the rest of the series once more, also when [route] does not play any more. This starts nothing. */
    suspend fun lookUp(route: PlaybackRouteContract, order: EpisodeSequence?): EndedTitle? = null
    /** Whether an episode follows [route] by itself, as far as the queue has been read. */
    fun runsOn(route: PlaybackRouteContract): Boolean = false
    /** The title that was asked for here, until it plays or does not come. */
    val asked: PlaybackRouteContract? get() = null
    fun opened() {}
}

internal data class PlaybackQueueArtwork(val imageLoader: coil.ImageLoader,
    val resolve: suspend (List<com.ferrex.android.core.image.ImageRequestKey>) -> Map<com.ferrex.android.core.image.ImageRequestKey, com.ferrex.android.core.image.ImageResolution>)

internal data class PlaybackQueueSnapshot(
    val facts: QueueFacts,
    val items: List<QueueItem>,
    val routes: Map<String, PlaybackRouteContract> = emptyMap(),
    val returnTarget: QueueSeriesReturn? = null,
    val places: Map<String, EpisodePlace> = emptyMap(),
    /** That the current entry is the last one, where the server has confirmed this list. */
    val last: Following.Last? = null,
    /** When it did, by the clock on the wall. Null for an order of the viewer's own: it came with the ticket. */
    val confirmedAtMs: Long? = null,
    /** The series of the current entry, also where its list is not whole and therefore is not one. */
    val series: String? = null,
    /** Whether the title of the current entry is its own, and not only a word for something that plays. */
    val named: Boolean = true,
)

/** Longer than nearly any episode, and too short for the next one to arrive unnoticed in an app that was never closed. */
private const val CONFIRMED_MS = 2 * 60 * 60_000L

/** What an end leads to: past [shared], which are in the file that has just ended as well, from [last] to [next]. */
private class Onward(val last: QueueItem, val shared: List<QueueItem>, val next: QueueItem?)

/** A file can hold more than one episode, and is no sequel to itself. Whoever presses Next still gets every one of them. */
private fun PlaybackQueueSnapshot.onward(route: PlaybackRouteContract): Onward? {
    if (facts.source == QueueSource.CHANNEL || facts.currentKey != route.logicalMediaId) return null
    val at = items.indexOfFirst { it.key == facts.currentKey }
    val own = items.getOrNull(at) ?: return null
    if (facts.next?.let { routes[it.key]?.targetMediaId } != route.targetMediaId) return Onward(own, emptyList(), facts.next)
    val shared = items.drop(at + 1).takeWhile { routes[it.key]?.targetMediaId == route.targetMediaId }
    return Onward(shared.lastOrNull() ?: own, shared, items.getOrNull(at + 1 + shared.size))
}

/** What follows the end of [route], if it can be played. [canNext]: whether this list lets anybody go on. */
internal fun PlaybackQueueSnapshot.routeAfter(route: PlaybackRouteContract,
    canNext: Boolean = queueWindow(facts, 0u, emptyList()).canNext): PlaybackRouteContract? =
    onward(route)?.next?.takeIf { it.available && canNext }?.let { routes[it.key] }

/**
 * Whether [route] is not followed by itself, although something comes after it. An [order] of the viewer's own says so. For
 * all other series this is the server's rule for those orders: nobody misses an episode without noticing.
 */
internal fun PlaybackQueueSnapshot.waitsAfter(route: PlaybackRouteContract, order: EpisodeSequence?): Boolean {
    val onward = onward(route) ?: return false
    if (order != null) return route.logicalMediaId in order.stopAfter || onward.shared.any { it.key in order.stopAfter }
    return facts.source == QueueSource.SERIES && onward.next?.let { places[it.key] }?.let { gapBetween(places[onward.last.key], it) } != null
}

/** What the end of [route] means, by a list that stands at it. [checked]: the server has just been asked for it. */
internal fun PlaybackQueueSnapshot.endOf(route: PlaybackRouteContract, order: EpisodeSequence?, checked: Boolean = false,
    nowMs: Long = System.currentTimeMillis()): EndedTitle? {
    val onward = onward(route) ?: return null
    val own = items.first { it.key == facts.currentKey }
    val place = places[own.key]
    val next = onward.next
    val following = when {
        route.mediaType != BrowseMediaType.Episode -> Following.Nothing
        next == null -> last?.takeIf { checked || confirmedAtMs == null || nowMs - confirmedAtMs in 0..CONFIRMED_MS } ?: Following.Unknown
        else -> {
            val target = routeAfter(route)
            val its = places[next.key]
            val shared = onward.shared.mapNotNull { places[it.key] }.takeIf { all -> all.isNotEmpty() && all.all { it.season == place?.season } }
            if (target == null || its == null) Following.Unknown
                else Following.Episode(target, its, waitsAfter(route, order), gapBetween(places[onward.last.key], its, places.values),
                    shared?.let { it.first().episode..it.last().episode })
        }
    }
    return EndedTitle(own.title.takeIf { named }.orEmpty(), series ?: facts.title.takeIf { facts.source == QueueSource.SERIES }, place, following, returnTarget)
}

internal data class QueueSeriesReturn(val seriesId: String, val seasonId: String, val episodeId: String, val libraryId: String?)
internal data class QueueReturnRequest(val route: PlaybackRouteContract, val launchId: Long, val target: QueueSeriesReturn)
internal data class QueueInputCapture(val route: PlaybackRouteContract, val launchId: Long, val current: () -> Boolean)

internal data class PlaybackQueueEofCapture(val advance: suspend () -> Boolean, val failed: () -> Unit,
    /** The server does not answer. Whether somebody waits here until it does. */
    val waits: () -> Boolean = { false })

/** Capture the actual installed binding/route and reuse its input, segment and role identities. */
internal fun queueEofCapture(host: PlaybackSessionHost, queue: PlaybackQueueBinding, follower: () -> Boolean):
    (BoundPlaybackSession, () -> Boolean) -> PlaybackQueueEofCapture? = { binding, segmentCurrent ->
    val installed = host.captureQueueInput(binding)
    if (installed == null || host.context is ChannelExecutionContext || follower()) null else {
        val current = { installed.current() && segmentCurrent() && !follower() }
        PlaybackQueueEofCapture(advance = {
            host.awaitServer(false)
            queue.ended(installed.route, installed.launchId, current)
        }, failed = {
            // The original progress receipt stays with its writer. An uncertain
            // write forbids another one, not retiring this ended native surface.
            host.awaitServer(false)
            if (current()) host.finish(installed.launchId, priorityStop = true, rest = true)
        }, waits = { (current() && queue.awaitsNext(installed.route)).also { if (it) host.awaitServer(true) } })
    }
}

/** Keeps presentation facts only. All actions enter the existing ordinary or channel owner. */
internal class PlaybackQueueBinding(
    private val host: PlaybackSessionHost,
    private val read: () -> PlaybackQueueSnapshot?,
    private val start: (PlaybackRouteContract, () -> Boolean, (String?) -> Unit) -> Boolean,
    private val channelNext: (() -> Boolean)? = null,
    private val channelPrevious: (() -> Boolean)? = null,
    private val queueArtwork: () -> PlaybackQueueArtwork? = { null },
    private val follower: () -> Boolean = { false },
    private val requestRefresh: () -> Unit = {},
    private val search: suspend (PlaybackRouteContract, EpisodeSequence?) -> PlaybackQueueSnapshot? = { _, _ -> null },
) : PlaybackQueuePort {
    private val mutable = MutableStateFlow<Queue?>(null)
    override val state = mutable.asStateFlow()
    private var snapshot: PlaybackQueueSnapshot? = null
    private class Start(val route: PlaybackRouteContract) { val result = CompletableDeferred<PlaybackControlResult>() }
    private var starting: Start? = null
    private val pending get() = starting != null
    override val asked get() = starting?.route
    private var offset = 0
    // Each Rust call marshals its records through JNA by reflection. Every Media3 event and the
    // 1 Hz tick refresh the queue, and Media3 asks for commands several times per event. These
    // Rust functions are pure, so reuse the last answer while its exact arguments are equal.
    // Main thread only, like the fields above.
    private class Projection(val facts: QueueFacts, val start: Int, val items: List<QueueItem>, val following: Boolean, val queue: Queue)
    private class Restart(val positionMs: ULong, val durationMs: ULong?, val policy: ResumePolicy, val atBeginning: Boolean)
    private var projection: Projection? = null
    private var restart: Restart? = null
    override fun artwork() = queueArtwork()
    override fun admitsChannelAction(key: String): Boolean = !pending && !follower() && mutable.value?.facts?.let {
        it.source == QueueSource.CHANNEL && it.currentKey == key
    } == true
    override fun returnTarget() = snapshot?.returnTarget
    override fun ending(route: PlaybackRouteContract): EndedTitle? {
        if (follower() || host.activeRoute != route || host.context is ChannelExecutionContext) return null
        refresh()
        return snapshot?.endOf(route, host.episodeSequence(route))
    }
    override suspend fun lookUp(route: PlaybackRouteContract, order: EpisodeSequence?): EndedTitle? =
        search(route, order)?.endOf(route, order, checked = true)
    override fun runsOn(route: PlaybackRouteContract): Boolean = mutable.value?.let { queue ->
        queue.facts.source == QueueSource.SERIES && snapshot?.routeAfter(route, queue.canNext) != null && !waitsAfter(route)
    } == true
    private fun waitsAfter(route: PlaybackRouteContract) = snapshot?.waitsAfter(route, host.episodeSequence(route)) == true
    override fun opened() { requestRefresh(); refresh() }
    fun upcomingMediaIds(): List<String> {
        val source = snapshot?.takeIf { it.facts.source == QueueSource.SERIES } ?: return emptyList()
        val index = source.items.indexOfFirst { it.key == source.facts.currentKey }
        return if (index < 0) emptyList() else source.items.drop(index + 1).mapNotNull { it.mediaId }.take(64)
    }

    fun refresh() {
        val previous = snapshot?.facts?.currentKey
        snapshot = read()
        val actual = snapshot
        if (previous != actual?.facts?.currentKey) {
            val index = actual?.items?.indexOfFirst { it.key == actual.facts.currentKey } ?: -1
            offset = queueWindowOffset(index.coerceAtLeast(0).toUInt()).toInt()
        }
        mutable.value = actual?.let { project(it, offset) }
        host.refreshQueueCommands()
    }

    private fun project(source: PlaybackQueueSnapshot, requestedOffset: Int): Queue {
        val start = requestedOffset.coerceIn(0, (source.items.size - 1).coerceAtLeast(0))
        val items = source.items.drop(start).take(256).map { item ->
            if (item.key == source.facts.currentKey && item.mediaId != null) item.copy(
                // Whole seconds: a pause or a jump comes with many events, and one answer serves them all.
                positionMs = ((host.player?.currentPosition ?: item.positionMs.toLong()).coerceAtLeast(0) / 1_000 * 1_000).toULong(),
                durationMs = host.player?.duration?.takeIf { it > 0 }?.toULong() ?: item.durationMs,
            ) else item
        }
        val following = follower()
        projection?.takeIf { it.start == start && it.following == following && it.facts == source.facts && it.items == items }
            ?.let { return it.queue }
        return queueForRole(queueWindow(source.facts, start.toUInt(), items), following).also {
            projection = Projection(source.facts, start, items, following, it)
        }
    }

    override fun window(offset: Int): Queue? {
        this.offset = offset.coerceAtLeast(0)
        return snapshot?.let { project(it, this.offset) }.also { mutable.value = it }
    }

    private fun canRestart(): Boolean {
        val player = host.player ?: return false
        if (!player.isCommandAvailable(androidx.media3.common.Player.COMMAND_SEEK_IN_CURRENT_MEDIA_ITEM)) return false
        val position = player.currentPosition.coerceAtLeast(0).toULong()
        val duration = player.duration.takeIf { it > 0 }?.toULong()
        val policy = PlayIntentPolicy.resume
        val atBeginning = restart?.takeIf { it.positionMs == position && it.durationMs == duration && it.policy == policy }
            ?.atBeginning ?: com.ferrex.presentation.ffi.playbackAtBeginning(position, duration, policy)
                .also { restart = Restart(position, duration, policy, it) }
        return !atBeginning
    }

    override fun canSubmit(control: PlaybackControl): Boolean {
        if (pending || follower()) return false
        val queue = mutable.value ?: return false
        return when (control) {
            PlaybackControl.Previous -> canRestart() || queue.canPrevious
            PlaybackControl.Next -> queue.canNext
            is PlaybackControl.QueueJump -> queue.canJump && snapshot?.items?.any {
                it.key == control.key && it.available && it.mediaId != null
            } == true && snapshot?.routes?.containsKey(control.key) == true
            else -> false
        }
    }

    override fun submit(control: PlaybackControl, current: () -> Boolean, complete: (PlaybackControlResult) -> Unit): Boolean {
        if (!current() || !canSubmit(control)) { complete(PlaybackControlResult.Rejected); return false }
        val queue = mutable.value ?: return false
        if (control == PlaybackControl.Previous && canRestart()) {
            return host.dispatchControl(PlaybackControl.Seek(0), stillCurrent = current, completed = complete)
        }
        if (queue.facts.source == QueueSource.CHANNEL) {
            val accepted = when (control) {
                PlaybackControl.Next -> channelNext?.invoke() == true
                PlaybackControl.Previous -> channelPrevious?.invoke() == true
                else -> false
            }
            complete(if (accepted) PlaybackControlResult.Applied else PlaybackControlResult.Rejected)
            return accepted
        }
        val key = when (control) {
            PlaybackControl.Previous -> queue.facts.previous?.key
            PlaybackControl.Next -> queue.facts.next?.key
            is PlaybackControl.QueueJump -> control.key
            else -> null
        }
        val route = key?.let { snapshot?.routes?.get(it) }
        if (route == null) { complete(PlaybackControlResult.Rejected); return false }
        return begin(route, current, complete)
    }

    private fun begin(route: PlaybackRouteContract, current: () -> Boolean, complete: (PlaybackControlResult) -> Unit): Boolean {
        val own = Start(route)
        starting = own
        fun settle(result: PlaybackControlResult) {
            if (starting === own) starting = null
            own.result.complete(result)
            complete(result)
        }
        val accepted = start(route, current) { failure ->
            if (failure != null && current()) host.queueProblem(failure)
            settle(if (failure == null) PlaybackControlResult.Applied else PlaybackControlResult.Rejected)
            refresh()
        }
        if (!accepted) settle(PlaybackControlResult.Rejected)
        return accepted
    }

    /**
     * The server does not answer, so the end of [route] stays without a receipt for now. Whether somebody waits here for what
     * comes after it. Nobody else has to look at an ended picture: they are back where they would be after any other end.
     */
    fun awaitsNext(route: PlaybackRouteContract): Boolean {
        // A party, or the screen that this one follows, goes on by itself.
        if (host.activeRoute != route || host.partyEndedLaunch == host.launchId) return false
        if (follower()) return true
        refresh()
        if ((pending || runsOn(route)) && host.cut.mayFollow(host.launchId)) return true
        snapshot?.returnTarget?.takeIf { !host.cut.outlives(host.launchId) }?.let { host.requestQueueReturn(route, it) }
        return false
    }

    /** Called by the ordinary owner after its terminal receipt, or native EOF with no duration. */
    suspend fun ended(route: PlaybackRouteContract, expectedLaunch: Long = host.launchId, stillCurrent: () -> Boolean = { true }): Boolean {
        if (follower() || host.launchId != expectedLaunch || host.activeRoute != route || !stillCurrent()) return false
        refresh()
        val queue = mutable.value
        // Channel EOF belongs exclusively to its identified service owner.
        if (queue?.facts?.source == QueueSource.CHANNEL || host.context is ChannelExecutionContext) return false
        if (host.activeRoute != route || !stillCurrent()) return false
        fun exitEnded() {
            if (host.launchId == expectedLaunch && host.activeRoute == route && stillCurrent() && !follower()) {
                val target = snapshot?.returnTarget
                // A viewer who sees the pause after this title leaves it when they like.
                if (target != null && !host.cut.outlives(expectedLaunch)) host.requestQueueReturn(route, target)
                // The retained request can navigate after native release. UI
                // attachment is never required to retire an ended surface.
                host.finish(expectedLaunch, priorityStop = true, rest = true)
            }
        }
        // Its viewer pressed Next before it was over, and that is still on its way. If it does not come, this ends like any other.
        starting?.let { return it.result.await() == PlaybackControlResult.Applied || ended(route, expectedLaunch, stillCurrent) }
        val next = snapshot?.routeAfter(route, queue?.canNext == true)
        if (host.partyEndedLaunch == expectedLaunch || queue?.facts?.source != QueueSource.SERIES ||
            next == null || !(host.cut.goesOn(expectedLaunch, next) ?: !waitsAfter(route))) {
            exitEnded()
            return true
        }
        host.cut.advancing(expectedLaunch, next)
        val result = CompletableDeferred<PlaybackControlResult>()
        val launch = host.launchId
        val generation = host.nativeGeneration
        val input = host.localMutationSequence
        fun mayStart() = host.activeRoute == route && host.launchId == launch && host.nativeGeneration == generation &&
            host.localMutationSequence == input && stillCurrent() && host.cut.mayFollow(launch)
        val accepted = !follower() && mayStart() && begin(next, ::mayStart) { result.complete(it) }
        if (!accepted) { exitEnded(); return true }
        val own = starting
        return coroutineScope {
            val cancelled = launch {
                host.state.first { host.activeRoute != route || it is PlaybackPlayerState.Idle }
                result.complete(PlaybackControlResult.Rejected)
            }
            try {
                if (result.await() != PlaybackControlResult.Applied) exitEnded()
                true
            } finally { cancelled.cancel(); if (starting === own) starting = null }
        }
    }
}
