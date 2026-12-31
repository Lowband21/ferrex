@file:androidx.annotation.OptIn(androidx.media3.common.util.UnstableApi::class)

package com.ferrex.android.core.broadcast

import android.app.Application
import android.os.Looper
import androidx.media3.common.C
import androidx.media3.common.Format
import androidx.media3.common.MimeTypes
import androidx.media3.common.Player
import androidx.media3.decoder.DecoderInputBuffer
import androidx.media3.exoplayer.BaseRenderer
import androidx.media3.exoplayer.ExoPlayer
import androidx.media3.exoplayer.Renderer
import androidx.media3.exoplayer.RendererCapabilities
import com.ferrex.android.core.channels.ChannelCredentials
import com.ferrex.android.core.channels.channelBinding
import java.time.Duration
import java.util.UUID
import java.util.concurrent.ConcurrentLinkedQueue
import java.util.concurrent.atomic.AtomicInteger
import kotlinx.coroutines.runBlocking
import okhttp3.mockwebserver.Dispatcher
import okhttp3.mockwebserver.MockResponse
import okhttp3.mockwebserver.MockWebServer
import okhttp3.mockwebserver.RecordedRequest
import okio.Buffer
import org.junit.Assert.*
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config
import org.robolectric.shadows.ShadowSystemClock

/**
 * Uses the player's HLS loader, MPEG-TS extractor, track selection and playback clock. Only the
 * device's final audio output is replaced.
 */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [35], application = Application::class)
class GrowingBroadcastTest {
    private class AudioSink : BaseRenderer(C.TRACK_TYPE_AUDIO) {
        private val sample = DecoderInputBuffer(DecoderInputBuffer.BUFFER_REPLACEMENT_MODE_NORMAL)
        private var until = 0L
        val frames = AtomicInteger()

        override fun getName() = "Test audio sink"

        override fun supportsFormat(format: Format) =
            RendererCapabilities.create(
                if (format.sampleMimeType == MimeTypes.AUDIO_AAC) C.FORMAT_HANDLED
                else C.FORMAT_UNSUPPORTED_TYPE
            )

        override fun onPositionReset(positionUs: Long, joining: Boolean) {
            until = positionUs
        }

        override fun render(positionUs: Long, elapsedRealtimeUs: Long) {
            while (until < positionUs + 100_000) {
                sample.clear()
                when (readSource(formatHolder, sample, 0)) {
                    C.RESULT_NOTHING_READ -> return
                    C.RESULT_BUFFER_READ -> {
                        if (sample.isEndOfStream) return
                        until = sample.timeUs
                        frames.incrementAndGet()
                    }
                }
            }
        }

        override fun isReady() = isSourceReady

        override fun isEnded() = false
    }

    private class Stream(val key: String) : Dispatcher() {
        private val sound =
            requireNotNull(javaClass.getResourceAsStream("/broadcast/silent.ts")).use {
                it.readBytes()
            }
        val count = AtomicInteger(8)
        val requests = ConcurrentLinkedQueue<RecordedRequest>()

        override fun dispatch(request: RecordedRequest): MockResponse {
            requests.add(request)
            val file = request.requestUrl?.pathSegments?.last()
            if (file?.endsWith(".ts") == true) {
                return MockResponse()
                    .addHeader("Content-Type", "video/mp2t")
                    .setBody(Buffer().write(sound))
            }
            if (file != "index.m3u8") return MockResponse().setResponseCode(404)
            val manifest = buildString {
                appendLine("#EXTM3U")
                appendLine("#EXT-X-VERSION:6")
                appendLine("#EXT-X-TARGETDURATION:2")
                appendLine("#EXT-X-MEDIA-SEQUENCE:0")
                if (request.path.orEmpty().contains("/$recording/")) {
                    appendLine("#EXT-X-PLAYLIST-TYPE:EVENT")
                    appendLine("#EXT-X-START:TIME-OFFSET=0,PRECISE=YES")
                }
                repeat(count.get()) { part ->
                    // Reuse a short silent transport. Every part begins a new MPEG clock.
                    if (part > 0) appendLine("#EXT-X-DISCONTINUITY")
                    // 64 AAC frames at 32 kHz, including the encoder delay.
                    appendLine("#EXTINF:2.048,")
                    appendLine("$part.ts?key=$key")
                }
            }
            return MockResponse()
                .addHeader("Content-Type", "application/vnd.apple.mpegurl")
                .setBody(manifest)
        }

