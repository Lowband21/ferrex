@file:androidx.annotation.OptIn(androidx.media3.common.util.UnstableApi::class)
package com.ferrex.android.core.playback

import androidx.media3.common.C
import androidx.media3.datasource.DataSource
import androidx.media3.datasource.DataSpec
import androidx.media3.datasource.TransferListener
import androidx.media3.exoplayer.upstream.DefaultLoadErrorHandlingPolicy
import androidx.media3.exoplayer.upstream.LoadErrorHandlingPolicy

/** Transfer callbacks run off the main looper. Snapshot and error publication share this lock.
 * The last-byte time is taken when a sample observes new bytes, not per callback: Matroska
 * extraction reads a few bytes at a time, and a clock read on every read was about a third of the
 * loader thread. The stamp is late by at most the gap between main-looper samples (normally the
 * 250 ms feedback loop, longer while the main thread is blocked) and early by at most the few ms
 * between a caller reading its clock and sampling. Against 5 s and 30 s stall thresholds, a stall
 * can only be noticed up to that gap later.
 */
internal class PlaybackStreamTelemetry(private val clock: () -> Long) : TransferListener {
    data class Sample(val bytes: Long, val lastByteAtMs: Long?, val rateBps: Long, val retryCount: Int, val failure: PlaybackFailure?)
    private var bytes = 0L
    private var lastByte: Long? = null
    private var stampedBytes = 0L
    private var sampledBytes = 0L
    private var sampledAt = clock()
    private var rate = 0L
    private var retry = 0
    private var failure: PlaybackFailure? = null

    @Synchronized fun reset() { bytes = 0; lastByte = null; stampedBytes = 0; sampledBytes = 0; sampledAt = clock(); rate = 0; retry = 0; failure = null }
    @Synchronized fun loadFailure(error: Throwable, count: Int) { failure = error.streamFailure(); retry = count }
    @Synchronized fun sample(now: Long): Sample {
        if (bytes != stampedBytes) { lastByte = now; stampedBytes = bytes }
        if (now - sampledAt >= 1_000) {
            rate = (bytes - sampledBytes) * 8_000 / (now - sampledAt).coerceAtLeast(1)
            sampledBytes = bytes; sampledAt = now
        }
        return Sample(bytes, lastByte, rate, retry, failure)
    }
    override fun onTransferInitializing(source: DataSource, dataSpec: DataSpec, isNetwork: Boolean) = Unit
    override fun onTransferStart(source: DataSource, dataSpec: DataSpec, isNetwork: Boolean) = Unit
    @Synchronized override fun onBytesTransferred(source: DataSource, dataSpec: DataSpec, isNetwork: Boolean, bytesTransferred: Int) {
        if (!isNetwork || bytesTransferred <= 0) return
        bytes += bytesTransferred; retry = 0; failure = null
    }
    override fun onTransferEnd(source: DataSource, dataSpec: DataSpec, isNetwork: Boolean) = Unit
}

internal class PlaybackLoadErrorPolicy(private val telemetry: PlaybackStreamTelemetry) : DefaultLoadErrorHandlingPolicy(6) {
    override fun getRetryDelayMsFor(info: LoadErrorHandlingPolicy.LoadErrorInfo): Long {
        telemetry.loadFailure(info.exception, info.errorCount)
        val response = info.exception.playbackCause<androidx.media3.datasource.HttpDataSource.InvalidResponseCodeException>()
        if (response?.responseCode in listOf(401, 403, 404, 410) || info.errorCount > 6) return C.TIME_UNSET
        // The server makes no more of this stream. Only a new one helps.
        if (response?.mediaError() in listOf("conversion-failed", "conversion-changed")) return C.TIME_UNSET
        val delay = super.getRetryDelayMsFor(info)
        // Keep Media3's immediate first retry, fatal verdicts and backoff on
        // extended outages. A brief route change should fit in the buffer.
        if (delay <= 0L || info.errorCount !in 2..3) return delay
        val transient = if (response != null) {
            val uri = response.dataSpec.uri
            response.responseCode == 502 && uri.host == "127.0.0.1" &&
                uri.pathSegments.firstOrNull() == "__ferrex_connect" &&
                response.headerFields.keys.none { it.equals("Retry-After", ignoreCase = true) }
        } else {
            info.exception.playbackCause<java.net.SocketException>() != null ||
                info.exception.playbackCause<java.net.SocketTimeoutException>() != null ||
                info.exception.playbackCause<java.io.EOFException>() != null
        }
        if (!transient) return delay
        return minOf(delay, if (info.errorCount == 2) 250L else 750L)
    }
}

/** Leave heap headroom for Media3, artwork and the OS. Byte limits always take precedence over time.
 * A 3 GB TV gets a deeper cushion against delivery dips. MemTotal excludes kernel and carveout
 * memory (a 3 GB SHIELD reports 2.88 GiB), so the cut sits between the 2 GB and 3 GB classes. */
internal fun playbackBufferBytes(tv: Boolean, memoryClassMb: Int, deviceRamBytes: Long): Int {
    val targetMb = when {
        tv && deviceRamBytes >= 2_560L * 1024 * 1024 -> 256
        tv -> (memoryClassMb / 3).coerceIn(128, 160)
        else -> (memoryClassMb / 4).coerceIn(64, 96)
    }
    return minOf(targetMb, (memoryClassMb / 2).coerceAtLeast(16)) * 1024 * 1024
}
