package com.ferrex.android.core.playback.ordinary

import com.ferrex.android.core.api.ApiResult
import com.ferrex.android.core.companion.CompanionDelivery
import com.ferrex.android.core.companion.controllerAuthorityRetired
import com.ferrex.android.core.companion.wire.*
import com.ferrex.android.core.companion.wire.PlaybackContext as WirePlaybackContext
import com.ferrex.android.core.playback.*
import com.ferrex.android.core.playback.receiver.ReceiverEndpointIdentity
import com.ferrex.android.core.playback.receiver.ReceiverAuthorizedPermit
import com.ferrex.android.core.playback.receiver.ReceiverAuthorizedBoundary
import com.ferrex.android.core.playback.receiver.ReceiverAuthorizedTransferDestination
import com.ferrex.android.core.playback.receiver.ReceiverTransferSourceClosure
import com.ferrex.android.core.playback.receiver.ReceiverOrdinarySourceClosure
import com.ferrex.android.core.playback.receiver.toReceiverWireContext
import com.ferrex.android.core.playback.receiver.ServiceIssuedPlaybackContext
import com.ferrex.android.core.playback.receiver.receiverUuidV7
import kotlinx.coroutines.*
import kotlinx.coroutines.flow.Flow
import kotlinx.coroutines.flow.merge
import kotlinx.coroutines.flow.map
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import kotlinx.serialization.encodeToString
import kotlinx.serialization.json.buildJsonObject
import kotlinx.serialization.json.put
import kotlinx.serialization.json.jsonObject
import kotlin.math.roundToLong

