package com.ferrex.android.core.playback

import androidx.media3.common.Player
import java.util.Locale

/**
 * Release-visible BUFFERING episodes and applied seeks: a few lines per episode, nothing per frame
 * or per event. A field capture then tells start-up, seeks and underruns apart, and compares
 * delivery (fill: buffer-front advance per wall second) with consumption. Positions, sizes and
 * rates only; never URLs, titles or tokens.
 */
internal class PlaybackStallLog(private val emit: (String) -> Unit = { PlaybackDiagnosticLog.info("PlaybackStall", it) }) {
    data class Probe(
        val positionMs: Long,
        val bufferedPositionMs: Long,
        val bufferedAheadMs: Long,
        val allocatedBytes: Int,
        val targetBytes: Int,
        val loading: Boolean,
        val downloadedBytes: Long,
        val downloadBitsPerSecond: Long,
    )

    private class Stall(val cause: String, val atMs: Long, val downloadedBytes: Long, var fillFromMs: Long, var fillAtMs: Long)

    private var stall: Stall? = null
    private var lastSeekAtMs: Long? = null
    private var starting = true

    /**
     * A new item or retry, before its byte counter resets. Re-preparing a BUFFERING player (a
     * reconnect) raises no state event, so the old load's episode ends here and the caller reports
     * the state again once the new source is set; the next BUFFERING is start-up.
     */
    fun prepared(nowMs: Long, probe: Probe) {
        finish(nowMs, "RESTART", probe)
        starting = true; lastSeekAtMs = null
    }

    /** Media3 drops its listeners before it goes IDLE on release, so an open episode ends here. */
    fun released(nowMs: Long, probe: Probe) = finish(nowMs, "RELEASED", probe)

    /**
     * [bufferedPositionMs] is Media3's masked buffer front after the seek: the target after a
     * backward or out-of-buffer seek, the old front after a forward seek inside the buffer. Fill
     * measures from it, so a skip within buffered media does not read as delivery.
     */
    fun seek(nowMs: Long, fromMs: Long, toMs: Long, bufferedPositionMs: Long) {
        lastSeekAtMs = nowMs
        stall?.let { it.fillFromMs = bufferedPositionMs; it.fillAtMs = nowMs }
        emit("seek_applied targetMs=$toMs deltaMs=${toMs - fromMs}")
    }

    /** Repeating the current state is harmless: an open episode is never reopened. */
    fun stateChanged(nowMs: Long, state: Int, probe: Probe) {
        if (state == Player.STATE_BUFFERING) {
            if (stall != null) return
            val cause = when {
                starting -> "start"
                lastSeekAtMs?.let { nowMs - it in 0..1_000 } == true -> "seek"
                probe.bufferedAheadMs < 500 -> "underrun"
                else -> "other"
            }
            // Media3 reports a seek before its BUFFERING state, so the probe already holds the masked front.
            stall = Stall(cause, nowMs, probe.downloadedBytes, probe.bufferedPositionMs, nowMs)
            emit("stall_start cause=$cause positionMs=${probe.positionMs} ${probe.buffer()}" +
                " downloadBytesPerSecond=${probe.downloadBitsPerSecond / 8}")
            return
        }
        if (state == Player.STATE_READY) starting = false
        if (state == Player.STATE_IDLE) starting = true
        finish(nowMs, stateName(state), probe)
    }

    private fun finish(nowMs: Long, to: String, probe: Probe) {
        val open = stall ?: return
        stall = null
        val stallMs = nowMs - open.atMs
        val fillMs = nowMs - open.fillAtMs
        val delivered = (probe.downloadedBytes - open.downloadedBytes).coerceAtLeast(0)
        val fill = if (fillMs > 0) String.format(Locale.ROOT, "%.2f", (probe.bufferedPositionMs - open.fillFromMs).toDouble() / fillMs) else "?"
        emit("stall_end cause=${open.cause} to=$to stallMs=$stallMs ${probe.buffer()}" +
            " avgDownloadBytesPerSecond=${if (stallMs > 0) delivered * 1_000 / stallMs else "?"} fill=$fill")
    }

    private fun Probe.buffer() =
        "bufferedAheadMs=$bufferedAheadMs allocatedBytes=$allocatedBytes targetBytes=$targetBytes loading=$loading"

    private fun stateName(state: Int) = when (state) {
        Player.STATE_READY -> "READY"
        Player.STATE_ENDED -> "ENDED"
        Player.STATE_IDLE -> "IDLE"
        else -> state.toString()
    }
}
