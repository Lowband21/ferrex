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
) {
    private class Native(val execution: ReceiverExecutionScope, val client: ConnectedCompanionClient,
        val content: ChannelBinding?, val session: ServiceReceiverSession,
        val ordinary: OrdinaryPlaybackOwner?) { val executor get() = session.executor }
    private data class PendingLocal(val client: ConnectedCompanionClient, val facts: ReceiverEnrollmentFacts,
        val target: Long, val request: LocalSupersession, var acceptedEpoch: Long? = null)
    private var native: Native? = null
    private val actors = linkedMapOf<ReceiverExecutionScope, Native>()
    private val predecessors = mutableMapOf<WireUuid, Pair<ReceiverExecutorDrain, WireUuid>>()
    private var client: ConnectedCompanionClient? = null
    private var content: ChannelBinding? = null
    private var clock: CompanionServiceClock? = null
    private var service: ConnectedServiceCapabilities? = null
    private var presence: ReceiverPresence? = null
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
    private data class EofOwner(val endpoint: ReceiverEndpointIdentity, val context: ServiceIssuedPlaybackContext,
        val owner: OrdinaryPlaybackOwner, val broker: OrdinaryReceiverEofBroker)
    private val eofOwners = linkedMapOf<Pair<ReceiverEndpointIdentity, WireUuid>, EofOwner>()
    private val supervisor: ReceiverAuthoritySupervisor = ReceiverAuthoritySupervisor(scope,
        preserveOrReleaseLocal = { same -> native?.execution?.endpoint?.let { original ->
            if (!same && !nativeOwned(original)) host.finish(authorized = false)
        } }, localPlaybackOwnedBy = nativeOwned,
        fenceRemoteControls = { native?.session?.closePublication() },
        executorFactory = { execution, facts ->
            val captured = requireNotNull(client)
            val capturedContent = content
            val owner = ordinaryOwner(execution.endpoint, execution.predecessorClosureWitness != null)
            val session = ServiceReceiverSession(host, execution, facts, store, scope,
                authorityCurrent = { current(captured, execution.endpoint) && content == capturedContent && receiverLeaseCurrent(execution) &&
                    confirmedFacts?.let { it.receiver.incarnation == execution.incarnation && it.controlEpoch == execution.controlEpoch } == true },
                nowMillis = now, ordinary = owner, resolvePreparedRoute = resolvePreparedRoute,
                idleOrdinaryStartAvailable = {
                    ordinarySupported() && (host.context == null || owner?.state?.value?.let { record ->
                        record.phase == com.ferrex.android.core.playback.ordinary.OrdinaryJournalPhase.Installed &&
                            (host.context as? ServiceIssuedPlaybackContext)?.issued == record.binding?.let(PlaybackContext::Ordinary)
                    } == true)
                },
                predecessor = execution.predecessorClosureWitness?.let(predecessors::get),
                channels = channels, idleChannelStartAvailable = ::channelSupported,
                endedPredecessor = supervisor.endedSourcePredecessor(execution),
                eofBoundaryAvailable = { eofSupported() && eofOwners.values.any { it.endpoint == execution.endpoint && it.context == host.context && it.broker.current() } })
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

    private fun channelSupported(kind: ContextKind): Boolean {
        if (kind !in setOf(ContextKind.FiniteChannel, ContextKind.PersonalChannel) ||
            service?.let { it.commandLifecycle && kind in it.contexts && ActionKind.PlaySelected in it.actions } != true) return false
        val state = channels?.controller?.admittedState() ?: return false
        if (state.binding != content || !state.recoveryRestored || state.pending != null || state.sending || state.failure != null) return false
        return state.capabilities?.let { if (kind == ContextKind.PersonalChannel) it.personalSupported else it.finiteSupported } == true
    }

    private fun eofSupported() = service?.let { it.commandLifecycle && it.queue && ContextKind.Ordinary in it.contexts &&
        setOf(ActionKind.PlaySelected, ActionKind.QueueMove, ActionKind.QueueRemove).all(it.actions::contains) } == true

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
    fun bind(next: ConnectedCompanionClient?, nextContent: ChannelBinding?) {
        if (client === next && content == nextContent) return
        val oldEndpoint = native?.execution?.endpoint
        val endpoint = endpointCurrent().takeIf { next != null }
        bootstrap?.cancel(); updates?.cancel(); localWork?.cancel()
        pendingLocal?.takeIf { it.client !== next }?.let { retiredLocal += it; pendingLocal = null }
        native?.session?.closePublication()
        // A changed publication with the same endpoint also closes its original executor.
        if (oldEndpoint == endpoint && oldEndpoint != null) supervisor.publish(null)
        client = next; content = nextContent
        clock = null; presence = null; confirmedFacts = null; service = null
        supervisor.publish(endpoint)
        if (next == null || endpoint == null) return
        bootstrap = scope.launch {
            val ready = supervisor.state.first { it !is ReceiverAuthorityState.Draining }
            if (ready !is ReceiverAuthorityState.EnrollmentRequired || !current(next, endpoint) || actors.size >= 64) return@launch
            val started = now()
            val capabilities = (next.presenceCapabilities() as? CompanionHttpResult.Success)?.value ?: return@launch
            if (!current(next, endpoint)) return@launch
            clock = runCatching { CompanionServiceClock.capture(capabilities.serverTime, started, now()) }.getOrNull() ?: return@launch
            service = (next.capabilities() as? CompanionHttpResult.Success)?.value ?: return@launch
            if (!current(next, endpoint)) return@launch
            reconcileDrained(next, ready.retirement)
            if (!current(next, endpoint)) return@launch
            // A failed descriptor read is not evidence that the receiver is absent.
            val descriptor = next.currentReceiver()
            if (descriptor !is CompanionHttpResult.Success || !current(next, endpoint)) return@launch
            val issued = CompanionRequestIdentity.issue(requireNotNull(clock), now())
            val request = RegisterReceiver(WireUuid(issued.id), issued.issuedAt, descriptor.value?.incarnation,
                platform, 1, emptyList())
            val posted = next.register(request)
            val receipt = when (posted) {
                is CompanionHttpResult.Success -> posted
                is CompanionHttpResult.Failure -> if (posted.delivery == CompanionDelivery.Uncertain) next.registration(request.requestId) else posted
            }
            val receiver = (receipt as? CompanionHttpResult.Success)?.value ?: return@launch
            if (!current(next, endpoint) || receiver.state != PresenceState.Fresh) return@launch
            val facts = readEnrollment(next, endpoint, receiver.incarnation) ?: return@launch
            acceptEnrollment(facts.first, facts.second, facts.third)
            attempted.clear()
            updates = scope.launch { updateLoop(next, endpoint, capabilities) }
            if (localWork?.isActive != true) {
                if (latestIntent > settledIntent) startLocalSettlement(next, facts.first)
                else if (pendingLocal == null) supervisor.enroll(facts.first)
            }
        }
    }

    private suspend fun readEnrollment(captured: ConnectedCompanionClient, endpoint: ReceiverEndpointIdentity,
        incarnation: WireUuid): Triple<ReceiverEnrollmentFacts, ReceiverEnrollment, CompanionServiceClock>? {
        val started = now()
        val reply = (captured.enrollment(incarnation) as? CompanionHttpResult.Success)?.value ?: return null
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
                facts = confirmed.first.copy(settledLocalIntentSequence = original.target)
                settledIntent = original.target; pendingLocal = null
                acceptEnrollment(facts, confirmed.second, confirmed.third)
                if (latestIntent != settledIntent) continue
                val ready = supervisor.state.first { it !is ReceiverAuthorityState.Draining }
                if (ready !is ReceiverAuthorityState.EnrollmentRequired || !current(captured, facts.endpoint)) return@launch
                supervisor.enroll(facts)
            }
        }
    }

    private suspend fun updateLoop(captured: ConnectedCompanionClient, endpoint: ReceiverEndpointIdentity, capabilities: PresenceCapabilities) {
        var after = 0L
        var lastPublished: Pair<ReceiverExecutionScope, Long>? = null
        var heartbeatAt = now() + capabilities.heartbeatSeconds * 1000
        var historyAt = now() + 5000
        while (scope.isActive && current(captured, endpoint)) {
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
                val snapshot = active.session.publicationSnapshot()
                if (snapshot != null && (lastPublished?.first != active.execution || snapshot.sequence > (lastPublished?.second ?: 0))) {
                    if (captured.publish(active.execution.incarnation, snapshot) is CompanionHttpResult.Success)
                        lastPublished = active.execution to snapshot.sequence
                }
                val page = (captured.receiverEvents(active.execution.incarnation, after) as? CompanionHttpResult.Success)?.value
                if (page != null && current(captured, endpoint)) {
                    for (delivery in page.events) {
                        if (delivery.receipt.execution != Execution.Pending || delivery.receipt.operationId in attempted) continue
                        if (attempted.size >= 256) return
                        attempted += delivery.receipt.operationId
                        processDelivery(active, delivery)
                    }
                    after = page.nextSequence
                }
            }
            val awaiting = supervisor.state.value as? ReceiverAuthorityState.EnrollmentRequired
            val closedSource = awaiting?.retirement?.takeIf { it.scope.endpoint == endpoint }
            if (closedSource != null && bootstrap?.isActive != true && pendingLocal == null && localWork?.isActive != true &&
                latestIntent == settledIntent && actors.size < 64) {
                val successorScope = closedSource.scope.copy(predecessorClosureWitness = closedSource.witnessId)
                val actualPredecessor = supervisor.endedSourcePredecessor(successorScope) != null || predecessors.containsKey(closedSource.witnessId)
                if (actualPredecessor) {
                    val own = readEnrollment(captured, endpoint, closedSource.scope.incarnation)
                    if (own != null) {
                        acceptEnrollment(own.first, own.second, own.third)
                        supervisor.enroll(own.first) // Actual own facts and original drain only; no playback/permit recovery.
                    }
                }
            }
            if (now() >= historyAt) {
                for (actor in actors.values.toList()) reconcileFacts(captured, actor)
                historyAt = now() + 5000
            }
            presence?.let { receiver -> if (now() >= heartbeatAt) {
                val beat = captured.heartbeat(receiver.incarnation, ReceiverHeartbeat(Math.addExact(receiver.sequence, 1)))
                if (beat is CompanionHttpResult.Success && current(captured, endpoint)) presence = beat.value
                heartbeatAt = now() + capabilities.heartbeatSeconds * 1000
            } }
            delay(1000)
        }
    }

    private suspend fun processDelivery(active: Native, delivery: CommandDelivery) {
        val captured = active.client
        if (!current(captured, active.execution.endpoint) || !receiverLeaseCurrent(active.execution) || supervisor.currentExecutor() !== active.executor) return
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
            val response = if (ordinaryNow) captured.authorizeOrdinaryPlayNow(delivery, actual.snapshot) else captured.authorizeReceiver(delivery, actual.snapshot)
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
                val fresh = response.authorization
                val deadline = runCatching { requireNotNull(clock).deadline(fresh.permit.expiresAt) }.getOrNull() ?: return
                val loaded = successor.session.enqueueFresh(fresh, actual, deadline, replacement = original).await() ?: return
                reportNative(successor, delivery, fresh.permit, loaded)
            }
            is OrdinaryReplacementResult.Facts -> unissuedReplacementFacts[record.operationId] = response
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
            val expected = record.originalExpected ?: continue
            if (record.authorizationKind == ReceiverAuthorizationKind.QueueBoundary) {
                if (captured.authority.serverAuthSessionId == actor.execution.endpoint.serverAuthSessionId.value) {
                    val originals = (captured.recoverQueueBoundaries() as? CompanionHttpResult.Success)?.value.orEmpty()
                    val original = originals.singleOrNull { it.operationId == record.operationId &&
                        record.boundaryRequest?.original() == it.original }
                    if (original != null) {
                        val facts = captured.queueBoundaryFacts(original)
                        if (facts is CompanionHttpResult.Success) actor.executor.mergeFactualBoundaryReceipt(record.executionId, facts.value)
                    }
                }
                continue // Queue-boundary retired repair remains separately typed; never decode it as a command permit.
            }
            val permit = connectedJson.decodeFromString<ExecutionPermit>(record.permitJson)
            if (captured.authority.serverAuthSessionId == actor.execution.endpoint.serverAuthSessionId.value) {
                val facts = captured.receiverReceipt(actor.execution.endpoint.serverOrigin, actor.execution.endpoint.serverAuthSessionId, expected, permit)
                if (facts is CompanionHttpResult.Success) actor.executor.mergeFactualReceipt(record.executionId, facts.value)
            } else {
                val facts = captured.retiredReceiverFacts(actor.execution.endpoint.serverOrigin, actor.execution.endpoint.serverAuthSessionId, expected, permit)
                if (facts is CompanionHttpResult.Success) actor.executor.mergeRetiredRecoveryFacts(record.executionId, facts.value)
            }
        }
    }
    private suspend fun reconcileDrained(captured: ConnectedCompanionClient, closed: ReceiverExecutorDrain?) {
        if (closed == null) return
        val actor = actors[closed.scope] ?: return
        reconcileFacts(captured, actor)
        if (captured.authority.serverAuthSessionId == closed.scope.endpoint.serverAuthSessionId.value) return
        for (record in closed.records) {
            if (record.originalExpected == null || record.authorizationKind == ReceiverAuthorizationKind.QueueBoundary) continue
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
    fun close() { supervisor.publish(null); native?.session?.closePublication(); client = null; bootstrap?.cancel(); updates?.cancel(); localWork?.cancel() }
}
