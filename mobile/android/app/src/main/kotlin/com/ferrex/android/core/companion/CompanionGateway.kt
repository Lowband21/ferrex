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
    val retiredFacts: RetiredCommandFacts?, val problem: CompanionHttpFailure? = null)
data class CompanionGatewayState(val refreshing: Boolean = false, val selectionRequestId: String? = null,
    val selectionProblem: CompanionHttpFailure? = null, val history: List<CompanionHistory> = emptyList())
data class CompanionPairEndpoint(val selection: CompanionSelection, val observation: CompanionObservation,
    internal val snapshot: ReceiverSnapshot)
data class CompanionQueueFacts(val expected: ExpectedPlayback, val revision: Long, val entries: List<CompanionOneOff>,
    val continuation: CompanionContinuation? = null, val boundaryPending: Boolean = false)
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
    private data class Sample(val snapshot: ReceiverSnapshot, val observation: CompanionObservation)
    private class Publication(val client: ConnectedCompanionClient, val scope: CoroutineScope,
        val queue: CompanionQueuePort?, val transfer: CompanionOperationTransport?) {
        @Volatile var clock: CompanionServiceClock? = null
        @Volatile var presence: PresenceCapabilities? = null
        @Volatile var service: ConnectedServiceCapabilities? = null
        @Volatile var selection: SelectionGrant? = null
        @Volatile var connected: ConnectedGrant? = null
        @Volatile var recoveryLoaded = false
        @Volatile var unresolvedIncarnations = emptySet<String>()
        val samples = ConcurrentHashMap<ReceiverKey, Sample>()
        val commandIssues = ConcurrentHashMap<String, CompanionRequestIdentity>()
        lateinit var transport: ConnectedOperationTransport
    }
    @Volatile private var publication: Publication? = null
    private var updates: Job? = null
    private val router = object : CompanionOperationTransport {
        override fun submit(operation: CompanionOperation, complete: (CompanionReceipt) -> Unit) {
            val p = publication?.takeIf { it.client.authority == operation.authority && it.client.isCurrent() && it.scope.isActive }
            if (p == null) complete(CompanionReceipt(operation.id, CompanionOperationStatus.Rejected)) else p.transport.submit(operation, complete)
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
                if (publication != null) {
                    try { refresh() } catch (cancelled: CancellationException) { throw cancelled }
                    catch (_: Exception) { controller.expire() }
                }
                delay(intervalMillis)
            }
        }
        true
    }
    fun stopUpdates() = synchronized(lock) { updates?.cancel(); updates = null }

    suspend fun refresh(): Boolean = reads.withLock {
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
            if (!loadRecovery(p)) return@withLock disable(p, fence)
            p.presence = (presence as? CompanionHttpResult.Success)?.value
            p.clock = p.presence?.let { runCatching { CompanionServiceClock.capture(it.serverTime, start, arrived) }.getOrNull() }
            p.service = (p.client.capabilities() as? CompanionHttpResult.Success)?.value
            if (!current(p, fence)) return@withLock false
            val clock = p.clock ?: return@withLock disable(p, fence)
            val targets = (p.client.targets() as? CompanionHttpResult.Success)?.value ?: return@withLock disable(p, fence)
            val mapped = targets.mapNotNull { target ->
                if (target.state != PresenceState.Fresh || target.sequence < 0 || target.deviceName.isBlank()) null
                else runCatching { target.neutral(clock, if (target.incarnation.value in p.unresolvedIncarnations) emptySet() else available(p)) }.getOrNull()
            }
            if (!current(p, fence) || !controller.publishTargets(fence, mapped)) return@withLock false
            val grant = p.connected
            if (grant != null && controller.state.value.selection?.grantId == grant.grantId.value) readSnapshot(p, fence, grant)
            true
        } finally {
            synchronized(lock) { if (current(p)) mutable.value = state.value.copy(refreshing = false) }
        }
    }
    private fun disable(p: Publication, fence: CompanionReadFence): Boolean {
        if (current(p, fence)) controller.publishTargets(fence, controller.state.value.targets.map { it.copy(capabilities = emptySet()) })
        return false
    }

    /** The only normal destination-selection entry point, called from a human action. */
    fun chooseDestination(key: ReceiverKey): Boolean = synchronized(lock) {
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
        val snapshot = (p.client.state(grants.second) as? CompanionHttpResult.Success)?.value ?: return null
        if (!current(p, fence)) return null
        val observation = admitSample(p, selection.target.key, snapshot) ?: return null
        return CompanionPairEndpoint(selection, observation, snapshot)
    }
    private suspend fun acquire(p: Publication, fence: CompanionReadFence, key: ReceiverKey): Pair<SelectionGrant, ConnectedGrant>? {
        val clock = p.clock ?: return null
        if (!current(p, fence) || controller.state.value.targets.none { it.key == key && it.eligibleUntilMillis > nowMillis() }) return null
        val issued = issue(p)
        val id = issued.id
        synchronized(lock) { if (current(p, fence)) mutable.value = state.value.copy(selectionRequestId = id, selectionProblem = null) }
        val chosen = p.client.select(SelectTarget(WireUuid(id), issued.issuedAt, WireUuid(key.deviceSessionId), WireUuid(key.incarnation)))
        if (!current(p, fence)) return null
        val c1 = (chosen as? CompanionHttpResult.Success)?.value
        if (c1 == null) { selectionFailure(p, fence, chosen); return null }
        if (c1.state != SelectionState.Active || c1.target.state != PresenceState.Fresh || c1.revision < 0) return null
        val connected = p.client.connect(issue(p).let { ConnectSelection(WireUuid(it.id), it.issuedAt, c1.grantId, c1.revision) })
        if (!current(p, fence)) return null
        val grant = (connected as? CompanionHttpResult.Success)?.value
        if (grant == null) { selectionFailure(p, fence, connected); return null }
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
    private suspend fun readSnapshot(p: Publication, fence: CompanionReadFence, grant: ConnectedGrant) {
        val result = p.client.state(grant)
        if (!current(p, fence)) return
        if (result is CompanionHttpResult.Failure) {
            if (result.status in setOf(401, 403, 404, 409, 410)) controller.selectionUnavailable(fence)
            return
        }
        val snapshot = (result as CompanionHttpResult.Success).value ?: return
        val selected = controller.state.value.selection ?: return
        val observation = admitSample(p, selected.target.key, snapshot) ?: return
        // Same-sequence metadata changes use their own factual cache publication; never manufacture an engine sequence.
        if (!controller.publishObservation(fence, observation)) controller.publishDisplay(fence, observation.receiver,
            observation.sessionId, observation.title, observation.subtitle)
        val queueFacts = p.queue?.read(grant, snapshot)
        if (current(p, fence) && queueFacts != null && queueFacts.expected == snapshot.expected() && queueFacts.revision >= 0 &&
            queueFacts.entries.size <= (p.service?.maxQueueEntries ?: 0) && queueFacts.entries.all { runCatching { WireUuid(it.id) }.isSuccess })
            controller.publishQueue(fence, observation.receiver, observation.sessionId, queueFacts.revision, queueFacts.entries, queueFacts.continuation, queueFacts.boundaryPending)
    }
    private fun admitSample(p: Publication, key: ReceiverKey, snapshot: ReceiverSnapshot): CompanionObservation? = synchronized(p) {
        if (!current(p) || snapshot.fence.incarnation.value != key.incarnation || runCatching { snapshot.validate() }.isFailure) return@synchronized null
        val previous = p.samples[key]
        if (previous != null && snapshot.sequence < previous.snapshot.sequence) return@synchronized null
        if (previous?.snapshot?.sequence == snapshot.sequence) {
            if (previous.snapshot != snapshot) return@synchronized null
            return@synchronized previous.observation.withDisplay(snapshot.context)
        }
        if (previous != null && (snapshot.fence.localGeneration < previous.snapshot.fence.localGeneration ||
            (snapshot.fence.localGeneration == previous.snapshot.fence.localGeneration && snapshot.fence.controlEpoch < previous.snapshot.fence.controlEpoch))) return@synchronized null
        val now = nowMillis()
        // The released status DTO has no observation timestamp. Only a new receiver sequence gets a new freshness window.
        val seconds = p.presence?.presenceSeconds ?: return@synchronized null
        val observation = snapshot.neutral(key, now, Math.addExact(now, Math.multiplyExact(seconds, 1000)), available(p)).withDisplay(snapshot.context).let { fresh ->
            val prior = controller.state.value.observation?.takeIf { it.receiver == key && it.sessionId == fresh.sessionId &&
                it.controlEpoch == fresh.controlEpoch && it.localGeneration == fresh.localGeneration }
            if (prior == null) fresh else fresh.copy(queueRevision = prior.queueRevision, oneOffs = prior.oneOffs,
                continuation = prior.continuation, queueBoundaryPending = prior.queueBoundaryPending)
        }
        p.samples[key] = Sample(snapshot, observation)
        observation
    }
    private fun CompanionObservation.withDisplay(context: PlaybackContext?): CompanionObservation {
        val display = context?.let(displayCache::display)
        return copy(title = display?.title ?: if (context == null) "No playback observed" else "Playback on selected device", subtitle = display?.subtitle)
    }
    private fun capture(p: Publication, operation: CompanionOperation): SubmitCommand? = run {
        if (!current(p) || operation.authority != p.client.authority) return@run null
        if (!p.recoveryLoaded || operation.selection.target.key.incarnation in p.unresolvedIncarnations) return@run null
        val issued = p.commandIssues.remove(operation.id) ?: return@run null
        val sample = p.samples[operation.selection.target.key] ?: return@run null
        val clock = p.clock ?: return@run null
        val seconds = p.service?.commandSeconds ?: return@run null
        if (seconds !in 1..300 || sample.observation.freshUntilMillis <= nowMillis()) return@run null
        val expiry = minOf(Math.addExact(nowMillis(), seconds * 1000), operation.selection.validUntilMillis, sample.observation.freshUntilMillis)
        if (expiry <= nowMillis()) return@run null
        captureConnectedCommand(operation, sample.snapshot.expected(), issued.issuedAt,
            java.time.Instant.parse(issued.issuedAt).plusMillis(expiry - issued.monotonicMillis).toString())
    }
    fun request(command: CompanionCommand, expectedChoice: CompanionReadFence? = null, stillChosen: () -> Boolean = { true }): CompletableFuture<CompanionReceipt> { tick(); return controller.request(command, expectedChoice, stillChosen) }
    fun request(displayed: CompanionDisplayedCommand, expectedChoice: CompanionReadFence? = null, stillChosen: () -> Boolean = { true }): CompletableFuture<CompanionReceipt> { tick(); return controller.request(displayed, expectedChoice, stillChosen) }
    fun close() { stopUpdates(); bind(null) }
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
        synchronized(lock) { if (!current(p)) return false; mutable.value = state.value.copy(history = history) }
        loadRecovery(p)
        return true
    }
    private suspend fun loadRecovery(p: Publication): Boolean {
        val recovered = p.client.recover()
        if (recovered !is CompanionHttpResult.Success || !current(p)) return false
        synchronized(lock) {
            if (!current(p)) return false
            p.unresolvedIncarnations = recovered.value.filter { it.phase != CompanionJournalPhase.Retired && it.phase != CompanionJournalPhase.Settled }
                .map { it.original.expected.fence.incarnation.value }.toSet()
            p.recoveryLoaded = true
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
private fun List<ActionKind>.neutral(): Set<CompanionCapability> = flatMap { action -> when (action) {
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
        audioTracks = audioTracks.map { CompanionTrack(it.id, it.label, it.id == selectedAudio) }, subtitleTracks = subtitleTracks.map { CompanionTrack(it.id, it.label, it.id == selectedSubtitle) },
        localGeneration = fence.localGeneration, contextKind = kind)
}
