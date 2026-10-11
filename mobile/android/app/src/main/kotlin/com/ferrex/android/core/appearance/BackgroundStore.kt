package com.ferrex.android.core.appearance

import com.ferrex.android.core.appearance.background.*
import kotlinx.serialization.Serializable
import kotlinx.serialization.encodeToString
import kotlinx.serialization.json.*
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

@Serializable
internal data class BackgroundDisplayRecord(
    val structureIdentity: String, val selectionRevision: Long, val image: String, val material: MaterialRecipe,
    val variant: BackgroundVariant = BackgroundVariant.Normal, val bundledFallback: Boolean = false,
    val width: Int = BACKGROUND_WIDTH, val height: Int = BACKGROUND_HEIGHT,
    val bytes: Int = BACKGROUND_RGBA_BYTES, val format: String = "rgba8-srgb-opaque",
)

@Serializable
internal data class BackgroundPatternPendingRecord(
    val schema: Int = 2, val scope: String, val kind: BackgroundRecordKind = BackgroundRecordKind.Pattern,
    val operationId: String, val before: String?, val after: String, val record: String, val blobs: List<String>,
    val beforeRecord: String?, val beforeDisplay: BackgroundDisplayRecord, val beforeBlobs: List<String>,
)

enum class BackgroundManifestLocation { Before, After, Unexpected }
internal data class BackgroundPatternRecovery(
    val operationId: String, val prior: BackgroundPatternRecord?, val candidate: BackgroundPatternRecord,
    val display: BackgroundDisplayRecord?, val location: BackgroundManifestLocation, val legacy: Boolean,
    val priorUnavailable: Boolean, val bootstrap: Boolean,
)
private data class PatternPending(
    val operationId: String, val before: String?, val after: String, val record: String, val blobs: List<String>,
    val v2: BackgroundPatternPendingRecord? = null,
)