/** Process-only load capability. A journal/readback fact cannot construct one or autoplay. */
internal class IssuedOrdinaryPlayback private constructor(val context: ServiceIssuedPlaybackContext,
    val route: PlaybackRouteContract, internal val owner: Any, internal val operationId: WireUuid) {
    internal var installed = false
    companion object {
        internal fun fromFreshBegin(binding: OrdinaryViewingBinding, route: PlaybackRouteContract, owner: Any, operationId: WireUuid) =
            // This exact fresh Begin SQL returns the new row revision and identical delivery revision in one transaction.
            // Hold mutable reporter revision separately afterward; this rule never applies to replay/transfer Prepared.
            IssuedOrdinaryPlayback(ServiceIssuedPlaybackContext(WirePlaybackContext.Ordinary(binding), binding.revision), route, owner, operationId)
        internal fun fromFreshPrepared(prepared: com.ferrex.android.core.companion.wire.PreparedPlayback.Ordinary,
            route: PlaybackRouteContract, owner: Any, operationId: WireUuid) =
            IssuedOrdinaryPlayback(ServiceIssuedPlaybackContext(WirePlaybackContext.Ordinary(prepared.binding), prepared.initialViewingRevision), route, owner, operationId)
    }
}
internal sealed interface OrdinaryStartResult {
    data class Issued(val playback: IssuedOrdinaryPlayback) : OrdinaryStartResult
    data class Refused(val failure: OrdinaryHttpResult.Failure) : OrdinaryStartResult
}
/** Sole identified ordinary watch writer. Foundation supplies the existing captured stream preparation only. */
internal class OrdinaryPlaybackOwner(
    private val host: PlaybackSessionHost,
    private val endpoint: ReceiverEndpointIdentity,
    private val transport: OrdinaryViewingTransport,
    private val store: OrdinaryViewingStore,
    private val processScope: CoroutineScope,
    private val changes: Flow<*>,
    private val authorized: (PlaybackRouteContract) -> Boolean,
    private val nativeOwnerCurrent: (ReceiverEndpointIdentity, PlaybackRouteContract) -> Boolean,
    private val prepareStream: suspend (IssuedOrdinaryPlayback, Long?) -> ApiResult<com.ferrex.android.core.playback.PreparedPlayback>,
    private val invalidated: () -> Unit,
    private val progressCommitted: () -> Unit,
    private val newId: () -> WireUuid = { receiverUuidV7() },
) {
    init { require(transport.scope == endpoint) }
    /** Explicit player Replay uses the same authorized Begin/admission as Details; recovered facts cannot call it. */
    var requestReplay: ((PlaybackRouteContract, () -> Boolean, (String?) -> Unit) -> Boolean)? = null
    /** Queue continuation uses this same ordinary owner only after a matching EOF receipt. */
    var onQueueEofCommitted: (suspend (PlaybackRouteContract) -> Boolean)? = null
    var onQueueEofFailed: ((PlaybackRouteContract) -> Unit)? = null
    /** The server has not answered yet. True while somebody waits here for what follows the end. */
    var onQueueEofUnanswered: ((PlaybackRouteContract) -> Boolean)? = null
    private val starts = Mutex()
    private val mutable = MutableStateFlow<OrdinaryViewingRecord?>(null)
    val state = mutable.asStateFlow()
    private var pendingStart: OrdinaryViewingRecord? = null
    private var pendingRoute: PlaybackRouteContract? = null
    private var abandoned: WireUuid? = null
    private val sessions = mutableMapOf<WireUuid, Session>()
    private data class Checkpoint(val positionMs: Long, val durationMs: Long)
    private inner class Session(val issued: IssuedOrdinaryPlayback, var record: OrdinaryViewingRecord) {
        val serial = Mutex()
        // Intent only: no request ID/revision is issued until the original pending body settles.
        val latestCheckpoint = java.util.concurrent.atomic.AtomicReference<Checkpoint?>(null)
        var staged: OrdinaryViewingRecord? = null
        var writer = transport
        var streamPreparation = prepareStream
        var serviceEof: OrdinaryServiceEofPort? = null
        var capturedServiceEof: OrdinaryServiceEofPort? = null
        var canonicalEofContinuationPending = false
        var queueEofCurrent: (() -> Boolean)? = null
        var queueEofConfirmed = false
        var queueEofConsumed = false
        var queueEofDispatching = false
        /** Nobody answered the last observation: the server is away. */
        var absent = false
        /** Somebody looks at the end and waits for its receipt. */
        var endWait: Job? = null
        /** Until then. The clock goes on while the device sleeps, and the pauses in between do not. */
        var endUntil = Long.MAX_VALUE
        init {
            // Uncertain observations retain their original ID/body. Later heartbeats cannot
            // overtake them, but a transient network error must not stop progress forever.
            processScope.launch {
                var failures = 0
                while (isActive && record.phase !in setOf(OrdinaryJournalPhase.Closed, OrdinaryJournalPhase.Rejected)) {
                    delay(if (failures == 0) 1_000 else (1_000L shl failures.coerceAtMost(5)).coerceAtMost(30_000))
                    // A replaced installed viewing with nothing queued or in flight has no further observation to drain.
                    if (issued.installed && host.context !== issued.context && !serial.isLocked && record.pending == null &&
                        staged == null && record.terminalIntent == null && latestCheckpoint.get() == null) break
                    if ((record.pending != null || staged != null || record.terminalIntent != null || latestCheckpoint.get() != null) && (current() || terminalReconciliationCurrent(this@Session))) {
                        val result = retryObservation(issued.operationId)
                        failures = if (result is ApiResult.Success) 0 else failures + 1
                    }
                }
            }
        }
        fun nativeCurrent() = nativeOwnerCurrent(endpoint, issued.route) &&
            (record.phase != OrdinaryJournalPhase.Closed || canonicalEofContinuationPending)
        fun current() = nativeCurrent() && record.phase != OrdinaryJournalPhase.Rejected && writer.current() && authorized(issued.route)
    }
    fun hasInstalledContext(context: WirePlaybackContext?): Boolean {
        val ordinary = context as? WirePlaybackContext.Ordinary ?: return false
        val record = state.value ?: return false
        return record.binding == ordinary.binding && record.phase == OrdinaryJournalPhase.Installed &&
            record.pending == null && record.terminalIntent == null && sessions[record.operationId]?.current() == true
    }
    private fun failure(code: String, delivery: CompanionDelivery = CompanionDelivery.NotDispatched) = OrdinaryStartResult.Refused(OrdinaryHttpResult.Failure(delivery, code = code))
    suspend fun begin(route: PlaybackRouteContract, resumeViewingId: WireUuid? = null): OrdinaryStartResult = starts.withLock {
        if (!host.resolveSourceChange()) return@withLock failure("transfer_source_unconfirmed")
        if (pendingStart?.operationId == abandoned) { pendingStart = null; pendingRoute = null }
        if (pendingStart != null || !transport.current() || !authorized(route)) return@withLock failure("ordinary_begin_needs_reconciliation")
        val kind = when (route.mediaType.routeValue) { "movie" -> MediaId.Kind.Movie; "episode" -> MediaId.Kind.Episode; else -> return@withLock failure("ordinary_media_not_playable") }
        val request = runCatching { BeginOrdinaryViewingRequest(if (route.startOver) StartIntent.ReplayFromBeginning else StartIntent.Resume,
            newId(), MediaId(kind, WireUuid(route.logicalMediaId)), resumeViewingId) }.getOrNull() ?: return@withLock failure("ordinary_request_invalid")
        if (route.startOver && resumeViewingId != null) return@withLock failure("watch_replay_resume_conflict")
        var record = OrdinaryViewingRecord(scope = endpoint, operationId = request.commandId, beginBody = connectedJson.encodeToString(request), phase = OrdinaryJournalPhase.Prepared)
        try { store.write(record) } catch (_: Exception) { return@withLock failure("ordinary_journal_unavailable") }
        pendingStart = record; pendingRoute = route
        dispatchBegin(record, route)
    }
    /** Native port only, after existing executor's durable fresh authorization admission. No Begin/network call. */
    suspend fun acceptFreshPrepared(envelope: ReceiverAuthorizedPermit, resolvedRoute: PlaybackRouteContract): OrdinaryStartResult = starts.withLock {
        val prepared = envelope.permit.prepared as? com.ferrex.android.core.companion.wire.PreparedPlayback.Ordinary
            ?: return@withLock failure("ordinary_prepared_context_required")
        val actionMatches = when (val action = envelope.permit.action) {
            is Action.PlaySelected -> action.placement == com.ferrex.android.core.companion.wire.Placement.Now &&
                (action.target as? StartTarget.OrdinaryMedia)?.mediaId == prepared.binding.mediaId
            Action.NextEpisode -> envelope.authorizationKind == com.ferrex.android.core.playback.receiver.ReceiverAuthorizationKind.OrdinaryReplacement &&
                prepared.validForNextEpisode(envelope.originalExpected?.context, endpoint.clientDeviceId.value)
            Action.NextItem, Action.NextTurn -> true // Server's fresh prepared result selects the one-off under its domain phase.
            else -> false
        }
        if (!actionMatches || connectedJson.decodeFromString<ExecutionPermit>(envelope.originalJson) != envelope.permit)
            return@withLock failure("ordinary_prepared_action_changed")
        installFreshPrepared(prepared, resolvedRoute, envelope.scope.endpoint, envelope.permit.operationId, envelope.originalJson, OrdinaryPreparedKind.Command)
    }
    /** Exact first QueueBoundaryPermit through the same ordinary producer; no Action or Begin is fabricated. */
    suspend fun acceptFreshBoundaryPrepared(envelope: ReceiverAuthorizedBoundary, resolvedRoute: PlaybackRouteContract): OrdinaryStartResult = starts.withLock {
        val prepared = envelope.permit.prepared as? com.ferrex.android.core.companion.wire.PreparedPlayback.Ordinary
            ?: return@withLock failure("ordinary_prepared_context_required")
        if (connectedJson.decodeFromString<QueueBoundaryPermit>(envelope.permitJson) != envelope.permit ||
            envelope.request.scope != envelope.scope || envelope.request.operationId != envelope.permit.operationId)
            return@withLock failure("ordinary_boundary_identity_changed")
        installFreshPrepared(prepared, resolvedRoute, envelope.scope.endpoint, envelope.permit.operationId, envelope.permitJson, OrdinaryPreparedKind.QueueBoundary)
    }
    suspend fun acceptFreshTransferPrepared(envelope: ReceiverAuthorizedTransferDestination, resolvedRoute: PlaybackRouteContract): OrdinaryStartResult = starts.withLock {
        val prepared = envelope.permit.prepared as? com.ferrex.android.core.companion.wire.PreparedPlayback.Ordinary
            ?: return@withLock failure("ordinary_prepared_context_required")
        if (connectedJson.decodeFromString<TransferDestinationPermit>(envelope.permitJson) != envelope.permit ||
            envelope.request.scope != envelope.scope || envelope.request.endpointOperationId != envelope.permit.destinationOperationId ||
            !prepared.validForTransfer(envelope.request.delivery().request.source.expected.context, endpoint.clientDeviceId.value))
            return@withLock failure("ordinary_transfer_identity_changed")
        installFreshPrepared(prepared, resolvedRoute, envelope.scope.endpoint, envelope.permit.destinationOperationId,
            envelope.permitJson, OrdinaryPreparedKind.TransferDestination)
    }
    suspend fun acceptFreshTransferReturnPrepared(envelope: com.ferrex.android.core.playback.receiver.ReceiverAuthorizedTransferReturn,
        resolvedRoute: PlaybackRouteContract): OrdinaryStartResult = starts.withLock {
        val prepared = envelope.permit.prepared as? com.ferrex.android.core.companion.wire.PreparedPlayback.Ordinary
            ?: return@withLock failure("ordinary_prepared_context_required")
        if (connectedJson.decodeFromString<TransferSourceReturnPermit>(envelope.permitJson) != envelope.permit ||
            envelope.request.scope != envelope.scope || envelope.permit.operationId != envelope.request.operationId ||
            !prepared.validForTransfer(envelope.request.delivery().request.source.expected.context, endpoint.clientDeviceId.value))
            return@withLock failure("ordinary_transfer_return_identity_changed")
        installFreshPrepared(prepared, resolvedRoute, envelope.scope.endpoint, envelope.permit.successorOperationId,
            envelope.permitJson, OrdinaryPreparedKind.TransferReturn)
    }
    private suspend fun installFreshPrepared(prepared: com.ferrex.android.core.companion.wire.PreparedPlayback.Ordinary,
        resolvedRoute: PlaybackRouteContract, preparedEndpoint: ReceiverEndpointIdentity, operationId: WireUuid,
        permitJson: String, kind: OrdinaryPreparedKind): OrdinaryStartResult {
        if (preparedEndpoint != endpoint || !transport.current() || !authorized(resolvedRoute) || !nativeOwnerCurrent(endpoint, resolvedRoute))
            return failure("ordinary_prepared_authority_changed")
        val expectedKind = when (resolvedRoute.mediaType.routeValue) { "movie" -> MediaId.Kind.Movie; "episode" -> MediaId.Kind.Episode; else -> return failure("ordinary_media_not_playable") }
        if (prepared.binding.mediaId != MediaId(expectedKind, WireUuid(resolvedRoute.logicalMediaId)) ||
            prepared.binding.deviceId != endpoint.clientDeviceId || prepared.resumePositionMs < 0 || prepared.initialViewingRevision < 0)
            return failure("ordinary_prepared_route_changed")
        if (sessions.containsKey(operationId) || store.read(endpoint, operationId) != null)
            return failure("ordinary_prepared_already_consumed")
        val route = resolvedRoute.copy(startPositionSeconds = prepared.resumePositionMs / 1000.0, startOver = false)
        val record = OrdinaryViewingRecord(scope = endpoint, operationId = operationId, beginBody = "",
            phase = OrdinaryJournalPhase.Issued, binding = prepared.binding, reporterRevision = prepared.initialViewingRevision,
            preparedPermitJson = permitJson, preparedKind = kind)
        try { store.write(record) } catch (_: Exception) { return failure("ordinary_journal_unavailable") }
        if (!transport.current() || !nativeOwnerCurrent(endpoint, route)) return failure("ordinary_prepared_authority_changed")
        val issued = IssuedOrdinaryPlayback.fromFreshPrepared(prepared, route, this, record.operationId)
        sessions[record.operationId] = Session(issued, record); mutable.value = record
        return OrdinaryStartResult.Issued(issued)
    }

    /** Explicit same-process reconciliation only; no new request ID/body and no second Begin on stream retry. */
    suspend fun retryBegin(id: WireUuid): OrdinaryStartResult = starts.withLock {
        val record = pendingStart?.takeIf { it.operationId == id } ?: return@withLock failure("ordinary_begin_not_pending")
        val route = pendingRoute ?: return@withLock failure("ordinary_begin_factual_only")
        dispatchBegin(record, route)
    }
    /** The start that the server has not decided yet, and what it is for. [state] can tell of another viewing meanwhile. */
    val undecided: Pair<WireUuid, PlaybackRouteContract>? get() = pendingStart?.operationId?.let { id -> pendingRoute?.let { id to it } }
    /**
     * Nobody waits for this start any more. The server may have carried it out, and a viewing without an observation is
     * nothing to it. Its record stays, and another title can begin, once an attempt that is still on its way is over.
     */
    fun abandonBegin(id: WireUuid) { abandoned = id }
    /** Cold inspection returns facts only and does not populate pending executable state. */
    suspend fun recoverFacts(id: WireUuid): OrdinaryViewingRecord? = store.read(endpoint, id)

    private suspend fun dispatchBegin(original: OrdinaryViewingRecord, route: PlaybackRouteContract): OrdinaryStartResult {
        if (!transport.current() || !authorized(route)) return failure("ordinary_authority_changed")
        var record = original
        var dispatched = false
        try {
            if (record.phase == OrdinaryJournalPhase.Prepared) {
                val intent = record.copy(phase = OrdinaryJournalPhase.DispatchIntent)
                store.write(intent) // Confirmation precedes advancing the in-memory dispatch phase.
                record = intent; pendingStart = record
            }
            dispatched = true
            val result = withContext(NonCancellable) { transport.begin(record.beginBody, route.channelOccurrence?.let(::WireUuid)) }
            if (result is OrdinaryHttpResult.Failure) {
                val next = record.copy(phase = if (result.delivery == CompanionDelivery.Rejected) OrdinaryJournalPhase.Rejected else OrdinaryJournalPhase.Uncertain)
                store.write(next); record = next; mutable.value = record
                pendingStart = record.takeIf { it.phase == OrdinaryJournalPhase.Uncertain }
                return OrdinaryStartResult.Refused(result)
            }
            val binding = (result as OrdinaryHttpResult.Success).value
            val request = connectedJson.decodeFromString<BeginOrdinaryViewingRequest>(record.beginBody)
            WirePlaybackContext.Ordinary(binding).validate()
            require(binding.mediaId == request.mediaId && binding.deviceId == endpoint.clientDeviceId)
            val issuedRecord = record.copy(phase = OrdinaryJournalPhase.Issued, binding = binding, reporterRevision = binding.revision)
            store.write(issuedRecord); record = issuedRecord; mutable.value = record; pendingStart = null; pendingRoute = null
            if (!transport.current() || !authorized(route)) return failure("ordinary_authority_changed", CompanionDelivery.Uncertain)
            val issued = IssuedOrdinaryPlayback.fromFreshBegin(binding, route, this, record.operationId)
            sessions[record.operationId] = Session(issued, record)
            return OrdinaryStartResult.Issued(issued)
        } catch (_: Exception) {
            // No caller cancellation can turn dispatched Begin into a definite before-effect rejection.
            pendingStart = record
            mutable.value = record
            return failure(if (dispatched) "ordinary_begin_result_unconfirmed" else "ordinary_journal_unavailable",
                if (dispatched) CompanionDelivery.Uncertain else CompanionDelivery.NotDispatched)
        }
    }

    fun launch(issued: IssuedOrdinaryPlayback, startPaused: Boolean = false, caller: com.ferrex.android.ui.player.PlaybackReturnSurface? = null,
        origin: PlaybackInputOrigin = PlaybackInputOrigin.Local, installed: (PlaybackRouteContract) -> Unit = {}): Boolean = launchOwned(issued, null, { true },
        PlaybackStartState(!startPaused, PlaybackTrackPreferences()), caller, origin, installed)
    fun launchAllocated(issued: IssuedOrdinaryPlayback, generation: Long, isAuthorized: () -> Boolean): Boolean =
        launchOwned(issued, generation, isAuthorized)
    fun launchAllocatedTransfer(issued: IssuedOrdinaryPlayback, generation: Long,
        startState: com.ferrex.android.core.playback.PlaybackStartState, isAuthorized: () -> Boolean): Boolean =
        launchOwned(issued, generation, isAuthorized, startState)
    private fun launchOwned(issued: IssuedOrdinaryPlayback, allocatedGeneration: Long?, isAuthorized: () -> Boolean,
        startState: com.ferrex.android.core.playback.PlaybackStartState? = null,
        caller: com.ferrex.android.ui.player.PlaybackReturnSurface? = null,
        origin: PlaybackInputOrigin = PlaybackInputOrigin.Local, installed: (PlaybackRouteContract) -> Unit = {}): Boolean {
        val session = sessions[issued.operationId] ?: return false
        if (issued.owner !== this || session.issued !== issued || issued.installed || !session.current()) return false
        val binding = BoundPlaybackSession(ticket = null, streamUrl = null, resume = null,
            progress = object : PlaybackProgressReporter {
                override suspend fun reportProgress(route: PlaybackRouteContract, positionSeconds: Double, durationSeconds: Double): ApiResult<Unit> {
                    if (route != issued.route || !session.current()) return stale()
                    return observation(session, (positionSeconds * 1000).roundToLong(), (durationSeconds * 1000).roundToLong(), OrdinaryTerminal.Heartbeat)
                }
            }, isCurrent = session::nativeCurrent, onInvalidated = invalidated, onProgress = progressCommitted,
            sessionKey = endpoint.serverAuthSessionId.value,
            preparationSource = PlaybackPreparationSource { position ->
                session.serial.withLock {
                    if (!session.current()) return@withLock stale()
                    if (session.record.phase == OrdinaryJournalPhase.Issued) {
                        try { persist(session, session.staged ?: session.record.copy(phase = OrdinaryJournalPhase.Installed, reporterGeneration = host.launchId)) }
                        catch (_: Exception) { return@withLock storageFailure() }
                    }
                    // Reprepare retains this viewing/delivery and watch reporter generation. Native receiver generation rotates separately.
                    session.streamPreparation(issued, position)
                }
            }, onInstalled = { installed(issued.route) },
            queueStartCurrent = { host.context === issued.context && nativeOwnerCurrent(session.writer.scope, issued.route) &&
                session.writer.current() && authorized(issued.route) },
            flush = { position, duration -> terminal(session, position, duration, OrdinaryTerminal.Stop) },
            ended = { position, duration -> terminal(session, position, duration, OrdinaryTerminal.Eof) },
            resumeEnded = { resumeQueueEof(session) },
            replay = requestReplay?.let { request -> { current, complete ->
                request(issued.route.copy(startOver = true, startPositionSeconds = 0.0), current, complete)
            } })
        val execution = PlaybackExecution(issued.context, issued.route, binding, merge(changes.map { Unit }, state.map { Unit }), startState)
        val admitted = if (allocatedGeneration == null) host.launchExecution(execution, caller, origin)
            else host.launchAllocatedExecution(execution, allocatedGeneration, isAuthorized)
        if (!admitted) return false
        issued.installed = true
        return true
    }
    private fun terminal(session: Session, position: Long, duration: Long, terminal: OrdinaryTerminal) {
        // Captured before any asynchronous hop/replacement. EOF/Stop has one terminal slot.
        val generation = session.record.reporterGeneration ?: return
        val commandId = newId()
        val serviceOwner = session.serviceEof.takeIf { terminal == OrdinaryTerminal.Eof }
        val originalLaunch = host.launchId
        val originalGeneration = host.nativeGeneration
        val originalInput = host.localMutationSequence
        val until = host.clock() + END_WAIT_MS
        val queueCurrent = { host.context === session.issued.context && host.launchId == originalLaunch &&
            host.nativeGeneration == originalGeneration && host.localMutationSequence == originalInput }
        processScope.launch(start = CoroutineStart.UNDISPATCHED) {
            session.serial.withLock {
                if (!session.nativeCurrent() || session.record.terminalIntent != null || session.record.phase == OrdinaryJournalPhase.Closed) return@withLock
                session.latestCheckpoint.set(null) // The terminal sample supersedes unsent checkpoints.
                val basis = session.staged ?: session.record
                val intent = OrdinaryTerminalIntent(commandId, generation, basis.eventSequence + 1, position.coerceAtLeast(0), duration.takeIf { it > 0 }, terminal, serviceOwner?.operationId)
                session.capturedServiceEof = serviceOwner
                session.queueEofCurrent = queueCurrent.takeIf { terminal == OrdinaryTerminal.Eof && serviceOwner == null }
                session.endUntil = until
                try {
                    persist(session, basis.copy(eventSequence = intent.eventSequence, terminalIntent = intent))
                    if (session.record.pending == null) sendTerminal(session)
                    else if (session.record.pending?.uncertain == true) {
                        // The original observation is already unresolved, and
                        // what follows now depends on it. Both exact operations
                        // stay for recovery.
                        awaitEnd(session)
                        if (session.endWait != null) askForEnd(session)
                    }
                } catch (_: Exception) { mutable.value = session.staged ?: session.record; queueEofFailed(session) }
            }
        }
    }
    private suspend fun observation(session: Session, position: Long, duration: Long, terminal: OrdinaryTerminal): ApiResult<Unit> {
        if (terminal != OrdinaryTerminal.Heartbeat || !session.current()) return stale()
        // Capture before waiting for in-flight HTTP, so pause/background callbacks coalesce even
        // if their Live scope is later cancelled. The process owner drains this intent.
        session.latestCheckpoint.set(Checkpoint(position.coerceAtLeast(0), duration))
        return try { session.serial.withLock {
            if (!session.current()) return@withLock stale()
            if (session.record.terminalIntent != null || session.record.phase == OrdinaryJournalPhase.Closed) {
                session.latestCheckpoint.set(null)
                return@withLock stale()
            }
            if (session.staged != null || session.record.pending != null)
                return@withLock ApiResult.NetworkError("Latest checkpoint queued behind the original observation")
            sendLatestCheckpoint(session)
        } } catch (_: Exception) { mutable.value = session.staged ?: session.record; storageFailure() }
    }
    private suspend fun sendLatestCheckpoint(session: Session): ApiResult<Unit> {
        val generation = session.record.reporterGeneration ?: return stale()
        val point = session.latestCheckpoint.getAndSet(null) ?: return ApiResult.Success(Unit)
        val request = OrdinaryViewingObservationRequest(newId(), requireNotNull(session.record.binding), generation,
            session.record.eventSequence + 1, point.positionMs, point.durationMs.takeIf { it > 0 },
            OrdinaryTerminal.Heartbeat, requireNotNull(session.record.reporterRevision))
        persist(session, session.record.copy(eventSequence = request.eventSequence,
            pending = OrdinaryPendingObservation(connectedJson.encodeToString(request))))
        return sendPending(session)
    }
    private suspend fun sendTerminal(session: Session): ApiResult<Unit> {
        val intent = session.record.terminalIntent ?: return stale()
        val request = OrdinaryViewingObservationRequest(intent.commandId, requireNotNull(session.record.binding), intent.generation,
            intent.eventSequence, intent.positionMs, intent.durationMs, intent.terminal, requireNotNull(session.record.reporterRevision))
        persist(session, session.record.copy(pending = OrdinaryPendingObservation(connectedJson.encodeToString(request))))
        return sendPending(session)
    }
    /** Explicit original-operation recovery. A success may then admit the already captured terminal event. */
    suspend fun retryObservation(beginOperationId: WireUuid): ApiResult<Unit> {
        val session = sessions[beginOperationId] ?: return stale()
        return try { session.serial.withLock {
            if (!session.nativeCurrent() && !terminalReconciliationCurrent(session)) return@withLock stale()
            session.staged?.takeIf { it.phase == OrdinaryJournalPhase.Closed && it.serviceEofFactJson != null }?.let { retained ->
                val owner = session.capturedServiceEof ?: return@withLock stale()
                if (!owner.current()) return@withLock stale()
                completeCanonicalEof(session, owner, connectedJson.parseToJsonElement(requireNotNull(retained.serviceEofFactJson)).jsonObject, retained)
                return@withLock ApiResult.Success(Unit)
            }
            session.staged?.let { persist(session, it) }
            if (session.record.pending != null) {
                val original = sendPending(session)
                if (original !is ApiResult.Success) return@withLock original
            }
            when {
                session.record.phase == OrdinaryJournalPhase.Closed -> {
                    session.latestCheckpoint.set(null)
                    ApiResult.Success(Unit)
                }
                session.record.terminalIntent != null -> {
                    session.latestCheckpoint.set(null)
                    sendTerminal(session)
                }
                session.latestCheckpoint.get() != null -> sendLatestCheckpoint(session)
                session.record.phase == OrdinaryJournalPhase.Installed && session.record.lastReceipt != null -> ApiResult.Success(Unit)
                else -> stale()
            }
        } } catch (_: Exception) { mutable.value = session.staged ?: session.record; queueEofFailed(session); storageFailure() }
    }
    /** Reuses the positively acknowledged original EOF after follower promotion.
     * A false queue callback means authority is still held elsewhere; retain the
     * closed viewing's native lease rather than dropping its only continuation. */
    private fun resumeQueueEof(session: Session): Boolean {
        if (!session.queueEofConfirmed || session.queueEofConsumed || session.queueEofDispatching) return false
        if (session.queueEofCurrent?.invoke() != true || !session.nativeCurrent() || !session.writer.current() || !authorized(session.issued.route)) {
            session.queueEofConsumed = true
            session.canonicalEofContinuationPending = false
            return false
        }
        session.queueEofDispatching = true
        processScope.launch {
            try {
                kotlinx.coroutines.yield() // Ordinary admission must not run under the outgoing observation lock.
                if (session.queueEofCurrent?.invoke() == true && session.nativeCurrent() && session.writer.current() && authorized(session.issued.route)) {
                    if (onQueueEofCommitted?.invoke(session.issued.route) == true) {
                        session.queueEofConsumed = true
                        session.canonicalEofContinuationPending = false
                    }
                } else {
                    session.queueEofConsumed = true
                    session.canonicalEofContinuationPending = false
                }
            } catch (cancelled: CancellationException) { throw cancelled }
            catch (_: Exception) { queueEofFailed(session) }
            finally { session.queueEofDispatching = false }
        }
        return true
    }
    /** The ended title is still on this screen, and nothing has come of its end yet. */
    private fun endsHere(session: Session) = !session.queueEofConsumed &&
        (session.staged ?: session.record).terminalIntent?.terminal == OrdinaryTerminal.Eof && session.queueEofCurrent?.invoke() == true &&
        session.writer.current() && authorized(session.issued.route)
    private fun queueEofFailed(session: Session) {
        if (endsHere(session)) retireEnd(session) { onQueueEofFailed?.invoke(session.issued.route) }
    }
    private fun retireEnd(session: Session, tell: () -> Unit = {}) {
        endWaited(session)
        val launch = host.launchId
        val end = host.retainedNativeEnd(launch, host.nativeGeneration)
        try { tell() } finally {
            // The original observation stays in the journal. Retiring this
            // output proves neither rollback nor permission to replay EOF.
            session.queueEofConsumed = true
            session.canonicalEofContinuationPending = false
            if (end != null && host.launchId == end.launch && host.nativeGeneration == end.generation && host.activeRoute == end.route)
                host.finish(launch, authorized = false, priorityStop = true, rest = true)
        }
    }
    /**
     * A server that restarts is back within a minute or so, and then the same observation gets its receipt. Until then the
     * ended title stays, but only for somebody who waits for what follows it.
     */
    private fun awaitEnd(session: Session) {
        if (session.endWait != null || !awaited(session)) return
        session.endWait = processScope.launch {
            while (true) {
                delay(END_PAUSE_MS)
                if (host.clock() >= session.endUntil) break
                if (!awaited(session)) return@launch endWaited(session)
                askForEnd(session)
            }
            session.endWait = null
            host.awaitServer(false)
            queueEofFailed(session)
        }
    }
    /** Whether somebody still waits for what follows. Without them the ended title goes, as after any other end. */
    private fun awaited(session: Session): Boolean {
        if (!endsHere(session)) return false
        val waits = onQueueEofUnanswered?.invoke(session.issued.route) == true
        if (waits) host.awaitServer(true) else retireEnd(session)
        return waits
    }
    /** The pauses between ordinary attempts grow to half a minute. The receipt also ends the wait, so this is no part of it. */
    private fun askForEnd(session: Session) { processScope.launch { retryObservation(session.issued.operationId) } }
    private fun endWaited(session: Session) {
        val wait = session.endWait ?: return
        session.endWait = null
        wait.cancel()
        host.awaitServer(false)
    }
    private fun terminalReconciliationCurrent(session: Session): Boolean {
        val retained = session.staged ?: session.record
        return retained.phase != OrdinaryJournalPhase.Rejected && retained.terminalIntent != null &&
            session.writer.current() && authorized(session.issued.route)
    }
    private suspend fun sendPending(session: Session): ApiResult<Unit> {
        session.absent = false
        val result = sendPendingAttempt(session)
        when {
            result is ApiResult.Success -> Unit
            session.absent -> awaitEnd(session)
            else -> queueEofFailed(session)
        }
        return result
    }
    private suspend fun sendPendingAttempt(session: Session): ApiResult<Unit> {
        val pending = session.record.pending ?: return stale()
        val request = connectedJson.decodeFromString<OrdinaryViewingObservationRequest>(pending.body)
        if (request.terminal == OrdinaryTerminal.Eof && session.record.terminalIntent?.serviceBoundaryId != null && session.record.normalEofDecisionJson == null) {
            val owner = session.capturedServiceEof ?: return ApiResult.NetworkError("Services EOF needs its original captured owner")
            if (!session.nativeCurrent() || !owner.current() || owner.operationId != session.record.terminalIntent?.serviceBoundaryId ||
                !endpoint.sameNativePlaybackOwner(owner.endpoint)) return ApiResult.NetworkError("Services EOF authority needs reconciliation")
            persist(session, session.record.copy(lastDispatchEndpoint = owner.endpoint))
            val result = withContext(NonCancellable) { owner.decide(request) }
            val decision = (result as? OrdinaryHttpResult.Success)?.value
            if (decision is OrdinaryServiceEofDecision.FirstNormalOwner) {
                val originalEof = buildJsonObject { put("kind", "ordinary"); put("request", connectedJson.encodeToJsonElement(OrdinaryViewingObservationRequest.serializer(), request)) }
                val first = decision.decision
                if (first.request.operationId != owner.operationId || first.source.closed.scope.endpoint != session.writer.scope ||
                    !first.claimNormalOwner(originalEof.toString()) { session.current() && owner.current() }) {
                    persist(session, session.record.copy(pending = pending.copy(uncertain = true)))
                    return ApiResult.NetworkError("The original normal EOF was not delegated by its first current decision")
                }
                // SAME original SDK body/CAS. Force delegation intent before handing it to its sole writer.
                persist(session, session.record.copy(normalEofDecisionJson = connectedJson.encodeToString(first.fresh.receipt)))
            } else {
                val fact = (decision as? OrdinaryServiceEofDecision.CanonicalFact)?.fact
                if (fact == null || !fact.acceptedServiceEof(owner.operationId)) {
                    persist(session, session.record.copy(pending = pending.copy(uncertain = true)))
                    return ApiResult.NetworkError("Services EOF is unconfirmed; keep its original operation")
                }
                // Closed is positively reported by Services. Do not fabricate a watch receipt/revision or post normal EOF.
                completeCanonicalEof(session, owner, fact, session.record.copy(phase = OrdinaryJournalPhase.Closed, pending = null, serviceEofFactJson = fact.toString()))
                return ApiResult.Success(Unit)
            }
        }
        if (session.record.replacementSourceExecutionId != null) return ApiResult.NetworkError("Source Stop belongs to its original coupled replacement phase")
        if (session.record.transferSourceExecutionId != null) return ApiResult.NetworkError("Source Heartbeat belongs to its original paired transfer phase")
        if (!session.current() && !terminalReconciliationCurrent(session)) return stale()
        // Reconfirm even a recovered/retried pending body before HTTP; never trust an unconfirmed draft.
        val sender = session.writer // Capture this exact authority before any persistence/dispatcher hop.
        persist(session, session.record.copy(lastDispatchEndpoint = sender.scope))
        val result = withContext(NonCancellable) { sender.observe(request.binding.viewingId, pending.body) }
        if (result is OrdinaryHttpResult.Failure) {
            session.absent = result.absent
            persist(session, if (result.delivery == CompanionDelivery.Rejected && result.code != "watch_retry" && result.status !in listOf(401, 403)) session.record.copy(phase = OrdinaryJournalPhase.Rejected)
                else session.record.copy(pending = pending.copy(uncertain = true)))
            return if (result.delivery == CompanionDelivery.Rejected) ApiResult.HttpError(result.status ?: 409, result.code ?: "Ordinary observation rejected")
                else ApiResult.NetworkError("Ordinary result is unconfirmed; retry the original observation")
        }
        val receipt = (result as OrdinaryHttpResult.Success).value
        if (receipt.commandId != request.commandId || receipt.viewingId != request.binding.viewingId || receipt.acceptedEventSequence != request.eventSequence ||
            receipt.viewingRevision <= request.expectedViewingRevision || receipt.ordinaryWatchRevision < 0 || receipt.globalWatchRevision < 0 ||
            receipt.playbackClosed != (request.terminal != OrdinaryTerminal.Heartbeat)) {
            persist(session, session.record.copy(pending = pending.copy(uncertain = true)))
            return ApiResult.NetworkError("Ordinary receipt is unconfirmed")
        }
        if (receipt.playbackClosed) {
            // The device slept meanwhile, and nobody waits for the next episode any more.
            if (host.clock() > session.endUntil && endsHere(session)) retireEnd(session)
            endWaited(session)
        }
        val continueQueue = receipt.playbackClosed && request.terminal == OrdinaryTerminal.Eof &&
            session.record.terminalIntent?.serviceBoundaryId == null && onQueueEofCommitted != null &&
            host.context === session.issued.context
        if (continueQueue && !session.queueEofConsumed) session.canonicalEofContinuationPending = true
        try {
            persist(session, session.record.copy(reporterRevision = receipt.viewingRevision, lastReceipt = receipt, pending = null,
                phase = if (receipt.playbackClosed) OrdinaryJournalPhase.Closed else OrdinaryJournalPhase.Installed))
            if (session.writer.current() && nativeOwnerCurrent(session.writer.scope, session.issued.route) && authorized(session.issued.route)) progressCommitted()
        } catch (failure: Exception) {
            queueEofFailed(session)
            throw failure
        }
        if (continueQueue && !session.queueEofConsumed) {
            session.queueEofConfirmed = true
            resumeQueueEof(session)
        }
        return ApiResult.Success(Unit)
    }
    private suspend fun completeCanonicalEof(session: Session, owner: OrdinaryServiceEofPort, fact: kotlinx.serialization.json.JsonObject,
        closed: OrdinaryViewingRecord) {
        val originalLaunch = host.launchId
        session.canonicalEofContinuationPending = true
        try {
            persist(session, closed)
            if (owner.current() && nativeOwnerCurrent(owner.endpoint, session.issued.route)) progressCommitted()
            withContext(NonCancellable) { owner.canonicalEofCommitted(fact) }
        } finally {
            session.canonicalEofContinuationPending = false
            if (session.record.phase == OrdinaryJournalPhase.Closed && host.context === session.issued.context)
                host.finish(originalLaunch, authorized = false)
        }
    }
    /** Captures the real normal reporter Stop for the coupled replacement phase; never dispatches it early. */
    suspend fun captureReplacementStop(sourceExecutionId: WireUuid, source: ReceiverSnapshot): OrdinaryViewingObservationRequest? {
        val context = source.context as? WirePlaybackContext.Ordinary ?: return null
        val position = source.position ?: return null
        val session = sessions.values.find { it.issued.context.issued == context } ?: return null
        return session.serial.withLock {
            if (!session.current() || host.context?.toReceiverWireContext() != context || session.staged != null || session.record.pending != null ||
                session.record.terminalIntent != null || source.state !in setOf(RuntimeState.Paused, RuntimeState.Ended)) return@withLock null
            val generation = session.record.reporterGeneration ?: return@withLock null
            val intent = OrdinaryTerminalIntent(newId(), generation, session.record.eventSequence + 1,
                position.positionMs, position.durationMs, OrdinaryTerminal.Stop)
            val request = OrdinaryViewingObservationRequest(intent.commandId, context.binding, generation, intent.eventSequence,
                intent.positionMs, intent.durationMs, OrdinaryTerminal.Stop, requireNotNull(session.record.reporterRevision))
            persist(session, session.record.copy(eventSequence = intent.eventSequence, terminalIntent = intent,
                pending = OrdinaryPendingObservation(connectedJson.encodeToString(request)), replacementSourceExecutionId = sourceExecutionId))
            request
        }
    }

    /** The coupled transaction accepted this original Stop, independently of the target's native outcome. */
    suspend fun confirmReplacementSourceClosed(receipt: CommandReceipt, closure: ReceiverOrdinarySourceClosure, noLoadOutcome: ChannelStartOutcome? = null): Boolean {
        val context = closure.source_snapshot.context as? WirePlaybackContext.Ordinary ?: return false
        if (receipt.expected.fence != closure.source_snapshot.fence || receipt.expected.context != context ||
            runCatching { com.ferrex.android.core.playback.receiver.validateOrdinarySourceSettlement(closure.source_execution_id,
                receipt.expected, receipt, noLoadOutcome) }.isFailure) return false
        val session = sessions.values.singleOrNull { it.issued.context.issued == context } ?: return false
        return session.serial.withLock {
            session.staged?.let { persist(session, it) }
            session.record.replacementSourceFact?.let { known ->
                return@withLock known.sourceExecutionId == closure.source_execution_id && known.receipt.operationId == receipt.operationId &&
                    known.noLoadOutcome == noLoadOutcome && known.receipt.executionId == receipt.executionId && known.receipt.expected == receipt.expected && known.receipt.action == receipt.action
            }
            if (session.record.replacementSourceExecutionId != closure.source_execution_id || session.record.terminalIntent?.terminal != OrdinaryTerminal.Stop ||
                session.record.pending?.body != connectedJson.encodeToString(closure.stopped)) return@withLock false
            persist(session, session.record.copy(phase = OrdinaryJournalPhase.Closed, pending = null,
                replacementSourceFact = OrdinaryReplacementSourceFact(closure.source_execution_id, receipt, noLoadOutcome)))
            if (transport.current() && nativeOwnerCurrent(endpoint, session.issued.route)) progressCommitted()
            true
        }
    }

    /** Before EOF only. Normal EOF already captured cannot be converted into a Services disposition. */
    fun installServiceEofOwner(beginOperationId: WireUuid, expected: ServiceIssuedPlaybackContext, owner: OrdinaryServiceEofPort): Boolean {
        val session = sessions[beginOperationId] ?: return false
        if (session.issued.context != expected || !session.nativeCurrent() || !owner.current() ||
            !endpoint.sameNativePlaybackOwner(owner.endpoint) || session.record.terminalIntent != null || session.staged?.terminalIntent != null) return false
        session.serviceEof = owner
        return true
    }
    /** Exact normal producer/counter/CAS for an actual paused source. Held for the paired service hook, never normal HTTP. */
    suspend fun captureTransferHeartbeat(executionId: WireUuid, source: ReceiverSnapshot): OrdinaryViewingObservationRequest? {
        val context = source.context as? WirePlaybackContext.Ordinary ?: return null
        val session = sessions.values.singleOrNull { it.issued.context.issued == context } ?: return null
        return session.serial.withLock {
            session.staged?.let { persist(session, it) }
            if (session.record.transferSourceExecutionId == executionId) return@withLock session.record.pending?.let {
                connectedJson.decodeFromString<OrdinaryViewingObservationRequest>(it.body)
            }
            val sample = source.position ?: return@withLock null
            if (!session.current() || session.record.pending != null || session.record.terminalIntent != null || source.state != RuntimeState.Paused ||
                host.context !== session.issued.context || host.nativeGeneration != source.fence.localGeneration) return@withLock null
            val generation = session.record.reporterGeneration ?: return@withLock null
            val request = OrdinaryViewingObservationRequest(newId(), requireNotNull(session.record.binding), generation,
                session.record.eventSequence + 1, sample.positionMs, sample.durationMs, OrdinaryTerminal.Heartbeat, requireNotNull(session.record.reporterRevision))
            persist(session, session.record.copy(eventSequence = request.eventSequence,
                pending = OrdinaryPendingObservation(connectedJson.encodeToString(request)), transferSourceExecutionId = executionId))
            request
        }
    }
    /** Rejoin only this same paused source, preserving cancellation and retired-authority facts separately. */
    suspend fun confirmTransferSourceRetained(original: SubmitTransfer, receipt: TransferReceipt, closure: ReceiverTransferSourceClosure): Boolean {
        val context = closure.snapshot.context as? WirePlaybackContext.Ordinary ?: return false
        val session = sessions.values.singleOrNull { it.issued.context.issued == context } ?: return false
        return session.serial.withLock {
            session.staged?.let { persist(session, it) }
            val retired = receipt.controllerAuthorityRetired() && receipt.reliable?.session?.let {
                it.context == context && it.ownerClientDeviceId == endpoint.clientDeviceId && it.ownerIncarnation == closure.snapshot.fence.incarnation
            } == true
            val cancelled = receipt.state == TransferState.Cancelled && !receipt.ownershipCommitted && receipt.sourceOwnershipVerifiedAtClose
            if (!session.current() || (!cancelled && !retired) ||
                receipt.sourceExecutionId != closure.executionId || runCatching { receipt.validateFor(original) }.isFailure) return@withLock false
            val known = (session.record.cancelledTransfers + session.record.retiredTransfers).any { it.original == original && it.receipt == receipt }
            if (!known) {
                val pending = session.record.pending ?: return@withLock false
                if (session.record.transferSourceExecutionId != closure.executionId ||
                    closure.heartbeat.jsonObject["request"] != connectedJson.parseToJsonElement(pending.body)) return@withLock false
                val fact = OrdinaryTransferOwnershipFact(original, receipt)
                persist(session, session.record.copy(transferSourceExecutionId = null,
                    cancelledTransfers = session.record.cancelledTransfers + listOfNotNull(fact.takeIf { cancelled }),
                    retiredTransfers = session.record.retiredTransfers + listOfNotNull(fact.takeIf { retired })))
            }
            session.record.pending == null || sendPending(session) is ApiResult.Success
        }
    }
    suspend fun confirmReturnedTransferOwnership(original: SubmitTransfer, receipt: TransferReceipt, closure: ReceiverTransferSourceClosure): Boolean {
        val context = closure.snapshot.context as? WirePlaybackContext.Ordinary ?: return false
        val session = sessions.values.singleOrNull { it.issued.context.issued == context } ?: return false
        return session.serial.withLock {
            if (session.record.phase == OrdinaryJournalPhase.Closed) return@withLock true
            val pending = session.record.pending ?: return@withLock false
            val packet = connectedJson.decodeFromString<OrdinaryViewingObservationRequest>(pending.body)
            val node = closure.heartbeat as? kotlinx.serialization.json.JsonObject ?: return@withLock false
            if (receipt.reliable?.compensation == null || receipt.sourceExecutionId != closure.executionId ||
                session.record.transferSourceExecutionId != closure.executionId ||
                node["request"] != connectedJson.encodeToJsonElement(OrdinaryViewingObservationRequest.serializer(), packet)) return@withLock false
            persist(session, session.record.copy(phase = OrdinaryJournalPhase.Closed, pending = null,
                returnedTransferFact = OrdinaryTransferOwnershipFact(original, receipt)))
            true
        }
    }

    suspend fun confirmParkedTransfer(original: SubmitTransfer, receipt: TransferReceipt, closure: ReceiverTransferSourceClosure): Boolean {
        val context = closure.snapshot.context as? WirePlaybackContext.Ordinary ?: return false
        val session = sessions.values.singleOrNull { it.issued.context.issued == context } ?: return false
        return session.serial.withLock {
            session.staged?.let { persist(session, it) }
            session.record.parkedTransferFact?.let { return@withLock it.original == original && it.receipt.operationId == receipt.operationId }
            val pending = session.record.pending ?: return@withLock false
            val heartbeat = connectedJson.decodeFromString<OrdinaryViewingObservationRequest>(pending.body)
            val node = closure.heartbeat as? kotlinx.serialization.json.JsonObject ?: return@withLock false
            if (original.version != 2 || receipt.reliable?.destinationReady != true ||
                (original.destination.expected.context as? WirePlaybackContext.Ordinary)?.binding != context.binding ||
                session.record.transferSourceExecutionId != closure.executionId ||
                node["request"] != connectedJson.encodeToJsonElement(OrdinaryViewingObservationRequest.serializer(), heartbeat)) return@withLock false
            persist(session, session.record.copy(phase = OrdinaryJournalPhase.Closed, pending = null,
                parkedTransferFact = OrdinaryTransferOwnershipFact(original, receipt)))
            true
        }
    }

    /** Canonical ownership moved, even when target native state remains Unknown. Close the held original writer without Stop/EOF. */
    suspend fun confirmTransferredOwnership(original: SubmitTransfer, receipt: TransferReceipt, closure: ReceiverTransferSourceClosure): Boolean {
        val context = closure.snapshot.context as? WirePlaybackContext.Ordinary ?: return false
        val session = sessions.values.singleOrNull { it.issued.context.issued == context } ?: return false
        return session.serial.withLock {
            session.staged?.let { persist(session, it) }
            val fact = OrdinaryTransferOwnershipFact(original, receipt)
            session.record.transferOwnershipFact?.let { known ->
                return@withLock known.original == original && receipt.ownershipCommitted && known.receipt.sourceExecutionId == receipt.sourceExecutionId
            }
            val pending = session.record.pending ?: return@withLock false
            val heartbeat = connectedJson.decodeFromString<OrdinaryViewingObservationRequest>(pending.body)
            val node = closure.heartbeat as? kotlinx.serialization.json.JsonObject ?: return@withLock false
            if (session.record.transferSourceExecutionId != closure.executionId || receipt.sourceExecutionId != closure.executionId ||
                !receipt.ownershipCommitted || heartbeat.terminal != OrdinaryTerminal.Heartbeat ||
                node["request"] != connectedJson.encodeToJsonElement(OrdinaryViewingObservationRequest.serializer(), heartbeat)) return@withLock false
            try {
                persist(session, session.record.copy(phase = OrdinaryJournalPhase.Closed, pending = null, transferOwnershipFact = fact))
                true
            } catch (_: Exception) { false }
        }
    }

    /** Explicit same-native-owner binding after Foundation verifies current identity/family. No effects or automatic replay. */
    fun rebindReporter(beginOperationId: WireUuid, replacement: OrdinaryViewingTransport,
        replacementStream: suspend (IssuedOrdinaryPlayback, Long?) -> ApiResult<com.ferrex.android.core.playback.PreparedPlayback>): Boolean {
        val session = sessions[beginOperationId] ?: return false
        if (!endpoint.sameNativePlaybackOwner(replacement.scope) || !replacement.current() ||
            !nativeOwnerCurrent(replacement.scope, session.issued.route) || !session.nativeCurrent()) return false
        session.writer = replacement
        session.streamPreparation = replacementStream
        return true
    }

    private suspend fun persist(session: Session, next: OrdinaryViewingRecord) {
        session.staged = next // Original request/intent survives a failed or cancelled store call.
        store.write(next)
        session.record = next; session.staged = null; mutable.value = next
    }
    private fun storageFailure() = ApiResult.NetworkError("Ordinary journal write was not confirmed; keep the original request")
    private fun stale() = ApiResult.HttpError(409, "Ordinary viewing needs its original request or authority reconciliation")
    private companion object {
        /** As long as a server may take to restart. */
        const val END_WAIT_MS = 120_000L
        const val END_PAUSE_MS = 5_000L
    }
}
