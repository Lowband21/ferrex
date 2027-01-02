@file:androidx.annotation.OptIn(androidx.media3.common.util.UnstableApi::class)
package com.ferrex.android.core.playback

import android.content.Context
import androidx.media3.common.C
import androidx.media3.exoplayer.audio.AudioSink
import androidx.media3.exoplayer.audio.DefaultAudioSink
import androidx.media3.exoplayer.audio.DefaultAudioSink.AudioTrackBufferSizeProvider

/**
 * Media3's way to the speakers, with buffers of [SoundBuffers].
 *
 * [platformSpeed] lets Android change the speed of what is already on its way. It only does so where it mixes the sound.
 * A TV or receiver can get surround sound as it is. Android then takes a new speed, says that the sound runs that fast,
 * and leaves it as it was. The picture runs ahead and is set back, all through a film that is kept in step with others.
 * So a TV gets its speed from Media3, which reaches the speakers after what is on its way.
 *
 * [pace] is the little that keeps this screen in step with one beside it. No output has to know of it.
 */
internal fun soundOutput(context: Context, floats: Boolean, platformSpeed: Boolean,
    pace: FinePace = FinePace()): AudioSink = DefaultAudioSink.Builder(context)
    .setAudioProcessorChain(PacedSound(pace))
    .setEnableFloatOutput(floats)
    .setEnableAudioTrackPlaybackParams(platformSpeed && AndroidAudioOutput(context).mixesSurround())
    .setAudioTrackBufferSizeProvider(SoundBuffers)
    .build()

/**
 * How much sound waits between this app and the speakers.
 *
 * Android plays none of it before the buffer is full: not at the start, and not after a jump or a dropout. Until then
 * the clock stands still, and the picture with it. Where Android changes the speed of playback, Media3 asks for eight
 * times its usual size, in case the film is to run eight times as fast. A receiver's codec then needs up to 20 seconds
 * of sound. A large film comes with more picture in that time than the player may load, so the wait has no end.
 */
internal object SoundBuffers : AudioTrackBufferSizeProvider {
    private const val PCM_MS = 750L

    /** The fastest that anyone can choose. Android takes a speed only with as many times its own minimum. */
    private const val FASTEST = 2.0

    override fun getBufferSizeInBytes(minBufferSizeInBytes: Int, encoding: Int, outputMode: Int, pcmFrameSize: Int,
        sampleRate: Int, bitrate: Int, maxAudioTrackPlaybackSpeed: Double): Int {
        val least = minBufferSizeInBytes.coerceAtLeast(0).toLong()
        if (outputMode == DefaultAudioSink.OUTPUT_MODE_PCM) {
            val bytes = maxOf(PCM_MS * sampleRate * pcmFrameSize / 1_000, (least * minOf(FASTEST, maxAudioTrackPlaybackSpeed)).toLong())
            return ((bytes + pcmFrameSize - 1) / pcmFrameSize * pcmFrameSize).toInt()
        }
        val second = if (outputMode == DefaultAudioSink.OUTPUT_MODE_PASSTHROUGH) encodedSecond(encoding, bitrate) else null
        // Android never changes the speed of what it does not decode.
        return second?.let { maxOf(it.toLong(), least).toInt() } ?: AudioTrackBufferSizeProvider.DEFAULT.getBufferSizeInBytes(
            minBufferSizeInBytes, encoding, outputMode, pcmFrameSize, sampleRate, bitrate, 1.0)
    }

    /**
     * About a second of an encoded soundtrack, in bytes. Matroska files do not say how many it has, and Media3 goes by
     * the most that the codec allows. Null where that is close enough to what films have.
     */
    private fun encodedSecond(encoding: Int, bitrate: Int): Int? = when {
        bitrate > 0 -> bitrate / 8
        // 384 to 1,536 kb/s.
        encoding == C.ENCODING_E_AC3 || encoding == C.ENCODING_E_AC3_JOC -> 96_000
        // 1,509 kb/s. Matroska files also call DTS-HD by this name, which has two or three times as much.
        encoding == C.ENCODING_DTS -> 192_000
        // 2 to 6 Mb/s, in bursts of 18.
        encoding == C.ENCODING_DTS_HD -> 768_000
        else -> null
    }
}
