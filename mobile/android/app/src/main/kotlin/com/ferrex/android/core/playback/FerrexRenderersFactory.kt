@file:androidx.annotation.OptIn(androidx.media3.common.util.UnstableApi::class)

package com.ferrex.android.core.playback

import android.content.Context
import android.media.AudioDeviceInfo
import android.media.AudioManager
import android.media.MediaCodecInfo.CodecProfileLevel
import android.os.Build
import android.os.Handler
import android.os.Looper
import android.view.Display
import androidx.media3.common.C
import androidx.media3.common.Format
import androidx.media3.common.MimeTypes
import androidx.media3.decoder.ffmpeg.FfmpegAudioRenderer
import androidx.media3.decoder.ffmpeg.FfmpegLibrary
import androidx.media3.exoplayer.DecoderReuseEvaluation
import androidx.media3.exoplayer.DefaultRenderersFactory
import androidx.media3.exoplayer.FormatHolder
import androidx.media3.exoplayer.Renderer
import androidx.media3.exoplayer.RendererCapabilities
import androidx.media3.exoplayer.audio.AudioRendererEventListener
import androidx.media3.exoplayer.audio.AudioSink
import androidx.media3.exoplayer.mediacodec.MediaCodecInfo
import androidx.media3.exoplayer.mediacodec.MediaCodecSelector
import androidx.media3.exoplayer.mediacodec.MediaCodecUtil
import androidx.media3.exoplayer.text.TextOutput
import androidx.media3.exoplayer.text.TextRenderer
import androidx.media3.exoplayer.video.MediaCodecVideoRenderer
import androidx.media3.exoplayer.video.VideoRendererEventListener
import androidx.media3.extractor.text.DefaultSubtitleParserFactory
import androidx.media3.extractor.text.SubtitleParser

