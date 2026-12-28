@file:androidx.annotation.OptIn(androidx.media3.common.util.UnstableApi::class)
package com.ferrex.android.core.playback

import android.net.Uri
import android.os.Looper
import androidx.media3.common.C
import androidx.media3.common.Format
import androidx.media3.common.MediaItem
import androidx.media3.common.MimeTypes
import androidx.media3.common.Player
import androidx.media3.datasource.BaseDataSource
import androidx.media3.datasource.DataSource
import androidx.media3.datasource.DataSpec
import androidx.media3.decoder.DecoderInputBuffer
import androidx.media3.exoplayer.BaseRenderer
import androidx.media3.exoplayer.DefaultLoadControl
import androidx.media3.exoplayer.ExoPlayer
import androidx.media3.exoplayer.LoadControl
import androidx.media3.exoplayer.Renderer
import androidx.media3.exoplayer.RendererCapabilities
import androidx.media3.exoplayer.source.ProgressiveMediaSource
import org.junit.Assert.*
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config
import org.robolectric.shadows.ShadowSystemClock
import java.nio.ByteBuffer
import java.nio.ByteOrder
import java.time.Duration

/** The real player on a film of 75 Mb/s, of which the whole buffer holds a few seconds. */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [35])
class PlaybackLoadingRhythmTest {
    private val megabyte = 1024 * 1024

    /** Sound without end, as large as a film: eight channels of 32 bits. */
    private class Film : BaseDataSource(true) {
        private val head = ByteBuffer.allocate(44).order(ByteOrder.LITTLE_ENDIAN).apply {
            put("RIFF".toByteArray()).putInt(LENGTH - 8).put("WAVEfmt ".toByteArray()).putInt(16).putShort(1).putShort(8)
                .putInt(RATE).putInt(RATE * FRAME).putShort(FRAME.toShort()).putShort(32).put("data".toByteArray()).putInt(LENGTH - 44)
        }.array()
        private var at = 0
        private var address: Uri? = null
        override fun open(dataSpec: DataSpec): Long {
            transferInitializing(dataSpec); address = dataSpec.uri; at = dataSpec.position.toInt(); transferStarted(dataSpec)
            return (LENGTH - at).toLong()
        }
        override fun read(buffer: ByteArray, offset: Int, length: Int): Int {
            if (at >= LENGTH) return C.RESULT_END_OF_INPUT
            val count = minOf(length, LENGTH - at)
            buffer.fill(0, offset, offset + count)
            if (at < head.size) head.copyInto(buffer, offset, at, minOf(head.size, at + count))
            at += count; bytesTransferred(count)
            return count
        }
        override fun getUri() = address
        override fun close() { if (address != null) { address = null; transferEnded() } }
        companion object { const val RATE = 293_000; const val FRAME = 32; const val LENGTH = 2_000_000_000 }
    }

    /** Takes what is due, as a decoder does. */
    private class Ears : BaseRenderer(C.TRACK_TYPE_AUDIO) {
        private val sample = DecoderInputBuffer(DecoderInputBuffer.BUFFER_REPLACEMENT_MODE_NORMAL)
        private var readUs = 0L
        override fun getName() = "ears"
        override fun supportsFormat(format: Format) = RendererCapabilities.create(
            if (format.sampleMimeType == MimeTypes.AUDIO_RAW) C.FORMAT_HANDLED else C.FORMAT_UNSUPPORTED_TYPE)
        override fun onPositionReset(positionUs: Long, joining: Boolean) { readUs = positionUs }
        override fun render(positionUs: Long, elapsedRealtimeUs: Long) {
            while (readUs < positionUs + 200_000) {
                sample.clear()
                if (readSource(formatHolder, sample, 0) == C.RESULT_NOTHING_READ) return
                if (sample.data != null) readUs = sample.timeUs
            }
        }
        override fun isReady() = isSourceReady
        override fun isEnded() = false
    }

    /** How often the player says that it begins or stops to load, in ten seconds with a full buffer. */
    private fun turns(control: LoadControl): Int {
        val player = ExoPlayer.Builder(RuntimeEnvironment.getApplication(), { _, _, _, _, _ -> arrayOf<Renderer>(Ears()) })
            .setLoadControl(control).build()
        var turns = 0
        fun pass(ms: Int) = repeat(ms / 10) {
            ShadowSystemClock.advanceBy(Duration.ofMillis(10))
            shadowOf(player.playbackLooper).idle()
            Thread.sleep(1) // Loading takes a thread and a clock of its own.
            shadowOf(Looper.getMainLooper()).idle()
        }
        try {
            player.setMediaSource(ProgressiveMediaSource.Factory(DataSource.Factory { Film() }).createMediaSource(MediaItem.fromUri("film://large")))
            player.prepare(); player.play()
            pass(3_000)
            // A slow machine fills the buffer later than the player's clock expects.
            val limit = System.nanoTime() + 60_000_000_000
            while ((player.playbackState != Player.STATE_READY || player.isLoading) && System.nanoTime() < limit) pass(10)
            assertEquals(Player.STATE_READY, player.playbackState)
            assertFalse("The buffer is full", player.isLoading)
            val from = player.currentPosition
            player.addListener(object : Player.Listener { override fun onIsLoadingChanged(isLoading: Boolean) { turns++ } })
            pass(10_000)
            assertTrue("It plays on: ${player.currentPosition - from} ms", player.currentPosition - from in 9_500..10_500)
            assertTrue("It stays loaded: ${player.totalBufferedDuration} ms", player.totalBufferedDuration > 2_000)
        } finally { player.release() }
        return turns
    }

    @Test fun aFullBufferDoesNotSetThePlayerOffManyTimesASecond() {
        val before = turns(DefaultLoadControl.Builder().setBufferDurationsMs(50_000, 120_000, 2_500, 8_000).setTargetBufferBytes(48 * megabyte).build())
        val now = turns(PlaybackReadinessLoadControl(48 * megabyte, PlaybackBufferReadiness(), minBufferMs = 50_000))
        println("RHYTHM media3=$before ours=$now in 10 s")
        assertTrue("Media3 by itself: $before", before > 60)
        assertTrue("With a margin: $now", now <= 60)
    }
}
