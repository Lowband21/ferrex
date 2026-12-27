@file:androidx.annotation.OptIn(androidx.media3.common.util.UnstableApi::class)
package com.ferrex.android.core.playback

import android.annotation.SuppressLint
import android.content.Context
import android.content.pm.PackageManager
import android.media.AudioAttributes
import android.media.AudioDeviceInfo
import android.media.AudioFormat
import android.media.AudioManager
import android.media.AudioTrack
import android.os.Build
import androidx.media3.common.Format
import androidx.media3.common.MimeTypes
import androidx.media3.common.util.Util
import com.ferrex.presentation.core.AudioOutputFit

/** Route evidence only. A connected HDMI port alone is not evidence of an active 7.1 output. */
internal class AndroidAudioOutput(context: Context) {
    private val manager = context.getSystemService(AudioManager::class.java)
    private val tv = context.packageManager.hasSystemFeature(PackageManager.FEATURE_LEANBACK)
    private val attributes = AudioAttributes.Builder().setUsage(AudioAttributes.USAGE_MEDIA)
        .setContentType(AudioAttributes.CONTENT_TYPE_MOVIE).build()

    fun fit(format: Format): AudioOutputFit = runCatching { fit(format, true) }.getOrDefault(AudioOutputFit.UNKNOWN)
    fun pcmFit(format: Format): AudioOutputFit = runCatching { fit(format, false) }.getOrDefault(AudioOutputFit.UNKNOWN)
    @SuppressLint("WrongConstant") // Media3 names the platform's own encodings.
    private fun fit(format: Format, allowPassthrough: Boolean): AudioOutputFit {
        if (format.channelCount <= 0) return AudioOutputFit.UNKNOWN
        val mask = Util.getAudioTrackChannelConfig(format.channelCount)
        if (mask == 0) return AudioOutputFit.UNKNOWN
        val sampleRate = format.sampleRate.takeIf { it > 0 } ?: return routeFit(format.channelCount)
        val encoding = MimeTypes.getEncoding(format.sampleMimeType ?: "", format.codecs)
        // AAC/MP3 offload can decode into stereo; direct support alone does not prove surround.
        val bitstream = encoding in setOf(AudioFormat.ENCODING_AC3, AudioFormat.ENCODING_E_AC3,
            AudioFormat.ENCODING_E_AC3_JOC, AudioFormat.ENCODING_DTS, AudioFormat.ENCODING_DTS_HD,
            AudioFormat.ENCODING_DOLBY_TRUEHD, AudioFormat.ENCODING_AC4)
        if (allowPassthrough && bitstream && Build.VERSION.SDK_INT >= 29) {
            val encoded = AudioFormat.Builder().setEncoding(encoding).setSampleRate(sampleRate).setChannelMask(mask).build()
            val passthrough = if (Build.VERSION.SDK_INT >= 33)
                AudioManager.getDirectPlaybackSupport(encoded, attributes) and AudioManager.DIRECT_PLAYBACK_BITSTREAM_SUPPORTED != 0
            else {
                // Older APIs merge offload and bitstream. A direct format with no offload
                // support proves the bitstream path; ambiguous support stays conservative.
                val outputs = manager.getDevices(AudioManager.GET_DEVICES_OUTPUTS)
                val onlyStereo = outputs.isNotEmpty() && outputs.all { stereoDevice(it.type) }
                !onlyStereo && AudioTrack.isDirectPlaybackSupported(encoded, attributes) &&
                    !AudioManager.isOffloadedPlaybackSupported(encoded, attributes)
            }
            if (passthrough) return AudioOutputFit.PASSTHROUGH
        }
        if (spatializes(sampleRate, mask)) return AudioOutputFit.SPATIALIZED
        return routeFit(format.channelCount)
    }

    /** Sound channels the listener can tell apart, and 2 where Android does not say. */
    fun channels(): Int = maxOf(2, runCatching { pcmChannels() }.getOrNull() ?: 2,
        if (runCatching { spatializes(48_000, AudioFormat.CHANNEL_OUT_5POINT1) }.getOrDefault(false)) 6 else 2)

