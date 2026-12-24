@file:androidx.annotation.OptIn(androidx.media3.common.util.UnstableApi::class)
package com.ferrex.android.core.playback

import android.content.Context
import android.content.pm.PackageManager
import android.hardware.display.DisplayManager
import android.media.MediaCodecInfo.CodecProfileLevel
import android.view.Display
import androidx.media3.common.AudioAttributes
import androidx.media3.common.C
import androidx.media3.common.Format
import androidx.media3.common.MimeTypes
import androidx.media3.common.util.Util
import androidx.media3.exoplayer.audio.AudioCapabilities
import androidx.media3.exoplayer.mediacodec.MediaCodecUtil
import com.ferrex.connectivity.FilmAudioSupport
import com.ferrex.connectivity.FilmChroma
import com.ferrex.connectivity.FilmDevice
import com.ferrex.connectivity.FilmHdr
import com.ferrex.connectivity.FilmPlayer
import com.ferrex.connectivity.FilmScreen
import com.ferrex.connectivity.FilmStreamSupport
import com.ferrex.connectivity.FilmSubtitleFormat
import com.ferrex.connectivity.FilmVideoSupport
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext
import java.util.concurrent.ConcurrentHashMap

/** Asks Android what this device can play. [filmDevice] says it in the server's terms. */
internal class AndroidFilmDevice(private val context: Context) {
    private val sound = AndroidAudioOutput(context)
    private val tv = context.packageManager.hasSystemFeature(PackageManager.FEATURE_LEANBACK)

    /** They stay the same while the app runs. Screens and speakers come and go. */
    private val decoders by lazy {
        val all = VIDEO_CODECS.keys.plus(MimeTypes.VIDEO_DOLBY_VISION).flatMap(::decodersFor)
        // Every device has this one. Without it Android did not answer, which must not pass for an answer.
        check(all.any { it.mimeType == MimeTypes.VIDEO_H264 }) { "Android names no video decoders" }
        all
    }
    private val video = ConcurrentHashMap<Map<String, Double>, List<FilmVideoSupport>>()

    /** What this device can play within [limits], see [DecoderLimits]. */
    suspend fun describe(limits: Map<String, Double>): FilmDevice = withContext(Dispatchers.Default) {
        val video = video.getOrPut(limits) {
            decoders.flatMap { it.support(tv, limits) }.distinctBy {
                listOf(it.codec, it.profiles, it.maxWidth, it.maxHeight, it.maxFrameRate, it.bitDepth, it.dolbyVision.toList())
            }
        }
        val size = Util.getCurrentDisplayModeSize(context)
        val receiver = AudioCapabilities.getCapabilities(context,
            AudioAttributes.Builder().setUsage(C.USAGE_MEDIA).setContentType(C.AUDIO_CONTENT_TYPE_MOVIE).build(), null)
        filmDevice(DeviceFacts(video, size.x, size.y, context.hdrTypes(),
            passthrough = RECEIVER_CODECS.filterValues { encodings -> encodings.any(receiver::supportsEncoding) }.keys,
            channels = sound.channels(), tv = tv))
    }

    private fun decodersFor(mimeType: String) = MediaCodecUtil.getDecoderInfos(mimeType, false, false).map { decoder ->
        VideoDecoder(mimeType, decoder.softwareOnly, decoder.profileLevels.map { it.profile }.toSet(),
            decoder::isVideoSizeAndRateSupportedV21)
    }
}

/** [Display.HdrCapabilities] types of the screen that is in use. */
internal fun Context.hdrTypes(): Set<Int> {
    val screen = getSystemService(DisplayManager::class.java)?.getDisplay(Display.DEFAULT_DISPLAY)
    @Suppress("DEPRECATION") // What replaces it also lists the types that the owner of the device has turned off.
    return screen?.hdrCapabilities?.supportedHdrTypes?.toSet().orEmpty()
}

internal class VideoDecoder(
    val mimeType: String,
    val softwareOnly: Boolean,
    /** [CodecProfileLevel] constants. */
    val profiles: Set<Int>,
    /** Whether it keeps up with pictures of this width and height at this many a second. */
    val takes: (Int, Int, Double) -> Boolean,
)

internal class DeviceFacts(
    val video: List<FilmVideoSupport>,
    val width: Int,
    val height: Int,
    val hdrTypes: Set<Int>,
    /** Codecs that a receiver takes as they are. */
    val passthrough: Set<String>,
    val channels: Int,
    val tv: Boolean,
)

