package com.ferrex.android.core.playback

import com.ferrex.android.core.api.ApiResult
import com.ferrex.android.core.channels.*
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.CoroutineStart
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.Job
import kotlinx.coroutines.launch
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
    leaseRemaining: (ChannelBinding) -> Long,
    private val routeResolver: (ChannelPlaybackContext) -> PlaybackRouteContract?,
    streamPreparation: suspend (ChannelPlaybackContext, PlaybackRouteContract, Long?) -> ApiResult<PreparedPlayback>,
    acknowledged: (ChannelBinding, ChannelMutation, ChannelMutationValue) -> Unit,
    authFailed: (ChannelBinding) -> Unit,
    private val launchRejected: (ChannelPlaybackContext) -> Unit,
    now: () -> Long = System::currentTimeMillis,
    private val prepareRoute: suspend (ChannelPlaybackContext) -> Boolean = { false },
) : ChannelRuntimeFeaturePort {
    private val admissions = Mutex()
    private var waiting = 0
    private var admitting: ChannelPlaybackContext? = null
    private lateinit var adapter: ChannelPlaybackExecutionAdapter
    private var receiverSourceOwner: ChannelReceiverSourceBinding? = null
    private val sourceOwners = linkedMapOf<ChannelSourceOperationKey, ChannelReceiverSourceBinding>()
    private val checkpointOwners = linkedMapOf<WireUuid, ChannelReceiverSourceBinding>()
    val sourcePort: ChannelRuntimeSourcePort get() = controller
    fun installReceiverSourceOwner(owner: ChannelReceiverSourceBinding?) { receiverSourceOwner = owner }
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
        admissions.withLock { receiverSourceOwner?.captureServiceCheckpoint(operationId, executionId, snapshot, purpose) }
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
        val owner = sourceOwners[original.key] ?: receiverSourceOwner ?: return stale()
        if (!retainReceiverSource(original.key, owner)) return stale()
        return owner.retryOriginal(original)
    }
    fun receiverEofAvailable(context: com.ferrex.android.core.companion.wire.PlaybackContext?): Boolean =
        (host.context as? ChannelExecutionContext)?.channel?.let { local ->
            host.context?.toReceiverWireContext() == context && receiverSourceOwner?.available(local) == true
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

    val controller = ChannelController(transport, pendingStore, scope, authorityCurrent,
        effects = object : ChannelEffects {
            override fun onPlayback(context: ChannelPlaybackContext) {
                launchLocally(context)
            }
            override fun onAcknowledged(binding: ChannelBinding, mutation: ChannelMutation, value: ChannelMutationValue) {
                if (value is ChannelMutationValue.Command) adapter.acknowledgedSource(binding, value.value)
                acknowledged(binding, mutation, value)
            }
            override fun onAuthFailure(binding: ChannelBinding) { if (authorityCurrent(binding)) authFailed(binding) }
        },
        playbackCurrent = { context ->
            authorityCurrent(context.binding) && (admitting == context || adapter.ownsPlayback(context))
        }, now = now,
    )

    private val runtimeChanges = combine(host.state, host.updates, host.controlChanges, refusedChanges) { _, _, _, _ -> Unit }
    override val changes = combine(controller.state, authorityChanges.map { Unit }.onStart { emit(Unit) }, runtimeChanges) { _, _, _ -> Unit }
    init {
        adapter = ChannelPlaybackExecutionAdapter(host, object : ChannelPlaybackRuntimePort {
            override val changes: Flow<*> get() = this@ChannelRuntimeControllerBinding.changes
            override fun isCurrent(context: ChannelPlaybackContext) = current(context)
            override fun expiresInMillis(context: ChannelPlaybackContext) = leaseRemaining(context.binding)
            override fun resolveRoute(context: ChannelPlaybackContext) = routeResolver(context)
            override suspend fun prepare(context: ChannelPlaybackContext, route: PlaybackRouteContract, positionMs: Long?) = streamPreparation(context, route, positionMs)
            override suspend fun submit(context: ChannelPlaybackContext, command: ChannelRuntimeCommand) = enqueue(context, command)
            override fun onAuthFailure(context: ChannelPlaybackContext) { if (authorityCurrent(context.binding)) authFailed(context.binding) }
        }, scope)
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
    private fun launchLocally(context: ChannelPlaybackContext): Boolean {
        val attempt = ++launchPreparationAttempt
        launchPreparation?.cancel()
        if (routeResolver(context) != null) return deliverPlayback(context)
        val origin = admitting
        if (!current(context) || origin != null && !adapter.ownsPlayback(origin)) return false
        val captured = RefusedLaunch(context, host.launchId, host.context, host.activeRoute)
        val nativeGeneration = host.nativeGeneration
        val scene = controller.state.value.scene
        fun stillCurrent() = attempt == launchPreparationAttempt && controller.state.value.scene == scene &&
            controller.isIssuedPlaybackCurrent(context) && current(context) &&
            host.launchId == captured.launchId && host.nativeGeneration == nativeGeneration &&
            host.context == captured.previousContext && host.activeRoute == captured.previousRoute &&
            (origin == null || adapter.ownsPlayback(origin))
        refusedLaunch = null
        var immediateResult: Boolean? = null
        launchPreparation = scope.launch(start = CoroutineStart.UNDISPATCHED) {
            val ready = try { withTimeoutOrNull(5_000) { prepareRoute(context) } == true }
            catch (cancelled: CancellationException) { throw cancelled }
            catch (_: Exception) { false }
            if (!stillCurrent()) { immediateResult = false; return@launch }
            immediateResult = if (ready) deliverPlayback(context)
                else { refusedLaunch = captured; launchRejected(context); false }
        }
        return immediateResult ?: true
    }
    private fun deliverPlayback(context: ChannelPlaybackContext): Boolean {
        val origin = admitting
        if (origin != null && !adapter.ownsPlayback(origin)) return false
        refusedLaunch = null
        val refusal = RefusedLaunch(context, host.launchId, host.context, host.activeRoute)
        if (adapter.launch(context)) return true
        refusedLaunch = refusal; launchRejected(context)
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

    private fun current(context: ChannelPlaybackContext): Boolean {
        if (!authorityCurrent(context.binding)) return false
        val state = controller.admittedState()
        val mode = state.mode ?: return false
        val ticket = when (context) {
            is ChannelPlaybackContext.Finite -> context.ticket
            is ChannelPlaybackContext.Personal -> context.ticket.ticket
        }
        // The scene's selected session may be detached or show another channel. Exact ticket checks
        // remain in the controller's retained session at admission, never in a second UI cache.
        return state.binding == context.binding && mode.active_channel_id == ticket.channel_id &&
            mode.device_id == context.binding.deviceId && mode.generation == ticket.server_generation
    }

    /** Success means local admission only. Controller state/effects carry actual settlement. */
    private suspend fun enqueue(context: ChannelPlaybackContext, command: ChannelRuntimeCommand): ApiResult<Unit> {
        val checkpoint = when (command) {
            is ChannelRuntimeCommand.Finite -> command.command is FiniteCommand.Checkpoint
            is ChannelRuntimeCommand.Personal -> command.command is PersonalCommand.Checkpoint
        }
        // Bound unsent samples; reserve a slot for the one terminal/steering event. No new journal.
        if (waiting >= if (checkpoint) 8 else 9) return ApiResult.NetworkError("Channel observation admission capacity reached")
        waiting++
        try {
            return admissions.withLock {
                changes.first {
                    val state = controller.admittedState()
                    !current(context) || (state.recoveryRestored && state.pending == null && !state.sending && state.failure == null)
                }
                // Ready publication precedes the controller job's completion. Defer admission
                // one main-loop turn; this is not a network retry or inferred acknowledgement.
                yield()
                if (!current(context)) return@withLock stale()
                val eof = when (command) {
                    is ChannelRuntimeCommand.Finite -> (command.command as? FiniteCommand.Advance)?.takeIf { it.reason == FiniteAdvanceReason.Eof }
                        ?.observation?.let { ChannelSourceSample.Finite(it) }
                    is ChannelRuntimeCommand.Personal -> (command.command as? PersonalCommand.CompleteItem)?.takeIf { it.reason == PersonalCompletionReason.Eof }
                        ?.observation?.let { ChannelSourceSample.Personal(it) }
                }
                val sourceOwner = receiverSourceOwner
                if (eof != null && sourceOwner?.handles(context) == true) return@withLock sourceOwner.eof(context, eof)
                admitting = context
                val accepted = try {
                    when (context) {
                        is ChannelPlaybackContext.Finite -> {
                            val finite = command as? ChannelRuntimeCommand.Finite ?: return@withLock stale()
                            controller.finite(context.binding, (finite.command as? FiniteCommand.Switch)?.channel_id ?: context.ticket.channel_id, finite.command, context)
                        }
                        is ChannelPlaybackContext.Personal -> {
                            val personal = command as? ChannelRuntimeCommand.Personal ?: return@withLock stale()
                            controller.personal(context.binding, (personal.command as? PersonalCommand.Switch)?.channel_id ?: context.ticket.ticket.channel_id, personal.command, context)
                        }
                    }
                } finally { admitting = null }
                if (accepted) ApiResult.Success(Unit) else stale()
            }
        } finally { waiting--; if (waiting == 0) adapter.refreshReceiverSource() }
    }

    private fun stale() = ApiResult.HttpError(409, "Channel observation was not admitted; use the original controller recovery state")
}
