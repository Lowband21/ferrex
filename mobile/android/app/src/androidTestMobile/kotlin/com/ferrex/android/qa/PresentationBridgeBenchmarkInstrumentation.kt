package com.ferrex.android.qa

import android.app.Activity
import android.app.Instrumentation
import android.os.Bundle
import android.os.Looper
import android.os.SystemClock
import android.util.Log
import com.ferrex.presentation.core.Activation
import com.ferrex.presentation.core.Authority
import com.ferrex.presentation.core.Availability
import com.ferrex.presentation.core.BackContext
import com.ferrex.presentation.core.BackSource
import com.ferrex.presentation.core.CollectionSaveEffect
import com.ferrex.presentation.core.CollectionSaveEvent
import com.ferrex.presentation.core.DetailFacts
import com.ferrex.presentation.core.DetailKind
import com.ferrex.presentation.core.DetailPageEvent
import com.ferrex.presentation.core.EffectResult
import com.ferrex.presentation.core.EpisodeRow
import com.ferrex.presentation.core.EpisodeScan
import com.ferrex.presentation.core.EpisodeWatch
import com.ferrex.presentation.core.FormFactor
import com.ferrex.presentation.core.ItemKey
import com.ferrex.presentation.core.ItemKind
import com.ferrex.presentation.core.NavEffect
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
import com.ferrex.presentation.core.ShellFrameRoute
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
import com.ferrex.presentation.ffi.DetailPageHandle
import com.ferrex.presentation.ffi.NavStep
import com.ferrex.presentation.ffi.NavigationHandle
import com.ferrex.presentation.ffi.PlayIntentHandle
import com.ferrex.presentation.ffi.backAction
import com.ferrex.presentation.ffi.detailPageView
import com.ferrex.presentation.ffi.navigationSlot
import com.ferrex.presentation.ffi.navigationStoredFrames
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
 * phone shell envelope's bound and encode at 64 KiB. Phase 1b adds the detail page's Show and
 * Activate steps, a navigation step on a full stored stack (phone and TV form factors) and the
 * stored-frame decode the Android navigation host runs on every Persist. The `action_` rows time
 * what one user action crosses on the phone, as one interval. Each timed call runs on the main
 * thread, where hosts run controllers (user plan, section 2).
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
                // Typical sizes beside the bounds: a full stored stack's 16 routes and 12 viewports
                // (about 8 KiB), and one season's 32 episode rows.
                "envelope_bound_typical" to LongArray(samples), "envelope_encode_typical" to LongArray(samples),
                "next_episode_window_32" to LongArray(samples),
                "detail_page_show" to LongArray(samples), "detail_page_activate" to LongArray(samples),
                "navigation_open_deep" to LongArray(samples), "navigation_back_deep" to LongArray(samples),
                "navigation_stored_frames_16" to LongArray(samples),
                "tv_navigation_open_deep" to LongArray(samples), "tv_navigation_back_deep" to LongArray(samples),
                // One user action as the phone host crosses it: a detail page change projects the
                // page and shows it to the page's and the watch record's controllers; an Open or a
                // Back steps navigation and decodes the stored frames of its Persist.
                "action_detail_page_change" to LongArray(samples), "action_navigation_open" to LongArray(samples),
                "action_navigation_back" to LongArray(samples),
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
            fun factsAt(progress: ProgressRow) = DetailFacts(
                kind = DetailKind.MOVIE,
                playback = PlaybackFacts.Item(ProgressFact.Recorded(progress), playable = true),
                watch = WatchFacts(WatchKnowledge.Known(watched = false, serverProgress = true), pending = false,
                    manual = true, clear = true, undo = false, failedWrite = false),
                save = null, readiness = ready, policy = policy, mpv = false, recovery = emptyList(),
                sections = SectionKind.entries.map { SectionFact(it, SectionState.Available(24u)) },
            )
            val facts = factsAt(row)
            val episodes = List(WINDOW_ROWS) { index ->
                EpisodeRow(1u, index.toUInt(), UUID(0L, index.toLong() + 1).toString(), EpisodeWatch.COMPLETED)
            }
            val season = episodes.take(SEASON_ROWS)
            val emptyScan = EpisodeScan(server = null, inProgress = null, unwatched = null, first = null, read = 0u)
            val saves = onMain { CollectionSaveHandle(PAGE_SIZE) }
            val saveMedia = SaveMedia(SaveMediaKind.MOVIE, media)
            val library = "00000000-0000-4000-8000-0000000000aa"
            val navigation = onMain { NavigationHandle(FormFactor.PHONE) }
            val anchor = ViewportAnchor(item = "movie:$media", index = 48u, offset = 120u)
            val detailSurface = Surface.Detail(ItemKey(ItemKind.MOVIE, media, null, library))
            val envelope = largeEnvelope()
            val typical = typicalEnvelope()
            val pages = onMain { Triple(DetailPageHandle(), DetailPageHandle(), DetailPageHandle()) }
            // Two facts whose views differ (the resume position), so every Show is a new revision.
            val shownFacts = listOf(factsAt(row), factsAt(row.copy(positionMs = 582_000u)))
            val deepPhone = onMain { deepStack(FormFactor.PHONE, authority) }
            val deepTv = onMain { deepStack(FormFactor.TV, authority) }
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
            Log.i(TAG, "setup done")
            for (index in -WARMUP until samples) {
                if (index % 100 == 0) Log.i(TAG, "iteration $index")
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
                val typicalBounded = call("envelope_bound_typical", index) { shellEnvelopeBounded(typical) }
                val typicalBytes = call("envelope_encode_typical", index) { shellEnvelopeEncode(typicalBounded) }
                check(typicalBytes != null && typicalBytes.size in 6 * 1024..10 * 1024) { "typical envelope is ${typicalBytes?.size} bytes" }
                call("next_episode_window_32", index) { nextEpisodeWindow(emptyScan, season) }
                val shown = shownFacts[(index + WARMUP) % 2]
                val page = call("detail_page_show", index) { pages.first.step(DetailPageEvent.Show(shown), Now(clock, 0)) }
                val tap = page.view?.actions?.firstOrNull { it.availability is Availability.Enabled } ?: error("detail page showed no enabled action")
                val activated = call("detail_page_activate", index) {
                    pages.first.step(DetailPageEvent.Activate(page.revision, tap.kind), Now(clock, 0))
                }
                check(activated.effects.isNotEmpty()) { "a tap on the current view did nothing" }
                call("action_detail_page_change", index) {
                    detailPageView(shown)
                    pages.second.step(DetailPageEvent.Show(shown), Now(clock, 0))
                    pages.third.step(DetailPageEvent.Show(shown), Now(clock, 0))
                }
                val timedStep = { kind: String, step: () -> NavStep -> call(kind, index, step) }
                val persisted = deepPhone.open { timedStep("navigation_open_deep", it) }
                call("navigation_stored_frames_16", index) { navigationStoredFrames(persisted) }
                    .also { check(it.size == MAX_STORED_FRAMES) { "stored stack holds ${it.size} frames" } }
                deepPhone.back { timedStep("navigation_back_deep", it) }
                deepTv.open { timedStep("tv_navigation_open_deep", it) }
                deepTv.back { timedStep("tv_navigation_back_deep", it) }
                // Already on the main thread inside one timed interval: the step runs directly.
                call("action_navigation_open", index) { navigationStoredFrames(deepPhone.open { it() }) }
                call("action_navigation_back", index) { navigationStoredFrames(deepPhone.back { it() }) }
            }
            Log.i(TAG, "loop done")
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
            Log.i(TAG, "journal written")
            code = Activity.RESULT_OK
        } catch (error: Exception) {
            // Export only the failure class; benchmark inputs carry no private values.
            result.putString("outcome", "incomplete-" + error.javaClass.simpleName)
            Log.w(TAG, "incomplete", error)
        } finally {
            result.putString("run_id", runId)
            Log.i(TAG, "finishing $code")
            finish(code, result)
        }
    }

    /**
     * A navigation controller holding the most frames a host stores (the root plus the newest 15)
     * and one more live, so each Open or Back above it changes and re-persists the stored stack.
     * Anchor and focus keys are near the 1 KiB key bound, so Persist carries the largest stack.
     */
    private class DeepStack(private val handle: NavigationHandle, private var caller: com.ferrex.presentation.core.CallerToken) {
        private var clock = 1_000_000UL
        private val anchor = ViewportAnchor(item = "movie:".padEnd(1_000, 'a'), index = 48u, offset = 120u)
        private val focus = "cards|".padEnd(1_000, 'f')
        private val surface = Surface.Detail(ItemKey(ItemKind.MOVIE, "00000000-0000-4000-8000-0000000000ff", null, LIBRARY))

        /** Opens a detail on top, the step run by [run]; the Persist bytes it crossed. */
        fun open(run: (() -> NavStep) -> NavStep): ByteArray = persisted(
            run { handle.step(NavEvent.Open(caller, surface, null, anchor, focus), Now(++clock, 0)) },
            depth = DEEP_DEPTH + 1u,
        )

        /** Back from that detail, the step run by [run]; the Persist bytes it crossed. */
        fun back(run: (() -> NavStep) -> NavStep): ByteArray = persisted(
            run { handle.step(NavEvent.Back(BackSource.SYSTEM, BackContext(false, false), anchor, focus), Now(++clock, 0)) },
            depth = DEEP_DEPTH,
        )

        private fun persisted(nav: NavStep, depth: UInt): ByteArray {
            val view = nav.view ?: error("navigation step changed no view")
            check(view.depth == depth) { "navigation depth ${view.depth}, expected $depth" }
            caller = view.caller
            return nav.effects.filterIsInstance<NavEffect.Persist>().singleOrNull()?.bytes ?: error("navigation step persisted nothing")
        }
    }

    private fun deepStack(form: FormFactor, authority: Authority): DeepStack {
        val handle = NavigationHandle(form)
        var caller = handle.step(NavEvent.Bind(authority), Now(0UL, 0)).view!!.caller
        check(handle.step(NavEvent.Restored(navigationSlot(), ByteArray(0)), Now(0UL, 0)).effects.isNotEmpty())
        for (frame in 1u until DEEP_DEPTH) {
            val item = ItemKey(ItemKind.MOVIE, UUID(0L, frame.toLong() + 0x100).toString(), null, LIBRARY)
            val anchor = ViewportAnchor(item = "movie:".padEnd(1_000, 'a'), index = 48u, offset = 120u)
            caller = handle.step(NavEvent.Open(caller, Surface.Detail(item), null, anchor, "cards|".padEnd(1_000, 'f')), Now(frame.toULong(), 0))
                .view!!.caller
        }
        return DeepStack(handle, caller)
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

    /** A phone shell envelope of typical size: 16 stored frame routes and 12 viewports. */
    private fun typicalEnvelope(): ShellEnvelope = largeEnvelope().copy(
        frameRoutes = List(16) { index -> ShellFrameRoute(index.toULong() + 1u, "{\"route\":\"detail\",\"index\":$index}".padEnd(400, ' ')) },
        viewports = List(12) { index ->
            ShellViewport(key = "library:Movies:00000000-0000-4000-8000-0000000000aa:$index", itemId = "movie:$index", index = 40u, offset = 12u)
        },
    )

    private companion object {
        const val TAG = "FerrexBridgeBench"
        const val DEFAULT_SAMPLES = 2_000
        const val WARMUP = 200
        const val BUDGET_P95_NS = 1_500_000L
        const val WINDOW_ROWS = 256
        const val SEASON_ROWS = 32
        const val PAGE_SIZE = 256u
        const val MIN_ENVELOPE_BYTES = 56 * 1024
        const val MAX_ENVELOPE_BYTES = 64 * 1024
        const val MAX_STORED_FRAMES = 16
        const val DEEP_DEPTH = 16u
        const val LIBRARY = "00000000-0000-4000-8000-0000000000aa"
    }
}