        val recording = UUID.randomUUID().toString()

        fun ticket(capture: Boolean): ScreenTicket {
            val id = if (capture) recording else UUID.randomUUID().toString()
            return ScreenTicket(id, "/api/v1/live/screens/$id/index.m3u8?key=$key", capture, 1800)
        }
    }

    @Test(timeout = 60_000)
    fun recordingGrowsWhilePausedAndSeeksInBothDirections() = runBlocking {
        val stream = Stream(UUID.randomUUID().toString())
        val server = MockWebServer()
        server.dispatcher = stream
        server.start()
        val sink = AudioSink()
        val player =
            ExoPlayer.Builder(
                    RuntimeEnvironment.getApplication(),
                    { _, _, _, _, _ -> arrayOf<Renderer>(sink) },
                )
                .build()
        fun pass() {
            ShadowSystemClock.advanceBy(Duration.ofMillis(10))
            shadowOf(player.playbackLooper).idle()
            Thread.sleep(2)
            shadowOf(Looper.getMainLooper()).idle()
            player.playerError?.let { throw AssertionError("ExoPlayer rejected the stream", it) }
        }
        fun until(step: String, check: () -> Boolean) {
            val deadline = System.nanoTime() + 12_000_000_000
            while (!check() && System.nanoTime() < deadline) pass()
            assertTrue(
                "$step state=${player.playbackState} position=${player.currentPosition} duration=${player.duration} frames=${sink.frames} requests=${stream.requests.size}",
                check(),
            )
        }
        try {
            val session =
                BroadcastTransport(this, { ChannelCredentials("control") { true } }, { true })
                    .session(channelBinding(server.url("/").toString()))
            val capture = stream.ticket(true)
            player.openBroadcast(session.decoder(capture), capture)
            player.prepare()
            until("beginning") { player.playbackState == Player.STATE_READY }
            assertEquals(0L, player.currentPosition)
            assertNull(player.growingPosition())
            assertEquals(16_384L, player.duration)
            player.play()
            until("clock advancing") { player.currentPosition >= 5_000 }
            assertTrue(sink.frames.get() > 10)
            player.pause()
            val held = requireNotNull(player.growingPosition())
            stream.count.set(12)
            until("more closed segments") { player.duration == 24_576L }
            assertFalse(player.playWhenReady)
            assertTrue(kotlin.math.abs(player.currentPosition - held) <= 100)
            assertTrue(player.secondsBehindLive() >= 16)
            player.seekTo(1_000L)
            until("rewind paused") {
                player.playbackState == Player.STATE_READY && player.currentPosition in 900L..1_100L
            }
            assertFalse(player.playWhenReady)
            assertTrue(requireNotNull(player.growingPosition()) in 900L..1_100L)
            player.play()
            until("play through a reset") { player.currentPosition >= 3_000 }
            player.jumpToLive(capture)
            until("new edge") {
                player.playbackState == Player.STATE_READY && player.secondsBehindLive() <= 2
            }
            assertTrue(player.playWhenReady)
            player.pause()
            val live = stream.ticket(false)
            player.openBroadcast(session.decoder(live), live)
            player.prepare()
            until("live start") {
                player.playbackState == Player.STATE_READY && player.duration == 24_576L
            }
            assertTrue(
                "A live tune must not start at zero",
                player.currentPosition in 16_000L..24_575L,
            )
            assertTrue(
                stream.requests.any { it.requestUrl?.encodedPath?.endsWith("/0.ts") == true }
            )
            assertTrue(
                stream.requests.any { it.requestUrl?.encodedPath?.endsWith("/11.ts") == true }
            )
            stream.requests.forEach {
                assertEquals(stream.key, it.requestUrl?.queryParameter("key"))
                assertNull(it.getHeader("Authorization"))
            }
        } finally {
            player.release()
            server.shutdown()
        }
    }
}
