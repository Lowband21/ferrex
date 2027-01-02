package com.ferrex.android.core.playback

import com.ferrex.android.core.api.ApiResult
import com.ferrex.android.core.api.mapSuccess
import com.ferrex.android.core.channels.*
import kotlinx.serialization.decodeFromString
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.CoroutineStart
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.Job
import kotlinx.coroutines.launch
import kotlinx.coroutines.async
import kotlinx.coroutines.withTimeoutOrNull
import kotlinx.coroutines.yield
import kotlinx.coroutines.flow.Flow
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.combine
import kotlinx.coroutines.flow.collect
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.flow.map
import kotlinx.coroutines.flow.onStart
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock

/**
 * Foundation constructs this once and shares controller with every channel surface. The released
 * controller remains the only command/journal/revision owner. This class only routes engine events.
 */
internal class ChannelRuntimeControllerBinding(
    private val host: PlaybackSessionHost,
    transport: ChannelTransport,
    pendingStore: ChannelPendingStore,
    private val scope: CoroutineScope,
    private val authorityCurrent: (ChannelBinding) -> Boolean,
    authorityChanges: Flow<*>,
    private val routeResolver: (ChannelPlaybackContext) -> PlaybackRouteContract?,
    streamPreparation: suspend (ChannelPlaybackContext, PlaybackRouteContract, Long?) -> ApiResult<PreparedPlayback>,
    acknowledged: (ChannelBinding, ChannelMutation, ChannelMutationValue) -> Unit,
    private val launchRejected: (ChannelPlaybackContext) -> Unit,
    now: () -> Long = System::currentTimeMillis,
    private val prepareRoute: suspend (ChannelPlaybackContext) -> Boolean = { false },
) : ChannelRuntimeFeaturePort, ChannelRemotePlaybackPort {
    private val admissions = Mutex()
    private var waiting = 0
    /** An item is over, and the server cannot hear of it before it has answered something else. */
    private val endWaits = MutableStateFlow(false)
    /** What had asked for silence when somebody last wanted another item to play. */
    private var hushesBefore = 0L
    private var admitting: ChannelPlaybackContext? = null
    private lateinit var adapter: ChannelPlaybackExecutionAdapter
    private data class RefusedLaunch(val context: ChannelPlaybackContext, val launchId: Long,
        val previousContext: PlaybackContext?, val previousRoute: PlaybackRouteContract?)
    private val refusedChanges = MutableStateFlow(0L)
    private var refusedLaunch: RefusedLaunch? = null
        set(value) { if (field != value) { field = value; refusedChanges.value++ } }
    private var launchPreparationAttempt = 0L
    private var launchPreparation: Job? = null
    private var lastAcknowledgedModeCommand: Pair<String, ChannelCommandResponse>? = null
    private class RetainedResumeIntent(val commandId: String, val capture: ChannelPlaybackExecutionAdapter.RetainedResume,
        val continuationCurrent: () -> Boolean) { var publishing = false; var adopted = false }
    private var retainedResumeIntent: RetainedResumeIntent? = null
    private var visitTransition: PlaybackSessionHost.PresentationTransition? = null
    private fun retainedResumeCurrent(intent: RetainedResumeIntent): Boolean = intent.capture.current() &&
        authorityCurrent(intent.capture.source.binding) && controller.admittedState().binding == intent.capture.source.binding &&
        intent.continuationCurrent()
    // Back can be queued behind End, including a failed next item without a
    // directive. Only the exact acknowledgement from this source may extend
    // that close to its successor. A fresh read alone can never do so.
    private data class ItemHandoff(val source: ChannelDirective, val mode: ChannelMode, val revision: Long, val launch: Long)
    private var acknowledgedHandoff: ItemHandoff? = null
    private fun ChannelPlaybackContext.sourceTicket(): ChannelDirective = when (this) {
        is ChannelPlaybackContext.Finite -> ChannelDirective.Finite(ticket)
        is ChannelPlaybackContext.Personal -> ChannelDirective.Personal(ticket)
    }
    private fun itemSource(mutation: ChannelMutation): ChannelDirective? {
        if (mutation.commandKind !in setOf("complete_item", "advance", "next_item", "previous_item", "skip_turn")) return null
        return when (mutation.kind) {
            ChannelMutationKind.FiniteCommand -> when (val command = channelRequestJson.decodeFromString<FiniteCommandRequest>(mutation.body).command) {
                is FiniteCommand.Advance -> ChannelDirective.Finite(command.ticket)
                is FiniteCommand.NextItem -> ChannelDirective.Finite(command.ticket)
                is FiniteCommand.PreviousItem -> ChannelDirective.Finite(command.ticket)
                else -> null
            }
            ChannelMutationKind.PersonalCommand -> when (val command = channelRequestJson.decodeFromString<PersonalCommandRequest>(mutation.body).command) {
                is PersonalCommand.CompleteItem -> ChannelDirective.Personal(command.ticket)
                is PersonalCommand.NextItem -> ChannelDirective.Personal(command.ticket)
                is PersonalCommand.PreviousItem -> ChannelDirective.Personal(command.ticket)
                is PersonalCommand.SkipTurn -> ChannelDirective.Personal(command.ticket)
                else -> null
            }
            else -> null
        }
    }

    private fun pinRetainedResumePublication(binding: ChannelBinding, mutation: ChannelMutation, response: ChannelCommandResponse) {
        acknowledgedHandoff = null
        val revision = response.session?.revision ?: return
        val source = itemSource(mutation)
        if (source != null) acknowledgedHandoff = ItemHandoff(source, response.mode, revision, host.launchId)
        if (response.receipt?.directive_current == false) return
        val next = when (val directive = response.directive) {
            is ChannelDirective.Finite -> ChannelPlaybackContext.Finite(binding, response.mode.revision, revision, directive.ticket)
            is ChannelDirective.Personal -> ChannelPlaybackContext.Personal(binding, response.mode.revision, revision, directive.ticket)
            null -> return
        }
        val intent = retainedResumeIntent?.takeIf { it.commandId == mutation.operationId }
        if (intent != null) {
            if (retainedResumeCurrent(intent) && binding == intent.capture.source.binding && response.mode.device_id == binding.deviceId &&
                adapter.sameRetainedItem(intent.capture.source, next)) intent.publishing = true
            return
        }
        // Keep the logical UI visit across acknowledged automatic item preparation. This does
        // not keep the outgoing executable ticket current or prevent normal native retirement.
        val outgoing = host.context as? ChannelExecutionContext ?: return
        if (source == null || outgoing.channel.binding != binding || outgoing.channel.sourceTicket() != source ||
            !adapter.ownsPlayback(outgoing.channel)) return
        visitTransition = host.beginPresentationTransition(mutation.operationId, outgoing, next) {
            authorityCurrent(binding) && controller.admittedState().binding == binding && controller.remotePlaybackAllowed(mutation.operationId)
        }
    }

    val controller: ChannelController = ChannelController(transport, pendingStore, scope, authorityCurrent,
        effects = object : ChannelEffects {
            override fun onPlayback(context: ChannelPlaybackContext) {
                launchLocally(context)
            }
            override fun onPlaybackWithState(context: ChannelPlaybackContext, startPaused: Boolean, remoteOrigin: Boolean, commandId: String?) {
                val operation = commandId?.let(remoteOperations::get)
                val retained = retainedResumeIntent?.takeIf { it.commandId == commandId }
                if (retained != null) {
                    val adoption = runCatching { retained.publishing && !startPaused && retainedResumeCurrent(retained) &&
                        adapter.adoptRetainedResume(retained.capture, context) }
                    if (adoption.getOrDefault(false)) {
                        retained.adopted = true
                        operation?.nativeExecution = host.context as? ChannelExecutionContext
                    } else {
                        // The reporter/source may already have adopted the ACK before a native
                        // setter/callback throws. Retire only that exact player, then report the
                        // acknowledged NEW ticket as failed; never replay the accepted command.
                        if (adoption.isFailure && host.player === retained.capture.player &&
                            (host.context === retained.capture.execution || (host.context as? ChannelExecutionContext)?.channel == context)) {
                            runCatching { host.channelNeedsAttention("Playback could not resume. Retry or exit this channel.") }
                        }
                        refusedLaunch = RefusedLaunch(context, host.launchId, host.context, host.activeRoute)
                        runCatching { launchRejected(context) }
                        reportLoadFailed(context)
                    }
                    return
                }
                val transition = visitTransition?.takeIf { it.operationId == commandId }
                operation?.metadataPending = true
                launchLocally(context, startPaused, if (remoteOrigin) PlaybackInputOrigin.Receiver else PlaybackInputOrigin.Local,
                    allowed = { (transition?.current?.invoke() != false) &&
                        (!remoteOrigin || commandId != null && (operation?.let { !it.cancelled } ?: controller.remotePlaybackAllowed(commandId))) },
                    finished = {
                        operation?.metadataPending = false
                        transition?.let(host::completePresentationTransition)
                        if (visitTransition === transition) visitTransition = null
                    },
                    onNativeAttempt = { operation?.nativeExecution = it }, transition = transition, trackPreferences = operation?.trackPreferences)
            }
            override fun onAcknowledged(binding: ChannelBinding, mutation: ChannelMutation, value: ChannelMutationValue) {
                if (value is ChannelMutationValue.Command) {
                    if (lastAcknowledgedModeCommand?.second?.mode?.revision?.let { it <= value.value.mode.revision } != false)
                        lastAcknowledgedModeCommand = mutation.operationId to value.value
                    adapter.acknowledgedSource(binding, value.value)
                    if (mutation.operationId in remoteOperations) {
                        cancelledResponses[mutation.operationId] = mutation to value.value
                    }
                    if (remoteOperations[mutation.operationId]?.cancelled == true || !controller.remotePlaybackAllowed(mutation.operationId)) cleanupCancelledRemote(mutation, value.value)
                }
                if (retainedResumeIntent?.commandId == mutation.operationId) retainedResumeIntent = null
                acknowledged(binding, mutation, value)
            }
        },
        playbackCurrent = { context ->
            controller.admittedState().binding?.let { authorityCurrent(it) && ChannelJournalScope.from(it) == ChannelJournalScope.from(context.binding) } == true && (admitting == context || adapter.ownsPlayback(context))
        }, now = now, beforeCommandPublication = ::pinRetainedResumePublication,
    )

    private val runtimeChanges = combine(host.state, host.updates, host.controlChanges, refusedChanges) { _, _, _, _ -> Unit }
    override val changes = combine(controller.state, authorityChanges.map { Unit }.onStart { emit(Unit) }, runtimeChanges) { _, _, _ -> Unit }
    init {
        adapter = ChannelPlaybackExecutionAdapter(host, object : ChannelPlaybackRuntimePort {
            override val changes: Flow<*> get() = this@ChannelRuntimeControllerBinding.changes
            override fun isCurrent(context: ChannelPlaybackContext) = current(context)
            override fun resolveRoute(context: ChannelPlaybackContext) = routeResolver(context)
            override suspend fun prepare(context: ChannelPlaybackContext, route: PlaybackRouteContract, positionMs: Long?) = streamPreparation(context, route, positionMs)
            override suspend fun submit(context: ChannelPlaybackContext, command: ChannelRuntimeCommand): ApiResult<Unit> {
                val result = enqueue(context, command)
                if (result !is ApiResult.Success) {
                    val checkpoint = (command as? ChannelRuntimeCommand.Finite)?.command is FiniteCommand.Checkpoint || (command as? ChannelRuntimeCommand.Personal)?.command is PersonalCommand.Checkpoint
                    // A pause that came too late for its item is no problem of the one that plays by then.
                    if (!checkpoint && adapter.ownsPlayback(context)) host.channelStatus.value = host.channelStatus.value?.copy(problem = when (result) {
                        is ApiResult.HttpError -> result.message; is ApiResult.NetworkError -> result.message; else -> "The channel action couldn’t be sent."
                    }, sending = false)
                }
                return result
            }
            override suspend fun outwaited(): Boolean {
                // What was sent before an end comes first, and can take long to find out that nobody is there.
                if (!controller.awaitsServer.value && !endWaits.value) return false
                combine(controller.awaitsServer, endWaits) { away, behind -> away || behind }.first { !it }
                return true
            }
        }, scope)
        scope.launch {
            controller.awaitsServer.collect { waits -> if (!waits || host.context is ChannelExecutionContext) host.awaitServer(waits) }
        }
        host.channelRecoveryCurrent = { context -> recoverySession(context.channel) != null || displaced(context.channel) }
        host.channelControl = { control, captured, origin, stillCurrent, completed ->
            // Another item may be on its way already, and that begins the way it was last asked for.
            if (control == PlaybackControl.SetPlaying(true)) hushesBefore = host.hushes
            else if (control == PlaybackControl.SetPlaying(false)) host.hush()
            if (control !is PlaybackControl.SetPlaying || !stillCurrent()) {
                completed(PlaybackControlResult.Rejected); false
            } else if (host.channelNativeEnd(captured) != null) {
                // This item is over, and the server hears of it already. The next one begins as the viewer wants this one to be.
                val applied = host.applyAuthorizedControl(control, host.nativeGeneration, stillCurrent)
                completed(if (applied) PlaybackControlResult.Applied else PlaybackControlResult.Rejected)
                applied
            } else {
                val launch = host.launchId; val generation = host.nativeGeneration; val mutation = host.localMutationSequence
                var superseded = false
                fun continuationCurrent() = (host.launchId == launch && host.nativeGeneration == generation && host.context === captured && host.localMutationSequence == mutation)
                    .also { if (!it) superseded = true }
                scope.launch {
                    if (!stillCurrent()) completed(PlaybackControlResult.Rejected) else {
                        val result = if (!control.playing) adapter.pauseCurrent(captured.channel)
                            else resumeChannelLocal(captured.channel, remoteOrigin = origin == PlaybackInputOrigin.Receiver, nativeContinuationCurrent = ::continuationCurrent)
                        completed(if (result is ApiResult.Success && !superseded) PlaybackControlResult.Applied else PlaybackControlResult.Rejected)
                    }
                }
                true
            }
        }
        host.retryChannel = retry@{ shown ->
            val context = currentRecovery(shown) ?: return@retry
            if (shown.pending) { hushesBefore = host.hushes; controller.retryPending() }
            else scope.launch(start = CoroutineStart.UNDISPATCHED) { resumeChannelLocal(context) }
        }
        host.skipChannel = skip@{ shown ->
            if (shown.recovery?.skip == null || currentRecovery(shown) == null ||
                host.partyControl?.invoke(PlaybackControl.Next) != null) return@skip
            host.beforeLocalMutation()
            scope.launch(start = CoroutineStart.UNDISPATCHED) { skipCurrent() }
        }
        host.skipFailedTitle = single@{ shown ->
            // Only the acknowledged failed delivery can move by one. The native
            // player may still contain the preceding episode and its position.
            if (shown.recovery?.canSkipTitle != true || currentRecovery(shown) == null ||
                host.partyControl?.invoke(PlaybackControl.Next) != null) return@single
            val binding = controller.admittedState().binding ?: return@single
            val failed = (channelQueueState()?.second as? ChannelSessionDocument.Personal)?.session ?: return@single
            val ticket = failed.ticket ?: return@single
            host.beforeLocalMutation()
            if (currentRecovery(shown) != null)
                controller.personal(binding, failed.channel_id, PersonalCommand.NextItem(ticket))
        }
        host.lineupControl = advance@{ action ->
            val expected = (host.context as? ChannelExecutionContext)?.channel ?: return@advance false
            val state = controller.admittedState()
            if (state.sending || state.pending != null || trouble(state) != null || host.remoteControlSelected ||
                !adapter.canSteer(expected) || channelLineupAction(expected, channelQueueState()?.second,
                    host.nativeGeneration, state.capabilities?.item_navigation_version == 1) != action) return@advance false
            host.beforeLocalMutation()
            // Claim the exact outgoing sample on this input turn, before a second D-pad press.
            scope.launch(start = CoroutineStart.UNDISPATCHED) { nextTurn(expected) }
            true
        }
        host.nextChannelItem = { scope.launch { adapter.navigateItem(previous = false) } }
        host.previousChannelItem = { scope.launch { adapter.navigateItem(previous = true) } }
        host.discardChannel = { shown ->
            if (shown.pending && currentRecovery(shown) != null) controller.discardAndReload()
        }
        scope.launch {
            // A combined emission can predate the installed player. Use it only as a wake-up.
            combine(controller.state, host.updates, host.state, host.controlChanges) { _, _, _, _ -> Unit }.collect {
                val state = controller.admittedState()
                val execution = host.context as? ChannelExecutionContext
                val launch = host.launchId
                val context = execution?.channel
                val id = when (context) { is ChannelPlaybackContext.Finite -> context.ticket.channel_id; is ChannelPlaybackContext.Personal -> context.ticket.ticket.channel_id; null -> null }
                val definition = id?.let(controller::retainedDefinition)
                val session = id?.let(controller::queueSession)
                val title = definition?.title ?: "Channel"
                val moved = context != null && displaced(context, state)
                val rotation = (session as? ChannelSessionDocument.Personal)?.session
                val following = rotation?.let { session ->
                    val committed = session.current_turn?.items
                    val target = session.next_item
                    val next = if (target == null) committed?.getOrNull(session.item_index + 1)
                        else committed?.firstOrNull { it.occurrence_id == target.occurrence_id } ?: target
                    next?.let(session::displayItem)
                }
                val preview = rotation?.future?.takeUnless { it.stale }?.turns?.firstOrNull()?.items?.firstOrNull()
                host.channelStatus.value = if (context == null) null else ChannelPlayerStatus(title,
                    trouble(state)?.displayMessage ?: when (session) {
                        is ChannelSessionDocument.Finite -> "This programme couldn’t start.".takeIf { session.session.status == FiniteSessionStatus.NeedsAttention }
                        is ChannelSessionDocument.Personal -> (session.session.future.notices.firstOrNull()?.message
                            ?: "This programme couldn’t start.").takeIf { session.session.status == PersonalSessionStatus.NeedsAttention }
                        null -> null
                    },
                    state.sending, state.pending != null, moved,
                    when (session) { is ChannelSessionDocument.Finite -> session.session.cursor + 1; is ChannelSessionDocument.Personal -> session.session.current_turn?.let { session.session.item_index + 1 }; null -> null },
                    when (session) { is ChannelSessionDocument.Finite -> session.session.lineup.entries.size; is ChannelSessionDocument.Personal -> session.session.current_turn?.items?.size; null -> null },
                    when (session) {
                        is ChannelSessionDocument.Finite -> session.session.lineup.entries.getOrNull(session.session.cursor + 1)?.title
                        is ChannelSessionDocument.Personal -> following?.let {
                            if (it.notice != null) "Unavailable programme" else it.title
                        } ?: preview?.title
                        null -> null
                    },
                    nextIsPreview = following == null && preview != null,
                    personal = rotation != null, replaying = rotation?.replayingItem == true,
                    recovery = recovery(state, session),
                    lineupAction = if (moved || host.remoteControlSelected || !adapter.canSteer(context)) null
                        else channelLineupAction(context, session, host.nativeGeneration, state.capabilities?.item_navigation_version == 1))
                if (moved && execution != null) {
                    val device = state.mode?.device_id?.let(host.channelDeviceName) ?: "another device"
                    val message = if (state.mode?.active_channel_id == id) "This channel is now playing on $device."
                        else "Channel playback switched to $device."
                    if (host.launchId != launch || host.context !== execution || !displaced(execution.channel)) return@collect
                    host.channelStatus.value = host.channelStatus.value?.copy(problem = message, moved = true)
                    com.ferrex.android.core.diagnostics.DiagnosticLog.info("ChannelRuntime",
                        "Retiring displaced player launchRevision=${context?.modeRevision} observedRevision=${state.mode?.revision} " +
                            "currentRevision=${controller.admittedState().mode?.revision} generation=${state.mode?.generation}")
                    host.channelMoved(execution, launch, message)
                }
            }
        }
    }
    private fun launchLocally(context: ChannelPlaybackContext, startPaused: Boolean = false, origin: PlaybackInputOrigin = PlaybackInputOrigin.Local,
        allowed: () -> Boolean = { true }, finished: () -> Unit = {}, onNativeAttempt: (ChannelExecutionContext) -> Unit = {},
        transition: PlaybackSessionHost.PresentationTransition? = null, trackPreferences: PlaybackTrackPreferences? = null): Boolean {
        if (!allowed()) { finished(); return false }
        val attempt = ++launchPreparationAttempt
        launchPreparation?.cancel()
        if (routeResolver(context) != null) return (allowed() && deliverPlayback(context, startPaused, origin, allowed, onNativeAttempt, trackPreferences)).also { finished() }
        val outgoing = admitting
        if (!current(context) || outgoing != null && !adapter.ownsPlayback(outgoing)) { finished(); return false }
        val captured = RefusedLaunch(context, host.launchId, host.context, host.activeRoute)
        val nativeGeneration = host.nativeGeneration
        val scene = controller.state.value.scene
        // An acknowledged item handoff may retire its outgoing player while metadata awaits.
        // Its exact transition token spans that retirement and still rejects Back, replacement,
        // input/authority changes and a later directive. Unrelated launches keep the raw fence.
        fun nativeContinuationCurrent() = transition?.current?.invoke() ?: (
            host.launchId == captured.launchId && host.nativeGeneration == nativeGeneration &&
            host.context == captured.previousContext && host.activeRoute == captured.previousRoute &&
            (outgoing == null || adapter.ownsPlayback(outgoing)))
        fun stillCurrent() = allowed() && attempt == launchPreparationAttempt && controller.state.value.scene == scene &&
            controller.isIssuedPlaybackCurrent(context) && current(context) && nativeContinuationCurrent()
        refusedLaunch = null
        var immediateResult: Boolean? = null
        val hushes = host.hushes
        launchPreparation = scope.launch(start = CoroutineStart.UNDISPATCHED) {
            val ready = try { withTimeoutOrNull(5_000) { prepareRoute(context) } == true }
            catch (cancelled: CancellationException) { throw cancelled }
            catch (_: Exception) { false }
            if (!stillCurrent()) { immediateResult = false; return@launch }
            val quiet = startPaused || origin == PlaybackInputOrigin.Local && host.hushes != hushes
            immediateResult = if (ready) deliverPlayback(context, quiet, origin, allowed, onNativeAttempt, trackPreferences)
                else { refusedLaunch = captured; launchRejected(context); reportLoadFailed(context); false }
        }
        launchPreparation?.invokeOnCompletion { finished() }
        return immediateResult ?: true
    }
    private fun deliverPlayback(context: ChannelPlaybackContext, startPaused: Boolean = false, origin: PlaybackInputOrigin = PlaybackInputOrigin.Local,
        allowed: () -> Boolean = { true }, onNativeAttempt: (ChannelExecutionContext) -> Unit = {}, trackPreferences: PlaybackTrackPreferences? = null): Boolean {
        val outgoing = admitting
        if (outgoing != null && !adapter.ownsPlayback(outgoing)) return false
        refusedLaunch = null
        val refusal = RefusedLaunch(context, host.launchId, host.context, host.activeRoute)
        if (adapter.launch(context, startPaused, origin, allowed, onNativeAttempt, trackPreferences)) return true
        refusedLaunch = refusal; launchRejected(context); reportLoadFailed(context)
        return false
    }

    /** What plays goes on without a read that the server did not answer, and nobody has to hear of it. */
    private fun trouble(state: ChannelFeatureState) =
        state.failure?.takeUnless { it.delivery == ChannelDelivery.ReadOnly && it.isAbsence }

    private fun recovery(state: ChannelFeatureState, session: ChannelSessionDocument?): ChannelRecovery {
        val ticket = when (session) {
            is ChannelSessionDocument.Finite -> session.session.ticket
            is ChannelSessionDocument.Personal -> session.session.ticket?.ticket
            null -> null
        }
        val mode = state.mode
        val skip = when {
            ticket == null || session == null || mode == null || state.binding == null || state.pending != null ||
                host.remoteControlSelected || mode.active_channel_id != ticket.channel_id ||
                mode.device_id != state.binding.deviceId || mode.generation != ticket.server_generation -> null
            session is ChannelSessionDocument.Finite -> if (session.session.cursor == session.session.lineup.entries.lastIndex)
                ChannelLineupAction.Kind.SkipLast else ChannelLineupAction.Kind.NextTitle
            session is ChannelSessionDocument.Personal && session.session.advanceOne(state.capabilities) -> ChannelLineupAction.Kind.NextTitle
            session is ChannelSessionDocument.Personal && !session.session.replayingItem -> ChannelLineupAction.Kind.NextTurn
            else -> null
        }
        val failed = when {
            skip == null || ticket == null -> null
            session is ChannelSessionDocument.Finite -> session.session.let { run ->
                run.lineup.entries.getOrNull(run.cursor)?.takeIf { run.status == FiniteSessionStatus.NeedsAttention &&
                    it.occurrence_id == ticket.occurrence_id }?.let { it.title to run.position_ms }
            }
            session is ChannelSessionDocument.Personal -> session.session.let { run ->
                run.current_turn?.items?.getOrNull(run.item_index)?.takeIf {
                    run.status == PersonalSessionStatus.NeedsAttention && it.occurrence_id == ticket.occurrence_id &&
                        run.displayItem(it).notice == null
                }?.let { it.title to run.position_ms }
            }
            else -> null
        }
        val single = skip == ChannelLineupAction.Kind.NextTurn && session is ChannelSessionDocument.Personal &&
            session.session.status == PersonalSessionStatus.NeedsAttention && state.capabilities?.item_navigation_version == 1 &&
            ticket?.lease_epoch == null
        return ChannelRecovery(skip, host.launchId, host.nativeGeneration, state.binding?.route?.epoch, mode?.revision, session?.revision,
            ticket?.directive_id, state.pending?.mutation?.operationId, canSkipTitle = single,
            programme = failed?.first?.takeIf(String::isNotBlank), savedPositionMs = failed?.second)
    }

    private fun currentRecovery(shown: ChannelPlayerStatus): ChannelPlaybackContext? {
        val context = (host.context as? ChannelExecutionContext)?.channel ?: return null
        val state = controller.admittedState()
        val binding = state.binding ?: return null
        if (shown.problem == null || shown.moved || shown.sending || state.sending || shown != host.channelStatus.value ||
            host.remoteControlSelected || !authorityCurrent(binding) ||
            ChannelJournalScope.from(context.binding) != ChannelJournalScope.from(binding) ||
            recovery(state, channelQueueState()?.second) != shown.recovery) return null
        return context
    }

    suspend fun skipCurrent(): ApiResult<Unit> {
        val context = (host.context as? ChannelExecutionContext)?.channel ?: return stale()
        val id = when (context) { is ChannelPlaybackContext.Finite -> context.ticket.channel_id; is ChannelPlaybackContext.Personal -> context.ticket.ticket.channel_id }
        val binding = controller.admittedState().binding ?: return stale()
        val session = controller.retainedSession(id)
        val sameTicket = when { context is ChannelPlaybackContext.Finite && session is ChannelSessionDocument.Finite -> context.ticket == session.session.ticket
            context is ChannelPlaybackContext.Personal && session is ChannelSessionDocument.Personal -> context.ticket == session.session.ticket; else -> false }
        if (sameTicket && host.player != null && recoverySession(context) == null) return advanceCurrent(context)
        val accepted = when (session) {
            is ChannelSessionDocument.Finite -> session.session.ticket?.let { controller.finite(binding, id, FiniteCommand.Advance(it, FiniteAdvanceReason.UserSkip)) } ?: controller.finite(binding, id, FiniteCommand.Resume(id))
            is ChannelSessionDocument.Personal -> session.session.ticket?.let { controller.personal(binding, id,
                if (session.session.advanceOne(controller.admittedState().capabilities)) PersonalCommand.NextItem(it) else PersonalCommand.SkipTurn(it)) } ?: controller.personal(binding, id, PersonalCommand.Resume(id))
            null -> false
        }
        return awaitCommand(accepted)
    }

    override fun readState(): ChannelRuntimeReadState {
        val context = (host.context as? ChannelExecutionContext)?.channel?.takeIf { adapter.ownsPlayback(it) && host.player != null }
        return ChannelRuntimeReadState(!host.remoteControlSelected, context,
            capturedSwitchAvailable = !host.remoteControlSelected && context?.let(adapter::canSteer) == true,
            refusedLaunchContext = refusedLaunch?.context?.takeIf(::current))
    }
    override suspend fun nextTurn(expected: ChannelPlaybackContext): ApiResult<Unit> {
        if (!host.resolveSourceChange()) return stale()
        if (host.remoteControlSelected || !adapter.ownsPlayback(expected)) return stale()
        return advanceCurrent(expected)
    }

    private suspend fun advanceCurrent(expected: ChannelPlaybackContext): ApiResult<Unit> {
        if (expected is ChannelPlaybackContext.Personal) {
            val session = (controller.retainedSession(expected.ticket.ticket.channel_id)
                as? ChannelSessionDocument.Personal)?.session ?: return stale()
            if (session.ticket != expected.ticket) return stale()
            if (session.advanceOne(controller.admittedState().capabilities)) return adapter.navigateItem(previous = false)
        }
        return adapter.skipCurrent()
    }

    override suspend fun switchChannel(expected: ChannelPlaybackContext, target: ChannelSwitchTarget): ApiResult<Unit> {
        if (!host.resolveSourceChange()) return stale()
        if (host.remoteControlSelected || !adapter.ownsPlayback(expected)) return stale()
        return adapter.switchCurrent(expected, target)
    }

    /** Explicit retry of this process's acknowledged but refused load. Never issues Begin/Start. */
    override fun retryRefusedLaunch(expected: ChannelPlaybackContext): Boolean {
        if (host.remoteControlSelected) return false
        val refused = refusedLaunch ?: return false
        if (refused.context != expected || host.launchId != refused.launchId ||
            host.context != refused.previousContext || host.activeRoute != refused.previousRoute || !current(expected)) return false
        val state = controller.admittedState()
        if (!state.recoveryRestored || state.pending != null || state.sending || state.failure != null) return false
        // A factual read can fence this retry but cannot create it. Require the exact issued ticket.
        val ticketCurrent = when (expected) {
            is ChannelPlaybackContext.Finite -> (state.session as? ChannelSessionDocument.Finite)?.session?.ticket == expected.ticket
            is ChannelPlaybackContext.Personal -> (state.session as? ChannelSessionDocument.Personal)?.session?.ticket == expected.ticket
        }
        if (!ticketCurrent) return false
        val needsAttention = when (val session = controller.retainedSession(when (expected) { is ChannelPlaybackContext.Finite -> expected.ticket.channel_id; is ChannelPlaybackContext.Personal -> expected.ticket.ticket.channel_id })) {
            is ChannelSessionDocument.Finite -> session.session.status == FiniteSessionStatus.NeedsAttention
            is ChannelSessionDocument.Personal -> session.session.status == PersonalSessionStatus.NeedsAttention
            null -> false
        }
        if (needsAttention) return when (expected) {
            is ChannelPlaybackContext.Finite -> controller.finite(expected.binding, expected.ticket.channel_id, FiniteCommand.Resume(expected.ticket.channel_id))
            is ChannelPlaybackContext.Personal -> controller.personal(expected.binding, expected.ticket.ticket.channel_id, PersonalCommand.RetryCurrent(expected.ticket))
        }
        return launchLocally(expected)
    }

    private fun reportLoadFailed(context: ChannelPlaybackContext) {
        scope.launch {
            controller.state.first { !it.sending }
            yield()
            when (context) {
                is ChannelPlaybackContext.Finite -> controller.finite(context.binding, context.ticket.channel_id, FiniteCommand.LoadFailed(context.ticket))
                is ChannelPlaybackContext.Personal -> controller.personal(context.binding, context.ticket.ticket.channel_id, PersonalCommand.LoadFailed(context.ticket))
            }
        }
    }

    private fun displaced(context: ChannelPlaybackContext, state: ChannelFeatureState = controller.admittedState()): Boolean {
        val binding = state.binding ?: return false
        if (!authorityCurrent(binding) || ChannelJournalScope.from(binding) != ChannelJournalScope.from(context.binding)) return false
        val ticket = when (context) {
            is ChannelPlaybackContext.Finite -> context.ticket
            is ChannelPlaybackContext.Personal -> context.ticket.ticket
        }
        val mode = state.mode ?: return false
        return mode.revision > context.modeRevision && mode.generation > ticket.server_generation &&
            mode.active_channel_id != null && mode.device_id != null && mode.device_id != binding.deviceId
    }

    private fun recoverySession(context: ChannelPlaybackContext): ChannelSessionDocument? {
        val binding = controller.admittedState().binding ?: return null
        if (!authorityCurrent(binding) || ChannelJournalScope.from(binding) != ChannelJournalScope.from(context.binding)) return null
        val id = when (context) { is ChannelPlaybackContext.Finite -> context.ticket.channel_id; is ChannelPlaybackContext.Personal -> context.ticket.ticket.channel_id }
        val mode = controller.admittedState().mode ?: return null
        if (mode.active_channel_id != id || mode.device_id != binding.deviceId) return null
        return controller.retainedSession(id)?.takeIf { session -> when (session) {
            is ChannelSessionDocument.Finite -> session.session.status == FiniteSessionStatus.NeedsAttention
            is ChannelSessionDocument.Personal -> session.session.status == PersonalSessionStatus.NeedsAttention
        } }
    }

    private fun current(context: ChannelPlaybackContext): Boolean {
        val state = controller.admittedState()
        val binding = state.binding?.takeIf { authorityCurrent(it) && ChannelJournalScope.from(it) == ChannelJournalScope.from(context.binding) } ?: return false
        val mode = state.mode ?: return false
        // Only the acknowledged operation currently publishing its replacement ticket can
        // preserve this exact paused native source until its same-item adoption callback.
        retainedResumeIntent?.takeIf { it.publishing && it.capture.source == context }?.let {
            if (retainedResumeCurrent(it)) return true
        }
        val ticket = when (context) {
            is ChannelPlaybackContext.Finite -> context.ticket
            is ChannelPlaybackContext.Personal -> context.ticket.ticket
        }
        // The scene's selected session may be detached or show another channel. Exact ticket checks
        // remain in the controller's retained session at admission, never in a second UI cache.
        return mode.active_channel_id == ticket.channel_id &&
            mode.device_id == context.binding.deviceId &&
            (mode.generation == ticket.server_generation || retainedPausedItem(context))
    }

    /** Success means local admission only. Controller state/effects carry actual settlement. */
    private suspend fun enqueue(context: ChannelPlaybackContext, command: ChannelRuntimeCommand): ApiResult<Unit> {
        val exiting = (command as? ChannelRuntimeCommand.Finite)?.command is FiniteCommand.Exit || (command as? ChannelRuntimeCommand.Personal)?.command is PersonalCommand.Exit
        if (exiting) {
            val launch = host.launchId
            return admissions.withLock { exitCaptured(context, command, launch) }
        }
        val checkpoint = when (command) {
            is ChannelRuntimeCommand.Finite -> command.command is FiniteCommand.Checkpoint
            is ChannelRuntimeCommand.Personal -> command.command is PersonalCommand.Checkpoint
        }
        val eof = (command as? ChannelRuntimeCommand.Finite)?.command.let { it is FiniteCommand.Advance && it.reason == FiniteAdvanceReason.Eof } ||
            (command as? ChannelRuntimeCommand.Personal)?.command.let { it is PersonalCommand.CompleteItem && it.reason == PersonalCompletionReason.Eof }
        val execution = host.context as? ChannelExecutionContext
        val end = execution?.let(host::channelNativeEnd)
        // Settlement may outlive its ended presentation. Publish the original receipt,
        // but never autoplay after replacement, exit, or native activity on this same player.
        // Volume and mute do not consume the retained terminal segment.
        val continuationCurrent = { !eof || (execution != null && end != null && host.retainsChannelEnd(execution, end)) }
        val pausing = (command as? ChannelRuntimeCommand.Finite)?.command is FiniteCommand.Pause || (command as? ChannelRuntimeCommand.Personal)?.command is PersonalCommand.Pause
        if (!checkpoint && !pausing) hushesBefore = host.hushes
        // The ended player knows of a pause. One that stands still for what comes next does not hear of it any more.
        // After a device slept nobody waits at it any more, and what comes next makes no sound by itself.
        val asked = host.clock()
        val startPaused = { eof && host.player?.playWhenReady == false || host.hushes != hushesBefore || host.clock() - asked > LATE_MS }
        // Bound unsent samples; reserve a slot for the one terminal/steering event. No new journal.
        if (checkpoint && (waiting > 0 || controller.admittedState().let { it.pending != null || it.sending })) return ApiResult.Success(Unit)
        if (waiting >= if (checkpoint) 1 else 9) return ApiResult.NetworkError("Channel observation admission capacity reached")
        waiting++
        if (eof) endWaits.value = true
        try {
            return admissions.withLock {
                if (controller.admittedState().pending != null && !controller.admittedState().sending) controller.retryPending()
                controller.state.first { !it.sending && it.recoveryRestored }
                if (controller.admittedState().pending != null) return@withLock ApiResult.NetworkError("Retry the original action or discard and reload.")
                // Ready publication precedes the controller job's completion. Defer admission
                // one main-loop turn; this is not a network retry or inferred acknowledgement.
                yield()
                if (!current(context)) return@withLock stale()
                val currentBinding = controller.admittedState().binding ?: return@withLock stale()
                admitting = context
                val accepted = try {
                    when (context) {
                        is ChannelPlaybackContext.Finite -> {
                            val finite = command as? ChannelRuntimeCommand.Finite ?: return@withLock stale()
                            val paused = (controller.retainedSession(context.ticket.channel_id) as? ChannelSessionDocument.Finite)?.session?.status == FiniteSessionStatus.Paused
                            val action = if (paused) when (val action = finite.command) {
                                is FiniteCommand.NextItem -> action.copy(observation = null)
                                is FiniteCommand.PreviousItem -> action.copy(observation = null)
                                else -> action
                            } else finite.command
                            controller.finite(currentBinding, (action as? FiniteCommand.Switch)?.channel_id ?: context.ticket.channel_id, action, if (action is FiniteCommand.Exit || action is FiniteCommand.LoadFailed) null else context, startPaused = startPaused, nativeContinuationCurrent = continuationCurrent)
                        }
                        is ChannelPlaybackContext.Personal -> {
                            val personal = command as? ChannelRuntimeCommand.Personal ?: return@withLock stale()
                            val paused = (controller.retainedSession(context.ticket.ticket.channel_id) as? ChannelSessionDocument.Personal)?.session?.status == PersonalSessionStatus.Paused
                            val action = if (paused) when (val action = personal.command) {
                                is PersonalCommand.NextItem -> action.copy(observation = null)
                                is PersonalCommand.PreviousItem -> action.copy(observation = null)
                                else -> action
                            } else personal.command
                            controller.personal(currentBinding, (action as? PersonalCommand.Switch)?.channel_id ?: context.ticket.ticket.channel_id, action, if (action is PersonalCommand.Exit || action is PersonalCommand.LoadFailed) null else context, startPaused = startPaused, nativeContinuationCurrent = continuationCurrent)
                        }
                    }
                } finally { admitting = null }
                if (!accepted) return@withLock stale()
                if (eof) endWaits.value = false
                val operation = controller.admittedState().pending?.mutation?.operationId ?: return@withLock stale()
                val settled = controller.settlement.first { it?.operationId == operation }!!
                when (val result = settled.result) {
                    is ChannelResult.Success -> ApiResult.Success(Unit)
                    is ChannelResult.Failure -> ApiResult.HttpError(result.error.httpStatus ?: 503, result.error.displayMessage)
                }
            }
        } finally { if (eof) endWaits.value = false; waiting--; if (waiting == 0) adapter.refreshSource() }
    }

    private class RemoteOperation(val outcome: kotlinx.coroutines.Deferred<ApiResult<Unit>>) {
        var cancelled = false
        var metadataPending = false
        var trackPreferences: PlaybackTrackPreferences? = null
        var nativeExecution: ChannelExecutionContext? = null
        var cleanupPending = false
        var cancellationSettled = false
    }
    private val remoteOperations = linkedMapOf<String, RemoteOperation>()
    private data class RemoteSubmission(val channelId: String, val scope: ChannelJournalScope, val expectedMode: Long,
        val exiting: Boolean = false, val context: ChannelPlaybackContext? = null, var hadUncertainty: Boolean = false)
    private val remoteSubmissions = linkedMapOf<String, RemoteSubmission>()
    private suspend fun remoteOperation(commandId: String, operation: suspend () -> ApiResult<Unit>): ApiResult<Unit> {
        if (!controller.remotePlaybackAllowed(commandId)) return ApiResult.HttpError(409, "Playback was closed on this device.")
        val previous = remoteOperations[commandId]
        if (previous != null) return previous.outcome.await().let { if (previous.cancelled) ApiResult.HttpError(409, "Playback was closed on this device.") else it }
        if (remoteOperations.size >= 64) {
            remoteOperations.entries.firstOrNull { entry ->
                entry.value.outcome.isCompleted && !entry.value.metadataPending &&
                    entry.value.nativeExecution?.let(host::retainsChannelExecution) != true && !entry.value.cleanupPending &&
                    (!entry.value.cancelled || entry.value.cancellationSettled) && controller.admittedState().pending?.mutation?.operationId != entry.key
            }?.let { remoteOperations.remove(it.key); remoteSubmissions.remove(it.key); cancelledResponses.remove(it.key); controller.forgetRemoteCommand(it.key) }
            if (remoteOperations.size >= 64) return ApiResult.NetworkError("Channel actions are still finishing.")
        }
        val task = scope.async(start = CoroutineStart.LAZY) { operation() }
        val entry = RemoteOperation(task)
        remoteOperations[commandId] = entry
        val result = task.await()
        if (entry.cancelled && commandId !in remoteSubmissions) entry.cancellationSettled = true
        return if (!entry.cancelled && controller.remotePlaybackAllowed(commandId)) result else ApiResult.HttpError(409, "Playback was closed on this device.")
    }
    override fun cancelRemoteCommand(commandId: String) {
        val operation = remoteOperations[commandId] ?: return
        operation.cancelled = true
        // Retire only this command's actual native execution. A newer load, even with the same
        // ticket value, owns a different execution object and must survive old cancellation.
        operation.nativeExecution?.let(host::retireChannelExecution)
        if (operation.outcome.isCompleted && commandId !in remoteSubmissions) operation.cancellationSettled = true
        controller.cancelRemoteCommand(commandId)
        cancelledResponses[commandId]?.let { cleanupCancelledRemote(it.first, it.second) }
    }
    override suspend fun cancelAndExitChannel(channelId: String, originalCommandId: String, cleanupCommandId: String): ApiResult<ChannelCancellationDisposition> {
        val original = remoteOperations[originalCommandId] ?: return ApiResult.HttpError(409, "The original channel action is unavailable.")
        cancelRemoteCommand(originalCommandId)
        fun settled(value: ChannelCancellationDisposition): ApiResult<ChannelCancellationDisposition> {
            original.cancellationSettled = true; original.cleanupPending = false
            return ApiResult.Success(value)
        }
        val outcome = original.outcome.await() // owner-scoped HTTP continues until its actual outcome; the caller's Move bound still applies
        val submitted = remoteSubmissions[originalCommandId] ?: return settled(ChannelCancellationDisposition.NoEffect) // cancelled before POST admission
        var state = controller.admittedState()
        val binding = state.binding ?: return stale()
        if (submitted.channelId != channelId || submitted.scope != ChannelJournalScope.from(binding) || !authorityCurrent(binding)) return stale()
        controller.state.first { !it.sending }; yield()
        if (controller.admittedState().pending?.mutation?.operationId == originalCommandId) {
            if (!controller.retryPending()) return ApiResult.NetworkError("The cancelled channel result is still unconfirmed.")
            controller.state.first { !it.sending }; yield()
        }
        state = controller.admittedState()
        if (state.binding?.let(ChannelJournalScope::from) != submitted.scope || !authorityCurrent(binding)) return stale()
        if (state.pending?.mutation?.operationId == originalCommandId) return ApiResult.NetworkError("The cancelled channel result is still unconfirmed.")
        val accepted = cancelledResponses[originalCommandId]?.second
        if (accepted == null && submitted.hadUncertainty) {
            val newer = lastAcknowledgedModeCommand
            if (newer != null && newer.first != originalCommandId && newer.second.mode.revision > submitted.expectedMode &&
                newer.second.mode.generation == state.mode?.generation)
                return settled(ChannelCancellationDisposition.Superseded)
            // A revision advance alone cannot attribute a current ticket to this unknown request.
            return ApiResult.NetworkError("The cancelled channel result is still unconfirmed.")
        }
        if (accepted == null && outcome !is ApiResult.Success && !submitted.hadUncertainty) return settled(ChannelCancellationDisposition.NoEffect)
        val mode = state.mode ?: return stale()
        if (mode.active_channel_id == null) return settled(ChannelCancellationDisposition.Released)
        if (mode.active_channel_id != channelId || mode.device_id != binding.deviceId) return settled(ChannelCancellationDisposition.Superseded)
        val local = (host.context as? ChannelExecutionContext)?.channel
        val localId = when (local) { is ChannelPlaybackContext.Finite -> local.ticket.channel_id; is ChannelPlaybackContext.Personal -> local.ticket.ticket.channel_id; null -> null }
        val originalTicket = accepted?.session
        val ownsOriginal = local == submitted.context && submitted.context != null || when { local is ChannelPlaybackContext.Finite && originalTicket is ChannelSessionDocument.Finite -> local.ticket == originalTicket.session.ticket
            local is ChannelPlaybackContext.Personal && originalTicket is ChannelSessionDocument.Personal -> local.ticket == originalTicket.session.ticket; else -> false }
        // A later explicit local channel launch owns its own ticket; cancellation cannot release it.
        if (localId == channelId && !ownsOriginal) return if (mode.revision > submitted.expectedMode) settled(ChannelCancellationDisposition.Superseded) else stale()
        if (accepted != null && mode.generation != accepted.mode.generation) return settled(ChannelCancellationDisposition.Superseded)
        val generation = mode.generation
        fun stillOwnsCancelled() : Boolean {
            val now = controller.admittedState()
            if (now.binding?.let(ChannelJournalScope::from) != submitted.scope || !authorityCurrent(binding) || now.mode?.generation != generation) return false
            val context = (host.context as? ChannelExecutionContext)?.channel
            val id = when (context) { is ChannelPlaybackContext.Finite -> context.ticket.channel_id; is ChannelPlaybackContext.Personal -> context.ticket.ticket.channel_id; null -> null }
            if (id != channelId) return true
            return context == submitted.context && submitted.context != null || when {
                context is ChannelPlaybackContext.Finite && originalTicket is ChannelSessionDocument.Finite -> context.ticket == originalTicket.session.ticket
                context is ChannelPlaybackContext.Personal && originalTicket is ChannelSessionDocument.Personal -> context.ticket == originalTicket.session.ticket
                else -> false
            }
        }
        val cleanup = exitRemote(channelId, cleanupCommandId, ::stillOwnsCancelled)
        if (controller.admittedState().binding?.let(ChannelJournalScope::from) != submitted.scope || !authorityCurrent(binding)) return stale()
        if (!stillOwnsCancelled() && controller.admittedState().mode?.active_channel_id != null)
            return settled(ChannelCancellationDisposition.Superseded)
        return when (cleanup) {
            is ApiResult.Success -> settled(if (controller.admittedState().mode?.active_channel_id == null) ChannelCancellationDisposition.Released else ChannelCancellationDisposition.Superseded)
            else -> cleanup.mapSuccess { ChannelCancellationDisposition.Released }
        }
    }
    private val cancelledResponses = linkedMapOf<String, Pair<ChannelMutation, ChannelCommandResponse>>()
    private fun cleanupCancelledRemote(mutation: ChannelMutation, response: ChannelCommandResponse) {
        val operation = remoteOperations[mutation.operationId] ?: return
        if (mutation.commandKind == "exit") { operation.cancellationSettled = true; return }
        if (mutation.commandKind !in setOf("resume", "start", "take_over", "acquire_idle") || operation.cleanupPending) return
        operation.cleanupPending = true
        scope.launch {
            controller.state.first { !it.sending }; yield()
            val state = controller.admittedState()
            val binding = state.binding ?: return@launch
            val channel = mutation.channelId ?: return@launch
            if (state.mode != response.mode || state.mode?.active_channel_id != channel || state.mode.device_id != binding.deviceId) {
                operation.cleanupPending = false
                operation.cancellationSettled = state.mode?.let { it.active_channel_id != channel || it.device_id != binding.deviceId || it.generation != response.mode.generation } == true
                return@launch
            }
            val id = java.util.UUID.randomUUID().toString()
            val accepted = when (response.session) {
                is ChannelSessionDocument.Finite -> controller.finite(binding, channel, FiniteCommand.Exit(), commandId = id)
                is ChannelSessionDocument.Personal -> controller.personal(binding, channel, PersonalCommand.Exit(), commandId = id)
                null -> false
            }
            if (accepted && awaitCommand(true, id) is ApiResult.Success) {
                operation.cleanupPending = false; operation.cancellationSettled = true
            }
        }
    }
    override fun currentChannel(): ChannelRemoteDescriptor? {
        val pair = channelQueueState() ?: return null
        val definition = pair.first
        return ChannelRemoteDescriptor(pair.second.channelId, pair.second is ChannelSessionDocument.Personal, definition?.title ?: "Channel")
    }
    private suspend fun awaitCommand(accepted: Boolean, commandId: String? = null): ApiResult<Unit> {
        if (!accepted) return stale()
        val operation = commandId ?: controller.admittedState().pending?.mutation?.operationId ?: controller.settlement.value?.operationId ?: return stale()
        return when (val result = controller.settlement.first { it?.operationId == operation }!!.result) {
            is ChannelResult.Success -> ApiResult.Success(Unit)
            is ChannelResult.Failure -> ApiResult.HttpError(result.error.httpStatus ?: 503, result.error.displayMessage)
        }
    }
    override suspend fun exitChannel(channelId: String, commandId: String): ApiResult<Unit> = exitRemote(channelId, commandId) { true }
    private suspend fun exitRemote(channelId: String, commandId: String, ownershipCurrent: () -> Boolean): ApiResult<Unit> = remoteOperation(commandId) {
        val capturedLaunch = host.launchId
        val context = (host.context as? ChannelExecutionContext)?.channel
        val sample = context?.let(adapter::capturedObservation)
        when (val refresh = controller.prepareExit(channelId)) { is ChannelResult.Failure -> return@remoteOperation ApiResult.HttpError(refresh.error.httpStatus ?: 503, refresh.error.displayMessage); else -> Unit }
        val state = controller.admittedState()
        val binding = state.binding ?: return@remoteOperation stale()
        if (!controller.remotePlaybackAllowed(commandId)) return@remoteOperation ApiResult.HttpError(409, "Playback was closed on this device.")
        // Quiet cleanup may have acknowledged release while prepareExit joined it. No further
        // mutation is needed in an inactive mode; ownership must still match before an Exit POST.
        if (state.mode?.active_channel_id == null) return@remoteOperation ApiResult.Success(Unit)
        if (!ownershipCurrent()) return@remoteOperation ApiResult.HttpError(409, "Channel ownership changed before cleanup.")
        if (state.mode.active_channel_id != channelId || state.mode.device_id != binding.deviceId) return@remoteOperation stale()
        val expectedMode = state.mode.revision
        val accepted = when (controller.retainedSession(channelId)) {
            is ChannelSessionDocument.Finite -> controller.finite(binding, channelId, FiniteCommand.Exit((sample as? ChannelSourceSample.Finite)?.observation), commandId = commandId)
            is ChannelSessionDocument.Personal -> controller.personal(binding, channelId, PersonalCommand.Exit((sample as? ChannelSourceSample.Personal)?.observation), commandId = commandId)
            null -> false
        }
        if (accepted) remoteSubmissions[commandId] = RemoteSubmission(channelId, ChannelJournalScope.from(binding), expectedMode, exiting = true, context = context)
        awaitCommand(accepted, commandId).also {
            val pending = controller.admittedState().pending?.takeIf { it.mutation.operationId == commandId }
            val failure = (controller.settlement.value?.takeIf { it.operationId == commandId }?.result as? ChannelResult.Failure)?.error
            remoteSubmissions[commandId]?.let { submitted -> submitted.hadUncertainty = submitted.hadUncertainty || pending?.hadUncertainDelivery == true || failure?.delivery == ChannelDelivery.Uncertain }
            if (it is ApiResult.Success && controller.remotePlaybackAllowed(commandId) && context != null && host.launchId == capturedLaunch && (host.context as? ChannelExecutionContext)?.channel == context) host.finish(authorized = false, priorityStop = true) }
    }
    override suspend fun resumeChannel(channelId: String, personal: Boolean, startPaused: Boolean, commandId: String): ApiResult<Unit> =
        resumeChannel(channelId, personal, startPaused, commandId, null)
    override suspend fun resumeChannel(channelId: String, personal: Boolean, startPaused: Boolean, commandId: String, tracks: PlaybackTrackPreferences?): ApiResult<Unit> = remoteOperation(commandId) {
        remoteOperations[commandId]?.trackPreferences = tracks
        when (val refresh = controller.refreshRuntime(channelId)) { is ChannelResult.Failure -> return@remoteOperation ApiResult.HttpError(refresh.error.httpStatus ?: 503, refresh.error.displayMessage); else -> Unit }
        val binding = controller.admittedState().binding ?: return@remoteOperation stale()
        if (!controller.remotePlaybackAllowed(commandId)) return@remoteOperation ApiResult.HttpError(409, "Playback was closed on this device.")
        val expectedMode = controller.admittedState().mode?.revision ?: return@remoteOperation stale()
        val accepted = if (personal) controller.personal(binding, channelId, PersonalCommand.Resume(channelId), commandId = commandId, startPaused = { startPaused }, remoteOrigin = true)
            else controller.finite(binding, channelId, FiniteCommand.Resume(channelId), commandId = commandId, startPaused = { startPaused }, remoteOrigin = true)
        if (accepted) remoteSubmissions[commandId] = RemoteSubmission(channelId, ChannelJournalScope.from(binding), expectedMode)
        awaitCommand(accepted, commandId).also {
            val pending = controller.admittedState().pending?.takeIf { it.mutation.operationId == commandId }
            val failed = (controller.settlement.value?.takeIf { it.operationId == commandId }?.result as? ChannelResult.Failure)?.error
            remoteSubmissions[commandId]?.let { submitted -> submitted.hadUncertainty = submitted.hadUncertainty || pending?.hadUncertainDelivery == true || failed?.delivery == ChannelDelivery.Uncertain }
        }
    }

    private suspend fun resumeChannelLocal(context: ChannelPlaybackContext, remoteOrigin: Boolean = false, nativeContinuationCurrent: () -> Boolean = { true }): ApiResult<Unit> {
        val binding = controller.admittedState().binding ?: return stale()
        if (!authorityCurrent(binding) || ChannelJournalScope.from(binding) != ChannelJournalScope.from(context.binding)) return stale()
        val id = when (context) { is ChannelPlaybackContext.Finite -> context.ticket.channel_id; is ChannelPlaybackContext.Personal -> context.ticket.ticket.channel_id }
        val retained = if (controller.admittedState().capabilities?.retained_resume_version == 1 && retainedPausedItem(context))
            adapter.captureRetainedResume(context) else null
        val commandId = java.util.UUID.randomUUID().toString()
        val intent = retained?.let { RetainedResumeIntent(commandId, it, nativeContinuationCurrent) }
        if (intent != null) retainedResumeIntent = intent
        val accepted = when (context) {
            is ChannelPlaybackContext.Finite -> controller.finite(binding, id,
                if (retained != null) FiniteCommand.ResumeRetained(context.ticket) else FiniteCommand.Resume(id),
                commandId = commandId, remoteOrigin = remoteOrigin, nativeContinuationCurrent = nativeContinuationCurrent)
            is ChannelPlaybackContext.Personal -> {
                val session = (recoverySession(context) as? ChannelSessionDocument.Personal)?.session
                controller.personal(binding, id, if (retained != null) PersonalCommand.ResumeRetained(context.ticket)
                    else session?.ticket?.let(PersonalCommand::RetryCurrent) ?: PersonalCommand.Resume(id),
                    commandId = commandId, remoteOrigin = remoteOrigin, nativeContinuationCurrent = nativeContinuationCurrent)
            }
        }
        if (!accepted) {
            if (retainedResumeIntent === intent) retainedResumeIntent = null
            return stale()
        }
        val settled = controller.settlement.first { it?.operationId == commandId }!!
        if (controller.admittedState().pending?.mutation?.operationId != commandId && retainedResumeIntent === intent) retainedResumeIntent = null
        return when (val result = settled.result) {
            is ChannelResult.Success -> if (intent != null && !intent.adopted) stale() else ApiResult.Success(Unit)
            is ChannelResult.Failure -> ApiResult.HttpError(result.error.httpStatus ?: 503, result.error.displayMessage)
        }
    }

    private fun retainedPausedItem(context: ChannelPlaybackContext): Boolean {
        val mode = controller.admittedState().mode ?: return false
        return when (context) {
            is ChannelPlaybackContext.Finite -> (controller.retainedSession(context.ticket.channel_id) as? ChannelSessionDocument.Finite)?.session?.let {
                it.status == FiniteSessionStatus.Paused && it.ticket == context.ticket && mode.generation == context.ticket.server_generation
            } == true
            is ChannelPlaybackContext.Personal -> (controller.retainedSession(context.ticket.ticket.channel_id) as? ChannelSessionDocument.Personal)?.session?.let { session ->
                val ticket = context.ticket
                val turn = session.current_turn
                val item = turn?.items?.getOrNull(session.item_index)
                session.status == PersonalSessionStatus.Paused && session.ticket == null && session.id == ticket.ticket.session_id &&
                    mode.generation == ticket.ticket.server_generation + 1 && turn?.turn_id == ticket.viewing_binding.turn_id &&
                    item?.occurrence_id == ticket.ticket.occurrence_id && item?.viewing_id == ticket.viewing_binding.viewing_id
            } == true
        }
    }

    fun channelQueueState(): Pair<ChannelDocument?, ChannelSessionDocument>? {
        val context = (host.context as? ChannelExecutionContext)?.channel ?: return null
        val id = when (context) { is ChannelPlaybackContext.Finite -> context.ticket.channel_id; is ChannelPlaybackContext.Personal -> context.ticket.ticket.channel_id }
        return controller.queueSession(id)?.let { controller.retainedDefinition(id) to it }
    }

    private suspend fun exitCaptured(context: ChannelPlaybackContext, command: ChannelRuntimeCommand, launch: Long): ApiResult<Unit> {
        val channel = when (context) { is ChannelPlaybackContext.Finite -> context.ticket.channel_id; is ChannelPlaybackContext.Personal -> context.ticket.ticket.channel_id }
        // A late native Exit must never borrow the fresh revision of another
        // launch on this very device. A retained pause can revoke its ticket.
        fun sameLaunch(): Boolean {
            val state = controller.admittedState()
            val binding = state.binding ?: return false
            if (!authorityCurrent(binding) || ChannelJournalScope.from(binding) != ChannelJournalScope.from(context.binding)) return false
            if (host.context is ChannelExecutionContext) return false
            val mode = state.mode ?: return false
            if (mode.active_channel_id != channel || mode.device_id != binding.deviceId) return false
            if (retainedPausedItem(context)) return true
            val session = controller.retainedSession(channel)
            val next = acknowledgedHandoff
            if (next != null && next.launch == launch && next.mode == mode &&
                next.revision == session?.revision && next.source == context.sourceTicket()) return true
            return when (context) {
                is ChannelPlaybackContext.Finite -> mode.generation == context.ticket.server_generation &&
                    (session as? ChannelSessionDocument.Finite)?.session?.ticket == context.ticket
                is ChannelPlaybackContext.Personal -> mode.generation == context.ticket.ticket.server_generation &&
                    (session as? ChannelSessionDocument.Personal)?.session?.ticket == context.ticket
            }
        }
        if (!sameLaunch()) return ApiResult.Success(Unit)
        // The server has to hear that this screen is done, also if it restarts just now.
        when (val ready = controller.prepareExit(channel, patient = true, stillCurrent = ::sameLaunch)) {
            is ChannelResult.Failure -> return if (!sameLaunch()) ApiResult.Success(Unit) else ApiResult.HttpError(ready.error.httpStatus ?: 503, ready.error.displayMessage)
            else -> Unit
        }
        val state = controller.admittedState()
        val binding = state.binding ?: return stale()
        if (state.mode?.active_channel_id != channel) return ApiResult.Success(Unit)
        if (state.mode.device_id != binding.deviceId) return ApiResult.HttpError(409, "This channel is now playing on another device.")
        if (!sameLaunch()) return ApiResult.Success(Unit)
        val accepted = when (val session = controller.retainedSession(channel)) {
            is ChannelSessionDocument.Finite -> {
                val observation = ((command as? ChannelRuntimeCommand.Finite)?.command as? FiniteCommand.Exit)?.observation?.takeIf { it.ticket == session.session.ticket }
                controller.finite(binding, channel, FiniteCommand.Exit(observation))
            }
            is ChannelSessionDocument.Personal -> {
                val personal = command as? ChannelRuntimeCommand.Personal ?: return stale()
                val observation = (personal.command as? PersonalCommand.Exit)?.observation?.takeIf { it.ticket == session.session.ticket }
                if (personal.interruptedExit) {
                    if (context !is ChannelPlaybackContext.Personal || context.binding != binding) return stale()
                    return when (val result = controller.exitInterrupted(context, observation)) {
                        is ChannelResult.Success -> ApiResult.Success(Unit)
                        is ChannelResult.Failure -> ApiResult.HttpError(result.error.httpStatus ?: 503, result.error.displayMessage)
                    }
                }
                controller.personal(binding, channel, PersonalCommand.Exit(observation))
            }
            null -> false
        }
        return awaitCommand(accepted)
    }

    private fun stale() = ApiResult.HttpError(409, "Channel observation was not admitted; use the original controller recovery state")

    private companion object {
        /** Longer than a command waits for a server that is away, also behind another one that waits. */
        const val LATE_MS = 300_000L
    }
}
