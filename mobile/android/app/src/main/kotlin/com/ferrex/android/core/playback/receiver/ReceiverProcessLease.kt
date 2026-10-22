package com.ferrex.android.core.playback.receiver

import com.ferrex.android.core.companion.wire.*
import java.nio.ByteBuffer
import java.nio.channels.FileChannel
import java.nio.channels.FileLock
import java.nio.file.Files
import java.nio.file.Path
import java.nio.file.StandardCopyOption
import java.nio.file.StandardOpenOption
import java.util.UUID
import kotlinx.serialization.Serializable
import kotlinx.serialization.encodeToString
import kotlinx.serialization.json.jsonObject

/** Process lifetime OS lease, including decoders. Reconnects and native generation changes retain its identity. */
internal class ReceiverProcessLease private constructor(private val root: Path, private val channel: FileChannel,
    private val lock: FileLock) {
    val processInstanceId = WireUuid(UUID.randomUUID().toString())
    private val registrationIds = mutableMapOf<WireUuid, WireUuid>()
    @Synchronized fun registrationExecutorId(incarnation: WireUuid): WireUuid = registrationIds.getOrPut(incarnation) { WireUuid(UUID.randomUUID().toString()) }
    val exclusiveLockId = WireUuid(UUID.randomUUID().toString())
    @Serializable data class Registration(val serverOrigin: String, val accountId: WireUuid, val clientDeviceId: WireUuid,
        val incarnation: WireUuid, val expected: ReceiverFence, val executorInstanceId: WireUuid, val exclusiveLockId: WireUuid,
        val pendingExpected: ReceiverFence? = null, val processInstanceId: WireUuid = executorInstanceId,
        val deviceSessionId: WireUuid? = null)
    @Serializable data class ClosureAttempt(val currentIncarnation: WireUuid, val requestJson: String, val deviceSessionId: WireUuid? = null) {
        fun request() = connectedJson.decodeFromString<ClosePreviousExecutor>(requestJson)
    }
    @Serializable data class ReconciliationAttempt(val currentIncarnation: WireUuid, val requestJson: String, val fenced: Boolean = false) {
        fun request() = connectedJson.decodeFromString<ReconcileExecutorClosure>(requestJson)
    }
    @Serializable data class Predecessor(val registration: Registration, val closure: ClosureAttempt? = null,
        val linkedClosures: List<ClosureAttempt> = emptyList(), val reconciliations: List<ReconciliationAttempt> = emptyList(),
        val scopedClosures: List<ClosureAttempt> = emptyList(), val activeClosureRequestId: WireUuid? = null) {
        fun latestClosure(): ClosureAttempt? = activeClosureRequestId?.let { id ->
            (listOfNotNull(closure) + linkedClosures + scopedClosures).single { it.request().requestId == id }
        } ?: scopedClosures.lastOrNull() ?: linkedClosures.lastOrNull() ?: closure
    }
    @Serializable private data class Retirement(val incarnation: WireUuid, val facts: ExecutorClosureFacts, val history: Predecessor? = null)
    @Serializable private data class Inventory(val version: Int = 2, val current: Registration? = null,
        val predecessors: List<Predecessor> = emptyList(), val retired: List<Retirement> = emptyList())
    private val inventories = mutableMapOf<String, Inventory>()
    val held get() = lock.isValid && channel.isOpen
    private fun key(endpoint: ReceiverEndpointIdentity) = receiverSha256(
        "${endpoint.serverOrigin.trimEnd('/')}\n${endpoint.accountId.value}\n${endpoint.clientDeviceId.value}".toByteArray())
    private fun path(endpoint: ReceiverEndpointIdentity) = root.resolve(key(endpoint) + ".json")
    private fun validate(endpoint: ReceiverEndpointIdentity, inventory: Inventory) {
        require(inventory.version == 2 && inventory.predecessors.size <= 64 && inventory.retired.size <= 32)
        require(inventory.predecessors.map { it.registration.incarnation }.distinct().size == inventory.predecessors.size)
        (listOfNotNull(inventory.current) + inventory.predecessors.map { it.registration }).forEach {
            require(it.serverOrigin.trimEnd('/') == endpoint.serverOrigin.trimEnd('/') && it.accountId == endpoint.accountId &&
                it.clientDeviceId == endpoint.clientDeviceId && it.expected.incarnation == it.incarnation)
            it.expected.validate(); it.pendingExpected?.let { fence -> fence.validate(); require(fence.incarnation == it.incarnation) }
        }
        require(inventory.predecessors.sumOf { it.linkedClosures.size + it.reconciliations.size + it.scopedClosures.size } <= 128)
        inventory.predecessors.forEach { predecessor -> (listOfNotNull(predecessor.closure) + predecessor.linkedClosures + predecessor.scopedClosures).forEach {
            val request = it.request()
            require(request.previousIncarnation == predecessor.registration.incarnation && request.expected.incarnation == request.previousIncarnation &&
                request.executorInstanceId != predecessor.registration.executorInstanceId && boundaryIdentityValid(request.requestId, request.issuedAt))
        } }
    }
    private fun write(endpoint: ReceiverEndpointIdentity, inventory: Inventory) {
        check(held); validate(endpoint, inventory)
        val file = path(endpoint); val temporary = file.resolveSibling(file.fileName.toString() + ".tmp")
        FileChannel.open(temporary, StandardOpenOption.CREATE, StandardOpenOption.TRUNCATE_EXISTING, StandardOpenOption.WRITE).use {
            val bytes = ByteBuffer.wrap(connectedJson.encodeToString(inventory).toByteArray())
            while (bytes.hasRemaining()) it.write(bytes)
            it.force(true)
        }
        Files.move(temporary, file, StandardCopyOption.ATOMIC_MOVE, StandardCopyOption.REPLACE_EXISTING)
        FileChannel.open(root, StandardOpenOption.READ).use { it.force(true) }
        inventories[key(endpoint)] = inventory
    }
    private fun inventory(endpoint: ReceiverEndpointIdentity): Inventory {
        check(held)
        inventories[key(endpoint)]?.let { return it }
        val file = path(endpoint)
        val saved = if (!Files.exists(file)) Inventory() else {
            require(Files.size(file) in 1..524288)
            val text = String(Files.readAllBytes(file), Charsets.UTF_8)
            if ("version" in connectedJson.parseToJsonElement(text).jsonObject) connectedJson.decodeFromString<Inventory>(text)
            else Inventory(current = connectedJson.decodeFromString<Registration>(text))
        }
        validate(endpoint, saved)
        val previous = saved.current?.takeIf { it.processInstanceId != processInstanceId }
        val loaded = if (previous == null) saved else saved.copy(current = null,
            predecessors = saved.predecessors + listOf(Predecessor(previous)).filter { value -> saved.predecessors.none { it.registration.incarnation == value.registration.incarnation } })
        // Save the old holder before any new registration can replace current, including before a second startup crashes.
        write(endpoint, loaded)
        return loaded
    }
    @Synchronized fun predecessors(endpoint: ReceiverEndpointIdentity): List<Predecessor> = inventory(endpoint).predecessors
    /** Unknown and foreign enrollment history is retained, never selected as current closure authority. */
    private fun enrollmentEvidence(old: Inventory, validatedScopes: Map<WireUuid, WireUuid>): Map<WireUuid, MutableSet<WireUuid>> {
        val evidence = linkedMapOf<WireUuid, MutableSet<WireUuid>>()
        fun add(incarnation: WireUuid, enrollment: WireUuid) { evidence.getOrPut(incarnation) { linkedSetOf() }.add(enrollment) }
        (listOfNotNull(old.current) + old.predecessors.map { it.registration }).forEach { registration ->
            registration.deviceSessionId?.let { add(registration.incarnation, it) }
        }
        validatedScopes.forEach { (incarnation, enrollment) -> add(incarnation, enrollment) }
        return evidence
    }
    @Synchronized fun closurePredecessors(endpoint: ReceiverEndpointIdentity, validatedScopes: Map<WireUuid, WireUuid> = emptyMap()): List<Predecessor> {
        val old = inventory(endpoint); val evidence = enrollmentEvidence(old, validatedScopes)
        return old.predecessors.filter { evidence[it.registration.incarnation]?.singleOrNull() == endpoint.deviceSessionId }
    }
    /** An inaccessible historical attempt is not the authority for a new enrollment's factual closure. */
    @Synchronized fun closureForEnrollment(endpoint: ReceiverEndpointIdentity, previous: Predecessor,
        validatedScopes: Map<WireUuid, WireUuid> = emptyMap()): ClosureAttempt? {
        val attempt = previous.latestClosure() ?: return null
        val evidence = enrollmentEvidence(inventory(endpoint), validatedScopes)[attempt.currentIncarnation].orEmpty().toMutableSet()
        attempt.deviceSessionId?.let(evidence::add)
        return attempt.takeIf { evidence.singleOrNull() == endpoint.deviceSessionId }
    }
    @Synchronized fun captureScopedClosure(endpoint: ReceiverEndpointIdentity, previous: WireUuid, current: WireUuid,
        request: ClosePreviousExecutor, validatedScopes: Map<WireUuid, WireUuid> = emptyMap()): ClosureAttempt {
        val old = inventory(endpoint); val predecessor = old.predecessors.single { it.registration.incarnation == previous }
        closureForEnrollment(endpoint, predecessor, validatedScopes)?.let { require(it.currentIncarnation == current && it.request() == request); return it }
        require(predecessor.latestClosure() != null && closurePredecessors(endpoint, validatedScopes).any { it.registration.incarnation == previous })
        require(old.current?.incarnation == current && old.current.deviceSessionId == endpoint.deviceSessionId &&
            request.previousIncarnation == previous && request.executorInstanceId == registrationExecutorId(current))
        val attempt = ClosureAttempt(current, connectedJson.encodeToString(request), endpoint.deviceSessionId)
        write(endpoint, old.copy(predecessors = old.predecessors.map { if (it === predecessor)
            it.copy(scopedClosures = it.scopedClosures + attempt, activeClosureRequestId = request.requestId) else it }))
        return attempt
    }
    @Synchronized fun backfillEnrollments(endpoint: ReceiverEndpointIdentity, validatedScopes: Map<WireUuid, WireUuid>) {
        val old = inventory(endpoint)
        fun fill(value: Registration) = if (value.deviceSessionId == null && value.incarnation in validatedScopes)
            value.copy(deviceSessionId = validatedScopes.getValue(value.incarnation)) else value
        val next = old.copy(current = old.current?.let(::fill), predecessors = old.predecessors.map { it.copy(registration = fill(it.registration)) })
        if (next != old) write(endpoint, next)
    }
    @Synchronized fun previous(endpoint: ReceiverEndpointIdentity): Registration? = predecessors(endpoint).firstOrNull()?.registration
    @Synchronized fun record(endpoint: ReceiverEndpointIdentity, expected: ReceiverFence) {
        expected.validate(); val old = inventory(endpoint)
        if (old.current?.let { it.processInstanceId == processInstanceId && it.expected == expected && it.pendingExpected == null && it.deviceSessionId == endpoint.deviceSessionId } == true) return
        val previous = old.current?.takeIf { it.incarnation != expected.incarnation }
        val retained = old.predecessors + listOfNotNull(previous?.let(::Predecessor)).filter { candidate ->
            old.predecessors.none { it.registration.incarnation == candidate.registration.incarnation } }
        write(endpoint, old.copy(current = Registration(endpoint.serverOrigin, endpoint.accountId, endpoint.clientDeviceId,
            expected.incarnation, expected, registrationExecutorId(expected.incarnation), exclusiveLockId, processInstanceId = processInstanceId, deviceSessionId = endpoint.deviceSessionId), predecessors = retained))
    }
    /** Retain both possible canonical fences when publication acknowledgement is lost. */
    @Synchronized fun publicationIntent(endpoint: ReceiverEndpointIdentity, expected: ReceiverFence) {
        val old = inventory(endpoint); val current = requireNotNull(old.current)
        require(current.processInstanceId == processInstanceId && current.incarnation == expected.incarnation)
        if (current.expected == expected || current.pendingExpected == expected) return
        write(endpoint, old.copy(current = current.copy(pendingExpected = expected)))
    }
    @Synchronized fun captureClosure(endpoint: ReceiverEndpointIdentity, previous: WireUuid, current: WireUuid, request: ClosePreviousExecutor): ClosureAttempt {
        val old = inventory(endpoint); val predecessor = old.predecessors.single { it.registration.incarnation == previous }
        val attempt = ClosureAttempt(current, connectedJson.encodeToString(request), endpoint.deviceSessionId)
        predecessor.closure?.let { require(it == attempt); return it }
        write(endpoint, old.copy(predecessors = old.predecessors.map { if (it === predecessor) it.copy(closure = attempt) else it }))
        return attempt
    }
    @Synchronized fun captureReconciliation(endpoint: ReceiverEndpointIdentity, previous: WireUuid, current: WireUuid,
        request: ReconcileExecutorClosure): ReconciliationAttempt {
        val old = inventory(endpoint); val predecessor = old.predecessors.single { it.registration.incarnation == previous }
        val serialized = connectedJson.encodeToString(request)
        predecessor.reconciliations.singleOrNull { it.request().requestId == request.requestId }?.let {
            require(it.requestJson == serialized && it.currentIncarnation == current); return it
        }
        val attempt = ReconciliationAttempt(current, serialized)
        write(endpoint, old.copy(predecessors = old.predecessors.map { if (it === predecessor) it.copy(reconciliations = it.reconciliations + attempt) else it }))
        return attempt
    }
    @Synchronized fun confirmReconciliationFence(endpoint: ReceiverEndpointIdentity, previous: WireUuid, requestId: WireUuid) {
        val old = inventory(endpoint); val predecessor = old.predecessors.single { it.registration.incarnation == previous }
        require(predecessor.reconciliations.any { it.request().requestId == requestId && it.request().replacement == null })
        write(endpoint, old.copy(predecessors = old.predecessors.map { if (it === predecessor) it.copy(reconciliations = it.reconciliations.map {
            if (it.request().requestId == requestId) it.copy(fenced = true) else it }) else it }))
    }
    @Synchronized fun captureLinkedClosure(endpoint: ReceiverEndpointIdentity, previous: WireUuid, current: WireUuid,
        request: ClosePreviousExecutor): ClosureAttempt {
        val old = inventory(endpoint); val predecessor = old.predecessors.single { it.registration.incarnation == previous }
        predecessor.linkedClosures.singleOrNull { it.currentIncarnation == current }?.let { require(it.request() == request); return it }
        val fence = predecessor.reconciliations.lastOrNull { it.currentIncarnation == current && it.fenced } ?: error("Original closure has not been fenced")
        val original = fence.request().originalRequest
        val oldProof = original.proof as ExecutorClosureProof.ExclusiveProcessLock
        val newProof = request.proof as ExecutorClosureProof.ExclusiveProcessLock
        require(request.previousIncarnation == previous && request.expected == original.expected && request.executorInstanceId == registrationExecutorId(current) &&
            oldProof.witnessId == newProof.witnessId && oldProof.terminatedExecutorInstanceId == newProof.terminatedExecutorInstanceId &&
            newProof.exclusiveLockId == exclusiveLockId)
        val attempt = ClosureAttempt(current, connectedJson.encodeToString(request), endpoint.deviceSessionId)
        write(endpoint, old.copy(predecessors = old.predecessors.map { if (it === predecessor) it.copy(linkedClosures = it.linkedClosures + attempt, activeClosureRequestId = request.requestId) else it }))
        return attempt
    }
    @Synchronized fun retire(endpoint: ReceiverEndpointIdentity, previous: WireUuid, facts: ExecutorClosureFacts) {
        require(facts.authorityRetired && facts.requiresFreshSelection)
        val old = inventory(endpoint)
        require(old.predecessors.any { it.registration.incarnation == previous && it.latestClosure() != null })
        write(endpoint, old.copy(predecessors = old.predecessors.filterNot { it.registration.incarnation == previous },
            retired = (old.retired + Retirement(previous, facts, old.predecessors.single { it.registration.incarnation == previous })).takeLast(32)))
    }
    fun closureProof(previous: Registration, witness: WireUuid): ExecutorClosureProof.ExclusiveProcessLock {
        check(held && previous.processInstanceId != processInstanceId && previous.exclusiveLockId != exclusiveLockId)
        require(java.util.UUID.fromString(witness.value).version() == 7)
        return ExecutorClosureProof.ExclusiveProcessLock(witness, exclusiveLockId, previous.executorInstanceId)
    }
    internal fun releaseForTest() { lock.release(); channel.close() }
    companion object {
        private val leases = mutableMapOf<Path, ReceiverProcessLease>()
        @Synchronized fun acquire(directory: Path): ReceiverProcessLease? {
            val root = directory.toAbsolutePath().normalize()
            leases[root]?.takeIf { it.held }?.let { return it }
            return acquireExclusive(root)?.also { leases[root] = it }
        }
        internal fun acquireExclusive(root: Path): ReceiverProcessLease? {
            Files.createDirectories(root)
            val channel = FileChannel.open(root.resolve("receiver-process.lock"), StandardOpenOption.CREATE, StandardOpenOption.WRITE)
            val lock = runCatching { channel.tryLock() }.getOrNull()
            if (lock == null) { channel.close(); return null }
            return ReceiverProcessLease(root, channel, lock)
        }
    }
}
