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

/** A paused build is still unconfirmed. Keep its original bytes separate
 * from the next idea. No collection creation operation lives in this store. */
internal interface PausableDraftStore : DiscoveryReviewStore {
    fun setAside(scope: DiscoveryReviewScope, expectedRequest: String?)
    fun paused(scope: DiscoveryReviewScope): List<PausedDraft>
    fun reopen(scope: DiscoveryReviewScope, key: String, current: DiscoveryReviewRecord?)
}

/** Private no-backup namespace. Durable intent is required before dispatch or replacement. */
internal class FileDiscoveryReviewStore(rootProvider: () -> Path) : PausableDraftStore {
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
    // Moves stay on the same private volume. Neither operation can overwrite
    // another attempt or mark it resolved. Keys never contain query text.
    @Synchronized override fun setAside(scope: DiscoveryReviewScope, expectedRequest: String?) {
        val path = file(scope)
        require(Files.isRegularFile(path, LinkOption.NOFOLLOW_LINKS))
        val record = runCatching { read(scope) }.getOrNull()
        // An unreadable journal may be quarantined intact. A readable pending
        // command must still be the exact one offered for this action.
        require(record?.pending?.requestId == expectedRequest)
        val key = java.util.UUID.randomUUID().toString()
        val paused = root.resolve("${path.fileName}.paused-$key")
        require(!Files.exists(paused, LinkOption.NOFOLLOW_LINKS))
        Files.move(path, paused, StandardCopyOption.ATOMIC_MOVE)
        FileChannel.open(root, StandardOpenOption.READ).use { it.force(true) }
    }

    @Synchronized override fun paused(scope: DiscoveryReviewScope): List<PausedDraft> {
        val prefix = "${file(scope).fileName}.paused-"
        if (!Files.isDirectory(root, LinkOption.NOFOLLOW_LINKS)) return emptyList()
        return Files.newDirectoryStream(root, "$prefix*").use { paths ->
            paths.asSequence().filter { path ->
                Files.isRegularFile(path, LinkOption.NOFOLLOW_LINKS) &&
                    discoveryUuid(path.fileName.toString().removePrefix(prefix))
            }.map { path ->
                PausedDraft(path.fileName.toString().removePrefix(prefix),
                    Files.getLastModifiedTime(path, LinkOption.NOFOLLOW_LINKS).toMillis())
            }.sortedByDescending { it.updated }.toList()
        }
    }

    @Synchronized override fun reopen(scope: DiscoveryReviewScope, key: String, current: DiscoveryReviewRecord?) {
        val path = file(scope)
        require(discoveryUuid(key) && current?.pending == null)
        val paused = root.resolve("${path.fileName}.paused-$key")
        require(Files.isRegularFile(paused, LinkOption.NOFOLLOW_LINKS))
        // When switching between drafts, archive the previous completed
        // review first. A crash between the moves leaves both drafts reachable.
        if (current != null) {
            val active = read(scope) ?: error("The draft has changed")
            require(active.pending == null && active.current?.requestId == current.current?.requestId &&
                active.resolvedRequestId == current.resolvedRequestId && active.authority == current.authority)
            setAside(scope, null)
        }
        require(!Files.exists(path, LinkOption.NOFOLLOW_LINKS))
        Files.move(paused, path, StandardCopyOption.ATOMIC_MOVE)
        FileChannel.open(root, StandardOpenOption.READ).use { it.force(true) }
    }

    private companion object { const val MAX_BYTES = 16L * 1024 * 1024 }
}
