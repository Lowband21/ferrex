@file:androidx.annotation.OptIn(androidx.media3.common.util.UnstableApi::class)

package com.ferrex.android.core.playback

import androidx.media3.common.C
import androidx.media3.common.MimeTypes
import androidx.media3.common.PlaybackException
import androidx.media3.decoder.ffmpeg.FfmpegLibrary
import androidx.media3.exoplayer.ExoPlaybackException
import androidx.media3.exoplayer.ExoPlayer
import androidx.media3.exoplayer.audio.AudioSink

/** One local decoder retry per prepared item, never a new controller or server operation. */
internal class AudioDecoderRecovery(
    private val preferSoftware: (String) -> Unit,
    private val outputRefused: (String) -> Unit = {},
    private val softwareSupports: (String) -> Boolean = FfmpegLibrary::supportsFormat,
) {
    private var attempted = false

    fun resetForMediaItem() { attempted = false }

    fun retry(player: ExoPlayer, error: PlaybackException, authorized: () -> Boolean): Boolean {
        val failure = error as? ExoPlaybackException ?: return false
        val format = failure.rendererFormat ?: return false
        val mime = format.sampleMimeType ?: return false
        if (attempted || failure.type != ExoPlaybackException.TYPE_RENDERER || !MimeTypes.isAudio(mime) ||
            (failure.errorCode !in DECODER_FAILURES && !passthroughOutputFailed(failure)) ||
            failure.rendererName != "MediaCodecAudioRenderer" || format.cryptoType != C.CRYPTO_TYPE_NONE ||
            !softwareSupports(mime) || player.playerError !== error || player.currentMediaItem == null || !authorized()) return false

        val index = player.currentMediaItemIndex
        val position = player.currentPosition.coerceAtLeast(0)
        val playWhenReady = player.playWhenReady
        attempted = true
        preferSoftware(mime)
        if (passthroughOutputFailed(failure)) outputRefused(mime)
        PlaybackDiagnosticLog.warn("Media3Playback", "Retrying audio with FFmpeg mime=$mime at ${position}ms")
        // Stop retains the existing item and track parameters. The Runtime
        // owner supplies authorization and fences this mutation; no ticket,
        // media route, native generation, SDK journal or server request is made here.
        player.stop()
        if (!authorized()) return false
        player.seekTo(index, position)
        player.prepare()
        player.playWhenReady = playWhenReady
        return true
    }

    private companion object {
        val DECODER_FAILURES = setOf(PlaybackException.ERROR_CODE_DECODER_INIT_FAILED, PlaybackException.ERROR_CODE_DECODING_FAILED)

        /**
         * The route advertised an encoded format (e.g. DTS over a USB sink) and then could not open an
         * AudioTrack for it. Decoding to PCM in software avoids that output; a PCM sink failure does not
         * qualify, since software decoding would hit the same output.
         */
        fun passthroughOutputFailed(failure: ExoPlaybackException): Boolean {
            if (failure.errorCode != PlaybackException.ERROR_CODE_AUDIO_TRACK_INIT_FAILED) return false
            val sinkMime = (failure.cause as? AudioSink.InitializationException)?.format?.sampleMimeType
            return sinkMime != null && sinkMime != MimeTypes.AUDIO_RAW
        }
    }
}
