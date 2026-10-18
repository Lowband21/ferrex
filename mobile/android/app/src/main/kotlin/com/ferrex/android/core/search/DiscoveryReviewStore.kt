package com.ferrex.android.core.search

import com.ferrex.android.core.library.ServerCacheScope
import kotlinx.serialization.encodeToString
import kotlinx.serialization.json.Json
import java.nio.channels.FileChannel
import java.nio.file.*
import java.security.MessageDigest

internal data class DiscoveryReviewScope(val origin: String, val server: String, val account: String) {
    fun matches(record: DiscoveryReviewRecord) = origin == record.origin && server == record.authority.serverId && account == record.authority.ownerId
}
internal interface DiscoveryReviewStore {
    fun read(scope: DiscoveryReviewScope): DiscoveryReviewRecord?
    fun write(scope: DiscoveryReviewScope, record: DiscoveryReviewRecord)
}

/** Private no-backup namespace. Durable intent is required before dispatch or replacement. */
internal class FileDiscoveryReviewStore(rootProvider: () -> Path) : DiscoveryReviewStore {
    private val root by lazy { rootProvider().toRealPath().resolve("ferrex/discovery-review/v1") }
    private val json = Json { encodeDefaults = true; explicitNulls = true }
    private fun file(scope: DiscoveryReviewScope): Path {
        require(scope.origin == ServerCacheScope.canonicalizeServerUrl(scope.origin))
        require(discoveryUuid(scope.server) && discoveryUuid(scope.account))
        val key = listOf(scope.origin, scope.server, scope.account).joinToString("\u0000")
        val name = MessageDigest.getInstance("SHA-256").digest(key.toByteArray()).joinToString("") { "%02x".format(it) }
        var current: Path? = root
        while (current != null) {
            require(!Files.isSymbolicLink(current))
            current = current.parent
        }
        return root.resolve("$name.json")
    }
    @Synchronized override fun read(scope: DiscoveryReviewScope): DiscoveryReviewRecord? {
        val path = file(scope)
        if (!Files.exists(path, LinkOption.NOFOLLOW_LINKS)) return null
        require(!Files.isSymbolicLink(path) && Files.isRegularFile(path, LinkOption.NOFOLLOW_LINKS) && Files.size(path) <= MAX_BYTES)
        val text = Charsets.UTF_8.newDecoder().onMalformedInput(java.nio.charset.CodingErrorAction.REPORT)
            .onUnmappableCharacter(java.nio.charset.CodingErrorAction.REPORT).decode(java.nio.ByteBuffer.wrap(Files.readAllBytes(path))).toString()
        return json.decodeFromString<DiscoveryReviewRecord>(text).also { require(scope.matches(it)); it.validate() }
    }
    @Synchronized override fun write(scope: DiscoveryReviewScope, record: DiscoveryReviewRecord) {
        record.validate(); require(scope.matches(record))
        val path = file(scope)
        val previous = read(scope)
        // In-flight bytes can only settle or be updated by this exact request.
        require(previous?.pending == null || previous.pending == record.pending ||
            record.pending == null && record.resolvedRequestId == previous.pending.requestId)
        val bytes = json.encodeToString(record).toByteArray(Charsets.UTF_8); require(bytes.size <= MAX_BYTES)
        Files.createDirectories(root)
        val temporary = root.resolve(path.fileName.toString() + ".tmp")
        require(!Files.isSymbolicLink(path) && !Files.isSymbolicLink(temporary))
        FileChannel.open(temporary, StandardOpenOption.CREATE, StandardOpenOption.TRUNCATE_EXISTING, StandardOpenOption.WRITE,
            LinkOption.NOFOLLOW_LINKS).use { channel ->
            val buffer = java.nio.ByteBuffer.wrap(bytes); while (buffer.hasRemaining()) channel.write(buffer); channel.force(true)
        }
        Files.move(temporary, path, StandardCopyOption.ATOMIC_MOVE, StandardCopyOption.REPLACE_EXISTING)
        FileChannel.open(root, StandardOpenOption.READ).use { it.force(true) }
    }
    private companion object { const val MAX_BYTES = 16L * 1024 * 1024 }
}
