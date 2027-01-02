@file:androidx.annotation.OptIn(androidx.media3.common.util.UnstableApi::class)
package com.ferrex.android.core.playback

import androidx.media3.common.C
import androidx.media3.common.audio.AudioProcessor.AudioFormat
import androidx.media3.common.audio.AudioProcessor.UnhandledAudioFormatException
import androidx.media3.common.audio.BaseAudioProcessor
import androidx.media3.exoplayer.audio.DefaultAudioSink.DefaultAudioProcessorChain
import java.nio.ByteBuffer
import kotlin.math.PI
import kotlin.math.abs
import kotlin.math.roundToInt
import kotlin.math.sin
import kotlin.math.sqrt

/**
 * Plays decoded sound up to a thousandth faster or slower by resampling it. That keeps screens in one room in step
 * without anything to hear.
 *
 * Android and Media3 change the speed by cutting and joining the sound. With so little to change, that is one cut of up
 * to 15 ms every few seconds, and the sound is off by as much until the next one.
 *
 * It is used on the playback thread, except for [ppm].
 */
internal class FinePace : BaseAudioProcessor() {
    /** How many parts in a million faster the sound runs. What is already on its way to the speakers keeps its pace. */
    @Volatile var ppm = 0

    /** From this frame that came out and this one that went in, the sound ran at [ppm]. */
    private class Turn(val output: Long, val input: Double, val ppm: Int)

    private val turns = ArrayDeque<Turn>()
    private var channels = 0

    /** [BEFORE] frames that the filter looks back to, and then those that it has not come to. */
    private var held = FloatArray(0)
    private var frames = 0

    /** Where in [held] the next frame lies. */
    private var at = 0.0
    private var output = 0L
    private var input = 0.0
    private var running = 0

    /** From the first change on, all sound goes through the filter. Until then it stays as it is to the last bit. */
    private var engaged = false
    private var ending = false
    private val weights = FloatArray(TAPS)

    override fun onConfigure(inputAudioFormat: AudioFormat): AudioFormat {
        if (inputAudioFormat.encoding != C.ENCODING_PCM_16BIT) throw UnhandledAudioFormatException(inputAudioFormat)
        return inputAudioFormat
    }

    override fun onFlush() {
        channels = inputAudioFormat.channelCount.coerceAtLeast(0)
        held = FloatArray(BEFORE * channels)
        frames = BEFORE
        at = BEFORE.toDouble()
        output = 0
        input = 0.0
        running = 0
        engaged = false
        ending = false
        turns.clear()
        turns.addLast(Turn(0, 0.0, 0))
    }

    override fun onReset() {
        held = FloatArray(0)
        turns.clear()
    }

    override fun queueInput(inputBuffer: ByteBuffer) {
        val count = inputBuffer.remaining() / (2 * channels.coerceAtLeast(1))
        if (count == 0) return
        val wanted = ppm.coerceIn(-LIMIT, LIMIT)
        if (wanted != running) {
            running = wanted
            turns.addLast(Turn(output, input, wanted))
            // A change comes at most once a second, and no output holds a minute of sound.
            if (turns.size > 64) turns.removeFirst()
        }
        if (!engaged && running == 0) {
            remember(inputBuffer, count)
            replaceOutputBuffer(inputBuffer.remaining()).put(inputBuffer).flip()
            output += count
            input += count
            return
        }
        engaged = true
        append(inputBuffer, count)
        resample(frames - AFTER)
    }

    private fun remember(buffer: ByteBuffer, count: Int) {
        val fresh = minOf(count, BEFORE)
        held.copyInto(held, 0, fresh * channels, BEFORE * channels)
        var from = buffer.position() + (count - fresh) * channels * 2
        for (sample in (BEFORE - fresh) * channels until BEFORE * channels) {
            held[sample] = buffer.getShort(from).toFloat()
            from += 2
        }
    }

    private fun append(buffer: ByteBuffer, count: Int) {
        val start = frames * channels
        val end = start + count * channels
        if (held.size < end) held = held.copyOf(maxOf(end, held.size * 2))
        for (sample in start until end) held[sample] = buffer.getShort().toFloat()
        frames += count
    }

