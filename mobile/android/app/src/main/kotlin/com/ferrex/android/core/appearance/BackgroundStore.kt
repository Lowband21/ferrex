package com.ferrex.android.core.appearance

import com.ferrex.android.core.appearance.background.*
import kotlinx.serialization.Serializable
import kotlinx.serialization.encodeToString
import kotlinx.serialization.json.Json
import java.io.IOException
import java.nio.ByteBuffer
import java.nio.channels.FileChannel
import java.nio.file.Files
import java.nio.file.Path
import java.nio.file.StandardCopyOption
import java.nio.file.StandardOpenOption
import java.security.MessageDigest

enum class BackgroundRecordKind { Hue, Pattern }
enum class BackgroundSaveStatus { Durable, NotPublished, Uncertain, Blocked }
data class BackgroundSaveOutcome(
    val kind: BackgroundRecordKind, val operationId: String, val status: BackgroundSaveStatus,
    val revision: Long? = null, val message: String? = null,
)

@Serializable
data class BackgroundHueRecord(val schema: Int = 1, val scope: String, val revision: Long, val hue: Int, val operationId: String)

/** Material is a replaceable cache. It never owns the separately authoritative hue preference. */
@Serializable
data class BackgroundPatternRecord(
    val schema: Int = 1, val scope: String, val revision: Long, val operationId: String,
    val structure: StructureRecipe, val structureIdentity: String, val transported: String,
    val material: MaterialRecipe, val normal: String, val reduced: String,
    val width: Int = BACKGROUND_WIDTH, val height: Int = BACKGROUND_HEIGHT, val format: String = "rgba8-srgb-opaque",
)

@Serializable
internal data class BackgroundPendingRecord(
    val schema: Int = 1, val scope: String, val kind: BackgroundRecordKind, val operationId: String,
    val before: String?, val after: String, val record: String, val blobs: List<String>,
)

internal data class BackgroundRestore(
    val hue: BackgroundHueRecord?, val pattern: BackgroundPatternRecord?,
    val pending: List<BackgroundSaveOutcome>, val issues: List<String>, val cache: BackgroundMaterialCache? = null,
)

@Serializable
internal data class BackgroundMaterialCache(val schema: Int = 1, val scope: String, val selectionRevision: Long,
    val structureIdentity: String, val material: MaterialRecipe, val normal: String, val reduced: String)

/** Injectable real-file boundary; all calls belong to the one background worker thread. */
internal open class BackgroundFileOps {
    open fun write(path: Path, bytes: ByteBuffer, checkpoint: () -> Unit = {}) {
        FileChannel.open(path, StandardOpenOption.CREATE_NEW, StandardOpenOption.WRITE).use { file ->
            val input = bytes.duplicate()
            while (input.hasRemaining()) {
                checkpoint()
                val end = input.limit(); input.limit(minOf(end, input.position() + 64 * 1024))
                file.write(input); input.limit(end)
            }
            file.force(true)
        }
    }
    open fun rename(from: Path, to: Path) {
        Files.move(from, to, StandardCopyOption.ATOMIC_MOVE, StandardCopyOption.REPLACE_EXISTING)
    }
    open fun syncDirectory(path: Path, phase: String) {
        FileChannel.open(path, StandardOpenOption.READ).use { it.force(true) }
    }
    open fun delete(path: Path) { Files.deleteIfExists(path) }
}