    /**
     * Whether decoded surround sound goes through Android's own mixer, and not to a TV or receiver as it is. A TV can
     * still be off when a film starts, so there Android's answer is not asked for.
     */
    fun mixesSurround(): Boolean = !tv && (Build.VERSION.SDK_INT < 29 || SURROUND.none { mask ->
        val pcm = AudioFormat.Builder().setEncoding(AudioFormat.ENCODING_PCM_16BIT).setSampleRate(48_000).setChannelMask(mask).build()
        runCatching {
            if (Build.VERSION.SDK_INT >= 33) AudioManager.getDirectPlaybackSupport(pcm, attributes) != AudioManager.DIRECT_PLAYBACK_NOT_SUPPORTED
            else AudioTrack.isDirectPlaybackSupported(pcm, attributes)
        }.getOrDefault(false)
    })

    private fun spatializes(sampleRate: Int, mask: Int): Boolean {
        if (Build.VERSION.SDK_INT < 32) return false
        val spatializer = manager.spatializer
        val pcm = AudioFormat.Builder().setEncoding(AudioFormat.ENCODING_PCM_16BIT).setSampleRate(sampleRate).setChannelMask(mask).build()
        return spatializer.isEnabled && spatializer.isAvailable &&
            runCatching { spatializer.canBeSpatialized(attributes, pcm) }.getOrDefault(false)
    }

    private fun routeFit(channels: Int): AudioOutputFit {
        val capacity = pcmChannels() ?: return AudioOutputFit.UNKNOWN
        return if (channels <= capacity) AudioOutputFit.NATIVE else AudioOutputFit.DOWNMIX
    }

    /** What every output in use plays without mixing channels together. Null where Android does not say. */
    private fun pcmChannels(): Int? {
        val routed = if (Build.VERSION.SDK_INT >= 33)
            runCatching { manager.getAudioDevicesForAttributes(attributes) }.getOrDefault(emptyList())
        else manager.getDevices(AudioManager.GET_DEVICES_OUTPUTS).toList().takeIf { devices ->
            // Older systems expose connections, not routing: only infer stereo when every possible output is stereo.
            devices.isNotEmpty() && devices.all { stereoDevice(it.type) }
        }.orEmpty()
        if (routed.isEmpty()) return null
        val counts = routed.map { device ->
            // channelCounts is a union across encodings: AC3 5.1 does not prove PCM 5.1.
            val pcm = if (Build.VERSION.SDK_INT >= 33) pcmChannelCapacity(device.audioProfiles.map {
                AudioOutputProfile(it.format, it.channelMasks.toList(), it.channelIndexMasks.toList())
            }) else null
            if (stereoDevice(device.type)) pcm?.coerceAtMost(2) ?: 2 else pcm
        }
        return if (counts.any { it == null }) null else counts.filterNotNull().minOrNull()
    }
}

private val SURROUND = listOf(AudioFormat.CHANNEL_OUT_5POINT1, AudioFormat.CHANNEL_OUT_7POINT1_SURROUND)

internal fun stereoDevice(type: Int): Boolean = type in setOf(
    AudioDeviceInfo.TYPE_BUILTIN_EARPIECE, AudioDeviceInfo.TYPE_BUILTIN_SPEAKER,
    AudioDeviceInfo.TYPE_WIRED_HEADSET, AudioDeviceInfo.TYPE_WIRED_HEADPHONES,
    AudioDeviceInfo.TYPE_BLUETOOTH_A2DP, AudioDeviceInfo.TYPE_BLUETOOTH_SCO,
)

/** Format-specific route facts, separate from Android's aggregate channel-count union. */
internal data class AudioOutputProfile(val encoding: Int, val channelMasks: List<Int>,
    val channelIndexMasks: List<Int> = emptyList())

internal fun pcmChannelCapacity(profiles: List<AudioOutputProfile>): Int? {
    val pcm = setOf(AudioFormat.ENCODING_PCM_8BIT, AudioFormat.ENCODING_PCM_16BIT,
        AudioFormat.ENCODING_PCM_FLOAT, AudioFormat.ENCODING_PCM_24BIT_PACKED, AudioFormat.ENCODING_PCM_32BIT)
    return profiles.asSequence().filter { it.encoding in pcm }.flatMap { profile ->
        val positioned = profile.channelMasks.filter { it != AudioFormat.CHANNEL_INVALID && it != AudioFormat.CHANNEL_OUT_DEFAULT }
        (positioned + profile.channelIndexMasks.filter { it != 0 }).asSequence().map(Integer::bitCount)
    }.filter { it > 0 }.maxOrNull()
}