private val VIDEO_CODECS = mapOf(
    MimeTypes.VIDEO_H264 to "h264", MimeTypes.VIDEO_H265 to "hevc", MimeTypes.VIDEO_AV1 to "av1",
    MimeTypes.VIDEO_VP9 to "vp9", MimeTypes.VIDEO_VP8 to "vp8", MimeTypes.VIDEO_MPEG2 to "mpeg2video",
    MimeTypes.VIDEO_MP4V to "mpeg4", MimeTypes.VIDEO_H263 to "h263", MimeTypes.VIDEO_VC1 to "vc1",
)

private val TEN_BIT = mapOf(
    MimeTypes.VIDEO_H264 to setOf(CodecProfileLevel.AVCProfileHigh10),
    MimeTypes.VIDEO_H265 to setOf(CodecProfileLevel.HEVCProfileMain10, CodecProfileLevel.HEVCProfileMain10HDR10,
        CodecProfileLevel.HEVCProfileMain10HDR10Plus),
    MimeTypes.VIDEO_AV1 to setOf(CodecProfileLevel.AV1ProfileMain10, CodecProfileLevel.AV1ProfileMain10HDR10,
        CodecProfileLevel.AV1ProfileMain10HDR10Plus),
    MimeTypes.VIDEO_VP9 to setOf(CodecProfileLevel.VP9Profile2, CodecProfileLevel.VP9Profile2HDR,
        CodecProfileLevel.VP9Profile2HDR10Plus),
)

/** The codec that carries each Dolby Vision profile, and the profile's number. */
private val DOLBY_VISION = mapOf(
    CodecProfileLevel.DolbyVisionProfileDvheDtr to ("hevc" to 4),
    CodecProfileLevel.DolbyVisionProfileDvheStn to ("hevc" to 5),
    CodecProfileLevel.DolbyVisionProfileDvheDtb to ("hevc" to 7),
    CodecProfileLevel.DolbyVisionProfileDvheSt to ("hevc" to 8),
    CodecProfileLevel.DolbyVisionProfileDvavSe to ("h264" to 9),
    CodecProfileLevel.DolbyVisionProfileDvav110 to ("av1" to 10),
)

private val SIZES = listOf(7680 to 4320, 4096 to 2160, 3840 to 2160, 2560 to 1440, 1920 to 1080, 1280 to 720, 720 to 576)
private val RATES = listOf(24.0, 25.0, 30.0, 50.0, 60.0, 120.0)

/**
 * What Media3 finds in a file and this app then decodes, on Android's decoders or the packaged FFmpeg one. ALAC and
 * the older Dolby and MPEG formats are missing on purpose: in Matroska files Media3 leaves such tracks out, and the
 * film would play without a sound.
 */
private val AUDIO_CODECS = listOf("aac", "ac3", "eac3", "dts", "truehd", "flac", "opus", "vorbis", "mp3", "mp2",
    "pcm_s16le", "pcm_s24le", "pcm_s32le", "pcm_f32le", "pcm_s16be", "pcm_u8")
private val VOICE_CODECS = listOf("amr_nb", "amr_wb")
private val RECEIVER_CODECS = mapOf(
    "ac3" to listOf(C.ENCODING_AC3), "eac3" to listOf(C.ENCODING_E_AC3, C.ENCODING_E_AC3_JOC),
    "dts" to listOf(C.ENCODING_DTS, C.ENCODING_DTS_HD), "truehd" to listOf(C.ENCODING_DOLBY_TRUEHD),
)

/** The server's name for the codec of a picture. */
internal fun Format.filmCodec(): String? = VIDEO_CODECS[sampleMimeType] ?: when {
    sampleMimeType != MimeTypes.VIDEO_DOLBY_VISION -> null
    codecs.orEmpty().startsWith("dav1") -> "av1"
    codecs.orEmpty().startsWith("dva") -> "h264"
    else -> "hevc"
}

