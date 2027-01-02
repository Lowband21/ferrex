@file:androidx.annotation.OptIn(androidx.media3.common.util.UnstableApi::class)
package com.ferrex.android.core.playback

import android.content.pm.PackageManager
import androidx.media3.common.C
import androidx.media3.common.Format
import androidx.media3.common.MimeTypes
import androidx.media3.common.PlaybackParameters
import androidx.media3.exoplayer.audio.AudioSink
import androidx.media3.exoplayer.audio.DefaultAudioSink
import org.junit.Assert.*
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config
import org.robolectric.shadows.ShadowAudioTrack
import java.nio.ByteBuffer
import java.nio.ByteOrder

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [35])
class SoundOutputTest {
    private val surround = Format.Builder().setSampleMimeType(MimeTypes.AUDIO_RAW).setPcmEncoding(C.ENCODING_PCM_16BIT)
        .setChannelCount(6).setSampleRate(48_000).build()
    private fun encoded(encoding: Int, bitrate: Int = Format.NO_VALUE, leastBytes: Int = 0) = SoundBuffers.getBufferSizeInBytes(
        leastBytes, encoding, DefaultAudioSink.OUTPUT_MODE_PASSTHROUGH, 1, 48_000, bitrate, 8.0)
    private fun pcm(channels: Int, leastBytes: Int) = SoundBuffers.getBufferSizeInBytes(
        leastBytes, C.ENCODING_PCM_16BIT, DefaultAudioSink.OUTPUT_MODE_PCM, channels * 2, 48_000, Format.NO_VALUE, 8.0)

    /** The player starts once it has 2.5 seconds of a film. Android then waits until this buffer is full. */
    @Test fun whatAJumpLoadsAlsoFillsTheOutput() {
        val soundtracks = listOf(
            Triple(C.ENCODING_AC3, 384, 640), Triple(C.ENCODING_E_AC3, 384, 1_536), Triple(C.ENCODING_E_AC3_JOC, 384, 1_024),
            Triple(C.ENCODING_DTS, 768, 1_509), Triple(C.ENCODING_DTS_HD, 2_500, 6_000), Triple(C.ENCODING_DOLBY_TRUEHD, 2_500, 7_000))
        for ((encoding, slowest, fastest) in soundtracks) {
            fun seconds(kilobits: Int) = encoded(encoding) / (kilobits * 125.0)
            assertTrue("$encoding takes ${seconds(slowest)} s", seconds(slowest) <= 2.5)
            assertTrue("$encoding holds ${seconds(fastest)} s", seconds(fastest) >= 0.45)
        }
        // DTS-HD that a Matroska file calls DTS.
        assertTrue(encoded(C.ENCODING_DTS) / (4_000 * 125.0) >= 0.35)
        assertEquals(80_000, encoded(C.ENCODING_E_AC3, bitrate = 640_000))
        assertEquals(500_000, encoded(C.ENCODING_AC3, leastBytes = 500_000))
    }

    @Test fun decodedSoundStillPlaysTwiceAsFast() {
        for (channels in listOf(2, 6, 8)) assertEquals(36_000 * channels * 2, pcm(channels, leastBytes = 4_096 * channels * 2))
        // Bluetooth has a large minimum of its own, and Android wants it once for each time the usual speed.
        assertEquals(2 * 24_000 * 4, pcm(channels = 2, leastBytes = 24_000 * 4))
    }

    /** A TV took surround sound at 1.03 times the speed 848 times in a row, and never played it faster. */
    @Test fun aTvDoesNotLeaveTheSpeedToAndroid() {
        fun framesOfASecondAtTwiceTheSpeed(): Int {
            var bytes = 0
            val listener = ShadowAudioTrack.OnAudioDataWrittenListener { _, data, _ -> bytes += data.size }
            ShadowAudioTrack.addAudioDataListener(listener)
            val sink = soundOutput(RuntimeEnvironment.getApplication(), floats = false, platformSpeed = true)
            try {
                sink.configure(surround, 0, null)
                sink.playbackParameters = PlaybackParameters(2f)
                sink.play()
                val second = ByteBuffer.allocateDirect(48_000 * 12).order(ByteOrder.LITTLE_ENDIAN)
                repeat(1_000) { if (second.hasRemaining()) sink.handleBuffer(second, 0, 1) }
                repeat(1_000) { sink.playToEndOfStream() }
                assertEquals(2f, sink.playbackParameters.speed)
            } finally {
                ShadowAudioTrack.removeAudioDataListener(listener)
                sink.reset()
                sink.release()
            }
            return bytes / 12
        }
        assertEquals("Android's part on a phone", 48_000, framesOfASecondAtTwiceTheSpeed())
        shadowOf(RuntimeEnvironment.getApplication().packageManager).setSystemFeature(PackageManager.FEATURE_LEANBACK, true)
        assertEquals(24_000.0, framesOfASecondAtTwiceTheSpeed().toDouble(), 1_500.0)
    }

    /** Ten seconds of a film at a thousandth faster are 9.99 seconds of sound, and the player knows where it is. */
    @Test fun aPaceReachesTheSpeakers() {
        var bytes = 0
        val listener = ShadowAudioTrack.OnAudioDataWrittenListener { _, data, _ -> bytes += data.size }
        ShadowAudioTrack.addAudioDataListener(listener)
        val pace = FinePace()
        val sink = soundOutput(RuntimeEnvironment.getApplication(), floats = false, platformSpeed = false, pace)
        try {
            sink.configure(surround, 0, null)
            pace.ppm = 1_000
            sink.play()
            val film = ByteBuffer.allocateDirect(480_000 * 12).order(ByteOrder.LITTLE_ENDIAN)
            repeat(20_000) { if (film.hasRemaining()) sink.handleBuffer(film, 0, 1) }
            repeat(1_000) { sink.playToEndOfStream() }
            assertFalse(film.hasRemaining())
            assertEquals(PlaybackParameters.DEFAULT, sink.playbackParameters)
        } finally {
            ShadowAudioTrack.removeAudioDataListener(listener)
            sink.reset()
            sink.release()
        }
        assertEquals(479_520.0, bytes / 12.0, 2.0)
    }

    @Test fun thePlayersOwnOutputDoesNotGrowWithTheSpeedItAllows() {
        val opened = mutableListOf<AudioSink.AudioTrackConfig>()
        val sink = soundOutput(RuntimeEnvironment.getApplication(), floats = false, platformSpeed = true)
        sink.setListener(object : AudioSink.Listener {
            override fun onPositionDiscontinuity() {}
            override fun onUnderrun(bufferSize: Int, bufferSizeMs: Long, elapsedSinceLastFeedMs: Long) {}
            override fun onSkipSilenceEnabledChanged(skipSilenceEnabled: Boolean) {}
            override fun onAudioTrackInitialized(audioTrackConfig: AudioSink.AudioTrackConfig) { opened += audioTrackConfig }
        })
        try {
            sink.configure(surround, 0, null)
            sink.play()
            sink.handleBuffer(ByteBuffer.allocateDirect(512 * 12).order(ByteOrder.LITTLE_ENDIAN), 0, 1)
            assertEquals(750, opened.single().bufferSize * 1_000L / (48_000 * 12))
        } finally {
            sink.reset()
            sink.release()
        }
    }
}
