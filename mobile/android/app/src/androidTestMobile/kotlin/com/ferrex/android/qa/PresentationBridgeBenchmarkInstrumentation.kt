package com.ferrex.android.qa

import android.app.Activity
import android.app.Instrumentation
import android.os.Bundle
import android.os.Looper
import android.os.SystemClock
import com.ferrex.presentation.core.Activation
import com.ferrex.presentation.core.Authority
import com.ferrex.presentation.core.BackContext
import com.ferrex.presentation.core.BackSource
import com.ferrex.presentation.core.CollectionSaveEffect
import com.ferrex.presentation.core.CollectionSaveEvent
import com.ferrex.presentation.core.DetailFacts
import com.ferrex.presentation.core.DetailKind
import com.ferrex.presentation.core.EffectResult
import com.ferrex.presentation.core.EpisodeRow
import com.ferrex.presentation.core.EpisodeScan
import com.ferrex.presentation.core.EpisodeWatch
import com.ferrex.presentation.core.FormFactor
import com.ferrex.presentation.core.ItemKey
import com.ferrex.presentation.core.ItemKind
import com.ferrex.presentation.core.NavDestination
import com.ferrex.presentation.core.NavEvent
import com.ferrex.presentation.core.Now
import com.ferrex.presentation.core.PlayIntentEffect
import com.ferrex.presentation.core.PlayIntentEvent
import com.ferrex.presentation.core.PlayTarget
import com.ferrex.presentation.core.PlaybackFacts
import com.ferrex.presentation.core.ProgressFact
import com.ferrex.presentation.core.ProgressRow
import com.ferrex.presentation.core.Readiness
import com.ferrex.presentation.core.SaveBinding
import com.ferrex.presentation.core.SaveMedia
import com.ferrex.presentation.core.SaveMediaKind
import com.ferrex.presentation.core.SectionFact
import com.ferrex.presentation.core.SectionKind
import com.ferrex.presentation.core.SectionState
import com.ferrex.presentation.core.ShellEnvelope
import com.ferrex.presentation.core.ShellIdentity
import com.ferrex.presentation.core.ShellLayout
import com.ferrex.presentation.core.ShellTab
import com.ferrex.presentation.core.ShellViewport
import com.ferrex.presentation.core.StartRequest
import com.ferrex.presentation.core.Surface
import com.ferrex.presentation.core.ViewportAnchor
import com.ferrex.presentation.core.WatchFacts
import com.ferrex.presentation.core.WatchKnowledge
import com.ferrex.presentation.ffi.CollectionSaveHandle
import com.ferrex.presentation.ffi.NavigationHandle
import com.ferrex.presentation.ffi.PlayIntentHandle
import com.ferrex.presentation.ffi.backAction
import com.ferrex.presentation.ffi.detailPageView
import com.ferrex.presentation.ffi.navigationSlot
import com.ferrex.presentation.ffi.nextEpisodeWindow
import com.ferrex.presentation.ffi.serverResumePolicy
import com.ferrex.presentation.ffi.shellEnvelopeBounded
import com.ferrex.presentation.ffi.shellEnvelopeEncode
import com.ferrex.presentation.ffi.startChoice
import java.io.File
import java.util.UUID
import org.json.JSONObject

/**
 * Test-APK-only bridge benchmark (user plan, section 2.4): the round trip of one discrete event
 * through uniffi (lower, `step` or the free function, lift) on the device's real JNA path, for
 * every crossing the Phase 1 hosts make: play-intent events, the detail-page view, a 256-row
 * next-episode window, the Back policy, one collection-save step, one navigation step, and the
 * phone shell envelope's bound and encode at 64 KiB. Each timed call runs on the main thread,
 * where hosts run controllers (user plan, section 2).
 *
 * Build: ./gradlew -Pferrex.testBuildType=benchmark :app:assembleMobileBenchmark
 *   :app:assembleMobileBenchmarkAndroidTest (the benchmark build type is not debuggable).
 * Run: adb shell am instrument -w -r -e samples 2000
 *   com.ferrex.android.benchmark.test/com.ferrex.android.qa.PresentationBridgeBenchmarkInstrumentation
 * Results arrive in the instrumentation result bundle and in a JSON journal under the target's
 * files dir (presentation-bridge-benchmark/). Budget: p95 at most 1.5 ms per event kind, on a
 * non-debuggable build (user plan, section 2.4).
 */