/** Shared Media3 output readiness and platform-first audio with an audio-only software fallback. */
internal class FerrexRenderersFactory(
    private val context: Context,
    private val meter: PlayingSpectrum? = null,
    /**
     * Plays beside another player, which may hold the only output that takes encoded sound. Whatever the packaged decoder
     * knows then goes to the mixer, and no failure here says anything about the speakers.
     */
    private val beside: Boolean = false,
) : DefaultRenderersFactory(context) {
    @Volatile var outputReady: Boolean = false
        private set
    @Volatile private var softwareMime: String? = null

    /** Keeps the sound of this player in step with a screen beside it. */
    val pace = FinePace()

    init {
        // Explicitly add only the audio extension. No experimental FFmpeg video renderer.
        setExtensionRendererMode(EXTENSION_RENDERER_MODE_OFF)
        setEnableDecoderFallback(true)
        // Continuous ordinary rate changes must affect queued AudioTrack audio,
        // rather than wait for a software time-stretch processor to drain. On a TV they have to, see [soundOutput].
        // Native position observations still establish completion/alignment.
        setEnableAudioTrackPlaybackParams(true)
        check(FfmpegLibrary.isAvailable()) { "The packaged FFmpeg audio decoder could not be loaded" }
        PlaybackDiagnosticLog.info("Media3Playback", "FFmpeg audio decoder available: ${FfmpegLibrary.getVersion()}")
        outputChanged()
    }

    /** Called only by the current player's bounded, owner-authorized audio recovery. */
    fun preferSoftware(mime: String) { softwareMime = mime }

    fun outputRefused(mime: String) { if (!beside) RefusedSound.add(mime, speakers()) }

    /** Android also says so of the speakers that were there before this player. */
    fun outputChanged() = RefusedSound.connected(speakers())

    private fun speakers() = runCatching {
        context.getSystemService(AudioManager::class.java).getDevices(AudioManager.GET_DEVICES_OUTPUTS)
            .map { Speaker(it.type, it.productName.toString()) }.toSet()
    }.getOrDefault(emptySet())

    /** Whether the packaged decoder has to turn this into sound that every speaker takes. */
    fun decodesItself(mime: String?) = mime == softwareMime || RefusedSound.holds(mime) ||
        beside && mime != null && FfmpegLibrary.supportsFormat(mime)

    /** A genuinely new prepared item starts with the platform decoder again. */
    fun resetForMediaItem() { softwareMime = null }

    override fun buildAudioSink(context: Context, enableFloatOutput: Boolean, enableAudioTrackPlaybackParams: Boolean): AudioSink =
        soundOutput(context, enableFloatOutput, enableAudioTrackPlaybackParams, pace).let { meter?.observe(it) ?: it }

    override fun buildVideoRenderers(
        context: Context,
        extensionRendererMode: Int,
        mediaCodecSelector: MediaCodecSelector,
        enableDecoderFallback: Boolean,
        eventHandler: Handler,
        eventListener: VideoRendererEventListener,
        allowedVideoJoiningTimeMs: Long,
        out: ArrayList<Renderer>,
    ) {
        check(extensionRendererMode == EXTENSION_RENDERER_MODE_OFF)
        out += object : MediaCodecVideoRenderer(context, getCodecAdapterFactory(), mediaCodecSelector,
            allowedVideoJoiningTimeMs, enableDecoderFallback, eventHandler, eventListener,
            MAX_DROPPED_VIDEO_FRAME_COUNT_TO_NOTIFY) {
            // The service may prepare before a screen exists. Keep video samples in Media3's
            // queue until its caller supplies an output, instead of decoding onto an implicit
            // placeholder and migrating that codec later. Explicit preflight surfaces still qualify.
            override fun shouldInitCodec(codecInfo: MediaCodecInfo): Boolean {
                val ready = getSurface()?.isValid == true
                if (outputReady != ready) {
                    outputReady = ready
                    PlaybackDiagnosticLog.debug("Media3Playback", "video_output ready=$ready")
                }
                return ready && super.shouldInitCodec(codecInfo)
            }

            private fun decoded(format: Format) = format.withoutSecondLayer {
                Display.HdrCapabilities.HDR_TYPE_DOLBY_VISION in context.hdrTypes() &&
                    mediaCodecSelector.getDecoderInfos(MimeTypes.VIDEO_DOLBY_VISION, false, false).any { decoder ->
                        decoder.profileLevels.any { it.profile == CodecProfileLevel.DolbyVisionProfileDvheDtb }
                    }
            }
            override fun supportsFormat(mediaCodecSelector: MediaCodecSelector, format: Format): Int =
                super.supportsFormat(mediaCodecSelector, decoded(format))
            override fun onInputFormatChanged(formatHolder: FormatHolder): DecoderReuseEvaluation? {
                formatHolder.format = formatHolder.format?.let(::decoded)
                return super.onInputFormatChanged(formatHolder)
            }
        }
    }

    override fun buildAudioRenderers(
        context: Context,
        extensionRendererMode: Int,
        mediaCodecSelector: MediaCodecSelector,
        enableDecoderFallback: Boolean,
        audioSink: AudioSink,
        eventHandler: Handler,
        eventListener: AudioRendererEventListener,
        out: ArrayList<Renderer>,
    ) {
        // PCM goes through Media3's existing AudioTrack sink and Android's
        // route mixer. Preserve all channels, including dialogue in the centre;
        // do not truncate 5.1 to its first two channels or force TVs to stereo.
        // The shared sink keeps one listener, owned by the last renderer constructed.
        // Build FFmpeg first so the platform renderer owns it: only its listener
        // forwards audio capability changes (HDMI, ARC, Bluetooth) to track selection.
        val software = FfmpegAudioRenderer(eventHandler, eventListener, audioSink)
        val first = out.size
        super.buildAudioRenderers(
            context, EXTENSION_RENDERER_MODE_OFF, mediaCodecSelector, enableDecoderFallback,
            audioSink, eventHandler, eventListener, out,
        )
        for (index in first until out.size) out[index] = softwareGated(out[index], ::decodesItself)
        out += software
    }

    override fun buildTextRenderers(
        context: Context,
        output: TextOutput,
        outputLooper: Looper,
        extensionRendererMode: Int,
        out: ArrayList<Renderer>,
    ) {
        out += subtitleRenderer(output, outputLooper)
    }
}

internal data class Speaker(val type: Int, val name: String)

/**
 * What the speakers in use do not take as it is, whatever Android says of them. A player lasts for one film, and the
 * next one with such sound would only start, fail and load again as well.
 */
internal object RefusedSound {
    @Volatile private var refused = emptySet<String>()
    private var speakers = emptySet<Speaker>()

    fun holds(mime: String?) = mime in refused

    @Synchronized fun add(mime: String, by: Set<Speaker>) { connected(by); refused = refused + mime }

    /** Other speakers may take it. */
    @Synchronized fun connected(now: Set<Speaker>) {
        if (now == speakers) return
        speakers = now
        refused = if (Build.VERSION.SDK_INT < 33 && now.any { it.type in USB }) ONLY_HDMI else emptySet()
    }

