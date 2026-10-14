package com.ferrex.android.core.playback.receiver

import com.ferrex.android.core.companion.wire.connectedJson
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
internal class ReceiverExecutionFileStore(private val directory: () -> Path, private val io: CoroutineDispatcher = Dispatchers.IO) : ReceiverExecutionStore {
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
            if (existing == merged) return@withLock ReceiverJournalSeal(old, receiverSha256(readAt(root, record.scope)!!.second))
            require(old.sequence < Long.MAX_VALUE)
            val snapshot = old.copy(sequence = old.sequence + 1, executorInstanceId = record.executorInstanceId,
                lastDispatchSequence = maxOf(old.lastDispatchSequence, record.dispatchSequence), records = old.records.filterNot { it.executionId == record.executionId } + merged)
            snapshot.validate()
            val bytes = connectedJson.encodeToString(snapshot).toByteArray(); require(bytes.size <= MAX_BYTES)
            Files.createDirectories(root)
            val temp = Files.createTempFile(root, ".receiver-execution-", ".tmp")
            try {
                FileChannel.open(temp, StandardOpenOption.WRITE).use { file ->
                    val buffer = ByteBuffer.wrap(bytes); while (buffer.hasRemaining()) file.write(buffer); file.force(true)
                }
                Files.move(temp, path(root, record.scope), StandardCopyOption.ATOMIC_MOVE, StandardCopyOption.REPLACE_EXISTING)
                FileChannel.open(root, StandardOpenOption.READ).use { it.force(true) }
            } finally { Files.deleteIfExists(temp) }
            ReceiverJournalSeal(snapshot, receiverSha256(bytes))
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
                FileChannel.open(path(root, scope), StandardOpenOption.READ).use { it.force(true) }
                FileChannel.open(root, StandardOpenOption.READ).use { it.force(true) }
                ReceiverJournalSeal(existing.first, receiverSha256(existing.second))
            }
        }
    }
    companion object {
        private const val MAX_BYTES = 4_194_304
        private val locks = ConcurrentHashMap<Path, Mutex>()
    }
}
