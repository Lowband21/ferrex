package com.ferrex.android.core.playback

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
    fun opened() {}
}

internal data class PlaybackQueueArtwork(val imageLoader: coil.ImageLoader,
    val resolve: suspend (List<com.ferrex.android.core.image.ImageRequestKey>) -> Map<com.ferrex.android.core.image.ImageRequestKey, com.ferrex.android.core.image.ImageResolution>)

internal data class PlaybackQueueSnapshot(
    val facts: QueueFacts,
    val items: List<QueueItem>,
    val routes: Map<String, PlaybackRouteContract> = emptyMap(),
    val returnTarget: QueueSeriesReturn? = null,
)

internal data class QueueSeriesReturn(val seriesId: String, val seasonId: String, val episodeId: String, val libraryId: String?)
internal data class QueueReturnRequest(val route: PlaybackRouteContract, val launchId: Long, val target: QueueSeriesReturn)
internal data class QueueInputCapture(val route: PlaybackRouteContract, val launchId: Long, val current: () -> Boolean)

internal data class PlaybackQueueEofCapture(val advance: suspend () -> Boolean, val failed: () -> Unit)

/** Capture the actual installed binding/route and reuse its input, segment and role identities. */
internal fun queueEofCapture(host: PlaybackSessionHost, queue: PlaybackQueueBinding, follower: () -> Boolean):
    (BoundPlaybackSession, () -> Boolean) -> PlaybackQueueEofCapture? = { binding, segmentCurrent ->
    val installed = host.captureQueueInput(binding)
    if (installed == null || host.context is ChannelExecutionContext || follower()) null else {
        val current = { installed.current() && segmentCurrent() && !follower() }
        PlaybackQueueEofCapture(advance = { queue.ended(installed.route, installed.launchId, current) }, failed = {
            // The original progress receipt stays with its writer. An uncertain
            // write forbids replay, not retiring this ended native surface.
            if (current()) host.finish(installed.launchId, priorityStop = true)
        })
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
) : PlaybackQueuePort {
    private val mutable = MutableStateFlow<Queue?>(null)
    override val state = mutable.asStateFlow()
    private var snapshot: PlaybackQueueSnapshot? = null
    private var pending = false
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
        pending = true
        val accepted = start(route, current) { failure ->
            pending = false
            if (failure != null && current()) host.queueProblem(failure)
            complete(if (failure == null) PlaybackControlResult.Applied else PlaybackControlResult.Rejected)
            refresh()
        }
        if (!accepted) { pending = false; complete(PlaybackControlResult.Rejected) }
        return accepted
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
                if (target != null) host.requestQueueReturn(route, target)
                // The retained request can navigate after native release. UI
                // attachment is never required to retire an ended surface.
                host.finish(expectedLaunch, priorityStop = true)
            }
        }
        if (host.partyEndedLaunch == expectedLaunch || queue?.facts?.source != QueueSource.SERIES ||
            !queue.canNext || route.logicalMediaId in host.episodeSequence(route)?.stopAfter.orEmpty()) {
            exitEnded()
            return true
        }
        val result = CompletableDeferred<PlaybackControlResult>()
        val launch = host.launchId
        val generation = host.nativeGeneration
        val input = host.localMutationSequence
        val accepted = submit(PlaybackControl.Next, { host.activeRoute == route && host.launchId == launch &&
            host.nativeGeneration == generation && host.localMutationSequence == input && stillCurrent() }) { result.complete(it) }
        if (!accepted) { exitEnded(); return true }
        return coroutineScope {
            val cancelled = launch {
                host.state.first { host.activeRoute != route || it is PlaybackPlayerState.Idle }
                result.complete(PlaybackControlResult.Rejected)
            }
            try {
                if (result.await() != PlaybackControlResult.Applied) exitEnded()
                true
            } finally { cancelled.cancel(); pending = false }
        }
    }
}
