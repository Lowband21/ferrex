package com.ferrex.android.core.playback

import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.media3.common.Player
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Job
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import kotlinx.coroutines.awaitCancellation
import kotlinx.coroutines.delay
import kotlinx.coroutines.isActive
import kotlinx.coroutines.launch
import kotlinx.coroutines.flow.Flow
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.SharingStarted
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.collectLatest
import kotlinx.coroutines.flow.drop
import kotlinx.coroutines.flow.emptyFlow
import kotlinx.coroutines.flow.flowOf
import kotlinx.coroutines.flow.stateIn

import com.ferrex.android.core.playback.cut.ExcerptSource
import com.ferrex.android.core.playback.cut.PlaybackCut
import com.ferrex.android.ui.player.PlaybackReturnSurface
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.Dispatchers
import com.ferrex.android.core.companion.ReceivedSessionPlayback
import com.ferrex.android.core.playback.receiver.toReceiverWireContext
import com.ferrex.connectivity.FilmQuality

/** Allow the last decoded frame to trail the container end slightly. */
private const val CHANNEL_END_TOLERANCE_MS = 2_000L
internal fun isShortChannelEnd(positionMs: Long, durationMs: Long): Boolean =
    durationMs > 0 && durationMs - positionMs.coerceAtLeast(0) > CHANNEL_END_TOLERANCE_MS

/** A positively delivered end from the exact installed native owner. */
internal data class NativePlaybackEnd(val route: PlaybackRouteContract, val launch: Long,
    val generation: Long, val positionMs: Long, val durationMs: Long)

