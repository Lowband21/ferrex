package com.ferrex.android.core.playback.receiver

import com.ferrex.android.core.companion.wire.connectedJson
import com.ferrex.android.core.companion.wire.WireUuid
import kotlinx.coroutines.CoroutineDispatcher
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext
import kotlinx.serialization.encodeToString
import java.nio.ByteBuffer
import java.nio.channels.FileChannel
import java.nio.file.Files
import java.nio.file.Path
import java.nio.file.StandardCopyOption
import java.nio.file.StandardOpenOption
import java.util.concurrent.ConcurrentHashMap
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock

/** Inject private app no-backup storage. Multiple old/new endpoint instances share the root lock. */
internal class ReceiverExecutionFileStore(private val directory: () -> Path, private val io: CoroutineDispatcher = Dispatchers.IO,
    private val forceDirectory: (Path) -> Unit = { path -> FileChannel.open(path, StandardOpenOption.READ).use { it.force(true) } }) : ReceiverExecutionStore {
    private fun root(): Path = directory().toAbsolutePath().normalize()
    private fun path(root: Path, scope: ReceiverExecutionScope) = root.resolve(receiverSha256(connectedJson.encodeToString(scope).toByteArray()) + ".json")
    private fun readAt(root: Path, scope: ReceiverExecutionScope): Pair<ReceiverJournalSnapshot, ByteArray>? {
        val file = path(root, scope)
        if (!Files.exists(file)) return null
        require(Files.size(file) <= MAX_BYTES)
        val bytes = Files.readAllBytes(file); require(bytes.size <= MAX_BYTES)
        val text = Charsets.UTF_8.newDecoder().onMalformedInput(java.nio.charset.CodingErrorAction.REPORT).decode(ByteBuffer.wrap(bytes)).toString()
        val snapshot = connectedJson.decodeFromString<ReceiverJournalSnapshot>(text).also { it.validate(); require(it.scope == scope) }
        return snapshot to bytes
    }
    override suspend fun retainedEnrollments(endpoint: ReceiverEndpointIdentity): Map<WireUuid, WireUuid> = withContext(io) {
        val root = root()
        locks.computeIfAbsent(root) { Mutex() }.withLock {
            if (!Files.isDirectory(root)) return@withLock emptyMap()
            val enrollments = linkedMapOf<WireUuid, MutableSet<WireUuid>>()
            var count = 0; var bytes = 0L
            Files.newDirectoryStream(root, "*.json").use { files ->
                for (file in files) {
                    if (++count > 1024) return@withLock emptyMap()
                    val size = runCatching { Files.size(file) }.getOrNull() ?: continue
                    if (size !in 1..MAX_BYTES.toLong()) continue
                    bytes += size
                    if (bytes > 64L * 1024 * 1024) return@withLock emptyMap()
                    val journal = runCatching {
                        connectedJson.decodeFromString<ReceiverJournalSnapshot>(Charsets.UTF_8.newDecoder().onMalformedInput(java.nio.charset.CodingErrorAction.REPORT)
                            .decode(ByteBuffer.wrap(Files.readAllBytes(file))).toString()).also {
                            it.validate(); require(path(root, it.scope) == file)
                        }
                    }.getOrNull() ?: continue // Preserve invalid history without hiding independently validated scopes.
                    val original = journal.scope.endpoint
                    if (original.serverOrigin.trimEnd('/') == endpoint.serverOrigin.trimEnd('/') && original.serverId == endpoint.serverId &&
                        original.accountId == endpoint.accountId && original.clientDeviceId == endpoint.clientDeviceId)
                        enrollments.getOrPut(journal.scope.incarnation) { linkedSetOf() }.add(original.deviceSessionId)
                }
            }
            enrollments.mapNotNull { (incarnation, values) -> values.singleOrNull()?.let { incarnation to it } }.toMap()
        }
    }
    override suspend fun read(scope: ReceiverExecutionScope) = withContext(io) {
        val root = root()
        locks.computeIfAbsent(root) { Mutex() }.withLock { readAt(root, scope)?.first ?: ReceiverJournalSnapshot(scope = scope, sequence = 0, records = emptyList()) }
    }
    override suspend fun write(record: ReceiverExecutionRecord): ReceiverJournalSeal = withContext(io) {
        val root = root()
        locks.computeIfAbsent(root) { Mutex() }.withLock {
            val old = readAt(root, record.scope)?.first ?: ReceiverJournalSnapshot(scope = record.scope, sequence = 0, records = emptyList())
            val existing = old.records.find { it.executionId == record.executionId }
            require(old.records.none { it.operationId == record.operationId && it.executionId != record.executionId }) { "Operation execution identity changed" }
            if (existing == null) {
                require(old.executorInstanceId == null || old.executorInstanceId == record.executorInstanceId) { "A cold executor cannot adopt an old execution journal" }
                require(record.dispatchSequence == old.lastDispatchSequence + 1) { "Dispatch admission counter is not consecutive" }
            }
            val merged = mergeReceiverRecord(existing, record)
            if (existing == merged) {
                forceAt(root, record.scope)
                return@withLock ReceiverJournalSeal(old, receiverSha256(readAt(root, record.scope)!!.second))
            }
            require(old.sequence < Long.MAX_VALUE)
            val snapshot = old.copy(sequence = old.sequence + 1, executorInstanceId = record.executorInstanceId,
                lastDispatchSequence = maxOf(old.lastDispatchSequence, record.dispatchSequence), records = old.records.filterNot { it.executionId == record.executionId } + merged)
            writeAt(root, snapshot)
        }
    }
    override suspend fun completeChannelSourceCapture(completion: ReceiverChannelSourceCaptureCompletion): ReceiverJournalSeal = withContext(io) {
        val root = root()
        locks.computeIfAbsent(root) { Mutex() }.withLock {
            completion.validateCurrent()
            val record = completion.completed
            val old = requireNotNull(readAt(root, record.scope)).first
            val existing = old.records.single { it.executionId == record.executionId }
            require(existing == completion.original || existing == record)
            if (existing == record) {
                forceAt(root, record.scope)
                return@withLock ReceiverJournalSeal(old, receiverSha256(readAt(root, record.scope)!!.second))
            }
            require(old.sequence < Long.MAX_VALUE)
            writeAt(root, old.copy(sequence = old.sequence + 1,
                records = old.records.map { if (it.executionId == record.executionId) record else it }))
        }
    }

    override suspend fun captureReplacement(request: ReceiverReplacementAuthorizationRequest): ReceiverJournalSeal = withContext(io) {
        val root = root()
        locks.computeIfAbsent(root) { Mutex() }.withLock {
            request.validate()
            val old = readAt(root, request.scope)?.first ?: ReceiverJournalSnapshot(scope = request.scope, sequence = 0, records = emptyList())
            val existing = old.replacementRequests.find { it.operationId == request.operationId }
            if (existing != null) {
                require(request.sameIntent(existing) &&
                    (existing.firstResult == null || request.firstResult == existing.firstResult) &&
                    (existing.sourceSettledReceipt == null || request.sourceSettledReceipt == existing.sourceSettledReceipt)) { "Original coupled authorization changed" }
                existing.currentFacts?.let { prior -> require(request.currentFacts != null && mergeOrdinaryReplacementFacts(request, prior, request.currentFacts) == request.currentFacts) }
                existing.retiredFacts?.let { prior ->
                    val next = requireNotNull(request.retiredFacts)
                    require(next.facts.lastReceipt.sequence >= prior.facts.lastReceipt.sequence &&
                        (next.facts.lastReceipt.sequence != prior.facts.lastReceipt.sequence || next.facts.lastReceipt == prior.facts.lastReceipt) &&
                        (prior.outcome == null || prior.outcome == next.outcome) &&
                        (prior.facts.targetFailedBeforeEffect == null || prior.facts.targetFailedBeforeEffect == next.facts.targetFailedBeforeEffect))
                }
                existing.retirement?.let { prior ->
                    val next = requireNotNull(request.retirement)
                    require(prior.body == next.body && prior.knownReceiptJson == next.knownReceiptJson)
                    prior.facts?.let { require(next.facts != null && mergeReplacementMetadataFacts(request, it, next.facts) == next.facts) }
                }
                if (existing == request) {
                    forceAt(root, request.scope)
                    return@withLock ReceiverJournalSeal(old, receiverSha256(readAt(root, request.scope)!!.second))
                }
                require(old.sequence < Long.MAX_VALUE)
                return@withLock writeAt(root, old.copy(sequence = old.sequence + 1,
                    replacementRequests = old.replacementRequests.map { if (it.operationId == request.operationId) request else it }))
            }
            require(old.sequence < Long.MAX_VALUE && old.records.none { it.operationId == request.operationId })
            writeAt(root, old.copy(sequence = old.sequence + 1, replacementRequests = old.replacementRequests + request))
        }
    }
    private fun writeAt(root: Path, snapshot: ReceiverJournalSnapshot): ReceiverJournalSeal {
        snapshot.validate()
        val bytes = connectedJson.encodeToString(snapshot).toByteArray(); require(bytes.size <= MAX_BYTES)
        Files.createDirectories(root)
        val temp = Files.createTempFile(root, ".receiver-execution-", ".tmp")
        try {
            FileChannel.open(temp, StandardOpenOption.WRITE).use { file ->
                val buffer = ByteBuffer.wrap(bytes); while (buffer.hasRemaining()) file.write(buffer); file.force(true)
            }
            Files.move(temp, path(root, snapshot.scope), StandardCopyOption.ATOMIC_MOVE, StandardCopyOption.REPLACE_EXISTING)
            forceDirectory(root)
        } finally { Files.deleteIfExists(temp) }
        return ReceiverJournalSeal(snapshot, receiverSha256(bytes))
    }
    override suspend fun captureBoundary(request: ReceiverQueueBoundaryRequest): ReceiverJournalSeal = withContext(io) {
        val root = root()
        locks.computeIfAbsent(root) { Mutex() }.withLock {
            val old = readAt(root, request.scope)?.first ?: ReceiverJournalSnapshot(scope = request.scope, sequence = 0, records = emptyList())
            val existing = old.queueBoundaries.find { it.operationId == request.operationId }
            val merged = mergeBoundaryRequest(existing, request)
            if (existing == merged) {
                forceAt(root, request.scope)
                return@withLock ReceiverJournalSeal(old, receiverSha256(readAt(root, request.scope)!!.second))
            }
            require(old.sequence < Long.MAX_VALUE)
            writeAt(root, old.copy(sequence = old.sequence + 1,
                queueBoundaries = old.queueBoundaries.filterNot { it.operationId == request.operationId } + merged))
        }
    }
    private fun forceAt(root: Path, scope: ReceiverExecutionScope) {
        FileChannel.open(path(root, scope), StandardOpenOption.READ).use { it.force(true) }
        forceDirectory(root)
    }
    override suspend fun captureChannelReplacement(request: ReceiverChannelReplacementRequest): ReceiverJournalSeal = withContext(io) {
        val root = root()
        locks.computeIfAbsent(root) { Mutex() }.withLock {
            val old = readAt(root, request.scope)?.first ?: ReceiverJournalSnapshot(scope = request.scope, sequence = 0, records = emptyList())
            val existing = old.channelReplacements.singleOrNull { it.operationId == request.operationId }
            val merged = mergeChannelReplacement(existing, request)
            if (existing == merged) {
                forceAt(root, request.scope)
                return@withLock ReceiverJournalSeal(old, receiverSha256(readAt(root, request.scope)!!.second))
            }
            require(old.sequence < Long.MAX_VALUE)
            writeAt(root, old.copy(sequence = old.sequence + 1,
                channelReplacements = old.channelReplacements.filterNot { it.operationId == request.operationId } + merged))
        }
    }
    override suspend fun captureTransfer(request: ReceiverTransferRequest): ReceiverJournalSeal = withContext(io) {
        val root = root()
        locks.computeIfAbsent(root) { Mutex() }.withLock {
            val old = readAt(root, request.scope)?.first ?: ReceiverJournalSnapshot(scope = request.scope, sequence = 0, records = emptyList())
            val existing = old.transfers.find { it.endpointOperationId == request.endpointOperationId }
            val merged = mergeTransferRequest(existing, request)
            if (existing == merged) {
                forceAt(root, request.scope)
                return@withLock ReceiverJournalSeal(old, receiverSha256(readAt(root, request.scope)!!.second))
            }
            require(old.sequence < Long.MAX_VALUE)
            writeAt(root, old.copy(sequence = old.sequence + 1,
                transfers = old.transfers.filterNot { it.endpointOperationId == request.endpointOperationId } + merged))
        }
    }
    override suspend fun captureTransferReturn(request: ReceiverTransferReturnRequest): ReceiverJournalSeal = withContext(io) {
        val root = root()
        locks.computeIfAbsent(root) { Mutex() }.withLock {
            request.validate()
            val old = readAt(root, request.scope)?.first ?: ReceiverJournalSnapshot(scope = request.scope, sequence = 0, records = emptyList())
            val existing = old.transferReturns.singleOrNull { it.operationId == request.operationId }
            if (existing != null) {
                require(existing == request); forceAt(root, request.scope)
                return@withLock ReceiverJournalSeal(old, receiverSha256(readAt(root, request.scope)!!.second))
            }
            require(old.sequence < Long.MAX_VALUE)
            writeAt(root, old.copy(sequence = old.sequence + 1, transferReturns = old.transferReturns + request))
        }
    }
    override suspend fun captureTransferPreparation(request: ReceiverTransferPreparation): ReceiverJournalSeal = withContext(io) {
        val root = root()
        locks.computeIfAbsent(root) { Mutex() }.withLock {
            val old = readAt(root, request.scope)?.first ?: ReceiverJournalSnapshot(scope = request.scope, sequence = 0, records = emptyList())
            val existing = old.transferPreparations.singleOrNull { it.operationId == request.operationId }
            val merged = mergeTransferPreparation(existing, request)
            if (existing == merged) {
                forceAt(root, request.scope)
                return@withLock ReceiverJournalSeal(old, receiverSha256(readAt(root, request.scope)!!.second))
            }
            require(old.sequence < Long.MAX_VALUE)
            writeAt(root, old.copy(sequence = old.sequence + 1,
                transferPreparations = old.transferPreparations.filterNot { it.operationId == request.operationId } + merged))
        }
    }
    override suspend fun captureSourceAuthorization(request: ReceiverSourceAuthorizationRequest): ReceiverJournalSeal = withContext(io) {
        val root = root()
        locks.computeIfAbsent(root) { Mutex() }.withLock {
            request.validate()
            val old = readAt(root, request.scope)?.first ?: ReceiverJournalSnapshot(scope = request.scope, sequence = 0, records = emptyList())
            val existing = old.sourceAuthorizations.find { it.operationId == request.operationId }
            if (existing != null) {
                require(existing == request)
                forceAt(root, request.scope)
                return@withLock ReceiverJournalSeal(old, receiverSha256(readAt(root, request.scope)!!.second))
            }
            require(old.sequence < Long.MAX_VALUE && old.records.none { it.operationId == request.operationId })
            writeAt(root, old.copy(sequence = old.sequence + 1, sourceAuthorizations = old.sourceAuthorizations + request))
        }
    }
    override suspend fun seal(scope: ReceiverExecutionScope): ReceiverJournalSeal = withContext(io) {
        val root = root()
        locks.computeIfAbsent(root) { Mutex() }.withLock {
            val existing = readAt(root, scope)
            if (existing == null) {
                val empty = ReceiverJournalSnapshot(scope = scope, sequence = 0, records = emptyList())
                ReceiverJournalSeal(empty, receiverSha256(connectedJson.encodeToString(empty).toByteArray()))
            } else {
                forceAt(root, scope)
                ReceiverJournalSeal(existing.first, receiverSha256(existing.second))
            }
        }
    }
    companion object {
        private const val MAX_BYTES = 4_194_304
        private val locks = ConcurrentHashMap<Path, Mutex>()
    }
}
