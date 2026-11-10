package com.ferrex.android.qa

import android.app.Activity
import android.app.Instrumentation
import android.os.Bundle
import android.os.Looper
import android.os.SystemClock
import com.ferrex.presentation.core.Activation
import com.ferrex.presentation.core.Authority
import com.ferrex.presentation.core.EffectResult
import com.ferrex.presentation.core.Now
import com.ferrex.presentation.core.PlayIntentEffect
import com.ferrex.presentation.core.PlayIntentEvent
import com.ferrex.presentation.core.PlayTarget
import com.ferrex.presentation.core.ProgressFact
import com.ferrex.presentation.core.ProgressRow
import com.ferrex.presentation.core.Readiness
import com.ferrex.presentation.core.StartRequest
import com.ferrex.presentation.ffi.PlayIntentHandle
import com.ferrex.presentation.ffi.serverResumePolicy
import com.ferrex.presentation.ffi.startChoice
import java.io.File
import java.util.UUID
import org.json.JSONObject

/**
 * Test-APK-only bridge benchmark (user plan, section 2.4): the round trip of one play-intent
 * event through uniffi (lower, `step`, lift) on the device's real JNA path. Each timed step runs on
 * the main thread, where hosts run controllers (user plan, section 2).
 *
 * Run: adb shell am instrument -w -r -e samples 2000
 *   com.ferrex.android.debug.test/com.ferrex.android.qa.PresentationBridgeBenchmarkInstrumentation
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
            )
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

    private companion object {
        const val DEFAULT_SAMPLES = 2_000
        const val WARMUP = 200
        const val BUDGET_P95_NS = 1_500_000L
    }
}
