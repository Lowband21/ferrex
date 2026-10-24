package com.ferrex.android.core.library

import com.ferrex.android.core.contentaccess.ContentAccessAuthority

import android.content.Context
import java.io.File
import java.io.FileInputStream
import java.io.FileOutputStream
import java.io.IOException
import java.io.StringWriter
import java.nio.ByteBuffer
import java.nio.ByteOrder
import java.nio.channels.FileChannel
import java.nio.file.AtomicMoveNotSupportedException
import java.nio.file.Files
import java.nio.file.LinkOption
import java.nio.file.NoSuchFileException
import java.nio.file.StandardCopyOption
import java.nio.file.attribute.BasicFileAttributes
import java.util.Properties
import java.util.concurrent.ConcurrentHashMap
import java.util.concurrent.atomic.AtomicInteger
import java.util.concurrent.atomic.AtomicLong

/** Requested paths were checked after this clear; a later sync may populate them again. */
data class CacheClearReadback(
    val scope: ServerCacheScope,
    val libraryId: String? = null,
    val checkedTargets: Int = 0,
    val remainingTargets: Int = 0,
    val failedDeletes: Int = 0,
    val hadCachedData: Boolean = false,
    val rejected: Boolean = false,
    private val targets: List<Pair<File, Boolean>> = emptyList(),
) {
    val complete: Boolean get() = !rejected && remainingTargets == 0 && failedDeletes == 0

    fun and(other: CacheClearReadback): CacheClearReadback = copy(
        checkedTargets = checkedTargets + other.checkedTargets,
        remainingTargets = remainingTargets + other.remainingTargets,
        failedDeletes = failedDeletes + other.failedDeletes,
        hadCachedData = hadCachedData || other.hadCachedData,
        rejected = rejected || other.rejected || scope != other.scope ||
            (libraryId != null && other.libraryId != null && libraryId != other.libraryId),
        targets = targets + other.targets,
    )

    internal fun rechecked(): CacheClearReadback = copy(
        // Keep any earlier failed/partial result and also reject a target that
        // was repopulated while the other parts of this clear were running.
        remainingTargets = maxOf(remainingTargets, targets.count { (file, scopeMarkerAllowed) ->
            cacheTargetRemains(file, scopeMarkerAllowed)
        }),
    )
}

/** An uninspectable path is unconfirmed, rather than evidence that its payload is absent. */
internal fun cacheTargetRemains(target: File, scopeMarkerAllowed: Boolean = false): Boolean = try {
    val path = target.toPath()
    val attributes = Files.readAttributes(path, BasicFileAttributes::class.java, LinkOption.NOFOLLOW_LINKS)
    if (scopeMarkerAllowed && attributes.isDirectory) {
        Files.newDirectoryStream(path).use { children -> children.any {
            it.fileName.toString() != "scope.properties" ||
                !Files.isRegularFile(it, LinkOption.NOFOLLOW_LINKS)
        } }
    } else true
} catch (_: NoSuchFileException) {
    false
} catch (_: IOException) {
    true
} catch (_: SecurityException) {
    true
}

internal fun checkedCacheClear(
    scope: ServerCacheScope,
    target: File,
    libraryId: String? = null,
    scopeMarkerAllowed: Boolean = false,
    remove: () -> Boolean,
): CacheClearReadback {
    val existed = cacheTargetRemains(target)
    val deleted = remove()
    val remains = cacheTargetRemains(target)
    return CacheClearReadback(scope, libraryId, checkedTargets = 1,
        remainingTargets = if (remains) 1 else 0, failedDeletes = if (!deleted && remains) 1 else 0,
        hadCachedData = existed, targets = listOf(target to scopeMarkerAllowed))
}

/**
 * Atomic disk layout for server/user-scoped library metadata and payloads.
 *
 * Layout:
 * library_cache/v1/scopes/<scope>/
 *   scope.properties
 *   libraries/list.fb
 *   libraries/<library-id>/movies/versions.properties
 *   libraries/<library-id>/movies/batches/<batch-id>.fb
 *   libraries/<library-id>/series/versions.properties
 *   libraries/<library-id>/series/bundles/<series-id>.fb
 *   metadata/stale-offline.properties
 *   images/
 *   search/
 *   quarantine/<payload>.fb + <payload>.properties
 */