    private fun resample(until: Int) {
        if (at >= until) return
        val step = 1.0 + running / 1e6
        val result = replaceOutputBuffer((((until - at) / step).toInt() + 1) * channels * 2)
        while (at < until) {
            val frame = at.toInt()
            val phase = (at - frame) * PHASES
            val row = phase.toInt()
            val part = (phase - row).toFloat()
            for (tap in 0 until TAPS) {
                val weight = FILTER[row * TAPS + tap]
                weights[tap] = weight + part * (FILTER[(row + 1) * TAPS + tap] - weight)
            }
            for (channel in 0 until channels) {
                var sum = 0f
                var sample = (frame - BEFORE) * channels + channel
                for (tap in 0 until TAPS) {
                    sum += weights[tap] * held[sample]
                    sample += channels
                }
                result.putShort(sum.roundToInt().coerceIn(-32_768, 32_767).toShort())
            }
            at += step
            input += step
            output++
        }
        result.flip()
        val past = at.toInt() - BEFORE
        held.copyInto(held, 0, past * channels, frames * channels)
        frames -= past
        at -= past
    }

    override fun onQueueEndOfStream() { ending = engaged }

    /** The filter looks ahead, so the last few frames come once there are no more. */
    override fun getOutput(): ByteBuffer {
        if (ending && super.isEnded()) {
            ending = false
            val end = frames
            val last = FloatArray(channels) { held[(end - 1) * channels + it] }
            if (held.size < (end + AFTER) * channels) held = held.copyOf((end + AFTER) * channels)
            for (frame in end until end + AFTER) last.copyInto(held, frame * channels)
            frames += AFTER
            resample(end)
        }
        return super.getOutput()
    }

    override fun isEnded() = super.isEnded() && !ending

    /** How much of the film this much sound came from, both counted from the last flush. */
    fun mediaDuration(playoutUs: Long): Long {
        val rate = inputAudioFormat.sampleRate
        if (turns.size < 2 || rate <= 0) return playoutUs
        val frame = playoutUs * rate / 1e6
        val turn = turns.lastOrNull { it.output <= frame } ?: turns.first()
        return ((turn.input + (frame - turn.output) * (1 + turn.ppm / 1e6)) * 1e6 / rate).toLong()
    }

    companion object {
        /** As much as the shared core asks for. */
        const val LIMIT = 1_000
        private const val TAPS = 32
        private const val BEFORE = TAPS / 2 - 1
        private const val AFTER = TAPS / 2
        private const val PHASES = 256

        /** What each of the frames around a point counts for there, for [PHASES] points between two frames. */
        private val FILTER = FloatArray((PHASES + 1) * TAPS).also { filter ->
            for (row in 0..PHASES) {
                val weights = DoubleArray(TAPS) { tap ->
                    val distance = tap - BEFORE - row / PHASES.toDouble()
                    val sinc = if (abs(distance) < 1e-9) 1.0 else sin(PI * distance) / (PI * distance)
                    sinc * kaiser(distance / (TAPS / 2))
                }
                val sum = weights.sum()
                for (tap in 0 until TAPS) filter[row * TAPS + tap] = (weights[tap] / sum).toFloat()
            }
        }

        private fun kaiser(x: Double) = if (abs(x) >= 1) 0.0 else bessel(9.0 * sqrt(1 - x * x)) / bessel(9.0)

        private fun bessel(x: Double): Double {
            var term = 1.0
            var sum = 1.0
            for (k in 1..30) {
                term *= (x / (2 * k)) * (x / (2 * k))
                sum += term
            }
            return sum
        }
    }
}

/** Media3's own processors after a [FinePace], so that the player knows which moment of the film is heard. */
internal class PacedSound(private val pace: FinePace) : DefaultAudioProcessorChain(pace) {
    override fun getMediaDuration(playoutDuration: Long) = pace.mediaDuration(super.getMediaDuration(playoutDuration))
}