class PresentationBridgeBenchmarkInstrumentation : Instrumentation() {
    private var samples = DEFAULT_SAMPLES

    override fun onCreate(arguments: Bundle?) {
        val args = arguments ?: Bundle()
        require(args.keySet().all { it in setOf("samples") }) { "Unsupported benchmark argument" }
        samples = (args.getString("samples") ?: DEFAULT_SAMPLES.toString()).toInt()
        require(samples in 100..100_000) { "samples must be within 100..100000" }
        super.onCreate(arguments)
        start()
    }

    override fun onStart() {
        val result = Bundle()
        var code = Activity.RESULT_CANCELED
        val runId = UUID.randomUUID().toString()
        try {
            val handle = onMain { PlayIntentHandle() }
            val authority = Authority(account = "benchmark", server = "https://benchmark.invalid", epoch = 1u, corpusRevision = 1u)
            val media = "00000000-0000-4000-8000-000000000001"
            val ready = Readiness(networkActions = true, networkMessage = null, substrate = true)
            val row = ProgressRow(positionMs = 522_000u, durationMs = 1_440_000u, completed = false, pendingMutation = false)
            val policy = serverResumePolicy()
            fun activate(progress: ProgressFact) =
                PlayIntentEvent.Activate(Activation(authority, PlayTarget.Media(media, progress), StartRequest.Saved, ready, policy))
            val timings = linkedMapOf(
                "activate_recorded" to LongArray(samples), "activate_unread" to LongArray(samples),
                "progress_result" to LongArray(samples), "back" to LongArray(samples),
                // Baseline: one free-function call, without a handle or a controller step.
                "free_call" to LongArray(samples),
                "detail_page_view" to LongArray(samples), "next_episode_window_256" to LongArray(samples),
                "back_action" to LongArray(samples), "collection_save_open" to LongArray(samples),
                "collection_save_dismiss" to LongArray(samples), "navigation_open" to LongArray(samples),
                "navigation_back" to LongArray(samples), "envelope_bound_64k" to LongArray(samples),
                "envelope_encode_64k" to LongArray(samples),
            )
            fun <T> call(kind: String, index: Int, body: () -> T): T {
                // The hand-off to the main thread is outside the timed interval.
                val (value, elapsed) = onMain {
                    check(Looper.myLooper() == Looper.getMainLooper()) { "benchmark call is off the main thread" }
                    val started = SystemClock.elapsedRealtimeNanos()
                    val value = body()
                    value to SystemClock.elapsedRealtimeNanos() - started
                }
                if (index >= 0) timings.getValue(kind)[index] = elapsed
                return value
            }
            val facts = DetailFacts(
                kind = DetailKind.MOVIE,
                playback = PlaybackFacts.Item(ProgressFact.Recorded(row), playable = true),
                watch = WatchFacts(WatchKnowledge.Known(watched = false, serverProgress = true), pending = false,
                    manual = true, clear = true, undo = false, failedWrite = false),
                save = null, readiness = ready, policy = policy, mpv = false, recovery = emptyList(),
                sections = SectionKind.entries.map { SectionFact(it, SectionState.Available(24u)) },
            )
            val episodes = List(WINDOW_ROWS) { index ->
                EpisodeRow(UUID(0L, index.toLong() + 1).toString(), EpisodeWatch.COMPLETED)
            }
            val emptyScan = EpisodeScan(server = null, inProgress = null, unwatched = null, first = null, read = 0u)
            val saves = onMain { CollectionSaveHandle(PAGE_SIZE) }
            val saveMedia = SaveMedia(SaveMediaKind.MOVIE, media)
            val library = "00000000-0000-4000-8000-0000000000aa"
            val navigation = onMain { NavigationHandle(FormFactor.PHONE) }
            val anchor = ViewportAnchor(item = "movie:$media", index = 48u, offset = 120u)
            val detailSurface = Surface.Detail(ItemKey(ItemKind.MOVIE, media, null, library))
            val envelope = largeEnvelope()
            var caller = onMain {
                saves.step(CollectionSaveEvent.Bind(SaveBinding(authority, admin = false)), Now(0UL, 0))
                // Restored once, as the phone delivers it: every later step then crosses its Persist bytes.
                val bound = navigation.step(NavEvent.Bind(authority), Now(0UL, 0)).view!!.caller
                check(navigation.step(NavEvent.Restored(navigationSlot(), ByteArray(0)), Now(0UL, 0)).effects.isNotEmpty())
                bound
            }
            var clock = 0UL
            fun timed(kind: String, index: Int, event: PlayIntentEvent): List<PlayIntentEffect> {
                clock += 1_000UL
                val now = Now(monoUs = clock, unixMs = 0)
                // The hand-off to the main thread is outside the timed interval.
                val (step, elapsed) = onMain {
                    check(Looper.myLooper() == Looper.getMainLooper()) { "benchmark step is off the main thread" }
                    val started = SystemClock.elapsedRealtimeNanos()
                    val result = handle.step(event, now)
                    result to SystemClock.elapsedRealtimeNanos() - started
                }
                if (index >= 0) timings.getValue(kind)[index] = elapsed
                return step.effects
            }
            for (index in -WARMUP until samples) {
                timed("activate_recorded", index, activate(ProgressFact.Recorded(row)))
                val read = timed("activate_unread", index, activate(ProgressFact.Unread))
                    .filterIsInstance<PlayIntentEffect.ReadProgress>().single()
                val launched = timed("progress_result", index, PlayIntentEvent.Effect(read.op, EffectResult.Progress(ProgressFact.Recorded(row))))
                check(launched.single() is PlayIntentEffect.Launch) { "progress result did not launch" }
                timed("back", index, PlayIntentEvent.Back)
                val (_, free) = onMain {
                    val started = SystemClock.elapsedRealtimeNanos()
                    val choice = startChoice(ProgressFact.Recorded(row), policy)
                    choice to SystemClock.elapsedRealtimeNanos() - started
                }
                if (index >= 0) timings.getValue("free_call")[index] = free
                val view = call("detail_page_view", index) { detailPageView(facts) }
                check(view.actions.isNotEmpty()) { "detail page has no actions" }
                val scan = call("next_episode_window_256", index) { nextEpisodeWindow(emptyScan, episodes) }
                check(scan.scan.read == WINDOW_ROWS.toUInt()) { "next-episode window read ${scan.scan.read} rows" }
                call("back_action", index) {
                    backAction(FormFactor.PHONE, BackSource.SYSTEM, BackContext(diagnostics = false, recovery = false),
                        false, 3u, NavDestination.LIBRARIES)
                }
                clock += 1_000UL
                val opened = call("collection_save_open", index) {
                    saves.step(CollectionSaveEvent.Open(saveMedia, "Benchmark title", library), Now(clock, 0))
                }
                check(opened.effects.filterIsInstance<CollectionSaveEffect.ListDestinations>().size == 1) { "open did not list destinations" }
                // Dismiss names the chooser layer, not the listing's operation.
                val layer = opened.view?.layer?.id ?: error("open showed no chooser layer")
                val dismissed = call("collection_save_dismiss", index) { saves.step(CollectionSaveEvent.Dismiss(layer), Now(clock, 0)) }
                check(dismissed.view != null && dismissed.view?.layer == null) { "dismiss left the chooser open" }
                val pushed = call("navigation_open", index) {
                    navigation.step(NavEvent.Open(caller, detailSurface, null, anchor, null), Now(clock, 0))
                }
                check(pushed.view?.depth == 2u) { "navigation open did not push a frame" }
                val popped = call("navigation_back", index) {
                    navigation.step(NavEvent.Back(BackSource.SYSTEM, BackContext(false, false), anchor, null), Now(clock, 0))
                }
                caller = popped.view!!.caller
                val bounded = call("envelope_bound_64k", index) { shellEnvelopeBounded(envelope) }
                val bytes = call("envelope_encode_64k", index) { shellEnvelopeEncode(bounded) }
                check(bytes != null && bytes.size in MIN_ENVELOPE_BYTES..MAX_ENVELOPE_BYTES) { "envelope is ${bytes?.size} bytes" }
            }
            val journal = JSONObject().put("run_id", runId).put("samples", samples)
                .put("android_api", android.os.Build.VERSION.SDK_INT).put("device", android.os.Build.MODEL)
                .put("abi", android.os.Build.SUPPORTED_ABIS.firstOrNull()).put("budget_p95_ns", BUDGET_P95_NS)
                .put("thread", "main")
            var within = true
            for ((kind, values) in timings) {
                values.sort()
                val p50 = values[values.size / 2]
                val p95 = values[(values.size * 95 / 100).coerceAtMost(values.size - 1)]
                val p99 = values[(values.size * 99 / 100).coerceAtMost(values.size - 1)]
                within = within && p95 <= BUDGET_P95_NS
                journal.put(kind, JSONObject().put("p50_ns", p50).put("p95_ns", p95).put("p99_ns", p99).put("max_ns", values.last()))
                result.putLong("${kind}_p95_ns", p95)
            }
            journal.put("within_budget", within)
            File(targetContext.filesDir, "presentation-bridge-benchmark").apply { mkdirs() }
                .resolve("$runId.json").writeText(journal.toString(2))
            result.putString("outcome", if (within) "within-budget" else "over-budget")
            code = Activity.RESULT_OK
        } catch (error: Exception) {
            // Export only the failure class; benchmark inputs carry no private values.
            result.putString("outcome", "incomplete-" + error.javaClass.simpleName)
        } finally {
            result.putString("run_id", runId)
            finish(code, result)
        }
    }

