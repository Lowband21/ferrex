package com.ferrex.android.core.home

import kotlinx.serialization.*
import kotlinx.serialization.json.*
import java.io.ByteArrayOutputStream
import java.io.DataOutputStream
import java.nio.ByteBuffer
import java.nio.channels.FileChannel
import java.nio.charset.CodingErrorAction
import java.nio.file.*
import java.security.MessageDigest

/** Streaming lexical guard runs before the recursive serializer. No deep tree is allocated first. */
internal object HomeJsonBounds {
    /**
     * [plainStringFastPath] is opt-in for large trusted-shape payloads (the library index). A string token without any
     * backslash decodes to exactly its raw span, so keys take that substring and values are only measured in place;
     * every token containing an escape still goes through the strict decoder, so escape validation and the
     * accept/reject result are identical to the default path.
     */
    fun check(text: String, maxString: Int = 32768, maxArray: Int = 2048, plainStringFastPath: Boolean = false) {
        require(maxArray in 1..100_000)
        var i = 0
        fun space() { while (i < text.length && text[i].isWhitespace()) i++ }
        fun string(materialize: Boolean): String? {
            require(i < text.length && text[i] == '"'); val start = i++
            var escaped = false
            while (i < text.length) {
                val c = text[i++]
                if (c == '\\') { escaped = true; require(i < text.length); i++ }
                else if (c == '"') {
                    // Same bound as homeBytes(decoded, maxString); null (unpaired surrogate) takes the strict path.
                    val within = if (plainStringFastPath && !escaped) plainUtf8Within(text, start + 1, i - 1, maxString) else null
                    if (within != null) { require(within); return if (materialize) text.substring(start + 1, i - 1) else null }
                    val value = homeStrictJson.decodeFromString<String>(text.substring(start, i))
                    homeBytes(value, maxString); return value
                }
            }
            error("Unterminated JSON string")
        }
        fun value(depth: Int) {
            require(depth <= 16); space(); require(i < text.length)
            when (text[i]) {
                '{' -> {
                    i++; space(); val keys = hashSetOf<String>()
                    if (i < text.length && text[i] == '}') { i++; return }
                    while (true) {
                        space(); val key = string(materialize = true)!!; require(key.length <= 128 && keys.add(key) && keys.size <= 64)
                        space(); require(i < text.length && text[i++] == ':'); value(depth + 1); space()
                        require(i < text.length); val end = text[i++]; if (end == '}') break; require(end == ',')
                    }
                }
                '[' -> {
                    i++; space(); var count = 0
                    if (i < text.length && text[i] == ']') { i++; return }
                    while (true) {
                        require(++count <= maxArray); value(depth + 1); space(); require(i < text.length)
                        val end = text[i++]; if (end == ']') break; require(end == ',')
                    }
                }
                '"' -> { string(materialize = false) }
                else -> { val start = i; while (i < text.length && text[i] !in ",]} \t\r\n") i++; require(i > start && i-start <= 64) }
            }
        }
        value(1); space(); require(i == text.length)
    }

