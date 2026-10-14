package com.ferrex.android.core.channels

import kotlinx.coroutines.*
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import kotlinx.serialization.*
import java.nio.ByteBuffer
import java.nio.channels.FileChannel
import java.nio.file.*
import java.nio.file.StandardOpenOption.*
import java.security.MessageDigest

/** One controller/writer. Inject an app no-backup directory; no view state owns this journal. */
internal class ChannelPendingFileStore(private val directory: () -> Path, private val io: CoroutineDispatcher = Dispatchers.IO) : ChannelPendingStore {
    private val mutex = Mutex()
    private fun path(scope: ChannelJournalScope): Path {
        val digest = MessageDigest.getInstance("SHA-256").digest(channelRequestJson.encodeToString(scope).toByteArray())
            .joinToString("") { "%02x".format(it) }
        return directory().resolve("$digest.json")
    }
    private fun readOnDisk(scope: ChannelJournalScope): ChannelPendingRecord? {
        val target = path(scope)
        if (!Files.exists(target)) return null
        require(Files.size(target) <= 2_097_152)
        val bytes = Files.readAllBytes(target); require(bytes.size <= 2_097_152)
        val text = Charsets.UTF_8.newDecoder().onMalformedInput(java.nio.charset.CodingErrorAction.REPORT).decode(ByteBuffer.wrap(bytes)).toString()
        val record = channelRequestJson.decodeFromString<ChannelPendingRecord>(text)
        require(record.scope == scope && record.policyRevision >= 0 && record.corpusRevision >= 0)
        record.mutation.validate(scope.device)
        require(validSourceAdmission(record))
        return record
    }
    override suspend fun read(scope: ChannelJournalScope): ChannelPendingRecord? = withContext(io) { mutex.withLock { readOnDisk(scope) } }
    override suspend fun write(record: ChannelPendingRecord) = withContext(io) {
        mutex.withLock {
            record.mutation.validate(record.scope.device)
            require(validSourceAdmission(record))
            val bytes = channelRequestJson.encodeToString(record).toByteArray(); require(bytes.size <= 2_097_152)
            val root = directory(); Files.createDirectories(root)
            val existing = readOnDisk(record.scope)
            require(existing == null || existing.mutation.operationId == record.mutation.operationId) { "An unresolved action already exists" }
            if (existing != null) require(existing.mutation.body == record.mutation.body && existing.mutation.endpoint == record.mutation.endpoint &&
                existing.mutation.method == record.mutation.method && existing.mutation.negotiation == record.mutation.negotiation &&
                existing.mutation.archiveTarget == record.mutation.archiveTarget && existing.mutation.followTarget == record.mutation.followTarget &&
                sameSourceIdentity(existing.source, record.source) &&
                (!existing.hadUncertainDelivery || record.hadUncertainDelivery)) { "An operation's request is immutable" }
            val temp = Files.createTempFile(root, ".channel-pending-", ".tmp")
            try {
                FileChannel.open(temp, WRITE).use { channel ->
                    val buffer = ByteBuffer.wrap(bytes); while (buffer.hasRemaining()) channel.write(buffer); channel.force(true)
                }
                Files.move(temp, path(record.scope), StandardCopyOption.ATOMIC_MOVE, StandardCopyOption.REPLACE_EXISTING)
                forceDirectory(root)
            } finally { Files.deleteIfExists(temp) }
        }
    }
    override suspend fun clear(scope: ChannelJournalScope, operationId: String) = withContext(io) {
        mutex.withLock {
            val existing = readOnDisk(scope)
            if (existing != null) {
                require(existing.mutation.operationId == operationId)
                Files.delete(path(scope)); forceDirectory(directory())
            }
        }
    }
    private fun forceDirectory(root: Path) { FileChannel.open(root, READ).use { it.force(true) } }
}
