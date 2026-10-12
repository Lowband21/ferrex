package com.ferrex.android.qa

import android.app.Activity
import android.app.Instrumentation
import android.content.Intent
import android.os.Bundle
import android.os.SystemClock
import android.util.DisplayMetrics
import android.view.View
import androidx.activity.compose.setContent
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.size
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.SideEffect
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.key
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.runtime.withFrameNanos
import androidx.compose.ui.Modifier
import androidx.compose.ui.unit.dp
import coil.ImageLoader
import com.ferrex.android.BuildConfig
import com.ferrex.android.MainActivity
import com.ferrex.android.core.auth.SessionState
import com.ferrex.android.core.browse.LibraryBrowseModels
import com.ferrex.android.core.browse.LibraryMediaCard
import com.ferrex.android.core.contentaccess.ContentAccessAuthority
import com.ferrex.android.core.di.AndroidAuthDependencies
import com.ferrex.android.core.diagnostics.FerrexDiagnosticsApplication
import com.ferrex.android.core.image.BrowseImageCategory
import com.ferrex.android.core.image.ImageRequestKey
import com.ferrex.android.core.image.ImageResolution
import com.ferrex.android.core.image.MediaArtDecodeStatus
import com.ferrex.android.core.image.MediaArtImageSnapshot
import com.ferrex.android.core.image.PosterSeedDiagnostics
import com.ferrex.android.core.image.PosterSeedStatus
import com.ferrex.android.core.image.posterSeedDiagnostics
import com.ferrex.android.core.library.ServerCacheScope
import com.ferrex.android.core.mediaart.MediaArtObject
import com.ferrex.android.core.mediaart.MediaArtRequest
import com.ferrex.android.ui.components.FerrexMediaArt
import com.ferrex.android.ui.components.rememberMediaArtImageState
import com.ferrex.android.ui.components.rememberScopedImageLoader
import com.ferrex.android.ui.components.rememberVisibleImageResolutionState
import com.ferrex.android.ui.theme.FerrexTheme
import java.io.File
import java.security.MessageDigest
import java.util.UUID
import java.util.concurrent.atomic.AtomicInteger
import java.util.concurrent.atomic.AtomicReference
import org.json.JSONArray
import org.json.JSONObject

/** Test-APK-only probe. It neither establishes authority nor replaces the process service graph. */
class PosterSeedMeasurementInstrumentation : Instrumentation() {
    private data class Selection(val scope: ServerCacheScope, val session: String, val library: String,
        val card: LibraryMediaCard, val key: ImageRequestKey)
    private data class Prepared(val loader: ImageLoader, val resolution: ImageResolution.Ready)
    private data class Phase(val number: Int, val enabled: Boolean)
    private class ProbeFailure(val reason: String) : RuntimeException()
    private val prepared = AtomicReference<Prepared?>()
    private val observed = AtomicReference<MediaArtImageSnapshot?>()
    private val mounted = AtomicInteger(-1)
    private var phase by mutableStateOf<Phase?>(null)
    private var revision by mutableIntStateOf(0)
    private var sequence = "opt_in"
    private var index = 0
    private lateinit var journal: File
    private val runId = UUID.randomUUID().toString()
    private var runDeadline = Long.MAX_VALUE

    override fun onCreate(arguments: Bundle?) {
        val args = arguments ?: Bundle()
        require(args.keySet().all { it in setOf("sequence", "index") }) { "Unsupported probe argument" }
        sequence = args.getString("sequence") ?: "opt_in"
        require(sequence in setOf("opt_in", "opt_out", "paired_warm")) { "Unsupported sequence" }
        index = (args.getString("index") ?: "0").toInt()
        require(index in 0 until 96) { "Index outside bounded admitted cache window" }
        super.onCreate(arguments)
        start()
    }