    /**
     * Whether text[start, end) is at most [max] UTF-8 bytes, counted as String.toByteArray(UTF_8) would encode it.
     * Every UTF-16 unit encodes to at most 3 bytes, so short spans need no scan. Returns null for an unpaired surrogate,
     * whose replacement width is platform-specific; the caller then takes the strict decoder path.
     */
    private fun plainUtf8Within(text: String, start: Int, end: Int, max: Int): Boolean? {
        if (3L * (end - start) <= max) return true
        var bytes = 0L
        var index = start
        while (index < end) {
            val c = text[index++]
            bytes += when {
                c.code < 0x80 -> 1
                c.code < 0x800 -> 2
                Character.isHighSurrogate(c) -> if (index < end && Character.isLowSurrogate(text[index])) { index++; 4 } else return null
                Character.isLowSurrogate(c) -> return null
                else -> 3
            }
        }
        return bytes <= max
    }
}
internal fun homeHash(bytes: ByteArray) = MessageDigest.getInstance("SHA-256").digest(bytes).joinToString("") { "%02x".format(it) }
@Serializable internal enum class HomeRecordState { Pending, Resolved }
/** Only small receipt identity/outcome, never Home rows or credentials. */
@Serializable internal data class HomeResolution(val outcome: String, val operation: String, val revision: Long? = null, val catalog: String? = null, val collection: String? = null) {
    fun validate(command: HomeCommand) {
        require(operation == command.operation); homeUuid(operation)
        require(outcome in setOf("layout", "source", "created", "replayed", "unavailable", "rejected"))
        catalog?.let { homeBytes(it, 256) }; collection?.let(::homeUuid)
        revision?.let { require(it >= 0) }
    }
}
@Serializable internal data class HomeRecord(
    val version: Int = 1, val scope: HomeScope, val state: HomeRecordState = HomeRecordState.Pending,
    val created_at: Long, val command: HomeCommand, val body_sha256: String,
    val resolution: HomeResolution? = null,
) {
    fun validate() {
        require(version == 1 && created_at >= 0); scope.validate(); command.validate()
        require(body_sha256 == homeHash(command.body.toByteArray(Charsets.UTF_8)))
        require((state == HomeRecordState.Resolved) == (resolution != null)); resolution?.validate(command)
    }
}
internal sealed interface HomeStored {
    data object Empty : HomeStored
    data class Record(val value: HomeRecord) : HomeStored
    data class Blocked(val reason: String) : HomeStored
}
/** Injectable syscall boundary for crash/fault tests; production uses same-filesystem atomic rename. */
internal open class HomeFileOps {
    open fun writeSync(path: Path, bytes: ByteArray) {
        FileChannel.open(path, StandardOpenOption.CREATE_NEW, StandardOpenOption.WRITE).use { channel ->
            val buffer = ByteBuffer.wrap(bytes); while (buffer.hasRemaining()) channel.write(buffer)
            syncFile(channel)
        }
    }
    open fun syncFile(channel: FileChannel) { channel.force(true) }
    open fun rename(from: Path, to: Path) { Files.move(from, to, StandardCopyOption.ATOMIC_MOVE, StandardCopyOption.REPLACE_EXISTING) }
    open fun sync(directory: Path) { FileChannel.open(directory, StandardOpenOption.READ).use { it.force(true) } }
    open fun delete(path: Path) { Files.delete(path) }
}
/** Resolve only the trusted Android directory; links inside the journal subtree remain forbidden. */
internal fun homePendingRoot(noBackupDirectory: Path): Path =
    noBackupDirectory.toRealPath().resolve("ferrex/home-pending/v1")

