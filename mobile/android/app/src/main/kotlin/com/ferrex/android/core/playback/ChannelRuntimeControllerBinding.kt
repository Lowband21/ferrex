package com.ferrex.android.core.playback

import com.ferrex.android.core.api.ApiResult
import com.ferrex.android.core.channels.*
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
import com.ferrex.android.core.playback.receiver.ReceiverEndpointIdentity
import com.ferrex.android.core.playback.receiver.ChannelReceiverSourceBinding
import com.ferrex.android.core.playback.receiver.toReceiverWireContext
import com.ferrex.android.core.playback.receiver.ReceiverTransferSourceClosure
import com.ferrex.android.core.playback.receiver.ReceiverExecutionRecord
import com.ferrex.android.core.playback.receiver.ReceiverChannelCheckpointPurpose
import com.ferrex.android.core.companion.wire.CommandReceipt
import com.ferrex.android.core.companion.wire.WireUuid
import com.ferrex.android.core.companion.wire.ReceiverSnapshot
import com.ferrex.android.core.companion.wire.SubmitTransfer
import com.ferrex.android.core.companion.wire.TransferReceipt
import com.ferrex.android.core.companion.wire.PreparedPlayback as ServicesPreparedPlayback
import com.ferrex.android.core.companion.wire.connectedJson
import kotlinx.serialization.encodeToString
import kotlinx.serialization.json.JsonObject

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
    private var admitting: ChannelPlaybackContext? = null
    private lateinit var adapter: ChannelPlaybackExecutionAdapter
    private var legacySourceOwner: ChannelReceiverSourceBinding? = null
    private val sourceOwners = linkedMapOf<ChannelSourceOperationKey, ChannelReceiverSourceBinding>()
    private val checkpointOwners = linkedMapOf<WireUuid, ChannelReceiverSourceBinding>()
    val sourcePort: ChannelRuntimeSourcePort get() = controller
    fun installReceiverSourceOwner(owner: ChannelReceiverSourceBinding?) { legacySourceOwner = owner }
    fun retainReceiverSource(key: ChannelSourceOperationKey, owner: ChannelReceiverSourceBinding): Boolean {
        if (sourceOwners.size >= 256 && key !in sourceOwners) return false
        val previous = sourceOwners[key]
        if (previous != null && previous !== owner) return false
        sourceOwners[key] = owner
        return true
    }
    fun sourceContextCurrent(context: ChannelPlaybackContext): Boolean = authorityCurrent(context.binding) &&
        controller.admittedState().binding == context.binding && adapter.ownsPlayback(context) && host.player != null
    fun sourceEnded(context: ChannelPlaybackContext): Boolean = sourceContextCurrent(context) &&
        host.player?.playbackState == androidx.media3.common.Player.STATE_ENDED
    fun sourceWireContext(context: ChannelPlaybackContext) = host.context?.takeIf { sourceContextCurrent(context) }?.toReceiverWireContext()
    fun currentReceiverSourceContext(): ChannelPlaybackContext? = (host.context as? ChannelExecutionContext)?.receiverSourceContext()?.takeIf(::sourceContextCurrent)
    fun captureReceiverCheckpoint(executionId: WireUuid, snapshot: ReceiverSnapshot): ChannelSourceSample? =
        when (val command = adapter.captureServiceCheckpoint(executionId, snapshot)) {
            is ChannelRuntimeCommand.Finite -> (command.command as? FiniteCommand.Checkpoint)?.observation?.let { ChannelSourceSample.Finite(it) }
            is ChannelRuntimeCommand.Personal -> (command.command as? PersonalCommand.Checkpoint)?.observation?.let { ChannelSourceSample.Personal(it) }
            null -> null
        }
    fun retainReceiverCheckpoint(executionId: WireUuid, owner: ChannelReceiverSourceBinding): Boolean {
        if (checkpointOwners.size >= 256 && executionId !in checkpointOwners || checkpointOwners[executionId]?.let { it !== owner } == true) return false
        checkpointOwners[executionId] = owner
        return true
    }
    suspend fun captureReceiverCheckpoint(operationId: WireUuid, executionId: WireUuid, snapshot: ReceiverSnapshot,
        purpose: ReceiverChannelCheckpointPurpose = ReceiverChannelCheckpointPurpose.Transfer): JsonObject? =
        admissions.withLock { legacySourceOwner?.captureServiceCheckpoint(operationId, executionId, snapshot, purpose) }
    suspend fun confirmReceiverCheckpointCancelled(original: SubmitTransfer, receipt: TransferReceipt, source: ReceiverTransferSourceClosure): Boolean =
        (checkpointOwners[source.executionId]?.confirmCheckpointCancelled(original, receipt, source) == true).also {
            if (it) adapter.releaseCancelledCheckpoint(source.executionId)
        }
    suspend fun confirmReceiverCheckpointOwnership(original: SubmitTransfer, receipt: TransferReceipt, source: ReceiverTransferSourceClosure): Boolean =
        checkpointOwners[source.executionId]?.confirmCheckpointOwnership(original, receipt, source) == true
    suspend fun confirmReceiverCheckpointSuspended(record: ReceiverExecutionRecord, receipt: CommandReceipt): Boolean =
        checkpointOwners[record.executionId]?.confirmCheckpointSuspended(record, receipt) == true
    fun receiverCheckpointAvailable(context: com.ferrex.android.core.companion.wire.PlaybackContext?): Boolean = waiting == 0 && receiverEofAvailable(context)
    suspend fun retryReceiverSource(original: ChannelSourceAction): ApiResult<Unit> {
        val owner = sourceOwners[original.key] ?: legacySourceOwner ?: return stale()
        if (!retainReceiverSource(original.key, owner)) return stale()
        return owner.retryOriginal(original)
    }
    fun receiverEofAvailable(context: com.ferrex.android.core.companion.wire.PlaybackContext?): Boolean =
        (host.context as? ChannelExecutionContext)?.channel?.let { local ->
            host.context?.toReceiverWireContext() == context && legacySourceOwner?.available(local) == true
        } == true
    fun launchReceiverSourceContinuation(original: ChannelPlaybackContext, continuation: ChannelPlaybackContext): Boolean =
        sourceContextCurrent(original) && deliverPlayback(continuation)
    private data class RefusedLaunch(val context: ChannelPlaybackContext, val launchId: Long,
        val previousContext: PlaybackContext?, val previousRoute: PlaybackRouteContract?)
    private val refusedChanges = MutableStateFlow(0L)
    private var refusedLaunch: RefusedLaunch? = null
        set(value) { if (field != value) { field = value; refusedChanges.value++ } }
    private var launchPreparationAttempt = 0L
    private var launchPreparation: Job? = null

    val controller: ChannelController = ChannelController(transport, pendingStore, scope, authorityCurrent,
        effects = object : ChannelEffects {
            override fun onPlayback(context: ChannelPlaybackContext) {
                launchLocally(context)
            }
            override fun onPlaybackWithState(context: ChannelPlaybackContext, startPaused: Boolean, remoteOrigin: Boolean, commandId: String?) {
                launchLocally(context, startPaused, if (remoteOrigin) PlaybackInputOrigin.Receiver else PlaybackInputOrigin.Local,
                    allowed = { !remoteOrigin || commandId != null && controller.remotePlaybackAllowed(commandId) })
            }
            override fun onAcknowledged(binding: ChannelBinding, mutation: ChannelMutation, value: ChannelMutationValue) {
                if (value is ChannelMutationValue.Command) {
                    adapter.acknowledgedSource(binding, value.value)
                    if (mutation.operationId in remoteOperations && mutation.commandKind in setOf("start", "resume", "take_over")) {
                        if (cancelledResponses.size >= 64) cancelledResponses.remove(cancelledResponses.keys.first())
                        cancelledResponses[mutation.operationId] = mutation to value.value
                    }
                    if (!controller.remotePlaybackAllowed(mutation.operationId)) cleanupCancelledRemote(mutation, value.value)
                }
                acknowledged(binding, mutation, value)
            }
        },
        playbackCurrent = { context ->
            controller.admittedState().binding?.let { authorityCurrent(it) && ChannelJournalScope.from(it) == ChannelJournalScope.from(context.binding) } == true && (admitting == context || adapter.ownsPlayback(context))
        }, now = now,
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
                    if (!checkpoint) host.channelStatus.value = host.channelStatus.value?.copy(problem = when (result) {
                        is ApiResult.HttpError -> result.message; is ApiResult.NetworkError -> result.message; else -> "Channel action was not sent. Retry, skip, or exit."
                    }, sending = false)
                }
                return result
            }
        }, scope)
        host.channelControl = { control ->
            val context = (host.context as? ChannelExecutionContext)?.channel
            if (context == null || control !is PlaybackControl.SetPlaying) null else {
                scope.launch {
                    if (!control.playing) adapter.pauseCurrent(context)
                    else resumeChannelLocal(context)
                }
                true
            }
        }
        host.retryChannel = { scope.launch {
            if (!controller.retryPending()) (host.context as? ChannelExecutionContext)?.channel?.let { resumeChannelLocal(it) }
        } }
        host.skipChannel = { scope.launch { adapter.skipCurrent() } }
        host.discardChannel = { controller.discardAndReload() }
        scope.launch {
            combine(controller.state, host.updates, host.state) { state, _, _ -> state }.collect { state ->
                val context = (host.context as? ChannelExecutionContext)?.channel
                val id = when (context) { is ChannelPlaybackContext.Finite -> context.ticket.channel_id; is ChannelPlaybackContext.Personal -> context.ticket.ticket.channel_id; null -> null }
                val definition = id?.let(controller::retainedDefinition)
                val session = id?.let(controller::retainedSession)
                val title = definition?.title ?: "Channel"
                val moved = context != null && state.mode?.let { it.active_channel_id == id && it.device_id != null && it.device_id != context.binding.deviceId } == true
                host.channelStatus.value = if (context == null) null else ChannelPlayerStatus(title,
                    state.failure?.displayMessage, state.sending, state.pending != null, moved,
                    when (session) { is ChannelSessionDocument.Finite -> session.session.cursor + 1; is ChannelSessionDocument.Personal -> session.session.item_index + 1; null -> null })
                if (moved) host.finish(authorized = false, priorityStop = true)
            }
        }
        scope.launch(start = CoroutineStart.UNDISPATCHED) {
            controller.sourceOutcomes.collect { outcome ->
                val key = when (outcome) {
                    is ChannelSourceOutcome.CanonicalCommitted -> outcome.original.key
                    is ChannelSourceOutcome.NormalAcknowledged -> outcome.original.key
                }
                sourceOwners[key]?.onOutcome(outcome)
            }
        }
    }
    private fun launchLocally(context: ChannelPlaybackContext, startPaused: Boolean = false, origin: PlaybackInputOrigin = PlaybackInputOrigin.Local, allowed: () -> Boolean = { true }): Boolean {
        if (!allowed()) return false
        val attempt = ++launchPreparationAttempt
        launchPreparation?.cancel()
        if (routeResolver(context) != null) return allowed() && deliverPlayback(context, startPaused, origin)
        val outgoing = admitting
        if (!current(context) || outgoing != null && !adapter.ownsPlayback(outgoing)) return false
        val captured = RefusedLaunch(context, host.launchId, host.context, host.activeRoute)
        val nativeGeneration = host.nativeGeneration
        val scene = controller.state.value.scene
        fun stillCurrent() = allowed() && attempt == launchPreparationAttempt && controller.state.value.scene == scene &&
            controller.isIssuedPlaybackCurrent(context) && current(context) &&
            host.launchId == captured.launchId && host.nativeGeneration == nativeGeneration &&
            host.context == captured.previousContext && host.activeRoute == captured.previousRoute &&
            (outgoing == null || adapter.ownsPlayback(outgoing))
        refusedLaunch = null
        var immediateResult: Boolean? = null
        launchPreparation = scope.launch(start = CoroutineStart.UNDISPATCHED) {
            val ready = try { withTimeoutOrNull(5_000) { prepareRoute(context) } == true }
            catch (cancelled: CancellationException) { throw cancelled }
            catch (_: Exception) { false }
            if (!stillCurrent()) { immediateResult = false; return@launch }
            immediateResult = if (ready) deliverPlayback(context, startPaused, origin)
                else { refusedLaunch = captured; launchRejected(context); reportLoadFailed(context); false }
        }
        return immediateResult ?: true
    }
    private fun deliverPlayback(context: ChannelPlaybackContext, startPaused: Boolean = false, origin: PlaybackInputOrigin = PlaybackInputOrigin.Local): Boolean {
        val outgoing = admitting
        if (outgoing != null && !adapter.ownsPlayback(outgoing)) return false
        refusedLaunch = null
        val refusal = RefusedLaunch(context, host.launchId, host.context, host.activeRoute)
        if (adapter.launch(context, startPaused, origin)) return true
        refusedLaunch = refusal; launchRejected(context); reportLoadFailed(context)
        return false
    }

    suspend fun skipCurrent(): ApiResult<Unit> = if (host.remoteControlSelected || !host.resolveSourceChange()) stale() else adapter.skipCurrent()

    /** Native fresh dispatcher only. Factual admission returns descriptive data, never a new permit. */
    suspend fun admitReceiverPrepared(prepared: ServicesPreparedPlayback, endpoint: ReceiverEndpointIdentity,
        beforeEffectCurrent: () -> Boolean): ChannelResult<ChannelPreparedPlayback> {
        val binding = controller.admittedState().binding ?: return channelLocalFailure("channel_prepared_binding_unavailable")
        if (!beforeEffectCurrent() || binding.origin.trimEnd('/') != endpoint.serverOrigin.trimEnd('/') ||
            binding.route.identity.serverId != endpoint.serverId.value || binding.route.identity.accountId != endpoint.accountId.value ||
            binding.deviceId != endpoint.clientDeviceId.value) return channelLocalFailure("channel_prepared_receiver_changed")
        val issued = runCatching {
            when (prepared) {
                is ServicesPreparedPlayback.FiniteChannel -> ChannelPreparedPlayback(ChannelPlaybackContext.Finite(binding, prepared.modeRevision,
                    prepared.sessionRevision, channelJson.decodeFromString<FinitePlaybackTicket>(connectedJson.encodeToString(prepared.ticket))),
                    prepared.initialViewingRevision, prepared.resumePositionMs)
                is ServicesPreparedPlayback.PersonalChannel -> ChannelPreparedPlayback(ChannelPlaybackContext.Personal(binding, prepared.modeRevision,
                    prepared.sessionRevision, channelJson.decodeFromString<PersonalPlaybackTicket>(connectedJson.encodeToString(prepared.ticket))),
                    prepared.initialViewingRevision, prepared.resumePositionMs)
                else -> return channelLocalFailure("channel_prepared_context_required")
            }.also { it.validate() }
        }.getOrNull() ?: return channelLocalFailure("channel_prepared_invalid")
        val admitted = controller.admitPrepared(issued)
        if (!beforeEffectCurrent()) return channelLocalFailure("channel_prepared_receiver_changed")
        return admitted
    }

    /** Same allocated player/gen and same controller. Initial factual fence is rechecked immediately before native prepare. */
    fun launchReceiverPrepared(issued: ChannelPreparedPlayback, nativeGeneration: Long, beforeEffectCurrent: () -> Boolean): Boolean {
        if (!controller.preparedCurrent(issued) || !beforeEffectCurrent()) return false
        return adapter.launchPreparedAllocated(issued, nativeGeneration) { beforeEffectCurrent() && controller.preparedCurrent(issued) }
    }

    fun launchReceiverTransfer(issued: ChannelPreparedPlayback, nativeGeneration: Long, startState: PlaybackStartState,
        beforeEffectCurrent: () -> Boolean): Boolean {
        if (!controller.preparedCurrent(issued) || !beforeEffectCurrent()) return false
        return adapter.launchPreparedTransfer(issued, nativeGeneration, startState) { beforeEffectCurrent() && controller.preparedCurrent(issued) }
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

    private fun current(context: ChannelPlaybackContext): Boolean {
        val state = controller.admittedState()
        val binding = state.binding?.takeIf { authorityCurrent(it) && ChannelJournalScope.from(it) == ChannelJournalScope.from(context.binding) } ?: return false
        val mode = state.mode ?: return false
        val ticket = when (context) {
            is ChannelPlaybackContext.Finite -> context.ticket
            is ChannelPlaybackContext.Personal -> context.ticket.ticket
        }
        // The scene's selected session may be detached or show another channel. Exact ticket checks
        // remain in the controller's retained session at admission, never in a second UI cache.
        val paused = when (val session = controller.retainedSession(ticket.channel_id)) {
            is ChannelSessionDocument.Finite -> session.session.status == FiniteSessionStatus.Paused && session.session.ticket == null
            is ChannelSessionDocument.Personal -> session.session.status == PersonalSessionStatus.Paused && session.session.ticket == null
            null -> false
        }
        return mode.active_channel_id == ticket.channel_id &&
            mode.device_id == context.binding.deviceId && (mode.generation == ticket.server_generation || paused)
    }

    /** Success means local admission only. Controller state/effects carry actual settlement. */
    private suspend fun enqueue(context: ChannelPlaybackContext, command: ChannelRuntimeCommand): ApiResult<Unit> {
        val exiting = (command as? ChannelRuntimeCommand.Finite)?.command is FiniteCommand.Exit || (command as? ChannelRuntimeCommand.Personal)?.command is PersonalCommand.Exit
        if (exiting) return admissions.withLock { exitCaptured(context, command) }
        val checkpoint = when (command) {
            is ChannelRuntimeCommand.Finite -> command.command is FiniteCommand.Checkpoint
            is ChannelRuntimeCommand.Personal -> command.command is PersonalCommand.Checkpoint
        }
        // Bound unsent samples; reserve a slot for the one terminal/steering event. No new journal.
        if (checkpoint && (waiting > 0 || controller.admittedState().let { it.pending != null || it.sending })) return ApiResult.Success(Unit)
        if (waiting >= if (checkpoint) 1 else 9) return ApiResult.NetworkError("Channel observation admission capacity reached")
        waiting++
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
                            controller.finite(currentBinding, (finite.command as? FiniteCommand.Switch)?.channel_id ?: context.ticket.channel_id, finite.command, if (finite.command is FiniteCommand.Exit || finite.command is FiniteCommand.LoadFailed) null else context)
                        }
                        is ChannelPlaybackContext.Personal -> {
                            val personal = command as? ChannelRuntimeCommand.Personal ?: return@withLock stale()
                            controller.personal(currentBinding, (personal.command as? PersonalCommand.Switch)?.channel_id ?: context.ticket.ticket.channel_id, personal.command, if (personal.command is PersonalCommand.Exit || personal.command is PersonalCommand.LoadFailed) null else context)
                        }
                    }
                } finally { admitting = null }
                if (!accepted) return@withLock stale()
                val operation = controller.admittedState().pending?.mutation?.operationId ?: return@withLock stale()
                val settled = controller.settlement.first { it?.operationId == operation }!!
                when (val result = settled.result) {
                    is ChannelResult.Success -> ApiResult.Success(Unit)
                    is ChannelResult.Failure -> ApiResult.HttpError(result.error.httpStatus ?: 503, result.error.displayMessage)
                }
            }
        } finally { waiting--; if (waiting == 0) adapter.refreshReceiverSource() }
    }

    private val remoteOperations = linkedMapOf<String, kotlinx.coroutines.Deferred<ApiResult<Unit>>>()
    private suspend fun remoteOperation(commandId: String, operation: suspend () -> ApiResult<Unit>): ApiResult<Unit> {
        if (!controller.remotePlaybackAllowed(commandId)) return ApiResult.HttpError(409, "Playback was closed on this device.")
        val previous = remoteOperations[commandId]
        if (previous != null) return previous.await()
        if (remoteOperations.size >= 64) {
            remoteOperations.entries.firstOrNull { it.value.isCompleted }?.let { remoteOperations.remove(it.key) }
            if (remoteOperations.size >= 64) return ApiResult.NetworkError("Channel actions are still finishing.")
        }
        val task = scope.async(start = CoroutineStart.LAZY) { operation() }
        remoteOperations[commandId] = task
        val result = task.await()
        return if (controller.remotePlaybackAllowed(commandId)) result else ApiResult.HttpError(409, "Playback was closed on this device.")
    }
    override fun cancelRemoteCommand(commandId: String) {
        controller.cancelRemoteCommand(commandId)
        cancelledResponses[commandId]?.let { cleanupCancelledRemote(it.first, it.second) }
    }
    private val cancelledResponses = linkedMapOf<String, Pair<ChannelMutation, ChannelCommandResponse>>()
    private fun cleanupCancelledRemote(mutation: ChannelMutation, response: ChannelCommandResponse) {
        if (mutation.commandKind !in setOf("resume", "start", "take_over")) return
        if (cancelledResponses.size >= 64) cancelledResponses.remove(cancelledResponses.keys.first())
        cancelledResponses[mutation.operationId] = mutation to response
        scope.launch {
            controller.state.first { !it.sending }
            yield()
            val state = controller.admittedState()
            val binding = state.binding ?: return@launch
            val channel = mutation.channelId ?: return@launch
            if (state.mode != response.mode || state.mode?.active_channel_id != channel || state.mode.device_id != binding.deviceId) return@launch
            // Release the old server channel only. This never touches a newer native player.
            when (response.session) {
                is ChannelSessionDocument.Finite -> controller.finite(binding, channel, FiniteCommand.Exit())
                is ChannelSessionDocument.Personal -> controller.personal(binding, channel, PersonalCommand.Exit())
                null -> Unit
            }
        }
    }
    override fun currentChannel(): ChannelRemoteDescriptor? {
        val pair = channelQueueState() ?: return null
        val definition = pair.first
        return ChannelRemoteDescriptor(pair.second.channelId, pair.second is ChannelSessionDocument.Personal, definition?.title ?: "Channel")
    }
    private suspend fun awaitCommand(accepted: Boolean): ApiResult<Unit> {
        if (!accepted) return stale()
        val operation = controller.admittedState().pending?.mutation?.operationId ?: return stale()
        return when (val result = controller.settlement.first { it?.operationId == operation }!!.result) {
            is ChannelResult.Success -> ApiResult.Success(Unit)
            is ChannelResult.Failure -> ApiResult.HttpError(result.error.httpStatus ?: 503, result.error.displayMessage)
        }
    }
    override suspend fun exitChannel(channelId: String, commandId: String): ApiResult<Unit> = remoteOperation(commandId) {
        val context = (host.context as? ChannelExecutionContext)?.channel
        val sample = context?.let(adapter::capturedObservation)
        when (val refresh = controller.refreshRuntime(channelId)) { is ChannelResult.Failure -> return@remoteOperation ApiResult.HttpError(refresh.error.httpStatus ?: 503, refresh.error.displayMessage); else -> Unit }
        val state = controller.admittedState()
        val binding = state.binding ?: return@remoteOperation stale()
        if (state.mode?.active_channel_id != channelId || state.mode.device_id != binding.deviceId) return@remoteOperation stale()
        val accepted = when (controller.retainedSession(channelId)) {
            is ChannelSessionDocument.Finite -> controller.finite(binding, channelId, FiniteCommand.Exit((sample as? ChannelSourceSample.Finite)?.observation), commandId = commandId)
            is ChannelSessionDocument.Personal -> controller.personal(binding, channelId, PersonalCommand.Exit((sample as? ChannelSourceSample.Personal)?.observation), commandId = commandId)
            null -> false
        }
        awaitCommand(accepted).also { if (it is ApiResult.Success) host.finish(authorized = false, priorityStop = true) }
    }
    override suspend fun resumeChannel(channelId: String, personal: Boolean, startPaused: Boolean, commandId: String): ApiResult<Unit> = remoteOperation(commandId) {
        when (val refresh = controller.refreshRuntime(channelId)) { is ChannelResult.Failure -> return@remoteOperation ApiResult.HttpError(refresh.error.httpStatus ?: 503, refresh.error.displayMessage); else -> Unit }
        val binding = controller.admittedState().binding ?: return@remoteOperation stale()
        if (!controller.remotePlaybackAllowed(commandId)) return@remoteOperation ApiResult.HttpError(409, "Playback was closed on this device.")
        val accepted = if (personal) controller.personal(binding, channelId, PersonalCommand.Resume(channelId), commandId = commandId, startPaused = startPaused, remoteOrigin = true)
            else controller.finite(binding, channelId, FiniteCommand.Resume(channelId), commandId = commandId, startPaused = startPaused, remoteOrigin = true)
        awaitCommand(accepted)
    }

    private suspend fun resumeChannelLocal(context: ChannelPlaybackContext): ApiResult<Unit> {
        val id = when (context) { is ChannelPlaybackContext.Finite -> context.ticket.channel_id; is ChannelPlaybackContext.Personal -> context.ticket.ticket.channel_id }
        val accepted = when (context) {
            is ChannelPlaybackContext.Finite -> controller.finite(context.binding, id, FiniteCommand.Resume(id))
            is ChannelPlaybackContext.Personal -> controller.personal(context.binding, id, PersonalCommand.Resume(id))
        }
        if (!accepted) return stale()
        val operation = controller.admittedState().pending?.mutation?.operationId ?: return stale()
        return when (val result = controller.settlement.first { it?.operationId == operation }!!.result) {
            is ChannelResult.Success -> ApiResult.Success(Unit)
            is ChannelResult.Failure -> ApiResult.HttpError(result.error.httpStatus ?: 503, result.error.displayMessage)
        }
    }

    fun channelQueueState(): Pair<ChannelDocument?, ChannelSessionDocument>? {
        val context = (host.context as? ChannelExecutionContext)?.channel ?: return null
        val id = when (context) { is ChannelPlaybackContext.Finite -> context.ticket.channel_id; is ChannelPlaybackContext.Personal -> context.ticket.ticket.channel_id }
        return controller.retainedSession(id)?.let { controller.retainedDefinition(id) to it }
    }

    private suspend fun exitCaptured(context: ChannelPlaybackContext, command: ChannelRuntimeCommand): ApiResult<Unit> {
        val channel = when (context) { is ChannelPlaybackContext.Finite -> context.ticket.channel_id; is ChannelPlaybackContext.Personal -> context.ticket.ticket.channel_id }
        when (val ready = controller.prepareExit(channel)) {
            is ChannelResult.Failure -> return ApiResult.HttpError(ready.error.httpStatus ?: 503, ready.error.displayMessage)
            else -> Unit
        }
        val state = controller.admittedState()
        val binding = state.binding ?: return stale()
        if (state.mode?.active_channel_id != channel) return ApiResult.Success(Unit)
        if (state.mode.device_id != binding.deviceId) return ApiResult.HttpError(409, "This channel is now playing on another device.")
        val accepted = when (val session = controller.retainedSession(channel)) {
            is ChannelSessionDocument.Finite -> {
                val observation = ((command as? ChannelRuntimeCommand.Finite)?.command as? FiniteCommand.Exit)?.observation?.takeIf { it.ticket == session.session.ticket }
                controller.finite(binding, channel, FiniteCommand.Exit(observation))
            }
            is ChannelSessionDocument.Personal -> {
                val observation = ((command as? ChannelRuntimeCommand.Personal)?.command as? PersonalCommand.Exit)?.observation?.takeIf { it.ticket == session.session.ticket }
                controller.personal(binding, channel, PersonalCommand.Exit(observation))
            }
            null -> false
        }
        return awaitCommand(accepted)
    }

    private fun stale() = ApiResult.HttpError(409, "Channel observation was not admitted; use the original controller recovery state")
}
