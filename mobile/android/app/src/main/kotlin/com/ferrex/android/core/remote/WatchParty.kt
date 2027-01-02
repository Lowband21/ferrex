package com.ferrex.android.core.remote

import com.ferrex.android.core.browse.BrowseMediaType
import com.ferrex.android.core.channels.ChannelPlaybackContext
import com.ferrex.android.core.playback.*
import com.ferrex.remote.core.*
import java.util.UUID
import kotlinx.coroutines.*
import kotlinx.coroutines.flow.MutableSharedFlow
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.asSharedFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.map

/** Resolve the exact playable file before opening an identified ordinary viewing.
 * Admission is asynchronous. Only the original, still-current caller may install it. */
internal class PartyPlayback(
    val resolve: suspend (PartyMedia) -> PlaybackRouteContract?,
    val title: (PlaybackRouteContract) -> String? = { null },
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
    val restart: RestartNotice = RestartNotice(scope, host.feedback.map { it.spinner }, host.awaitsServer),
) : AutoCloseable {
    /** The film on this screen goes on. */
    val plays = host.runs
    private val empty = PartyView(available = false, continuous = false, browsing = false, searching = false,
        choosing = false, page = null, joining = false, reconnecting = false, current = null, rooms = emptyList(), problem = null)
    private val mutable = MutableStateFlow(empty)
    private val offered = MutableStateFlow<PartyResult?>(null)
    val selection = offered.asStateFlow()
    class PlaylistDecision(val room: Uuid, val occurrence: Uuid, val revision: ULong,
                           val question: String, val command: PartyRequest)
    private val pendingTrack = MutableStateFlow<PlaylistDecision?>(null)
    val trackChoice = pendingTrack.asStateFlow()

    fun cancelTrackChange() { pendingTrack.value = null }

    fun confirmTrackChange(decision: PlaylistDecision) {
        if (pendingTrack.value !== decision) return
        pendingTrack.value = null
        val room = current
        if (room == null || room.room != decision.room || room.revision != decision.revision ||
            room.programme?.occurrence != decision.occurrence || !room.controlsPlaylist() || mutable.value.reconnecting) {
            notification.value = "Playback changed. Select the track again."
            return
        }
        request(decision.command)
    }

    fun requestTrack(result: PartyResult, page: PartyPage) {
        if (pendingTrack.value != null) return
        val room = current ?: return
        val programme = room.programme ?: return
        val live = programme.live ?: return
        val playlist = live.playlist ?: return
        val occurrence = programme.occurrence ?: return
        val entry = (result.choice as? PartyChoice.Queued)?.entry ?: return
        if (mutable.value.reconnecting || mutable.value.searching || mutable.value.page != page ||
            page.catalog != PartyCatalog.Playlist(live.channel, occurrence) || result !in page.results) return
        if (playlist.entry == entry) { notification.value = "This track is playing now."; return }
        if (!room.controlsPlaylist()) { notification.value = "Only the first listener can change this playlist."; return }
        pendingTrack.value = PlaylistDecision(room.room, occurrence, room.revision, "Play “${result.title}” for everyone?",
            PartyRequest.PlaylistPick(room.room, occurrence, room.revision, entry))
    }
    val state = mutable.asStateFlow()
    // Only the open controller follows a completed action. Never restore an
    // old selection upon sign-in or when a picker opens for another title.
    private val routed = MutableSharedFlow<Pair<DeviceKey, Uuid?>>(extraBufferCapacity = 1)
    val routedDevice = routed.asSharedFlow()
    private val visible = MutableStateFlow(false)
    val panel = visible.asStateFlow()
    private val devices = MutableStateFlow(false)
    val showingDevices = devices.asStateFlow()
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
    private var retiring: Pair<Long, Long>? = null
    private var finished = false
    private var speed = 1f
    private var observedAt = 0L
    private var waitingSince = 0L
    private var advancedAt = 0L
    private var stepAt = 0uL
    private var lastTick = 0L
    private data class HostScene(val media: PartyTarget, val launch: Long,
        val generation: Long, val video: CatalogOutput?)
    var browser: com.ferrex.android.core.browse.CatalogBrowser? = null
    var installListening: ((com.ferrex.android.core.browse.CatalogBrowser,
        com.ferrex.android.core.browse.CatalogStream) -> Boolean)? = null
    private var listeningDirectory: com.ferrex.android.core.browse.CatalogBrowser? = null

    private fun releaseDirectory() {
        listeningDirectory?.close()
        listeningDirectory = null
    }
    private var watchingVideo: CatalogOutput? = null
    private var readyToHost: HostScene? = null
    private var starting: HostScene? = null
    private var position = 0uL
    private enum class Source { CHANNEL, PLAYLIST, QUEUE }
    private data class Tune(
        val id: Uuid,
        val source: Source,
        val valid: () -> Boolean,
        val start: (idle: Boolean) -> Unit,
    )
    val connectingMusic: String? get() = when (tune?.source) {
        Source.QUEUE -> "Connecting your queue to Devices. Playback will stay here until the group is ready."
        Source.PLAYLIST -> "Checking playlist access and finding the current track."
        else -> null
    }
    private var tune: Tune? = null
    private var onDevices: Tune? = null

    fun playQueue(station: Uuid, positionMs: () -> Long, playing: Boolean, valid: () -> Boolean): Boolean {
        val at = positionMs()
        if (tune != null || mutable.value.joining || active ||
            at < 0 || at > Long.MAX_VALUE / 1000 || !valid()) return false
        val selection = Tune(station, Source.QUEUE, {
            valid() && current?.timeline?.let { timeline ->
                val observed = positionMs()
                observed in 0..(Long.MAX_VALUE / 1000) &&
                    remoteQueueStartMatches(timeline.positionUs, (observed * 1000).toULongUs(), playing)
            } != false
        }) {}
        tune = selection
        onDevices = selection
        request(PartyRequest.PlayQueue(station, (at * 1000).toULongUs(), playing))
        return mutable.value.joining
    }
    val checkingChannel get() = tune != null && mutable.value.joining
    private var channelSample: ChannelOutput? = null
    private var channelClosedAt: Long? = null
    val active get() = mutable.value.current != null
    val continuous get() = current?.programme != null
    val invitation get() = continuous && current?.programme?.live == null
    val watching get() = active && !mutable.value.browsing
    init { host.inParty = { watching } }
    private val returning get() = mutable.value.run { joining && browsing && !reconnecting }
    val retained get() = active || tune != null || mutable.value.publishing != null || host.context is ChannelExecutionContext ||
        mutable.value.joining || mutable.value.routing != null || visible.value
    private val current get() = mutable.value.current
    private var replayClock: Pair<RemoteClock, StoryClock>? = null

    internal fun observesStory(): Boolean {
        val room = current ?: return false
        val view = mutable.value
        return watching && !view.reconnecting && !view.joining && !preparing.value &&
            !finished && generation == host.nativeGeneration && follower != null && matches(room) &&
            room.programme?.channel == null && room.programme?.blocked != true &&
            nowUs() - observedAt in 0..1_000_000
    }

    /** Preserve the exact occurrence, screen set and live boot mapping.
     * Neither opening nor leaving a shared replay issues party transport. */
    internal fun storyRoom(): StoryRoom? {
        if (!observesStory() || visible.value || mutable.value.routing != null || adapter.shared) return null
        val room = current ?: return null
        val media = room.media ?: return null
        val occurrence = room.programme?.occurrence ?: return null
        val time = clock() ?: return null
        if (room.timeline.ratePpm != 0 || time.boot != room.timeline.clockId ||
            room.revision > Long.MAX_VALUE.toULong() || room.members.size !in 2..10 ||
            room.members.count { it.yours } != 1 || room.members.any {
                it.health != PartyHealth.READY && it.health != PartyHealth.BEST_EFFORT
            }
        ) return null
        val mapping = replayClock?.takeIf { it.first === time }?.second ?: StoryClock(time.boot) {
            if (clock() === time) time.server(nowUs()) else null
        }.also { replayClock = time to it }
        val members = room.members.map { it.id }.toSet()
        if (members.size != room.members.size) return null
        return StoryRoom(room.room, room.revision.toLong(), media.file, occurrence,
            (room.timeline.positionUs / 1_000uL).toLongUs(), members, mapping)
    }

    private fun target(): PartyTarget? {
        adapter.videoOutput?.let { return it.target }
        val route = host.activeRoute ?: return null
        if (host.context is ChannelExecutionContext || adapter.state.session?.role == Role.FOLLOWER ||
            route.mediaType !in setOf(BrowseMediaType.Movie, BrowseMediaType.Episode)) return null
        return PartyTarget(route.logicalMediaId, route.targetMediaId, route.mediaType == BrowseMediaType.Episode)
    }

    /** Where the party's title is on this screen. A server that restarted does not know how far it
     * got, and no observation has a server clock yet. Also true for a picture that stands still. */
    private fun place(): DeviceStart? {
        val room = current ?: return null
        if (!watching || !matches(room)) return null
        val target = target() ?: return null
        val video = watchingVideo
        val (position, playing) = if (video != null) {
            val facts = video.observe() ?: return null
            facts.positionMs to (facts.rendering == Rendering.PLAYING)
        } else host.place() ?: return null
        if (position !in 0..(Long.MAX_VALUE / 1000)) return null
        return DeviceStart(target, (position * 1000).toULongUs(), playing)
    }

    private fun scene() = target()?.let { HostScene(it, host.launchId, host.nativeGeneration, adapter.videoOutput) }
    val canHostHere get() = target() != null

    private fun PartyMedia.target() = PartyTarget(item, file, episode)

    private fun matches(room: PartySnapshot) = launch == host.launchId && watchingVideo === adapter.videoOutput && room.media != null && target() == room.media?.target() &&
        (generation == null || generation == host.nativeGeneration)

    fun openDevices() {
        devices.value = true
        visible.value = true
        notification.value = null
    }

    fun open() {
        devices.value = false
        visible.value = true
        notification.value = null
        if (!active && mutable.value.available && !mutable.value.joining) discover()
    }

    fun dismiss() {
        cancelTrackChange()
        if (!devices.value && (mutable.value.joining && !active || preparing.value || returning)) browse()
        offered.value = null
        visible.value = false
    }

    fun discover() = request(PartyRequest.Discover)

    fun offerMedia(route: PlaybackRouteContract): Boolean {
        if (!continuous || route.mediaType !in setOf(BrowseMediaType.Movie, BrowseMediaType.Episode)) return false
        val target = PartyTarget(route.logicalMediaId, route.targetMediaId, route.mediaType == BrowseMediaType.Episode)
        return offer(PartyChoice.Item(target), playback?.title?.invoke(route) ?: if (target.episode) "Selected episode" else "Selected movie")
    }

    fun offer(choice: PartyChoice, title: String): Boolean {
        if (!invitation) return false
        offered.value = PartyResult(choice, title)
        open()
        return true
    }

    /** Only an explicit server decision can start the saved local lineup.
     * A joined screen uses the normal party admission, including Begin. */
    fun tune(id: Uuid, alone: Boolean, valid: () -> Boolean, start: (idle: Boolean) -> Unit): Boolean =
        startTune(id, Source.CHANNEL, alone, valid, start)

    fun tunePlaylist(id: Uuid, valid: () -> Boolean): Boolean =
        startTune(id, Source.PLAYLIST, false, valid) { cancelChannelStart(id) }

    private fun startTune(id: Uuid, source: Source, alone: Boolean, valid: () -> Boolean, start: (idle: Boolean) -> Unit): Boolean {
        if (tune != null || mutable.value.joining || !valid()) return false
        if (!alone && current?.programme?.live?.channel == id) { open(); return true }
        if (active && source == Source.PLAYLIST) {
            open()
            notification.value = "Leave the current group before joining another playlist."
            return true
        }
        if (active) withdraw()
        tune = Tune(id, source, valid, start)
        request(PartyRequest.WatchChannel(id, alone))
        return true
    }

    private fun PartySnapshot.controlsPlaylist() = programme?.live?.playlist != null &&
        (shared || members.any { it.yours && it.host })

    fun canStepPlaylist(previous: Boolean): Boolean {
        val room = current ?: return false
        val live = room.programme?.live ?: return false
        return room.controlsPlaylist() && !mutable.value.reconnecting && if (previous) live.previous else live.next
    }

    fun channelStep(previous: Boolean) =
        navigate(if (previous) LiveNavigation.PREVIOUS else LiveNavigation.NEXT)

    fun nextTurn() = navigate(LiveNavigation.NEXT_TURN)

    private fun navigate(step: LiveNavigation): Boolean {
        val room = current ?: return false
        if (mutable.value.reconnecting) return false
        val action = liveChannelCommand(room, step) ?: return false
        if (room.programme?.live?.playlist == null) request(action) else {
            val occurrence = room.programme?.occurrence ?: return false
            // Consume repeated transport keys without replacing a visible decision.
            if (pendingTrack.value != null) return true
            open()
            pendingTrack.value = PlaylistDecision(room.room, occurrence, room.revision,
                if (step == LiveNavigation.PREVIOUS) "Play the previous track for everyone?" else "Play the next track for everyone?", action)
        }
        return true
    }

    fun watch() = reduce(PartyInput.Watch)
    fun cancelChannelStart(channel: Uuid) {
        if (mutable.value.publishing == channel) reduce(PartyInput.CancelChannelStart)
    }
    fun stop() {
        current?.takeIf { it.programme != null && (it.code != null || it.programme?.live != null && it.shared || it.controlsPlaylist()) }
            ?.let { request(PartyRequest.Stop(it.room, it.revision)) }
    }
    fun find(catalog: PartyCatalog, offset: UInt = 0u) {
        val room = current ?: return
        if (catalog is PartyCatalog.Playlist) {
            if (room.programme?.live?.playlist == null || room.programme?.live?.channel != catalog.channel ||
                room.programme?.occurrence != catalog.occurrence || mutable.value.reconnecting) return
        } else if (!invitation) return
        request(PartyRequest.Find(room.room, catalog, offset))
    }
    fun choose(choice: PartyChoice, play: Boolean) {
        if (!invitation) return
        current?.takeIf { !play || it.code != null }?.let {
            request(PartyRequest.Choose(it.room, it.revision, choice, play))
        }
    }
    fun edit(id: String, change: PartyEdit) {
        val room = current?.takeIf { it.code != null } ?: return
        val queue = room.programme ?: return
        request(PartyRequest.Edit(room.room, queue.queueRevision, id, change))
    }

    fun start() {
        if (host.activeRoute == null && adapter.videoOutput == null && mutable.value.continuous) {
            request(PartyRequest.Open(true))
            return
        }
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
        if (mutable.value.reconnecting || room.code == null && !room.controlsPlaylist() && (!room.shared || room.waiting)) {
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
        val media = room.media ?: return null
        if (!matches(room)) return null
        val action = when (input) {
            is PlaybackControl.SetPlaying -> if (input.playing) Action.Play else Action.Pause
            is PlaybackControl.Seek -> Action.Seek(media.item, input.positionMs.toULongUs() * 1000u)
            is PlaybackControl.SeekDefault -> Action.Seek(media.item, 0u)
            PlaybackControl.SeekBack, PlaybackControl.SeekForward -> {
                val at = clock()?.estimate(nowUs())?.serverUs ?: return false
                val delta = host.partySkipMs(input == PlaybackControl.SeekForward)
                Action.Seek(media.item, (remoteTimelinePosition(room.timeline, at).toLongUs() + delta * 1000L).toULongUs())
            }
            is PlaybackControl.Volume, is PlaybackControl.Muted, is PlaybackControl.Tracks -> return null
            PlaybackControl.Previous, PlaybackControl.Next -> {
                if (room.programme?.live != null) return channelStep(input == PlaybackControl.Previous)
                open()
                return false
            }
            else -> {
                open()
                notification.value = "Open the party queue to choose a title. Leave to change speed."
                return false
            }
        }
        return control(room, action)
    }

    fun welcome(boot: Uuid, version: UShort?) {
        reduce(PartyInput.Place(place()))
        reduce(PartyInput.Welcome(boot, version))
        legacy.value = !mutable.value.available
        if (visible.value && !active && !mutable.value.joining && mutable.value.available) discover()
    }

    fun controlGroup(device: Device, action: GroupAction) {
        playbackGroupControl(device, action)?.let { request(it) }
    }

    fun route(route: DeviceRoute) = request(PartyRequest.Route(route))

    fun receive(event: PartyEvent) {
        if (event !is PartyEvent.PrepareDevice) {
            reduce(PartyInput.Received(event))
            return
        }
        val prompt = event.prompt
        val output = adapter.state
        val scene = scene()?.takeIf { prompt.hosting && it == readyToHost && nowUs() - observedAt in 0L..1_000_000L }
        val start = scene?.let { DeviceStart(it.media, position, output.session?.rendering == Rendering.PLAYING) }
        if (scene != null && !active && !mutable.value.joining) starting = scene
        // A native replacement can precede the next roster publication.
        // Reject a prompt for the previous player even if it is still advertised.
        val session = output.session?.takeIf { it.item.id == host.activeRoute?.logicalMediaId }
        reduce(PartyInput.Prepare(prompt, output.acceptsRemoteStart, host.activeRoute != null, session, start))
    }

    fun disconnect() {
        legacy.value = false
        reduce(PartyInput.Disconnected)
    }

    fun withdraw() {
        onDevices = null
        tune = null
        if (active || mutable.value.joining) reduce(PartyInput.Withdraw)
        readyToHost = null
        starting = null
    }

    /** System pause or Back releases just this screen. A subsequent selection
     * will get a different occurrence even if its file is identical. */
    fun browse() {
        if (!continuous) { withdraw(); return }
        if (!watching && !returning) return
        release(pause = false)
        clearTransition()
        reduce(PartyInput.Browse)
    }

    /** The film was interrupted, and is there again. It has to find the room's place anew. */
    fun preparedAgain(before: Long) {
        if (launch != host.launchId || generation != before) return
        generation = null
        val room = current ?: return
        if (mutable.value.reconnecting) return
        release(pause = false, keep = true)
        follower = adapter.newPartyFollower(room)
        waitingSince = nowUs()
    }

    fun ended(end: NativePlaybackEnd) {
        if (launch == end.launch && end.generation == host.nativeGeneration && end.route == host.activeRoute) {
            host.partyEndedLaunch = end.launch
            if (continuous) {
                finished = true
                retiring = end.launch to end.generation
                release(pause = false)
                reduce(PartyInput.Finished)
            } else withdraw()
            visible.value = false
        }
    }

    /** Release the empty transition surface only while this player owns it. */
    private fun clearTransition() {
        val ours = retiring == (host.launchId to host.nativeGeneration)
        retiring = null
        if (ours && host.activeRoute == null) host.finish(priorityStop = true)
    }

    fun reset() {
        releaseDirectory()
        tune = null
        release(pause = true)
        clearTransition()
        client.close()
        client = PartyClientHandle(UUID.randomUUID().toString())
        cancelTrackChange()
        mutable.value = empty
        host.channelControls = null
        devices.value = false
        offered.value = null
        finished = false
        notification.value = null
        legacy.value = false
        visible.value = false
        starting = null
        readyToHost = null
    }

    override fun close() {
        releaseDirectory()
        restart.clear()
        installListening = null
        tune = null
        release(pause = true)
        // The player may still announce source teardown during graph disposal.
        cancelTrackChange()
        mutable.value = empty
        host.channelControls = null
        host.inParty = { false }
        visible.value = false
        offered.value = null
        client.close()
    }

    private fun request(request: PartyRequest) {
        if (request !is PartyRequest.Report) notification.value = null
        reduce(PartyInput.Request(request))
    }

    private fun release(pause: Boolean, keep: Boolean = false) {
        replayClock = null
        opening = null
        load?.cancel()
        load = null
        follower?.close()
        follower = null
        stepAt = 0uL
        if (watchingVideo != null) {
            watchingVideo?.releaseParty(pause)
        } else if (launch == host.launchId && (generation == null || generation == host.nativeGeneration)) {
            adapter.restorePartyOutput()
            if (pause) host.dispatchControl(PlaybackControl.SetPlaying(false), origin = PlaybackInputOrigin.Receiver)
            host.setOrdinaryRate(if (keep && !pause) 1f else speed)
        }
        if (!keep) {
            launch = null
            generation = null
            watchingVideo = null
            preparing.value = false
        }
    }

    private fun unavailable(reason: String) {
        val owned = ownsOutput()
        browse()
        if (owned && continuous) stopPartyOutput()
        notification.value = reason
        visible.value = true
    }

    private fun ownsOutput() = (launch == host.launchId && (generation == null || generation == host.nativeGeneration)) ||
        retiring == (host.launchId to host.nativeGeneration)

    private fun reduce(input: PartyInput) {
        val old = current
        val previous = mutable.value
        val step = client.step(input, nowUs().toULongUs())
        val next = step.view
        step.restart?.let { restart.party(it, old?.programme?.live?.playlist != null) }
        if (previous.publishing != next.publishing) {
            channelSample = null
            channelClosedAt = null
        }
        if (previous.current?.programme?.occurrence != next.current?.programme?.occurrence || next.reconnecting) cancelTrackChange()
        mutable.value = next
        step.selectedDevice?.let { screen ->
            routed.tryEmit(screen to step.selectedRoom)
        }
        if (previous.choosing && !next.choosing && next.problem == null) offered.value = null
        step.outgoing.forEach { send(it) }
        val room = next.current
        if (room?.programme?.live?.playlist == null || old?.room != room.room) releaseDirectory()
        if (previous.current?.programme?.live != room?.programme?.live ||
            previous.current?.programme?.occurrence != room?.programme?.occurrence ||
            previous.reconnecting != next.reconnecting || previous.current?.shared != room?.shared) {
            val programme = room?.programme
            val live = programme?.live
            val occurrence = programme?.occurrence
            host.channelControls = if (live != null && occurrence != null)
                ChannelControls(occurrence, (room.shared || room.controlsPlaylist()) && !next.reconnecting, live.previous, live.next) else null
        }
        val pending = tune
        if (pending != null && !next.joining &&
            (previous.joining || step.localChannel != null || room != null || input is PartyInput.Request && next.problem != null)) {
            tune = null
            if (pending === onDevices && room?.programme?.live?.playlist?.personalQueue != true) onDevices = null
            if (!pending.valid()) {
                if (step.localChannel == pending.id) cancelChannelStart(pending.id)
                withdraw()
                if (pending.source == Source.QUEUE) {
                    notification.value = "The queue changed while connecting. Try Devices again from the current track."
                    visible.value = true
                }
                return
            }
            when {
                room != null && (room.programme?.live?.playlist != null) != (pending.source != Source.CHANNEL) -> {
                    withdraw()
                    notification.value = "Playback changed. Open the list again before joining."
                    visible.value = true
                    return
                }
                pending.source == Source.PLAYLIST && step.localChannel == pending.id -> {
                    cancelChannelStart(pending.id)
                    notification.value = "Update the server to use group listening. Choose Play on my own to listen here."
                    visible.value = true
                    return
                }
                step.localChannel == pending.id -> { pending.start(step.idleChannel); return }
                room?.programme?.live?.channel != pending.id -> {
                    notification.value = when {
                        pending.source == Source.PLAYLIST && next.problem == PartyProblem.NO_PROGRAMME ->
                            "This playlist has no available tracks."
                        next.problem != null && next.problem != PartyProblem.UNAVAILABLE -> null
                        pending.source == Source.QUEUE ->
                            "Couldn’t connect this queue to Devices. Check your connection and Sync Play permissions."
                        pending.source == Source.PLAYLIST ->
                            "Couldn’t join the playlist. Check your connection, library access and Sync Play permissions."
                        else -> "Couldn’t join the channel. Check your connection and access, then try again."
                    }
                    visible.value = true
                    return
                }
            }
        }
        if (room == null) {
            if (!next.joining) onDevices = null
            if (old != null) {
                val stop = step.effect == PartyEffect.Stop && ownsOutput()
                release(step.effect == PartyEffect.Pause)
                if (stop) stopPartyOutput()
                offered.value = null
                clearTransition()
                finished = false
                if (next.problem != null) visible.value = true
            }
            return
        }
        if (step.effect == PartyEffect.Stop) {
            val owned = ownsOutput() || old == null && host.activeRoute != null
            release(pause = false)
            retiring = null
            offered.value = null
            if (owned) stopPartyOutput()
            if (owned || finished || old == null) visible.value = true
            finished = false
            return
        }
        if (next.browsing || room.media == null) return
        if (next.reconnecting) {
            if (!previous.reconnecting) release(pause = step.effect == PartyEffect.Pause, keep = true)
            return
        }
        when {
            step.effect is PartyEffect.Load || previous.reconnecting && launch == null -> {
                val replace = ownsOutput()
                release(pause = false)
                if (replace) adapter.videoOutput?.finishVideo?.invoke()
                if (replace && host.activeRoute != null) {
                    // Retire the outgoing generation before capturing the new
                    // Begin. Its late EOF receipt must not invalidate the next
                    // admission, even when both plays use the same file.
                    host.finish(priorityStop = true, reason = PlaybackEndReason.Replaced)
                    retiring = host.launchId to host.nativeGeneration
                }
                finished = false
                prepare(room)
            }
            old == null -> {
                val original = starting
                starting = null
                if (original == null || scene() != original || original.media != room.media?.target()) {
                    unavailable("Playback changed. Start the party again.")
                    return
                }
                bind(room)
            }
            previous.reconnecting -> {
                if (!matches(room)) { browse(); return }
                follower = adapter.newPartyFollower(room)
                waitingSince = nowUs()
            }
            old.revision != room.revision -> follower?.retarget(room.timeline)
        }
        // Somebody in the same room came, left or went back to browsing.
        if (old != null && old.near != room.near) follower?.near(room.near)
        if (room.timeline.ratePpm == 0 && (old?.revision != room.revision || previous.reconnecting) && matches(room)) {
            val video = watchingVideo
            if (video != null) video.follow(listOf(Act.Pause)) { matches(room) }
            else host.dispatchControl(PlaybackControl.SetPlaying(false), origin = PlaybackInputOrigin.Receiver)
        }
    }

    private fun stopPartyOutput() {
        val video = adapter.videoOutput
        if (video != null) video.finishVideo()
        else host.finish(priorityStop = true)
    }

    fun acceptCatalog(output: CatalogOutput): Boolean =
        output.ticket != null && output.ticket === opening && output.target != null &&
        output.target == current?.media?.target() && watching && !mutable.value.reconnecting

    fun attachedCatalog(output: CatalogOutput) {
        if (!acceptCatalog(output)) return
        val room = current ?: return
        opening = null
        offered.value = null
        bind(room)
        preparing.value = false
        val selection = onDevices
        onDevices = null
        if (selection != null && room.programme?.live?.channel == selection.id) openDevices()
        else visible.value = false
    }

    fun detachedCatalog(output: CatalogOutput) {
        if (readyToHost?.video === output) readyToHost = null
        if (watchingVideo === output) browse()
    }

    fun endCatalog(output: CatalogOutput) {
        if (watchingVideo !== output) return
        if (continuous) {
            finished = true
            release(pause = false)
            reduce(PartyInput.Finished)
        } else withdraw()
    }

    fun observeCatalog(output: CatalogOutput, facts: CatalogOutput.Facts, mapped: RemoteSampleEstimate, at: Long) {
        if (output !== adapter.videoOutput || output.target == null) return
        val rendered = facts.rendering == Rendering.PAUSED || facts.rendering == Rendering.PLAYING
        val us = facts.positionMs.coerceIn(0, Long.MAX_VALUE / 1000) * 1000L
        if (rendered) {
            readyToHost = scene()
            observedAt = at
            position = us.toULong()
        } else readyToHost = null
        val room = current ?: return
        if (mutable.value.reconnecting || watchingVideo !== output || at < waitingSince || !matches(room)) return
        if (generation == null && rendered) generation = host.nativeGeneration
        if (generation == null) return
        val buffer = facts.bufferedMs?.takeIf { it in 1..(Long.MAX_VALUE / 1000) }?.let { (it * 1000).toULong() }
        val sample = if (!rendered) null else Sample(mapped.requestedUs, mapped.observedUs, us.toULong(),
            facts.rendering, (facts.speed * 1_000_000).toInt(), mapped.uncertaintyUs + 1_000uL)
        advance(room, mapped.nowUs, sample,
            mapped.requestedUs.takeIf { facts.rendering == Rendering.BUFFERING }, buffer)
    }

    private fun bind(room: PartySnapshot) {
        if (host.remoteControlSelected) host.selectLocal()
        launch = host.launchId
        watchingVideo = adapter.videoOutput
        retiring = null
        generation = null // Only bind the installed decoder on a fresh observation.
        speed = host.partySpeed()
        waitingSince = nowUs()
        follower = adapter.newPartyFollower(room)
    }

    private fun prepare(room: PartySnapshot) {
        val media = room.media ?: return
        val playlist = room.programme?.live?.playlist != null
        if (playlist && listeningDirectory == null) listeningDirectory = browser?.listeningDirectory()
        val source = playback
        if (!playlist && source == null) return unavailable("This screen can’t open a party.")
        val original = host.launchId
        val token = Any()
        opening = token
        fun latest() = current?.takeIf {
            opening === token && watching && !mutable.value.reconnecting && it.room == room.room &&
                it.programme?.occurrence == room.programme?.occurrence && it.media == media
        }
        fun canInstall() = latest() != null && original == host.launchId
        fun completed(error: String?) {
            val active = latest() ?: return
            if (error != null) {
                if (original == host.launchId) unavailable(error) else browse()
                return
            }
            if (target() != active.media?.target()) { browse(); return }
            opening = null
            offered.value = null
            bind(active)
            preparing.value = false
            visible.value = false
        }
        preparing.value = true
        waitingSince = nowUs()
        load?.cancel()
        load = scope.launch {
            if (playlist) {
                // An occurrence uses a separate navigator and is drawn by the
                // Music service. Composing the home screen is never required.
                val library = listeningDirectory?.listeningDirectory()
                val opened = try {
                    library != null && withTimeoutOrNull(30_000) {
                        if (onDevices?.valid?.invoke() == false) return@withTimeoutOrNull false
                        if (!canInstall() || !com.ferrex.android.core.playback.service.MusicOutput.yieldForNewItem()) {
                            return@withTimeoutOrNull false
                        }
                        val ready = library.openForParty(media.target(), token, {
                            val live = latest()
                            if (live == null) null else {
                                val at = clock()?.estimate(nowUs())?.serverUs
                                (at?.let { remoteTimelinePosition(live.timeline, it) }
                                    ?: live.timeline.positionUs).toLongUs() / 1_000
                            }
                        }, { canInstall() && host.activeRoute == null }, room.programme)
                        val stream = library.state.value.playback
                        ready && stream != null && stream.partyVisit === token && canInstall() &&
                            installListening?.invoke(library, stream) == true
                    } == true
                } catch (cancelled: CancellationException) { throw cancelled }
                catch (_: Exception) { false }
                finally { library?.close() }
                if (!opened && canInstall()) unavailable("Couldn’t open this playlist track. Check your access and try again.")
                return@launch
            }
            if (source == null) return@launch
            val route = try {
                withTimeoutOrNull(15_000) { source.resolve(media) }
            } catch (cancelled: CancellationException) { throw cancelled }
            catch (_: Exception) { null }
            ensureActive()
            val latest = latest() ?: return@launch
            if (original != host.launchId) { browse(); return@launch }
            if (route == null || route.logicalMediaId != media.item ||
                route.targetMediaId != media.file ||
                route.mediaType != if (media.episode) BrowseMediaType.Episode else BrowseMediaType.Movie) {
                val library = browser
                if (route == null && library != null &&
                    runCatching { UUID.fromString(media.file).version() }.getOrNull() == 5) {
                    val opened = try {
                        withTimeoutOrNull(20_000) {
                            // Wait for the previous coalesced position to commit before opening again.
                            while (canInstall() && library.state.value.playback != null) delay(50)
                            if (!canInstall() || browser !== library) return@withTimeoutOrNull false
                            library.openForParty(media.target(), token, {
                                val live = current
                                if (!canInstall() || live == null) null else {
                                    val at = clock()?.estimate(nowUs())?.serverUs
                                    (at?.let { remoteTimelinePosition(live.timeline, it) }
                                        ?: live.timeline.positionUs).toLongUs() / 1_000
                                }
                            }, { canInstall() && library === browser && host.activeRoute == null }, latest.programme)
                        } == true
                    } catch (cancelled: CancellationException) { throw cancelled }
                    catch (_: Exception) { false }
                    if (opened || !canInstall()) return@launch
                }
                unavailable("Couldn’t open this copy. Check your access and try again.")
                return@launch
            }
            val server = clock()?.estimate(nowUs())?.serverUs
            val position = server?.let { remoteTimelinePosition(latest.timeline, it) } ?: latest.timeline.positionUs
            val atScene = route.copy(startPositionSeconds = position.toDouble() / 1_000_000.0, startOver = false,
                channelOccurrence = latest.programme?.takeIf { it.live != null }?.occurrence)
            if (!source.request(atScene, ::canInstall, ::completed)) {
                completed("Finish the pending playback request before joining.")
            }
        }
    }

    private fun observeChannel(rendering: Rendering, sample: Sample?) {
        val route = host.activeRoute ?: return
        val ticket = when (val channel = (host.context as? ChannelExecutionContext)?.channel) {
            is ChannelPlaybackContext.Finite -> channel.ticket
            is ChannelPlaybackContext.Personal -> channel.ticket.ticket
            null -> return
        }
        // The shared client publishes only an admitted host. Solo output sends just its launch identity.
        val target = PartyTarget(route.logicalMediaId, route.targetMediaId, route.mediaType == BrowseMediaType.Episode)
        // A rebuffer has no new clock. Hold the last rendered position for
        // this exact installation until its decoder advances again.
        val position = sample?.positionUs ?: channelSample?.takeIf {
            rendering == Rendering.BUFFERING && it.launch == ticket.directive_id && it.target == target
        }?.positionUs ?: return
        channelSample = ChannelOutput(ticket.channel_id, ticket.directive_id, target, position, rendering == Rendering.PLAYING)
        reduce(PartyInput.PublishChannel(channelSample))
    }

    /** Called once per actual queue read under the same measured mapping handoff uses. */
    fun observe(native: OrdinaryPlaybackFacts, rendering: Rendering, mapped: RemoteSampleEstimate, sample: Sample?) {
        if (native.launch != host.launchId || native.logicalId != host.activeRoute?.logicalMediaId) return
        if (native.rendered && mutable.value.channels) observeChannel(rendering, sample)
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
        val observation = if (native.paused && !native.rendered && !native.loading &&
            (room.timeline.ratePpm > 0 || room.programme?.live != null && (room.shared || room.controlsPlaylist()))) {
            sample?.copy(rendering = Rendering.PAUSED)
        } else sample
        val bufferingAt = mapped.requestedUs.takeIf {
            rendering == Rendering.BUFFERING && native.rendered && sample == null
        }
        advance(room, mapped.nowUs, observation, bufferingAt, native.bufferedUs?.toULongUs())
    }

    private fun advance(room: PartySnapshot, now: ULong, sample: Sample?, bufferingAt: ULong? = null,
                        bufferedUs: ULong? = null) {
        val output = follower ?: return
        stepAt = maxOf(now, stepAt)
        advancedAt = nowUs()
        val step = if (bufferingAt != null) output.buffering(stepAt, bufferingAt) else output.advance(stepAt, sample, bufferedUs)
        // Focus loss or EOF can withdraw synchronously during a seek.
        fun installed() = follower === output && current?.revision == room.revision && matches(room)
        if (step.actions.isNotEmpty()) {
            val video = watchingVideo
            if (video != null) video.follow(step.actions, ::installed)
            else adapter.applyPartyActions(step.actions, ::installed)
        }
        step.report?.let { if (installed()) request(PartyRequest.Report(room.room, room.revision, it)) }
    }

    fun tick() {
        val now = nowUs()
        if (channelSample != null && mutable.value.channels && host.context !is ChannelExecutionContext) {
            // Give the next turn a chance to install its replacement player.
            val closed = channelClosedAt ?: now.also { channelClosedAt = it }
            if (now - closed >= 2_000_000L) {
                channelSample = null
                reduce(PartyInput.PublishChannel(null))
            }
        } else channelClosedAt = null
        if (tune?.valid?.invoke() == false) withdraw()
        if ((mutable.value.joining || mutable.value.searching || mutable.value.choosing || mutable.value.routing != null) && now - lastTick >= 250_000L) {
            lastTick = now
            reduce(PartyInput.Tick)
        }
        val room = current ?: return
        if (mutable.value.reconnecting || !watching) return
        if (launch == null) {
            if (opening != null && now - waitingSince > 45_000_000L) {
                unavailable("The player didn’t start. Check your connection and try again.")
            }
            return
        }
        if (!matches(room)) { browse(); return }
        if (host.state.value is PlaybackPlayerState.Error || generation == null && now - waitingSince > 45_000_000L) {
            unavailable("Playback couldn’t start. Check your connection and try joining again.")
            return
        }
        if (generation != null && now - advancedAt >= 20_000L) {
            clock()?.estimate(now)?.let { advance(room, it.serverUs, null) }
        }
    }
}