    /** Media goes there as long as one is connected. Before Android 13 the answer is that of HDMI all the same. */
    private val USB = setOf(AudioDeviceInfo.TYPE_USB_DEVICE, AudioDeviceInfo.TYPE_USB_HEADSET, AudioDeviceInfo.TYPE_USB_ACCESSORY)

    /** Without those of Dolby Digital, which a SHIELD decodes for USB speakers. */
    private val ONLY_HDMI = setOf(MimeTypes.AUDIO_DTS, MimeTypes.AUDIO_DTS_HD, MimeTypes.AUDIO_DTS_X, MimeTypes.AUDIO_DTS_EXPRESS, MimeTypes.AUDIO_TRUEHD)
}

/**
 * The HDR10 picture inside the Dolby Vision of a disc, profile 7. Every HEVC decoder plays it and skips the second
 * layer. Media3 falls back to such a picture by itself in the other profiles that have one, but refuses this one on
 * a device where [playsDolbyVision] is false.
 */
internal fun Format.withoutSecondLayer(playsDolbyVision: () -> Boolean): Format =
    if (sampleMimeType != MimeTypes.VIDEO_DOLBY_VISION ||
        MediaCodecUtil.getCodecProfileAndLevel(this)?.first != CodecProfileLevel.DolbyVisionProfileDvheDtb ||
        playsDolbyVision()) this
    // Media3 checks the size as well, so the lowest level says enough.
    else buildUpon().setSampleMimeType(MimeTypes.VIDEO_H265).setCodecs("hvc1.2.4.L30.B0").build()

/**
 * Media3 parses subtitles while it extracts them. For PGS that PNG-encodes every display set of
 * every PGS track on the loader thread (Cue.toSerializableBundle), only for the playback thread
 * to decode the PNG again. PGS samples therefore stay raw and [subtitleRenderer] decodes just the
 * selected track, on its own decoder thread. The cost: Media3 updates raw subtitles only while the
 * renderer is started, so after a seek or a track change while paused, PGS shows on resume.
 * Text keeps extraction-time parsing: only that path merges overlapping SSA/SRT/WebVTT events
 * carried in separate samples. DVB keeps it too: legacy decoding resets its page state on seeks.
 */
internal object ExtractionSubtitleParsers : SubtitleParser.Factory {
    private val parsers = DefaultSubtitleParserFactory()

    override fun supportsFormat(format: Format): Boolean =
        format.sampleMimeType != MimeTypes.APPLICATION_PGS && parsers.supportsFormat(format)
    override fun getCueReplacementBehavior(format: Format): Int = parsers.getCueReplacementBehavior(format)
    override fun create(format: Format): SubtitleParser = parsers.create(format)
}

/**
 * [ExtractionSubtitleParsers] leaves PGS subtitle samples raw, and raw samples need legacy
 * decoding. Without it Media3 still reports them as handled and selects them, and then the
 * renderer throws IllegalStateException on the playback thread. Pre-parsed cues are unaffected.
 * Media3 1.5 deprecates the switch but keeps it as the documented opt-out; revisit on upgrade.
 */
@Suppress("DEPRECATION")
internal fun subtitleRenderer(output: TextOutput, looper: Looper): Renderer =
    TextRenderer(output, looper).apply { experimentalSetLegacyDecodingEnabled(true) }

/**
 * A device can claim support and then fail. On the one authorized retry, remapping the same
 * item must actually select FFmpeg, even if the platform advertises encoded passthrough for
 * that MIME. Kotlin `by` does not delegate Java default methods, so the lifecycle defaults
 * the platform renderer implements (release of its audio sink, capability listeners) are
 * forwarded explicitly. Its speed and scheduling defaults keep their previous no-op behaviour.
 */
internal fun softwareGated(platform: Renderer, software: (String?) -> Boolean): Renderer {
    val capabilities = object : RendererCapabilities by platform.capabilities {
        override fun supportsFormat(format: Format): Int =
            if (software(format.sampleMimeType)) RendererCapabilities.create(C.FORMAT_UNSUPPORTED_TYPE)
            else platform.capabilities.supportsFormat(format)
        override fun setListener(listener: RendererCapabilities.Listener) = platform.capabilities.setListener(listener)
        override fun clearListener() = platform.capabilities.clearListener()
    }
    return object : Renderer by platform {
        override fun getCapabilities(): RendererCapabilities = capabilities
        override fun release() = platform.release()
    }
}
