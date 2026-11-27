package com.ferrex.android.core.diagnostics

import kotlinx.serialization.encodeToString
import kotlinx.serialization.json.Json
import java.io.File
import java.nio.charset.StandardCharsets
import java.util.zip.ZipEntry
import java.util.zip.ZipOutputStream

class DiagnosticsExportBuilder(
    private val files: DiagnosticsFiles,
    private val crashStore: CrashRetentionStore,
    private val clockMillis: () -> Long = { System.currentTimeMillis() },
) {
    fun build(snapshot: DiagnosticsSnapshot): File {
        files.exportDir.mkdirs()
        val generatedAt = clockMillis()
        val logEntries = DiagnosticLog.recentEntries()
        val playbackEntries = DiagnosticLog.recentEntries(DiagnosticLog.MAX_PLAYBACK_ENTRIES, DiagnosticLog.Source.Playback)
        val crashes = crashStore.retainedCrashFiles().sortedBy { it.name }
        val zipEntries = buildList {
            add("manifest.json")
            add("diagnostics.txt")
            add("logs/diagnostic-log.txt")
            add("logs/playback-log.txt")
            crashes.forEach { crash -> add("crashes/${crash.name}") }
        }
        val manifest = DiagnosticsBundleManifest(
            generatedAtEpochMs = generatedAt,
            snapshot = snapshot.copy(generatedAtEpochMs = generatedAt),
            retainedLogCount = logEntries.size + playbackEntries.size,
            retainedCrashFiles = crashes.map { crash ->
                RetainedCrashDiagnosticsFile(
                    name = crash.name,
                    sizeBytes = crash.length(),
                    lastModifiedEpochMs = crash.lastModified(),
                )
            },
            files = zipEntries,
        )
        val target = uniqueExportFile(generatedAt)
        ZipOutputStream(target.outputStream().buffered()).use { zip ->
            zip.putText("manifest.json", JSON.encodeToString(manifest))
            zip.putText("diagnostics.txt", renderHumanSummary(manifest))
            zip.putText("logs/diagnostic-log.txt", DiagnosticLog.render(logEntries))
            zip.putText("logs/playback-log.txt", DiagnosticLog.render(playbackEntries))
            crashes.forEach { crash ->
                zip.putText("crashes/${crash.name}", crash.readText())
            }
        }
        pruneOldExports(keep = target)
        return target
    }

    /** Exports are shared right after they are built; keep [keep] and only the newest few before it. */
    private fun pruneOldExports(keep: File) {
        files.exportDir
            .listFiles { file -> file.isFile && file.name.startsWith(EXPORT_PREFIX) && file.extension == "zip" }
            .orEmpty()
            .filter { it.canonicalFile != keep.canonicalFile }
            .sortedWith(compareByDescending<File> { it.lastModified() }.thenByDescending { it.name })
            .drop(MAX_RETAINED_EXPORTS - 1)
            .forEach { runCatching { it.delete() } }
    }

    private fun renderHumanSummary(manifest: DiagnosticsBundleManifest): String = DiagnosticsRedactor.redactText(
        buildString {
            appendLine("Ferrex Android diagnostics export")
            appendLine("generatedAtEpochMs=${manifest.generatedAtEpochMs}")
            appendLine("applicationId=${manifest.snapshot.app.applicationId}")
            appendLine("versionName=${manifest.snapshot.app.versionName}")
            appendLine("buildType=${manifest.snapshot.app.buildType ?: "unknown"}")
            appendLine("flavor=${manifest.snapshot.app.flavor ?: "unknown"}")
            appendLine("serverConfigured=${manifest.snapshot.server.configured}")
            appendLine("serverOrigin=${manifest.snapshot.server.canonicalOrigin ?: "unknown"}")
            appendLine("serverHash=${manifest.snapshot.server.canonicalUrlHash ?: "none"}")
            appendLine("accessTokenPresent=${manifest.snapshot.auth.accessTokenPresent}")
            appendLine("refreshTokenPresent=${manifest.snapshot.auth.refreshTokenPresent}")
            appendLine("sessionPresent=${manifest.snapshot.auth.sessionPresent}")
            appendLine("deviceSessionPresent=${manifest.snapshot.auth.deviceSessionPresent}")
            appendLine("userIdHash=${manifest.snapshot.auth.userIdHash ?: "none"}")
            appendLine("requiresPinSetup=${manifest.snapshot.auth.requiresPinSetup}")
            appendLine("retainedLogCount=${manifest.retainedLogCount}")
            appendLine("retainedCrashFiles=${manifest.retainedCrashFiles.size}")
            appendLine("playbackEntryCount=${manifest.snapshot.playback.retainedEntryCount}")
            appendLine("playbackWarningCount=${manifest.snapshot.playback.warningCount}")
            appendLine("playbackErrorCount=${manifest.snapshot.playback.errorCount}")
            manifest.snapshot.display?.let { display ->
                appendLine("displayPresent=${display.defaultDisplayPresent}")
                appendLine("displayHdrTypes=${display.hdrTypes.joinToString()}")
                appendLine("windowColorMode=${display.windowColorMode ?: "unknown"}")
            }
            manifest.snapshot.cache?.library?.let { library ->
                appendLine("libraryScope=${library.scopeDirectoryName}")
                appendLine("libraryBytes=${library.approximateBytes}")
                appendLine("cachedMovieBatchFiles=${library.cachedMovieBatchFiles}")
                appendLine("cachedSeriesBundleFiles=${library.cachedSeriesBundleFiles}")
                appendLine("libraryQuarantineFiles=${library.quarantineFileCount}")
            }
            manifest.snapshot.cache?.image?.let { image ->
                appendLine("imageBytes=${image.approximateBytes}")
                appendLine("imageManifestFiles=${image.manifestEntryFiles}")
                appendLine("imageManifestReady=${image.manifestStatus.readyCount}")
                appendLine("imageManifestPending=${image.manifestStatus.pendingCount}")
                appendLine("imageManifestFailed=${image.manifestStatus.failedCount}")
                appendLine("imageManifestStale=${image.manifestStatus.staleCount}")
                appendLine("imageManifestCorrupt=${image.manifestStatus.corruptCount}")
                appendLine("imageCoilBlobBytes=${image.coilBlobBytes}")
                appendLine("imageQuarantineFiles=${image.quarantineFileCount}")
                appendLine("imageQuarantineReasonFiles=${image.quarantineReasonFileCount}")
                appendLine("imageLastQuarantineEpochMs=${image.lastQuarantineEpochMs ?: "none"}")
                image.lastManifestBatch?.let { batch ->
                    appendLine("imageLastManifestOutcome=${batch.lastOutcome ?: "unknown"}")
                    appendLine("imageLastManifestKind=${batch.lastKind ?: "unknown"}")
                    appendLine("imageLastManifestRequestEpochMs=${batch.lastRequestEpochMs ?: "none"}")
                    appendLine("imageLastManifestSuccessEpochMs=${batch.lastSuccessEpochMs ?: "none"}")
                    appendLine("imageLastManifestFailureEpochMs=${batch.lastFailureEpochMs ?: "none"}")
                    appendLine("imageLastManifestRetryEpochMs=${batch.lastRetryEpochMs ?: "none"}")
                    appendLine("imageLastManifestRequestedKeys=${batch.lastRequestedKeyCount}")
                    appendLine("imageLastManifestResponseRecords=${batch.lastResponseRecordCount}")
                    appendLine("imageLastManifestReadyRecords=${batch.lastReadyCount}")
                    appendLine("imageLastManifestPendingRecords=${batch.lastPendingCount}")
                    appendLine("imageLastManifestFailedRecords=${batch.lastFailedCount}")
                    appendLine("imageLastManifestFailureKind=${batch.lastFailureKind ?: "none"}")
                    appendLine("imageLastManifestFailureClassification=${batch.lastFailureClassification ?: "none"}")
                    appendLine("imageLastManifestFailureHttpCode=${batch.lastFailureHttpCode ?: "none"}")
                }
            }
            appendLine()
            appendLine("Files:")
            manifest.files.forEach { appendLine("- $it") }
        },
    )

    private fun uniqueExportFile(timestampMs: Long): File {
        val base = "$EXPORT_PREFIX${timestampMs.toString().padStart(13, '0')}"
        var candidate = File(files.exportDir, "$base.zip")
        var index = 1
        while (candidate.exists()) {
            candidate = File(files.exportDir, "$base-$index.zip")
            index += 1
        }
        return candidate
    }

    private fun ZipOutputStream.putText(name: String, text: String) {
        val entry = ZipEntry(name).apply { time = 0L }
        putNextEntry(entry)
        write(DiagnosticsRedactor.redactText(text).toByteArray(StandardCharsets.UTF_8))
        closeEntry()
    }

    companion object {
        private const val EXPORT_PREFIX = "ferrex-diagnostics-"
        private const val MAX_RETAINED_EXPORTS = 3
        private val JSON = Json {
            prettyPrint = true
            encodeDefaults = true
        }
    }
}
