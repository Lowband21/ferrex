package com.ferrex.android.core.companion

import com.ferrex.android.core.companion.wire.*
import java.util.concurrent.CompletableFuture
import java.util.concurrent.ConcurrentHashMap
import kotlinx.coroutines.*
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock

/** Compact authorized-cache lookup; this owner never hydrates Details or guesses media identity. */
fun interface CompanionDisplayCache { fun display(context: PlaybackContext): CompanionDisplay? }
data class CompanionDisplay(val title: String, val subtitle: String? = null)
data class CompanionHistory(val operationId: String, val phase: CompanionJournalPhase, val receipt: CommandReceipt?,
    val retiredFacts: RetiredCommandFacts?, val problem: CompanionHttpFailure? = null,
    val channelRecovery: CompanionChannelRecoveryOrigin? = null)
data class CompanionTransferHistory(val operationId: String, val phase: CompanionJournalPhase, val receipt: TransferReceipt?,
    val retiredFacts: RetiredTransferFacts?, val problem: CompanionHttpFailure? = null, val recovery: CompanionTransferRecoveryOrigin? = null)
data class CompanionGatewayState(val refreshing: Boolean = false, val selectionRequestId: String? = null,
    val selectionProblem: CompanionHttpFailure? = null, val history: List<CompanionHistory> = emptyList(),
    val transferHistory: List<CompanionTransferHistory> = emptyList(),
    val playbackReadProblem: CompanionProblem? = null, val playbackReadFence: CompanionReadFence? = null)
data class CompanionPairEndpoint(val selection: CompanionSelection, val observation: CompanionObservation,
    internal val snapshot: ReceiverSnapshot, internal val grant: ConnectedGrant? = null, internal val selectionGrant: SelectionGrant? = null,
    internal val queue: CompanionQueueFacts? = null, internal val session: PlaybackSession? = null)
class CompanionTransferFrame internal constructor(val source: CompanionPairEndpoint, val destination: CompanionPairEndpoint)
fun capturedTransferCommand(from: CompanionPairEndpoint, to: CompanionPairEndpoint, replaceBusy: Boolean): CompanionCommand.Transfer =
    CompanionCommand.Transfer(to.selection, from.selection, from.observation, to.observation.sessionId != null, replaceBusy, CompanionTransferFrame(from, to))
data class CompanionQueueFacts(val expected: ExpectedPlayback, val revision: Long, val entries: List<CompanionOneOff>,
    val continuation: CompanionContinuation? = null, val boundaryPending: Boolean = false, internal val originalQueue: QueueSnapshot? = null,
    val returnTarget: QueueReturnTargetFacts? = null, val returnTargetGrantId: WireUuid? = null, val returnTargetGrantRevision: Long? = null)
data class CompanionPlayAvailability(val now: Boolean = false, val next: Boolean = false,
    val problem: CompanionProblem? = null, val blockingOperationId: String? = null) { val available get() = now || next }
/** Bound only to a released server/channel queue adapter; no queue protocol is serialized here. */
fun interface CompanionQueuePort { suspend fun read(grant: ConnectedGrant, snapshot: ReceiverSnapshot): CompanionQueueFacts? }