    override fun onStart() {
        var outcome = "prerequisite-unavailable"
        var resultCode = Activity.RESULT_CANCELED
        try {
            runDeadline = SystemClock.elapsedRealtime() + 240_000
            check(BuildConfig.DEBUG && targetContext.packageName == "com.ferrex.android.debug")
            val activity = startActivitySync(Intent(targetContext, MainActivity::class.java)
                .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)) as MainActivity
            val services = onMain { (activity.application as FerrexDiagnosticsApplication)
                .sessionRuntime.getOrStart("Ferrex Android") }
            journal = File(targetContext.filesDir, "poster-seed052-measurements/$runId").also { directory ->
                // Refuse growth; never delete a previous measurement or another owner's files.
                val retained = directory.parentFile?.walkTopDown()?.filter(File::isFile)?.sumOf(File::length) ?: 0L
                check(retained < MAX_JOURNAL) { "Measurement journal budget exhausted" }
                check(directory.mkdirs())
            }
            val selection = awaitValue(60_000) { onMain { select(services) } }
                ?: throw ProbeFailure("current-admitted-poster-unavailable")
            val loader = onMain { services.imagePipeline.imageLoader(selection.scope) }
            // Balance is conservative: Coil cancellations are not counted by these diagnostics.
            // A historical cancellation therefore refuses attribution instead of guessing idle.
            requireProbe(awaitRetired(loader) != null, "startup-image-work-not-retired")
            onMain { activity.setContent { FerrexTheme { Probe(services, selection) } } }
            val ready = awaitValue(10_000) { prepared.get() } ?: throw ProbeFailure("manifest-not-ready")
            check(ready.loader === loader)
            // The original UI is now disposed. Its queued permits cannot authorize later sampling.
            requireProbe(awaitRetired(loader) != null, "disposed-image-work-not-retired")
            val apkSha = File(targetContext.applicationInfo.sourceDir).inputStream().use { stream ->
                val digest = MessageDigest.getInstance("SHA-256")
                val buffer = ByteArray(65_536)
                var bytes = 0L
                while (true) {
                    requireProbe(SystemClock.elapsedRealtime() < runDeadline, "run-time-limit")
                    val count = stream.read(buffer)
                    if (count < 0) break
                    bytes += count
                    requireProbe(bytes <= 134_217_728, "target-apk-hash-size-limit")
                    digest.update(buffer, 0, count)
                }
                digest.digest().hex()
            }
            val phases = when (sequence) {
                "opt_out" -> listOf(false, false)
                "paired_warm" -> listOf(false, false, true, false, true)
                else -> listOf(true, true, true)
            }
            for ((number, enabled) in phases.withIndex()) {
                requireProbe(onMain { current(services, selection, ready) }, "selection-changed")
                val before = awaitRetired(loader) ?: throw ProbeFailure("pre-window-image-work-not-retired")
                val started = SystemClock.elapsedRealtimeNanos()
                val phaseDeadline = minOf(SystemClock.elapsedRealtime() + 10_000, runDeadline)
                fun remaining() = (phaseDeadline - SystemClock.elapsedRealtime()).coerceAtLeast(0)
                onMain { observed.set(null); mounted.set(-1); phase = Phase(number, enabled) }
                requireProbe(awaitValue(remaining()) { mounted.get().takeIf { it == number } } != null, "image-not-mounted")
                awaitValue(remaining()) {
                    requireProbe(onMain { current(services, selection, ready) }, "selection-changed")
                    val stats = checkNotNull(loader.posterSeedDiagnostics())
                    val snapshot = observed.get()
                    val terminal = stats.loadSuccesses + stats.loadErrors - before.loadSuccesses - before.loadErrors
                    val seedDone = !enabled || snapshot?.let { it.seedStatus == PosterSeedStatus.Ready ||
                        it.seedStatus == PosterSeedStatus.NoResult || it.decodeStatus == MediaArtDecodeStatus.DecodeError } == true
                    stats.takeIf { terminal >= 1 && seedDone }
                } ?: throw ProbeFailure("image-or-seed-timeout")
                // Explicit recompose stimulus; observation/copy/reduction never runs per frame.
                if (enabled && number == phases.lastIndex) repeat(20) { onMain { revision++ }; Thread.sleep(16) }
                val after = awaitRetired(loader, remaining()) ?: throw ProbeFailure("post-window-image-work-not-retired")
                val snapshot = onMain { if (current(services, selection, ready)) observed.get() else null }
                val actualRequests = after.requestStarts - before.requestStarts
                val matched = onMain { current(services, selection, ready) } && actualRequests == 1L &&
                    after.loadSuccesses + after.loadErrors - before.loadSuccesses - before.loadErrors == 1L &&
                    after.fetchStarts - before.fetchStarts in 0L..1L && after.decodeStarts - before.decodeStarts in 0L..1L &&
                    after.samplingStarts - before.samplingStarts in (if (enabled) 0L..1L else 0L..0L) &&
                    after.hardwareCopyStarts - before.hardwareCopyStarts in 0L..1L && after.queueRejected == before.queueRejected
                val bounded = after.activeMaximum <= 1 && after.queueMaximum <= 8 &&
                    after.recentSamples.filter { it.sampleId > before.samplingStarts }.all {
                        it.samples <= 64 && it.copyAllocationBytes <= 1_048_576 && it.sampleBufferPayloadBytes <= 256 }
                val seed = snapshot?.posterSeedFor(selection.key, ready.resolution, ready.resolution.url)
                write(number, JSONObject().put("run_id", runId).put("phase", number).put("sequence", sequence)
                    .put("enabled", enabled).put("setup_only", sequence == "paired_warm" && number == 0)
                    .put("target_apk_sha256", apkSha).put("pid", android.os.Process.myPid())
                    .put("android_api", android.os.Build.VERSION.SDK_INT).put("display", onMain { display(activity) })
                    .put("source_fingerprint", digest(selection.scope.directoryName + "\n" + selection.key.cacheKey + "\n" + ready.resolution.url))
                    .put("matched_single_image_counts", matched).put("provisional_worker_bounds", bounded)
                    .put("retirement", "disposed old UI; balanced terminal counts; stable1s; activeSamples0")
                    .put("cache_condition", if (after.memoryHits > before.memoryHits) "observed-memory-hit" else "memory-miss; disk/network unclassified")
                    .put("decode_status", snapshot?.decodeStatus?.name ?: "baseline-unobserved")
                    .put("seed_status", snapshot?.seedStatus?.name ?: "baseline-not-requested")
                    .put("derived_seed_argb", seed?.argb ?: JSONObject.NULL).put("sampler_version", seed?.samplerVersion ?: JSONObject.NULL)
                    .put("elapsed_nanos", SystemClock.elapsedRealtimeNanos() - started)
                    .put("before", diagnostics(before)).put("after", diagnostics(after)))
                onMain { phase = null; observed.set(null) }
                requireProbe(matched, "single-image-counter-attribution-unproven")
                requireProbe(bounded, "worker-bound-exceeded")
            }
            outcome = "counts-recorded; native-paint-and-cost-acceptance-separate"
            resultCode = Activity.RESULT_OK
        } catch (error: Exception) {
            // Export only our fixed reason codes or an exception class; never transport messages.
            outcome = "incomplete-" + if (error is ProbeFailure) error.reason else error.javaClass.simpleName
            if (::journal.isInitialized) runCatching { write(15, JSONObject().put("run_id", runId).put("outcome", outcome)
                .put("matched_single_image_counts", false)) }
        } finally {
            onMain { phase = null; observed.set(null); prepared.set(null) }
            finish(resultCode, Bundle().apply { putString("run_id", runId); putString("outcome", outcome) })
        }
    }

    private fun select(services: AndroidAuthDependencies): Selection? {
        val session = services.authManager.sessionState.value as? SessionState.Authenticated ?: return null
        val scope = ServerCacheScope.from(session.serverUrl, session.user.id)
        val state = services.libraryRepository.state.value
        val library = state.selectedLibraryId ?: return null
        if (!ContentAccessAuthority.isCurrent(scope) || state.scope != scope || !ContentAccessAuthority.permits(scope, library)) return null
        val card = state.movieLibraries.firstOrNull { it.library.id == library }?.let {
            it.accessor.movieAt(index)?.let { movie -> LibraryBrowseModels.movieCard(it.library, movie) }
        } ?: state.seriesLibraries.firstOrNull { it.library.id == library }?.let {
            it.accessor.seriesAt(index)?.let { series -> LibraryBrowseModels.seriesCard(it.library, series) }
        } ?: return null
        return Selection(scope, session.sessionKey, library, card, card.imageKey ?: return null)
    }

    private fun current(services: AndroidAuthDependencies, selection: Selection, ready: Prepared): Boolean {
        val latest = select(services) ?: return false
        val displayed = prepared.get() ?: return false
        return latest.scope == selection.scope && latest.session == selection.session && latest.library == selection.library &&
            latest.card.stableKey == selection.card.stableKey && latest.key == selection.key &&
            displayed.loader === ready.loader && displayed.resolution == ready.resolution
    }

    @Composable
    private fun Probe(services: AndroidAuthDependencies, selection: Selection) {
        val authority by ContentAccessAuthority.state.collectAsState()
        val session by services.authManager.sessionState.collectAsState()
        val library by services.libraryRepository.state.collectAsState()
        val valid = authority.epoch == selection.scope.authorizationEpoch && session is SessionState.Authenticated &&
            library.scope == selection.scope && select(services)?.let { it.scope == selection.scope &&
                it.session == selection.session && it.library == selection.library &&
                it.key == selection.key && it.card.stableKey == selection.card.stableKey } == true
        if (!valid) {
            SideEffect { prepared.set(null); observed.set(null) }
            Text("Current admitted poster unavailable")
            return
        }
        val resolutions = rememberVisibleImageResolutionState(selection.scope, services.imageRepository, listOf(selection.key))
        val resolution = resolutions.resolutions[selection.key] as? ImageResolution.Ready
        val loader = rememberScopedImageLoader(services.imagePipeline, selection.scope)
        val ready = remember(loader, resolution) { if (loader != null && resolution != null) Prepared(loader, resolution) else null }
        SideEffect { prepared.set(ready) }
        val visible = phase
        Column {
            Text("Poster measurement ${visible?.number ?: "preparing"}; revision $revision")
            if (ready != null && visible != null) key(visible.number) {
                val owner = if (visible.enabled) rememberMediaArtImageState(selection.scope, ready.loader) else null
                val art = remember(selection.key) { MediaArtObject.forCategory(BrowseImageCategory.Poster,
                    MediaArtRequest(selection.key, selection.card.publicFallbackPath), "No poster") }
                FerrexMediaArt(art, ready.resolution, ready.loader, "Current admitted poster",
                    Modifier.size(56.dp, 84.dp), imageState = owner)
                val snapshot = owner?.snapshot
                SideEffect { observed.set(snapshot) }
                LaunchedEffect(visible.number) { withFrameNanos { }; withFrameNanos { }; mounted.set(visible.number) }
            }
        }
    }

    private fun awaitRetired(loader: ImageLoader, timeout: Long = 10_000): PosterSeedDiagnostics? {
        var prior: List<Long>? = null
        var unchangedSince = SystemClock.elapsedRealtime()
        return awaitValue(timeout) {
            val stats = loader.posterSeedDiagnostics() ?: return@awaitValue null
            val signature = listOf(stats.requestStarts, stats.fetchStarts, stats.decodeStarts, stats.loadSuccesses,
                stats.loadErrors, stats.samplingStarts, stats.hardwareCopyStarts, stats.queueRejected)
            val balanced = stats.requestStarts == stats.loadSuccesses + stats.loadErrors && stats.activeSamples == 0
            if (!balanced || signature != prior) { prior = signature; unchangedSince = SystemClock.elapsedRealtime() }
            stats.takeIf { balanced && SystemClock.elapsedRealtime() - unchangedSince >= 1000 }
        }
    }

    private fun diagnostics(stats: PosterSeedDiagnostics) = JSONObject()
        .put("request_starts", stats.requestStarts).put("fetch_starts", stats.fetchStarts).put("decode_starts", stats.decodeStarts)
        .put("load_successes", stats.loadSuccesses).put("memory_hits", stats.memoryHits).put("load_errors", stats.loadErrors)
        .put("sampling_starts", stats.samplingStarts).put("hardware_copy_starts", stats.hardwareCopyStarts)
        .put("active_samples", stats.activeSamples).put("active_maximum", stats.activeMaximum)
        .put("queue_maximum", stats.queueMaximum).put("queue_rejected", stats.queueRejected)
        .put("recent_samples", JSONArray(stats.recentSamples.takeLast(16).map { value -> JSONObject()
            .put("sample_id", value.sampleId).put("request_id", value.requestId).put("width", value.width).put("height", value.height)
            .put("config", value.config.take(80)).put("color_space", value.colorSpace.take(80)).put("hardware", value.hardware)
            .put("copy_allocation_bytes", value.copyAllocationBytes).put("sample_buffer_payload_bytes", value.sampleBufferPayloadBytes)
            .put("copy_nanos", value.copyNanos).put("sampling_nanos", value.samplingNanos).put("samples", value.samples).put("outcome", value.outcome.take(80)) }))

    @Suppress("DEPRECATION")
    private fun display(activity: Activity): JSONObject {
        val physical = DisplayMetrics().also { activity.windowManager.defaultDisplay.getRealMetrics(it) }
        val content = activity.findViewById<View>(android.R.id.content)
        val insets = content.rootWindowInsets
        val density = activity.resources.displayMetrics.density
        return JSONObject().put("physical_pixels", JSONArray(listOf(physical.widthPixels, physical.heightPixels)))
            .put("content_pixels", JSONArray(listOf(content.width, content.height)))
            .put("content_dp", JSONArray(listOf(content.width / density, content.height / density)))
            .put("system_insets_pixels", JSONArray(listOf(insets?.systemWindowInsetLeft ?: 0,
                insets?.systemWindowInsetTop ?: 0, insets?.systemWindowInsetRight ?: 0, insets?.systemWindowInsetBottom ?: 0)))
            .put("density_dpi", activity.resources.configuration.densityDpi)
            .put("font_scale", activity.resources.configuration.fontScale)
    }

    private fun write(number: Int, value: JSONObject) {
        check(number in 0 until 16)
        val bytes = (value.toString(2) + "\n").toByteArray()
        check(bytes.size <= 65_536)
        val retained = journal.parentFile?.walkTopDown()?.filter(File::isFile)?.sumOf(File::length) ?: 0L
        check(retained + bytes.size <= MAX_JOURNAL)
        File(journal, "$number.json").also { check(!it.exists()); it.writeBytes(bytes) }
    }

    private fun <T : Any> awaitValue(timeout: Long, value: () -> T?): T? {
        val deadline = minOf(SystemClock.elapsedRealtime() + timeout, runDeadline)
        while (SystemClock.elapsedRealtime() < deadline) { value()?.let { return it }; Thread.sleep(100) }
        return null
    }

    private fun <T> onMain(value: () -> T): T {
        var result: T? = null
        var failure: Throwable? = null
        runOnMainSync { try { result = value() } catch (error: Throwable) { failure = error } }
        failure?.let { throw it }
        @Suppress("UNCHECKED_CAST") return result as T
    }

    private fun digest(value: String) = MessageDigest.getInstance("SHA-256").digest(value.toByteArray()).hex()
    private fun requireProbe(condition: Boolean, reason: String) { if (!condition) throw ProbeFailure(reason) }
    private fun ByteArray.hex() = joinToString("") { "%02x".format(it) }
    private companion object { const val MAX_JOURNAL = 1_048_576L }
}
