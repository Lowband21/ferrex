package com.ferrex.android.core.watch

import com.ferrex.android.core.home.*
import kotlinx.serialization.Serializable
import kotlinx.serialization.decodeFromString
import kotlinx.serialization.encodeToString
import java.nio.ByteBuffer
import java.nio.charset.CodingErrorAction
import java.nio.file.*

@Serializable internal enum class ManualWatchRecordPhase { Pending, Committed, Rejected }
@Serializable internal data class ManualWatchRecord(val version: Int = 1, val scope: HomeScope,
    val target: GlobalWatchItem, val originalBody: String, val bodyHash: String,
    val phase: ManualWatchRecordPhase = ManualWatchRecordPhase.Pending,
    val dispatchMayHaveOccurred: Boolean = false, val receipt: ManualWatchReceipt? = null, val rejection: String? = null) {
    fun request(): ManualWatchRequest {
        require(originalBody.toByteArray().size <= 8192)
        HomeJsonBounds.check(originalBody, maxString = 2048, maxArray = 4)
        return manualWatchStrictJson.decodeFromString(originalBody)
    }
    fun validate() {
        require(version == 1); scope.validate(); target.validate(); request().validate()
        require(originalBody.toByteArray().size <= 8192 && bodyHash == homeHash(originalBody.toByteArray()))
        require((phase == ManualWatchRecordPhase.Committed) == (receipt != null))
        require((phase == ManualWatchRecordPhase.Rejected) == (rejection != null))
        when (val c = request().command) {
            is ManualWatchCommand.MarkWatched -> require(c.mediaId == target.mediaId && c.expectedRevision == target.revision)
            is ManualWatchCommand.MarkUnwatched -> require(c.mediaId == target.mediaId && c.expectedRevision == target.revision)
            is ManualWatchCommand.Undo -> Unit
        }
        receipt?.validateFor(request(), target); rejection?.let { require(it.length <= 128) }
    }
}
internal sealed interface ManualWatchStored {
    data object Empty : ManualWatchStored
    data class Record(val value: ManualWatchRecord) : ManualWatchStored
    data class Blocked(val message: String) : ManualWatchStored
}
internal interface ManualWatchStore {
    fun read(scope: HomeScope): ManualWatchStored
    fun write(record: ManualWatchRecord)
}

/** ONE record per account/server, exclusively accessed by the watch owner's IO actor. */
internal class FileManualWatchStore(rootProvider: () -> Path, private val files: HomeFileOps = HomeFileOps()) : ManualWatchStore {
    private val root by lazy(rootProvider)
    private val uncertain = mutableSetOf<String>()
    private fun name(scope: HomeScope): String {
        scope.validate()
        return homeHash(listOf(scope.origin, scope.server, scope.account).joinToString("\u0000").toByteArray())
    }
    private fun safeDirectory(path: Path) { require(!Files.isSymbolicLink(path) && Files.isDirectory(path, LinkOption.NOFOLLOW_LINKS)) }
    private fun ancestors(path: Path) { path.parent?.let(::ancestors); if (Files.exists(path, LinkOption.NOFOLLOW_LINKS)) safeDirectory(path) }
    private fun inspect() {
        ancestors(root)
        if (!Files.exists(root, LinkOption.NOFOLLOW_LINKS)) return
        Files.newDirectoryStream(root).use { dirs ->
            var count = 0
            for (dir in dirs) {
                require(++count <= 8 && dir.fileName.toString().matches(Regex("[0-9a-f]{64}"))); safeDirectory(dir)
                Files.newDirectoryStream(dir).use { entries ->
                    var children = 0
                    for (entry in entries) require(++children <= 2 && entry.fileName.toString() in setOf("record.json", "record.tmp") &&
                        !Files.isSymbolicLink(entry) && Files.isRegularFile(entry, LinkOption.NOFOLLOW_LINKS) && Files.size(entry) <= 65536)
                }
            }
        }
    }
    override fun read(scope: HomeScope): ManualWatchStored = try {
        val key = name(scope); inspect(); val dir = root.resolve(key)
        if (key in uncertain || Files.exists(dir.resolve("record.tmp"), LinkOption.NOFOLLOW_LINKS)) ManualWatchStored.Blocked("Watch operation storage needs recovery")
        else if (!Files.exists(dir.resolve("record.json"), LinkOption.NOFOLLOW_LINKS)) ManualWatchStored.Empty
        else {
            val bytes = Files.newInputStream(dir.resolve("record.json")).use { input ->
                val out = java.io.ByteArrayOutputStream(); val buffer = ByteArray(4096)
                while (true) { val n = input.read(buffer); if (n < 0) break; require(out.size() + n <= 65536); out.write(buffer, 0, n) }
                out.toByteArray()
            }
            val text = Charsets.UTF_8.newDecoder().onMalformedInput(CodingErrorAction.REPORT)
                .onUnmappableCharacter(CodingErrorAction.REPORT).decode(ByteBuffer.wrap(bytes)).toString()
            HomeJsonBounds.check(text, maxString = 8192, maxArray = 64)
            val record = manualWatchStrictJson.decodeFromString<ManualWatchRecord>(text)
            record.validate(); require(record.scope == scope)
            ManualWatchStored.Record(record)
        }
    } catch (_: Exception) { ManualWatchStored.Blocked("Watch operation storage is corrupt or unavailable") }
    private fun mkdir(path: Path) {
        if (Files.exists(path, LinkOption.NOFOLLOW_LINKS)) { safeDirectory(path); return }
        path.parent?.let(::mkdir); Files.createDirectory(path); path.parent?.let(files::sync)
    }
    override fun write(record: ManualWatchRecord) {
        record.validate(); val key = name(record.scope)
        try {
            check(key !in uncertain); inspect()
            val existing = read(record.scope)
            check(existing !is ManualWatchStored.Blocked)
            if (existing is ManualWatchStored.Record && existing.value.phase == ManualWatchRecordPhase.Pending) {
                check(existing.value.originalBody == record.originalBody && existing.value.target == record.target)
            }
            val dir = root.resolve(key)
            if (!Files.exists(dir, LinkOption.NOFOLLOW_LINKS) && Files.exists(root, LinkOption.NOFOLLOW_LINKS))
                Files.newDirectoryStream(root).use { entries -> check(entries.count() < 8) }
            mkdir(dir)
            val bytes = manualWatchStrictJson.encodeToString(record).toByteArray(); require(bytes.size <= 65536)
            // Even equal visible bytes re-force. A failed directory sync never confirms durability.
            files.writeSync(dir.resolve("record.tmp"), bytes)
            files.rename(dir.resolve("record.tmp"), dir.resolve("record.json")); files.sync(dir)
        } catch (failure: Exception) { uncertain += key; throw failure }
    }
}