/** Several where a smaller picture can come so much faster that the largest one alone would hide it. */
internal fun VideoDecoder.support(tv: Boolean, limits: Map<String, Double> = emptyMap()): List<FilmVideoSupport> {
    val codecs = VIDEO_CODECS[mimeType]?.let(::listOf) ?: profiles.mapNotNull { DOLBY_VISION[it]?.first }
    val most = codecs.mapNotNull(limits::get).minOrNull() ?: Double.MAX_VALUE
    val sizes = mutableListOf<Triple<Int, Int, Double>>()
    for ((width, height) in SIZES) {
        // A processor decodes less than it says, and the one in a TV much less.
        if (softwareOnly && height > (if (tv) 720 else 1080)) continue
        val rate = RATES.takeWhile { (!softwareOnly || it <= 30) && width * height * it <= most && takes(width, height, it) }
            .lastOrNull() ?: continue
        if (sizes.none { (w, h, r) -> w * h * r >= width * height * rate }) sizes += Triple(width, height, rate)
    }
    fun describe(codec: String, tenBit: Boolean, dolbyVision: List<Int> = emptyList()) = sizes.map { (width, height, rate) ->
        FilmVideoSupport(codec = codec,
            profiles = if (codec != "mpeg4") emptyList() else listOfNotNull("Simple Profile",
                "Advanced Simple Profile".takeIf { CodecProfileLevel.MPEG4ProfileAdvancedSimple in profiles }),
            tags = emptyList(),
            maxWidth = width.toUInt(), maxHeight = height.toUInt(), maxFrameRate = rate, maxBitRate = null,
            bitDepth = if (tenBit) 10u else 8u, chroma = listOf(FilmChroma.C420),
            dolbyVision = ByteArray(dolbyVision.size) { dolbyVision[it].toByte() })
    }
    if (mimeType != MimeTypes.VIDEO_DOLBY_VISION)
        return describe(VIDEO_CODECS.getValue(mimeType), TEN_BIT[mimeType].orEmpty().any(profiles::contains))
    return profiles.mapNotNull(DOLBY_VISION::get).groupBy({ it.first }, { it.second })
        .flatMap { (codec, numbers) -> describe(codec, codec != "h264", numbers.sorted()) }
}

internal fun filmDevice(facts: DeviceFacts): FilmDevice {
    val dolbyVision = Display.HdrCapabilities.HDR_TYPE_DOLBY_VISION in facts.hdrTypes && facts.video.any { it.dolbyVision.isNotEmpty() }
    // Media3 leaves a Dolby Vision decoder alone on any other screen, and plays the HDR10 picture underneath.
    val video = facts.video.filter { dolbyVision || it.dolbyVision.isEmpty() }
    val hdr = listOfNotNull(
        FilmHdr.HDR10.takeIf { Display.HdrCapabilities.HDR_TYPE_HDR10 in facts.hdrTypes },
        FilmHdr.HDR10_PLUS.takeIf { Display.HdrCapabilities.HDR_TYPE_HDR10_PLUS in facts.hdrTypes },
        FilmHdr.HLG.takeIf { Display.HdrCapabilities.HDR_TYPE_HLG in facts.hdrTypes },
        FilmHdr.DOLBY_VISION.takeIf { dolbyVision },
    )
    fun audio(codec: String, channels: Int) = FilmAudioSupport(codec, channels.toUShort(), codec in facts.passthrough)
    val surround = facts.passthrough.any { it == "ac3" || it == "eac3" }
    return FilmDevice(
        players = listOf(FilmPlayer(
            name = MEDIA3_PLAYER,
            // Media3 also reads AVI and FLV, but times the pictures of the first wrongly and cannot seek in most of the second.
            containers = listOf("matroska", "mp4", "mpegts", "mpeg"),
            video = video,
            audio = AUDIO_CODECS.map { audio(it, 8) } + VOICE_CODECS.map { audio(it, 1) },
            subtitles = listOf("subrip", "ass", "ssa", "webvtt", "mov_text", "hdmv_pgs_subtitle", "dvb_subtitle"),
            subtitleFiles = listOf(FilmSubtitleFormat.ASS, FilmSubtitleFormat.SRT, FilmSubtitleFormat.WEB_VTT),
            hdr = hdr,
            // Android converts these for a screen that shows less.
            toneMaps = listOf(FilmHdr.HDR10, FilmHdr.HDR10_PLUS, FilmHdr.HLG) - hdr.toSet(),
            // A TV's decoder does, being made for broadcasts. A phone's shows the lines.
            deinterlaces = facts.tv,
            stream = FilmStreamSupport(
                video = listOf("h264", "hevc", "av1", "vp9").filter { codec -> video.any { it.codec == codec } },
                audio = listOf("aac", "ac3", "eac3", "flac", "opus"),
                audioTracks = true, subtitles = true, adaptive = true,
            ),
        )),
        screen = FilmScreen(maxOf(facts.width, facts.height).toUInt(), minOf(facts.width, facts.height).toUInt()),
        audioChannels = maxOf(facts.channels, if (surround) 6 else 2).toUShort(),
    )
}
