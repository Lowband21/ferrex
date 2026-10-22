package com.ferrex.android.core.di

import com.ferrex.android.core.channels.ChannelBinding
import com.ferrex.android.core.companion.*
import com.ferrex.android.core.companion.wire.*
import com.ferrex.android.core.companion.wire.Placement as WirePlacement
import com.ferrex.android.core.playback.PlaybackRouteContract
import com.ferrex.android.core.playback.PlaybackSessionHost
import com.ferrex.android.core.playback.ordinary.OrdinaryPlaybackOwner
import com.ferrex.android.core.playback.ordinary.OrdinaryReceiverEofBroker
import com.ferrex.android.core.playback.receiver.*
import kotlinx.coroutines.*
import kotlinx.coroutines.flow.first
import kotlinx.serialization.encodeToString
import kotlinx.serialization.json.*

/** One service-scope driver around Runtime's sole executor, original inventory and actual player. */
internal class AndroidReceiverRuntimeRoot(
    private val host: PlaybackSessionHost,
    private val scope: CoroutineScope,
    private val store: ReceiverExecutionStore,
    private val endpointCurrent: () -> ReceiverEndpointIdentity?,
    private val nativeOwned: (ReceiverEndpointIdentity) -> Boolean,
    private val platform: ReceiverPlatform,
    private val now: () -> Long,
    private val ordinaryOwner: (ReceiverEndpointIdentity, Boolean) -> OrdinaryPlaybackOwner?,
    private val resolvePreparedRoute: (MediaId) -> PlaybackRouteContract?,
    private val prepareTarget: suspend (MediaId) -> Boolean,
    private val installed: (OrdinaryPlaybackOwner) -> Unit,
    private val retainEnrollment: (ReceiverEnrollment, CompanionServiceClock) -> Unit,
    private val channels: com.ferrex.android.core.playback.ChannelRuntimeControllerBinding? = null,
    private val processLease: ReceiverProcessLease? = null,
    private val preflight: suspend (ConnectedCompanionClient, TransferDelivery, () -> Boolean, Long) -> WireUuid? = { _, _, _, _ -> null },
    private val authorityChanged: () -> Unit = {},
    private val channelSourceCommitted: (com.ferrex.android.core.channels.ChannelSourceAction) -> Unit = {},
) {
    private class Native(val execution: ReceiverExecutionScope, val client: ConnectedCompanionClient,
        val content: ChannelBinding?, val session: ServiceReceiverSession,
        val ordinary: OrdinaryPlaybackOwner?) { val executor get() = session.executor }
    private data class PendingLocal(val client: ConnectedCompanionClient, val facts: ReceiverEnrollmentFacts,
        val target: Long, val request: LocalSupersession, var acceptedEpoch: Long? = null)
    private var ownAuthority: ReceiverPlaybackAuthority? = null
    private var lastServerSnapshot: ReceiverSnapshot? = null
    private data class PendingStop(val endpoint: ReceiverEndpointIdentity, val incarnation: WireUuid,
        val session: PlaybackSessionFence, val controlEpoch: Long, val beforeGeneration: Long, val stoppedGeneration: Long,
        val observationRevision: Long?, val closure: RetiredExecutorQuiescence, val lastAcknowledged: ReceiverSnapshot?,
        val localMutationSequence: Long, var request: StoppedReceiverPlayback? = null)
    private val pendingStops = mutableMapOf<WireUuid, PendingStop>()
    private val executorRegistrations = mutableMapOf<WireUuid, RegisterReceiverExecutor>()
    private val processClosures = mutableMapOf<WireUuid, ClosePreviousExecutor>()
    private val closedProcesses = mutableSetOf<WireUuid>()
    private var legacyEnrollmentScopes: Map<WireUuid, WireUuid>? = null
    private var stopping = false
    private fun PendingStop.current() = endpointCurrent() == endpoint && incarnation == liveIncarnation &&
        host.context == null && host.player == null && host.nativeGeneration == stoppedGeneration &&
        host.localMutationSequence == localMutationSequence
    fun nativePublicationWithheld() = stopping || host.transferOutputQuiescing || latestIntent > settledIntent || pendingLocal != null || localWork?.isActive == true ||
        pendingStops.values.any { it.current() } || native?.session?.nativePublicationWithheld() == true
    fun nativeObservationEnabled() = client?.nativeObservationAvailable() == true

    fun liveAuthority(): ReceiverPlaybackAuthority? = ownAuthority?.takeIf { authority ->
        client?.reliableAvailable() == true && authority.incarnation == liveIncarnation &&
            transferContextCompatible(authority.context, host.context?.toReceiverWireContext()) }
    private var native: Native? = null
    private val actors = linkedMapOf<ReceiverExecutionScope, Native>()
    private val predecessors = mutableMapOf<WireUuid, Pair<ReceiverExecutorDrain, WireUuid>>()
    private var client: ConnectedCompanionClient? = null
    private suspend fun readPlaybackAuthority(captured: ConnectedCompanionClient, receiver: ReceiverKey,
        timeoutMillis: Long = 5_000, observed: (ReceiverSnapshot) -> Unit = {}): CompanionHttpResult<ReceiverPlaybackAuthority> {
        if (!captured.sessionProjectionAvailable()) return captured.receiverAuthority(receiver, timeoutMillis)
        return when (val read = captured.receiverPlayback(receiver, timeoutMillis)) {
            is CompanionHttpResult.Success -> {
                if (client !== captured || !captured.isCurrent()) CompanionHttpResult.Failure(
                    CompanionHttpFailure.BindingChanged, CompanionDelivery.ReadOnly, code = "binding_changed")
                else {
                    host.retainSessionPlayback(read.value)
                    observed(read.value.projection.observation)
                    CompanionHttpResult.Success(read.value.projection.authority())
                }
            }
            is CompanionHttpResult.Failure -> read
        }
    }
    private var content: ChannelBinding? = null
    private var clock: CompanionServiceClock? = null
    private var service: ConnectedServiceCapabilities? = null
    private var presence: ReceiverPresence? = null
    private var liveIncarnation: WireUuid? = null
    private val notifications = kotlinx.coroutines.channels.Channel<Unit>(kotlinx.coroutines.channels.Channel.CONFLATED)
    fun wake() { notifications.trySend(Unit) }
    private var confirmedFacts: ReceiverEnrollmentFacts? = null
    private var bootstrap: Job? = null
    private var updates: Job? = null
    private var localWork: Job? = null
    private var latestIntent = host.localMutationSequence
    private var settledIntent = 0L
    private var pendingLocal: PendingLocal? = null
    // Historical bytes stay paired to their original client; no publication can replay/adopt them.
    private val retiredLocal = mutableListOf<PendingLocal>()
    private val attempted = mutableSetOf<WireUuid>()
    private val unissuedReplacementFacts = mutableMapOf<WireUuid, OrdinaryReplacementResult.Facts>()
    private val unissuedChannelFacts = mutableMapOf<WireUuid, ChannelStartReply.Facts>()
    private val retirementBodies = mutableMapOf<Pair<ReceiverExecutionScope, WireUuid>, String>()
    private val confirmedBoundaryRetirements = mutableSetOf<Pair<ReceiverExecutionScope, WireUuid>>()
    private val confirmedTransferRetirements = mutableSetOf<Pair<ReceiverExecutionScope, WireUuid>>()
    private val confirmedProtocolRetirements = mutableSetOf<Pair<ReceiverExecutionScope, WireUuid>>()
    private val confirmedReplacementRetirements = mutableSetOf<Pair<ReceiverExecutionScope, WireUuid>>()
    private val confirmedChannelReplacementRetirements = mutableSetOf<Pair<ReceiverExecutionScope, WireUuid>>()
    private data class EofOwner(val endpoint: ReceiverEndpointIdentity, val context: ServiceIssuedPlaybackContext,
        val owner: OrdinaryPlaybackOwner, val broker: OrdinaryReceiverEofBroker)
    private val eofOwners = linkedMapOf<Pair<ReceiverEndpointIdentity, WireUuid>, EofOwner>()
    private data class OriginalChannelEof(val client: ConnectedCompanionClient, val endpoint: ReceiverEndpointIdentity,
        val original: com.ferrex.android.core.channels.ChannelSourceAction)
    private val originalChannelEofs = linkedMapOf<WireUuid, OriginalChannelEof>()
    private class DeliveryOwners(val next: ServiceOrdinaryNextEpisodeBinding, val transfer: ServiceTransferDeliveryBinding,
        val channelSource: ChannelReceiverSourceBinding?, val replacement: ServiceChannelSourceReplacementBinding)
    private val deliveryOwners = linkedMapOf<Pair<ConnectedCompanionClient, ReceiverEndpointIdentity>, DeliveryOwners>()
    init {
        host.transferResolutionRequired = { deliveryOwners.values.any { it.transfer.hasTransferringSource() } }
        host.resolveTransferForInput = {
            var resolved = true
            for (owner in deliveryOwners.values.toList()) if (owner.transfer.hasTransferringSource())
                resolved = owner.transfer.resolveSourceInput() && resolved
            resolved
        }
    }
    private data class OriginalNext(val client: ConnectedCompanionClient, val endpoint: ReceiverEndpointIdentity,
        val owner: ServiceOrdinaryNextEpisodeBinding, val delivery: CommandDelivery)
    private data class OriginalTransfer(val client: ConnectedCompanionClient, val endpoint: ReceiverEndpointIdentity,
        val owner: ServiceTransferDeliveryBinding)
    private val originalNext = linkedMapOf<WireUuid, OriginalNext>()
    private val originalTransfers = linkedMapOf<WireUuid, OriginalTransfer>()
    private data class OriginalChannelDelivery(val client: ConnectedCompanionClient, val endpoint: ReceiverEndpointIdentity,
        val owner: ServiceChannelSourceReplacementBinding, val delivery: CommandDelivery)
    private val originalChannelDeliveries = linkedMapOf<WireUuid, OriginalChannelDelivery>()
    private val supervisor: ReceiverAuthoritySupervisor = ReceiverAuthoritySupervisor(scope,
        preserveOrReleaseLocal = { same -> native?.execution?.endpoint?.let { original ->
            if (!same && !nativeOwned(original)) host.finish(authorized = false)
        } }, localPlaybackOwnedBy = nativeOwned,
        fenceRemoteControls = { native?.session?.closePublication() },
        executorFactory = { execution, facts ->
            val captured = requireNotNull(client)
            val capturedContent = content
            val owner = ordinaryOwner(execution.endpoint, execution.predecessorClosureWitness != null)
            val delivery = deliveryOwners(captured, execution.endpoint)
            val channelPredecessor = supervisor.channelSourcePredecessor(execution)
            val authorityCurrent = { current(captured, execution.endpoint) && content == capturedContent && receiverLeaseCurrent(execution) &&
                confirmedFacts?.let { it.receiver.incarnation == execution.incarnation && it.controlEpoch == execution.controlEpoch } == true }
            val session = ServiceReceiverSession(host, execution, facts, store, scope,
                authorityCurrent = authorityCurrent,
                nativeObservationEnabled = ::nativeObservationEnabled, nowMillis = now, ordinary = owner, resolvePreparedRoute = resolvePreparedRoute,
                idleOrdinaryStartAvailable = {
                    ordinarySupported() && (host.context == null || owner?.state?.value?.let { record ->
                        record.phase == com.ferrex.android.core.playback.ordinary.OrdinaryJournalPhase.Installed &&
                            (host.context as? ServiceIssuedPlaybackContext)?.issued == record.binding?.let(PlaybackContext::Ordinary)
                    } == true || channels?.receiverCheckpointAvailable(host.context?.toReceiverWireContext()) == true)
                },
                predecessor = supervisor.ordinarySourcePredecessor(execution)
                    ?: execution.predecessorClosureWitness?.let(predecessors::get),
                channels = channels, idleChannelStartAvailable = { kind -> channelSupported(kind, channelPredecessor) },
                endedPredecessor = supervisor.endedSourcePredecessor(execution),
                eofBoundaryAvailable = { eofSupported() && eofOwners.values.any { it.endpoint == execution.endpoint && it.context == host.context && it.broker.current() } },
                quiescedPredecessor = supervisor.transferSourcePredecessor(execution),
                transferAvailable = { context -> delivery != null && transferSupported(context, owner) },
                nextEpisodeAvailable = { delivery != null && nextSupported(owner) },
                channelPredecessor = channelPredecessor, destinationPredecessor = supervisor.destinationPreparationPredecessor(execution),
                channelSourceNowAvailable = { kind -> delivery != null && channelSourceNowSupported(kind, owner) },
                channelNextAvailable = { kind -> delivery != null && channelNextSupported(kind) },
                freshNextTargetAvailable = { action ->
                    delivery != null && freshNextTargetSupported(action, owner, channelPredecessor)
                },
                ordinaryChannelNowAvailable = { kind -> originalNext.size < 256 && delivery != null && owner != null && channelSupported(kind) &&
                    installedOrdinary(host.context?.toReceiverWireContext(), owner) },
                prepareOrdinaryTarget = { media ->
                    val generation = host.nativeGeneration
                    val intent = host.localMutationSequence
                    authorityCurrent() && prepareTarget(media) && authorityCurrent() &&
                        host.nativeGeneration == generation && host.localMutationSequence == intent
                })
            val created = Native(execution, captured, capturedContent, session, owner)
            actors[execution] = created
            native = created
            created.executor
        })

    private fun current(captured: ConnectedCompanionClient, endpoint: ReceiverEndpointIdentity) =
        client === captured && captured.isCurrent() && endpointCurrent() == endpoint
    private fun receiverLeaseCurrent(execution: ReceiverExecutionScope): Boolean {
        val receiver = presence ?: return false
        val capturedClock = clock ?: return false
        return receiver.incarnation == execution.incarnation && receiver.state == PresenceState.Fresh &&
            runCatching { capturedClock.deadline(receiver.expiresAt) > now() }.getOrDefault(false)
    }
    private fun ordinarySupported() = service?.let {
        it.commandLifecycle && ContextKind.Ordinary in it.contexts && ActionKind.PlaySelected in it.actions
    } == true

    private fun installedOrdinary(context: PlaybackContext?, owner: OrdinaryPlaybackOwner?) = owner?.hasInstalledContext(context) == true
    private fun transferSupported(context: PlaybackContext?, owner: OrdinaryPlaybackOwner?): Boolean =
        originalTransfers.size < 256 && service?.let { it.commandLifecycle && it.transfer && ActionKind.Transfer in it.actions } == true &&
            when (context) {
                null -> owner != null && ordinarySupported()
                is PlaybackContext.Ordinary -> installedOrdinary(context, owner)
                is PlaybackContext.FiniteChannel, is PlaybackContext.PersonalChannel ->
                    context.contextKind() in service?.contexts.orEmpty() && channels?.receiverCheckpointAvailable(context) == true
            }
    private fun nextSupported(owner: OrdinaryPlaybackOwner?): Boolean = originalNext.size < 256 && ordinarySupported() &&
        service?.actions?.contains(ActionKind.NextEpisode) == true &&
        installedOrdinary((host.context as? ServiceIssuedPlaybackContext)?.issued, owner)
    private fun channelSourceNowSupported(kind: ContextKind, owner: OrdinaryPlaybackOwner?): Boolean =
        originalChannelDeliveries.size < 256 && service?.let { it.commandLifecycle && kind in it.contexts && ActionKind.PlaySelected in it.actions } == true &&
            channels?.receiverCheckpointAvailable(host.context?.toReceiverWireContext()) == true && when (kind) {
                ContextKind.Ordinary -> owner != null && ordinarySupported()
                ContextKind.FiniteChannel, ContextKind.PersonalChannel -> channelSupported(kind)
            }
    private fun channelNextSupported(kind: ContextKind): Boolean {
        val action = when (kind) {
            ContextKind.FiniteChannel -> ActionKind.NextItem
            ContextKind.PersonalChannel -> ActionKind.NextTurn
            ContextKind.Ordinary -> return false
        }
        return originalChannelDeliveries.size < 256 && service?.let {
            it.commandLifecycle && it.queue && kind in it.contexts && action in it.actions
        } == true && channels?.receiverCheckpointAvailable(host.context?.toReceiverWireContext()) == true
    }

    private fun freshNextTargetSupported(action: Action, owner: OrdinaryPlaybackOwner?,
        predecessor: ReceiverClosedChannelSource?): Boolean = when (action) {
        Action.NextEpisode -> owner != null && ordinarySupported() &&
            service?.actions?.contains(ActionKind.NextEpisode) == true
        Action.NextItem -> service?.queue == true && service?.actions?.contains(ActionKind.NextItem) == true &&
            channelSupported(ContextKind.FiniteChannel, predecessor)
        Action.NextTurn -> service?.queue == true && service?.actions?.contains(ActionKind.NextTurn) == true &&
            channelSupported(ContextKind.PersonalChannel, predecessor)
        else -> false
    }

    private fun deliveryOwners(captured: ConnectedCompanionClient, endpoint: ReceiverEndpointIdentity): DeliveryOwners? {
        val key = captured to endpoint
        deliveryOwners[key]?.let {
            channels?.installReceiverSourceOwner(it.channelSource.takeIf { channelSourceSupported() })
            return it
        }
        val capturedClock = clock ?: return null
        if (deliveryOwners.size >= 64) return null
        val currentSession = { native?.takeIf { it.client === captured && it.execution.endpoint == endpoint }?.session }
        val installedTarget = { native?.takeIf { it.client === captured && it.execution.endpoint == endpoint }?.ordinary
            ?.takeIf { installedOrdinary(host.context?.toReceiverWireContext(), it) }?.let(installed); Unit }
        val replacement = ServiceChannelSourceReplacementBinding(endpoint, captured, supervisor, currentSession, capturedClock, now, installedTarget)
        val channelSource = channels?.let { ChannelReceiverSourceBinding(endpoint, captured, supervisor, currentSession, it,
            capturedClock, now, sourceCommitted = { original -> if (current(captured, endpoint)) {
                if (original.source.purpose == com.ferrex.android.core.channels.ChannelSourcePurpose.Eof) {
                    val operationId = WireUuid(original.source.operationId)
                    if (originalChannelEofs.size < 256 || operationId in originalChannelEofs)
                        originalChannelEofs.putIfAbsent(operationId, OriginalChannelEof(captured, endpoint, original))
                }
                channelSourceCommitted(original)
                scope.launch {
                    yield() // The source outcome may be emitted while the SDK source mutex is held.
                    if (current(captured, endpoint)) replacement.onSourceCommitted(original)
                }
            } }, sourceCaptureReady = { original -> current(captured, endpoint) && replacement.onSourceCaptureReady(original) }) }
        return DeliveryOwners(ServiceOrdinaryNextEpisodeBinding(endpoint, captured, supervisor, currentSession, capturedClock, now,
            installedTarget),
            ServiceTransferDeliveryBinding(endpoint, captured, supervisor, currentSession, capturedClock, now,
                preflight = { delivery, current, deadline -> preflight(captured, delivery, current, deadline) },
                authorityCommitted = { authority, snapshot ->
                    if (current(captured, endpoint)) { ownAuthority = authority; lastServerSnapshot = snapshot; authorityChanged() }
                },
                destinationSuccessor = { closed ->
                    val facts = readEnrollment(captured, endpoint, closed.closed.scope.incarnation)
                    if (facts == null || !current(captured, endpoint)) null else {
                        acceptEnrollment(facts.first, facts.second, facts.third)
                        if (supervisor.enroll(facts.first)) native?.session else null
                    }
                }), channelSource, replacement).also {
                deliveryOwners[key] = it
                channels?.installReceiverSourceOwner(channelSource.takeIf { channelSourceSupported() })
            }
    }

    private fun channelSupported(kind: ContextKind, predecessor: ReceiverClosedChannelSource? = null): Boolean {
        if (kind !in setOf(ContextKind.FiniteChannel, ContextKind.PersonalChannel) ||
            service?.let { it.commandLifecycle && kind in it.contexts && ActionKind.PlaySelected in it.actions } != true) return false
        val state = channels?.controller?.admittedState() ?: return false
        if (state.binding != content || !state.recoveryRestored || state.sending || state.failure != null) return false
        if (state.pending != null) {
            val original = channels.controller.sourceRecovery() ?: return false
            if (predecessor == null) return false
            val sourceAction = connectedJson.decodeFromString<ExecutionPermit>(predecessor.record.permitJson).action
            val purpose = if (sourceAction == Action.NextTurn) com.ferrex.android.core.channels.ChannelSourcePurpose.SkipTurn
                else com.ferrex.android.core.channels.ChannelSourcePurpose.Checkpoint
            if (original.record != state.pending || original.source.purpose != purpose ||
                original.source.operationId != predecessor.record.operationId.value ||
                original.source.phase !in setOf(com.ferrex.android.core.channels.ChannelSourcePhase.External, com.ferrex.android.core.channels.ChannelSourcePhase.Canonical) ||
                connectedJson.parseToJsonElement(original.identifiedObservationJson) != predecessor.source.checkpoint) return false
        }
        return state.capabilities?.let { if (kind == ContextKind.PersonalChannel) it.personalSupported else it.finiteSupported } == true
    }

    private fun eofSupported() = service?.let { it.commandLifecycle && it.queue && ContextKind.Ordinary in it.contexts &&
        setOf(ActionKind.PlaySelected, ActionKind.QueueMove, ActionKind.QueueRemove).all(it.actions::contains) } == true
    private fun channelSourceSupported() = service?.let { it.commandLifecycle && it.queue &&
        it.contexts.any { kind -> kind in setOf(ContextKind.FiniteChannel, ContextKind.PersonalChannel) } &&
        setOf(ActionKind.QueueMove, ActionKind.QueueRemove).all(it.actions::contains) } == true

    /** Original installed ordinary journal/context only; before first stream preparation can report EOF. */
    fun installOrdinaryEof(owner: OrdinaryPlaybackOwner, operationId: WireUuid, context: ServiceIssuedPlaybackContext): Boolean {
        val active = native ?: return false
        val capturedClock = clock ?: return false
        val ordinary = context.issued as? PlaybackContext.Ordinary ?: return false
        if (!eofSupported() || !current(active.client, active.execution.endpoint) || !receiverLeaseCurrent(active.execution) ||
            !active.executor.acceptsFreshScope(active.execution)) return false
        val key = active.execution.endpoint to ordinary.binding.viewingId
        val retained = eofOwners[key]
        if (retained != null) return retained.owner === owner && retained.context == context && retained.broker.current()
        if (eofOwners.size >= 256) return false
        val broker = OrdinaryReceiverEofBroker(active.execution.endpoint, active.client, supervisor,
            currentSession = { native?.takeIf { current(it.client, it.execution.endpoint) && supervisor.currentExecutor() === it.executor }?.session },
            clock = capturedClock, nowMillis = now)
        if (!owner.installServiceEofOwner(operationId, context, broker)) return false
        eofOwners[key] = EofOwner(active.execution.endpoint, context, owner, broker)
        return true
    }

    /** Exact publication replacement fences before IO, independently of continuing local ownership. */
    fun bind(next: ConnectedCompanionClient?, nextContent: ChannelBinding?, incarnation: WireUuid? = null) {
        if (client === next && content == nextContent && liveIncarnation == incarnation &&
            (next == null || bootstrap?.isActive == true || updates?.isActive == true)) return
        liveIncarnation = incarnation
        val oldEndpoint = native?.execution?.endpoint
        val endpoint = endpointCurrent().takeIf { next != null }
        bootstrap?.cancel(); updates?.cancel(); localWork?.cancel()
        pendingLocal?.takeIf { it.client !== next }?.let { retiredLocal += it; pendingLocal = null }
        native?.session?.closePublication()
        channels?.installReceiverSourceOwner(null)
        // A changed publication with the same endpoint also closes its original executor.
        if (oldEndpoint == endpoint && oldEndpoint != null) supervisor.publish(null)
        client = next; content = nextContent; legacyEnrollmentScopes = null
        clock = null; presence = null; confirmedFacts = null; service = null; ownAuthority = null; lastServerSnapshot = null
        supervisor.publish(endpoint)
        if (next == null || endpoint == null || incarnation == null) return
        bootstrap = scope.launch {
            var backoff = 1000L
            while (isActive && current(next, endpoint) && liveIncarnation == incarnation) {
                run bootstrapAttempt@ {
            val ready = supervisor.state.first { it !is ReceiverAuthorityState.Draining }
            if (ready !is ReceiverAuthorityState.EnrollmentRequired || !current(next, endpoint) || actors.size >= 64) return@bootstrapAttempt
            val started = now()
            val capabilities = (next.presenceCapabilities() as? CompanionHttpResult.Success)?.value ?: return@bootstrapAttempt
            if (!current(next, endpoint)) return@bootstrapAttempt
            clock = runCatching { CompanionServiceClock.capture(capabilities.serverTime, started, now()) }.getOrNull() ?: return@bootstrapAttempt
            service = (next.capabilities() as? CompanionHttpResult.Success)?.value ?: return@bootstrapAttempt
            if (!current(next, endpoint)) return@bootstrapAttempt
            reconcileDrained(next, ready.retirement)
            if (!current(next, endpoint)) return@bootstrapAttempt
            // A failed descriptor read is not evidence that the receiver is absent.
            val descriptor = next.currentReceiver()
            if (descriptor !is CompanionHttpResult.Success || !current(next, endpoint)) return@bootstrapAttempt
            val receiver = descriptor.value?.takeIf { it.incarnation == incarnation && it.state == PresenceState.Fresh } ?: return@bootstrapAttempt
            val facts = readEnrollment(next, endpoint, receiver.incarnation) ?: return@bootstrapAttempt
            acceptEnrollment(facts.first, facts.second, facts.third)
            if (!registerProcess(next, endpoint, facts.first, facts.third)) return@bootstrapAttempt
            attempted.clear()
            updates = scope.launch { updateLoop(next, endpoint, capabilities) }
            if (localWork?.isActive != true) {
                if (latestIntent > settledIntent) startLocalSettlement(next, facts.first)
                else if (pendingLocal == null) supervisor.enroll(facts.first)
            }
                }
                if (updates?.isActive == true) break
                delay(backoff); backoff = (backoff * 2).coerceAtMost(30_000)
            }
        }
    }

    suspend fun stopLivePlayback(request: LiveServerMessage.Execute, deadline: Long): Boolean {
        if (stopping) return false
        stopping = true
        return try { stopOwnedPlayback(request, deadline) } finally { finishStopping() }
    }
    private fun finishStopping() {
        stopping = false; authorityChanged()
        // Inputs after the captured Stop boundary still need their original settlement, never a guessed acknowledgement.
        if (latestIntent <= settledIntent || pendingStops.values.any { it.current() } || localWork?.isActive == true) return
        val captured = client ?: return
        val facts = pendingLocal?.takeIf { it.client === captured }?.facts ?: confirmedFacts ?: return
        if (current(captured, facts.endpoint)) startLocalSettlement(captured, facts)
    }
    private suspend fun stopLocalSettlementWorker() {
        val worker = localWork ?: return
        worker.cancelAndJoin()
        if (localWork === worker) localWork = null
    }
    private fun stopSupersededByInput(pending: PendingStop): Boolean {
        if (pending.current()) return false
        if (latestIntent > pending.localMutationSequence) supervisor.localMutation(latestIntent)
        native?.session?.closePublication()
        pendingStops.entries.removeAll { it.value === pending }
        return true
    }
    private suspend fun stopOwnedPlayback(request: LiveServerMessage.Execute, deadline: Long): Boolean {
        val captured = client ?: return false
        val endpoint = endpointCurrent() ?: return false
        val active = native ?: return false
        if (clock == null) return false
        if (!captured.reliableAvailable() || !current(captured, endpoint) || request.incarnation != active.execution.incarnation || now() >= deadline) return false
        val existing = pendingStops[request.id]
        val pending = if (existing != null) existing else {
            val session = request.session ?: return false
            val beforeGeneration = host.nativeGeneration
            val acknowledged = lastServerSnapshot?.takeIf { it.fence.incarnation == request.incarnation && it.fence.controlEpoch == request.controlEpoch }
            val closed = supervisor.stopCurrent(host::stopImmediately) ?: return false
            if (host.context != null || host.player != null || host.nativeGeneration <= beforeGeneration || !current(captured, endpoint)) return false
            PendingStop(endpoint, request.incarnation, session, request.controlEpoch, beforeGeneration, host.nativeGeneration,
                host.captureNativePlaybackFacts().observationRevision.takeIf { nativeObservationEnabled() },
                RetiredExecutorQuiescence(closed.witnessId, closed.executorInstanceId, closed.dispatchBarrier, closed.drainedThrough),
                acknowledged, host.localMutationSequence).also { pendingStops[request.id] = it }
        }
        // Keep the original event as pending/history, but prevent its late response from reenrolling old authority.
        stopLocalSettlementWorker()
        return settleStoppedPlayback(captured, pending, deadline)
    }

    /** The actual executor already stopped. Retry/read back only this original factual closure. */
    private suspend fun settleStoppedPlayback(captured: ConnectedCompanionClient, pending: PendingStop, deadline: Long): Boolean {
        if (!current(captured, pending.endpoint) || pending.incarnation != liveIncarnation ||
            (pending.request == null && !pending.current()) || now() >= deadline) return false
        val endpoint = pending.endpoint
        val incarnation = pending.incarnation
        val receiver = ReceiverKey(endpoint.deviceSessionId.value, incarnation.value)
        val original = pending.request ?: run {
            // Stop/Back already stopped and drained native output. Resolve the admitted public fence afterward:
            // WS may have advanced beyond the HTTP cursor, while a private allocation may be newer still.
            val admitted = if (captured.sessionProjectionAvailable()) {
                val projection = (captured.receiverPlayback(receiver, deadline - now()) as? CompanionHttpResult.Success)?.value?.projection ?: return false
                val authority = projection.authority()
                if (authority.controlEpoch != pending.controlEpoch || authority.session != pending.session) return false
                projection.observation
            } else pending.lastAcknowledged ?: return false
            if (!pending.current() || !current(captured, endpoint) || now() >= deadline ||
                admitted.fence.incarnation != incarnation || admitted.fence.controlEpoch != pending.controlEpoch ||
                admitted.fence.localGeneration > pending.beforeGeneration) return false
            val issue = CompanionRequestIdentity.issue(clock ?: return false, now())
            val snapshot = ReceiverSnapshot(1, ReceiverFence(incarnation, pending.controlEpoch + 1, pending.stoppedGeneration),
                (pending.lastAcknowledged?.sequence ?: confirmedFacts?.snapshotSequence ?: 0) + 1, null, RuntimeState.Idle, null, null, emptyList(), emptyList(), null, null,
                admitted.capabilities, pending.observationRevision)
            StoppedReceiverPlayback(1, WireUuid(issue.id), issue.issuedAt, admitted.fence, snapshot, pending.closure)
                .also { pending.request = it }
        }
        val committed = (captured.stoppedReceiver(receiver, original, deadline - now()) as? CompanionHttpResult.Success)?.value ?: return false
        if (committed.controlEpoch != original.snapshot.fence.controlEpoch || committed.session != null || committed.context != null || now() >= deadline) return false
        // The idempotent POST may return historical success. Current facts alone may replace the live frame.
        var observed: ReceiverSnapshot? = null
        val authority = (readPlaybackAuthority(captured, receiver, deadline - now()) { observed = it } as? CompanionHttpResult.Success)?.value ?: return false
        if (authority.controlEpoch < committed.controlEpoch || authority.session != null || authority.context != null ||
            !current(captured, endpoint) || observed?.let { it.fence.localGeneration != pending.stoppedGeneration || it.context != null || it.state != RuntimeState.Idle } == true) return false
        if (now() >= deadline) { wake(); return false }
        val enrolled = readEnrollment(captured, endpoint, incarnation, deadline - now()) ?: return false
        if (enrolled.first.controlEpoch != authority.controlEpoch || !current(captured, endpoint)) return false
        stopLocalSettlementWorker()
        if (!current(captured, endpoint) || now() >= deadline ||
            !supervisor.confirmStoppedLocalIntent(pending.closure.witnessId, pending.localMutationSequence)) return false
        pendingLocal?.takeIf { it.client === captured && it.facts.endpoint == endpoint &&
            it.facts.receiver.incarnation == incarnation && it.facts.controlEpoch < authority.controlEpoch &&
            it.target <= pending.localMutationSequence }?.let { retiredLocal += it; pendingLocal = null }
        val facts = enrolled.first.copy(settledLocalIntentSequence = pending.localMutationSequence)
        acceptEnrollment(facts, enrolled.second, enrolled.third)
        settledIntent = maxOf(settledIntent, pending.localMutationSequence)
        // A later human input owns the next settlement and live frame, including during executor initialization.
        if (stopSupersededByInput(pending)) return false
        val existing = supervisor.state.value as? ReceiverAuthorityState.Enrolled
        if (!(existing?.facts?.controlEpoch == facts.controlEpoch && existing.facts.receiver.incarnation == incarnation) && !supervisor.enroll(facts)) return false
        if (stopSupersededByInput(pending)) return false
        ownAuthority = authority
        // This retains the original HTTP cursor, never the server's independent canonical projection counter.
        lastServerSnapshot = original.snapshot.takeIf { it.fence.controlEpoch == facts.controlEpoch }
        processLease?.takeIf { it.held }?.record(endpoint, ReceiverFence(incarnation, facts.controlEpoch, host.nativeGeneration))
        pendingStops.entries.removeAll { it.value === pending }
        authorityChanged(); wake()
        return true
    }

    private suspend fun registerProcess(captured: ConnectedCompanionClient, endpoint: ReceiverEndpointIdentity,
        facts: ReceiverEnrollmentFacts, serviceClock: CompanionServiceClock): Boolean {
        if (!captured.reliableAvailable()) return true
        val lease = processLease?.takeIf { it.held } ?: return false
        val receiver = ReceiverKey(endpoint.deviceSessionId.value, facts.receiver.incarnation.value)
        val registration = executorRegistrations.getOrPut(facts.receiver.incarnation) {
            val issue = CompanionRequestIdentity.issue(serviceClock, now())
            RegisterReceiverExecutor(WireUuid(issue.id), issue.issuedAt, lease.registrationExecutorId(facts.receiver.incarnation),
                passiveQuiescenceVersion = 1.takeIf { captured.passiveQuiescenceAvailable() })
        }
        // Store this process identity before its registration can have an unknown response.
        lease.record(endpoint, ReceiverFence(facts.receiver.incarnation, facts.controlEpoch, host.nativeGeneration))
        if (captured.registerReceiverExecutor(receiver, registration) !is CompanionHttpResult.Success || !current(captured, endpoint)) return false
        val authority = readPlaybackAuthority(captured, receiver)
        if (authority is CompanionHttpResult.Success && current(captured, endpoint)) {
            ownAuthority = authority.value; authorityChanged()
        }
        return true
    }

    /** Historical closure retries must not suppress this exclusively owned runtime's factual idle state.
     * Admission remains server-fenced until original predecessor outcomes reconcile. */
    private suspend fun reconcilePreviousProcesses(captured: ConnectedCompanionClient, endpoint: ReceiverEndpointIdentity) {
        if (!captured.reliableControllerAvailable() || !current(captured, endpoint)) return
        val lease = processLease?.takeIf { it.held } ?: return
        val facts = confirmedFacts ?: return
        val serviceClock = clock ?: return
        val receiver = ReceiverKey(endpoint.deviceSessionId.value, facts.receiver.incarnation.value)
        val retained = lease.predecessors(endpoint)
        val evidence = if (retained.any { it.registration.deviceSessionId == null || it.latestClosure() != null || it.reconciliations.isNotEmpty() })
            legacyEnrollmentScopes ?: runCatching { store.retainedEnrollments(endpoint) }.getOrDefault(emptyMap()).also { legacyEnrollmentScopes = it }
        else emptyMap()
        lease.backfillEnrollments(endpoint, evidence)
        for (predecessor in lease.closurePredecessors(endpoint, evidence)) {
            val previous = predecessor.registration
            if (previous.incarnation == facts.receiver.incarnation || previous.processInstanceId == lease.processInstanceId || previous.incarnation in closedProcesses) continue
            val retained = lease.closureForEnrollment(endpoint, predecessor, evidence)
            val closure = retained?.request() ?: run {
                val issue = CompanionRequestIdentity.issue(serviceClock, now())
                val request = ClosePreviousExecutor(1, WireUuid(issue.id), issue.issuedAt, previous.incarnation, previous.pendingExpected ?: previous.expected,
                    lease.registrationExecutorId(facts.receiver.incarnation), lease.closureProof(previous, WireUuid(issue.id)))
                if (predecessor.latestClosure() == null) lease.captureClosure(endpoint, previous.incarnation, facts.receiver.incarnation, request).request()
                else lease.captureScopedClosure(endpoint, previous.incarnation, facts.receiver.incarnation, request, evidence).request()
            }
            val retired = if (retained == null || retained.currentIncarnation == facts.receiver.incarnation) {
                (captured.closePreviousExecutor(receiver, closure) as? CompanionHttpResult.Success)?.value
            } else reconcileProcessClosure(captured, endpoint, receiver, lease, predecessor, serviceClock)
            if (retired == null || !current(captured, endpoint)) return
            lease.retire(endpoint, previous.incarnation, retired)
            closedProcesses += previous.incarnation
        }
    }

    private suspend fun reconcileProcessClosure(captured: ConnectedCompanionClient, endpoint: ReceiverEndpointIdentity, receiver: ReceiverKey,
        lease: ReceiverProcessLease, predecessor: ReceiverProcessLease.Predecessor, serviceClock: CompanionServiceClock): ExecutorClosureFacts? {
        val original = lease.closureForEnrollment(endpoint, predecessor, legacyEnrollmentScopes.orEmpty()) ?: return null
        val previous = predecessor.registration.incarnation
        val currentIncarnation = WireUuid(receiver.incarnation)
        fun issue(replacement: ClosePreviousExecutor?): ReconcileExecutorClosure {
            val saved = lease.predecessors(endpoint).single { it.registration.incarnation == previous }.reconciliations.lastOrNull {
                it.currentIncarnation == currentIncarnation && it.request().originalEndpointIncarnation == original.currentIncarnation &&
                    it.request().originalRequest == original.request() && it.request().replacement == replacement }
            if (saved != null) return saved.request()
            val issued = CompanionRequestIdentity.issue(serviceClock, now())
            val request = ReconcileExecutorClosure(WireUuid(issued.id), issued.issuedAt, original.currentIncarnation, original.request(), replacement)
            return lease.captureReconciliation(endpoint, previous, currentIncarnation, request).request()
        }
        val first = issue(null)
        when (val result = captured.reconcilePreviousExecutor(receiver, first)) {
            is CompanionHttpResult.Failure -> return null
            is CompanionHttpResult.Success -> when (val reply = result.value) {
                is ExecutorClosureReconciliation.Facts -> return reply.facts
                is ExecutorClosureReconciliation.Fenced -> lease.confirmReconciliationFence(endpoint, previous, first.requestId)
            }
        }
        if (!current(captured, endpoint) || !lease.held) return null
        val linked = lease.predecessors(endpoint).single { it.registration.incarnation == previous }.linkedClosures.lastOrNull {
            it.currentIncarnation == currentIncarnation } ?: run {
            val issued = CompanionRequestIdentity.issue(serviceClock, now())
            val old = original.request(); val proof = old.proof as ExecutorClosureProof.ExclusiveProcessLock
            val request = old.copy(requestId = WireUuid(issued.id), issuedAt = issued.issuedAt,
                executorInstanceId = lease.registrationExecutorId(currentIncarnation), proof = lease.closureProof(predecessor.registration, proof.witnessId))
            lease.captureLinkedClosure(endpoint, previous, currentIncarnation, request)
        }
        val second = issue(linked.request())
        return when (val result = captured.reconcilePreviousExecutor(receiver, second)) {
            is CompanionHttpResult.Failure -> null
            is CompanionHttpResult.Success -> (result.value as? ExecutorClosureReconciliation.Facts)?.facts
        }
    }

    private suspend fun readEnrollment(captured: ConnectedCompanionClient, endpoint: ReceiverEndpointIdentity,
        incarnation: WireUuid, timeoutMillis: Long = 5_000): Triple<ReceiverEnrollmentFacts, ReceiverEnrollment, CompanionServiceClock>? {
        val started = now()
        val reply = (captured.enrollment(incarnation, timeoutMillis) as? CompanionHttpResult.Success)?.value ?: return null
        if (!current(captured, endpoint) || reply.receiver.state != PresenceState.Fresh) return null
        val observedClock = runCatching { CompanionServiceClock.capture(reply.serverTime, started, now()) }.getOrNull() ?: return null
        if (observedClock.deadline(reply.receiver.expiresAt) <= now()) return null
        return Triple(ReceiverEnrollmentFacts.captured(endpoint, reply, settledIntent), reply, observedClock)
    }
    private fun acceptEnrollment(facts: ReceiverEnrollmentFacts, value: ReceiverEnrollment, receiptClock: CompanionServiceClock) {
        confirmedFacts = facts; presence = value.receiver; clock = receiptClock
        retainEnrollment(value, receiptClock)
    }

    /** Always fences synchronously before the setter, including pending initialization/drain. */
    fun localMutation(sequence: Long) {
        latestIntent = maxOf(latestIntent, sequence)
        if (stopping) return
        supervisor.localMutation(sequence)
        native?.session?.closePublication()
        if (pendingLocal != null || localWork?.isActive == true) return
        val captured = client ?: return
        val facts = confirmedFacts ?: return
        startLocalSettlement(captured, facts)
    }
    /** Explicit recovery keeps the original event bytes; it never replaces them with the newest intent. */
    fun retryLocalSettlement(): Boolean {
        if (localWork?.isActive == true) return false
        val original = pendingLocal ?: return false
        if (!current(original.client, original.facts.endpoint)) return false
        startLocalSettlement(original.client, original.facts)
        return true
    }
    private fun startLocalSettlement(captured: ConnectedCompanionClient, initial: ReceiverEnrollmentFacts) {
        localWork = scope.launch {
            var facts = initial
            while (latestIntent > settledIntent && current(captured, facts.endpoint)) {
                val original = pendingLocal ?: PendingLocal(captured, facts, latestIntent,
                    LocalSupersession(facts.controlEpoch, Math.addExact(facts.localSequence, 1))).also { pendingLocal = it }
                if (original.client !== captured || original.facts.endpoint != facts.endpoint) return@launch
                if (original.acceptedEpoch == null) {
                    val posted = (captured.localEvent(original.facts.receiver.incarnation, original.request) as? CompanionHttpResult.Success)?.value ?: return@launch
                    original.acceptedEpoch = posted
                }
                val confirmed = readEnrollment(captured, facts.endpoint, original.facts.receiver.incarnation) ?: return@launch
                if (confirmed.first.controlEpoch != original.acceptedEpoch || confirmed.first.localSequence != original.request.localSequence) return@launch
                val authority = if (captured.reliableControllerAvailable()) {
                    // The session projection contains the last published native epoch. It must
                    // remain old until this settlement opens publication; reading it here would
                    // wait for our own withheld observation. Read current authority instead.
                    (captured.receiverAuthorityAfterLocalEvent(ReceiverKey(facts.endpoint.deviceSessionId.value, facts.receiver.incarnation.value),
                        requireNotNull(original.acceptedEpoch)) as? CompanionHttpResult.Success)?.value
                        ?.takeIf { it.controlEpoch == confirmed.first.controlEpoch } ?: return@launch
                } else null
                if (!current(captured, facts.endpoint) || pendingLocal !== original) return@launch
                facts = confirmed.first.copy(settledLocalIntentSequence = original.target)
                if (authority != null) ownAuthority = authority
                settledIntent = original.target; pendingLocal = null
                acceptEnrollment(facts, confirmed.second, confirmed.third)
                if (latestIntent != settledIntent) continue
                val ready = supervisor.state.first { it !is ReceiverAuthorityState.Draining }
                if (ready !is ReceiverAuthorityState.EnrollmentRequired || !current(captured, facts.endpoint)) return@launch
                supervisor.enroll(facts)
                authorityChanged()
            }
        }
    }

    private suspend fun updateLoop(captured: ConnectedCompanionClient, endpoint: ReceiverEndpointIdentity, capabilities: PresenceCapabilities) {
        var deliveryWake = true
        var after = 0L
        var transferAfter = 0L
        var transferIncarnation: WireUuid? = null
        var lastPublished: Pair<ReceiverExecutionScope, Long>? = null
        var heartbeatAt = now() + capabilities.heartbeatSeconds * 1000
        var historyAt = now() + 5000
        while (scope.isActive && current(captured, endpoint)) {
            if (stopping) { delay(20); continue }
            val active = native
            val enrolled = supervisor.state.value as? ReceiverAuthorityState.Enrolled
            if (active != null && active.client === captured && enrolled?.facts?.controlEpoch == active.execution.controlEpoch &&
                enrolled.facts.receiver.incarnation == active.execution.incarnation && receiverLeaseCurrent(active.execution)) {
                active.ordinary?.let { owner ->
                    installed(owner)
                    val actual = host.context as? ServiceIssuedPlaybackContext
                    val record = owner.state.value
                    if (actual != null && record != null && (actual.issued as? PlaybackContext.Ordinary)?.binding == record.binding)
                        installOrdinaryEof(owner, record.operationId, actual)
                }
                active.session.refreshPosition()
                val snapshot = if (nativePublicationWithheld()) null else active.session.publicationSnapshot()
                if (snapshot != null && (lastPublished?.first != active.execution || snapshot.sequence > (lastPublished?.second ?: 0))) {
                    if (captured.reliableControllerAvailable()) processLease?.takeIf { it.held }?.publicationIntent(endpoint, snapshot.fence)
                    if (captured.publish(active.execution.incarnation, snapshot) is CompanionHttpResult.Success) {
                        lastPublished = active.execution to snapshot.sequence
                        lastServerSnapshot = snapshot
                        if (captured.reliableControllerAvailable()) {
                            processLease?.takeIf { it.held }?.record(endpoint, snapshot.fence)
                            val authority = readPlaybackAuthority(captured, ReceiverKey(endpoint.deviceSessionId.value, active.execution.incarnation.value))
                            if (authority is CompanionHttpResult.Success && current(captured, endpoint)) {
                                ownAuthority = authority.value; authorityChanged()
                            }
                        }
                    }
                }
                val page = if (deliveryWake) (captured.receiverEvents(active.execution.incarnation, after) as? CompanionHttpResult.Success)?.value else null
                if (page != null && current(captured, endpoint)) {
                    for (delivery in page.events) {
                        if (delivery.receipt.action is Action.Play || delivery.receipt.action is Action.Pause ||
                            delivery.receipt.action is Action.Seek || delivery.receipt.action is Action.SetVolume ||
                            delivery.receipt.action is Action.SetMuted || delivery.receipt.action is Action.SelectAudio ||
                            delivery.receipt.action is Action.SelectSubtitle) continue
                        if (delivery.receipt.action == Action.NextEpisode || delivery.channelSourceDelivery() || delivery.ordinaryChannelDelivery()) {
                            native?.takeIf { it.client === captured && it.execution.endpoint == endpoint }?.let { processDelivery(it, delivery) }
                            continue
                        }
                        if (delivery.receipt.execution != Execution.Pending || delivery.receipt.operationId in attempted) continue
                        if (attempted.size >= 256) return
                        attempted += delivery.receipt.operationId
                        processDelivery(active, delivery)
                    }
                    after = page.nextSequence
                }
                val transferNative = native?.takeIf { it.client === captured && it.execution.endpoint == endpoint }
                if (deliveryWake && service?.transfer == true && transferNative != null && receiverLeaseCurrent(transferNative.execution)) {
                    if (transferIncarnation != transferNative.execution.incarnation) {
                        transferIncarnation = transferNative.execution.incarnation; transferAfter = 0L
                    }
                    val transfers = (captured.transferEvents(ReceiverKey(endpoint.deviceSessionId.value, transferNative.execution.incarnation.value),
                        transferAfter) as? CompanionHttpResult.Success)?.value
                    if (transfers != null && current(captured, endpoint)) {
                        val owner = deliveryOwners(captured, endpoint)?.transfer
                        for (event in transfers.events) {
                            if (owner == null || originalTransfers.size >= 256 && event.delivery.endpointOperationId !in originalTransfers) continue
                            originalTransfers.putIfAbsent(event.delivery.endpointOperationId, OriginalTransfer(captured, endpoint, owner))
                            owner.onDelivery(event.delivery)
                        }
                        transferAfter = maxOf(transferAfter, transfers.nextSequence)
                    }
                }
            }
            val awaiting = supervisor.state.value as? ReceiverAuthorityState.EnrollmentRequired
            val closedSource = awaiting?.retirement?.takeIf { it.scope.endpoint == endpoint }
            if (closedSource != null && bootstrap?.isActive != true && pendingLocal == null && localWork?.isActive != true &&
                latestIntent == settledIntent && actors.size < 64) {
                val successorScope = closedSource.scope.copy(predecessorClosureWitness = closedSource.witnessId)
                val actualPredecessor = supervisor.endedSourcePredecessor(successorScope) != null ||
                    supervisor.ordinarySourcePredecessor(successorScope) != null || supervisor.transferSourcePredecessor(successorScope) != null ||
                    supervisor.channelSourcePredecessor(successorScope) != null ||
                    predecessors.containsKey(closedSource.witnessId)
                if (actualPredecessor) {
                    val own = readEnrollment(captured, endpoint, closedSource.scope.incarnation)
                    if (own != null) {
                        acceptEnrollment(own.first, own.second, own.third)
                        supervisor.enroll(own.first) // Actual own facts and original drain only; no playback/permit recovery.
                    }
                }
            }
            if (now() >= historyAt) {
                pendingStops.values.firstOrNull { it.current() }?.let { pending ->
                    stopping = true
                    try { settleStoppedPlayback(captured, pending, now() + 5_000) }
                    finally { finishStopping() }
                }
                reconcilePreviousProcesses(captured, endpoint)
                for (actor in actors.values.toList()) reconcileFacts(captured, actor)
                historyAt = now() + 5000
            }
            presence?.let { receiver -> if (now() >= heartbeatAt) {
                val beat = captured.currentReceiver()
                if (beat is CompanionHttpResult.Success && current(captured, endpoint)) presence = beat.value
                heartbeatAt = now() + capabilities.heartbeatSeconds * 1000
            } }
            deliveryWake = withTimeoutOrNull(1000) { notifications.receive(); true } ?: false
        }
    }

    private suspend fun processDelivery(active: Native, delivery: CommandDelivery) {
        val captured = active.client
        if (!current(captured, active.execution.endpoint) || !receiverLeaseCurrent(active.execution) || supervisor.currentExecutor() !== active.executor) return
        if (delivery.channelSourceDelivery()) {
            val owner = deliveryOwners(captured, active.execution.endpoint)?.replacement ?: return
            if (originalChannelDeliveries.size >= 256 && delivery.receipt.operationId !in originalChannelDeliveries) return
            originalChannelDeliveries.putIfAbsent(delivery.receipt.operationId, OriginalChannelDelivery(captured, active.execution.endpoint, owner, delivery))
            owner.onDelivery(delivery)
            return
        }
        if (delivery.receipt.action == Action.NextEpisode || delivery.ordinaryChannelDelivery()) {
            val owner = deliveryOwners(captured, active.execution.endpoint)?.next ?: return
            if (originalNext.size >= 256 && delivery.receipt.operationId !in originalNext) return
            originalNext.putIfAbsent(delivery.receipt.operationId, OriginalNext(captured, active.execution.endpoint, owner, delivery))
            owner.onDelivery(delivery)
            return
        }
        if (captured.acknowledgeReceiverDelivery(delivery) !is CompanionHttpResult.Success) return
        val action = delivery.receipt.action
        val ordinaryNow = action is Action.PlaySelected && action.placement == WirePlacement.Now && action.target is StartTarget.OrdinaryMedia
        val channelKind = action.channelStartContext()
        val channelNow = channelKind != null && delivery.receipt.expected.context == null && channelSupported(channelKind)
        if (ordinaryNow) {
            val target = (action as Action.PlaySelected).target as StartTarget.OrdinaryMedia
            val localIntent = host.localMutationSequence
            if (!prepareTarget(target.mediaId) || !current(captured, active.execution.endpoint) ||
                supervisor.currentExecutor() !== active.executor || host.localMutationSequence != localIntent) return
            active.session.refreshPosition()
        }
        var allocated: ReceiverAuthorizationSnapshot? = null
        if ((ordinaryNow || channelNow) && delivery.receipt.expected.context == null) {
            val allocation = active.session.allocateIdle(delivery) ?: return
            allocated = active.session.authorizationSnapshot()?.takeIf { it.snapshot == allocation } ?: return
        }
        val actual = allocated ?: active.session.authorizationSnapshot() ?: return
        val fresh = if (channelNow) {
            when (val reply = (captured.authorizeChannelStart(delivery, actual.snapshot) as? CompanionHttpResult.Success)?.value) {
                is ChannelStartResult.Prepared -> reply.authorization
                is ChannelStartResult.Facts -> { unissuedChannelFacts[delivery.receipt.operationId] = reply.reply; null }
                null -> null
            }
        } else {
            val response = when {
                ordinaryNow -> captured.authorizeOrdinaryPlayNow(delivery, actual.snapshot)
                else -> captured.authorizeReceiver(delivery, actual.snapshot)
            }
            (response as? CompanionHttpResult.Success)?.value
        }
        if (fresh == null) { allocated?.let { releaseAllocation(active, it) }; return }
        if (channelNow) {
            val media = when (val prepared = fresh.permit.prepared) {
                is PreparedPlayback.FiniteChannel -> prepared.ticket.mediaId
                is PreparedPlayback.PersonalChannel -> prepared.ticket.mediaId
                else -> return
            }
            if (!prepareTarget(media) || !current(captured, active.execution.endpoint) ||
                supervisor.currentExecutor() !== active.executor || host.localMutationSequence != actual.localMutationSequence ||
                active.session.authorizationSnapshot()?.snapshot?.fence != actual.snapshot.fence) return
        }
        val deadline = runCatching { requireNotNull(clock).deadline(fresh.permit.expiresAt) }.getOrNull() ?: return
        val record = active.session.enqueueFresh(fresh, actual, deadline).await() ?: return
        if (fresh.purpose == ReceiverAuthorizationPurpose.OrdinarySourceQuiesce && record.sourceClosureJson != null) {
            replaceOrdinary(active, delivery, fresh.permit, record)
        } else reportNative(active, delivery, fresh.permit, record)
    }
    private fun CommandDelivery.channelSourceDelivery() = receipt.expected.context.isChannelSource() &&
        ((receipt.action as? Action.PlaySelected)?.placement == WirePlacement.Now ||
            receipt.action.channelNextContext(receipt.expected.context) != null)
    private fun CommandDelivery.ordinaryChannelDelivery() = receipt.expected.context is PlaybackContext.Ordinary &&
        receipt.action.channelStartContext() != null
    private fun releaseAllocation(active: Native, allocated: ReceiverAuthorizationSnapshot) {
        if (current(active.client, active.execution.endpoint) && host.context == null &&
            host.nativeGeneration == allocated.snapshot.fence.localGeneration && host.localMutationSequence == allocated.localMutationSequence)
            host.finish(authorized = false)
    }

    private suspend fun replaceOrdinary(source: Native, delivery: CommandDelivery, permit: ExecutionPermit, record: ReceiverExecutionRecord) {
        val captured = source.client
        val closure = connectedJson.decodeFromString<ReceiverOrdinarySourceClosure>(requireNotNull(record.sourceClosureJson))
        val closed = supervisor.closeOrdinarySource(record.executionId) ?: return
        if (!current(captured, source.execution.endpoint)) return
        predecessors[closed.witnessId] = closed to record.executionId
        val facts = readEnrollment(captured, source.execution.endpoint, source.execution.incarnation) ?: return
        acceptEnrollment(facts.first, facts.second, facts.third)
        if (!supervisor.enroll(facts.first)) return
        val successor = native?.takeIf { it.execution.predecessorClosureWitness == closed.witnessId } ?: return
        successor.session.allocateReplacement(closed, record.executionId) ?: return
        val actual = successor.session.authorizationSnapshot() ?: return
        val identity = CompanionRequestIdentity.issue(requireNotNull(clock), now())
        val request = AuthorizeOrdinaryReplacement(1, WireUuid(identity.id), identity.issuedAt, record.executionId,
            closure.source_snapshot, RetiredExecutorQuiescence(closed.witnessId, closed.executorInstanceId, closed.dispatchBarrier, closed.drainedThrough),
            buildJsonObject { put("kind", "ordinary"); put("request", connectedJson.encodeToJsonElement(closure.stopped)) }, actual.snapshot)
        val original = successor.executor.captureOrdinaryReplacementAuthorization(closed, record.executionId, actual,
            connectedJson.encodeToString(request)) ?: return
        when (val response = (captured.authorizeOrdinaryReplacement(delivery, permit, original.body) as? CompanionHttpResult.Success)?.value) {
            is OrdinaryReplacementResult.Prepared -> {
                if (successor.executor.captureOrdinaryReplacementResult(original, response.authorization.permitJson, response.receipt) == null) return
                if (!source.session.confirmReplacementSourceClosed(record, response.receipt)) return
                val fresh = response.authorization
                val media = (fresh.permit.prepared as? PreparedPlayback.Ordinary)?.binding?.mediaId ?: return
                if (!prepareTarget(media) || !current(captured, successor.execution.endpoint) ||
                    supervisor.currentExecutor() !== successor.executor || host.localMutationSequence != actual.localMutationSequence ||
                    successor.session.authorizationSnapshot()?.snapshot?.fence != actual.snapshot.fence) return
                val deadline = runCatching { requireNotNull(clock).deadline(fresh.permit.expiresAt) }.getOrNull() ?: return
                val loaded = successor.session.enqueueFresh(fresh, actual, deadline, replacement = original).await() ?: return
                reportNative(successor, delivery, fresh.permit, loaded)
            }
            is OrdinaryReplacementResult.Facts -> {
                if (response.receipt.reason in ordinaryReplacementReasons)
                    source.session.confirmReplacementSourceClosed(record, response.receipt)
                unissuedReplacementFacts[record.operationId] = response
            }
            null -> Unit // Forced original phase metadata stays unknown; no new POST/load/BeforeEffect witness.
        }
    }

    private suspend fun reportNative(active: Native, delivery: CommandDelivery, permit: ExecutionPermit, record: ReceiverExecutionRecord) {
        if (permit.prepared is PreparedPlayback.Ordinary) active.ordinary?.let(installed)
        if (record.stage == ReceiverExecutionStage.Observed && record.observedPacketJson != null) {
            val packet = connectedJson.decodeFromString<ReceiverObservedPacket>(record.observedPacketJson)
            val receipt = active.client.observeReceiver(delivery, permit, ObservedCommand(packet.execution_id, packet.progress, packet.effect, packet.snapshot))
            if (receipt is CompanionHttpResult.Success) {
                if (packet.effect is ObservedEffect.Started && current(active.client, active.execution.endpoint))
                    active.session.confirmStarted(record, receipt.value)
                else active.executor.mergeFactualReceipt(record.executionId, receipt.value)
            }
        } else {
            val kind = if (record.stage == ReceiverExecutionStage.RetiredBeforeDispatch) FailureKind.BeforeEffect else FailureKind.Unknown
            val receipt = active.client.reportReceiverFailure(delivery, permit, kind)
            if (receipt is CompanionHttpResult.Success) active.executor.mergeFactualReceipt(record.executionId, receipt.value)
        }
    }

    private suspend fun reconcileFacts(captured: ConnectedCompanionClient, actor: Native) {
        val records = store.read(actor.execution).records
        for (record in records) {
            if (record.authorizationKind == ReceiverAuthorizationKind.ChannelSource) {
                // A native row proves this retained owner already attempted its source phase; repeated delivery is factual only.
                originalChannelDeliveries[record.operationId]?.takeIf { current(it.client, it.endpoint) }?.let {
                    it.owner.onDelivery(it.delivery)
                }
                continue
            }
            if (captured.authority.serverAuthSessionId != actor.execution.endpoint.serverAuthSessionId.value &&
                record.retirementBodyJson != null && (actor.execution to record.executionId) !in confirmedProtocolRetirements &&
                record.authorizationKind in setOf(ReceiverAuthorizationKind.QueueBoundary,
                    ReceiverAuthorizationKind.TransferSource, ReceiverAuthorizationKind.TransferDestination)) {
                repairProtocolRetirement(captured, actor, record)
                continue
            }
            if (record.authorizationKind in setOf(ReceiverAuthorizationKind.TransferSource, ReceiverAuthorizationKind.TransferDestination)) {
                val original = record.transferRequest ?: continue
                val delivery = original.delivery()
                if (captured.authority.serverAuthSessionId == actor.execution.endpoint.serverAuthSessionId.value) {
                    val receipt = (captured.receiverTransferFacts(actor.execution.endpoint.serverOrigin, actor.execution.endpoint.serverAuthSessionId,
                        delivery) as? CompanionHttpResult.Success)?.value
                    if (receipt != null) actor.executor.mergeFactualTransferReceipt(record.executionId, receipt)
                } else {
                    val facts = (captured.retiredTransferEndpointFacts(actor.execution.endpoint.serverOrigin, actor.execution.endpoint.serverAuthSessionId,
                        delivery.request, original.role) as? CompanionHttpResult.Success)?.value
                    if (facts != null) actor.executor.mergeRetiredTransferFacts(record.executionId, facts)
                }
                continue
            }
            if (record.authorizationKind == ReceiverAuthorizationKind.TransferReturn) {
                // Compensation is a distinct native execution. Read only its original transfer facts;
                // never decode the saved return permit as a generic command or reacquire it.
                if (captured.authority.serverAuthSessionId == actor.execution.endpoint.serverAuthSessionId.value) {
                    val original = record.returnRequest?.delivery() ?: continue
                    val facts = (captured.receiverTransferFacts(actor.execution.endpoint.serverOrigin,
                        actor.execution.endpoint.serverAuthSessionId, original) as? CompanionHttpResult.Success)?.value
                    if (facts != null) actor.executor.mergeFactualTransferReceipt(record.executionId, facts)
                }
                continue
            }
            val expected = record.originalExpected ?: continue
            if (record.authorizationKind == ReceiverAuthorizationKind.QueueBoundary) {
                val originals = (captured.recoverQueueBoundaries() as? CompanionHttpResult.Success)?.value.orEmpty()
                val original = originals.singleOrNull { it.operationId == record.operationId &&
                    record.boundaryRequest?.original() == it.original }
                if (original != null) {
                    if (captured.authority.serverAuthSessionId == actor.execution.endpoint.serverAuthSessionId.value) {
                        val receipt = (captured.queueBoundaryFacts(original) as? CompanionHttpResult.Success)?.value
                        if (receipt != null) actor.executor.mergeFactualBoundaryReceipt(record.executionId, receipt)
                    } else {
                        val facts = (captured.retiredQueueBoundaryFacts(original) as? CompanionHttpResult.Success)?.value
                        if (facts != null) actor.executor.mergeRetiredBoundaryFacts(record.executionId, facts)
                    }
                }
                continue // Original typed facts only; native retirement never uses a generic command permit.
            }
            val permit = connectedJson.decodeFromString<ExecutionPermit>(record.permitJson)
            if (captured.authority.serverAuthSessionId == actor.execution.endpoint.serverAuthSessionId.value) {
                val facts = captured.receiverReceipt(actor.execution.endpoint.serverOrigin, actor.execution.endpoint.serverAuthSessionId, expected, permit)
                if (facts is CompanionHttpResult.Success) {
                    if (record.sourceClosureJson != null && facts.value.reason in ordinaryReplacementReasons)
                        actor.session.confirmReplacementSourceClosed(record, facts.value)
                    actor.executor.mergeFactualReceipt(record.executionId, facts.value)
                }
            } else {
                val facts = captured.retiredReceiverFacts(actor.execution.endpoint.serverOrigin, actor.execution.endpoint.serverAuthSessionId, expected, permit)
                if (facts is CompanionHttpResult.Success) {
                    if (record.sourceClosureJson != null && facts.value.lastReceipt.reason in ordinaryReplacementReasons)
                        actor.session.confirmReplacementSourceClosed(record, facts.value.lastReceipt)
                    actor.executor.mergeRetiredRecoveryFacts(record.executionId, facts.value)
                }
            }
        }
        if (captured.authority.serverAuthSessionId != actor.execution.endpoint.serverAuthSessionId.value) {
            val origins = (captured.recoverQueueBoundaries() as? CompanionHttpResult.Success)?.value.orEmpty()
            for (metadata in store.read(actor.execution).queueBoundaries) {
                if (metadata.retirementJson == null || (actor.execution to metadata.operationId) in confirmedBoundaryRetirements) continue
                val original = origins.singleOrNull { it.operationId == metadata.operationId && it.original == metadata.original() } ?: continue
                val readback = (captured.retiredQueueBoundaryFacts(original) as? CompanionHttpResult.Success)?.value
                repairBoundaryRetirement(captured, actor, metadata, original, readback)
            }
            for (metadata in store.read(actor.execution).transfers) {
                if (metadata.retirementJson == null || (actor.execution to metadata.endpointOperationId) in confirmedTransferRetirements) continue
                val readback = (captured.retiredTransferEndpointFacts(actor.execution.endpoint.serverOrigin,
                    actor.execution.endpoint.serverAuthSessionId, metadata.delivery().request, metadata.role) as? CompanionHttpResult.Success)?.value
                repairTransferRetirement(captured, actor, metadata, readback)
            }
            for (metadata in store.read(actor.execution).replacementRequests) {
                if ((actor.execution to metadata.operationId) in confirmedReplacementRetirements && metadata.sourceSettledReceipt != null) continue
                val refreshed = refreshRetiredOrdinaryChannelFacts(captured, actor, metadata)
                if (refreshed.retirement == null || (actor.execution to refreshed.operationId) in confirmedReplacementRetirements) continue
                repairReplacementRetirement(captured, actor, refreshed)
            }
            for (metadata in store.read(actor.execution).channelReplacements) {
                if (metadata.retiredSourceSettled && ((actor.execution to metadata.operationId) in confirmedChannelReplacementRetirements ||
                        metadata.retiredFacts?.outcome in channelNoLoadOutcomes)) continue
                val refreshed = refreshRetiredChannelFacts(captured, actor, metadata)
                if (refreshed.retirement == null || (actor.execution to refreshed.operationId) in confirmedChannelReplacementRetirements) continue
                repairChannelReplacementRetirement(captured, actor, refreshed)
            }
        }
    }
    private suspend fun refreshRetiredChannelFacts(captured: ConnectedCompanionClient, actor: Native,
        metadata: ReceiverChannelReplacementRequest): ReceiverChannelReplacementRequest {
        val original = metadata.factualCapture() ?: return metadata
        val reply = (captured.retiredChannelSourceReplacementFacts(original, metadata.currentFacts)
            as? CompanionHttpResult.Success)?.value ?: return metadata
        return persistRetiredChannelReplacementFacts(store, actor.execution, metadata.operationId, reply) ?: metadata
    }
    private suspend fun refreshRetiredOrdinaryChannelFacts(captured: ConnectedCompanionClient, actor: Native,
        metadata: ReceiverReplacementAuthorizationRequest): ReceiverReplacementAuthorizationRequest {
        val original = metadata.factualCapture() ?: return metadata
        val reply = (captured.retiredChannelSourceReplacementFacts(original, metadata.currentFacts)
            as? CompanionHttpResult.Success)?.value ?: return metadata
        val retained = persistRetiredOrdinaryChannelReplacementFacts(store, actor.execution, metadata.operationId, reply) ?: return metadata
        if (retained.sourceSettledReceipt != null) return retained
        val sourceActor = actors[retained.sourceScope] ?: return retained
        val source = store.read(retained.sourceScope).records.singleOrNull { it.executionId == retained.sourceExecutionId } ?: return retained
        if (!sourceActor.session.confirmReplacementSourceClosed(source, reply.facts.lastReceipt,
                reply.outcome?.takeIf { it in channelNoLoadOutcomes })) return retained
        val settled = retained.copy(sourceSettledReceipt = reply.facts.lastReceipt)
        return runCatching { settled.validate(); store.captureReplacement(settled); settled }.getOrDefault(retained)
    }
    private suspend fun repairBoundaryRetirement(captured: ConnectedCompanionClient, actor: Native,
        metadata: ReceiverQueueBoundaryRequest, original: RecoveredCompanionBoundary, readback: RetiredQueueBoundaryFacts?): Boolean {
        val permit = metadata.firstPrepared?.let { connectedJson.decodeFromString<QueueBoundaryPermit>(it.permitJson) }
        val receipt = metadata.retirementReceiptJson?.let { connectedJson.decodeFromString<QueueBoundaryReceipt>(it) }
        val repaired = repairOriginalBoundaryRetirement(metadata, readback,
            forceFact = { actor.executor.mergeRetiredBoundaryMetadataFacts(metadata.operationId, it) != null },
            forceOriginal = { runCatching { store.captureBoundary(metadata) }.isSuccess },
            retryOriginal = { body ->
                val reply = if (permit == null && receipt?.executionId != null) captured.retireQueueBoundaryMetadata(original, body)
                    else captured.retireQueueBoundary(original, permit, body)
                (reply as? CompanionHttpResult.Success)?.value
            })
        if (repaired) confirmedBoundaryRetirements += actor.execution to metadata.operationId
        return repaired
    }
    private suspend fun knownTransferSourceClosure(original: SubmitTransfer): RetiredExecutorQuiescence? {
        for (actor in actors.values.toList()) {
            val source = store.read(actor.execution).transfers.singleOrNull {
                it.role == TransferEndpointRole.Source && it.delivery().request == original
            }
            source?.sourceProofJson?.let { return connectedJson.decodeFromString<QuiescedTransferSource>(it).closedExecutor }
        }
        return null
    }
    private suspend fun repairTransferRetirement(captured: ConnectedCompanionClient, actor: Native,
        metadata: ReceiverTransferRequest, readback: RetiredTransferFacts?): Boolean {
        val body = metadata.retirementJson ?: return false
        val originalReceipt = metadata.retirementReceiptJson?.let { connectedJson.decodeFromString<TransferReceipt>(it) } ?: return false
        fun matches(fact: RetiredTransferFacts) = runCatching { validateTransferMetadataRetiredFacts(metadata, fact) }.isSuccess
        val fact = if (readback != null && matches(readback)) readback else {
            if (runCatching { store.captureTransfer(metadata) }.isFailure) return false
            val delivery = metadata.delivery().copy(receipt = originalReceipt)
            val executionId = if (metadata.role == TransferEndpointRole.Source) originalReceipt.sourceExecutionId else originalReceipt.destinationExecutionId
            val closure = knownTransferSourceClosure(delivery.request)
            val reply = if (executionId != null) captured.retireTransferEndpointMetadata(actor.execution.endpoint.serverOrigin,
                actor.execution.endpoint.serverAuthSessionId, delivery, metadata.role, metadata.authorizationJson, closure, body)
            else captured.retireTransferEndpoint(actor.execution.endpoint.serverOrigin, actor.execution.endpoint.serverAuthSessionId,
                delivery, metadata.role, null, null, closure, body)
            (reply as? CompanionHttpResult.Success)?.value?.takeIf(::matches) ?: return false
        }
        if (actor.executor.mergeRetiredTransferMetadataFacts(metadata.endpointOperationId, fact) == null) return false
        confirmedTransferRetirements += actor.execution to metadata.endpointOperationId
        return true
    }
    private suspend fun repairProtocolRetirement(captured: ConnectedCompanionClient, actor: Native,
        record: ReceiverExecutionRecord): Boolean {
        val key = actor.execution to record.executionId
        if (key in confirmedProtocolRetirements) return true
        val body = record.retirementBodyJson ?: return false
        val forced = if (record.authorizationKind == ReceiverAuthorizationKind.QueueBoundary) {
            val origins = (captured.recoverQueueBoundaries() as? CompanionHttpResult.Success)?.value.orEmpty()
            val original = origins.singleOrNull { it.operationId == record.operationId && it.original == record.boundaryRequest?.original() } ?: return false
            val packet = connectedJson.decodeFromString<RetireQueueBoundary>(body)
            fun matches(fact: RetiredQueueBoundaryFacts) = fact.retirementRequestId == packet.requestId &&
                fact.witnessId == packet.quiescence.witnessId && fact.lastReceipt.executionId == record.executionId
            val readback = (captured.retiredQueueBoundaryFacts(original) as? CompanionHttpResult.Success)?.value
            val fact = readback?.takeIf(::matches) ?: run {
                if (runCatching { store.write(record) }.isFailure) return false
                (captured.retireQueueBoundary(original, connectedJson.decodeFromString<QueueBoundaryPermit>(record.permitJson), body)
                    as? CompanionHttpResult.Success)?.value?.takeIf(::matches)
            }
                ?: return false
            actor.executor.mergeRetiredBoundaryFacts(record.executionId, fact) != null
        } else {
            val original = record.transferRequest ?: return false
            val packet = connectedJson.decodeFromString<RetireTransferEndpoint>(body)
            val delivery = original.delivery()
            fun matches(fact: RetiredTransferFacts): Boolean = fact.endpoint == original.role &&
                (if (original.role == TransferEndpointRole.Source) fact.sourceRetirementWitnessId else fact.destinationRetirementWitnessId) == packet.quiescence.witnessId &&
                (if (original.role == TransferEndpointRole.Source) fact.receipt.sourceExecutionId else fact.receipt.destinationExecutionId) == record.executionId
            val readback = (captured.retiredTransferEndpointFacts(actor.execution.endpoint.serverOrigin,
                actor.execution.endpoint.serverAuthSessionId, delivery.request, original.role) as? CompanionHttpResult.Success)?.value
            val fact = readback?.takeIf(::matches) ?: run {
                if (runCatching { store.write(record) }.isFailure) return false
                val receipt = readback?.receipt ?: record.transferFacts ?: return false
                val sourcePermit = if (original.role == TransferEndpointRole.Source) connectedJson.decodeFromString<TransferQuiescePermit>(record.permitJson) else null
                val destinationPermit = if (original.role == TransferEndpointRole.Destination) connectedJson.decodeFromString<TransferDestinationPermit>(record.permitJson) else null
                val closure = knownTransferSourceClosure(delivery.request)
                (captured.retireTransferEndpoint(actor.execution.endpoint.serverOrigin, actor.execution.endpoint.serverAuthSessionId,
                    delivery.copy(receipt = receipt), original.role, sourcePermit, destinationPermit, closure, body) as? CompanionHttpResult.Success)?.value?.takeIf(::matches)
            } ?: return false
            actor.executor.mergeRetiredTransferFacts(record.executionId, fact) != null
        }
        if (forced) confirmedProtocolRetirements += key
        return forced
    }
    private suspend fun repairReplacementRetirement(captured: ConnectedCompanionClient, actor: Native,
        metadata: ReceiverReplacementAuthorizationRequest): Boolean {
        val retirement = metadata.retirement ?: return false
        val permit = metadata.firstResult?.permitJson?.let { connectedJson.decodeFromString<ExecutionPermit>(it) }
        fun matches(facts: RetiredReceiverFacts) = runCatching { mergeReplacementMetadataFacts(metadata, retirement.facts, facts) }.isSuccess
        // Ordinary GET omits retirement request/witness identity; only the retained exact POST reply can repair this metadata.
        val facts = retirement.facts?.takeIf(::matches) ?: run {
            if (runCatching { store.captureReplacement(metadata) }.isFailure) return false
            val result = if (permit != null) captured.retireReceiver(actor.execution.endpoint.serverOrigin, permit.operationId,
                metadata.originalExpected, permit, retirement.body)
            else metadata.factualCapture()?.let { original ->
                metadata.retiredFacts?.facts?.let { captured.retireChannelSourceTargetMetadata(original, it, retirement.body) }
                    ?: metadata.currentFacts?.let { captured.retireChannelSourceTargetMetadata(original, it, retirement.body) }
            }
            (result as? CompanionHttpResult.Success)?.value?.takeIf(::matches)
        } ?: return false
        if (actor.executor.mergeRetiredReplacementMetadataFacts(metadata.operationId, facts) == null) return false
        confirmedReplacementRetirements += actor.execution to metadata.operationId
        return true
    }
    private suspend fun repairChannelReplacementRetirement(captured: ConnectedCompanionClient, actor: Native,
        metadata: ReceiverChannelReplacementRequest): Boolean {
        val retirement = metadata.retirement ?: return false
        val permit = metadata.firstResult?.permitJson?.let { connectedJson.decodeFromString<ExecutionPermit>(it) }
        fun matches(facts: RetiredReceiverFacts) = runCatching {
            mergeChannelReplacementRetiredFacts(metadata, retirement.facts, facts)
        }.isSuccess
        val facts = retirement.facts?.takeIf(::matches) ?: run {
            if (runCatching { store.captureChannelReplacement(metadata) }.isFailure) return false
            val result = if (permit != null) captured.retireReceiver(actor.execution.endpoint.serverOrigin, permit.operationId,
                metadata.originalExpected, permit, retirement.body)
            else metadata.factualCapture()?.let { original ->
                metadata.retiredFacts?.facts?.let { captured.retireChannelSourceTargetMetadata(original, it, retirement.body) }
                    ?: metadata.currentFacts?.let { captured.retireChannelSourceTargetMetadata(original, it, retirement.body) }
            }
            (result as? CompanionHttpResult.Success)?.value?.takeIf(::matches)
        } ?: return false
        if (actor.executor.mergeRetiredChannelReplacementMetadataFacts(metadata.operationId, facts) == null) return false
        confirmedChannelReplacementRetirements += actor.execution to metadata.operationId
        return true
    }
    private suspend fun reconcileDrained(captured: ConnectedCompanionClient, closed: ReceiverExecutorDrain?) {
        if (closed == null) return
        val actor = actors[closed.scope] ?: return
        reconcileFacts(captured, actor)
        if (captured.authority.serverAuthSessionId == closed.scope.endpoint.serverAuthSessionId.value) return
        for (metadata in store.read(closed.scope).channelReplacements) {
            if (closed.records.any { it.operationId == metadata.operationId } ||
                (closed.scope to metadata.operationId) in confirmedChannelReplacementRetirements) continue
            if (metadata.retirement == null) {
                if (metadata.firstResult?.noLoadOutcome in channelNoLoadOutcomes || metadata.currentFacts?.outcome in channelNoLoadOutcomes ||
                    metadata.retiredFacts?.outcome in channelNoLoadOutcomes) continue
                val permit = metadata.firstResult?.permitJson?.let { connectedJson.decodeFromString<ExecutionPermit>(it) }
                val known = metadata.retiredFacts?.facts?.lastReceipt ?: metadata.currentFacts?.receipt ?: metadata.firstResult?.receipt()
                val execution = permit?.executionId ?: known?.executionId ?: continue
                if (execution == metadata.sourceExecutionId || known?.observed != null || known?.execution == Execution.Observed) continue
                val identity = CompanionRequestIdentity.issue(clock ?: continue, now())
                val body = connectedJson.encodeToString(RetireReceiverCommand(1, WireUuid(identity.id), identity.issuedAt,
                    closed.scope.endpoint.serverAuthSessionId, execution, permit?.expected?.fence ?: metadata.request().runtime.fence,
                    RetiredExecutorQuiescence(closed.witnessId, closed.executorInstanceId, closed.dispatchBarrier, closed.drainedThrough)))
                if (actor.executor.captureChannelReplacementMetadataRetirement(closed, metadata.operationId, body,
                        known.takeIf { permit == null }) == null) continue
            }
            val retained = store.read(closed.scope).channelReplacements.single { it.operationId == metadata.operationId }
            repairChannelReplacementRetirement(captured, actor, retained)
        }
        for (metadata in store.read(closed.scope).replacementRequests) {
            if (closed.records.any { it.operationId == metadata.operationId } ||
                (closed.scope to metadata.operationId) in confirmedReplacementRetirements) continue
            if (metadata.retirement == null) {
                if (metadata.firstResult?.noLoadOutcome in channelNoLoadOutcomes || metadata.currentFacts?.outcome in channelNoLoadOutcomes ||
                    metadata.retiredFacts?.outcome in channelNoLoadOutcomes) continue
                val permit = metadata.firstResult?.permitJson?.let { connectedJson.decodeFromString<ExecutionPermit>(it) }
                val known = metadata.retiredFacts?.facts?.lastReceipt ?: metadata.currentFacts?.receipt ?: metadata.firstResult?.receipt()
                val execution = permit?.executionId ?: known?.executionId ?: continue
                if (execution == metadata.sourceExecutionId || known?.observed != null || known?.execution == Execution.Observed) continue
                val identity = CompanionRequestIdentity.issue(clock ?: continue, now())
                val body = connectedJson.encodeToString(RetireReceiverCommand(1, WireUuid(identity.id), identity.issuedAt,
                    closed.scope.endpoint.serverAuthSessionId, execution, permit?.expected?.fence ?: metadata.request().runtime.fence,
                    RetiredExecutorQuiescence(closed.witnessId, closed.executorInstanceId, closed.dispatchBarrier, closed.drainedThrough)))
                val retained = if (permit == null) actor.executor.captureOrdinaryReplacementTargetMetadataRetirement(closed, metadata.operationId, body, known)
                    else actor.executor.captureReplacementMetadataRetirement(closed, metadata.operationId, body)
                if (retained == null) continue
            }
            val retained = store.read(closed.scope).replacementRequests.single { it.operationId == metadata.operationId }
            repairReplacementRetirement(captured, actor, retained)
        }
        val boundaryOrigins = (captured.recoverQueueBoundaries() as? CompanionHttpResult.Success)?.value.orEmpty()
        for (metadata in store.read(closed.scope).queueBoundaries) {
            if (closed.records.any { it.operationId == metadata.operationId } || (closed.scope to metadata.operationId) in confirmedBoundaryRetirements) continue
            val original = boundaryOrigins.singleOrNull { it.operationId == metadata.operationId && it.original == metadata.original() } ?: continue
            val facts = (captured.retiredQueueBoundaryFacts(original) as? CompanionHttpResult.Success)?.value ?: continue
            if (metadata.retirementJson != null) {
                repairBoundaryRetirement(captured, actor, metadata, original, facts)
                continue
            }
            val capturedClock = clock ?: continue
            val body = metadata.retirementJson ?: run {
                val identity = CompanionRequestIdentity.issue(capturedClock, now())
                val expected = metadata.preparationJson?.let { connectedJson.decodeFromString<PrepareQueueBoundary>(it).runtime.fence }
                    ?: metadata.original().snapshot.fence
                connectedJson.encodeToString(RetireQueueBoundary(1, WireUuid(identity.id), identity.issuedAt,
                    closed.scope.endpoint.serverAuthSessionId, facts.lastReceipt.executionId, expected,
                    RetiredExecutorQuiescence(closed.witnessId, closed.executorInstanceId, closed.dispatchBarrier, closed.drainedThrough)))
            }
            val retained = actor.executor.captureBoundaryMetadataRetirement(closed, metadata.operationId, facts.lastReceipt, body) ?: continue
            repairBoundaryRetirement(captured, actor, retained, original, facts)
        }
        for (metadata in store.read(closed.scope).transfers) {
            if (closed.records.any { it.operationId == metadata.endpointOperationId } ||
                (closed.scope to metadata.endpointOperationId) in confirmedTransferRetirements) continue
            val delivery = metadata.delivery()
            val facts = (captured.retiredTransferEndpointFacts(closed.scope.endpoint.serverOrigin,
                closed.scope.endpoint.serverAuthSessionId, delivery.request, metadata.role) as? CompanionHttpResult.Success)?.value ?: continue
            if (metadata.retirementJson != null) {
                repairTransferRetirement(captured, actor, metadata, facts)
                continue
            }
            val receipt = facts.receipt
            val executionId = if (metadata.role == TransferEndpointRole.Source) receipt.sourceExecutionId else receipt.destinationExecutionId
            val expected = if (executionId != null) metadata.baseline().fence else
                (if (metadata.role == TransferEndpointRole.Source) delivery.request.source else delivery.request.destination).expected.fence
            val identity = CompanionRequestIdentity.issue(clock ?: continue, now())
            val body = connectedJson.encodeToString(RetireTransferEndpoint(1, WireUuid(identity.id), identity.issuedAt,
                closed.scope.endpoint.serverAuthSessionId, executionId, expected,
                RetiredExecutorQuiescence(closed.witnessId, closed.executorInstanceId, closed.dispatchBarrier, closed.drainedThrough)))
            val sourceClosure = knownTransferSourceClosure(delivery.request)
            val retained = actor.executor.captureTransferMetadataRetirement(closed, metadata.endpointOperationId, receipt, body, sourceClosure) ?: continue
            repairTransferRetirement(captured, actor, retained, facts)
        }
        for (record in closed.records) {
            if (record.authorizationKind in setOf(ReceiverAuthorizationKind.ChannelSource, ReceiverAuthorizationKind.TransferReturn)) continue
            if (record.authorizationKind in setOf(ReceiverAuthorizationKind.QueueBoundary, ReceiverAuthorizationKind.TransferSource,
                    ReceiverAuthorizationKind.TransferDestination)) {
                if ((closed.scope to record.executionId) in confirmedProtocolRetirements) continue
                val body = record.retirementBodyJson ?: retirementBodies.getOrPut(closed.scope to record.executionId) {
                    val identity = CompanionRequestIdentity.issue(requireNotNull(clock), now())
                    val proof = RetiredExecutorQuiescence(closed.witnessId, closed.executorInstanceId, closed.dispatchBarrier, closed.drainedThrough)
                    if (record.authorizationKind == ReceiverAuthorizationKind.QueueBoundary)
                        connectedJson.encodeToString(RetireQueueBoundary(1, WireUuid(identity.id), identity.issuedAt,
                            closed.scope.endpoint.serverAuthSessionId, record.executionId, record.allocatedExpected().fence, proof))
                    else connectedJson.encodeToString(RetireTransferEndpoint(1, WireUuid(identity.id), identity.issuedAt,
                        closed.scope.endpoint.serverAuthSessionId, record.executionId, record.allocatedExpected().fence, proof))
                }
                val sourceClosure = record.transferRequest?.delivery()?.request?.let { knownTransferSourceClosure(it) }
                val retained = actor.executor.captureProtocolRetirement(closed, record.executionId, body, sourceClosure) ?: continue
                repairProtocolRetirement(captured, actor, retained.record)
                continue
            }
            if (record.originalExpected == null || record.authorizationKind in setOf(ReceiverAuthorizationKind.QueueBoundary,
                    ReceiverAuthorizationKind.TransferSource, ReceiverAuthorizationKind.TransferDestination)) continue
            val permit = connectedJson.decodeFromString<ExecutionPermit>(record.permitJson)
            val key = closed.scope to record.executionId
            val body = retirementBodies.getOrPut(key) {
                record.retirementBodyJson ?: CompanionRequestIdentity.issue(requireNotNull(clock), now()).let { identity ->
                    connectedJson.encodeToString(RetireReceiverCommand(1, WireUuid(identity.id), identity.issuedAt,
                        closed.scope.endpoint.serverAuthSessionId, record.executionId, permit.expected.fence,
                        RetiredExecutorQuiescence(closed.witnessId, closed.executorInstanceId, closed.dispatchBarrier, closed.drainedThrough)))
                }
            }
            val original = actor.executor.captureReceiverRetirement(closed, record.executionId, body) ?: continue
            val facts = captured.retireReceiver(original.endpoint.serverOrigin, original.permit.operationId, original.originalExpected,
                original.permit, original.body)
            if (facts is CompanionHttpResult.Success) actor.executor.mergeRetiredReceiverFacts(record.executionId, facts.value)
        }
    }
    /** Explicit original recovery only. A refreshed publication cannot acquire these old effect inputs. */
    suspend fun retryOriginalNext(operationId: WireUuid, callerCurrent: () -> Boolean): CommandReceipt? {
        originalChannelDelivery(operationId, callerCurrent)?.takeIf {
            it.delivery.receipt.action.channelNextContext(it.delivery.receipt.expected.context) != null
        }?.let { return it.owner.onDelivery(it.delivery) }
        val original = originalNext[operationId] ?: return null
        if (!callerCurrent() || !current(original.client, original.endpoint)) return null
        return original.owner.onDelivery(original.delivery)
    }
    suspend fun retryOriginalObservation(operationId: WireUuid, callerCurrent: () -> Boolean): Boolean {
        originalChannelDeliveries[operationId]?.let { original ->
            if (!callerCurrent() || !current(original.client, original.endpoint)) return false
            return original.owner.retryOriginalObservation(operationId) != null
        }
        originalNext[operationId]?.let { original ->
            if (!callerCurrent() || !current(original.client, original.endpoint)) return false
            return original.owner.retryOriginalObservation(operationId) != null
        }
        val original = originalTransfers[operationId] ?: return false
        if (!callerCurrent() || !current(original.client, original.endpoint)) return false
        return original.owner.retryOriginalObservation(operationId) != null
    }
    private fun originalChannelDelivery(operationId: WireUuid, callerCurrent: () -> Boolean) = originalChannelDeliveries[operationId]?.takeIf {
        callerCurrent() && current(it.client, it.endpoint)
    }
    /** True owns this recovery attempt, including a refused/stale post-source phase; never fall back to another pause. */
    suspend fun retryOriginalChannelSource(original: com.ferrex.android.core.channels.ChannelSourceAction,
        callerCurrent: () -> Boolean): Boolean {
        if (original.source.phase in setOf(com.ferrex.android.core.channels.ChannelSourcePhase.NormalDelegated,
                com.ferrex.android.core.channels.ChannelSourcePhase.Canonical)) return false
        val operation = runCatching { WireUuid(original.source.operationId) }.getOrNull() ?: return false
        val delivery = originalChannelDelivery(operation, callerCurrent) ?: return false
        val stage = delivery.owner.recoveryStage(original) ?: return false
        if (stage == ChannelReplacementRecoveryStage.SourceCapture) return false
        if (!callerCurrent() || !current(delivery.client, delivery.endpoint)) return true
        when (stage) {
            ChannelReplacementRecoveryStage.ContinueTarget -> continueOriginalChannelReplacement(operation, callerCurrent)
            ChannelReplacementRecoveryStage.FirstResult -> retryOriginalChannelFirstResult(operation, callerCurrent)
            ChannelReplacementRecoveryStage.RejectedQueue -> refreshRejectedChannelQueue(operation, callerCurrent)
            ChannelReplacementRecoveryStage.Observation -> retryOriginalObservation(operation, callerCurrent)
            ChannelReplacementRecoveryStage.TargetFacts -> delivery.owner.onDelivery(delivery.delivery)
            ChannelReplacementRecoveryStage.SourceCapture -> Unit
        }
        return true
    }
    suspend fun continueOriginalChannelReplacement(operationId: WireUuid, callerCurrent: () -> Boolean): CommandReceipt? =
        originalChannelDelivery(operationId, callerCurrent)?.owner?.continueOriginalReplacement(operationId)
            ?: originalNext[operationId]?.takeIf { it.delivery.ordinaryChannelDelivery() && callerCurrent() && current(it.client, it.endpoint) }
                ?.owner?.continueOriginalReplacement(operationId)
    suspend fun retryOriginalChannelFirstResult(operationId: WireUuid, callerCurrent: () -> Boolean): CommandReceipt? =
        originalChannelDelivery(operationId, callerCurrent)?.owner?.retryOriginalFirstResult(operationId)
            ?: originalNext[operationId]?.takeIf { it.delivery.ordinaryChannelDelivery() && callerCurrent() && current(it.client, it.endpoint) }
                ?.owner?.retryOriginalPreparedExecution(operationId)
    suspend fun refreshRejectedChannelQueue(operationId: WireUuid, callerCurrent: () -> Boolean): CommandReceipt? =
        originalChannelDelivery(operationId, callerCurrent)?.owner?.refreshRejectedQueueCas(operationId)
    suspend fun retryRetiredChannelSource(original: com.ferrex.android.core.channels.ChannelSourceAction,
        callerCurrent: () -> Boolean): Boolean {
        val captured = client?.takeIf { it.isCurrent() } ?: return false
        val sources = channels?.controller ?: return false
        fun currentOriginal() = client === captured && captured.isCurrent() && callerCurrent() && sources.sourceRecovery()?.record == original.record
        if (!currentOriginal()) return false
        val operation = WireUuid(original.source.operationId)
        for (actor in actors.values.toList()) {
            if (actor.execution.endpoint.serverAuthSessionId.value == captured.authority.serverAuthSessionId) continue
            val metadata = store.read(actor.execution).channelReplacements.singleOrNull { it.operationId == operation } ?: continue
            if (!currentOriginal() || metadata.factualCapture() == null) return false
            val retained = refreshRetiredChannelFacts(captured, actor, metadata)
            if (retained.retiredFacts == null || !currentOriginal()) return false
            val recovery = ReceiverRetiredChannelSourceRecovery.capture(store, sources, actor.execution, operation, original) ?: return false
            return currentOriginal() && recovery.settleOriginal() is com.ferrex.android.core.api.ApiResult.Success
        }
        return false
    }
    suspend fun retryOriginalEofPrepared(operationId: WireUuid, callerCurrent: () -> Boolean): Boolean {
        val original = eofOwners.values.singleOrNull { it.broker.lastReceipt?.operationId == operationId }
        if (original != null) {
            if (!callerCurrent() || endpointCurrent() != original.endpoint || !original.broker.current()) return false
            return original.broker.retryOriginalPreparedTarget()
        }
        val channel = originalChannelEofs[operationId] ?: return false
        if (!callerCurrent() || !current(channel.client, channel.endpoint)) return false
        return channels?.retryReceiverSource(channel.original) is com.ferrex.android.core.api.ApiResult.Success
    }
    fun close() { channels?.installReceiverSourceOwner(null); supervisor.publish(null); native?.session?.closePublication(); client = null; bootstrap?.cancel(); updates?.cancel(); localWork?.cancel() }
}