class LibraryDiskCache(
    private val rootDir: File,
) {
    init {
        rootDir.mkdirs()
    }

    /** Test-visible I/O tallies; this class is final, so tests read these instead of subclassing. */
    internal val ioCounters = LibraryDiskCacheIoCounters()

    private val generationRoot: String = rootDir.absoluteFile.normalize().path

    /**
     * In-process change stamp for one library's movie batches or series bundles.
     *
     * Every method below that changes those payload files (writes, deletes, quarantines,
     * selected-library and whole-scope clears) advances it after touching disk, in a
     * `finally` so a partly failed write or clear still counts as a change. A caller may
     * therefore reuse an accessor it built from these files for as long as the stamp it read
     * before building is still current. Clears that bypass [LibraryRepository] (for example
     * the connection-reset clear) are covered because the stamp lives here. Stamps are
     * process-wide per cache root, so separate instances over one root stay coherent;
     * nothing else in the process writes these directories.
     */
    internal fun payloadGeneration(scope: ServerCacheScope, libraryId: String, kind: CachedPayloadKind): Long = maxOf(
        generationStamps[PayloadGenerationKey(generationRoot, scope.directoryName)] ?: 0L,
        generationStamps[PayloadGenerationKey(generationRoot, scope.directoryName, safeName(libraryId), kind)] ?: 0L,
    )

    private fun advancePayloadGeneration(scope: ServerCacheScope, libraryId: String?, kind: CachedPayloadKind?) {
        val key = PayloadGenerationKey(generationRoot, scope.directoryName, libraryId?.let(::safeName), kind)
        // Stamps come from one sequence and only move forward, so a stale stamp never reappears.
        generationStamps.merge(key, generationSequence.incrementAndGet(), ::maxOf)
    }

    private inline fun <T> advancingGeneration(scope: ServerCacheScope, libraryId: String, kind: CachedPayloadKind, change: () -> T): T =
        try { change() } finally { advancePayloadGeneration(scope, libraryId, kind) }

    fun writeLibraryList(scope: ServerCacheScope, bytes: ByteArray) {
        check(ContentAccessAuthority.isCurrent(scope)) { "Content access verification required" }
        ensureScope(scope)
        writeBytesAtomically(libraryListFile(scope), bytes)
    }

    fun readLibraryList(scope: ServerCacheScope): CachedPayload<Unit>? {
        if (!ContentAccessAuthority.isCurrent(scope)) return null
        val file = libraryListFile(scope)
        if (!file.exists()) return null
        return CachedPayload(Unit, 0L, file, memoryMap(file))
    }

    fun quarantineLibraryList(scope: ServerCacheScope, reason: String): File? {
        val file = libraryListFile(scope)
        if (!file.exists()) return null
        return quarantineFile(scope, category = "libraries", libraryId = "list", itemId = "metadata", file = file, reason = reason)
    }

    fun cachedMovieBatchVersions(scope: ServerCacheScope, libraryId: String): Map<Int, Long> =
        if (ContentAccessAuthority.permits(scope, libraryId)) readVersions(movieVersionsFile(scope, libraryId)).mapKeysNotNull { key -> key.toIntOrNull() } else emptyMap()

    fun writeMovieBatch(scope: ServerCacheScope, libraryId: String, batchId: Int, version: Long, bytes: ByteArray) {
        check(ContentAccessAuthority.permits(scope, libraryId)) { "Library is outside verified account scope" }
        advancingGeneration(scope, libraryId, CachedPayloadKind.MovieBatches) {
            ensureScope(scope)
            writeBytesAtomically(movieBatchFile(scope, libraryId, batchId), bytes)
            val versions = cachedMovieBatchVersions(scope, libraryId).toMutableMap()
            versions[batchId] = version
            writeVersions(movieVersionsFile(scope, libraryId), versions.mapKeys { it.key.toString() })
        }
    }

    fun readMovieBatchPayloads(scope: ServerCacheScope, libraryId: String): List<CachedPayload<Int>> {
        if (!ContentAccessAuthority.permits(scope, libraryId)) return emptyList()
        ioCounters.payloadListings.incrementAndGet()
        val versions = cachedMovieBatchVersions(scope, libraryId)
        val dir = movieBatchDir(scope, libraryId)
        if (!dir.exists()) return emptyList()
        return dir.listFiles { file -> file.isFile && file.extension == "fb" }
            ?.mapNotNull { file ->
                val batchId = file.nameWithoutExtension.toIntOrNull() ?: return@mapNotNull null
                CachedPayload(batchId, versions[batchId] ?: 0L, file, memoryMap(file))
            }
            ?.sortedBy { it.id }
            .orEmpty()
    }

    fun deleteMovieBatches(scope: ServerCacheScope, libraryId: String, batchIds: Collection<Int>) {
        if (!ContentAccessAuthority.permits(scope, libraryId)) return
        if (batchIds.isEmpty()) return
        advancingGeneration(scope, libraryId, CachedPayloadKind.MovieBatches) {
            val versions = cachedMovieBatchVersions(scope, libraryId).toMutableMap()
            batchIds.forEach { batchId ->
                movieBatchFile(scope, libraryId, batchId).delete()
                versions.remove(batchId)
            }
            writeVersions(movieVersionsFile(scope, libraryId), versions.mapKeys { it.key.toString() })
        }
    }

    fun quarantineMovieBatch(scope: ServerCacheScope, libraryId: String, batchId: Int, reason: String): File? {
        if (!ContentAccessAuthority.permits(scope, libraryId)) return null
        val file = movieBatchFile(scope, libraryId, batchId)
        if (!file.exists()) return null
        return advancingGeneration(scope, libraryId, CachedPayloadKind.MovieBatches) {
            val quarantined = quarantineFile(scope, "movie-batch", libraryId, batchId.toString(), file, reason)
            deleteMovieBatches(scope, libraryId, listOf(batchId))
            quarantined
        }
    }

    fun cachedSeriesBundleVersions(scope: ServerCacheScope, libraryId: String): Map<String, Long> =
        if (ContentAccessAuthority.permits(scope, libraryId)) readVersions(seriesVersionsFile(scope, libraryId)) else emptyMap()

    fun writeSeriesBundle(scope: ServerCacheScope, libraryId: String, seriesId: String, version: Long, bytes: ByteArray) =
        writeSeriesBundles(scope, libraryId, listOf(SeriesBundleWrite(seriesId, version, bytes)))

    /**
     * Writes each bundle file, then records every written version with one versions.properties
     * read-modify-write instead of one fsynced rewrite per bundle. If a later bundle fails
     * (I/O or a revoked grant), the versions of the files already written are still recorded,
     * matching the former per-bundle writes.
     */
    fun writeSeriesBundles(scope: ServerCacheScope, libraryId: String, bundles: List<SeriesBundleWrite>) {
        check(ContentAccessAuthority.permits(scope, libraryId)) { "Library is outside verified account scope" }
        if (bundles.isEmpty()) return
        advancingGeneration(scope, libraryId, CachedPayloadKind.SeriesBundles) {
            ensureScope(scope)
            val versionsFile = seriesVersionsFile(scope, libraryId)
            val versions = readVersions(versionsFile).toMutableMap()
            var written = false
            try {
                for (bundle in bundles) {
                    check(ContentAccessAuthority.permits(scope, libraryId)) { "Library is outside verified account scope" }
                    writeBytesAtomically(seriesBundleFile(scope, libraryId, bundle.seriesId), bundle.bytes)
                    versions[bundle.seriesId] = bundle.version
                    written = true
                }
            } finally {
                if (written) writeVersions(versionsFile, versions)
            }
        }
    }

    fun readSeriesBundlePayloads(scope: ServerCacheScope, libraryId: String): List<CachedPayload<String>> {
        if (!ContentAccessAuthority.permits(scope, libraryId)) return emptyList()
        ioCounters.payloadListings.incrementAndGet()
        val versions = cachedSeriesBundleVersions(scope, libraryId)
        val dir = seriesBundleDir(scope, libraryId)
        if (!dir.exists()) return emptyList()
        return dir.listFiles { file -> file.isFile && file.extension == "fb" }
            ?.map { file -> CachedPayload(file.nameWithoutExtension, versions[file.nameWithoutExtension] ?: 0L, file, memoryMap(file)) }
            ?.sortedBy { it.id }
            .orEmpty()
    }

    fun deleteSeriesBundles(scope: ServerCacheScope, libraryId: String, seriesIds: Collection<String>) {
        if (!ContentAccessAuthority.permits(scope, libraryId)) return
        if (seriesIds.isEmpty()) return
        advancingGeneration(scope, libraryId, CachedPayloadKind.SeriesBundles) {
            val versions = cachedSeriesBundleVersions(scope, libraryId).toMutableMap()
            seriesIds.forEach { seriesId ->
                seriesBundleFile(scope, libraryId, seriesId).delete()
                versions.remove(seriesId)
            }
            writeVersions(seriesVersionsFile(scope, libraryId), versions)
        }
    }

    fun quarantineSeriesBundle(scope: ServerCacheScope, libraryId: String, seriesId: String, reason: String): File? {
        if (!ContentAccessAuthority.permits(scope, libraryId)) return null
        val file = seriesBundleFile(scope, libraryId, seriesId)
        if (!file.exists()) return null
        return advancingGeneration(scope, libraryId, CachedPayloadKind.SeriesBundles) {
            val quarantined = quarantineFile(scope, "series-bundle", libraryId, seriesId, file, reason)
            deleteSeriesBundles(scope, libraryId, listOf(seriesId))
            quarantined
        }
    }

    fun markStaleOffline(scope: ServerCacheScope, libraryId: String?, message: String) {
        ensureScope(scope)
        val properties = Properties().apply {
            setProperty("state", "stale-offline")
            setProperty("library_id", libraryId.orEmpty())
            setProperty("message", message)
            setProperty("updated_at_millis", System.currentTimeMillis().toString())
        }
        writePropertiesAtomically(staleOfflineFile(scope), properties)
    }

    fun staleOfflineMetadataExists(scope: ServerCacheScope): Boolean = staleOfflineFile(scope).exists()

    fun clearSelectedLibrary(scope: ServerCacheScope, libraryId: String): CacheClearReadback {
        val target = libraryDir(scope, libraryId)
        return try {
            checkedCacheClear(scope, target, libraryId) { target.deleteRecursively() }
        } finally {
            advancePayloadGeneration(scope, libraryId, CachedPayloadKind.MovieBatches)
            advancePayloadGeneration(scope, libraryId, CachedPayloadKind.SeriesBundles)
        }
    }

    fun clearAllForScope(scope: ServerCacheScope): CacheClearReadback {
        val target = scopeDir(scope)
        return try {
            val readback = checkedCacheClear(scope, target, scopeMarkerAllowed = true) { target.deleteRecursively() }
            ensureScope(scope)
            readback
        } finally {
            advancePayloadGeneration(scope, libraryId = null, kind = null)
        }
    }

    fun debugScopeDir(scope: ServerCacheScope): File {
        ensureScope(scope)
        return scopeDir(scope)
    }

    fun diagnosticSnapshot(scope: ServerCacheScope): LibraryDiskCacheDiagnostics {
        if (!ContentAccessAuthority.isCurrent(scope)) return LibraryDiskCacheDiagnostics(
            scopeDirectoryName = scope.directoryName, relativeScopePath = "library_cache/v1/scopes/${scope.directoryName}",
            approximateBytes = 0, libraryListPresent = false, libraryDirectoryCount = 0,
            cachedMovieBatchFiles = 0, cachedSeriesBundleFiles = 0, quarantineFileCount = 0, staleOfflineMarkerPresent = false,
        )
        ensureScope(scope)
        val scoped = scopeDir(scope)
        val files = scoped.walkTopDown().filter { it.isFile }.toList()
        val libraryRoot = librariesDir(scope)
        val libraryDirectories = libraryRoot.listFiles { file -> file.isDirectory }?.size ?: 0
        return LibraryDiskCacheDiagnostics(
            scopeDirectoryName = scope.directoryName,
            relativeScopePath = "library_cache/v1/scopes/${scope.directoryName}",
            approximateBytes = files.sumOf { it.length() },
            libraryListPresent = libraryListFile(scope).exists(),
            libraryDirectoryCount = libraryDirectories,
            cachedMovieBatchFiles = files.count { file -> file.extension == "fb" && file.parentFile?.name == "batches" },
            cachedSeriesBundleFiles = files.count { file -> file.extension == "fb" && file.parentFile?.name == "bundles" },
            quarantineFileCount = files.count { file -> file.extension == "fb" && file.parentFile?.name == "quarantine" },
            staleOfflineMarkerPresent = staleOfflineFile(scope).exists(),
        )
    }

    fun quarantinedFiles(scope: ServerCacheScope): List<File> {
        if (!ContentAccessAuthority.isCurrent(scope)) return emptyList()
        val dir = quarantineDir(scope)
        return dir.listFiles { file -> file.isFile && file.extension == "fb" }?.toList().orEmpty()
    }

    private fun ensureScope(scope: ServerCacheScope) {
        val dir = scopeDir(scope)
        dir.mkdirs()
        val marker = File(dir, "scope.properties")
        if (!marker.exists()) {
            val properties = Properties().apply {
                setProperty("canonical_server_url", scope.canonicalServerUrl)
                setProperty("user_id", scope.userId.orEmpty())
            }
            writePropertiesAtomically(marker, properties)
        }
    }

    private fun scopeDir(scope: ServerCacheScope): File = File(rootDir, "v1/scopes/${scope.directoryName}")

    private fun librariesDir(scope: ServerCacheScope): File = File(scopeDir(scope), "libraries")

    private fun libraryListFile(scope: ServerCacheScope): File = File(librariesDir(scope), "list.fb")

    private fun libraryDir(scope: ServerCacheScope, libraryId: String): File = File(librariesDir(scope), safeName(libraryId))

    private fun movieDir(scope: ServerCacheScope, libraryId: String): File = File(libraryDir(scope, libraryId), "movies")

    private fun movieBatchDir(scope: ServerCacheScope, libraryId: String): File = File(movieDir(scope, libraryId), "batches")

    private fun movieBatchFile(scope: ServerCacheScope, libraryId: String, batchId: Int): File =
        File(movieBatchDir(scope, libraryId), "$batchId.fb")

    private fun movieVersionsFile(scope: ServerCacheScope, libraryId: String): File = File(movieDir(scope, libraryId), "versions.properties")

    private fun seriesDir(scope: ServerCacheScope, libraryId: String): File = File(libraryDir(scope, libraryId), "series")

    private fun seriesBundleDir(scope: ServerCacheScope, libraryId: String): File = File(seriesDir(scope, libraryId), "bundles")

    private fun seriesBundleFile(scope: ServerCacheScope, libraryId: String, seriesId: String): File =
        File(seriesBundleDir(scope, libraryId), "${safeName(seriesId)}.fb")

    private fun seriesVersionsFile(scope: ServerCacheScope, libraryId: String): File = File(seriesDir(scope, libraryId), "versions.properties")

    private fun metadataDir(scope: ServerCacheScope): File = File(scopeDir(scope), "metadata")

    private fun staleOfflineFile(scope: ServerCacheScope): File = File(metadataDir(scope), "stale-offline.properties")

    private fun quarantineDir(scope: ServerCacheScope): File = File(scopeDir(scope), "quarantine")

    private fun quarantineFile(
        scope: ServerCacheScope,
        category: String,
        libraryId: String,
        itemId: String,
        file: File,
        reason: String,
    ): File {
        ensureScope(scope)
        val dir = quarantineDir(scope).also { it.mkdirs() }
        val target = File(
            dir,
            "${System.currentTimeMillis()}-${safeName(category)}-${safeName(libraryId)}-${safeName(itemId)}.fb",
        )
        moveFile(file, target)
        val properties = Properties().apply {
            setProperty("category", category)
            setProperty("library_id", libraryId)
            setProperty("item_id", itemId)
            setProperty("reason", reason)
            setProperty("created_at_millis", System.currentTimeMillis().toString())
        }
        writePropertiesAtomically(File(dir, "${target.name}.properties"), properties)
        return target
    }

    private fun memoryMap(file: File): ByteBuffer {
        if (file.length() <= 0L) throw IOException("Cache file is empty: ${file.name}")
        ioCounters.payloadFilesMapped.incrementAndGet()
        FileInputStream(file).use { input ->
            val channel = input.channel
            return channel.map(FileChannel.MapMode.READ_ONLY, 0, channel.size())
                .order(ByteOrder.LITTLE_ENDIAN)
        }
    }

    private fun readVersions(file: File): Map<String, Long> {
        if (!file.exists()) return emptyMap()
        val properties = Properties()
        FileInputStream(file).use { properties.load(it) }
        return properties.stringPropertyNames().mapNotNull { key ->
            val version = properties.getProperty(key).toLongOrNull() ?: return@mapNotNull null
            key to version
        }.toMap()
    }

    private fun writeVersions(file: File, versions: Map<String, Long>) {
        ioCounters.versionsWrites.incrementAndGet()
        val properties = Properties()
        versions.toSortedMap().forEach { (id, version) -> properties.setProperty(id, version.toString()) }
        writePropertiesAtomically(file, properties)
    }

    private fun writePropertiesAtomically(file: File, properties: Properties) {
        val writer = StringWriter()
        properties.store(writer, null)
        writeBytesAtomically(file, writer.toString().toByteArray(Charsets.UTF_8))
    }

    private fun writeBytesAtomically(file: File, bytes: ByteArray) {
        file.parentFile?.mkdirs()
        val tmp = File(file.parentFile, ".${file.name}.${System.nanoTime()}.tmp")
        FileOutputStream(tmp).use { output ->
            output.write(bytes)
            output.fd.sync()
        }
        moveFile(tmp, file)
    }

    private fun moveFile(source: File, target: File) {
        target.parentFile?.mkdirs()
        try {
            Files.move(
                source.toPath(),
                target.toPath(),
                StandardCopyOption.ATOMIC_MOVE,
                StandardCopyOption.REPLACE_EXISTING,
            )
        } catch (_: AtomicMoveNotSupportedException) {
            Files.move(source.toPath(), target.toPath(), StandardCopyOption.REPLACE_EXISTING)
        }
    }

    private fun safeName(value: String): String = value.replace(Regex("[^A-Za-z0-9._-]"), "_")

    private fun <K> Map<String, Long>.mapKeysNotNull(transform: (String) -> K?): Map<K, Long> =
        entries.mapNotNull { (key, value) -> transform(key)?.let { it to value } }.toMap()

    /** A library's payload set, or the whole scope when [libraryDirectoryName] and [kind] are null. */
    private data class PayloadGenerationKey(
        val root: String,
        val scopeDirectoryName: String,
        val libraryDirectoryName: String? = null,
        val kind: CachedPayloadKind? = null,
    )

    companion object {
        private val generationSequence = AtomicLong()
        private val generationStamps = ConcurrentHashMap<PayloadGenerationKey, Long>()

        fun fromContext(context: Context): LibraryDiskCache = LibraryDiskCache(File(context.filesDir, "library_cache"))
    }
}

internal enum class CachedPayloadKind { MovieBatches, SeriesBundles }

/** One fetched series bundle to persist; [bytes] is the fetch response that contains it. */
class SeriesBundleWrite(val seriesId: String, val version: Long, val bytes: ByteArray)

internal class LibraryDiskCacheIoCounters {
    /** Per-library payload directory listings (each one maps and parses every file in it). */
    val payloadListings = AtomicInteger()
    val payloadFilesMapped = AtomicInteger()
    /** Atomic, fsynced rewrites of a versions.properties file. */
    val versionsWrites = AtomicInteger()
}

data class LibraryDiskCacheDiagnostics(
    val scopeDirectoryName: String,
    val relativeScopePath: String,
    val approximateBytes: Long,
    val libraryListPresent: Boolean,
    val libraryDirectoryCount: Int,
    val cachedMovieBatchFiles: Int,
    val cachedSeriesBundleFiles: Int,
    val quarantineFileCount: Int,
    val staleOfflineMarkerPresent: Boolean,
)

data class CachedPayload<T>(
    val id: T,
    val version: Long,
    val file: File,
    val bytes: ByteBuffer,
)