/** One service-owned runtime. UI attachment never creates, prepares, or disposes an engine. */
internal class PlaybackSessionHost(
    private val bind: (PlaybackRouteContract) -> BoundPlaybackSession?,
    private val changes: Flow<*>,
    private val makePlayer: () -> SessionPlayer,
    private val ownerScope: CoroutineScope = CoroutineScope(SupervisorJob() + Dispatchers.Main.immediate),
    private val requestService: () -> Boolean = { true },
    serviceReady: Boolean = true,
    internal val clock: () -> Long = { System.nanoTime() / 1_000_000 },
    /** Asks the server how to play a launch's film, the second one here if any. Without it every launch plays the original file. */
    private val openFilm: (PlaybackRouteContract, FilmOpening?) -> FilmOpening? = { _, _ -> null },
    /** The most bits a second the viewer allows on the connection in use. */
    allowed: Flow<Long?> = flowOf(null),
    /** The network that this device uses, and each one after it. */
    networks: Flow<*> = emptyFlow<Any>(),
) {
    private val allowed = allowed.stateIn(ownerScope, SharingStarted.Eagerly, null)

    /** The one opened last, and the session it was opened in. The next one there knows what it showed about the connection. */
    private var lastFilm: Pair<String, FilmOpening>? = null
    private var readiness = CompletableDeferred<Unit>().also { if (serviceReady) it.complete(Unit) }
    var onLocalPlayerChanged: (Player?) -> Unit = {}
    var onPlaybackChanged: () -> Unit = {}
    var notificationArtwork: () -> PlaybackArtworkSource? = { null }
    var notificationDisplay: () -> com.ferrex.android.core.companion.CompanionDisplay? = { null }
    var onOrdinarySourceSelection: () -> Unit = {}
    var onOrdinaryDiscontinuity: () -> Unit = {}
    /** A room owns transport only. null delegates local tracks and volume to the ordinary player. */
    internal var partyControl: ((PlaybackControl) -> Boolean?)? = null
    internal var channelControls: ChannelControls? = null
        set(value) {
            if (field == value) return
            field = value
            if (activeRoute?.channelOccurrence != null) {
                refreshQueueCommands()
                onPlaybackChanged()
            }
        }

    private fun screenChannelControls() = activeRoute?.channelOccurrence?.let { id ->
        channelControls?.takeIf { it.occurrence == id } ?: ChannelControls(id, false)
    }
    internal var storyConnection: (PlaybackRouteContract) -> StoryConnection? = { null }
    internal var storySourcePin = StorySourcePin()
        private set
    internal var storyScreen: StorySession? = null

    /** Only an explicitly installed ordinary details launch can arm this.
     * The first preparation rotates the pin, so transfer the request there. */
    internal fun armStoryEntry(route: PlaybackRouteContract) {
        val session = live ?: return
        if (route != activeRoute || session.startState?.playing != false || session.preparation >= 0 ||
            session.context?.kind != PlaybackContextKind.Ordinary || remoteSelected || sharedPlayback()
        ) return
        session.storyEntry = StoryEntry(route.initialStartPositionMs, localMutationSequence)
    }

    /**
     * The viewer found the start of this launch in the pictures of the title's own file. Another cut has something else
     * there, so that one plays, whatever they picked before. Once it does, they can pick again.
     */
    internal fun startsAtFoundPlace(route: PlaybackRouteContract) {
        val session = live?.takeIf { route == activeRoute && it.preparation < 0 } ?: return
        session.foundPlace = true
        watchTogether(session, true)
    }
    internal val activeStory get() = storyScreen?.takeIf { !remoteSelected && it.owns(screenPlayer) }

    /** The pause where a title of this visit has ended, and the way back to it. */
    internal val cut = PlaybackCut(this, ownerScope, clock)
    /** Reads what was just watched once more, without a writer. */
    internal var excerpts: (PlaybackRouteContract) -> ExcerptSource? = { null }
    /** Tells later whether the viewer of this moment is still the one who is signed in. */
    internal var login: () -> (() -> Boolean) = { { true } }
    /** A player for a few seconds beside the one here. */
    internal var makeExcerptPlayer: () -> SessionPlayer = makePlayer
    /** An ordinary start from the pause after a title, whose own player is gone. */
    internal var startAfterCut: (PlaybackRouteContract, () -> Boolean, (String?) -> Unit) -> Boolean = { _, _, _ -> false }

    /** Whether the title's own file plays here, and no other in its place. */
    internal val playsOwnFile get() = live?.film?.playsOwnFile != false
    /** The file of the title that plays here. */
    internal val playingFile get() = live?.film?.file

    /** Asks how to show a little of [route] again, within what the viewer allows on this connection. [own]: from its own file. */
    internal fun filmAgain(route: PlaybackRouteContract, source: ExcerptSource, tracks: PlaybackTrackPreferences?, own: Boolean): FilmOpening? =
        openFilm(route, lastFilm?.second)?.also { film ->
            film.calls = source.calls
            film.tracks = { tracks }
            film.allow(allowed.value)
            film.watchTogether(own)
        }

    /** The viewer leaves the pause after a title. Its player is gone, so only the visit is left to end. */
    internal fun leaveCut(): Boolean {
        if (live != null || !cut.resting) return false
        cut.ending?.let { over -> over.about.returnTarget?.let { requestQueueReturn(over.route, it) } }
        finish(launchId)
        return true
    }
    internal var sharedPlayback: () -> Boolean = { false }
    /** This screen follows a party. A move between two devices of one viewer is shared as well, but goes on with their file. */
    internal var inParty: () -> Boolean = { false }
    internal var sharedObservation: () -> Boolean = { false }
    internal var storyRoom: () -> StoryRoom? = { null }

    /** The main looper is the sole authority over the paused parent and its screen. */
    internal fun admitsStory(attachment: Long, parent: Player, generation: Long): Boolean =
        uiVisible && attached(attachment) && nativeGeneration == generation && screenPlayer === parent &&
            !remoteSelected && sessionPlayback == null && notificationControlsCurrent &&
            (!sharedPlayback() || outputGain == 1f && sharedObservation()) &&
            (context == null || context?.kind == PlaybackContextKind.Ordinary)
    internal var onPartyExit: () -> Unit = {}
    /** An interruption ended with the same playback prepared again, under a new [nativeGeneration]. Gets the old one. */
    internal var onPreparedAgain: (Long) -> Unit = {}
    internal var partyEndedLaunch: Long? = null
    internal fun partySpeed() = player?.playbackParameters?.speed ?: 1f
    internal fun partySkipMs(forward: Boolean): Long = player?.let {
        if (forward) it.seekForwardIncrement else -it.seekBackIncrement
    } ?: 0L
    internal var onNativePlaybackEnded: (NativePlaybackEnd) -> Unit = {}
    internal var channelControl: ((PlaybackControl, ChannelExecutionContext, PlaybackInputOrigin, () -> Boolean, (PlaybackControlResult) -> Unit) -> Boolean)? = null
    internal var channelRecoveryCurrent: (ChannelExecutionContext) -> Boolean = { false }
    internal val channelStatus = MutableStateFlow<ChannelPlayerStatus?>(null)
    internal var channelDeviceName: (String) -> String? = { null }
    internal var retryChannel: (ChannelPlayerStatus) -> Unit = {}
    internal var skipChannel: (ChannelPlayerStatus) -> Unit = {}
    internal var skipFailedTitle: (ChannelPlayerStatus) -> Unit = {}
    internal var lineupControl: (ChannelLineupAction) -> Boolean = { false }

    /** Local lineup actions belong to the source that displayed the sheet. */
    internal fun advanceChannelLineup(action: ChannelLineupAction): Boolean {
        val original = live ?: return false
        val status = channelStatus.value ?: return false
        if (status.lineupAction != action || status.sending || status.pending || status.moved || status.problem != null ||
            remoteSelected || original.context !is ChannelExecutionContext || action.generation != nativeGeneration ||
            !queueStartCurrent(original) || queueBinding?.admitsChannelAction(action.key) != true ||
            partyControl?.invoke(PlaybackControl.Next) != null) return false
        return lineupControl(action)
    }

    internal var nextChannelItem: () -> Unit = {}
    internal var previousChannelItem: () -> Unit = {}
    internal var discardChannel: (ChannelPlayerStatus) -> Unit = {}

    var definiteAuthorityLoss: (PlaybackRouteContract) -> PlaybackEndReason? = { null }
    var onPlaceChanged: (PlaybackRouteContract?, Long, Boolean, PlaybackEndReason?) -> Unit = { _, _, _, _ -> }
    var onRestoreRetained: () -> Unit = {}
    private var appVisible = true
    internal val uiVisible get() = appVisible
    private var retainedPausedRoute: PlaybackRouteContract? = null
    val hasRetainedPlace get() = retainedPausedRoute != null
    private val _feedback = MutableStateFlow(PlaybackFeedback())
    val feedback = _feedback.asStateFlow()
    private var feedbackMemory = PlaybackFeedbackMemory(clock())
    val bufferedPositionMs get() = player?.bufferedPosition?.coerceAtLeast(0) ?: 0L

    fun visibilityChanged(visible: Boolean) {
        if (appVisible == visible) return
        appVisible = visible
        cut.visible(visible)
        // UI/screen visibility does not own the prepared player or its bounded buffer.
        // Restore only after actual service loss, never merely after time in the background.
        live?.player?.visible(visible)
        if (!visible) checkpointBackground()
        else if (retainedPausedRoute != null) onRestoreRetained()
        onPlaybackChanged()
    }
    fun authorityChanged() {
        cut.authorityChanged()
        val route = activeRoute ?: return
        definiteAuthorityLoss(route)?.let { finish(authorized = false, reason = it) }
    }
    fun checkpointBackground() {
        live?.let { session -> report(session); savePlace(session) }
    }
    private fun savePlace(session: Live) {
        if (session.context is ChannelExecutionContext) return
        activeRoute?.let { onPlaceChanged(it, session.positionMs ?: it.initialStartPositionMs,
            session.player?.media3?.playWhenReady != true, null) }
    }
    fun surfaceAttached(id: Long, attached: Boolean) { live?.takeIf { it.id == id }?.player?.surfaceAttached(attached) }

    private val _engine = MutableStateFlow<PlaybackEngineSnapshot?>(null)
    val engine = _engine.asStateFlow()
    private var eventSequence = 0L
    private var replayPending: Any? = null
    private val _controlProblem = MutableStateFlow<String?>(null)
    val controlProblem = _controlProblem.asStateFlow()
    internal var queueBinding: PlaybackQueuePort? = null
    private val emptyQueue = MutableStateFlow<com.ferrex.presentation.core.Queue?>(null)
    internal val queue get() = queueBinding?.state ?: emptyQueue.asStateFlow()
    private val _queueReturnRequest = MutableStateFlow<QueueReturnRequest?>(null)
    internal val queueReturnRequest = _queueReturnRequest.asStateFlow()
    internal fun queueProblem(message: String) {
        _controlProblem.value = message
        cut.failed(message)
    }
    private val _awaitsServer = MutableStateFlow(false)
    /** What should play here waits for the server to answer: the next title, or the end of the one before it. */
    internal val awaitsServer = _awaitsServer.asStateFlow()
    internal fun awaitServer(waits: Boolean) { _awaitsServer.value = waits; keepAwake(waits) }
    /** A device that falls asleep would go on waiting whenever something else wakes it. */
    internal var keepAwake: (Boolean) -> Unit = {}
    /**
     * Counts what asked for silence: headphones that are gone, another app that took the sound, a pause in a channel. What
     * waits for the server begins paused if that happened meanwhile.
     */
    internal var hushes = 0L
        private set
    internal fun hush() { hushes++ }
    private val _runs = MutableStateFlow(false)
    /** What plays here goes on right now. Nobody pauses it, and it waits for nothing. */
    internal val runs = _runs.asStateFlow()
    internal fun requestQueueReturn(route: PlaybackRouteContract, target: QueueSeriesReturn) {
        _queueReturnRequest.value = QueueReturnRequest(route, launchId, target)
    }
    internal fun consumeQueueReturn(expected: QueueReturnRequest? = null) {
        if (expected == null || _queueReturnRequest.value == expected) _queueReturnRequest.value = null
    }
    internal var queueReturnOriginLaunch: Long? = null
    internal fun captureQueueInput(binding: BoundPlaybackSession): QueueInputCapture? {
        val original = live?.takeIf { it.dependencies === binding && accepts(it.id) } ?: return null
        val route = activeRoute ?: return null
        val generation = nativeGeneration
        val mutation = localMutationSequence
        return QueueInputCapture(route, original.id) {
            live === original && nativeGeneration == generation && localMutationSequence == mutation && accepts(original.id)
        }
    }
    internal fun returnFromSeriesQueue(): Boolean {
        if (queueReturnOriginLaunch != launchId) return false
        val route = activeRoute ?: return false
        val target = queueBinding?.returnTarget() ?: return false
        requestQueueReturn(route, target)
        return true
    }
    // Actual process/native lifecycle counter, including transition to idle. Never restored from C1.
    var nativeGeneration = 1L
        private set
    internal val receiverNativeObservations = com.ferrex.android.core.playback.receiver.NativePlaybackObservationOwner()
    val receiverActualPositions = com.ferrex.android.core.playback.receiver.ReceiverActualPosition()
    /** Server intent/clock metadata; never substituted for a native position or preparation permit. */
    var sessionPlayback: ReceivedSessionPlayback? = null
        private set
    var localMutationSequence = 0L
        private set
    internal val transferOutputQuiescing get() = transferSuspended
    var onLocalMutation: (generation: Long, sequence: Long) -> Unit = { _, _ -> }
    private var observationSequence = 0L
    private var observation: NativeObservation? = null
    private data class NativeObservation(val token: Long, val generation: Long)
    private val nativeObservationPending get() = observation?.generation == nativeGeneration
    internal var audioDecoderRecoveryPending = false
        private set
    internal var receiverAudioRecoveryAllowed: () -> Boolean = { true }
    private var audioRecoveryOwner: Any? = null
    private var transferSuspended = false
    private var transferAfterEvent = 0L
    var muted = false
        private set
    private var volumeBeforeMute = 1f
    private var deviceVolumeKnown = false
    /** Remote acquisition gain on top of the user's level and mute; never reported as volume. */
    private var outputGain = 1f
    private fun userLevel() = if (muted) 0f else volumeBeforeMute

    var activeRoute: PlaybackRouteContract? by mutableStateOf(null)
        private set
    var returnSurface: PlaybackReturnSurface? = null
        private set
    var launchId by mutableStateOf(0L)
        private set
    private val _state = MutableStateFlow<PlaybackPlayerState>(PlaybackPlayerState.Idle)
    val state = _state.asStateFlow()
    internal fun episodeSequence(route: PlaybackRouteContract): EpisodeSequence? {
        if (route != activeRoute || sharedPlayback() || context is ChannelExecutionContext) return null
        val prepared = (state.value as? PlaybackPlayerState.Ready)?.prepared ?: return null
        return prepared.episodeSequence.takeIf { prepared.route == route }
    }
    private val _audioWarning = MutableStateFlow<String?>(null)
    val audioWarning = _audioWarning.asStateFlow()
    private val _note = MutableStateFlow<String?>(null)
    /** What a viewer should know about how the film plays, in a few words. */
    internal val note = _note.asStateFlow()
    private val _updates = MutableStateFlow(0L)
    val updates = _updates.asStateFlow()
    private var live: Live? = null
    private var allocated: SessionPlayer? = null
    private var allocationPending = false
    private var attachmentSequence = 0L
    private var currentAttachment: Long? = null
    private var cleared = false
    internal val ordinaryRenderingObserved get() = live?.player?.renderingObserved == true
    val player: Player? get() = live?.player?.media3 ?: allocated?.media3
    val trackIntent: PlaybackTrackPreferences? get() = live?.player?.trackIntent
    internal fun refreshQueueCommands() { (live?.screenPlayer as? FencedPlaybackPlayer)?.refreshQueueCommands() }
    val screenPlayer: Player? get() = live?.screenPlayer
    val context: PlaybackContext? get() = live?.context
    internal val playbackAuthorityCurrent get() = live?.dependencies?.isCurrent() ?: (context == null)
    private var companion: CompanionSessionBridge? = null
    private var companionConfiguration: (() -> CompanionSessionBridge)? = null
    private var companionOwner: com.ferrex.android.core.companion.CompanionController? = null
    private var remote: RemotePlaybackBinding? = null
    private var remoteMonitor: Job? = null
    private var remoteSelected = false
    private val _controlChanges = MutableStateFlow(0L)
    val controlChanges = _controlChanges.asStateFlow()
    var controlGeneration = 0L
        private set(value) { field = value; _controlChanges.value = value }
    val notificationPlayer: Player? get() = if (remoteSelected) remote?.takeIf { it.isCurrent() }?.player else player
    val notificationControlsCurrent get() = if (remoteSelected) remote?.isCurrent() == true
        else live?.let { !nativeObservationPending && !audioDecoderRecoveryPending && accepts(it.id) &&
            !transferSuspended &&
            (!it.terminalReported || it.context is ChannelExecutionContext || it.dependencies.preparationSource == null) && state.value is PlaybackPlayerState.Ready } == true
    /** Also while the film reconnects, or the next episode is on its way: whether that plays is still up to the viewer. */
    val notificationPauseCurrent get() = notificationControlsCurrent || !remoteSelected && live?.let { reconnects(it) || followed(it) } == true
    val remoteControlSelected get() = remoteSelected


    /** UI visit state carries no executable route, ticket or playback authority. */
    internal class PresentationVisit { var orientationLocked by mutableStateOf(false) }
    internal class PresentationTransition internal constructor(val operationId: String,
        internal val visit: PresentationVisit, internal val outgoing: PlaybackContext,
        internal val target: com.ferrex.android.core.channels.ChannelPlaybackContext,
        internal val allowed: () -> Boolean) {
        internal var releasedGeneration: Long? = null
        internal var installed: PlaybackContext? = null
        internal var installedLaunch = 0L
        internal lateinit var current: () -> Boolean
    }
    internal var presentationVisit: PresentationVisit? by mutableStateOf(null)
        private set
    private var presentationTransition: PresentationTransition? = null
    private var pauseOnPrepare: PresentationVisit? = null

    internal fun pauseDismissedPicture(visit: PresentationVisit) {
        fun current() = presentationVisit === visit && !remoteControlSelected && playbackAuthorityCurrent
        if (!current()) return
        onPartyExit()
        val native = player
        val paused = native != null && native.playbackState != Player.STATE_ENDED &&
            dispatchControl(PlaybackControl.SetPlaying(false), stillCurrent = ::current)
        if (!paused || native?.currentMediaItem == null) pauseOnPrepare = visit
        checkpointBackground()
    }

    internal fun beginPresentationTransition(operationId: String, outgoing: ChannelExecutionContext,
        target: com.ferrex.android.core.channels.ChannelPlaybackContext, allowed: () -> Boolean): PresentationTransition? {
        val session = live?.takeIf { it.context === outgoing } ?: return null
        val visit = presentationVisit ?: return null
        val generation = nativeGeneration; val input = localMutationSequence; val controls = controlGeneration
        val sourcePlayer = session.player; val route = activeRoute ?: return null
        if (!allowed() || definiteAuthorityLoss(route) != null || remoteSelected) return null
        val token = PresentationTransition(operationId, visit, outgoing, target, allowed)
        token.current = {
            !cleared && !remoteSelected && presentationVisit === visit && allowed() && definiteAuthorityLoss(route) == null &&
                (if (token.installed != null) context === token.installed && launchId == token.installedLaunch
                else presentationTransition === token && localMutationSequence == input && controlGeneration == controls &&
                    (if (live === session) session.context === outgoing && session.player === sourcePlayer && nativeGeneration == generation
                    else live == null && allocated == null && nativeGeneration == token.releasedGeneration))
        }
        presentationTransition = token
        return token
    }
    internal fun completePresentationTransition(token: PresentationTransition) {
        if (presentationTransition !== token) return
        presentationTransition = null
        if (token.installed == null && live == null) presentationVisit = null
    }

    private class Live(
        val id: Long,
        var context: PlaybackContext?,
        val dependencies: BoundPlaybackSession,
        var player: SessionPlayer?,
        val scope: CoroutineScope,
        val controller: PlaybackController,
        val allocatedGeneration: Long? = null,
        val initialPreparationAuthorized: () -> Boolean = { true },
        val startState: PlaybackStartState? = null,
        val film: FilmOpening? = null,
        /** Only the title's own cut will do: others are at the same place in it, or the start was found there. */
        var together: Boolean = false,
    ) {
        var screenPlayer: Player? = null
        var storyEntry: StoryEntry? = null
        var foundPlace = false
        var sourceEpoch = 0L
        var preparation = -1L
        // A paused prepare or seek already exposes a duration and position.
        // Only the current launch can establish an ordinary playback clock.
        var observedPlaying = false
        fun canReportPosition(): Boolean {
            if (context != null && context?.kind != PlaybackContextKind.Ordinary) return true
            if (preparation >= 0 && player?.playing == true) observedPlaying = true
            return observedPlaying
        }

        var terminalReported = false
        var nativeEnd: NativePlaybackEnd? = null

        /** Null before anything has played: only the launch knows where it is to begin. */
        val positionMs get() = (context as? ChannelExecutionContext)?.interruptedEnd?.positionMs ?: player?.positionMs?.takeIf { preparation >= 0 }
    }

    init {
        ownerScope.launch {
            networks.drop(1).collect {
                lastFilm?.second?.moved()
                live?.player?.moved()
            }
        }
    }

    fun launch(
        route: PlaybackRouteContract,
        caller: PlaybackReturnSurface? = null,
        expectedSessionKey: String? = null,
        startPaused: Boolean = false,
        origin: PlaybackInputOrigin = PlaybackInputOrigin.Local,
    ): Boolean {
        if (cleared) { playbackAdmissionRefused("legacy_launch", "host_closed"); return false }
        if(origin==PlaybackInputOrigin.Local) onOrdinarySourceSelection()
        val dependencies = bind(route) ?: run { playbackAdmissionRefused("legacy_launch", "binding_unavailable"); return false }
        if (expectedSessionKey != null && dependencies.sessionKey != expectedSessionKey) {
            playbackAdmissionRefused("legacy_launch", "session_changed"); return false
        }
        return launchBound(route, caller, dependencies, null, changes, startState = PlaybackStartState(!startPaused, PlaybackTrackPreferences()),
            origin = origin) is PlaybackAdmission.Ready
    }

    /** A received load consumes one bound target, preserving the remote protocol's ownership/role. */
    fun launchReceived(target: BoundPlaybackTarget, positionSeconds: Double, startPaused: Boolean, tracks: PlaybackTrackPreferences = PlaybackTrackPreferences()): PlaybackAdmission<Unit> =
        launchBound(target.route.copy(startPositionSeconds = positionSeconds, startOver = false), null,
            target.session, null, changes, startState = PlaybackStartState(!startPaused, tracks), origin = PlaybackInputOrigin.Receiver)

    fun launchExecution(execution: PlaybackExecution, caller: PlaybackReturnSurface? = null, origin: PlaybackInputOrigin = PlaybackInputOrigin.Local): Boolean {
        if (origin == PlaybackInputOrigin.Local) onOrdinarySourceSelection()
        // Even ordinary connected contexts require an issued preparation/identified progress owner.
        if (execution.binding.preparationSource == null) return false
        return launchBound(execution.route, caller, execution.binding, execution.context, execution.changes, startState = execution.startState,
            origin = origin) is PlaybackAdmission.Ready
    }

    /** Real empty player allocation before idle authorization. No media item/prepare or counter prediction. */
    suspend fun allocateIdleReceiverRuntime(expectedGeneration: Long, isCurrent: () -> Boolean): Long? {
        if (cleared || live != null || allocated != null || allocationPending || nativeGeneration != expectedGeneration || !isCurrent() || !requestService()) return null
        allocationPending = true
        try {
            readiness.await()
            if (cleared || live != null || allocated != null || nativeGeneration != expectedGeneration || !isCurrent()) return null
            val empty = makePlayer()
            rotateNativeOwnership()
            allocated = empty
            _updates.value++
            onLocalPlayerChanged(empty.media3); onPlaybackChanged()
            return nativeGeneration
        } finally { allocationPending = false }
    }

    /** Uses precisely the allocated actual engine/generation; only its first load keeps that generation. */
    fun launchAllocatedExecution(execution: PlaybackExecution, generation: Long, isAuthorized: () -> Boolean): Boolean {
        if (allocated == null || live != null || nativeGeneration != generation || !readiness.isCompleted ||
            !isAuthorized() || execution.binding.preparationSource == null) return false
        return launchBound(execution.route, null, execution.binding, execution.context, execution.changes, generation, isAuthorized, execution.startState,
            PlaybackInputOrigin.Receiver) is PlaybackAdmission.Ready
    }

    private fun launchBound(
        route: PlaybackRouteContract, caller: PlaybackReturnSurface?, dependencies: BoundPlaybackSession,
        context: PlaybackContext?, changes: Flow<*>, allocatedGeneration: Long? = null,
        initialPreparationAuthorized: () -> Boolean = { true },
        startState: PlaybackStartState? = null,
        origin: PlaybackInputOrigin = PlaybackInputOrigin.Local,
    ): PlaybackAdmission<Unit> {
        // Source owners resolve an active transfer before issuing a new load.
        // A late callback cannot bypass that gate by queuing finish() and then
        // continuing straight into another native source.
        val refused = when {
            cleared -> PlaybackAdmissionFailure.HostClosed
            !dependencies.isCurrent() -> PlaybackAdmissionFailure.AuthorityChanged
            allocatedGeneration == null && !requestService() -> PlaybackAdmissionFailure.ServiceUnavailable
            else -> null
        }
        if (refused != null) { playbackAdmissionRefused("bound_launch", refused.code); return PlaybackAdmission.Refused(refused) }
        val reserved = if (allocatedGeneration != null) {
            if (allocated == null || live != null || nativeGeneration != allocatedGeneration || !initialPreparationAuthorized())
                return PlaybackAdmission.Refused(PlaybackAdmissionFailure.NativeChanged)
            allocated.also { allocated = null }
        } else null
        val transition = presentationTransition?.takeIf { context is ChannelExecutionContext && it.target == context.channel && it.current() }
        val visit = (if (live != null || cut.resting) presentationVisit else transition?.visit) ?: PresentationVisit()
        finish(priorityStop = true, reason = PlaybackEndReason.Replaced, flushChannel = context !is ChannelExecutionContext)
        retainedPausedRoute = null
        feedbackMemory = PlaybackFeedbackMemory(clock())
        _feedback.value = PlaybackFeedback()
        // Every new start is audible; only an acquiring remote follower mutes it again.
        outputGain = 1f
        transferSuspended = false
        audioDecoderRecoveryPending = false
        audioRecoveryOwner = null
        val id = ++launchId
        if (reserved == null) rotateNativeOwnership()
        val scope = CoroutineScope(ownerScope.coroutineContext + SupervisorJob(ownerScope.coroutineContext[Job]))
        val together = context is ChannelExecutionContext || inParty()
        val film = openFilm(route, lastFilm?.takeIf { it.first == dependencies.sessionKey }?.second)?.apply {
            calls = dependencies.filmCalls
            tracks = { live?.takeIf { it.id == id }?.player?.trackIntent ?: startState?.tracks }
            allow(allowed.value)
            watchTogether(together)
        }
        lastFilm = film?.let { dependencies.sessionKey to it }
        val controller = PlaybackController(
            route = route,
            ticketTransport = dependencies.ticket,
            streamUrlFactory = dependencies.streamUrl,
            progressReporter = dependencies.progress,
            resumeProgressProvider = dependencies.resume,
            scope = scope,
            preparationSource = dependencies.preparationSource,
            retryPolicy = if (dependencies.preparationSource != null) PlaybackRetryPolicy(maxAutoRetries = 0) else PlaybackRetryPolicy(),
            onSessionInvalidated = {
                if (live?.id == id && dependencies.isCurrent()) {
                    finish(id, authorized = false)
                    dependencies.onInvalidated()
                }
            },
            onProgressCommitted = dependencies.onProgress,
            isCurrent = { live?.id == id && dependencies.isCurrent() },
            film = film,
            position = { live?.takeIf { it.id == id }?.positionMs },
            halt = { live?.takeIf { it.id == id }?.player?.media3?.stop() },
            clock = clock,
            patient = true,
        )
        val session = Live(id, context, dependencies, reserved, scope, controller, allocatedGeneration, initialPreparationAuthorized, startState, film, together)
        // Another device counts on it that what it sends here plays.
        val hushesBefore = hushes.takeIf { origin == PlaybackInputOrigin.Local }
        live = session
        presentationVisit = visit
        transition?.let { it.installed = context; it.installedLaunch = id }
        presentationTransition = null
        activeRoute = route
        dependencies.onInstalled()
        _queueReturnRequest.value = null
        queueReturnOriginLaunch = null
        returnSurface = caller
        _state.value = PlaybackPlayerState.Loading()
        _audioWarning.value = null
        _note.value = null
        cut.launched(id, route)
        // Every authority publication emits a change, a lapse included: no deadline is slept on (D6). A
        // current session's check stays pending until the next change, as the lease wait it replaces did.
        scope.launch {
            changes.collectLatest {
                if (live?.id != id) return@collectLatest
                val loss = definiteAuthorityLoss(route)
                if (loss != null) finish(id, authorized = false, reason = loss)
                else if (!dependencies.isCurrent() && session.context is ChannelExecutionContext) {
                    val channel = session.context as ChannelExecutionContext
                    if (channelRecoveryCurrent(channel)) channelNeedsAttention("The next item could not start. Retry, skip, or exit this channel.")
                    else finish(id, authorized = false, reason = PlaybackEndReason.AuthorityLost)
                } else awaitCancellation()
            }
        }
        scope.launch {
            readiness.await()
            if (!accepts(id)) return@launch
            val player = reserved ?: makePlayer()
            session.player = player
            player.visible(appVisible)
            player.media3?.let { actual ->
                if (deviceVolumeKnown) {
                    val level = userLevel() * outputGain
                    if (actual.volume != level) actual.volume = level
                } else { volumeBeforeMute = actual.volume; deviceVolumeKnown = true }
            }
            session.screenPlayer = player.media3?.let { actual -> screenControls(session, actual) }
            onLocalPlayerChanged(player.media3)
            player.listen(object : SessionPlayer.Events {
                private val audioOwner = Any()
                override fun audioDecoderRetryAuthorization(): (() -> Boolean)? {
                    val generation = nativeGeneration
                    val capturedContext = session.context
                    val mutation = localMutationSequence
                    val controls = controlGeneration
                    val preparation = session.preparation
                    val receiverOwner = receiverAudioRecoveryAllowed
                    fun current() = accepts(id) && live === session && session.player === player && capturedContext === session.context &&
                        !cleared && !remoteSelected && !transferSuspended && !nativeObservationPending && !allocationPending &&
                        !session.terminalReported && state.value is PlaybackPlayerState.Ready && generation == nativeGeneration &&
                        mutation == localMutationSequence && controls == controlGeneration && preparation == session.preparation &&
                        receiverAudioRecoveryAllowed === receiverOwner && receiverOwner() && (!audioDecoderRecoveryPending || audioRecoveryOwner === audioOwner)
                    if (!current()) return null
                    return {
                        if (!current()) false else {
                            audioRecoveryOwner = audioOwner
                            audioDecoderRecoveryPending = true
                            true
                        }
                    }
                }
                override fun audioDecoderRetryCompleted() {
                    if (audioRecoveryOwner === audioOwner) {
                        audioRecoveryOwner = null
                        audioDecoderRecoveryPending = false
                    }
                }
                override fun changed() {
                    if (accepts(id)) {
                        clearRecoveredInterruption(player)
                        cut.changed()
                        _updates.value += 1
                        player.media3?.let { _engine.value = PlaybackEngineSnapshot.capture(id, session.context, ++eventSequence, it, muted) }
                        onPlaybackChanged()
                        savePlace(session)
                    }
                }
                override fun ready() {
                    if (accepts(id)) controller.onPlaybackReady()
                }
                override fun activity() {
                    if (accepts(id)) {
                        // What had ended plays again, and waits for nothing.
                        if (session.nativeEnd != null) awaitServer(false)
                        session.nativeEnd = null
                        partyEndedLaunch = null
                        cut.resumed(id)
                        if (player.playing) {
                            session.observedPlaying = true
                            (session.context as? ChannelExecutionContext)?.interruptedEnd = null
                        }
                    }
                    if (session.context is ChannelExecutionContext && accepts(id)) report(session)
                    if (dependencies.preparationSource == null && accepts(id) && !transferSuspended && session.terminalReported) {
                        // A real seek/replay starts another reporting segment, not another player launch.
                        dependencies.rearmProgress()
                        session.terminalReported = false
                    }
                }
                override fun ended() {
                    if (accepts(id) && !audioDecoderRecoveryPending && session.nativeEnd == null && !session.terminalReported) {
                        val channel = session.context as? ChannelExecutionContext
                        if (channel?.interruptedEnd?.generation == nativeGeneration) return
                        val end = NativePlaybackEnd(route, id, nativeGeneration, player.positionMs, player.durationMs)
                        // Media3 can exhaust a short response before reaching the
                        // declared end. Keep this launch and ticket retryable.
                        // Never publish a completion to the channel or a receiver.
                        if (channel != null && isShortChannelEnd(end.positionMs, end.durationMs)) {
                            channel.interruptedEnd = end
                            controller.onPlayerError(PlaybackFailure(
                                PlaybackFailureKind.Unavailable,
                                "Playback stopped before the end. Retry this title to keep watching.",
                            ), end.positionMs)
                            return
                        }
                        channel?.interruptedEnd = null
                        // EOF itself is a valid sample, also on a short item.
                        session.observedPlaying = true
                        session.nativeEnd = end
                        if (controller.stay()) player.restoreSubtitles()
                        // A real EOF can acknowledge a seek even while source
                        // retirement defers progression to the authority owner.
                        val reportEnd = !transferSuspended
                        if (reportEnd) session.terminalReported = true
                        onNativePlaybackEnded(end)
                        if (reportEnd && accepts(id) && live === session) cut.ended(end)
                        // Preserve this actual terminal report even if sending
                        // the acknowledgement synchronously retires the owner.
                        if (reportEnd) dependencies.ended(end.positionMs, end.durationMs)
                    }
                }
                override fun systemPaused() {
                    // The player already stopped for output loss. Never let a later
                    // synchronization tick start it again over the speaker, nor the next episode.
                    if (accepts(id) && live === session && session.player === player) {
                        hush()
                        onPartyExit()
                        if (followed(session)) holdNext(session)
                        // What nobody reports to the server as a viewing of its own still waits for its next episode.
                        else if (session.context == null && session.nativeEnd != null) { beforeLocalMutation(); awaitServer(false) }
                    }
                }
                override fun paused() {
                    report(session)
                    savePlace(session)
                }
                override fun error(failure: PlaybackFailure) {
                    if (accepts(id)) controller.onPlayerError(failure, player.positionMs)
                }
                override fun audioWarning(warning: String?) {
                    if (accepts(id)) _audioWarning.value = warning
                }
                override fun loading(loading: com.ferrex.connectivity.FilmLoading) {
                    if (accepts(id) && !transferSuspended && !audioDecoderRecoveryPending) controller.onLoading(loading, player::measure)
                }
                override fun struggles(picture: DecodedPicture): Boolean =
                    accepts(id) && !transferSuspended && !audioDecoderRecoveryPending && controller.onStruggle(picture)
                override fun subtitlesShown(choice: com.ferrex.connectivity.FilmSubtitleChoice?): Boolean {
                    val opening = film?.takeIf { accepts(id) } ?: return true
                    when (opening.choose(choice)) {
                        true -> controller.changeSubtitles { said -> refused(session, said ?: "These subtitles are not available right now.") }
                        false -> controller.keepSubtitles()
                        null -> Unit
                    }
                    return opening.settled == choice
                }
            })
            launch {
                controller.state.collect { state ->
                    if (!accepts(id)) return@collect
                    if (state is PlaybackPlayerState.Loading && _state.value !is PlaybackPlayerState.Loading) {
                        feedbackMemory = feedbackMemory.copy(startedAtMs = clock())
                    }
                    if (state is PlaybackPlayerState.Ready && state.preparationId != session.preparation) {
                        feedbackMemory = feedbackMemory.copy(startedAtMs = clock())
                        val first = session.preparation < 0
                        if (first && session.allocatedGeneration != null &&
                            (nativeGeneration != session.allocatedGeneration || !session.initialPreparationAuthorized())) {
                            finish(id, authorized = false)
                            return@collect
                        }
                        session.preparation = state.preparationId
                        val before = nativeGeneration
                        if (!(first && session.allocatedGeneration != null)) rotateNativeOwnership()
                        // Story knows its scenes by their time in the title's own file.
                        if (!playsOwnFile) storySourcePin.retire()
                        if (first) {
                            storySourcePin.entry = session.storyEntry?.takeIf {
                                it.intent == localMutationSequence && !remoteSelected && !sharedPlayback()
                            }
                            session.storyEntry = null
                        } else onPreparedAgain(before)
                        val desired = session.startState
                        // Later on, the player knows best whether the viewer wants it to play.
                        val playing = if (first) desired?.playing else player.media3?.playWhenReady ?: desired?.playing
                        val prepared = state.prepared.copy(playWhenReady = playing ?: state.prepared.playWhenReady,
                            trackPreferences = if (desired == null) state.prepared.trackPreferences else desired.tracks.takeIf { first })
                        val dismissed = pauseOnPrepare === visit
                        if (dismissed) pauseOnPrepare = null
                        val hushed = first && hushesBefore != null && hushes != hushesBefore
                        player.prepare(if (dismissed || hushed) prepared.copy(playWhenReady = false) else prepared)
                        // Native prepare may synchronously deliver EOF and retire or
                        // replace this session. Its Ready state cannot revive that UI.
                        if (!accepts(id) || live !== session) return@collect
                    }
                    _state.value = state
                    onPlaybackChanged()
                }
            }
            scope.launch {
                while (isActive) {
                    delay(10_000)
                    if (session.player?.playing == true) { report(session); savePlace(session) }
                }
            }
            scope.launch {
                while (isActive && live === session) {
                    val now = clock()
                    val state = _state.value
                    val failure = (state as? PlaybackPlayerState.Error)?.failure ?: (state as? PlaybackPlayerState.SessionInvalidated)?.failure
                    val nativeSignals = session.player?.signals(now)
                    val signals = nativeSignals?.copy(preparing = state is PlaybackPlayerState.Loading,
                        reconnecting = (state as? PlaybackPlayerState.Loading)?.reconnecting == true,
                        wanted = if (state is PlaybackPlayerState.Loading && session.preparation < 0)
                            session.startState?.playing ?: true else nativeSignals.wanted, failure = failure)
                        ?: PlaybackFeedbackSignals(now, preparing = true, wanted = true, failure = failure)
                    refreshQueueCommands()
                    val step = PlaybackFeedbackReducer.reduce(feedbackMemory, signals)
                    feedbackMemory = step.memory
                    _feedback.value = step.feedback
                    _runs.value = signals.playing
                    if (state is PlaybackPlayerState.Ready) _note.value = session.film?.note()
                    watchTogether(session, session.context is ChannelExecutionContext || inParty() ||
                        session.foundPlace && session.preparation < 0)
                    if (step.reconnect && accepts(id)) session.controller.prepare()
                    step.fail?.let { failure ->
                        if (accepts(id)) {
                            val position = session.player?.positionMs ?: 0
                            session.player?.media3?.stop()
                            session.controller.onPlayerError(failure, position)
                        }
                    }
                    delay(250)
                }
            }
            launch { allowed.collect { limit -> if (accepts(id)) film?.allow(limit) } }
            controller.prepare()
        }
        return PlaybackAdmission.Ready(Unit)
    }

    /** How the film here plays. Null while it does not, or when the server did not say. */
    internal fun film(): FilmView? {
        val session = live?.takeIf { accepts(it.id) && !remoteSelected } ?: return null
        (_state.value as? PlaybackPlayerState.Ready)?.prepared?.film ?: return null
        val player = session.player ?: return null
        val view = session.film?.view(player.pictureSize, player.connectionSpeed, player.soundtrack) ?: return null
        return if (sharedPlayback()) view.copy(sources = emptyList()) else view
    }

    /** A party can begin and end around a film that is on the screen already. */
    private fun watchTogether(session: Live, together: Boolean) {
        if (session.together == together || !accepts(session.id)) return
        session.together = together
        session.controller.watchTogether(together)
    }

    /** The viewer chose how much of the film to get. */
    internal fun chooseQuality(quality: FilmQuality) {
        val session = live?.takeIf { accepts(it.id) && !remoteSelected && !transferSuspended } ?: return
        session.controller.choose(quality) { said -> refused(session, said ?: "This quality is not available right now.") }
    }

    /** The viewer picked one of the files that can play the title. It can be another cut, so nobody else may watch along. */
    internal fun pickSource(file: String) {
        val session = live?.takeIf { accepts(it.id) && !remoteSelected && !transferSuspended && !sharedPlayback() } ?: return
        session.controller.pick(file) { said -> tell(session, said ?: "This source is not available right now.") }
    }

    /** The film goes on without what the viewer chose. */
    private fun refused(session: Live, problem: String) {
        session.player?.restoreSubtitles()
        tell(session, problem)
    }

    private fun tell(session: Live, problem: String) {
        _controlProblem.value = problem
        session.scope.launch { delay(6_000); _controlProblem.compareAndSet(problem, null) }
    }

    private fun accepts(id: Long): Boolean = live?.let { it.id == id && it.dependencies.isCurrent() } == true
    private fun report(session: Live) {
        if ((session.context as? ChannelExecutionContext)?.interruptedEnd != null) return
        if (accepts(session.id) && !transferSuspended && !audioDecoderRecoveryPending && !session.terminalReported &&
            (session.player?.durationMs ?: 0) > 0 && session.canReportPosition()) {
            session.player?.let { session.controller.reportProgress(it.positionMs, it.durationMs) }
        }
    }
    fun retry(id: Long) {
        if (!transferSuspended && !nativeObservationPending && !audioDecoderRecoveryPending && readiness.isCompleted && accepts(id)) live?.controller?.retry()
    }
    fun attach(id: Long): Long? {
        if (!accepts(id)) return null
        return (++attachmentSequence).also { currentAttachment = it }
    }
    fun detach(token: Long) {
        if (currentAttachment == token) currentAttachment = null
    }
    internal fun attached(token: Long) = !transferSuspended && currentAttachment == token && live?.dependencies?.isCurrent() == true

    internal fun retainsChannelExecution(expected: ChannelExecutionContext): Boolean =
        live?.let { it.context === expected && it.scope.isActive } == true

    internal fun retireChannelExecution(expected: ChannelExecutionContext): Boolean {
        val session = live?.takeIf { it.context === expected } ?: return false
        finish(session.id, authorized = false, priorityStop = true)
        return true
    }

    internal fun channelMoved(expected: ChannelExecutionContext, launch: Long, message: String) {
        if (live?.id != launch || live?.context !== expected) return
        retireChannelPicture(message, retryable = false)
    }
    internal fun channelNeedsAttention(message: String) = retireChannelPicture(message, retryable = true)
    private fun retireChannelPicture(message: String, retryable: Boolean) {
        val session = live?.takeIf { it.context is ChannelExecutionContext } ?: return
        if (state.value is PlaybackPlayerState.Error && session.player == null) return
        session.controller.close(); session.scope.cancel()
        session.player?.release(); session.player = null
        onLocalPlayerChanged(null); rotateNativeOwnership()
        _controlProblem.value = message
        _state.value = PlaybackPlayerState.Error(PlaybackFailure(PlaybackFailureKind.Unavailable, message, userRetryable = retryable))
        onPlaybackChanged()
    }

    fun stopImmediately() {
        transferSuspended = false
        finish(authorized = true, priorityStop = true)
    }
    fun finish(id: Long = launchId, authorized: Boolean = true, priorityStop: Boolean = false,
        reason: PlaybackEndReason = if (authorized) PlaybackEndReason.UserClosed else PlaybackEndReason.AuthorityLost,
        keepPlace: Boolean = false, flushChannel: Boolean = true,
        /** The title is over. A viewer who sees the pause after it keeps the visit until they leave. */
        rest: Boolean = false) {
        if (!priorityStop && authorized && id == launchId) onOrdinarySourceSelection()
        val session = live?.takeIf { it.id == id }
        if (session == null) {
            if (id == launchId && live == null && reason != PlaybackEndReason.Replaced && !keepPlace && presentationVisit != null) {
                cut.clear()
                if (authorized && !cleared) beforeLocalMutation()
                presentationTransition = null
                presentationVisit = null
                pauseOnPrepare = null
                _updates.value++
            }
            if (!keepPlace && id == launchId && live == null && retainedPausedRoute != null) {
                retainedPausedRoute = null; activeRoute = null; onPlaceChanged(null, 0, true, reason)
                _state.value = PlaybackPlayerState.Idle; _feedback.value = PlaybackFeedback(); _updates.value++
                onPlaybackChanged()
                PlaybackDiagnosticLog.info("PlaybackSession", "session_end reason=${reason.code} retained=true")
            }
            if (live == null) allocated?.let { empty ->
                allocated = null; rotateNativeOwnership(); _updates.value++
                onLocalPlayerChanged(null); empty.release(); onPlaybackChanged()
            }
            return
        }
        val transition = presentationTransition?.takeIf { it.outgoing === session.context && it.current() }
        val rests = rest && cut.outlives(session.id)
        val preserveVisit = keepPlace || rests || reason == PlaybackEndReason.Replaced || (!authorized && reason == PlaybackEndReason.AuthorityLost && transition != null)
        if (!preserveVisit) { presentationTransition = null; presentationVisit = null; pauseOnPrepare = null }
        PlaybackDiagnosticLog.info("PlaybackSession", "session_end reason=${reason.code} launch=${session.id} positionMs=${session.player?.positionMs ?: 0}")
        if (keepPlace) savePlace(session) else { retainedPausedRoute = null; onPlaceChanged(null, 0, true, reason) }
        if (authorized && !cleared) beforeLocalMutation()
        replayPending = null; _controlProblem.value = null; awaitServer(false); _runs.value = false
        transferSuspended = false // A positively released source no longer reserves the following idle output.
        live = null // Revoke every callback before cancelling or releasing.
        audioRecoveryOwner = null
        audioDecoderRecoveryPending = false
        rotateNativeOwnership()
        if (preserveVisit) transition?.releasedGeneration = nativeGeneration
        currentAttachment = null
        activeRoute = if (keepPlace) retainedPausedRoute else null
        _engine.value = null
        returnSurface = null
        _state.value = if (keepPlace) PlaybackPlayerState.Loading("Restoring paused playback…") else PlaybackPlayerState.Idle
        _feedback.value = PlaybackFeedback()
        val position = session.player?.positionMs ?: 0
        val duration = session.player?.durationMs ?: 0
        val reportPosition = session.canReportPosition()
        session.controller.close()
        session.scope.cancel()
        onLocalPlayerChanged(null)
        session.player?.release()
        onPlaybackChanged()
        if (authorized && !transferSuspended && (session.context is ChannelExecutionContext && flushChannel ||
                session.context !is ChannelExecutionContext && reportPosition && !session.terminalReported &&
                    duration > 0 && session.dependencies.isCurrent())) {
            session.terminalReported = true
            session.dependencies.flush(position, duration)
        }
        cut.finished(session.id, outlived = rests, replaced = reason == PlaybackEndReason.Replaced, kept = keepPlace)
        // Only now nothing is left that needs the service.
        if (rests) onPlaybackChanged()
    }

    fun currentEngineSnapshot(): PlaybackEngineSnapshot? = engine.value?.takeIf { accepts(it.launchId) }

    /** Caller must hold the full authorized receiver fence; runtime additionally checks its engine generation. */
    fun acceptsExecution(id: Long, expectedContext: PlaybackContext): Boolean =
        !transferSuspended && !nativeObservationPending && !audioDecoderRecoveryPending && accepts(id) && (live?.terminalReported == false || context is ChannelExecutionContext) && context == expectedContext && state.value is PlaybackPlayerState.Ready

    /** Native events dismiss recoverable text as promptly as the native spinner. */
    private fun clearRecoveredInterruption(player: SessionPlayer) {
        if (_feedback.value.kind !in setOf(PlaybackFeedbackKind.Buffering, PlaybackFeedbackKind.ConnectionProblem)) return
        val native = player.media3 ?: return
        if (!native.playWhenReady || native.isPlaying || native.playbackState != Player.STATE_BUFFERING) {
            _feedback.value = PlaybackFeedback()
            feedbackMemory = feedbackMemory.copy(bufferingSinceMs = null, spinnerSinceMs = null, connectionSinceMs = null,
                readsExpectedSinceMs = null, autoRecovered = false, lastByteAtRecoveryMs = null)
        }
    }

    /** The film was interrupted and goes on by itself. A channel's own rules ask for a picture first. */
    private fun reconnects(session: Live) = state.value is PlaybackPlayerState.Loading && session.preparation >= 0 && accepts(session.id) &&
        session.context !is ChannelExecutionContext && !nativeObservationPending && !audioDecoderRecoveryPending && !transferSuspended

    /** This has ended, and the next episode follows by itself as soon as the server answers. */
    private fun followed(session: Live) = session.nativeEnd != null && session.terminalReported && accepts(session.id) &&
        session.context != null && session.context !is ChannelExecutionContext && !remoteSelected && !sharedPlayback() &&
        partyEndedLaunch != session.id && activeRoute?.let { queueBinding?.run { asked != null || runsOn(it) } } == true &&
        cut.mayFollow(session.id)

    /** A pause between two episodes. What has ended goes, as after any other end, and the next one waits until somebody asks for it. */
    private fun holdNext(session: Live) {
        val route = activeRoute ?: return
        cut.stay()
        queueBinding?.returnTarget()?.takeIf { !cut.outlives(session.id) }?.let { requestQueueReturn(route, it) }
        finish(session.id, priorityStop = true, rest = true)
    }

    private fun screenControls(session: Live, actual: Player): Player {
        val epoch = session.sourceEpoch
        fun currentSource() = live === session && session.sourceEpoch == epoch && session.player?.media3 === actual
        fun ready() = currentSource() && accepts(session.id) && !nativeObservationPending && !audioDecoderRecoveryPending && state.value is PlaybackPlayerState.Ready &&
            (!session.terminalReported || session.context is ChannelExecutionContext || session.dependencies.preparationSource == null)
        return FencedPlaybackPlayer(actual, ::ready, canPause = { ready() || currentSource() && (reconnects(session) || followed(session)) },
            dispatch = { control ->
                val screen = storyScreen
                var onApplied: (() -> Unit)? = null
                dispatchControl(control, stillCurrent = {
                    currentSource() && (control == PlaybackControl.Previous || control == PlaybackControl.Next ||
                        control is PlaybackControl.QueueJump || accepts(session.id))
                }, beforeEffect = {
                    if (screen === storyScreen) onApplied = screen?.beforeScreenInput(control)
                }, completed = { result ->
                    if (result == PlaybackControlResult.Applied && currentSource() && screen === storyScreen) onApplied?.invoke()
                })
            }, replay = { if (currentSource()) requestReplay(session.id, actual) else false },
            channelControls = ::screenChannelControls,
            queueEnabled = { screenChannelControls()?.allows(it) ?: (queueBinding?.canSubmit(it) == true) },
            queueCurrent = { currentSource() && queueStartCurrent(session) })
    }

    /** Rebind acknowledged channel authority without touching the prepared native item or buffer. */
    internal fun adoptRetainedChannelSource(old: ChannelExecutionContext, next: ChannelExecutionContext,
        expectedPlayer: Player, current: () -> Boolean, updateReporter: () -> Unit): Boolean {
        check(android.os.Looper.myLooper() == android.os.Looper.getMainLooper())
        val session = live ?: return false
        if (!current() || cleared || remoteSelected || session.context !== old || session.player?.media3 !== expectedPlayer ||
            session.terminalReported || transferSuspended || nativeObservationPending || audioDecoderRecoveryPending ||
            state.value !is PlaybackPlayerState.Ready || expectedPlayer.playbackState != Player.STATE_READY || expectedPlayer.playWhenReady ||
            !expectedPlayer.isCommandAvailable(Player.COMMAND_PLAY_PAUSE)) return false
        updateReporter()
        session.context = next
        // Source authority changed; retain the measured native sample without pretending
        // that a new preparation/output observation occurred.
        _engine.value = _engine.value?.copy(context = next)
        session.sourceEpoch++
        session.screenPlayer = screenControls(session, expectedPlayer)
        controlGeneration++
        _feedback.value = PlaybackFeedback()
        _controlProblem.value = null
        _updates.value++
        onLocalPlayerChanged(expectedPlayer)
        expectedPlayer.playWhenReady = true
        onPlaybackChanged()
        return true
    }

    /** A canonical source context/readiness update is factual, with no human intent or native event synthesized. */
    internal fun refreshReceiverContext(id: Long, expectedContext: PlaybackContext) {
        if (!cleared && live?.id == id && context === expectedContext && player != null) _updates.value++
    }

    /** Actual local intent fence before effect. This counter is not a guessed C1 epoch/local_sequence. */
    fun beforeLocalMutation() {
        check(localMutationSequence < Long.MAX_VALUE)
        localMutationSequence++
        onLocalMutation(nativeGeneration, localMutationSequence)
    }

    /** The active live-link adapter owns transfer coordination; local controls never join a retired receiver journal. */
    suspend fun resolveSourceChange(): Boolean = !cleared

    /** An ended service viewing cannot be revived by a native seek: Replay needs its own fresh Begin. */
    internal fun requestReplay(id: Long = launchId, expectedPlayer: Player? = player): Boolean {
        if (activeRoute?.channelOccurrence != null) return false
        val session = live?.takeIf { it.id == id && it.player?.media3 === expectedPlayer } ?: return false
        val actual = expectedPlayer ?: return false
        val request = session.dependencies.replay ?: return false
        val generation = nativeGeneration
        val intent = localMutationSequence
        val controls = controlGeneration
        fun current() = accepts(id) && live === session && player === actual && actual.playbackState == Player.STATE_ENDED &&
            generation == nativeGeneration && intent == localMutationSequence && controls == controlGeneration &&
            !nativeObservationPending && !audioDecoderRecoveryPending && !transferSuspended
        if (!current()) return false
        // One button for both means this as well. The next episode plays as soon as it can.
        if (followed(session)) return true
        if (replayPending != null) return true // Media3 Play first requests default seek, then Play.
        val token = Any(); replayPending = token; _controlProblem.value = null
        val admitted = request(::current) { problem ->
            if (replayPending === token) { replayPending = null; if (current()) _controlProblem.value = problem }
        }
        if (!admitted && replayPending === token) {
            replayPending = null
            if (current()) _controlProblem.value = "Replay could not start. Press Play again to check the original request."
        }
        return admitted
    }

    private fun queueStartCurrent(session: Live): Boolean = live === session && session.dependencies.queueStartCurrent() &&
        !nativeObservationPending && !audioDecoderRecoveryPending && !transferSuspended && state.value is PlaybackPlayerState.Ready

    /** All ordinary input adapters enter the same generation-bound runtime admission. */
    fun dispatchControl(control: PlaybackControl, expectedGeneration: Long = nativeGeneration,
        origin: PlaybackInputOrigin = PlaybackInputOrigin.Local, stillCurrent: () -> Boolean = { true }, completed: (PlaybackControlResult) -> Unit = {},
        beforeEffect: () -> Unit = {}): Boolean {
        if (origin == PlaybackInputOrigin.Local && screenChannelControls()?.allows(control) == false) {
            completed(PlaybackControlResult.Rejected)
            return false
        }
        if (control == PlaybackControl.Previous || control == PlaybackControl.Next || control is PlaybackControl.QueueJump) {
            val original = live ?: run { completed(PlaybackControlResult.Rejected); return false }
            val mutation = localMutationSequence
            // While this waits for a server that is away, what plays may stop for it as well and load again, or end.
            val current = { localMutationSequence == mutation && live === original && original.dependencies.queueStartCurrent() &&
                cut.mayFollow(original.id) && stillCurrent() }
            if (nativeGeneration != expectedGeneration || !queueStartCurrent(original) || !current()) {
                completed(PlaybackControlResult.Rejected)
                return false
            }
            if (origin == PlaybackInputOrigin.Local) {
                partyControl?.invoke(control)?.let { accepted ->
                    completed(if (accepted) PlaybackControlResult.Applied else PlaybackControlResult.Rejected)
                    return accepted
                }
            }
            return queueBinding?.submit(control, current, completed) ?: run { completed(PlaybackControlResult.Rejected); false }
        }
        val captured = player
        val capturedSession = live
        // A retained EOF lease permits ownership settlement/queue continuation,
        // never a native replay of an already closed identified ordinary viewing.
        // Replay must enter its fresh Begin; volume remains independent.
        if (capturedSession?.terminalReported == true && capturedSession.context != null &&
            capturedSession.context !is ChannelExecutionContext && control !is PlaybackControl.Volume && control !is PlaybackControl.Muted) {
            val next = origin == PlaybackInputOrigin.Local && control is PlaybackControl.SetPlaying &&
                nativeGeneration == expectedGeneration && stillCurrent() && followed(capturedSession)
            if (next && control == PlaybackControl.SetPlaying(false)) holdNext(capturedSession)
            completed(if (next) PlaybackControlResult.Applied else PlaybackControlResult.Rejected)
            return next
        }
        val channel = context as? ChannelExecutionContext
        if (channel != null && control is PlaybackControl.SetPlaying) {
            fun admitted() = !cleared && !remoteSelected && captured != null && player === captured && live === capturedSession &&
                nativeGeneration == expectedGeneration && stillCurrent() && context === channel &&
                capturedSession != null && acceptsExecution(capturedSession.id, channel) && control.supportedBy(captured)
            if (!admitted()) { completed(PlaybackControlResult.Rejected); return false }
            val handler = channelControl ?: run { completed(PlaybackControlResult.Rejected); return false }
            beforeEffect()
            if (!admitted()) { completed(PlaybackControlResult.Rejected); return false }
            if (origin == PlaybackInputOrigin.Local) beforeLocalMutation()
            return handler(control, channel, origin, ::admitted, completed)
        }
        if (captured == null || !control.supportedBy(captured)) { completed(PlaybackControlResult.Rejected); return false }
        var delivered = false
        val admitted = dispatchOrdinary(expectedGeneration, control.changesSource,
            stillCurrent = { player === captured && stillCurrent() },
            completed = { admitted -> if (!admitted && !delivered) completed(PlaybackControlResult.Rejected) }) {
            beforeEffect()
            if (player !== captured || nativeGeneration != expectedGeneration || nativeObservationPending || audioDecoderRecoveryPending || !stillCurrent()) {
                completed(PlaybackControlResult.Rejected)
                return@dispatchOrdinary
            }
            delivered = true
            if (origin == PlaybackInputOrigin.Local) {
                beforeLocalMutation()
                val party = partyControl?.invoke(control)
                if (party != null) {
                    delivered = party
                    completed(if (party) PlaybackControlResult.Applied else PlaybackControlResult.Rejected)
                    return@dispatchOrdinary
                }
            }
            val outcome = try {
                control.applyTo(captured, ::setVolume, ::setMuted)
                if(control !is PlaybackControl.Volume && control !is PlaybackControl.Muted) onOrdinaryDiscontinuity()
                PlaybackControlResult.Applied
            } catch (_: Exception) { PlaybackControlResult.EffectUnknown }
            completed(outcome)
        }
        return admitted && delivered
    }

    /** Already-authorized lifecycle transitions use the same setters without joining their own handoff. */
    internal fun applyAuthorizedControl(control: PlaybackControl, generation: Long, current: () -> Boolean): Boolean {
        check(android.os.Looper.myLooper() == android.os.Looper.getMainLooper())
        val actual = player ?: return false
        if (cleared || nativeGeneration != generation || !current() || !control.supportedBy(actual)) return false
        control.applyTo(actual, ::setVolume, ::setMuted)
        return true
    }

    /** Main-looper admission is shared by screen, notification and live inputs.
     * Source replacement retains its separate ownership invalidation. */
    fun dispatchOrdinary(expectedGeneration: Long? = null, changesSource: Boolean = true,
        stillCurrent: () -> Boolean = { true }, completed: (Boolean) -> Unit = {}, effect: () -> Unit): Boolean {
        check(android.os.Looper.myLooper() == android.os.Looper.getMainLooper())
        val accepted = !cleared && stillCurrent() && (expectedGeneration == null || expectedGeneration == nativeGeneration) &&
            !nativeObservationPending && !audioDecoderRecoveryPending && live?.dependencies?.isCurrent() == true && player != null
        if (!accepted) { completed(false); return false }
        effect(); completed(true); return true
    }

    private fun rotateNativeOwnership() {
        check(nativeGeneration < Long.MAX_VALUE)
        nativeGeneration++
        storySourcePin = StorySourcePin()
        observation = null
        sessionPlayback = null
        receiverActualPositions.retained(nativeGeneration)
    }

    internal fun retainSessionPlayback(received: ReceivedSessionPlayback) {
        val actual = received.projection.observation
        sessionPlayback = received.takeIf { !cleared && actual.fence.localGeneration == nativeGeneration &&
            actual.context == context?.toReceiverWireContext() }
    }

    /** Freeze public setters while a receiver queue event/query is being paired to its original scope. */
    fun beginNativeObservation(id: Long, expectedContext: PlaybackContext): Long? {
        if (nativeObservationPending || !acceptsExecution(id, expectedContext)) return null
        return (++observationSequence).also { observation = NativeObservation(it, nativeGeneration); _updates.value++; onPlaybackChanged() }
    }
    /** Read-only final source sample after actual END; terminal reporting never reopens control admission. */
    fun beginEndedObservation(id: Long, expectedContext: PlaybackContext): Long? {
        if (nativeObservationPending || audioDecoderRecoveryPending || transferSuspended || !accepts(id) || context != expectedContext ||
            player?.playbackState != Player.STATE_ENDED) return null
        return (++observationSequence).also { observation = NativeObservation(it, nativeGeneration); _updates.value++; onPlaybackChanged() }
    }
    fun endNativeObservation(token: Long) {
        if (observation?.token != token) return
        observation = null
        _updates.value++
        onPlaybackChanged()
    }

    fun setVolume(volume: Float) {
        val actual = player ?: return
        volumeBeforeMute = volume
        deviceVolumeKnown = true
        muted = false // Explicit level selection restores audible player control.
        actual.volume = volume * outputGain
    }

    fun setMuted(value: Boolean) {
        val actual = player ?: return
        if (muted == value) return
        if (value && outputGain > 0f) volumeBeforeMute = actual.volume / outputGain
        deviceVolumeKnown = true
        muted = value
        actual.volume = userLevel() * outputGain
    }

    /** Remote acquisition gain in [0, 1]; the user's level and mute are unchanged. */
    fun setOutputGain(gain: Float) {
        val actual = player ?: return
        if (!deviceVolumeKnown) { volumeBeforeMute = actual.volume; deviceVolumeKnown = true }
        outputGain = gain.coerceIn(0f, 1f)
        actual.volume = userLevel() * outputGain
    }

    /** Keeps the film in step with a screen beside this one. Its speed stays what it is for everybody who asks. */
    fun setPace(ppm: Int) { live?.player?.pace(ppm) }

    /** The user's volume for reporting, independent of acquisition gain. */
    fun reportedVolume(fallback: Float): Float = if (deviceVolumeKnown) userLevel() else fallback

    /** Retained native delivery, fenced to the still-installed ordinary output. */
    internal fun retainedNativeEnd(id: Long, generation: Long): NativePlaybackEnd? {
        val session = live?.takeIf { it.id == id && accepts(id) && it.context !is ChannelExecutionContext } ?: return null
        return session.nativeEnd?.takeIf { it.launch == launchId && it.generation == generation && generation == nativeGeneration && it.route == activeRoute }
    }

    /** The native terminal segment, independent of volume/mute input counters. */
    internal fun channelNativeEnd(expected: ChannelExecutionContext): NativePlaybackEnd? {
        val session = live?.takeIf { it.context === expected && it.terminalReported } ?: return null
        return session.nativeEnd?.takeIf { session.id == launchId && it.launch == launchId &&
            it.generation == nativeGeneration && it.route == activeRoute }
    }

    /** Activity/replay consumes this exact terminal object even when owner/generation stays equal. */
    internal fun retainsChannelEnd(expected: ChannelExecutionContext, end: NativePlaybackEnd): Boolean =
        channelNativeEnd(expected) === end

    /** Retire the actual ended channel picture without writing Exit or touching its command journal. */
    internal fun finishEndedChannel(expected: ChannelExecutionContext, end: NativePlaybackEnd): Boolean {
        if (!retainsChannelEnd(expected, end)) return false
        finish(end.launch, authorized = false, priorityStop = true, flushChannel = false)
        return true
    }

    /** Only a positively accepted promotion/authority return may consume this. */
    internal fun resumeRetainedNativeEnd(id: Long, generation: Long): Boolean {
        val end = retainedNativeEnd(id, generation) ?: return false
        val session = live ?: return false
        if (audioDecoderRecoveryPending) return false
        transferSuspended = false
        if (!session.terminalReported) {
            session.terminalReported = true
            session.dependencies.ended(end.positionMs, end.durationMs)
            return true
        }
        return session.dependencies.resumeEnded()
    }

    /** Native source primitive only: no transfer capability is advertised without the server's two-grant hook. */
    fun quiesceForTransfer(id: Long, expectedContext: PlaybackContext): Boolean {
        if (!acceptsExecution(id, expectedContext)) return false
        val actual = player ?: return false
        if (!actual.isCommandAvailable(Player.COMMAND_PLAY_PAUSE)) return false
        transferAfterEvent = eventSequence
        transferSuspended = true // Suppress pause/end progress before touching the engine.
        if (!applyAuthorizedControl(PlaybackControl.SetPlaying(false), nativeGeneration) { accepts(id) && context == expectedContext }) {
            transferSuspended = false
            return false
        }
        onPlaybackChanged()
        return true
    }

    fun retireTransferred(id: Long, expectedContext: PlaybackContext): Boolean {
        val actual = player ?: return false
        val witness = engine.value ?: return false
        if (!transferSuspended || !accepts(id) || context != expectedContext || actual.isPlaying || actual.playWhenReady ||
            witness.eventSequence <= transferAfterEvent || witness.playing || witness.playWhenReady) return false
        transferSuspended = false // The original owner was positively retired; do not quarantine the following idle output.
        finish(id, authorized = false) // Completion/continuation remains with the authoritative handoff transaction.
        return true
    }

    fun bindCompanion(
        controller: com.ferrex.android.core.companion.CompanionController,
        nowMillis: () -> Long,
        isLocalDestination: (com.ferrex.android.core.companion.ReceiverKey) -> Boolean,
    ) {
        check(!cleared)
        check(companionOwner == null || companionOwner === controller) { "Companion controller already belongs to this process host" }
        companionOwner = controller
        companionConfiguration = { CompanionSessionBridge(this, controller, ownerScope, nowMillis, isLocalDestination) }
        if (companion == null) companion = companionConfiguration?.invoke()
    }

    fun requestRemote(
        command: com.ferrex.android.core.companion.CompanionCommand,
        expectedControlGeneration: Long,
    ): com.google.common.util.concurrent.ListenableFuture<*> = companion?.request(command, expectedControlGeneration)
        ?: com.google.common.util.concurrent.Futures.immediateFailedFuture<Unit>(IllegalStateException("Companion controller unavailable"))

    fun captureRemoteNext(expectedControlGeneration: Long): com.ferrex.android.core.companion.CompanionDisplayedCommand? =
        if (remoteControlSelected && notificationControlsCurrent) companion?.captureNext(expectedControlGeneration) else null

    internal fun refreshRemotePresentation() { if (!cleared && remoteControlSelected) onPlaybackChanged() }

    fun requestRemote(displayed: com.ferrex.android.core.companion.CompanionDisplayedCommand, expectedControlGeneration: Long):
        com.google.common.util.concurrent.ListenableFuture<*> = companion?.request(displayed, expectedControlGeneration)
        ?: com.google.common.util.concurrent.Futures.immediateFailedFuture<Unit>(IllegalStateException("Companion controller unavailable"))

    /** Switching a control target neither starts nor stops the local engine. */
    fun selectRemote(binding: RemotePlaybackBinding): Boolean {
        if (cleared || !binding.isCurrent() || !requestService()) return false
        cut.abandon()
        val old = remote
        remoteMonitor?.cancel()
        remoteSelected = true
        remote = binding
        controlGeneration += 1
        onLocalPlayerChanged(player)
        old?.takeIf { it !== binding }?.close()
        remoteMonitor = ownerScope.launch {
            binding.changes.collectLatest {
                while (remote === binding) {
                    if (!binding.isCurrent()) {
                        remote = null
                        controlGeneration += 1
                        onLocalPlayerChanged(player) // Keep remote selection fenced; do not retarget old controls to local.
                        binding.close()
                        break
                    }
                    delay(binding.expiresInMillis().coerceAtLeast(1))
                }
            }
        }
        onPlaybackChanged()
        return true
    }

    fun selectLocal() {
        remoteMonitor?.cancel()
        remoteMonitor = null
        val old = remote
        remote = null
        remoteSelected = false
        controlGeneration += 1
        onLocalPlayerChanged(player)
        old?.close()
        onPlaybackChanged()
    }

    fun serviceAttached() {
        readiness.complete(Unit)
        if (companion == null) companion = companionConfiguration?.invoke()
    }
    private fun releaseNativeToPlace(reason: PlaybackEndReason) {
        live?.let { session ->
            if (session.context !is ChannelExecutionContext) {
                savePlace(session)
                retainedPausedRoute = activeRoute
            }
            finish(authorized = false, reason = reason, keepPlace = retainedPausedRoute != null)
        }
    }

    internal fun releasePausedResources() = releaseNativeToPlace(PlaybackEndReason.PausedResourceRelease)

    fun serviceDetached() {
        companion?.close()
        companion = null
        releaseNativeToPlace(PlaybackEndReason.ServiceDestroyed)
        selectLocal()
        readiness = CompletableDeferred()
        onLocalPlayerChanged = {}
        onPlaybackChanged = {}
    }
    fun close() {
        companion?.close()
        companion = null
        companionConfiguration = null
        companionOwner = null
        cleared = true
        finish(reason = PlaybackEndReason.ProcessGraphClosed)
        selectLocal()
        ownerScope.cancel()
    }
}
