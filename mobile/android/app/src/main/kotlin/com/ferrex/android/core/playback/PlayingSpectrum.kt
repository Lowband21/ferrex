@file:androidx.annotation.OptIn(androidx.media3.common.util.UnstableApi::class)

package com.ferrex.android.core.playback

import androidx.media3.common.C
import androidx.media3.common.Format
import androidx.media3.common.MimeTypes
import androidx.media3.exoplayer.audio.AudioSink
import androidx.media3.exoplayer.audio.ForwardingAudioSink
import java.nio.ByteBuffer
import java.util.concurrent.locks.ReentrantLock
import kotlin.concurrent.withLock

/**
 * Samples the app's own decoded audio. This sink is transparent to offload
 * and passthrough. All DSP and allocations happen on the display side.
 */
internal class PlayingSpectrum {
    private val lock = ReentrantLock()
    @Volatile private var visible = false
    @Volatile private var audible = Long.MIN_VALUE
    private val slots = Array(48) { FloatArray(1024) }
    private val times = LongArray(slots.size) { Long.MIN_VALUE }
    private var index = 0
    private var filled = 0
    private var rate = 0

    fun display(enabled: Boolean) = lock.withLock {
        visible = enabled
        clear()
    }

    private fun clear() {
        times.fill(Long.MIN_VALUE)
        filled = 0
    }

    private fun discontinuity() {
        audible = Long.MIN_VALUE
        if (!lock.tryLock()) return
        try { clear() } finally { lock.unlock() }
    }

    fun window(): Pair<List<Float>, UInt>? {
        val copy = FloatArray(1024)
        val hz = lock.withLock {
            val now = audible
            if (!visible || now == Long.MIN_VALUE) return null
            var best = -1
            for (i in times.indices) {
                val stamp = times[i]
                if (stamp == Long.MIN_VALUE || stamp > now || now - stamp > 250_000L) continue
                if (best < 0 || stamp > times[best]) best = i
            }
            if (best < 0) return null
            slots[best].copyInto(copy)
            rate
        }
        return copy.toList() to hz.toUInt()
    }

    internal fun sample(format: Format, buffer: ByteBuffer, start: Long) {
        if (!visible || format.sampleMimeType != MimeTypes.AUDIO_RAW || start == C.TIME_UNSET) return
        val width = when (format.pcmEncoding) {
            C.ENCODING_PCM_FLOAT -> 4
            C.ENCODING_PCM_16BIT -> 2
            else -> return
        }
        val channels = format.channelCount
        if (channels !in 1..32 || format.sampleRate !in 8000..768000 || !lock.tryLock()) return
        try {
            if (!visible) return
            if (rate != format.sampleRate) {
                clear()
                rate = format.sampleRate
            }
            val stride = channels * width
            var offset = buffer.position()
            val origin = offset
            val last = buffer.limit() - stride
            while (offset <= last) {
                if (filled == 0) times[index] = Long.MIN_VALUE
                var sum = 0f
                for (channel in 0 until channels) {
                    val at = offset + channel * width
                    sum += if (width == 4) buffer.getFloat(at) else buffer.getShort(at) / 32768f
                }
                slots[index][filled++] = sum / channels
                offset += stride
                if (filled == slots[index].size) {
                    times[index] = start + (offset - origin) / stride * 1_000_000L / rate
                    index = (index + 1) % slots.size
                    filled = 0
                }
            }
        } finally { lock.unlock() }
    }

    fun observe(output: AudioSink): AudioSink = object : ForwardingAudioSink(output) {
        private var pcm: Format? = null
        private var pending: ByteBuffer? = null

        override fun configure(inputFormat: Format, specifiedBufferSize: Int, outputChannels: IntArray?) {
            super.configure(inputFormat, specifiedBufferSize, outputChannels)
            pcm = inputFormat
            pending = null
            discontinuity()
        }

        override fun handleBuffer(buffer: ByteBuffer, presentationTimeUs: Long, encodedAccessUnitCount: Int): Boolean {
            if (pending !== buffer) {
                pcm?.let { sample(it, buffer, presentationTimeUs) }
                pending = buffer
            }
            return super.handleBuffer(buffer, presentationTimeUs, encodedAccessUnitCount).also {
                if (it) pending = null
            }
        }

        override fun getCurrentPositionUs(sourceEnded: Boolean): Long =
            super.getCurrentPositionUs(sourceEnded).also { audible = it }

        override fun flush() { pending = null; discontinuity(); super.flush() }
        override fun reset() { pending = null; discontinuity(); super.reset() }
        override fun handleDiscontinuity() { pending = null; discontinuity(); super.handleDiscontinuity() }
    }
}
