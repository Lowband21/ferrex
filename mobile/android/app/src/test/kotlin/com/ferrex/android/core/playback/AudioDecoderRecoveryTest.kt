@file:androidx.annotation.OptIn(androidx.media3.common.util.UnstableApi::class)

package com.ferrex.android.core.playback

import android.app.Application
import android.media.AudioTrack
import androidx.media3.common.C
import androidx.media3.common.Format
import androidx.media3.common.MediaItem
import androidx.media3.common.MimeTypes
import androidx.media3.common.PlaybackException
import androidx.media3.exoplayer.ExoPlaybackException
import androidx.media3.exoplayer.ExoPlayer
import androidx.media3.exoplayer.audio.AudioSink
import java.io.IOException
import java.lang.reflect.Proxy
import org.junit.Assert.*
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [28], application = Application::class)
class AudioDecoderRecoveryTest {
    private fun decoderError(mime: String = "audio/vnd.dts.hd", name: String = "MediaCodecAudioRenderer", crypto: Int = C.CRYPTO_TYPE_NONE,
                             code: Int = PlaybackException.ERROR_CODE_DECODING_FAILED): ExoPlaybackException =
        ExoPlaybackException.createForRenderer(IOException("decoder failed"), name, 1,
            Format.Builder().setSampleMimeType(mime).setChannelCount(6).setSampleRate(48000).setCryptoType(crypto).build(),
            C.FORMAT_HANDLED, false, code)

    private class PlayerState(var error: ExoPlaybackException, var authorized: Boolean = true) {
        val item = MediaItem.Builder().setMediaId("original-item").setUri("https://example.invalid/original-ticket").build()
        val calls = mutableListOf<String>()
        var onStop: () -> Unit = {}
        val player = Proxy.newProxyInstance(ExoPlayer::class.java.classLoader, arrayOf(ExoPlayer::class.java)) { _, method, args ->
            when (method.name) {
                "getPlayerError" -> error
                "getCurrentMediaItem" -> item
                "getCurrentMediaItemIndex" -> 2
                "getCurrentPosition" -> 12_345L
                "getPlayWhenReady" -> false // A paused session must remain paused.
                "stop" -> { calls += "stop"; onStop(); null }
                "seekTo" -> { calls += "seek:${args!![0]}:${args[1]}"; null }
                "prepare" -> { calls += "prepare"; null }
                "setPlayWhenReady" -> { calls += "play:${args!![0]}"; null }
                else -> error("Unexpected player operation: ${method.name}")
            }
        } as ExoPlayer
    }

    @Test fun recoversSameItemAtSamePositionWithPauseAndOnlyOneAttempt() {
        val state = PlayerState(decoderError())
        val selected = mutableListOf<String>()
        val recovery = AudioDecoderRecovery(selected::add) { true }
        assertTrue(recovery.retry(state.player, state.error) { state.authorized })
        assertEquals(listOf("audio/vnd.dts.hd"), selected)
        assertEquals(listOf("stop", "seek:2:12345", "prepare", "play:false"), state.calls)
        assertSame(state.item, state.player.currentMediaItem)
        assertFalse(recovery.retry(state.player, state.error) { true })
        assertEquals(4, state.calls.size)
    }

    @Test fun unrelatedFailuresAndStaleAuthorityNeverMutateThePlayer() {
        val failures = listOf(
            decoderError(mime = "video/hevc"),
            decoderError(name = "FfmpegAudioRenderer"),
            decoderError(crypto = C.CRYPTO_TYPE_FRAMEWORK),
            decoderError(code = PlaybackException.ERROR_CODE_AUDIO_TRACK_INIT_FAILED),
            ExoPlaybackException.createForSource(IOException("network"), PlaybackException.ERROR_CODE_IO_NETWORK_CONNECTION_FAILED),
        )
        failures.forEach { error ->
            val state = PlayerState(error)
            val recovery = AudioDecoderRecovery({ fail("Must not prefer software") }) { true }
            assertFalse(recovery.retry(state.player, error) { true })
            assertTrue(state.calls.isEmpty())
        }
        val state = PlayerState(decoderError(), authorized = false)
        val recovery = AudioDecoderRecovery({ fail("Stale authority") }) { true }
        assertFalse(recovery.retry(state.player, state.error) { state.authorized })
        assertFalse(recovery.retry(state.player, decoderError()) { true }) // Old callback, another actual player error.
        assertTrue(state.calls.isEmpty())
        assertFalse(AudioDecoderRecovery({ fail("Unsupported decoder") }) { false }.retry(state.player, state.error) { true })
    }

    private fun outputError(sinkMime: String): ExoPlaybackException {
        val input = Format.Builder().setSampleMimeType("audio/vnd.dts").setChannelCount(6).setSampleRate(48000).build()
        val sinkFormat = input.buildUpon().setSampleMimeType(sinkMime).build()
        val cause = AudioSink.InitializationException(AudioTrack.STATE_UNINITIALIZED, 48000, 252, 0, sinkFormat, false,
            UnsupportedOperationException("Cannot create AudioTrack"))
        return ExoPlaybackException.createForRenderer(cause, "MediaCodecAudioRenderer", 1, input, C.FORMAT_HANDLED, false,
            PlaybackException.ERROR_CODE_AUDIO_TRACK_INIT_FAILED)
    }

    @Test fun passthroughOutputThatCannotOpenFallsBackToSoftwareButPcmOutputDoesNot() {
        // A route (e.g. USB speakers) advertised DTS passthrough and then refused the encoded AudioTrack.
        val state = PlayerState(outputError(sinkMime = "audio/vnd.dts"))
        val selected = mutableListOf<String>()
        val refused = mutableListOf<String>()
        assertTrue(AudioDecoderRecovery(selected::add, refused::add) { true }.retry(state.player, state.error) { true })
        assertEquals(listOf("audio/vnd.dts"), selected)
        assertEquals("The next film need not try it", listOf("audio/vnd.dts"), refused)
        assertEquals(listOf("stop", "seek:2:12345", "prepare", "play:false"), state.calls)
        // Decoded PCM that cannot open its output would fail the same way in software.
        val pcm = PlayerState(outputError(sinkMime = MimeTypes.AUDIO_RAW))
        assertFalse(AudioDecoderRecovery({ fail("PCM output failure must not retry") }) { true }.retry(pcm.player, pcm.error) { true })
        assertTrue(pcm.calls.isEmpty())
    }

    @Test fun authorizationLostDuringStopPreventsReload() {
        val state = PlayerState(decoderError())
        state.onStop = { state.authorized = false }
        val recovery = AudioDecoderRecovery({}) { true }
        assertFalse(recovery.retry(state.player, state.error) { state.authorized })
        assertEquals(listOf("stop"), state.calls)
        assertFalse(recovery.retry(state.player, state.error) { true })
    }
}