    private fun <T> onMain(value: () -> T): T {
        var result: T? = null
        var failure: Throwable? = null
        runOnMainSync { try { result = value() } catch (error: Throwable) { failure = error } }
        failure?.let { throw it }
        @Suppress("UNCHECKED_CAST") return result as T
    }

    /**
     * A phone shell envelope just under its 64 KiB bound (I5): 30 viewport anchors with 2000-byte
     * keys, so the bound keeps every field and the encoding is the largest a host stores.
     */
    private fun largeEnvelope(): ShellEnvelope = ShellEnvelope(
        identity = ShellIdentity("https://benchmark.invalid", "benchmark", "generation-1", "server-1"),
        tab = ShellTab.MOVIES,
        movieLibraryId = "00000000-0000-4000-8000-0000000000aa", seriesLibraryId = null,
        frameRoutes = emptyList(),
        browseLayout = ShellLayout.POSTERS, collectionLayout = ShellLayout.WIDE,
        libraries = emptyList(),
        viewports = List(30) { index ->
            ShellViewport(key = "library:Movies:$index:".padEnd(2_000, 'k'), itemId = "movie:$index", index = 40u, offset = 12u)
        },
        layoutVisits = emptyList(), searchQuery = "", searchResultTab = "Movies",
    )

    private companion object {
        const val DEFAULT_SAMPLES = 2_000
        const val WARMUP = 200
        const val BUDGET_P95_NS = 1_500_000L
        const val WINDOW_ROWS = 256
        const val PAGE_SIZE = 256u
        const val MIN_ENVELOPE_BYTES = 56 * 1024
        const val MAX_ENVELOPE_BYTES = 64 * 1024
    }
}
