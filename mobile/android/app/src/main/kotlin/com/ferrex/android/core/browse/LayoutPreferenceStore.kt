package com.ferrex.android.core.browse

import com.ferrex.android.core.home.HomeJsonBounds
import com.ferrex.android.core.library.ServerCacheScope
import kotlinx.serialization.Serializable
import kotlinx.serialization.encodeToString
import kotlinx.serialization.json.Json
import java.io.ByteArrayOutputStream
import java.io.DataOutputStream
import java.nio.ByteBuffer
import java.nio.channels.FileChannel
import java.nio.charset.CodingErrorAction
import java.nio.file.Files
import java.nio.file.LinkOption
import java.nio.file.Path
import java.nio.file.StandardCopyOption
import java.nio.file.StandardOpenOption
import java.security.MessageDigest

/** Values only; Channels has no default or composition in this slice. */
@Serializable internal enum class LayoutChoice { Wide, Posters }
@Serializable internal enum class LayoutView { Browse, Collections, Channels }
@Serializable internal data class LayoutChoices(
    val browse: LayoutChoice? = null,
    val collections: LayoutChoice? = null,
    val channels: LayoutChoice? = null,
) {
    fun explicit(view: LayoutView): LayoutChoice? = when (view) {
        LayoutView.Browse -> browse
        LayoutView.Collections -> collections
        LayoutView.Channels -> channels
    }
    fun mode(view: LayoutView): LayoutChoice = explicit(view) ?: when (view) {
        LayoutView.Browse -> LayoutChoice.Posters
        LayoutView.Collections -> LayoutChoice.Wide
        LayoutView.Channels -> error("Channels default is not decided")
    }
    fun with(view: LayoutView, choice: LayoutChoice?) = when (view) {
        LayoutView.Browse -> copy(browse = choice)
        LayoutView.Collections -> copy(collections = choice)
        LayoutView.Channels -> copy(channels = choice)
    }
}

/** No login, session, grant, content, route or viewport fields in the durable namespace. */
@Serializable internal data class LayoutPreferenceScope(val origin: String, val server: String, val account: String) {
    fun validate() {
        require(listOf(origin, server, account).all { it.isNotBlank() && it.toByteArray().size <= 2048 })
        require(origin == ServerCacheScope.canonicalizeServerUrl(origin))
    }
}
@Serializable internal data class LayoutPreferenceRecord(
    val version: Int = 1,
    val scope: LayoutPreferenceScope,
    val revision: Long,
    val choices: LayoutChoices,
) {
    fun validate() { require(version == 1 && revision > 0); scope.validate() }
}
internal data class LayoutPreferenceRead(val record: LayoutPreferenceRecord? = null, val unreadable: Boolean = false)

/** Blocking syscalls are injected for real publication failure tests, not an operation journal. */
internal open class LayoutFileOps {
    open fun writeSync(path: Path, bytes: ByteArray) {
        FileChannel.open(path, StandardOpenOption.CREATE_NEW, StandardOpenOption.WRITE).use { channel ->
            val buffer = ByteBuffer.wrap(bytes)
            while (buffer.hasRemaining()) channel.write(buffer)
            channel.force(true)
        }
    }
    open fun rename(from: Path, to: Path) {
        Files.move(from, to, StandardCopyOption.ATOMIC_MOVE, StandardCopyOption.REPLACE_EXISTING)
    }
    open fun sync(directory: Path) { FileChannel.open(directory, StandardOpenOption.READ).use { it.force(true) } }
}

