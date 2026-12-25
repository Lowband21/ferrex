package com.ferrex.android.core.playback

import androidx.media3.common.Player
import java.util.Locale
import kotlin.math.abs

/**
 * Release-visible BUFFERING episodes, applied seeks and the sound output: a few lines per episode, nothing per frame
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
    private var silentSinceMs: Long? = null
    private var gapAtMs: Long? = null
    private var gaps = 0
    private var movedAtMs = 0L
    private var clock: Pair<Long, Long>? = null

    /**
     * A new item or retry, before its byte counter resets. Re-preparing a BUFFERING player (a
     * reconnect) raises no state event, so the old load's episode ends here and the caller reports
     * the state again once the new source is set; the next BUFFERING is start-up.
     */
    fun prepared(nowMs: Long, probe: Probe) {
        finish(nowMs, "RESTART", probe)
        starting = true; lastSeekAtMs = null; silentSinceMs = null
    }

    /** Media3 drops its listeners before it goes IDLE on release, so an open episode ends here. */
    fun released(nowMs: Long, probe: Probe) = finish(nowMs, "RELEASED", probe)

    /**
     * [bufferedPositionMs] is Media3's masked buffer front after the seek: the target after a
     * backward or out-of-buffer seek, the old front after a forward seek inside the buffer. Fill
     * measures from it, so a skip within buffered media does not read as delivery.
     */
    fun seek(nowMs: Long, fromMs: Long, toMs: Long, bufferedPositionMs: Long) {
        lastSeekAtMs = nowMs; movedAtMs = nowMs
        stall?.let { it.fillFromMs = bufferedPositionMs; it.fillAtMs = nowMs }
        emit("seek_applied targetMs=$toMs deltaMs=${toMs - fromMs}")
    }

    /** The player says that it plays, or no longer. The clock only moves once the output does. */
    fun playing(nowMs: Long, playing: Boolean) { silentSinceMs = if (playing) nowMs else null }

    /** The output has begun, at the start and after every pause and jump. */
    fun soundMoves(nowMs: Long) {
        movedAtMs = nowMs
        val since = silentSinceMs ?: return
        silentSinceMs = null
        emit("sound_start waitMs=${nowMs - since}")
    }

    /** Android has opened an output. [bufferBytes] have to be there before it begins. */
    fun soundOutput(encoding: Int, channelMask: Int, sampleRate: Int, bufferBytes: Int) =
        emit("sound_output encoding=$encoding channels=${Integer.bitCount(channelMask)} rate=$sampleRate bufferBytes=$bufferBytes")

    /** The viewer hears a gap: the output ran dry, or the file goes on [jumpMs] from where it should. One line a second. */
    fun soundGap(nowMs: Long, jumpMs: Long? = null) {
        gaps += 1
        if (nowMs - (gapAtMs ?: Long.MIN_VALUE / 2) < 1_000) return
        emit("sound_gap cause=${if (jumpMs == null) "dry" else "jump jumpMs=$jumpMs"} count=$gaps")
        gapAtMs = nowMs; gaps = 0
    }

    /**
     * The film's position follows the sound output. It falls behind by the time for which the output had nothing to
     * play, though the app had given it enough, and runs ahead by what is missing from the soundtrack. [plays] at the
     * usual speed.
     */
    fun soundClock(nowMs: Long, positionMs: Long, plays: Boolean) {
        if (!plays || silentSinceMs != null || nowMs - movedAtMs < 3_000) { clock = null; return } // It is still settling.
        val (since, from) = clock ?: (nowMs to positionMs).also { clock = it }
        val shift = positionMs - from - (nowMs - since)
        // A SHIELD with USB speakers takes 10 ms off and puts them back every few seconds. Nothing is lost by that.
        val lost = abs(shift) >= 20
        if (!lost && nowMs - since < 60_000) return // No two clocks run alike.
        clock = nowMs to positionMs
        if (lost) emit("sound_shift ms=$shift afterMs=${nowMs - since}")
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
