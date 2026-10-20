package com.ferrex.android.core.admin

import kotlinx.coroutines.CoroutineDispatcher
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import kotlinx.serialization.Serializable
import kotlinx.serialization.encodeToString
import com.ferrex.android.core.api.FerrexApiClient
import java.nio.ByteBuffer
import java.nio.channels.FileChannel
import java.nio.charset.CodingErrorAction
import java.nio.file.Files
import java.nio.file.Path
import java.nio.file.StandardCopyOption
import java.nio.file.StandardOpenOption
import java.security.MessageDigest
import java.util.concurrent.ConcurrentHashMap

internal interface AdminScanReceiptStore {
    suspend fun read(owner: AdminScanOwner, library: String): AdminScanReceipt?
    suspend fun update(owner: AdminScanOwner, library: String, change: (AdminScanReceipt?) -> AdminScanReceipt): AdminScanReceipt
}
internal class AdminScanMemoryStore : AdminScanReceiptStore {
    private val mutex = Mutex()
    private val records = mutableMapOf<Pair<AdminScanOwner, String>, AdminScanReceipt>()
    override suspend fun read(owner: AdminScanOwner, library: String) = mutex.withLock { records[owner to library] }
    override suspend fun update(owner: AdminScanOwner, library: String, change: (AdminScanReceipt?) -> AdminScanReceipt) = mutex.withLock {
        change(records[owner to library]).also { records[owner to library] = it }
    }
}
@Serializable private data class AdminScanJournal(val version: Int = 1, val owner: AdminScanOwner, val entries: Map<String, AdminScanReceipt> = emptyMap())
/** One durable admin scan store. No credential or session key is serialized. */
internal class AdminScanFileStore(private val directory: () -> Path, private val io: CoroutineDispatcher = Dispatchers.IO) : AdminScanReceiptStore {
    private val json = FerrexApiClient.DefaultJson
    private fun path(owner: AdminScanOwner): Path {
        val digest = MessageDigest.getInstance("SHA-256").digest(json.encodeToString(owner).toByteArray())
            .joinToString("") { "%02x".format(it) }
        return directory().resolve("$digest.json").toAbsolutePath().normalize()
    }
    private fun readFile(path: Path, owner: AdminScanOwner): AdminScanJournal {
        if (!Files.exists(path)) return AdminScanJournal(owner = owner)
        require(Files.size(path) <= MAX_BYTES) { "Saved scan requests exceed the supported size; no scan was dispatched." }
        val bytes = Files.readAllBytes(path); require(bytes.size <= MAX_BYTES)
        val text = Charsets.UTF_8.newDecoder().onMalformedInput(CodingErrorAction.REPORT).decode(ByteBuffer.wrap(bytes)).toString()
        val journal = json.decodeFromString<AdminScanJournal>(text)
        require(journal.version == 1 && journal.owner == owner) { "Saved scan request scope is invalid." }
        journal.entries.values.forEach(::validate)
        return journal
    }
    override suspend fun read(owner: AdminScanOwner, library: String): AdminScanReceipt? = withContext(io) {
        val path = path(owner); locks.computeIfAbsent(path) { Mutex() }.withLock { readFile(path, owner).entries[library] }
    }
    override suspend fun update(owner: AdminScanOwner, library: String, change: (AdminScanReceipt?) -> AdminScanReceipt): AdminScanReceipt = withContext(io) {
        val path = path(owner)
        locks.computeIfAbsent(path) { Mutex() }.withLock {
            val old = readFile(path, owner); val next = change(old.entries[library]); validate(next)
            if (old.entries[library] == next) return@withLock next
            val bytes = json.encodeToString(old.copy(entries = old.entries + (library to next))).toByteArray()
            require(bytes.size <= MAX_BYTES) { "Saved scan requests exceed the supported size; no scan was dispatched." }
            val root = path.parent; Files.createDirectories(root)
            val temp = Files.createTempFile(root, ".admin-scan-", ".tmp")
            try {
                FileChannel.open(temp, StandardOpenOption.WRITE).use { channel ->
                    val buffer = ByteBuffer.wrap(bytes); while (buffer.hasRemaining()) channel.write(buffer); channel.force(true)
                }
                Files.move(temp, path, StandardCopyOption.ATOMIC_MOVE, StandardCopyOption.REPLACE_EXISTING)
                FileChannel.open(root, StandardOpenOption.READ).use { it.force(true) }
            } finally { Files.deleteIfExists(temp) }
            next
        }
    }
    private fun validate(receipt: AdminScanReceipt) {
        require(runCatching { java.util.UUID.fromString(receipt.commandId) }.isSuccess) { "Saved scan request identity is invalid." }
        receipt.terminal?.let { fact ->
            require(fact.status in scanTerminals && fact.sequence >= 0 && fact.observedAt >= 0 &&
                (receipt.acceptedId == null || receipt.acceptedId == fact.scanId)) { "Saved terminal evidence is invalid." }
        }
        require(receipt.previous.all { it.previous.isEmpty() }) { "Saved previous requests must be flat." }
        receipt.previous.forEach(::validate)
    }
    companion object {
        private const val MAX_BYTES = 16_777_216L
        private val locks = ConcurrentHashMap<Path, Mutex>()
    }
}
