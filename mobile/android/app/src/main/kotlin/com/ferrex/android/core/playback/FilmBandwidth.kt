@file:androidx.annotation.OptIn(androidx.media3.common.util.UnstableApi::class)
package com.ferrex.android.core.playback

import android.os.Handler
import android.os.SystemClock
import androidx.media3.common.Format
import androidx.media3.common.TrackGroup
import androidx.media3.common.util.Clock
import androidx.media3.datasource.DataSource
import androidx.media3.datasource.DataSpec
import androidx.media3.datasource.TransferListener
import androidx.media3.exoplayer.trackselection.AdaptiveTrackSelection
import androidx.media3.exoplayer.upstream.BandwidthMeter
import com.google.common.collect.ImmutableList
import okhttp3.Call
import okio.Buffer
import java.io.IOException
import java.util.concurrent.TimeUnit

/**
 * What the connection carries, for the choice among the qualities of a stream. Media3's own meter lives as long as
 * the app and would begin a stream with what an earlier one saw, or with a guess from the country. This one begins
 * with the speed that led to the stream, and goes by its last seconds of loading from then on.
 */
internal class FilmBandwidth(private val clock: () -> Long = SystemClock::elapsedRealtime) : BandwidthMeter, TransferListener {
    private class Sample(val bytes: Long, val ms: Long)
    private val samples = ArrayDeque<Sample>()
    private var known = GUESS
    private var transfers = 0
    private var since = 0L
    private var bytes = 0L

    /** Something else plays from here on. [bitsPerSecond] is what is known about the connection. */
    @Synchronized fun begin(bitsPerSecond: Long?) {
        samples.clear()
        transfers = 0; bytes = 0
        known = bitsPerSecond ?: GUESS
    }

    @Synchronized override fun getBitrateEstimate(): Long {
        val ms = samples.sumOf { it.ms }
        val bytes = samples.sumOf { it.bytes }
        val enough = ms > 0 && (ms >= 1_000 || bytes >= 1 shl 20)
        return if (enough) bytes * 8_000 / ms else known
    }

    @Synchronized override fun onTransferStart(source: DataSource, dataSpec: DataSpec, isNetwork: Boolean) {
        if (!isNetwork) return
        if (transfers == 0) { since = clock(); bytes = 0 }
        transfers += 1
    }

    @Synchronized override fun onBytesTransferred(source: DataSource, dataSpec: DataSpec, isNetwork: Boolean, bytesTransferred: Int) {
        if (isNetwork) bytes += bytesTransferred
    }

    @Synchronized override fun onTransferEnd(source: DataSource, dataSpec: DataSpec, isNetwork: Boolean) {
        // None is open when it belongs to what played before.
        if (!isNetwork || transfers == 0) return
        transfers -= 1
        val now = clock()
        if (now == since) return // Its bytes count with those of the next one.
        samples.addLast(Sample(bytes, now - since))
        since = now; bytes = 0
        while (samples.sumOf { it.ms } - samples.first().ms >= WINDOW_MS) samples.removeFirst()
    }

    override fun onTransferInitializing(source: DataSource, dataSpec: DataSpec, isNetwork: Boolean) = Unit
    override fun getTransferListener(): TransferListener = this
    override fun addEventListener(eventHandler: Handler, eventListener: BandwidthMeter.EventListener) = Unit
    override fun removeEventListener(eventListener: BandwidthMeter.EventListener) = Unit

    private companion object {
        /** For a stream that has several qualities for another reason than its speed. */
        const val GUESS = 10_000_000L
        const val WINDOW_MS = 10_000L
    }
}

/**
 * Media3's rules for moving between qualities, but a quality needs what it takes on average. Its worst seconds come
 * out of the half minute and more that is loaded ahead. The server begins with the same quality.
 */
internal object FilmQualities : AdaptiveTrackSelection.Factory() {
    /** The same share of a connection that the server gives a film. */
    private const val SHARE = 0.85f

    override fun createAdaptiveTrackSelection(group: TrackGroup, tracks: IntArray, type: Int, bandwidthMeter: BandwidthMeter,
        adaptationCheckpoints: ImmutableList<AdaptiveTrackSelection.AdaptationCheckpoint>): AdaptiveTrackSelection =
        object : AdaptiveTrackSelection(group, tracks, type, bandwidthMeter,
            AdaptiveTrackSelection.DEFAULT_MIN_DURATION_FOR_QUALITY_INCREASE_MS.toLong(),
            AdaptiveTrackSelection.DEFAULT_MAX_DURATION_FOR_QUALITY_DECREASE_MS.toLong(),
            AdaptiveTrackSelection.DEFAULT_MIN_DURATION_TO_RETAIN_AFTER_DISCARD_MS.toLong(),
            AdaptiveTrackSelection.DEFAULT_MAX_WIDTH_TO_DISCARD, AdaptiveTrackSelection.DEFAULT_MAX_HEIGHT_TO_DISCARD, SHARE,
            AdaptiveTrackSelection.DEFAULT_BUFFERED_FRACTION_TO_LIVE_EDGE_FOR_QUALITY_INCREASE, adaptationCheckpoints, Clock.DEFAULT) {
            override fun canSelectFormat(format: Format, trackBitrate: Int, effectiveBitrate: Long): Boolean =
                (format.averageBitrate.takeIf { it > 0 } ?: trackBitrate) <= effectiveBitrate
        }
}

/**
 * How many bytes came, and in how many milliseconds, from a call that is read for [withinMs]. The first megabyte
 * does not count, or what there is of it after a fifth of the time: buffers on the way hand it over faster than the
 * connection could. Nor does the time until something comes: a disk may have to start for it. Nothing when that takes
 * too long, or the call fails.
 */
internal fun Call.measure(withinMs: Long, clock: () -> Long): Pair<Long, Long> = try {
    timeout().timeout(withinMs * 2, TimeUnit.MILLISECONDS)
    execute().use { reply ->
        val source = reply.body?.source()?.takeIf { reply.code == 206 } ?: return 0L to 0L
        val part = Buffer()
        val asked = clock()
        if (source.read(part, 1) < 0) return 0L to 0L
        var began = clock()
        if (began - asked > withinMs) return 0L to 0L
        val end = began + withinMs
        val firstUntil = began + withinMs / 5
        var skipped = 0L
        var bytes = 0L
        while (clock() < end) {
            val read = source.read(part, 1L shl 16)
            if (read < 0) break
            part.clear()
            if (skipped < 1 shl 20 && clock() < firstUntil) { skipped += read; began = clock() } else bytes += read
        }
        bytes to clock() - began
    }
} catch (_: IOException) { 0L to 0L } finally { cancel() }
