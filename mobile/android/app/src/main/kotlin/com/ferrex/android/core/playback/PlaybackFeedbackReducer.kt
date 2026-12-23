package com.ferrex.android.core.playback

/** Native facts only. The caller supplies monotonic time; this policy owns no Android objects. */
data class PlaybackFeedbackSignals(
    val nowMs: Long,
    val preparing: Boolean = false,
    /** Preparing again, as the server was lost. */
    val reconnecting: Boolean = false,
    val rendered: Boolean = false,
    val wanted: Boolean = false,
    val playing: Boolean = false,
    val buffering: Boolean = false,
    val loading: Boolean = false,
    val ended: Boolean = false,
    val bufferedAheadMs: Long = 0,
    /** Measured against the active native start/rebuffer decision; null when not blocked on it. */
    val bufferReadinessPercent: Int? = null,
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

/** One policy for phone and TV: actual interruption, debounce and bounded silent-stall recovery. */
object PlaybackFeedbackReducer {
    fun reduce(previous: PlaybackFeedbackMemory, input: PlaybackFeedbackSignals): PlaybackFeedbackStep {
        val now = input.nowMs
        // A slow refill or retry is diagnostic while buffered playback continues. Neither it
        // nor an old spinner timer may cover a playing, paused or completed item.
        val interrupted = input.wanted && !input.playing && !input.ended
        val bufferBlocked = interrupted && input.buffering
        val bufferingSince = if (bufferBlocked) previous.bufferingSinceMs ?: now else null
        val showBuffer = bufferingSince?.let { now - it >= 400 } == true
        val spinnerSince = if (showBuffer) previous.spinnerSinceMs ?: now else null
        // Start the no-byte budget at actual starvation, not at an earlier background refill.
        val readsExpected = bufferBlocked && input.loading
        val readsSince = if (readsExpected) previous.readsExpectedSinceMs ?: now else null
        val byteBaseline = maxOf(input.lastByteAtMs ?: readsSince ?: now, readsSince ?: now)
        val noBytesMs = if (readsExpected) now - byteBaseline else 0L
        val stalled = readsExpected && noBytesMs >= 5_000
        val connectionSince = if (readsExpected && (stalled || input.loadFailure != null))
            previous.connectionSinceMs ?: now else null
        val memory = previous.copy(bufferingSinceMs = bufferingSince, spinnerSinceMs = spinnerSince,
            connectionSinceMs = connectionSince, slowSinceMs = null, readsExpectedSinceMs = readsSince,
            autoRecovered = if (bufferBlocked) previous.autoRecovered else false,
            lastByteAtRecoveryMs = if (bufferBlocked) previous.lastByteAtRecoveryMs else null)
        input.failure?.let { failure ->
            return PlaybackFeedbackStep(memory, PlaybackFeedback(
                kind = if (failure.isAuthFailure) PlaybackFeedbackKind.SignInExpired else PlaybackFeedbackKind.Failure,
                text = failure.message, retry = failure.userRetryable, signOut = failure.isAuthFailure, panel = true))
        }
        if (!interrupted) return PlaybackFeedbackStep(memory, PlaybackFeedback())
        if (stalled && input.loadFailure == null && noBytesMs >= 30_000) {
            if (!previous.autoRecovered) return PlaybackFeedbackStep(
                memory.copy(autoRecovered = true, lastByteAtRecoveryMs = now),
                PlaybackFeedback(PlaybackFeedbackKind.ConnectionProblem, "Connection problem, retrying", spinner = true), reconnect = true)
            // Give the fresh connection its own bounded opportunity; never loop forever.
            if (now - (previous.lastByteAtRecoveryMs ?: previous.startedAtMs) >= 30_000) {
                val failure = PlaybackFailureMapper.network("The stream stopped receiving data. Retry playback to reconnect.").copy(autoRetryable = false)
                return PlaybackFeedbackStep(memory, PlaybackFeedback(PlaybackFeedbackKind.Failure, failure.message, retry = true, panel = true), fail = failure)
            }
        }
        if (showBuffer) {
            val percent = input.bufferReadinessPercent?.takeIf { it in 1..99 }
            val status = when {
                bufferingSince != null && now - bufferingSince < 3_000 -> ""
                connectionSince != null -> "Connection problem, retrying"
                else -> "Buffering"
            }
            return PlaybackFeedbackStep(memory, PlaybackFeedback(
                if (connectionSince != null) PlaybackFeedbackKind.ConnectionProblem else PlaybackFeedbackKind.Buffering,
                listOfNotNull(status.takeIf { it.isNotEmpty() }, percent?.let { "$it%" }).joinToString(" · "),
                spinner = true))
        }
        if (input.preparing || !input.rendered && !input.ended && !input.buffering)
            return PlaybackFeedbackStep(memory, PlaybackFeedback(
                PlaybackFeedbackKind.Preparing,
                when {
                    input.reconnecting -> "Connection problem, retrying"
                    now - previous.startedAtMs >= 8_000 -> "Still connecting"
                    else -> "Preparing playback"
                },
                spinner = true, retry = now - previous.startedAtMs >= 20_000))
        return PlaybackFeedbackStep(memory, PlaybackFeedback())
    }

}