internal data class BackgroundRestore(
    val hue: BackgroundHueRecord?, val pattern: BackgroundPatternRecord?,
    val pending: List<BackgroundSaveOutcome>, val issues: List<String>, val cache: BackgroundMaterialCache? = null,
    val observedPattern: BackgroundPatternRecord? = pattern, val recovery: BackgroundPatternRecovery? = null,
    val priorUnavailable: Boolean = false, val patternWorkBlocked: Boolean = false,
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
    private var heldPattern: BackgroundPatternPendingRecord? = null
    private var heldPatternStatus = BackgroundSaveStatus.NotPublished
    // Unlink is not durable until its directory sync succeeds. Keep the complete
    // bounded journal and all dependencies even when its pathname is already gone.
    private var confirmedPattern: PatternPending? = null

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
        val observed = try { readPattern() } catch (failure: Exception) { issues.add("Pattern record: ${failure.message}"); null }
        val pending = ArrayList<BackgroundSaveOutcome>()
        try { readHuePending()?.let { pending.add(BackgroundSaveOutcome(BackgroundRecordKind.Hue, it.operationId, BackgroundSaveStatus.Uncertain, message = "Publication requires reconciliation")) } }
        catch (failure: Exception) { issues.add("Hue operation record: ${failure.message}"); pending.add(BackgroundSaveOutcome(BackgroundRecordKind.Hue, "invalid", BackgroundSaveStatus.Blocked, message = failure.message)) }
        var recovery: BackgroundPatternRecovery? = null
        var unavailable = false
        try {
            patternOperation()?.let { operation ->
                if (operation == confirmedPattern) {
                    pending.add(BackgroundSaveOutcome(BackgroundRecordKind.Pattern, operation.operationId, BackgroundSaveStatus.Durable,
                        revision = decodePattern(operation.record).revision, message = "Saved; operation cleanup remains"))
                } else {
                    recovery = recovery(operation)
                    unavailable = recovery!!.priorUnavailable
                    pending.add(BackgroundSaveOutcome(BackgroundRecordKind.Pattern, operation.operationId, BackgroundSaveStatus.Uncertain,
                        message = if (unavailable) "Prior preview unavailable; exact operation requires checking" else "Publication requires reconciliation; prior preview retained"))
                    if (unavailable) issues.add("Prior preview unavailable; bundled fallback required")
                    else if (recovery!!.legacy) issues.add("Legacy operation did not record its original preview; verified prior selection used")
                    if (recovery!!.location == BackgroundManifestLocation.Unexpected) issues.add("Unexpected selection manifest; pattern work held")
                }
            }
        } catch (failure: Exception) {
            unavailable = true
            issues.add("Pattern operation record: ${failure.message}")
            pending.add(BackgroundSaveOutcome(BackgroundRecordKind.Pattern, "invalid", BackgroundSaveStatus.Blocked, message = failure.message))
        }
        val displaySelection = if (unavailable) null else recovery?.let { it.prior ?: if (it.bootstrap) BackgroundWorker.defaultRecord(scope).copy(revision = 0) else null } ?: observed
        val cache = try { readCache()?.takeIf { it.selectionRevision == displaySelection?.revision && it.structureIdentity == displaySelection.structureIdentity &&
            (recovery == null || it.material.hueTurnU16 == (hue?.hue ?: 0)) } }
        catch (failure: Exception) { issues.add("Material cache: ${failure.message}"); null }
        return BackgroundRestore(hue, displaySelection, pending, issues, cache, observed, recovery, unavailable,
            unavailable || recovery?.location == BackgroundManifestLocation.Unexpected || issues.any { it.startsWith("Pattern record:") })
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
        check(blobAdmissionAllowed()) { "Pattern recovery dependencies unavailable; blob work held" }
        val temporary = root.resolve("objects/$expected.next")
        reserve(BACKGROUND_RGBA_BYTES.toLong(), blob = true, temporary = temporary)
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
            publishHue(operationId, json.encodeToString(record), record.revision)
        } catch (failure: Exception) { blocked(BackgroundRecordKind.Hue, operationId, failure) }
    }

    fun commitPattern(record: BackgroundPatternRecord, expectedRevision: Long, defaultWithoutTransport: Boolean = false,
        beforeDisplay: BackgroundDisplayRecord? = null): BackgroundSaveOutcome {
        owned()
        return try {
            validatePattern(record)
            require(record.revision == Math.addExact(expectedRevision, 1))
            cleanupConfirmedPattern()?.let { return BackgroundSaveOutcome(BackgroundRecordKind.Pattern, record.operationId,
                BackgroundSaveStatus.Blocked, message = "Previous saved pattern cleanup remains: $it") }
            readPatternPending()?.let { return BackgroundSaveOutcome(BackgroundRecordKind.Pattern, record.operationId, BackgroundSaveStatus.Blocked, message = "Pattern journal requires reconciliation") }
            val held = heldPattern
            if (held != null && held.operationId != record.operationId) {
                return BackgroundSaveOutcome(BackgroundRecordKind.Pattern, record.operationId, BackgroundSaveStatus.Blocked, message = "Exact pattern operation requires reconciliation")
            }
            val after = json.encodeToString(record)
            val prepared = if (held?.operationId == record.operationId) {
                require(held.record == after) { "Original pattern operation changed" }; held
            } else {
                val beforeBytes = readRecordBytes(BackgroundRecordKind.Pattern)
                val prior = beforeBytes?.let { decodePattern(text(it)) }
                require((prior?.revision ?: 0) == expectedRevision) { "Selection revision changed" }
                if (prior == null) require(defaultWithoutTransport && isBootstrap(record)) { "User Use requires a prior selection" }
                val display = beforeDisplay ?: if (prior == null) defaultDisplay() else throw IllegalArgumentException("Actual displayed image is required")
                validateDisplay(display, prior)
                verifyBlob(display.image)
                val blobs = listOf(record.normal, record.reduced) + if (defaultWithoutTransport && isBootstrap(record)) emptyList() else listOf(record.transported)
                blobs.distinct().forEach(::verifyBlob)
                BackgroundPatternPendingRecord(scope = scope, operationId = record.operationId, before = beforeBytes?.let(::hash),
                    after = hash(after.toByteArray()), record = after, blobs = blobs.distinct(), beforeRecord = beforeBytes?.let(::text),
                    beforeDisplay = display, beforeBlobs = priorPins(prior, display).sorted()).also {
                    validatePatternPending(it); require(json.encodeToString(it).toByteArray().size <= MAX_PATTERN_JOURNAL_BYTES)
                }
            }
            heldPattern = prepared
            publishPattern(prepared)
        } catch (failure: Exception) { blocked(BackgroundRecordKind.Pattern, record.operationId, failure) }
    }

    /** Derived cache has no authority or operation journal; failure cannot block a hue or Use. */
    fun cacheMaterial(cache: BackgroundMaterialCache, expectedHue: Int, expectedPatternOperation: String? = null, current: () -> Boolean = { true }) {
        owned()
        val state = restore()
        check(!state.patternWorkBlocked) { "Pattern recovery is blocked" }
        require(state.recovery?.operationId == expectedPatternOperation) { "Pattern recovery identity changed" }
        val selection = state.pattern ?: return
        require(cache.scope == scope && cache.schema == 1 && selection.revision == cache.selectionRevision && selection.structureIdentity == cache.structureIdentity)
        require((readHue()?.hue ?: 0) == expectedHue && cache.material.hueTurnU16 == expectedHue)
        listOf(cache.normal, cache.reduced).forEach(::verifyBlob)
        check(current()) { "Material target changed" }
        writeSmall(root.resolve("material-cache.json"), json.encodeToString(cache).toByteArray(), "cache:publish", current)
    }

    fun reconcile(kind: BackgroundRecordKind, operationId: String, retry: Boolean,
        beforeDisplay: BackgroundDisplayRecord? = null): BackgroundSaveOutcome {
        owned()
        if (kind == BackgroundRecordKind.Hue) return reconcileHue(operationId, retry)
        val diskPending = try { readPatternPending() } catch (failure: Exception) { return blocked(kind, operationId, failure) }
        return try {
            confirmedPattern?.takeIf { it.operationId == operationId }?.let { confirmed ->
                require(diskPending == null || diskPending == confirmed) { "Cleanup journal identity changed" }
                require(readRecordBytes(kind)?.let(::hash) == confirmed.after) { "Saved manifest identity changed" }
                val cleanup = if (retry) cleanupConfirmedPattern() else "Saved; operation cleanup remains"
                return BackgroundSaveOutcome(kind, operationId, BackgroundSaveStatus.Durable, decodePattern(confirmed.record).revision, cleanup)
            }
            var pending = diskPending ?: heldPattern?.let(::pending) ?: return BackgroundSaveOutcome(kind, operationId, BackgroundSaveStatus.Blocked, message = "Operation is not pending")
            require(pending.operationId == operationId) { "Operation identity changed" }
            val actual = readRecordBytes(kind)?.let(::hash)
            if (actual != pending.after && actual != pending.before) return BackgroundSaveOutcome(kind, operationId, BackgroundSaveStatus.Blocked, message = "Unexpected manifest identity; preserving both generations")
            if (!retry) return BackgroundSaveOutcome(kind, operationId,
                if (readPatternPending() == null && heldPatternStatus == BackgroundSaveStatus.NotPublished && actual == pending.before) BackgroundSaveStatus.NotPublished else BackgroundSaveStatus.Uncertain,
                message = if (actual == pending.after) "Exact operation is visible; durability is unconfirmed" else "Prior record is visible; explicit retry of the exact operation is available")
            val after = decodePattern(pending.record)
            require(pending.before != null || isBootstrap(after)) { "Invalid legacy null prior" }
            pending.blobs.forEach(::verifyBlob)
            if (actual == pending.before && pending.v2 == null) {
                val priorBytes = readRecordBytes(kind)
                val prior = priorBytes?.let { decodePattern(text(it)) }
                require(after.revision == (prior?.revision ?: 0) + 1)
                val display = beforeDisplay ?: legacyDisplay(prior)
                validateDisplay(display, prior); verifyBlob(display.image)
                val upgraded = BackgroundPatternPendingRecord(scope = scope, operationId = pending.operationId, before = pending.before,
                    after = pending.after, record = pending.record, blobs = pending.blobs, beforeRecord = priorBytes?.let(::text),
                    beforeDisplay = display, beforeBlobs = priorPins(prior, display).sorted())
                validatePatternPending(upgraded)
                heldPattern = upgraded; heldPatternStatus = BackgroundSaveStatus.Uncertain
                writePatternJournal(upgraded, "Pattern:upgrade")
                pending = pending(upgraded)
            } else if (readPatternPending() == null) {
                writePatternJournal(requireNotNull(pending.v2), "Pattern:journal")
            }
            if (actual == pending.before) writeRecord(kind, pending.record.toByteArray())
            files.syncDirectory(root, "Pattern:finalize")
            finishPattern(pending, after.revision)
        } catch (failure: IllegalArgumentException) { blocked(kind, operationId, failure) }
        catch (failure: Exception) { BackgroundSaveOutcome(kind, operationId, BackgroundSaveStatus.Uncertain, message = failure.message) }
    }

    private fun reconcileHue(operationId: String, retry: Boolean): BackgroundSaveOutcome { return try {
        val kind = BackgroundRecordKind.Hue
        val pending = readHuePending() ?: return BackgroundSaveOutcome(kind, operationId, BackgroundSaveStatus.Blocked, message = "Operation is not pending")
        require(pending.operationId == operationId) { "Operation identity changed" }
        val actual = readRecordBytes(kind)?.let(::hash)
        if (actual != pending.after && actual != pending.before) return BackgroundSaveOutcome(kind, operationId, BackgroundSaveStatus.Blocked, message = "Unexpected manifest identity; preserving both generations")
        if (!retry) return BackgroundSaveOutcome(kind, operationId, BackgroundSaveStatus.Uncertain, message = if (actual == pending.after) "Exact operation is visible; durability is unconfirmed" else "Prior record is visible; exact operation can be retried")
        if (actual == pending.before) writeRecord(kind, pending.record.toByteArray())
        files.syncDirectory(root, "Hue:finalize")
        val cleanup = runCatching { removeJournal(kind) }.exceptionOrNull()?.message
        BackgroundSaveOutcome(kind, operationId, BackgroundSaveStatus.Durable, revisionOf(kind, pending.record), cleanup)
    } catch (failure: Exception) { BackgroundSaveOutcome(BackgroundRecordKind.Hue, operationId, BackgroundSaveStatus.Uncertain, message = failure.message) } }

    private fun publishHue(operationId: String, record: String, revision: Long): BackgroundSaveOutcome {
        val kind = BackgroundRecordKind.Hue
        checkOperation(operationId)
        val existing = readHuePending()
        if (existing != null) return BackgroundSaveOutcome(kind, existing.operationId, BackgroundSaveStatus.Blocked, message = "Independent Hue journal requires reconciliation")
        val pending = BackgroundPendingRecord(scope = scope, kind = kind, operationId = operationId,
            before = readRecordBytes(kind)?.let(::hash), after = hash(record.toByteArray()), record = record, blobs = emptyList())
        var attempted = false
        return try {
            writeSmall(journalPath(kind), json.encodeToString(pending).toByteArray(), "Hue:journal")
            attempted = true
            writeRecord(kind, record.toByteArray()); files.syncDirectory(root, "Hue:publish")
            val cleanup = runCatching { removeJournal(kind) }.exceptionOrNull()?.message
            BackgroundSaveOutcome(kind, operationId, BackgroundSaveStatus.Durable, revision, cleanup)
        } catch (failure: Exception) { BackgroundSaveOutcome(kind, operationId, if (attempted) BackgroundSaveStatus.Uncertain else BackgroundSaveStatus.NotPublished, message = failure.message) }
    }

    private fun publishPattern(prepared: BackgroundPatternPendingRecord): BackgroundSaveOutcome {
        val actual = readRecordBytes(BackgroundRecordKind.Pattern)?.let(::hash)
        if (actual != prepared.before) return BackgroundSaveOutcome(BackgroundRecordKind.Pattern, prepared.operationId, BackgroundSaveStatus.Blocked, message = "Prior manifest identity changed")
        var attempted = false
        return try {
            writePatternJournal(prepared, "Pattern:journal")
            attempted = true
            writeRecord(BackgroundRecordKind.Pattern, prepared.record.toByteArray())
            files.syncDirectory(root, "Pattern:publish")
            finishPattern(pending(prepared), decodePattern(prepared.record).revision)
        } catch (failure: Exception) {
            heldPatternStatus = if (attempted) BackgroundSaveStatus.Uncertain else BackgroundSaveStatus.NotPublished
            BackgroundSaveOutcome(BackgroundRecordKind.Pattern, prepared.operationId, heldPatternStatus, message = failure.message)
        }
    }
    private fun finishPattern(operation: PatternPending, revision: Long): BackgroundSaveOutcome {
        confirmedPattern = operation; heldPattern = null
        val cleanup = cleanupConfirmedPattern()
        return BackgroundSaveOutcome(BackgroundRecordKind.Pattern, operation.operationId, BackgroundSaveStatus.Durable, revision, cleanup)
    }
    private fun cleanupConfirmedPattern(): String? {
        val confirmed = confirmedPattern ?: return null
        return try {
            val visible = readPatternPending()
            require(visible == null || visible == confirmed) { "Cleanup journal identity changed" }
            require(readRecordBytes(BackgroundRecordKind.Pattern)?.let(::hash) == confirmed.after) { "Saved manifest identity changed" }
            removeJournal(BackgroundRecordKind.Pattern)
            confirmedPattern = null
            null
        } catch (failure: Exception) { failure.message ?: "Saved pattern cleanup failed" }
    }
    private fun writePatternJournal(record: BackgroundPatternPendingRecord, phase: String) =
        writeSmall(journalPath(BackgroundRecordKind.Pattern), json.encodeToString(record).toByteArray(), phase, maximum = MAX_PATTERN_JOURNAL_BYTES)

    private fun writeRecord(kind: BackgroundRecordKind, bytes: ByteArray) = writeSmall(recordPath(kind), bytes, null)
    private fun writeSmall(path: Path, bytes: ByteArray, syncPhase: String?, current: () -> Boolean = { true }, maximum: Int = MAX_RECORD_BYTES) {
        require(bytes.size <= maximum)
        val temporary = path.resolveSibling(path.fileName.toString() + ".next")
        reserve(bytes.size.toLong(), temporary = temporary)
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
    private fun readSmall(path: Path, maximum: Int = MAX_RECORD_BYTES): ByteArray? {
        if (!Files.exists(path)) return null
        require(Files.size(path) in 1..maximum.toLong()) { "Record exceeds bounds" }
        return Files.readAllBytes(path)
    }
    private fun readHue(): BackgroundHueRecord? = readRecordBytes(BackgroundRecordKind.Hue)?.let {
        json.decodeFromString<BackgroundHueRecord>(text(it)).also { record ->
            require(record.schema == 1 && record.scope == scope && record.revision > 0 && record.hue in 0..65535)
            checkOperation(record.operationId)
        }
    }
    private fun readPattern(): BackgroundPatternRecord? = readRecordBytes(BackgroundRecordKind.Pattern)?.let {
        decodePattern(text(it))
    }
    private fun readCache(): BackgroundMaterialCache? = readSmall(root.resolve("material-cache.json"))?.let {
        json.decodeFromString<BackgroundMaterialCache>(text(it)).also { record ->
            require(record.schema == 1 && record.scope == scope && record.selectionRevision > 0)
            listOf(record.structureIdentity, record.normal, record.reduced).forEach(::checkHash)
            require(record.material.hueTurnU16 in 0..65535)
        }
    }
    private fun readHuePending(): BackgroundPendingRecord? = readSmall(journalPath(BackgroundRecordKind.Hue))?.let {
        json.decodeFromString<BackgroundPendingRecord>(text(it)).also { record ->
            require(record.schema == 1 && record.scope == scope && record.kind == BackgroundRecordKind.Hue && record.blobs.isEmpty())
            checkOperation(record.operationId); record.before?.let(::checkHash); checkHash(record.after)
            require(hash(record.record.toByteArray()) == record.after)
            revisionOf(BackgroundRecordKind.Hue, record.record)
            require(json.decodeFromString<BackgroundHueRecord>(record.record).operationId == record.operationId)
        }
    }
    private fun pending(record: BackgroundPatternPendingRecord) = PatternPending(record.operationId, record.before, record.after, record.record, record.blobs, record)
    private fun readPatternPending(): PatternPending? = readSmall(journalPath(BackgroundRecordKind.Pattern), MAX_PATTERN_JOURNAL_BYTES)?.let { bytes ->
        val value = text(bytes)
        when (Json.parseToJsonElement(value).jsonObject.getValue("schema").jsonPrimitive.int) {
            1 -> json.decodeFromString<BackgroundPendingRecord>(value).also { record ->
                require(record.scope == scope && record.kind == BackgroundRecordKind.Pattern && record.blobs.size <= 3)
                validateAfter(record.operationId, record.before, record.after, record.record, record.blobs)
            }.let { PatternPending(it.operationId, it.before, it.after, it.record, it.blobs) }
            2 -> json.decodeFromString<BackgroundPatternPendingRecord>(value).also(::validatePatternPending).let(::pending)
            else -> error("Unsupported pattern journal schema")
        }
    }
    private fun patternOperation() = readPatternPending() ?: confirmedPattern ?: heldPattern?.takeIf { heldPatternStatus == BackgroundSaveStatus.Uncertain }?.let(::pending)
    private fun validateAfter(operation: String, before: String?, after: String, record: String, blobs: List<String>) {
        checkOperation(operation); before?.let(::checkHash); checkHash(after)
        require(record.toByteArray().size <= MAX_RECORD_BYTES && hash(record.toByteArray()) == after)
        require(blobs.size <= 3 && blobs.size == blobs.toSet().size); blobs.forEach(::checkHash)
        val pattern = decodePattern(record)
        require(pattern.operationId == operation && blobs.all { it in patternPins(pattern) } && pattern.normal in blobs && pattern.reduced in blobs)
        require(pattern.transported in blobs || isBootstrap(pattern)) { "Candidate transport is required" }
    }
    private fun validatePatternPending(record: BackgroundPatternPendingRecord) {
        require(record.schema == 2 && record.scope == scope && record.kind == BackgroundRecordKind.Pattern)
        validateAfter(record.operationId, record.before, record.after, record.record, record.blobs)
        val prior = record.beforeRecord?.let { require(it.toByteArray().size <= MAX_RECORD_BYTES && hash(it.toByteArray()) == record.before); decodePattern(it) }
        val after = decodePattern(record.record)
        if (prior == null) require(record.before == null && isBootstrap(after)) { "Prior record is required" }
        else require(record.before != null && after.revision == Math.addExact(prior.revision, 1))
        validateDisplay(record.beforeDisplay, prior)
        require(record.beforeBlobs.size <= 4 && record.beforeBlobs.size == record.beforeBlobs.toSet().size && record.beforeBlobs.toSet() == priorPins(prior, record.beforeDisplay))
        require((record.beforeBlobs + record.blobs).toSet().size <= 7)
    }
    private fun validateDisplay(display: BackgroundDisplayRecord, prior: BackgroundPatternRecord?) {
        val expected = prior ?: BackgroundWorker.defaultRecord(scope).copy(revision = 0)
        require(display.structureIdentity == expected.structureIdentity && display.selectionRevision == expected.revision)
        require(display.width == BACKGROUND_WIDTH && display.height == BACKGROUND_HEIGHT && display.bytes == BACKGROUND_RGBA_BYTES && display.format == "rgba8-srgb-opaque")
        checkHash(display.image); require(display.material.hueTurnU16 in 0..65535 && display.material.algorithm.length in 1..128)
        if (display.bundledFallback || prior == null) require(display.image == (if (display.variant == BackgroundVariant.Normal) DEFAULT_NORMAL else DEFAULT_REDUCED) && display.material == MaterialRecipe.create(0))
    }
    private fun defaultDisplay() = BackgroundDisplayRecord(BackgroundWorker.defaultRecord(scope).structureIdentity, 0, DEFAULT_NORMAL, MaterialRecipe.create(0))
    private fun legacyDisplay(prior: BackgroundPatternRecord?): BackgroundDisplayRecord {
        if (prior == null) return defaultDisplay()
        val cache = runCatching { readCache()?.takeIf { it.selectionRevision == prior.revision && it.structureIdentity == prior.structureIdentity &&
            it.material.hueTurnU16 == (readHue()?.hue ?: 0) && runCatching { verifyBlob(it.normal) }.isSuccess } }.getOrNull()
        return BackgroundDisplayRecord(prior.structureIdentity, prior.revision, cache?.normal ?: prior.normal, cache?.material ?: prior.material)
    }
    private fun recovery(operation: PatternPending): BackgroundPatternRecovery {
        val raw = readRecordBytes(BackgroundRecordKind.Pattern)
        val actual = raw?.let(::hash)
        val location = when (actual) { operation.before -> BackgroundManifestLocation.Before; operation.after -> BackgroundManifestLocation.After; else -> BackgroundManifestLocation.Unexpected }
        val candidate = decodePattern(operation.record)
        val bootstrap = operation.before == null && isBootstrap(candidate)
        val prior = operation.v2?.beforeRecord?.let(::decodePattern) ?: if (operation.v2 == null && operation.before != null && location == BackgroundManifestLocation.Before) raw?.let { decodePattern(text(it)) } else null
        if (prior != null) require(candidate.revision == Math.addExact(prior.revision, 1))
        val display = operation.v2?.beforeDisplay ?: if (prior != null || bootstrap) legacyDisplay(prior) else null
        return BackgroundPatternRecovery(operation.operationId, prior, candidate, display, location, operation.v2 == null, prior == null && !bootstrap, bootstrap)
    }
    private fun patternPins(record: BackgroundPatternRecord) = setOf(record.transported, record.normal, record.reduced)
    private fun priorPins(record: BackgroundPatternRecord?, display: BackgroundDisplayRecord) = (record?.let(::patternPins) ?: emptySet()) + display.image
    private fun isBootstrap(record: BackgroundPatternRecord) = record == BackgroundWorker.defaultRecord(scope)
    private fun decodePattern(value: String): BackgroundPatternRecord {
        require(value.toByteArray().size <= MAX_RECORD_BYTES); checkDepth(value)
        return json.decodeFromString<BackgroundPatternRecord>(value).also(::validatePattern)
    }
    private fun text(bytes: ByteArray) = bytes.decodeToString(throwOnInvalidSequence = true).also(::checkDepth)
    private fun checkDepth(value: String) {
        var depth = 0; var quoted = false; var escaped = false
        for (char in value) {
            if (quoted) { if (escaped) escaped = false else if (char == '\\') escaped = true else if (char == '"') quoted = false }
            else when (char) { '"' -> quoted = true; '{', '[' -> { depth++; require(depth <= 8) { "Record nesting exceeds bounds" } }; '}', ']' -> { depth--; require(depth >= 0) } }
        }
        require(!quoted && depth == 0) { "Malformed record nesting" }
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

    private fun reserve(bytes: Long, blob: Boolean = false, temporary: Path) {
        val ceiling = if (blob) cap - METADATA_RESERVE_BYTES else cap // Keep bounded record/journal space independent of blob churn.
        require(bytes <= ceiling)
        var used = usedBytes()
        if (used + bytes > ceiling && blobAdmissionAllowed()) {
            // Derived cache is optional. Current displayed-image and journal/IO pins remain.
            if (blob && readCache() != null) { files.delete(root.resolve("material-cache.json")); files.syncDirectory(root, "cache:retire") }
            val pinned = pinned()
            Files.list(root.resolve("objects")).use { paths -> paths.forEach { path ->
                val name = path.fileName.toString(); val digest = name.removeSuffix(".rgba")
                if (name.endsWith(".rgba") && digest !in pinned) files.delete(path)
                else if (name.endsWith(".next")) files.delete(path)
            } }
            used = usedBytes()
        }
        if (used + bytes > ceiling || Files.getFileStore(root).usableSpace < bytes + 1024 * 1024) throw IOException("Background disk budget unavailable")
        val entries = listOf(root, root.resolve("objects")).sumOf { directory -> Files.list(directory).use { it.count() } }
        require(entries + (if (Files.exists(temporary)) 0 else 1) <= 1024) { "Too many background files" }
    }
    private fun blobAdmissionAllowed(): Boolean = try {
        readPattern() // A corrupt selection manifest cannot authorize pruning/admission either.
        val operation = patternOperation()
        operation == null || recovery(operation).let { !it.priorUnavailable && it.location != BackgroundManifestLocation.Unexpected }
    } catch (_: Exception) { false }
    private fun pinned(): Set<String> {
        val hashes = protected.toMutableSet()
        readPattern()?.let { hashes.addAll(patternPins(it)) }
        readCache()?.let { hashes.addAll(listOf(it.normal, it.reduced)) }
        readPatternPending()?.let { operation ->
            hashes.addAll(operation.blobs)
            if (operation.v2 != null) hashes.addAll(operation.v2.beforeBlobs)
            else recovery(operation).prior?.let { hashes.addAll(patternPins(it)) }
        }
        heldPattern?.let { hashes.addAll(it.blobs); hashes.addAll(it.beforeBlobs) }
        confirmedPattern?.let { operation ->
            hashes.addAll(operation.blobs)
            operation.v2?.let { hashes.addAll(it.beforeBlobs) }
        }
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
    companion object {
        const val MAX_RECORD_BYTES = 16384
        const val MAX_PATTERN_JOURNAL_BYTES = 64 * 1024
        const val METADATA_RESERVE_BYTES = 512L * 1024
    }
}