/** Two independent journals, one serialized IO owner. A pattern outcome never writes hue state. */
internal class BackgroundStore(
    private val rootProvider: () -> Path, val scope: String,
    private val files: BackgroundFileOps = BackgroundFileOps(), private val cap: Long = 64L * 1024 * 1024,
    private val checkpoint: () -> Unit = {},
) {
    private val json = Json { ignoreUnknownKeys = false; encodeDefaults = true }
    private var owner: Long? = null
    private var directoryReady = false
    private val root by lazy { rootProvider() }
    private var protected = emptySet<String>()

    private fun owned() {
        val thread = Thread.currentThread().id
        if (owner == null) owner = thread
        check(owner == thread) { "Background store is thread-confined" }
        require(scope.isNotEmpty() && scope.length <= 128 && scope.all { it.isLetterOrDigit() || it in ".-_" })
        if (!directoryReady) {
            val missing = ArrayList<Path>()
            var directory: Path? = root.resolve("objects")
            while (directory != null && !Files.exists(directory)) { missing.add(directory); directory = directory.parent }
            Files.createDirectories(root.resolve("objects"))
            missing.asReversed().forEach { files.syncDirectory(it.parent, "store:create") }
            // The Android root is noBackupFilesDir/appearance/v1. Sync both namespace
            // parents even after an earlier interrupted creation left them visible.
            root.parent?.parent?.let { files.syncDirectory(it, "store:create-parent") }
            root.parent?.let { files.syncDirectory(it, "store:create-root") }
            directoryReady = true
        }
    }

    fun restore(): BackgroundRestore {
        owned()
        val issues = ArrayList<String>()
        val hue = try { readHue() } catch (failure: Exception) { issues.add("Hue record: ${failure.message}"); null }
        val pattern = try { readPattern() } catch (failure: Exception) { issues.add("Pattern record: ${failure.message}"); null }
        val pending = BackgroundRecordKind.entries.mapNotNull { kind ->
            try { readPending(kind)?.let { BackgroundSaveOutcome(kind, it.operationId, BackgroundSaveStatus.Uncertain, message = "Publication requires reconciliation") } }
            catch (failure: Exception) { issues.add("$kind operation record: ${failure.message}"); BackgroundSaveOutcome(kind, "invalid", BackgroundSaveStatus.Blocked, message = failure.message) }
        }
        val cache = try { readCache()?.takeIf { it.selectionRevision == pattern?.revision && it.structureIdentity == pattern.structureIdentity } }
        catch (failure: Exception) { issues.add("Material cache: ${failure.message}"); null }
        return BackgroundRestore(hue, pattern, pending, issues, cache)
    }

    fun protect(hashes: Set<String>) { owned(); hashes.forEach(::checkHash); protected = hashes.toSet() }

    fun writeBlob(bytes: ByteBuffer, expected: String) {
        owned(); checkHash(expected)
        require(bytes.remaining() == BACKGROUND_RGBA_BYTES)
        validatePixels(bytes, expected)
        val target = blobPath(expected)
        if (Files.exists(target) && runCatching { verifyBlob(expected) }.isSuccess) return
        // Only exact, fully validated bytes may repair a corrupt content-addressed
        // object. Manifest/journal corruption never takes this replacement path.
        reserve(BACKGROUND_RGBA_BYTES.toLong(), blob = true)
        val temporary = root.resolve("objects/$expected.next")
        files.delete(temporary)
        files.write(temporary, bytes, checkpoint)
        files.rename(temporary, target)
        files.syncDirectory(target.parent, "blob:publish")
    }

    fun readBlob(hash: String): ByteArray {
        owned(); checkHash(hash)
        val path = blobPath(hash)
        require(Files.size(path) == BACKGROUND_RGBA_BYTES.toLong()) { "Invalid blob length" }
        val bytes = ByteArray(BACKGROUND_RGBA_BYTES)
        val buffer = ByteBuffer.wrap(bytes)
        FileChannel.open(path, StandardOpenOption.READ).use { file ->
            while (buffer.hasRemaining()) {
                checkpoint()
                buffer.limit(minOf(bytes.size, buffer.position() + 64 * 1024))
                require(file.read(buffer) > 0) { "Truncated background blob" }
                buffer.limit(bytes.size)
            }
            require(file.read(ByteBuffer.allocate(1)) == -1) { "Oversized background blob" }
        }
        validatePixels(ByteBuffer.wrap(bytes), hash)
        return bytes
    }

    fun persistHue(hue: Int, expectedRevision: Long, operationId: String): BackgroundSaveOutcome {
        owned()
        return try {
            require(hue in 0..65535)
            val old = readHue()
            require((old?.revision ?: 0) == expectedRevision) { "Hue revision changed" }
            val record = BackgroundHueRecord(scope = scope, revision = Math.addExact(expectedRevision, 1), hue = hue, operationId = operationId)
            publish(BackgroundRecordKind.Hue, operationId, json.encodeToString(record), emptyList(), record.revision)
        } catch (failure: Exception) { blocked(BackgroundRecordKind.Hue, operationId, failure) }
    }

    fun commitPattern(record: BackgroundPatternRecord, expectedRevision: Long, defaultWithoutTransport: Boolean = false): BackgroundSaveOutcome {
        owned()
        return try {
            validatePattern(record)
            require(record.revision == Math.addExact(expectedRevision, 1))
            require((readPattern()?.revision ?: 0) == expectedRevision) { "Selection revision changed" }
            if (defaultWithoutTransport) require(record.structure == StructureRecipe.create(104729) && record.transported == DEFAULT_TRANSPORTED && record.normal == DEFAULT_NORMAL && record.reduced == DEFAULT_REDUCED && record.material.hueTurnU16 == 0)
            val blobs = listOf(record.normal, record.reduced) + if (defaultWithoutTransport && !Files.exists(blobPath(record.transported))) emptyList() else listOf(record.transported)
            blobs.forEach(::verifyBlob)
            publish(BackgroundRecordKind.Pattern, record.operationId, json.encodeToString(record),
                blobs, record.revision)
        } catch (failure: Exception) { blocked(BackgroundRecordKind.Pattern, record.operationId, failure) }
    }

    /** Derived cache has no authority or operation journal; failure cannot block a hue or Use. */
    fun cacheMaterial(cache: BackgroundMaterialCache, expectedHue: Int, current: () -> Boolean = { true }) {
        owned()
        val selection = readPattern() ?: return
        require(cache.scope == scope && cache.schema == 1 && selection.revision == cache.selectionRevision && selection.structureIdentity == cache.structureIdentity)
        require((readHue()?.hue ?: 0) == expectedHue && cache.material.hueTurnU16 == expectedHue)
        listOf(cache.normal, cache.reduced).forEach(::verifyBlob)
        check(current()) { "Material target changed" }
        writeSmall(root.resolve("material-cache.json"), json.encodeToString(cache).toByteArray(), "cache:publish", current)
    }

    fun reconcile(kind: BackgroundRecordKind, operationId: String, retry: Boolean): BackgroundSaveOutcome {
        owned()
        return try {
            val pending = readPending(kind) ?: return BackgroundSaveOutcome(kind, operationId, BackgroundSaveStatus.Blocked, message = "Operation is not pending")
            require(pending.operationId == operationId) { "Operation identity changed" }
            val actual = readRecordBytes(kind)?.let(::hash)
            if (actual != pending.after && actual != pending.before) return BackgroundSaveOutcome(kind, operationId, BackgroundSaveStatus.Blocked, message = "Unexpected manifest identity; preserving both generations")
            if (!retry) return BackgroundSaveOutcome(kind, operationId, BackgroundSaveStatus.Uncertain, message = if (actual == pending.after) "Exact operation is visible; durability is unconfirmed" else "Prior record is visible; exact operation can be retried")
            pending.blobs.forEach(::verifyBlob)
            if (actual == pending.before) writeRecord(kind, pending.record.toByteArray())
            files.syncDirectory(root, "$kind:finalize")
            val cleanup = runCatching { removeJournal(kind) }.exceptionOrNull()?.message
            BackgroundSaveOutcome(kind, operationId, BackgroundSaveStatus.Durable, revisionOf(kind, pending.record), cleanup)
        } catch (failure: Exception) { BackgroundSaveOutcome(kind, operationId, BackgroundSaveStatus.Uncertain, message = failure.message) }
    }

    private fun publish(kind: BackgroundRecordKind, operationId: String, record: String, blobs: List<String>, revision: Long): BackgroundSaveOutcome {
        checkOperation(operationId)
        val existing = readPending(kind)
        if (existing != null) return BackgroundSaveOutcome(kind, existing.operationId, BackgroundSaveStatus.Blocked, message = "Independent $kind journal requires reconciliation")
        val pending = BackgroundPendingRecord(scope = scope, kind = kind, operationId = operationId,
            before = readRecordBytes(kind)?.let(::hash), after = hash(record.toByteArray()), record = record, blobs = blobs)
        var publicationAttempted = false
        return try {
            writeSmall(journalPath(kind), json.encodeToString(pending).toByteArray(), "$kind:journal")
            publicationAttempted = true // Rename failure itself can be ambiguous on a filesystem boundary.
            writeRecord(kind, record.toByteArray())
            files.syncDirectory(root, "$kind:publish")
            val cleanup = runCatching { removeJournal(kind) }.exceptionOrNull()?.message
            BackgroundSaveOutcome(kind, operationId, BackgroundSaveStatus.Durable, revision, cleanup)
        } catch (failure: Exception) {
            BackgroundSaveOutcome(kind, operationId, if (publicationAttempted) BackgroundSaveStatus.Uncertain else BackgroundSaveStatus.NotPublished, message = failure.message)
        }
    }

    private fun writeRecord(kind: BackgroundRecordKind, bytes: ByteArray) = writeSmall(recordPath(kind), bytes, null)
    private fun writeSmall(path: Path, bytes: ByteArray, syncPhase: String?, current: () -> Boolean = { true }) {
        require(bytes.size <= MAX_RECORD_BYTES)
        reserve(bytes.size.toLong())
        val temporary = path.resolveSibling(path.fileName.toString() + ".next")
        files.delete(temporary); files.write(temporary, ByteBuffer.wrap(bytes))
        check(current()) { "Material target changed before publication" }
        files.rename(temporary, path)
        if (syncPhase != null) files.syncDirectory(root, syncPhase)
    }
    private fun removeJournal(kind: BackgroundRecordKind) { files.delete(journalPath(kind)); files.syncDirectory(root, "$kind:journal-cleanup") }
    private fun recordPath(kind: BackgroundRecordKind) = root.resolve(if (kind == BackgroundRecordKind.Hue) "appearance.json" else "selection.json")
    private fun journalPath(kind: BackgroundRecordKind) = root.resolve(if (kind == BackgroundRecordKind.Hue) "hue-operation.json" else "pattern-operation.json")
    private fun blobPath(hash: String) = root.resolve("objects/$hash.rgba")
    private fun readRecordBytes(kind: BackgroundRecordKind): ByteArray? = readSmall(recordPath(kind))
    private fun readSmall(path: Path): ByteArray? {
        if (!Files.exists(path)) return null
        require(Files.size(path) in 1..MAX_RECORD_BYTES.toLong()) { "Record exceeds bounds" }
        return Files.readAllBytes(path)
    }
    private fun readHue(): BackgroundHueRecord? = readRecordBytes(BackgroundRecordKind.Hue)?.let {
        json.decodeFromString<BackgroundHueRecord>(it.decodeToString()).also { record ->
            require(record.schema == 1 && record.scope == scope && record.revision > 0 && record.hue in 0..65535)
            checkOperation(record.operationId)
        }
    }
    private fun readPattern(): BackgroundPatternRecord? = readRecordBytes(BackgroundRecordKind.Pattern)?.let {
        json.decodeFromString<BackgroundPatternRecord>(it.decodeToString()).also(::validatePattern)
    }
    private fun readCache(): BackgroundMaterialCache? = readSmall(root.resolve("material-cache.json"))?.let {
        json.decodeFromString<BackgroundMaterialCache>(it.decodeToString()).also { record ->
            require(record.schema == 1 && record.scope == scope && record.selectionRevision > 0)
            listOf(record.structureIdentity, record.normal, record.reduced).forEach(::checkHash)
            require(record.material.hueTurnU16 in 0..65535)
        }
    }
    private fun readPending(kind: BackgroundRecordKind): BackgroundPendingRecord? = readSmall(journalPath(kind))?.let {
        json.decodeFromString<BackgroundPendingRecord>(it.decodeToString()).also { record ->
            require(record.schema == 1 && record.scope == scope && record.kind == kind && record.blobs.size <= 3)
            checkOperation(record.operationId); record.before?.let(::checkHash); checkHash(record.after)
            require(hash(record.record.toByteArray()) == record.after)
            record.blobs.forEach(::checkHash)
            revisionOf(kind, record.record)
            if (kind == BackgroundRecordKind.Hue) {
                require(json.decodeFromString<BackgroundHueRecord>(record.record).operationId == record.operationId && record.blobs.isEmpty())
            } else {
                val pattern = json.decodeFromString<BackgroundPatternRecord>(record.record)
                require(pattern.operationId == record.operationId && record.blobs.toSet().all { hash -> hash in setOf(pattern.transported, pattern.normal, pattern.reduced) })
                require(pattern.normal in record.blobs && pattern.reduced in record.blobs)
            }
        }
    }
    private fun revisionOf(kind: BackgroundRecordKind, text: String): Long = if (kind == BackgroundRecordKind.Hue) {
        val record = json.decodeFromString<BackgroundHueRecord>(text)
        require(record.scope == scope && record.schema == 1 && record.revision > 0 && record.hue in 0..65535)
        checkOperation(record.operationId); record.revision
    } else json.decodeFromString<BackgroundPatternRecord>(text).also(::validatePattern).revision

    private fun validatePattern(record: BackgroundPatternRecord) {
        require(record.schema == 1 && record.scope == scope && record.revision > 0)
        require(record.width == BACKGROUND_WIDTH && record.height == BACKGROUND_HEIGHT && record.format == "rgba8-srgb-opaque")
        checkOperation(record.operationId)
        listOf(record.structureIdentity, record.transported, record.normal, record.reduced, record.structure.sourceRgbaSha256).forEach(::checkHash)
        require(record.structure.algorithm.length in 1..128 && record.material.algorithm.length in 1..128)
        record.structure.seedValue()
        require(record.material.hueTurnU16 in 0..65535)
        // Historical unsupported algorithms may display verified saved pixels, but cannot generate.
        if (record.structure.algorithm == BACKGROUND_STRUCTURE_ALGORITHM && record.structure.sourceRgbaSha256 == BACKGROUND_SOURCE_SHA256) {
            require(record.structure.identitySha256() == record.structureIdentity)
        }
    }

    private fun reserve(bytes: Long, blob: Boolean = false) {
        val ceiling = if (blob) cap - 128 * 1024 else cap // Keep bounded record/journal space independent of blob churn.
        require(bytes <= ceiling)
        var used = usedBytes()
        if (used + bytes > ceiling) {
            val pinned = pinned()
            Files.list(root.resolve("objects")).use { paths -> paths.forEach { path ->
                val name = path.fileName.toString()
                val digest = name.removeSuffix(".rgba")
                if (name.endsWith(".rgba") && digest !in pinned) files.delete(path)
                else if (name.endsWith(".next")) files.delete(path)
            } }
            used = usedBytes()
        }
        if (used + bytes > ceiling || Files.getFileStore(root).usableSpace < bytes + 1024 * 1024) throw IOException("Background disk budget unavailable")
    }
    private fun pinned(): Set<String> {
        val hashes = protected.toMutableSet()
        readPattern()?.let { hashes.addAll(listOf(it.transported, it.normal, it.reduced)) }
        readCache()?.let { hashes.addAll(listOf(it.normal, it.reduced)) }
        BackgroundRecordKind.entries.forEach { kind -> readPending(kind)?.let { hashes.addAll(it.blobs) } }
        return hashes
    }
    private fun usedBytes(): Long {
        var count = 0; var bytes = 0L
        for (directory in listOf(root, root.resolve("objects"))) Files.list(directory).use { paths -> paths.forEach {
            require(++count <= 1024) { "Too many background files" }
            if (Files.isRegularFile(it)) bytes = Math.addExact(bytes, Files.size(it))
        } }
        return bytes
    }
    private fun verifyBlob(expected: String) {
        checkHash(expected)
        val path = blobPath(expected)
        require(Files.size(path) == BACKGROUND_RGBA_BYTES.toLong()) { "Invalid blob length" }
        val hash = MessageDigest.getInstance("SHA-256"); val buffer = ByteBuffer.allocate(64 * 1024)
        var position = 0L
        FileChannel.open(path, StandardOpenOption.READ).use { file ->
            while (true) {
                checkpoint()
                if (file.read(buffer) == -1) break
                buffer.flip()
                for (i in ((3 - position % 4 + 4) % 4).toInt() until buffer.limit() step 4) require(buffer[i] == (-1).toByte()) { "Nonopaque background" }
                position += buffer.remaining()
                hash.update(buffer); buffer.clear()
            }
        }
        require(backgroundHex(hash.digest()) == expected) { "Blob digest does not match" }
    }
    private fun validatePixels(bytes: ByteBuffer, expected: String) {
        require(bytes.remaining() == BACKGROUND_RGBA_BYTES)
        val input = bytes.duplicate()
        for (i in input.position() + 3 until input.limit() step 4) require(input[i] == (-1).toByte()) { "Nonopaque background" }
        require(backgroundHex(MessageDigest.getInstance("SHA-256").apply { update(input) }.digest()) == expected) { "Blob digest does not match" }
    }
    private fun checkHash(value: String) { require(value.length == 64 && value.all { it in '0'..'9' || it in 'a'..'f' }) }
    private fun checkOperation(value: String) { require(value.length in 1..64 && value.all { it.isLetterOrDigit() || it == '-' }) }
    private fun hash(bytes: ByteArray) = backgroundSha256(bytes)
    private fun blocked(kind: BackgroundRecordKind, operation: String, failure: Exception) = BackgroundSaveOutcome(kind, operation, BackgroundSaveStatus.Blocked, message = failure.message)
    companion object { const val MAX_RECORD_BYTES = 16384 }
}