/** One retained service owner. Construction performs no IO, target choice, playback or selection restore. */
class CompanionGateway(
    private val serviceScope: CoroutineScope,
    private val nowMillis: () -> Long,
    private val displayCache: CompanionDisplayCache = CompanionDisplayCache { null },
    private val queueFactory: ((ConnectedCompanionClient) -> CompanionQueuePort?)? = null,
    private val transferFactory: ((ConnectedCompanionClient) -> CompanionOperationTransport?)? = null,
) {
    private val lock = Any()
    private val reads = Mutex()
    private val mutable = MutableStateFlow(CompanionGatewayState())
    val state: StateFlow<CompanionGatewayState> = mutable.asStateFlow()
    private data class Sample(val snapshot: ReceiverSnapshot, val observation: CompanionObservation,
        val validatedUntilMillis: Long)
    private class Publication(val client: ConnectedCompanionClient, val scope: CoroutineScope,
        val queue: CompanionQueuePort?, val transfer: CompanionOperationTransport?) {
        @Volatile var clock: CompanionServiceClock? = null
        @Volatile var presence: PresenceCapabilities? = null
        @Volatile var service: ConnectedServiceCapabilities? = null
        @Volatile var selection: SelectionGrant? = null
        @Volatile var connected: ConnectedGrant? = null
        @Volatile var recoverableChannels = emptyList<CompanionChannelRecoveryOrigin>()
        @Volatile var recoverableTransfers = emptyList<CompanionTransferRecoveryOrigin>()
        @Volatile var commandFacts = emptyMap<String, RecoveredCompanionCommand>()
        val samples = ConcurrentHashMap<ReceiverKey, Sample>()
        val queueFrames = ConcurrentHashMap<ReceiverKey, CompanionQueueFacts>()
        val resolvedReturns = ConcurrentHashMap<String, CompanionQueueReturnFrame>()
        val commandIssues = ConcurrentHashMap<String, CompanionRequestIdentity>()
        lateinit var transport: ConnectedOperationTransport
    }
    @Volatile private var publication: Publication? = null
    internal var live: LiveCompanionController? = null
    private var automaticOperation: String? = null
    private var automaticUntil = 0L
    private var automaticNextRead = 0L
    private fun retainForegroundDeadline() {
        val pending = controller.state.value.operation ?: return
        if (automaticOperation != pending.operation.id) {
            automaticOperation = pending.operation.id; automaticUntil = nowMillis() + 30_000; automaticNextRead = nowMillis()
        }
    }
    /** Reconcile this foreground intent only. Historical journals are never polled by this timer. */
    private fun reconcilePending() {
        val pending = controller.state.value.operation ?: return
        if (pending.status !in setOf(CompanionOperationStatus.Accepted, CompanionOperationStatus.Unknown)) return
        val now = nowMillis()
        if (automaticOperation != pending.operation.id) {
            automaticOperation = pending.operation.id; automaticUntil = now + 30_000; automaticNextRead = now
        }
        if (now >= automaticUntil || now < automaticNextRead) return
        automaticNextRead = now + 2_000
        controller.readback(pending.operation.id)
    }
    private val durableNotifications = kotlinx.coroutines.channels.Channel<Unit>(kotlinx.coroutines.channels.Channel.CONFLATED)
    private val durableUpdates = serviceScope.launch {
        var retryMillis = 0L
        var retryFence: CompanionReadFence? = null
        while (true) {
            val notification = if (retryMillis == 0L) durableNotifications.receiveCatching()
                else withTimeoutOrNull(retryMillis) { durableNotifications.receiveCatching() }
            if (notification?.isClosed == true) break
            val notified = notification != null
            val original = publication
            val fence = controller.readFence()
            if (notified || retryFence != fence) retryMillis = 0L
            retryFence = fence
            var retryable = true
            try {
                val admission = refreshDurable()
                retryable = admission.selection == null && admission.problem?.kind !in setOf(
                    CompanionProblemKind.AuthenticationChanged, CompanionProblemKind.NotSupported, CompanionProblemKind.UpgradeRequired)
                val p = publication
                if (p != null && current(p)) {
                    synchronized(lock) {
                        if (p === original && fence != null && current(p, fence))
                            mutable.value = state.value.copy(playbackReadProblem = admission.problem, playbackReadFence = fence)
                    }
                    loadRecovery(p)
                    (p.transfer as? CompanionTransferCompletionPort)?.reconcileDestinationFollow()
                }
                // Only failed selected-device reads retry. This never submits/replays playback,
                // and a selection/authentication/socket change retires the old retry scope.
                retryMillis = if (retryable && p === original && fence != null && p != null && current(p, fence) &&
                    live != null && controller.state.value.liveConnected == true && controller.state.value.selection != null)
                    (if (retryMillis == 0L) 1_000L else retryMillis * 2).coerceAtMost(30_000L) else 0L
                reconcilePending()
            } catch (cancelled: CancellationException) { throw cancelled }
            catch (_: Exception) {
                retryMillis = if (retryable && original != null && fence != null && current(original, fence) && live != null &&
                    controller.state.value.liveConnected == true && controller.state.value.selection != null)
                    (if (retryMillis == 0L) 1_000L else retryMillis * 2).coerceAtMost(30_000L) else 0L
            }
        }
    }
    internal fun durableChanged() { durableNotifications.trySend(Unit) }
    private data class PlaybackAdmission(val selection: CompanionSelection? = null, val problem: CompanionProblem? = null)
    private suspend fun refreshDurable(): PlaybackAdmission = reads.withLock {
        fun unavailable(code: String) = PlaybackAdmission(problem = companionProblem(code))
        fun readProblem(result: CompanionHttpResult.Failure): CompanionProblem =
            if (result.code != null) result.playbackProblem(false) else when (result.reason) {
                CompanionHttpFailure.Http -> companionProblem(when (result.status) {
                    401 -> "unauthorized"; 403 -> "forbidden"; 404, 410 -> "receiver_unavailable"
                    else -> "receiver_read_failed"
                })
                CompanionHttpFailure.InvalidResponse -> companionProblem("receiver_read_invalid_response")
                CompanionHttpFailure.RedirectRefused -> companionProblem("receiver_read_redirect_refused")
                CompanionHttpFailure.ResponseTooLarge -> companionProblem("receiver_read_too_large")
                else -> result.playbackProblem(false)
            }
        fun failed(result: CompanionHttpResult.Failure) = PlaybackAdmission(problem = readProblem(result))
        val p = publication ?: return@withLock unavailable("binding_changed")
        val fence = controller.readFence() ?: return@withLock unavailable("binding_changed")
        val selected = controller.state.value.selection ?: return@withLock unavailable("receiver_unavailable")
        val started = nowMillis()
        val presence = p.client.presenceCapabilities()
        if (presence is CompanionHttpResult.Failure) return@withLock failed(presence)
        val caps = (presence as CompanionHttpResult.Success).value
        if (!current(p, fence)) return@withLock unavailable("binding_changed")
        p.presence = caps; p.clock = CompanionServiceClock.capture(caps.serverTime, started, nowMillis())
        val service = p.client.capabilities()
        if (service is CompanionHttpResult.Failure) return@withLock failed(service)
        p.service = (service as CompanionHttpResult.Success).value
        if (!current(p, fence)) return@withLock unavailable("binding_changed")
        var grant = p.connected
        if (grant == null || grant.targetIncarnation.value != selected.target.key.incarnation || requireNotNull(p.clock).deadline(grant.expiresAt) <= nowMillis() + 10_000) {
            var acquisitionProblem: CompanionProblem? = null
            val acquired = acquire(p, fence, selected.target.key) { acquisitionProblem = readProblem(it) }
                ?: return@withLock PlaybackAdmission(problem = acquisitionProblem ?: companionProblem("receiver_unavailable"))
            p.selection = acquired.first; p.connected = acquired.second; grant = acquired.second
        }
        val selection = selection(p, requireNotNull(p.selection), grant) ?: return@withLock unavailable("playback_changed")
        controller.publishLiveGrant(selection)
        var problem: CompanionProblem? = null
        if (!readSnapshot(p, fence, grant) { problem = readProblem(it) })
            return@withLock PlaybackAdmission(problem = problem ?: companionProblem("playback_changed"))
        PlaybackAdmission(selection)
    }
    private var updates: Job? = null
    private val router = object : CompanionOperationTransport {
        override fun submit(operation: CompanionOperation, complete: (CompanionReceipt) -> Unit) {
            val p = publication?.takeIf { it.client.authority == operation.authority && it.client.isCurrent() && it.scope.isActive }
            if (p == null || operation.command.isOrdinaryControl()) complete(CompanionReceipt(operation.id, CompanionOperationStatus.Rejected,
                failure = companionProblem(if (p == null) "binding_changed" else "live_control_required")))
            else if (live != null && operation.command !is CompanionCommand.Transfer) p.scope.launch {
                val admission = refreshDurable()
                val actual = admission.selection
                if (!current(p) || actual == null || actual.target.key != operation.selection.target.key)
                    complete(CompanionReceipt(operation.id, CompanionOperationStatus.Rejected,
                        failure = admission.problem ?: companionProblem("playback_changed")))
                else p.transport.submit(operation.copy(selection = actual), complete)
            } else p.transport.submit(operation, complete)
        }
        override fun readback(operation: CompanionOperation, complete: (CompanionReceipt) -> Unit) {
            val p = publication?.takeIf { it.client.authority == operation.authority && it.client.isCurrent() && it.scope.isActive }
            if (p == null) complete(CompanionReceipt(operation.id, CompanionOperationStatus.Unknown)) else p.transport.readback(operation, complete)
        }
    }
    val controller = CompanionController(router, nowMillis) {
        val p = publication ?: error("Companion publication unavailable")
        check(current(p))
        issue(p).also { p.commandIssues[it.id] = it }.id
    }
    init { controller.moveStopRequest = ::stopMoveOwner }
    private fun issue(p: Publication): CompanionRequestIdentity =
        CompanionRequestIdentity.issue(requireNotNull(p.clock), nowMillis())

    /** Foundation calls synchronously for actual token/session/account/origin publication changes. */
    fun bind(client: ConnectedCompanionClient?) = synchronized(lock) {
        if (publication?.client === client) return@synchronized
        val old = publication
        publication = null
        controller.bindAuthority(client?.authority)
        mutable.value = CompanionGatewayState()
        old?.scope?.cancel()
        if (client != null) {
            val child = CoroutineScope(serviceScope.coroutineContext + SupervisorJob(serviceScope.coroutineContext[Job]))
            val p = Publication(client, child, queueFactory?.invoke(client), transferFactory?.invoke(client))
            p.transport = ConnectedOperationTransport(child, client, p.transfer) { capture(p, it) }
            publication = p
        }
    }
    private fun current(p: Publication, fence: CompanionReadFence? = null): Boolean =
        publication === p && p.scope.isActive && p.client.isCurrent() && (fence == null || controller.readFence() == fence)
    /** Service timer calls even with no visible Activity. Network reads are an explicit separate action. */
    fun tick() = synchronized(lock) {
        if (publication?.client?.isCurrent() == false) bind(null)
        controller.expire()
    }
    /** Runtime/Foundation starts once in its retained owner, independently of any visible Activity. */
    fun startUpdates(intervalMillis: Long = 5000): Boolean = synchronized(lock) {
        require(intervalMillis in 1000..60_000)
        if (updates?.isActive == true || !serviceScope.isActive) return@synchronized false
        updates = serviceScope.launch {
            while (isActive) {
                tick()
                if (publication != null && live != null) {
                    reconcilePending()
                    val p = publication
                    if (p != null && current(p)) (p.transfer as? CompanionTransferCompletionPort)?.reconcileDestinationFollow()
                }
                if (publication != null && live == null) {
                    try {
                        refresh()
                        val p = publication
                        if (p != null && current(p)) (p.transfer as? CompanionTransferCompletionPort)?.reconcileDestinationFollow()
                        reconcilePending()
                    } catch (cancelled: CancellationException) { throw cancelled }
                    catch (_: Exception) { controller.expire() }
                }
                delay(intervalMillis)
            }
        }
        true
    }
    fun stopUpdates() = synchronized(lock) { updates?.cancel(); updates = null }

    suspend fun refresh(): Boolean {
        live?.let { return it.refresh() }
        return reads.withLock {
            val p = synchronized(lock) { publication } ?: return@withLock false
            val fence = controller.readFence() ?: return@withLock false
            synchronized(lock) { if (current(p, fence)) mutable.value = state.value.copy(refreshing = true) }
            try {
                // Keep command admission consistent with the client's negotiation gate while refreshing.
                // Presence/grant/last observation remain factual; no receiver state is optimistically changed.
                disable(p, fence)
                val start = nowMillis()
                val presence = p.client.presenceCapabilities()
                val arrived = nowMillis()
                if (!current(p, fence)) return@withLock false
                loadRecovery(p) // Retained uncertainty is history, never a device-wide client reservation.
                p.presence = (presence as? CompanionHttpResult.Success)?.value
                p.clock = p.presence?.let { runCatching { CompanionServiceClock.capture(it.serverTime, start, arrived) }.getOrNull() }
                p.service = (p.client.capabilities() as? CompanionHttpResult.Success)?.value
                if (!current(p, fence)) return@withLock false
                val clock = p.clock ?: return@withLock disable(p, fence)
                val targets = (p.client.targets() as? CompanionHttpResult.Success)?.value ?: return@withLock disable(p, fence)
                val mapped = targets.mapNotNull { target ->
                    if (target.state != PresenceState.Fresh || target.sequence < 0 || target.deviceName.isBlank()) null
                    else runCatching {
                        val recovery = p.recoverableChannels.singleOrNull { it.receiverDeviceSessionId == target.deviceSessionId }
                        val transferRecovery = p.recoverableTransfers.singleOrNull { it.receiver.deviceSessionId == target.deviceSessionId.value }
                        target.neutral(clock, available(p)).copy(channelRecovery = recovery, transferRecovery = transferRecovery)
                    }.getOrNull()
                }
                if (!current(p, fence) || !controller.publishTargets(fence, mapped)) return@withLock false
                val grant = p.connected
                if (grant != null && controller.state.value.selection?.grantId == grant.grantId.value) readSnapshot(p, fence, grant)
                true
            } finally {
                synchronized(lock) { if (current(p)) mutable.value = state.value.copy(refreshing = false) }
            }
        }
    }
    private fun disable(p: Publication, fence: CompanionReadFence): Boolean {
        if (current(p, fence)) controller.publishTargets(fence, controller.state.value.targets.map { it.copy(capabilities = emptySet()) })
        return false
    }

    fun captureSeparatePlayback(pending: CompanionPendingOperation): CompanionSeparatePlaybackFrame? {
        val p = publication?.takeIf { current(it) && it.client.reliableControllerAvailable() } ?: return null
        val state = controller.state.value
        val command = pending.operation.command as? CompanionCommand.PlayItem ?: return null
        val blocker = pending.failure?.blocker ?: return null
        val oldIncarnation = blocker.incarnation ?: return null
        val sequence = blocker.expectedSequence?.takeIf { it > 0 } ?: return null
        val id = blocker.operationId ?: return null
        if (pending.status != CompanionOperationStatus.Rejected || state.operation?.operation != pending.operation ||
            pending.operation.authority != state.authority || pending.operation.generation != state.generation ||
            pending.operation.selectionSequence != state.selectionSequence || command.placement != Placement.Now) return null
        val selection = state.selection ?: return null
        val sample = p.samples[selection.target.key] ?: return null
        val queue = p.queueFrames[selection.target.key] ?: return null
        if (state.destination?.key != pending.operation.selection.target.key || selection.target.key.incarnation == oldIncarnation.value ||
            p.selection?.target?.clientDeviceId != blocker.clientDeviceId || sample.snapshot.context != null || sample.snapshot.state != RuntimeState.Idle ||
            queue.entries.isNotEmpty() || queue.continuation != null || queue.boundaryPending || sample.validatedUntilMillis <= nowMillis() ||
            com.ferrex.android.core.companion.wire.PlaybackRecoveryAction.ChooseFreshPlayback !in blocker.recoveryActions) return null
        return CompanionSeparatePlaybackFrame(selection.authority, selection.target.key, pending.operation.id, id, sequence,
            sample.snapshot.expected(), queue.revision, controller.readFence() ?: return null)
    }
    /** Last authorized structured media identity, used only after explicit separate-start consent. */
    fun separateStartTarget(source: CompanionObservation): CompanionStartTarget? {
        val p = publication?.takeIf { current(it) } ?: return null
        val sample = p.samples[source.receiver]?.takeIf { it.observation.sessionId == source.sessionId &&
            it.snapshot.fence.localGeneration == source.localGeneration } ?: return null
        return when (val context = sample.snapshot.context) {
            is PlaybackContext.Ordinary -> when (context.binding.mediaId.kind) {
                MediaId.Kind.Movie -> CompanionStartTarget.Movie(context.binding.mediaId.id.value, CompanionStartIntent.Resume)
                MediaId.Kind.Episode -> CompanionStartTarget.Episode(context.binding.mediaId.id.value, CompanionStartIntent.Resume)
                else -> null
            }
            is PlaybackContext.FiniteChannel -> CompanionStartTarget.FiniteChannel(context.ticket.channelId.value)
            is PlaybackContext.PersonalChannel -> CompanionStartTarget.PersonalChannel(context.ticket.channelId.value)
            null -> null
        }
    }
    private fun stopMoveOwner(pending: CompanionPendingOperation): CompletableFuture<CompanionReceipt> {
        val result = CompletableFuture<CompanionReceipt>()
        val p = publication
        val owner = pending.moveOwner
        val move = pending.operation.command as? CompanionCommand.Transfer
        if (p == null || owner == null || move == null || !p.client.reliableAvailable()) {
            result.complete(CompanionReceipt(pending.operation.id, CompanionOperationStatus.Rejected, failure = companionProblem("receiver_unavailable"))); return result
        }
        val deadline = nowMillis() + 5_000
        fun current() = current(p) && controller.state.value.activeMoveOwner()?.let { it.operation.id == pending.operation.id && it.moveOwner == owner } == true && nowMillis() < deadline
        p.scope.launch {
            val frame = move.frame ?: return@launch
            val endpoint = listOf(frame.source, frame.destination).singleOrNull { it.selection.target.key == owner.receiver } ?: return@launch
            val grant = endpoint.grant ?: return@launch
            if (!current()) return@launch
            val read = (p.client.playback(grant, (deadline - nowMillis()).coerceAtLeast(1)) as? CompanionHttpResult.Success)?.value ?: return@launch
            val session = read.session ?: return@launch
            val snapshot = read.observation ?: return@launch
            if (!current() || session.fence() != owner.session || session.ownerIncarnation.value != owner.receiver.incarnation) return@launch
            if (!current() || !transferContextCompatible(session.context, snapshot.context) &&
                !(snapshot.context == null && snapshot.state == RuntimeState.Idle)) return@launch
            val sent = live?.stopMoveOwner(owner.receiver, owner.session, snapshot.fence.controlEpoch) ?: return@launch
            val observed = CompletableDeferred<CompanionReceipt>()
            sent.whenComplete { receipt, error -> if (receipt != null) observed.complete(receipt) else observed.completeExceptionally(error ?: IllegalStateException("Stop outcome unavailable")) }
            withTimeoutOrNull((deadline - nowMillis()).coerceAtLeast(1)) { observed.await() }?.let { result.complete(it) }
        }.invokeOnCompletion { if (!result.isDone) result.complete(CompanionReceipt(pending.operation.id, CompanionOperationStatus.Unknown,
            failure = companionProblem("connection_lost", uncertain = true))) }
        return result
    }
    /** The only normal destination-selection entry point, called from a human action. */
    fun chooseDestination(key: ReceiverKey): Boolean = synchronized(lock) {
        live?.let { return@synchronized it.choose(key) }
        val p = publication?.takeIf { it.client.isCurrent() && it.clock != null && it.presence?.selectionGrants == true } ?: return@synchronized false
        val fence = controller.chooseDestination(key) ?: return@synchronized false
        p.selection = null; p.connected = null
        p.scope.launch {
            val result = acquire(p, fence, key)
            if (!current(p, fence)) return@launch
            if (result == null) { controller.selectionUnavailable(fence); return@launch }
            p.selection = result.first; p.connected = result.second
            val selection = selection(p, result.first, result.second) ?: run { controller.selectionUnavailable(fence); return@launch }
            if (controller.publishSelection(fence, selection)) reads.withLock {
                if (current(p, fence)) readSnapshot(p, fence, result.second)
            }
        }
        true
    }
    /** Maintain only a still-selected, still-valid grant. Uncertain renewal is not replayed. */
    suspend fun renewSelected(): Boolean = reads.withLock {
        val p = publication ?: return@withLock false
        val fence = controller.readFence() ?: return@withLock false
        val old = p.selection ?: return@withLock false
        val active = controller.state.value.selection ?: return@withLock false
        val clock = p.clock ?: return@withLock false
        if (!current(p, fence) || active.validUntilMillis <= nowMillis() || controller.state.value.destinationStatus != DestinationStatus.Selected) return@withLock false
        val issued = issue(p)
        val id = issued.id
        val renewed = p.client.renew(old.grantId, RenewSelection(WireUuid(id), issued.issuedAt, old.revision))
        if (!current(p, fence)) return@withLock false
        val c1 = (renewed as? CompanionHttpResult.Success)?.value
        if (c1 == null || c1.state != SelectionState.Active || c1.target.incarnation != old.target.incarnation || c1.revision <= old.revision) {
            selectionFailure(p, fence, renewed); controller.selectionUnavailable(fence); return@withLock false
        }
        val upgraded = p.client.connect(issue(p).let { ConnectSelection(WireUuid(it.id), it.issuedAt, c1.grantId, c1.revision) })
        if (!current(p, fence)) return@withLock false
        val connected = (upgraded as? CompanionHttpResult.Success)?.value
        val selection = connected?.let { selection(p, c1, it) }
        if (selection == null || connected.targetIncarnation != c1.target.incarnation) {
            selectionFailure(p, fence, upgraded); controller.selectionUnavailable(fence); return@withLock false
        }
        p.selection = c1; p.connected = connected
        if (!controller.publishSelection(fence, selection)) return@withLock false
        readSnapshot(p, fence, connected)
        true
    }
    /** Explicit pair grant acquisition leaves normal Play destination untouched, including on failure. */
    suspend fun acquirePairEndpoint(key: ReceiverKey): CompanionPairEndpoint? {
        val p = synchronized(lock) { publication } ?: return null
        val fence = controller.readFence() ?: return null
        val grants = acquire(p, fence, key) ?: return null
        val selection = selection(p, grants.first, grants.second) ?: return null
        val queuePort = p.queue ?: return null
        // Queue reads bracket the same native snapshot. A moving source may cross
        // that read once; retry only factual reads, with the original choice fence.
        repeat(2) {
            val read = (p.client.playback(grants.second) as? CompanionHttpResult.Success)?.value ?: return null
            val snapshot = read.observation ?: return null
            if (!current(p, fence)) return null
            val native = admitSample(p, selection.target.key, snapshot, read) ?: return null
            val queue = queuePort.read(grants.second, snapshot)
            if (!current(p, fence)) return null
            if (queue != null && queue.expected == snapshot.expected() && queue.revision > 0 && queue.originalQueue?.revision == queue.revision) {
                val sample = p.samples[selection.target.key] ?: return null
                // Successful unchanged reads validate this pair without inventing a
                // new native sample or extending a displayed confirmation.
                val paired = native.copy(freshUntilMillis = sample.validatedUntilMillis, queueRevision = queue.revision,
                    oneOffs = queue.entries, continuation = queue.continuation, queueBoundaryPending = queue.boundaryPending)
                val session = read.session?.takeIf { it.ownerIncarnation.value == selection.target.key.incarnation &&
                    it.context == snapshot.context && it.queueRevision == queue.revision }
                if (p.service?.reliableTransferVersion == 2 && snapshot.context != null && session == null) return null
                return CompanionPairEndpoint(selection, paired, snapshot, grants.second, grants.first, queue, session)
            }
        }
        val message = "stage=pair_read reason=queue_unavailable_or_changed"
        com.ferrex.android.core.diagnostics.DiagnosticLog.info("CompanionTransfer", message)
        if (com.ferrex.android.BuildConfig.DEBUG) runCatching { android.util.Log.d("FerrexTransfer", message) }
        return null
    }
    private suspend fun acquire(p: Publication, fence: CompanionReadFence, key: ReceiverKey,
        failed: (CompanionHttpResult.Failure) -> Unit = {}): Pair<SelectionGrant, ConnectedGrant>? {
        val clock = p.clock ?: return null
        if (!current(p, fence) || controller.state.value.targets.none { it.key == key && it.eligibleUntilMillis > nowMillis() }) return null
        val issued = issue(p)
        val id = issued.id
        synchronized(lock) { if (current(p, fence)) mutable.value = state.value.copy(selectionRequestId = id, selectionProblem = null) }
        val chosen = p.client.select(SelectTarget(WireUuid(id), issued.issuedAt, WireUuid(key.deviceSessionId), WireUuid(key.incarnation)))
        if (!current(p, fence)) return null
        val c1 = (chosen as? CompanionHttpResult.Success)?.value
        if (c1 == null) { if (chosen is CompanionHttpResult.Failure) failed(chosen); selectionFailure(p, fence, chosen); return null }
        if (c1.state != SelectionState.Active || c1.target.state != PresenceState.Fresh || c1.revision < 0) return null
        val connected = p.client.connect(issue(p).let { ConnectSelection(WireUuid(it.id), it.issuedAt, c1.grantId, c1.revision) })
        if (!current(p, fence)) return null
        val grant = (connected as? CompanionHttpResult.Success)?.value
        if (grant == null) { if (connected is CompanionHttpResult.Failure) failed(connected); selectionFailure(p, fence, connected); return null }
        if (grant.targetIncarnation.value != key.incarnation || grant.revision < 0 || grant.selectionGrantId != c1.grantId) return null
        synchronized(lock) { if (current(p, fence)) mutable.value = state.value.copy(selectionRequestId = null, selectionProblem = null) }
        return c1 to grant
    }
    private fun selectionFailure(p: Publication, fence: CompanionReadFence, result: CompanionHttpResult<*>) = synchronized(lock) {
        if (current(p, fence)) mutable.value = state.value.copy(selectionProblem = (result as? CompanionHttpResult.Failure)?.reason ?: CompanionHttpFailure.InvalidResponse)
    }
    private fun selection(p: Publication, c1: SelectionGrant, grant: ConnectedGrant): CompanionSelection? = runCatching {
        val clock = requireNotNull(p.clock)
        val key = ReceiverKey(c1.target.deviceSessionId.value, c1.target.incarnation.value)
        val target = controller.state.value.targets.single { it.key == key && it.eligibleUntilMillis > nowMillis() }
        val deadline = minOf(clock.deadline(c1.expiresAt), clock.deadline(grant.expiresAt))
        require(deadline > nowMillis())
        CompanionSelection(p.client.authority, target, grant.grantId.value, grant.revision, deadline, grant.actions.neutral() intersect available(p))
    }.getOrNull()
    private suspend fun readSnapshot(p: Publication, fence: CompanionReadFence, grant: ConnectedGrant,
        failed: (CompanionHttpResult.Failure) -> Unit = {}): Boolean {
        val result = p.client.playback(grant)
        if (!current(p, fence)) return false
        if (result is CompanionHttpResult.Failure) {
            failed(result)
            if (live == null && result.status in setOf(401, 403, 404, 410)) controller.selectionUnavailable(fence)
            return false
        }
        val read = (result as CompanionHttpResult.Success).value
        val snapshot = read.observation ?: return false
        val selected = controller.state.value.selection ?: return false
        val observation = admitSample(p, selected.target.key, snapshot, read) ?: return false
        // Same-sequence metadata changes use their own factual cache publication; never manufacture an engine sequence.
        if (live != null) {
            val selection = p.selection?.let { selection(p, it, grant) }
            if (selection != null) live?.publishDurable(selection, observation)
        } else if (!controller.publishObservation(fence, observation)) controller.publishDisplay(fence, observation.receiver,
            observation.sessionId, observation.title, observation.subtitle)
        val queueFacts = p.queue?.read(grant, snapshot)
        if (current(p, fence) && queueFacts != null && queueFacts.expected == snapshot.expected() && queueFacts.revision >= 0 &&
            queueFacts.entries.size <= (p.service?.maxQueueEntries ?: 0) && queueFacts.entries.all { runCatching { WireUuid(it.id) }.isSuccess })
            if (controller.publishQueue(fence, observation.receiver, observation.sessionId, queueFacts.revision, queueFacts.entries, queueFacts.continuation, queueFacts.boundaryPending))
                { p.queueFrames[observation.receiver] = queueFacts; controller.state.value.observation?.let { live?.queue(it) } }
        return current(p, fence)
    }
    private fun admitSample(p: Publication, key: ReceiverKey, snapshot: ReceiverSnapshot,
        read: CompanionPlaybackRead? = null): CompanionObservation? = synchronized(p) {
        if (!current(p) || snapshot.fence.incarnation.value != key.incarnation || runCatching { snapshot.validate() }.isFailure) return@synchronized null
        val now = nowMillis()
        val seconds = p.presence?.presenceSeconds ?: return@synchronized null
        val validatedUntil = Math.addExact(now, Math.multiplyExact(seconds, 1000))
        val previous = p.samples[key]
        if (previous != null && snapshot.sequence < previous.snapshot.sequence) return@synchronized null
        if (previous?.snapshot?.sequence == snapshot.sequence) {
            if (previous.snapshot != snapshot) return@synchronized null
            val observation = previous.observation.withDisplay(snapshot.context).withPlayback(read)
            p.samples[key] = previous.copy(observation = observation, validatedUntilMillis = validatedUntil)
            return@synchronized observation
        }
        if (previous != null && (snapshot.fence.localGeneration < previous.snapshot.fence.localGeneration ||
            (snapshot.fence.localGeneration == previous.snapshot.fence.localGeneration && snapshot.fence.controlEpoch < previous.snapshot.fence.controlEpoch))) return@synchronized null
        // Native observation age changes only with its sequence. Successful reads
        // separately validate unchanged idle/paused state for durable operations.
        val observation = snapshot.neutral(key, now, validatedUntil, available(p)).withDisplay(snapshot.context).withPlayback(read).let { fresh ->
            val prior = controller.state.value.observation?.takeIf { it.receiver == key && it.sessionId == fresh.sessionId &&
                it.controlEpoch == fresh.controlEpoch && it.localGeneration == fresh.localGeneration }
            if (prior == null) fresh else fresh.copy(queueRevision = prior.queueRevision, oneOffs = prior.oneOffs,
                continuation = prior.continuation, queueBoundaryPending = prior.queueBoundaryPending)
        }
        p.samples[key] = Sample(snapshot, observation, validatedUntil)
        observation
    }
    private fun CompanionObservation.withPlayback(read: CompanionPlaybackRead?) = if (read == null) this
        else copy(logicalSession = read.session?.fence(), sessionPlayback = read.received)

    private fun CompanionObservation.withDisplay(context: PlaybackContext?): CompanionObservation {
        val display = context?.let(displayCache::display)
        return copy(title = display?.title ?: if (context == null) "No playback observed" else "Playback on selected device", subtitle = display?.subtitle)
    }
    private fun capture(p: Publication, operation: CompanionOperation): SubmitCommand? = run {
        if (!current(p) || operation.authority != p.client.authority) return@run null
        val issued = p.commandIssues.remove(operation.id) ?: return@run null
        val sample = p.samples[operation.selection.target.key] ?: return@run null
        val separate = (operation.command as? CompanionCommand.PlayItem)?.separatePlayback
        if (separate != null && (separate.authority != operation.authority || separate.receiver != operation.selection.target.key ||
            separate.expected != sample.snapshot.expected() || separate.choice != controller.readFence() ||
            sample.snapshot.context != null || sample.snapshot.state != RuntimeState.Idle ||
            p.queueFrames[separate.receiver]?.let { it.revision != separate.queueRevision || it.entries.isNotEmpty() || it.continuation != null || it.boundaryPending } != false)) return@run null
        val recovery = (operation.command as? CompanionCommand.PlayItem)?.recovery
        val queueReturn = (operation.command as? CompanionCommand.PlayItem)?.queueReturn
        if (queueReturn != null && (queueReturn.authority != operation.authority || queueReturn.receiver != operation.selection.target.key ||
                queueReturn.expected != sample.snapshot.expected() || queueReturn.queue.revision != operation.expectedQueueRevision ||
                p.queueFrames[queueReturn.receiver]?.originalQueue != queueReturn.queue)) return@run null
        val queued = (operation.command as? CompanionCommand.PlayItem)?.queuedRecovery
        if (queued != null && (queued.authority != operation.authority || queued.receiver != operation.selection.target.key ||
                queued.expected != sample.snapshot.expected() || queued.queue.revision != operation.expectedQueueRevision ||
                p.queueFrames[queued.receiver]?.originalQueue != queued.queue)) return@run null
        val transferRepair = (operation.command as? CompanionCommand.PlayItem)?.transferRecovery
        val playbackRepair = (operation.command as? CompanionCommand.PlayItem)?.playbackRecovery
        if (transferRepair != null && (transferRepair.authority != operation.authority || transferRepair.receiver != operation.selection.target.key ||
            transferRepair.expected != sample.snapshot.expected() || p.queueFrames[transferRepair.receiver]?.originalQueue != transferRepair.queue ||
            p.recoverableTransfers.none { it.operationId == transferRepair.origin.operationId && it.sequence == transferRepair.origin.sequence && it.targetFailure == transferRepair.origin.targetFailure })) return@run null
        if (playbackRepair != null && (playbackRepair.authority != operation.authority || playbackRepair.receiver != operation.selection.target.key ||
            playbackRepair.expected != sample.snapshot.expected() || p.queueFrames[playbackRepair.receiver]?.originalQueue != playbackRepair.queue ||
            !knownPlaybackRecovery(p, playbackRepair.origin))) return@run null
        if (recovery != null && p.recoverableChannels.none { it.operationId == recovery.operationId && it.sequence == recovery.sequence &&
                it.targetFailure == recovery.targetFailure && it.target == recovery.target }) return@run null
        val clock = p.clock ?: return@run null
        val seconds = p.service?.commandSeconds ?: return@run null
        if (seconds !in 1..300 || sample.validatedUntilMillis <= nowMillis()) return@run null
        // Preparing a live target may require network reads after issue time.
        // That elapsed time consumes the request budget; it cannot extend it.
        val expiry = minOf(Math.addExact(issued.monotonicMillis, seconds * 1000), operation.selection.validUntilMillis, sample.validatedUntilMillis)
        if (expiry <= nowMillis()) return@run null
        // Live and durable projections have separate sequence spaces. Preserve
        // the displayed generation/epoch/context checks, and use the factual
        // durable snapshot sequence when capturing a consequential operation.
        val captured = if (live == null) operation else operation.copy(expectedObservation = operation.expectedObservation?.copy(sequence = sample.snapshot.sequence))
        captureConnectedCommand(captured, sample.snapshot.expected(), issued.issuedAt,
            java.time.Instant.parse(issued.issuedAt).plusMillis(expiry - issued.monotonicMillis).toString())
    }
    /** Synchronous immutable pair capture for the released adapter; called inside existing command admission. */
    fun captureTransfer(operation: CompanionOperation): SubmitTransfer? {
        fun rejected(reason: String): SubmitTransfer? {
            val message = "stage=capture reason=$reason"
            com.ferrex.android.core.diagnostics.DiagnosticLog.info("CompanionTransfer", message)
            if (com.ferrex.android.BuildConfig.DEBUG) runCatching { android.util.Log.d("FerrexTransfer", message) }
            return null
        }
        val p = publication ?: return rejected("publication")
        val command = operation.command as? CompanionCommand.Transfer ?: return null
        val frame = command.frame ?: return null
        return synchronized(p) {
            if (!current(p) || operation.authority != p.client.authority || p.service?.transfer != true ||
                frame.source.selection != operation.selection || frame.destination.selection != command.destination ||
                frame.source.observation != operation.expectedObservation || frame.source.observation.queueRevision != operation.expectedQueueRevision ||
                (if (p.service?.reliableTransferVersion == 2) {
                    frame.source.session == null || command.destinationBusy && (!command.replaceBusyDestination || frame.destination.session == null)
                } else command.destinationBusy || frame.destination.snapshot.state != RuntimeState.Idle || frame.destination.snapshot.context != null) ||
                (!command.destinationBusy && (frame.destination.observation.oneOffs.isNotEmpty() || frame.destination.observation.continuation != null)) ||
                frame.source.observation.queueBoundaryPending || frame.destination.observation.queueBoundaryPending)
                return@synchronized rejected("frame_or_authority")
            val now = nowMillis()
            for ((index, endpoint) in listOf(frame.source, frame.destination).withIndex()) {
                val sample = p.samples[endpoint.selection.target.key] ?: return@synchronized rejected("sample_or_identity")
                val queue = endpoint.queue ?: return@synchronized rejected("endpoint${index}_queue_absent")
                if (queue.expected != endpoint.snapshot.expected() || queue.originalQueue?.revision != queue.revision ||
                    queue.revision != endpoint.observation.queueRevision) return@synchronized rejected("endpoint${index}_queue_changed")
                if (endpoint.grant == null || endpoint.selectionGrant == null || endpoint.grant.grantId.value != endpoint.selection.grantId ||
                    endpoint.grant.revision != endpoint.selection.grantRevision || endpoint.selection.authority != operation.authority || endpoint.observation.freshUntilMillis <= now || endpoint.selection.validUntilMillis <= now ||
                    endpoint.observation.queueRevision <= 0 ||
                    sample.snapshot.fence != endpoint.snapshot.fence || sample.snapshot.context != endpoint.snapshot.context ||
                    sample.snapshot.sequence < endpoint.snapshot.sequence || sample.validatedUntilMillis <= now) {
                    val reason = when {
                        endpoint.grant == null || endpoint.selectionGrant == null -> "grant_absent"
                        endpoint.grant.grantId.value != endpoint.selection.grantId || endpoint.grant.revision != endpoint.selection.grantRevision -> "grant_changed"
                        endpoint.selection.authority != operation.authority -> "authority"
                        endpoint.observation.freshUntilMillis <= now || endpoint.selection.validUntilMillis <= now || sample.validatedUntilMillis <= now -> "expired"
                        endpoint.observation.queueRevision <= 0 -> "queue_revision"
                        sample.snapshot.fence != endpoint.snapshot.fence -> "fence_changed"
                        sample.snapshot.context != endpoint.snapshot.context -> "context_changed"
                        else -> "sequence_regressed"
                    }
                    return@synchronized rejected("endpoint${index}_$reason")
                }
            }
            if (frame.source.snapshot.state !in setOf(RuntimeState.Playing, RuntimeState.Paused)) return@synchronized rejected("state_or_expiry")
            val issued = p.commandIssues.remove(operation.id) ?: return@synchronized rejected("sample_or_identity")
            val expiry = minOf(Math.addExact(issued.monotonicMillis, (p.service?.commandSeconds ?: return@synchronized rejected("sample_or_identity")) * 1000),
                frame.source.selection.validUntilMillis, frame.destination.selection.validUntilMillis,
                frame.source.observation.freshUntilMillis, frame.destination.observation.freshUntilMillis)
            if (expiry <= now) return@synchronized rejected("state_or_expiry")
            fun endpoint(e: CompanionPairEndpoint) = TransferEndpoint(WireUuid(e.selection.grantId), e.selection.grantRevision,
                e.snapshot.expected(), e.observation.queueRevision)
            SubmitTransfer(if (p.service?.reliableTransferVersion == 2) 2 else 1, WireUuid(operation.id), issued.issuedAt, java.time.Instant.parse(issued.issuedAt).plusMillis(expiry - issued.monotonicMillis).toString(),
                endpoint(frame.source), endpoint(frame.destination), com.ferrex.android.core.companion.wire.Placement.Now)
                .takeIf { runCatching { it.validate() }.isSuccess }
        }
    }
    fun captureReliableTransfer(operation: CompanionOperation, request: SubmitTransfer): SubmitReliableTransfer? {
        if (request.version != 2) return null
        val frame = (operation.command as? CompanionCommand.Transfer)?.frame ?: return null
        val source = frame.source.session ?: return null
        val destination = frame.destination.session
        val replacement = if (frame.destination.snapshot.context == null) null else ReplacePlaybackConsent(
            (destination ?: return null).fence(), frame.destination.snapshot.expected(), frame.destination.observation.queueRevision)
        return SubmitReliableTransfer(request, source.fence(), frame.source.snapshot.state,
            SemanticTrackPreferences.from(frame.source.snapshot), true, replacement).takeIf { runCatching { it.validate() }.isSuccess }
    }
    /** Completed server Started plus a current actual destination read; controller owns the final choice fence. */
    fun isTransferFollowCurrent(operation: CompanionOperation): Boolean {
        val p = publication ?: return false
        val state = controller.state.value
        return current(p) && operation.authority == p.client.authority && operation.command is CompanionCommand.Transfer &&
            state.authority == operation.authority && state.generation == operation.generation && state.selectionSequence == operation.selectionSequence &&
            state.destination?.key == operation.normalDestination && state.operationJournal.any {
                it.operation == operation && it.status == CompanionOperationStatus.Observed
            }
    }
    suspend fun publishTransferCompletion(operation: CompanionOperation, receipt: TransferReceipt): Boolean = reads.withLock {
        val p = publication ?: return@withLock false
        val command = operation.command as? CompanionCommand.Transfer ?: return@withLock false
        val frame = command.frame ?: return@withLock false
        if (!current(p) || operation.authority != p.client.authority || receipt.operationId.value != operation.id ||
            receipt.state != TransferState.DestinationStarted || !receipt.ownershipCommitted || receipt.observed !is ObservedEffect.Started ||
            receipt.destinationIncarnation.value != command.destination.target.key.incarnation) return@withLock false
        val s = controller.state.value
        if (s.authority != operation.authority || s.generation != operation.generation || s.selectionSequence != operation.selectionSequence ||
            s.destination?.key != operation.normalDestination) return@withLock false
        val grant = frame.destination.grant ?: return@withLock false
        if (grant.grantId.value != command.destination.grantId || grant.revision != command.destination.grantRevision ||
            grant.targetIncarnation.value != command.destination.target.key.incarnation) return@withLock false
        val read = (p.client.playback(grant) as? CompanionHttpResult.Success)?.value ?: return@withLock false
        val snapshot = read.observation ?: return@withLock false
        val started = receipt.observed as ObservedEffect.Started
        val original = frame.destination.snapshot.fence
        if (!current(p) || snapshot.context != started.context || snapshot.fence.incarnation != original.incarnation ||
            snapshot.fence.controlEpoch != original.controlEpoch || snapshot.fence.localGeneration <= original.localGeneration)
            return@withLock false
        val observation = admitSample(p, command.destination.target.key, snapshot, read) ?: return@withLock false
        val c1 = frame.destination.selectionGrant ?: return@withLock false
        if (c1.grantId != grant.selectionGrantId || c1.target.incarnation != grant.targetIncarnation) return@withLock false
        if (!controller.publishCompletedTransfer(operation.id, observation)) return@withLock false
        p.selection = c1; p.connected = grant
        live?.let { if (!it.choose(command.destination.target.key)) return@withLock false }
        true
    }
    fun request(command: CompanionCommand, expectedChoice: CompanionReadFence? = null, stillChosen: () -> Boolean = { true }): CompletableFuture<CompanionReceipt> { tick(); return controller.request(command, expectedChoice, stillChosen).also { retainForegroundDeadline() } }
    /** Pure cached query for the original rendered target/frame; no tick, IO, staging or operation capture. */
    fun displayedPlayAvailability(target: CompanionStartTarget, displayed: CompanionActionFence): CompanionPlayAvailability =
        displayedPlayAvailability(target, displayed, null, null)
    internal fun displayedPlayAvailability(target: CompanionStartTarget, displayed: CompanionActionFence,
        recovery: CompanionChannelRecoveryOrigin?, queueReturn: CompanionQueueReturnFrame?, queuedRecovery: CompanionQueuedPlaybackRecoveryFrame? = null,
        transferRecovery: CompanionTransferRecoveryFrame? = null, playbackRecovery: CompanionPlaybackRecoveryFrame? = null): CompanionPlayAvailability {
        fun denied(code: String) = CompanionPlayAvailability(problem = companionProblem(code))
        val p = publication ?: return denied("binding_changed")
        val state = controller.state.value
        val nowCommand = CompanionCommand.PlayItem(target, Placement.Now, recovery, queueReturn, queuedRecovery, transferRecovery, playbackRecovery)
        if (!current(p, displayed.readFence)) return denied("binding_changed")
        if (!displayed.matches(state, nowCommand)) return denied("playback_changed")
        val read = this.state.value
        if (read.playbackReadFence == displayed.readFence && read.playbackReadProblem != null)
            return CompanionPlayAvailability(problem = read.playbackReadProblem)
        val sample = p.samples[displayed.receiver] ?: return denied("receiver_read_pending")
        val observation = state.observation ?: return denied("receiver_read_pending")
        val service = p.service ?: return denied("receiver_read_pending")
        if (!service.commandLifecycle) return denied("playback_not_supported")
        val kind = when (target) {
            is CompanionStartTarget.FiniteChannel -> ContextKind.FiniteChannel
            is CompanionStartTarget.PersonalChannel -> ContextKind.PersonalChannel
            is CompanionStartTarget.Movie, is CompanionStartTarget.Episode -> ContextKind.Ordinary
        }
        val snapshot = sample.snapshot
        if ((live == null && (sample.observation.freshUntilMillis <= nowMillis() || snapshot.sequence != observation.sequence)) ||
            snapshot.fence.incarnation.value != displayed.receiver.incarnation || snapshot.fence.controlEpoch != displayed.controlEpoch ||
            snapshot.fence.localGeneration != displayed.localGeneration) return denied("playback_changed")
        if (kind !in service.contexts || kind !in snapshot.capabilities.contexts ||
            ActionKind.PlaySelected !in service.actions || ActionKind.PlaySelected !in snapshot.capabilities.actions)
            return denied("playback_not_supported")
        val idle = snapshot.state == RuntimeState.Idle && snapshot.context == null
        val channel = kind != ContextKind.Ordinary
        val selectedReplacement = recovery == null && queueReturn == null && queuedRecovery == null && transferRecovery == null && playbackRecovery == null &&
            snapshot.state in setOf(RuntimeState.Playing, RuntimeState.Paused)
        val channelSource = snapshot.context.isChannelSource() && snapshot.context?.contextKind() in service.contexts &&
            snapshot.context?.contextKind() in snapshot.capabilities.contexts
        val ordinarySource = snapshot.context is PlaybackContext.Ordinary && ContextKind.Ordinary in service.contexts
        val nowSource = idle || selectedReplacement && (channelSource || ordinarySource)
        val now = nowSource && CompanionController.canRequest(state, nowCommand, nowMillis())
        val next = !channel && recovery == null && queueReturn == null && queuedRecovery == null && transferRecovery == null && playbackRecovery == null && service.queue && p.queue != null &&
            CompanionController.canRequest(state, CompanionCommand.PlayItem(target, Placement.Next), nowMillis())
        if (now || next) return CompanionPlayAvailability(now, next)
        val blocking = state.operationJournal.lastOrNull {
            it.operation.authority == state.authority && it.operation.id !in state.consumedRepairOrigins &&
                it.status in setOf(CompanionOperationStatus.Sending, CompanionOperationStatus.Accepted, CompanionOperationStatus.Unknown) &&
                (it.operation.selection.target.key == displayed.receiver ||
                    (it.operation.command as? CompanionCommand.Transfer)?.destination?.target?.key == displayed.receiver)
        }
        return if (blocking != null) CompanionPlayAvailability(problem = companionProblem("previous_output_unresolved")
            .copy(recovery = CompanionRecoveryAction.CheckOriginal), blockingOperationId = blocking.operation.id)
            else denied("receiver_not_ready")
    }
    fun captureDisplayedQueueReturn(target: CompanionStartTarget, displayed: CompanionActionFence): CompanionQueueReturnFrame? {
        return captureDisplayedQueuePlaybackResume(target, displayed, false)
    }
    private fun knownPlaybackRecovery(p: Publication, origin: CompanionPlaybackRecoveryOrigin): Boolean {
        val known = p.commandFacts[origin.operationId.value] ?: return false
        return known.lastReceipt?.sequence == origin.sequence && known.lastReceipt?.observed == null &&
            (known.channelFacts?.targetFailedBeforeEffect ?: known.retiredFacts?.targetFailedBeforeEffect) == origin.targetFailure
    }
    private fun repairQueue(originScope: CompanionRecoveryScope, oldReceiver: ReceiverKey,
        failed: ReplacementTargetBeforeEffect, oldQueue: QueueSnapshot?, displayed: CompanionActionFence,
        explicitCarry: Boolean): Pair<ExpectedPlayback, QueueSnapshot>? {
        val p = publication ?: return null
        if (originScope != p.client.authority.recoveryScope || oldReceiver.deviceSessionId != displayed.receiver.deviceSessionId ||
            !current(p, displayed.readFence) || !displayed.matchesRead(controller.state.value)) return null
        val sample = p.samples[displayed.receiver]?.snapshot ?: return null
        val facts = p.queueFrames[displayed.receiver] ?: return null
        val queue = facts.originalQueue ?: return null
        if (sample.context != null || sample.state != RuntimeState.Idle || facts.expected != sample.expected() ||
            queue.revision != displayed.queueRevision || queue.revision <= 0 || queue.boundaryPending) return null
        if (oldReceiver.incarnation == displayed.receiver.incarnation) {
            if (explicitCarry || sample.fence.controlEpoch < failed.expected.controlEpoch ||
                sample.fence.controlEpoch == failed.expected.controlEpoch && sample.fence.localGeneration <= failed.expected.localGeneration) return null
        } else if (!explicitCarry || oldQueue == null || oldQueue.revision <= 0 || oldQueue.boundaryPending || queue.entries.isNotEmpty() || queue.continuation != null) return null
        return sample.expected() to queue
    }
    fun captureDisplayedTransferRecovery(origin: CompanionTransferRecoveryOrigin, displayed: CompanionActionFence,
        explicitRetiredCarry: Boolean = false): CompanionTransferRecoveryFrame? {
        val p = publication ?: return null
        if (p.recoverableTransfers.none { it.operationId == origin.operationId && it.sequence == origin.sequence && it.targetFailure == origin.targetFailure }) return null
        val (expected, queue) = repairQueue(origin.scope, origin.receiver, origin.targetFailure, origin.retiredQueue, displayed, explicitRetiredCarry) ?: return null
        return CompanionTransferRecoveryFrame(origin, p.client.authority, displayed.receiver, expected, queue, if (explicitRetiredCarry) origin.retiredQueue?.revision else null)
    }
    fun captureDisplayedPlaybackRecovery(origin: CompanionPlaybackRecoveryOrigin, displayed: CompanionActionFence,
        explicitRetiredCarry: Boolean = false): CompanionPlaybackRecoveryFrame? {
        val p = publication ?: return null
        if (!knownPlaybackRecovery(p, origin)) return null
        val (expected, queue) = repairQueue(origin.scope, origin.receiver, origin.targetFailure, origin.retiredQueue, displayed, explicitRetiredCarry) ?: return null
        return CompanionPlaybackRecoveryFrame(origin, p.client.authority, displayed.receiver, expected, queue, if (explicitRetiredCarry) origin.retiredQueue?.revision else null)
    }
    /** Explicit original displayed-scope read, including only a supplied known old Waiting origin. */
    suspend fun resolveDisplayedQueueReturn(displayed: CompanionActionFence,
        origin: CompanionRetiredWaitingOrigin? = null): CompanionQueueReturnFrame? = reads.withLock {
        val p = publication ?: return@withLock null
        if (!current(p, displayed.readFence) || !displayed.matchesRead(controller.state.value)) return@withLock null
        val sample = p.samples[displayed.receiver] ?: return@withLock null
        val queue = p.queueFrames[displayed.receiver]?.originalQueue ?: return@withLock null
        val grant = p.connected?.takeIf { it.grantId.value == displayed.grantId && it.revision == displayed.grantRevision } ?: return@withLock null
        if (queue.revision != displayed.queueRevision || queue.boundaryPending || queue.revision <= 0 ||
            origin != null && (origin.scope != p.client.authority.recoveryScope || origin.receiver.deviceSessionId != displayed.receiver.deviceSessionId ||
                origin.receiver.incarnation == displayed.receiver.incarnation)) return@withLock null
        val facts = (p.client.queueReturnTarget(grant, origin?.operationId) as? CompanionHttpResult.Success)?.value ?: return@withLock null
        val after = (p.client.state(grant) as? CompanionHttpResult.Success)?.value ?: return@withLock null
        val afterQueue = (p.client.queue(grant) as? CompanionHttpResult.Success)?.value ?: return@withLock null
        if (!current(p, displayed.readFence) || !displayed.matchesRead(controller.state.value) || after.expected() != sample.snapshot.expected() ||
            afterQueue != queue || facts.queueRevision != queue.revision || facts.retiredQueue != origin?.locator() ||
            p.queueFrames[displayed.receiver]?.originalQueue != queue) return@withLock null
        val frame = CompanionQueueReturnFrame(p.client.authority, displayed.receiver, sample.snapshot.expected(), queue,
            (origin?.queue ?: queue).entries.isNotEmpty(), origin, facts, displayed)
        p.resolvedReturns["${displayed.receiver.incarnation}:${origin?.operationId?.value.orEmpty()}"] = frame
        frame
    }
    /** Explicit restoration request. Target comes from the authorized card; server resolves the exact retained ref. */
    fun captureDisplayedRetiredQueuePlaybackResume(origin: CompanionRetiredWaitingOrigin, target: CompanionStartTarget,
        displayed: CompanionActionFence): CompanionQueueReturnFrame? {
        val p = publication ?: return null
        if (origin.scope != p.client.authority.recoveryScope || origin.receiver.deviceSessionId != displayed.receiver.deviceSessionId ||
            origin.receiver.incarnation == displayed.receiver.incarnation || !current(p, displayed.readFence) ||
            !displayed.matches(controller.state.value, CompanionCommand.PlayItem(target, Placement.Now))) return null
        val sample = p.samples[displayed.receiver] ?: return null
        val facts = p.queueFrames[displayed.receiver] ?: return null
        val queue = facts.originalQueue ?: return null
        if (facts.expected != sample.snapshot.expected() || facts.revision != displayed.queueRevision || sample.snapshot.state != RuntimeState.Idle ||
            sample.snapshot.context != null || queue.revision <= 0 || queue.boundaryPending || queue.entries.isNotEmpty() || queue.continuation != null) return null
        val frame = CompanionQueueReturnFrame(p.client.authority, displayed.receiver, sample.snapshot.expected(), queue,
            origin.queue.entries.isNotEmpty(), origin,
            p.resolvedReturns["${displayed.receiver.incarnation}:${origin.operationId.value}"]?.takeIf {
                it.authority == p.client.authority && it.expected == sample.snapshot.expected() && it.queue == queue && it.displayed == displayed
            }?.returnTarget)
        return frame.takeIf { it.matchesTarget(target) }
    }
    fun captureDisplayedQueuePlaybackResume(target: CompanionStartTarget, displayed: CompanionActionFence): CompanionQueueReturnFrame? =
        captureDisplayedQueuePlaybackResume(target, displayed, true)
    private fun captureDisplayedQueuePlaybackResume(target: CompanionStartTarget, displayed: CompanionActionFence, allowHead: Boolean): CompanionQueueReturnFrame? {
        val p = publication ?: return null
        if (!current(p, displayed.readFence) || !displayed.matches(controller.state.value, CompanionCommand.PlayItem(target, Placement.Now))) return null
        val sample = p.samples[displayed.receiver] ?: return null
        val facts = p.queueFrames[displayed.receiver] ?: return null
        val queue = facts.originalQueue ?: return null
        if (facts.expected != sample.snapshot.expected() || facts.revision != displayed.queueRevision || sample.snapshot.state != RuntimeState.Idle ||
            sample.snapshot.context != null || queue.boundaryPending || queue.revision <= 0) return null
        if (queue.entries.isNotEmpty()) {
            val selected = runCatching { target.wireTarget() }.getOrNull() ?: return null
            if (!allowHead || selected != queue.entries.first().target || queue.entries.first().entryId in queue.unavailableEntryIds) return null
            return CompanionQueueReturnFrame(p.client.authority, displayed.receiver, sample.snapshot.expected(), queue, true)
        }
        val kind = when (target) { is CompanionStartTarget.FiniteChannel -> ContextKind.FiniteChannel; is CompanionStartTarget.PersonalChannel -> ContextKind.PersonalChannel; else -> return null }
        if (queue.continuation != kind) return null
        val frame = CompanionQueueReturnFrame(p.client.authority, displayed.receiver, sample.snapshot.expected(), queue,
            returnTarget = facts.returnTarget?.takeIf { facts.returnTargetGrantId?.value == displayed.grantId && facts.returnTargetGrantRevision == displayed.grantRevision }
                ?: p.resolvedReturns["${displayed.receiver.incarnation}:"]?.takeIf {
                it.authority == p.client.authority && it.expected == sample.snapshot.expected() && it.queue == queue && it.displayed == displayed
            }?.returnTarget)
        return frame.takeIf { it.matchesTarget(target) }
    }
    fun captureDisplayedQueuedRecovery(origin: CompanionQueuedPlaybackRecoveryOrigin, displayed: CompanionActionFence,
                                      explicitRetiredCarry: Boolean = false): CompanionQueuedPlaybackRecoveryFrame? {
        val p = publication ?: return null
        if (!current(p, displayed.readFence) || origin.scope != p.client.authority.recoveryScope ||
            origin.receiver.deviceSessionId != displayed.receiver.deviceSessionId ||
            !displayed.matches(controller.state.value, CompanionCommand.PlayItem(origin.target, Placement.Now))) return null
        val sample = p.samples[displayed.receiver] ?: return null
        val facts = p.queueFrames[displayed.receiver] ?: return null
        val queue = facts.originalQueue ?: return null
        if (facts.expected != sample.snapshot.expected() || facts.revision != displayed.queueRevision || sample.snapshot.state != RuntimeState.Idle ||
            sample.snapshot.context != null || queue.boundaryPending || queue.revision <= 0) return null
        var retiredRevision: Long? = null
        if (explicitRetiredCarry) {
            val old = origin.retiredBoundary ?: return null
            if (origin.receiver.incarnation == displayed.receiver.incarnation || origin.originalReceiverAuthSessionId?.value == p.client.authority.serverAuthSessionId ||
                old.loadEffectUnknown || old.lastReceipt.targetFailedBeforeEffect != origin.targetFailure || old.lastReceipt.sequence != origin.sequence ||
                old.queue.boundaryPending || old.queue.revision <= 0 || queue.entries.isNotEmpty() || queue.continuation != null) return null
            retiredRevision = old.queue.revision
        } else if (origin.receiver.incarnation != displayed.receiver.incarnation && !origin.oldQueueKnownEmpty) return null
        val native = sample.snapshot.fence; val failed = origin.targetFailure.expected
        if (native.incarnation == failed.incarnation && (native.controlEpoch < failed.controlEpoch ||
                native.controlEpoch == failed.controlEpoch && native.localGeneration <= failed.localGeneration)) return null
        return CompanionQueuedPlaybackRecoveryFrame(origin, p.client.authority, displayed.receiver, sample.snapshot.expected(), queue, retiredRevision)
    }
    fun request(displayed: CompanionDisplayedCommand, expectedChoice: CompanionReadFence? = null, stillChosen: () -> Boolean = { true }): CompletableFuture<CompanionReceipt> { tick(); return controller.request(displayed, expectedChoice, stillChosen).also { retainForegroundDeadline() } }
    fun close() { stopUpdates(); durableNotifications.close(); durableUpdates.cancel(); bind(null) }
    fun checkStatus(operationId: String? = null): Boolean = controller.readback(operationId)

    /** Explicit cold-history GET reconciliation. Retired facts never become active command/grant authority. */
    suspend fun reconcileHistory(): Boolean {
        val p = synchronized(lock) { publication } ?: return false
        val recovered = p.client.recover()
        if (!current(p) || recovered !is CompanionHttpResult.Success) return false
        val history = recovered.value.map { old ->
            val result = if (old.originalAuthSessionId?.value == p.client.authority.serverAuthSessionId && old.originalAuthSessionId != null) {
                when (val reply = p.client.readback(old)) {
                    is CompanionHttpResult.Success -> CompanionHistory(old.operationId.value, if (reply.value.definiteTerminal()) CompanionJournalPhase.Settled else old.phase, reply.value, old.retiredFacts)
                    is CompanionHttpResult.Failure -> CompanionHistory(old.operationId.value, old.phase, old.lastReceipt, old.retiredFacts, reply.reason)
                }
            } else when (val reply = p.client.retiredFacts(old)) {
                is CompanionHttpResult.Success -> CompanionHistory(old.operationId.value, if (reply.value.effectUnknown) CompanionJournalPhase.Retired else CompanionJournalPhase.Settled, reply.value.lastReceipt, reply.value)
                is CompanionHttpResult.Failure -> CompanionHistory(old.operationId.value, old.phase, old.lastReceipt, old.retiredFacts, reply.reason)
            }
            result
        }
        val transfers = (p.client.recoverTransfers() as? CompanionHttpResult.Success)?.value ?: return false
        val transferHistory = transfers.map { old ->
            if (old.originalAuthSessionId.value == p.client.authority.serverAuthSessionId) when (val result = p.client.transferFacts(old)) {
                is CompanionHttpResult.Success -> CompanionTransferHistory(old.operationId.value, old.phase, result.value, old.retiredFacts)
                is CompanionHttpResult.Failure -> CompanionTransferHistory(old.operationId.value, old.phase, old.lastReceipt, old.retiredFacts, result.reason)
            } else when (val result = p.client.retiredTransferFacts(old)) {
                is CompanionHttpResult.Success -> CompanionTransferHistory(old.operationId.value, CompanionJournalPhase.Retired, result.value.receipt, result.value)
                is CompanionHttpResult.Failure -> CompanionTransferHistory(old.operationId.value, old.phase, old.lastReceipt, old.retiredFacts, result.reason)
            }
        }
        val latest = (p.client.recover() as? CompanionHttpResult.Success)?.value ?: return false
        val latestTransfers = (p.client.recoverTransfers() as? CompanionHttpResult.Success)?.value ?: return false
        synchronized(lock) { if (!current(p)) return false; mutable.value = state.value.copy(history = history.map { item ->
            item.copy(channelRecovery = latest.singleOrNull { it.operationId.value == item.operationId }?.let(CompanionChannelRecoveryOrigin::fromCommand))
        }, transferHistory = transferHistory.map { item ->
            val latest = latestTransfers.singleOrNull { it.operationId.value == item.operationId }
            item.copy(phase = latest?.phase ?: item.phase, recovery = latest?.let(CompanionTransferRecoveryOrigin::fromTransfer))
        }) }
        loadRecovery(p)
        return true
    }
    private suspend fun loadRecovery(p: Publication): Boolean {
        val recovered = p.client.recover()
        if (recovered !is CompanionHttpResult.Success || !current(p)) return false
        val transfers = p.client.recoverTransfers()
        if (transfers !is CompanionHttpResult.Success || !current(p)) return false
        val repairHistory = p.client.recoverRepairHistory()
        if (repairHistory !is CompanionHttpResult.Success || !current(p)) return false
        synchronized(lock) {
            if (!current(p)) return false
            val consumed = repairHistory.value.filter { it.lastReceipt?.executionId != null }.mapNotNull { it.transferRecoveryIntent?.originOperationId?.value }.toSet()
            val consumedCommands = repairHistory.value.filter { it.lastReceipt?.executionId != null }.mapNotNull { it.playbackRecoveryIntent?.originOperationId?.value }.toSet()
            p.recoverableChannels = recovered.value.filter { it.operationId.value !in consumedCommands }.mapNotNull(CompanionChannelRecoveryOrigin::fromCommand)
            p.recoverableTransfers = transfers.value.filter { it.operationId.value !in consumed }.mapNotNull(CompanionTransferRecoveryOrigin::fromTransfer)
            p.commandFacts = recovered.value.filter { it.operationId.value !in consumedCommands }.associateBy { it.operationId.value }
            controller.readFence()?.let { controller.publishConsumedRepairOrigins(it, consumed + consumedCommands) }
        }
        return true
    }
    private fun available(p: Publication): Set<CompanionCapability> {
        val caps = p.service ?: return emptySet()
        if (!caps.commandLifecycle) return emptySet()
        val enabled = caps.actions.neutral().toMutableSet()
        if (!caps.queue || p.queue == null) enabled.removeAll(setOf(CompanionCapability.PlayNext, CompanionCapability.RemoveOneOff, CompanionCapability.MoveOneOff))
        // Transfer stays unavailable until its exact adapter and coordinated completion are installed.
        if (!caps.transfer || p.transfer == null) enabled.remove(CompanionCapability.Transfer)
        return enabled
    }
}