/** Construction does no IO; one repository actor exclusively owns all calls. */
internal open class LayoutPreferenceStore(
    rootProvider: () -> Path,
    private val files: LayoutFileOps = LayoutFileOps(),
) {
    constructor(root: Path, files: LayoutFileOps = LayoutFileOps()) : this({ root }, files)
    private val root by lazy(rootProvider)
    private val json = Json { encodeDefaults = true; ignoreUnknownKeys = false }
    private val maxBytes = 8192L

    fun namespace(scope: LayoutPreferenceScope): String {
        scope.validate()
        val bytes = ByteArrayOutputStream()
        DataOutputStream(bytes).use { out ->
            listOf(scope.origin, scope.server, scope.account).forEach { part ->
                val value = part.toByteArray(Charsets.UTF_8); out.writeInt(value.size); out.write(value)
            }
        }
        return MessageDigest.getInstance("SHA-256").digest(bytes.toByteArray()).joinToString("") { "%02x".format(it) }
    }
    private fun directory(path: Path) {
        require(!Files.isSymbolicLink(path) && Files.isDirectory(path, LinkOption.NOFOLLOW_LINKS))
    }
    private fun ancestors(path: Path) {
        path.parent?.let(::ancestors)
        if (Files.exists(path, LinkOption.NOFOLLOW_LINKS)) directory(path)
    }
    private fun file(path: Path) {
        require(!Files.isSymbolicLink(path) && Files.isRegularFile(path, LinkOption.NOFOLLOW_LINKS))
        require(Files.size(path) <= maxBytes)
    }
    private fun inspect(scope: LayoutPreferenceScope): Path {
        ancestors(root)
        val dir = root.resolve(namespace(scope))
        if (Files.exists(dir, LinkOption.NOFOLLOW_LINKS)) {
            directory(dir)
            Files.newDirectoryStream(dir).use { entries ->
                var count = 0
                for (entry in entries) {
                    require(++count <= 2 && entry.fileName.toString() in setOf("record.json", "record.tmp"))
                    file(entry)
                }
            }
        }
        return dir
    }
    open suspend fun read(scope: LayoutPreferenceScope): LayoutPreferenceRead = try {
        val path = inspect(scope).resolve("record.json")
        if (!Files.exists(path, LinkOption.NOFOLLOW_LINKS)) LayoutPreferenceRead()
        else {
            file(path)
            val bytes = Files.newInputStream(path).use { input ->
                val out = ByteArrayOutputStream(); val buffer = ByteArray(1024)
                while (true) {
                    val count = input.read(buffer); if (count < 0) break
                    require(out.size() + count <= maxBytes); out.write(buffer, 0, count)
                }
                out.toByteArray()
            }
            val text = Charsets.UTF_8.newDecoder().onMalformedInput(CodingErrorAction.REPORT)
                .onUnmappableCharacter(CodingErrorAction.REPORT).decode(ByteBuffer.wrap(bytes)).toString()
            // Reuse the bounded lexical primitive only, not Home data or its operation journal.
            HomeJsonBounds.check(text, maxString = 2048)
            val record = json.decodeFromString<LayoutPreferenceRecord>(text)
            record.validate(); require(record.scope == scope)
            LayoutPreferenceRead(record)
        }
    } catch (_: Exception) { LayoutPreferenceRead(unreadable = true) }

    private fun mkdirSync(path: Path) {
        if (Files.exists(path, LinkOption.NOFOLLOW_LINKS)) { directory(path); return }
        path.parent?.let(::mkdirSync)
        Files.createDirectory(path); path.parent?.let(files::sync)
    }
    open suspend fun write(record: LayoutPreferenceRecord, publish: (() -> Unit) -> Boolean) {
        record.validate()
        val bytes = json.encodeToString(record).toByteArray(Charsets.UTF_8); require(bytes.size <= maxBytes)
        val dir = inspect(record.scope)
        if (!Files.exists(dir, LinkOption.NOFOLLOW_LINKS) && Files.exists(root)) {
            Files.newDirectoryStream(root).use { entries ->
                var count = 0; for (ignored in entries) require(++count < 32)
            }
        }
        mkdirSync(dir)
        val temporary = dir.resolve("record.tmp")
        // An interrupted preference write is never replayed. Keep the last committed record.
        if (Files.exists(temporary, LinkOption.NOFOLLOW_LINKS)) { file(temporary); Files.delete(temporary) }
        try {
            files.writeSync(temporary, bytes)
            // The repository holds its admission/intent lock across this exact rename only.
            require(publish { files.rename(temporary, dir.resolve("record.json")) })
            files.sync(dir)
        } finally {
            if (Files.exists(temporary, LinkOption.NOFOLLOW_LINKS) && !Files.isSymbolicLink(temporary)) {
                runCatching { Files.delete(temporary) }
            }
        }
    }
}
