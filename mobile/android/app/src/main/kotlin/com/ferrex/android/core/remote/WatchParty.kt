package com.ferrex.android.core.remote

import com.ferrex.android.core.browse.BrowseMediaType
import com.ferrex.android.core.playback.*
import com.ferrex.remote.core.*
import java.util.UUID
import kotlinx.coroutines.*
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.asStateFlow

/** Resolve the exact playable file before opening an identified ordinary viewing.
 * Admission is asynchronous. Only the original, still-current caller may install it. */
internal class PartyPlayback(
    val resolve: suspend (PartyMedia) -> PlaybackRouteContract?,
    val request: (PlaybackRouteContract, () -> Boolean, (String?) -> Unit) -> Boolean,
)

/** Main-loop adapter over the same remote connection, native sample stream and ordinary player
 * as handoff. Only the shared Rust controller owns room state and drift decisions. */
internal class WatchParty(
    private val host: PlaybackSessionHost,
    private val scope: CoroutineScope,
    private val clock: () -> RemoteClock?,
    private val nowUs: () -> Long,
    private val playback: PartyPlayback?,
    private val send: (ClientFrame) -> Boolean,
    private val adapter: RemoteAdapter,
) : AutoCloseable {
    private val mutable = MutableStateFlow(PartyView(false, false, false, null, emptyList(), null))
    val state = mutable.asStateFlow()
    private val visible = MutableStateFlow(false)
    val panel = visible.asStateFlow()
    private val preparing = MutableStateFlow(false)
    val openingTitle = preparing.asStateFlow()
    private val legacy = MutableStateFlow(false)
    val unsupported = legacy.asStateFlow()
    private val notification = MutableStateFlow<String?>(null)
    val notice = notification.asStateFlow()
    private var client = PartyClientHandle(UUID.randomUUID().toString())
    private var follower: PartyFollowerHandle? = null
    private var launch: Long? = null
    private var generation: Long? = null
    private var load: Job? = null
    private var opening: Any? = null
    private var speed = 1f
    private var observedAt = 0L
    private var waitingSince = 0L
    private var advancedAt = 0L
    private var stepAt = 0uL
    private var lastTick = 0L
    private data class HostScene(val media: PartyTarget, val launch: Long, val generation: Long)
    private var readyToHost: HostScene? = null
    private var starting: HostScene? = null
    private var position = 0uL
    val active get() = mutable.value.current != null
    val retained get() = active || mutable.value.joining || visible.value
    private val current get() = mutable.value.current

    private fun target(): PartyTarget? {
        val route = host.activeRoute ?: return null
        if (host.context is ChannelExecutionContext || adapter.state.session?.role == Role.FOLLOWER ||
            route.mediaType !in setOf(BrowseMediaType.Movie, BrowseMediaType.Episode)) return null
        return PartyTarget(route.logicalMediaId, route.targetMediaId, route.mediaType == BrowseMediaType.Episode)
    }

    private fun scene() = target()?.let { HostScene(it, host.launchId, host.nativeGeneration) }
    val canHostHere get() = target() != null

    private fun PartyMedia.target() = PartyTarget(item, file, episode)

    private fun matches(room: PartySnapshot) = launch == host.launchId && target() == room.media.target() &&
        (generation == null || generation == host.nativeGeneration)

    fun open() {
        visible.value = true
        notification.value = null
        if (!active && mutable.value.available && !mutable.value.joining) discover()
    }

    fun dismiss() {
        if (mutable.value.joining && !active || preparing.value) withdraw()
        visible.value = false
    }

    fun discover() = request(PartyRequest.Discover)

    fun start() {
        val scene = scene()
        if (scene == null || scene != readyToHost || nowUs() - observedAt !in 0L..1_000_000L) {
            notification.value = "Start a movie or episode on this screen first."
            return
        }
        starting = scene
        request(PartyRequest.Create(scene.media, position, true))
    }

    fun join(code: String) {
        val normalized = code.trim().uppercase().filterNot { it.isWhitespace() || it == '-' }
        if (normalized.length != 6 || normalized.any { it !in "ABCDEFGHJKLMNPQRSTUVWXYZ23456789" }) {
            notification.value = "Enter all six characters. Codes don’t use I, O, 0 or 1."
            return
        }
        request(PartyRequest.Join(normalized))
    }

    fun joinOwn(id: Uuid) = request(PartyRequest.JoinOwn(id))
    fun toggle() { current?.let { control(it, if (it.timeline.ratePpm > 0) Action.Pause else Action.Play) } }
    fun share() { current?.takeIf { it.code != null }?.let { request(PartyRequest.Share(it.room, it.revision, !it.shared)) } }
    fun transfer(room: Uuid, revision: ULong, member: Uuid) {
        if (current?.room == room && current?.code != null) request(PartyRequest.Transfer(room, revision, member))
    }
    fun end(room: Uuid) {
        if (current?.room == room && current?.code != null) request(PartyRequest.End(room))
    }
    fun leave() { current?.let { request(PartyRequest.Leave(it.room)) }; dismiss() }
    fun resync() { follower?.resync() }

    private fun control(room: PartySnapshot, action: Action): Boolean {
        if (mutable.value.reconnecting || room.code == null && (!room.shared || room.waiting)) {
            open()
            return false
        }
        request(PartyRequest.Control(room.room, room.revision, action))
        return true
    }

    /** null leaves local-only settings with the native player. Receiver-origin corrections never
     * enter here. The host has already checked the generation and current human input. */
    fun intercept(input: PlaybackControl): Boolean? {
        val room = current ?: return null
        if (!matches(room)) return null
        val action = when (input) {
            is PlaybackControl.SetPlaying -> if (input.playing) Action.Play else Action.Pause
            is PlaybackControl.Seek -> Action.Seek(room.media.item, input.positionMs.toULongUs() * 1000u)
            is PlaybackControl.SeekDefault -> Action.Seek(room.media.item, 0u)
            PlaybackControl.SeekBack, PlaybackControl.SeekForward -> {
                val at = clock()?.estimate(nowUs())?.serverUs ?: return false
                val delta = host.partySkipMs(input == PlaybackControl.SeekForward)
                Action.Seek(room.media.item, (remoteTimelinePosition(room.timeline, at).toLongUs() + delta * 1000L).toULongUs())
            }
            is PlaybackControl.Volume, is PlaybackControl.Muted, is PlaybackControl.Tracks -> return null
            else -> {
                open()
                notification.value = "Leave the party to change titles or playback speed."
                return false
            }
        }
        return control(room, action)
    }

    fun welcome(boot: Uuid, version: UShort?) {
        reduce(PartyInput.Welcome(boot, version))
        legacy.value = !mutable.value.available
        if (visible.value && !active && !mutable.value.joining && mutable.value.available) discover()
    }

    fun receive(event: PartyEvent) = reduce(PartyInput.Received(event))

    fun disconnect() {
        legacy.value = false
        if (mutable.value.available) reduce(PartyInput.Disconnected)
    }

    fun withdraw() {
        if (active || mutable.value.joining) reduce(PartyInput.Withdraw)
        readyToHost = null
        starting = null
    }

    fun ended(end: NativePlaybackEnd) {
        if (launch == end.launch && end.generation == host.nativeGeneration && end.route == host.activeRoute) {
            host.partyEndedLaunch = end.launch
            withdraw()
            visible.value = false
        }
    }

    fun reset() {
        release(pause = true)
        client.close()
        client = PartyClientHandle(UUID.randomUUID().toString())
        mutable.value = PartyView(false, false, false, null, emptyList(), null)
        notification.value = null
        legacy.value = false
        visible.value = false
        starting = null
        readyToHost = null
    }

    override fun close() { release(pause = true); client.close() }

    private fun request(request: PartyRequest) {
        if (request !is PartyRequest.Report) notification.value = null
        reduce(PartyInput.Request(request))
    }

    private fun release(pause: Boolean, keep: Boolean = false) {
        opening = null
        load?.cancel()
        load = null
        follower?.close()
        follower = null
        stepAt = 0uL
        if (launch == host.launchId && (generation == null || generation == host.nativeGeneration)) {
            adapter.restorePartyOutput()
            if (pause) host.dispatchControl(PlaybackControl.SetPlaying(false), origin = PlaybackInputOrigin.Receiver)
            host.setOrdinaryRate(speed)
        }
        if (!keep) { launch = null; generation = null; preparing.value = false }
    }

    private fun unavailable(reason: String) {
        withdraw()
        notification.value = reason
        visible.value = true
    }

    private fun reduce(input: PartyInput) {
        val old = current
        val previous = mutable.value
        val step = client.step(input, nowUs().toULongUs())
        val next = step.view
        mutable.value = next
        step.outgoing.forEach { send(it) }
        val room = next.current
        if (room == null) {
            if (old != null) {
                release(step.effect == PartyEffect.Pause)
                if (next.problem != null) visible.value = true
            }
            return
        }
        if (next.reconnecting) {
            if (!previous.reconnecting) release(pause = true, keep = true)
            return
        }
        when {
            step.effect is PartyEffect.Load || previous.reconnecting && launch == null -> prepare(room)
            old == null -> {
                val original = starting
                starting = null
                if (original == null || scene() != original || original.media != room.media.target()) {
                    unavailable("Playback changed. Start the party again.")
                    return
                }
                bind(room)
            }
            previous.reconnecting -> {
                if (!matches(room)) { withdraw(); return }
                follower = adapter.newPartyFollower(room.timeline)
                waitingSince = nowUs()
            }
            old.revision != room.revision -> follower?.retarget(room.timeline)
        }
        if (room.timeline.ratePpm == 0 && (old?.revision != room.revision || previous.reconnecting) && matches(room)) {
            host.dispatchControl(PlaybackControl.SetPlaying(false), origin = PlaybackInputOrigin.Receiver)
        }
    }

    private fun bind(room: PartySnapshot) {
        if (host.remoteControlSelected) host.selectLocal()
        launch = host.launchId
        generation = null // Only bind the installed decoder on a fresh observation.
        speed = host.partySpeed()
        waitingSince = nowUs()
        follower = adapter.newPartyFollower(room.timeline)
    }

    private fun prepare(room: PartySnapshot) {
        val source = playback ?: return unavailable("This screen can’t open a party.")
        val original = host.launchId
        val token = Any()
        opening = token
        fun latest() = current?.takeIf {
            opening === token && !mutable.value.reconnecting && it.room == room.room && it.media == room.media
        }
        fun canInstall() = latest() != null && original == host.launchId
        fun completed(error: String?) {
            val active = latest() ?: return
            if (error != null) {
                if (original == host.launchId) unavailable(error) else withdraw()
                return
            }
            if (target() != active.media.target()) { withdraw(); return }
            opening = null
            bind(active)
            preparing.value = false
            visible.value = false
        }
        preparing.value = true
        waitingSince = nowUs()
        load?.cancel()
        load = scope.launch {
            val route = try {
                withTimeoutOrNull(15_000) { source.resolve(room.media) }
            } catch (cancelled: CancellationException) { throw cancelled }
            catch (_: Exception) { null }
            ensureActive()
            val latest = latest() ?: return@launch
            if (original != host.launchId) { withdraw(); return@launch }
            if (route == null || route.logicalMediaId != room.media.item ||
                route.targetMediaId != room.media.file ||
                route.mediaType != if (room.media.episode) BrowseMediaType.Episode else BrowseMediaType.Movie) {
                unavailable("Couldn’t open this copy. Check your access and join again.")
                return@launch
            }
            val server = clock()?.estimate(nowUs())?.serverUs
            val position = server?.let { remoteTimelinePosition(latest.timeline, it) } ?: latest.timeline.positionUs
            val atScene = route.copy(startPositionSeconds = position.toDouble() / 1_000_000.0, startOver = false)
            if (!source.request(atScene, ::canInstall, ::completed)) {
                completed("Finish the pending playback request before joining.")
            }
        }
    }

    /** Called once per actual queue read under the same measured mapping handoff uses. */
    fun observe(native: OrdinaryPlaybackFacts, rendering: Rendering, mapped: RemoteSampleEstimate, sample: Sample?) {
        if (native.launch != host.launchId || native.logicalId != host.activeRoute?.logicalMediaId) return
        if (sample != null && (rendering == Rendering.PAUSED || rendering == Rendering.PLAYING)) {
            readyToHost = scene()
            observedAt = native.sampledUs
            position = sample.positionUs
        } else readyToHost = null
        val room = current ?: return
        if (mutable.value.reconnecting || !matches(room)) return
        if (native.failure != null) {
            unavailable("Playback couldn’t continue on this screen. Reopen the title to try again.")
            return
        }
        if (generation == null && sample != null && native.requestedUs >= waitingSince) generation = host.nativeGeneration
        if (generation == null || native.requestedUs < waitingSince) return
        // Media3 can be prerolled before it draws the first frame. Allow the
        // running party to start it, without claiming a rendered position.
        val observation = if (native.paused && !native.rendered && room.timeline.ratePpm > 0) {
            sample?.copy(rendering = Rendering.PAUSED)
        } else sample
        val bufferingAt = mapped.requestedUs.takeIf {
            rendering == Rendering.BUFFERING && native.rendered && sample == null
        }
        advance(room, mapped.nowUs, observation, bufferingAt)
    }

    private fun advance(room: PartySnapshot, now: ULong, sample: Sample?, bufferingAt: ULong? = null) {
        val output = follower ?: return
        stepAt = maxOf(now, stepAt)
        advancedAt = nowUs()
        val step = if (bufferingAt != null) output.buffering(stepAt, bufferingAt) else output.advance(stepAt, sample)
        // Focus loss or EOF can withdraw synchronously during a seek.
        fun installed() = follower === output && current?.revision == room.revision && matches(room)
        if (step.actions.isNotEmpty()) adapter.applyPartyActions(step.actions, ::installed)
        step.report?.let { if (installed()) request(PartyRequest.Report(room.room, room.revision, it)) }
    }

    fun tick() {
        val now = nowUs()
        if (mutable.value.joining && now - lastTick >= 250_000L) {
            lastTick = now
            reduce(PartyInput.Tick)
        }
        val room = current ?: return
        if (mutable.value.reconnecting) return
        if (launch == null) {
            if (opening != null && now - waitingSince > 45_000_000L) {
                unavailable("The player didn’t start. Check your connection and try again.")
            }
            return
        }
        if (!matches(room)) { withdraw(); return }
        if (host.state.value is PlaybackPlayerState.Error || generation == null && now - waitingSince > 45_000_000L) {
            unavailable("Playback couldn’t start. Check your connection and try joining again.")
            return
        }
        if (generation != null && now - advancedAt >= 20_000L) {
            clock()?.estimate(now)?.let { advance(room, it.serverUs, null) }
        }
    }
}

