@file:androidx.annotation.OptIn(androidx.media3.common.util.UnstableApi::class)
package com.ferrex.android.core.playback

import androidx.media3.common.C
import androidx.media3.common.audio.AudioProcessor.AudioFormat
import org.junit.Assert.*
import org.junit.Test
import java.nio.ByteBuffer
import java.nio.ByteOrder
import kotlin.math.PI
import kotlin.math.abs
import kotlin.math.log10
import kotlin.math.roundToInt
import kotlin.math.sin
import kotlin.math.sqrt

class FinePaceTest {
    private fun sound(frames: Int, hz: Double, channels: Int = 2) = ShortArray(frames * channels) {
        (LEVEL * sin(2 * PI * hz * (it / channels) / RATE)).roundToInt().toShort()
    }

    private fun pace(channels: Int = 2) = FinePace().apply {
        configure(AudioFormat(RATE, channels, C.ENCODING_PCM_16BIT))
        flush()
    }

    private fun FinePace.take(into: MutableList<Short>) {
        val out = output.order(ByteOrder.nativeOrder())
        while (out.hasRemaining()) into += out.getShort()
    }

    /** Hands over the sound in pieces as a decoder does. [before] runs ahead of each, with its number. */
    private fun FinePace.play(sound: ShortArray, channels: Int = 2, before: (Int) -> Unit = {}): ShortArray {
        val heard = ArrayList<Short>(sound.size)
        sound.asIterable().chunked(PIECE * channels).forEachIndexed { number, piece ->
            before(number)
            val buffer = ByteBuffer.allocateDirect(piece.size * 2).order(ByteOrder.nativeOrder())
            piece.forEach(buffer::putShort)
            buffer.flip()
            queueInput(buffer)
            assertFalse(buffer.hasRemaining())
            take(heard)
        }
        queueEndOfStream()
        take(heard)
        assertTrue(isEnded)
        return heard.toShortArray()
    }

    @Test fun soundAtItsOwnPaceStaysAsItIs() {
        val film = sound(RATE, 997.0)
        val pace = pace()
        assertArrayEquals(film, pace.play(film))
        assertEquals(700_000, pace.mediaDuration(700_000))
    }

    /** Every frame is the film's sound at the moment that the player believes it is at, whatever the pace was before. */
    @Test fun aChangeOfPaceIsNotHeard() {
        // From the lowest notes up to where hearing ends.
        for (hz in listOf(60.0, 997.0, 9_000.0, 15_000.0)) {
            val changes = mapOf(20 to 300, 60 to 1_000, 110 to -1_000, 150 to -40, 190 to 0)
            val pace = pace()
            val heard = pace.play(sound(RATE * 5, hz)) { number -> changes[number]?.let { pace.ppm = it } }
            var at = 0.0
            var given = 0
            var error = 0.0
            var running = 0
            val frames = heard.size / 2 - 40
            for (frame in 0 until frames) {
                // A pace starts with the piece after the change, where the filter has come to by then.
                while (given * PIECE + (if (running == 0 && given <= 20) 0 else -16) <= at && given < 240) {
                    changes[given]?.let { running = it }
                    given++
                }
                val wanted = LEVEL * sin(2 * PI * hz * at / RATE)
                val off = heard[frame * 2] - wanted
                error += off * off
                assertEquals(heard[frame * 2], heard[frame * 2 + 1])
                at += 1 + running / 1e6
            }
            val decibels = 20 * log10(sqrt(error / frames) / (LEVEL / sqrt(2.0)))
            assertTrue("$hz Hz is off by $decibels dB", decibels < -60)
        }
    }

    @Test fun thePlayerKnowsWhichMomentIsHeard() {
        val pace = pace(1)
        val heard = pace.play(sound(RATE * 10, 440.0, 1), 1) { number ->
            if (number == 0) pace.ppm = 1_000
            if (number == 234) pace.ppm = -1_000
        }
        // Half of it ran faster and half of it slower, so it took as long as before.
        assertEquals(RATE * 10.0, heard.size.toDouble(), 3.0)
        assertEquals(1_001_000.0, pace.mediaDuration(1_000_000).toDouble(), 1.0)
        assertEquals(10_000_000.0, pace.mediaDuration(heard.size * 1_000_000L / RATE).toDouble(), 60.0)
    }

    @Test fun aJumpStartsAnew() {
        val pace = pace()
        pace.ppm = 500
        pace.play(sound(RATE, 440.0))
        pace.flush()
        pace.ppm = 0
        assertEquals(1_000_000, pace.mediaDuration(1_000_000))
        val film = sound(RATE / 2, 440.0)
        assertArrayEquals(film, pace.play(film))
    }

    @Test fun everyChannelKeepsItsOwnSound() {
        val channels = 6
        val film = ShortArray(RATE * channels) { ((it % channels + 1) * 1_000).toShort() }
        val pace = pace(channels)
        pace.ppm = -700
        val heard = pace.play(film, channels)
        for (frame in 20 until heard.size / channels) for (channel in 0 until channels) {
            assertTrue(abs(heard[frame * channels + channel] - (channel + 1) * 1_000) <= 1)
        }
    }

    private companion object {
        const val RATE = 48_000
        const val LEVEL = 12_000.0
        /** What an AAC decoder hands over at once. */
        const val PIECE = 1_024
    }
}