private fun ReceiverPresence.neutral(clock: CompanionServiceClock, allowed: Set<CompanionCapability>) = CompanionTarget(
    ReceiverKey(deviceSessionId.value, incarnation.value), deviceName,
    when (platform) { ReceiverPlatform.AndroidPhone -> CompanionPlatform.AndroidPhone; ReceiverPlatform.AndroidTv -> CompanionPlatform.AndroidTv; ReceiverPlatform.Iced -> CompanionPlatform.Iced },
    clock.deadline(expiresAt), allowed)
internal fun List<ActionKind>.neutral(): Set<CompanionCapability> = flatMap { action -> when (action) {
    ActionKind.Play -> listOf(CompanionCapability.Play); ActionKind.Pause -> listOf(CompanionCapability.Pause); ActionKind.Seek -> listOf(CompanionCapability.Seek)
    ActionKind.NextEpisode -> listOf(CompanionCapability.NextEpisode); ActionKind.NextItem -> listOf(CompanionCapability.NextItem); ActionKind.NextTurn -> listOf(CompanionCapability.NextTurn)
    ActionKind.SetVolume -> listOf(CompanionCapability.Volume); ActionKind.SetMuted -> listOf(CompanionCapability.Mute)
    ActionKind.SelectAudio -> listOf(CompanionCapability.AudioTrack); ActionKind.SelectSubtitle -> listOf(CompanionCapability.SubtitleTrack)
    ActionKind.PlaySelected -> listOf(CompanionCapability.PlayNow, CompanionCapability.PlayNext)
    ActionKind.QueueRemove -> listOf(CompanionCapability.RemoveOneOff); ActionKind.QueueMove -> listOf(CompanionCapability.MoveOneOff); ActionKind.Transfer -> listOf(CompanionCapability.Transfer)
} }.toSet()
private fun ReceiverSnapshot.neutral(key: ReceiverKey, now: Long, deadline: Long, allowed: Set<CompanionCapability>): CompanionObservation {
    val session = when (val c = context) { is PlaybackContext.Ordinary -> c.binding.viewingId.value; is PlaybackContext.FiniteChannel -> c.ticket.sessionId.value; is PlaybackContext.PersonalChannel -> c.ticket.sessionId.value; null -> null }
    val revision = when (val c = context) { is PlaybackContext.Ordinary -> c.binding.revision; is PlaybackContext.FiniteChannel -> c.sessionRevision; is PlaybackContext.PersonalChannel -> c.sessionRevision; null -> 0 }
    val kind = when (val c = context) { is PlaybackContext.Ordinary -> if (c.binding.mediaId.kind == MediaId.Kind.Movie) CompanionContextKind.OrdinaryMovie else CompanionContextKind.OrdinaryEpisode; is PlaybackContext.FiniteChannel -> CompanionContextKind.FiniteChannel; is PlaybackContext.PersonalChannel -> CompanionContextKind.PersonalChannel; null -> null }
    val next = when (kind) { CompanionContextKind.OrdinaryEpisode -> CompanionNext.Episode; CompanionContextKind.FiniteChannel -> CompanionNext.Item; CompanionContextKind.PersonalChannel -> CompanionNext.Turn; else -> null }
    return CompanionObservation(key, sequence, session, revision, fence.controlEpoch, session, "", status = when (state) {
        RuntimeState.Idle -> CompanionPlaybackStatus.Idle; RuntimeState.Loading -> CompanionPlaybackStatus.Loading; RuntimeState.Playing -> CompanionPlaybackStatus.Playing
        RuntimeState.Paused -> CompanionPlaybackStatus.Paused; RuntimeState.Seeking -> CompanionPlaybackStatus.Seeking; RuntimeState.Ended -> CompanionPlaybackStatus.Ended; RuntimeState.Failed -> CompanionPlaybackStatus.Failed
    }, positionMillis = position?.positionMs, durationMillis = position?.durationMs, observedAtMillis = now, freshUntilMillis = deadline,
        capabilities = capabilities.actions.neutral() intersect allowed, next = next, volume = volume?.level?.div(1000f), muted = volume?.muted,
        audioTracks = audioTracks.mapIndexed { index, track -> CompanionTrack(track.id, track.companionLabel(false, index), track.id == selectedAudio) },
        subtitleTracks = subtitleTracks.mapIndexed { index, track -> CompanionTrack(track.id, track.companionLabel(true, index), track.id == selectedSubtitle) },
        localGeneration = fence.localGeneration, contextKind = kind)
}
