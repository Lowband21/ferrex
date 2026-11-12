package com.ferrex.android.core.playback

import java.util.Locale

/** Native facts only. The caller supplies monotonic time; this policy owns no Android objects. */
data class PlaybackFeedbackSignals(
    val nowMs: Long,
    val preparing: Boolean = false,
    val rendered: Boolean = false,
    val wanted: Boolean = false,
    val buffering: Boolean = false,
    val loading: Boolean = false,
    val ended: Boolean = false,
    val bufferedAheadMs: Long = 0,
    val lastByteAtMs: Long? = null,
    val throughputBps: Long = 0,
    val bitrateBps: Long = 0,
    val retryCount: Int = 0,
    val loadFailure: PlaybackFailure? = null,
    val failure: PlaybackFailure? = null,
)

enum class PlaybackFeedbackKind { None, Preparing, Buffering, ConnectionProblem, TooSlow, Failure, SignInExpired }

data class PlaybackFeedback(
    val kind: PlaybackFeedbackKind = PlaybackFeedbackKind.None,
    val text: String = "",
    val spinner: Boolean = false,
    val retry: Boolean = false,
    val signOut: Boolean = false,
    val panel: Boolean = false,
)

data class PlaybackFeedbackMemory(
    val startedAtMs: Long,
    val bufferingSinceMs: Long? = null,
    val spinnerSinceMs: Long? = null,
    val connectionSinceMs: Long? = null,
    val slowSinceMs: Long? = null,
    val autoRecovered: Boolean = false,
    val lastByteAtRecoveryMs: Long? = null,
    val readsExpectedSinceMs: Long? = null,
)

data class PlaybackFeedbackStep(
    val memory: PlaybackFeedbackMemory,
    val feedback: PlaybackFeedback,
    val reconnect: Boolean = false,
    val fail: PlaybackFailure? = null,
)

/** One policy for phone and TV, including debounce, minimum dwell and bounded silent-stall recovery. */
object PlaybackFeedbackReducer {
    fun reduce(previous: PlaybackFeedbackMemory, input: PlaybackFeedbackSignals): PlaybackFeedbackStep {
        val now = input.nowMs
        val bufferingSince = if (input.buffering && input.wanted && !input.ended) previous.bufferingSinceMs ?: now else null
        val showBuffer = bufferingSince?.let { now - it >= 400 } == true
        val spinnerSince = if (showBuffer) previous.spinnerSinceMs ?: now
            else previous.spinnerSinceMs?.takeIf { now - it < 800 }
        // A full buffer or pause can leave the last transfer arbitrarily old. A new refill
        // starts its own read budget; bytes predating it cannot turn that refill into a stall.
        val readsExpected = input.wanted && !input.ended && (input.loading || input.buffering)
        val readsSince = if (readsExpected) previous.readsExpectedSinceMs ?: now else null
        val byteBaseline = maxOf(input.lastByteAtMs ?: readsSince ?: now, readsSince ?: now)
        val noBytesMs = if (readsExpected) now - byteBaseline else 0L
        val stalled = readsExpected && noBytesMs >= 5_000
        val connectionSince = if (stalled || input.loadFailure != null) previous.connectionSinceMs ?: now else null
        val slow = input.wanted && input.loading && input.bitrateBps > 0 && input.throughputBps > 0 &&
            input.throughputBps < input.bitrateBps * 1.2
        val slowSince = if (slow) previous.slowSinceMs ?: now else null
        val memory = previous.copy(bufferingSinceMs = bufferingSince, spinnerSinceMs = spinnerSince,
            connectionSinceMs = connectionSince, slowSinceMs = slowSince, readsExpectedSinceMs = readsSince)
        input.failure?.let { failure ->
            return PlaybackFeedbackStep(memory, PlaybackFeedback(
                kind = if (failure.isAuthFailure) PlaybackFeedbackKind.SignInExpired else PlaybackFeedbackKind.Failure,
                text = failure.message, retry = failure.userRetryable, signOut = failure.isAuthFailure, panel = true))
        }
        if (stalled && input.loadFailure == null && noBytesMs >= 30_000) {
            if (!previous.autoRecovered) return PlaybackFeedbackStep(
                memory.copy(autoRecovered = true, lastByteAtRecoveryMs = now),
                PlaybackFeedback(PlaybackFeedbackKind.ConnectionProblem, "Connection problem, reconnecting", spinner = true), reconnect = true)
            // Give the fresh connection its own bounded opportunity; never loop forever.
            if (now - (previous.lastByteAtRecoveryMs ?: previous.startedAtMs) >= 30_000) {
                val failure = PlaybackFailureMapper.network("The stream stopped receiving data. Retry playback to reconnect.").copy(autoRetryable = false)
                return PlaybackFeedbackStep(memory, PlaybackFeedback(PlaybackFeedbackKind.Failure, failure.message, retry = true, panel = true), fail = failure)
            }
        }
        if (connectionSince != null) return PlaybackFeedbackStep(memory, PlaybackFeedback(
            PlaybackFeedbackKind.ConnectionProblem,
            "Connection problem, retrying (${input.retryCount.coerceIn(1, 6)}/6)" +
                (input.loadFailure?.let { " · ${it.kind.name}" } ?: " · No stream data"),
            spinner = true, retry = now - connectionSince >= 15_000))
        if (slowSince != null && now - slowSince >= 10_000) return PlaybackFeedbackStep(memory, PlaybackFeedback(
            PlaybackFeedbackKind.TooSlow,
            "This file needs about ${mbps(input.bitrateBps)} Mbps; this connection is delivering ${mbps(input.throughputBps)} Mbps."))
        if (input.preparing || !input.rendered && !input.ended) return PlaybackFeedbackStep(memory, PlaybackFeedback(
            PlaybackFeedbackKind.Preparing,
            if (now - previous.startedAtMs >= 8_000) "Still connecting" else "Preparing playback",
            spinner = true, retry = now - previous.startedAtMs >= 20_000))
        if (spinnerSince != null) return PlaybackFeedbackStep(memory, PlaybackFeedback(
            PlaybackFeedbackKind.Buffering,
            if (bufferingSince != null && now - bufferingSince >= 3_000)
                "Buffering · ${input.bufferedAheadMs / 1000} s buffered · ${mbps(input.throughputBps)} Mbps" else "Buffering",
            spinner = true))
        return PlaybackFeedbackStep(memory, PlaybackFeedback())
    }

    private fun mbps(bits: Long): String = String.format(Locale.ROOT, "%.1f", bits / 1_000_000.0)
}