/** Blocking store, exclusively owned by HomeController's IO actor. Construction performs no IO. */
internal class HomePendingStore(rootProvider: () -> Path, private val files: HomeFileOps = HomeFileOps()) {
    constructor(root: Path, files: HomeFileOps = HomeFileOps()) : this({ root }, files)
    // Context.noBackupFilesDir may create directories. Resolve it only on the owning IO actor.
    private val root: Path by lazy(rootProvider)
    private val uncertain = hashSetOf<String>()
    private val cleanupPending = mutableMapOf<String, HomeRecord>()
    fun namespace(scope: HomeScope): String {
        scope.validate()
        val bytes = ByteArrayOutputStream()
        DataOutputStream(bytes).use { out -> listOf(scope.origin, scope.server, scope.account).forEach {
            val part = it.toByteArray(Charsets.UTF_8); out.writeInt(part.size); out.write(part)
        } }
        return homeHash(bytes.toByteArray())
    }
    private fun safeDirectory(path: Path) {
        require(!Files.isSymbolicLink(path) && Files.isDirectory(path, LinkOption.NOFOLLOW_LINKS))
    }
    private fun ancestors(path: Path) { path.parent?.let(::ancestors); if (Files.exists(path, LinkOption.NOFOLLOW_LINKS)) safeDirectory(path) }
    private fun children(path: Path, limit: Int): List<Path> = Files.newDirectoryStream(path).use { stream ->
        val result = mutableListOf<Path>()
        for (child in stream) { require(result.size < limit); result.add(child) }
        result
    }
    private fun inspectRoot(): List<Path> {
        ancestors(root)
        if (!Files.exists(root, LinkOption.NOFOLLOW_LINKS)) return emptyList()
        return children(root, 8).onEach { directory ->
            require(directory.fileName.toString().matches(Regex("[0-9a-f]{64}"))); safeDirectory(directory)
            children(directory, 2).forEach { file ->
                require(file.fileName.toString() in setOf("record.json", "record.tmp"))
                require(!Files.isSymbolicLink(file) && Files.isRegularFile(file, LinkOption.NOFOLLOW_LINKS))
                require(Files.size(file) <= 65536)
            }
        }
    }
    fun read(scope: HomeScope): HomeStored = try {
        val name = namespace(scope); inspectRoot()
        if (name in uncertain) HomeStored.Blocked("Storage durability is uncertain; restart and inspect recovery")
        else if (name in cleanupPending) HomeStored.Record(cleanupPending.getValue(name))
        else {
            val dir = root.resolve(name)
            if (!Files.exists(dir, LinkOption.NOFOLLOW_LINKS)) HomeStored.Empty
            else if (Files.exists(dir.resolve("record.tmp"), LinkOption.NOFOLLOW_LINKS)) HomeStored.Blocked("Incomplete atomic storage; no automatic repair")
            else if (!Files.exists(dir.resolve("record.json"), LinkOption.NOFOLLOW_LINKS)) HomeStored.Empty
            else {
                val path = dir.resolve("record.json")
                val bytes = Files.newInputStream(path).use { input ->
                    val out = ByteArrayOutputStream(); val buffer = ByteArray(4096)
                    while (true) { val n = input.read(buffer); if (n < 0) break; require(out.size() + n <= 65536); out.write(buffer, 0, n) }
                    out.toByteArray()
                }
                val text = Charsets.UTF_8.newDecoder().onMalformedInput(CodingErrorAction.REPORT)
                    .onUnmappableCharacter(CodingErrorAction.REPORT).decode(ByteBuffer.wrap(bytes)).toString()
                HomeJsonBounds.check(text)
                val record = homeStrictJson.decodeFromString<HomeRecord>(text)
                record.validate(); require(record.scope == scope && namespace(record.scope) == name)
                HomeStored.Record(record)
            }
        }
    } catch (_: Exception) { HomeStored.Blocked("Home storage is corrupt, unsupported, or over capacity") }
    private fun mkdirSync(path: Path) {
        if (Files.exists(path, LinkOption.NOFOLLOW_LINKS)) { safeDirectory(path); return }
        path.parent?.let(::mkdirSync); Files.createDirectory(path); path.parent?.let(files::sync)
    }
    private fun replace(record: HomeRecord) {
        record.validate()
        val bytes = homeStrictJson.encodeToString(record).toByteArray(Charsets.UTF_8); require(bytes.size <= 65536)
        val name = namespace(record.scope); val dir = root.resolve(name)
        try {
            val dirs = inspectRoot(); require(Files.exists(dir) || dirs.size < 8)
            mkdirSync(root); mkdirSync(dir)
            files.writeSync(dir.resolve("record.tmp"), bytes)
            files.rename(dir.resolve("record.tmp"), dir.resolve("record.json"))
            files.sync(dir)
        } catch (e: Exception) { uncertain.add(name); throw e }
    }
    fun admit(scope: HomeScope, command: HomeCommand, now: Long): HomeRecord {
        command.validate(); scope.validate()
        check(read(scope) == HomeStored.Empty) { "Existing unresolved Home storage" }
        val record = HomeRecord(scope = scope, created_at = now, command = command, body_sha256 = homeHash(command.body.toByteArray(Charsets.UTF_8)))
        replace(record); return record
    }
    fun resolve(record: HomeRecord, resolution: HomeResolution) {
        check((read(record.scope) as? HomeStored.Record)?.value == record)
        replace(record.copy(state = HomeRecordState.Resolved, resolution = resolution))
    }
    fun cleanup(scope: HomeScope) {
        val record = (read(scope) as? HomeStored.Record)?.value ?: error("No resolved record")
        check(record.state == HomeRecordState.Resolved)
        val name = namespace(scope); val dir = root.resolve(name)
        try {
            if (Files.exists(dir, LinkOption.NOFOLLOW_LINKS)) {
                if (Files.exists(dir.resolve("record.json"), LinkOption.NOFOLLOW_LINKS)) files.delete(dir.resolve("record.json"))
                files.sync(dir); files.delete(dir)
            }
            files.sync(root); cleanupPending.remove(name)
        } catch (e: Exception) { cleanupPending[name] = record; throw e }
    }
}
