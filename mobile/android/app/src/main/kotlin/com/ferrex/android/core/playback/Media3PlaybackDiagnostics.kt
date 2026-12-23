package com.ferrex.android.core.playback

import android.media.MediaCodec
import androidx.media3.common.C
import androidx.media3.common.Format
import androidx.media3.common.PlaybackException
import androidx.media3.common.Player
import androidx.media3.common.Tracks
import androidx.media3.exoplayer.DecoderCounters
import androidx.media3.exoplayer.DecoderReuseEvaluation
import androidx.media3.exoplayer.ExoPlaybackException
import androidx.media3.exoplayer.analytics.AnalyticsListener
import androidx.media3.exoplayer.source.LoadEventInfo
import androidx.media3.exoplayer.source.MediaLoadData

private const val MEDIA3_PLAYBACK_TAG = "Media3Playback"

@androidx.annotation.OptIn(androidx.media3.common.util.UnstableApi::class)
class Media3PlaybackDiagnostics : AnalyticsListener {
    private var lastTracksSummary: String? = null
    private var videoEnabled = false
    private var videoDecoder: String? = null
    private var videoFirstFrameRendered = false

    override fun onLoadStarted(
        eventTime: AnalyticsListener.EventTime,
        loadEventInfo: LoadEventInfo,
        mediaLoadData: MediaLoadData,
    ) {
        PlaybackDiagnosticLog.debug(
            MEDIA3_PLAYBACK_TAG,
            "Load started type=${mediaLoadData.dataType.dataTypeName()}",
        )
    }

    override fun onLoadCompleted(
        eventTime: AnalyticsListener.EventTime,
        loadEventInfo: LoadEventInfo,
        mediaLoadData: MediaLoadData,
    ) {
        PlaybackDiagnosticLog.info(
            MEDIA3_PLAYBACK_TAG,
            "Load complete type=${mediaLoadData.dataType.dataTypeName()} bytes=${loadEventInfo.bytesLoaded} durationMs=${loadEventInfo.loadDurationMs}",
        )
    }

    override fun onLoadError(
        eventTime: AnalyticsListener.EventTime,
        loadEventInfo: LoadEventInfo,
        mediaLoadData: MediaLoadData,
        error: java.io.IOException,
        wasCanceled: Boolean,
    ) {
        PlaybackDiagnosticLog.error(
            MEDIA3_PLAYBACK_TAG,
            "Load error type=${mediaLoadData.dataType.dataTypeName()} canceled=$wasCanceled ${error.failureDetails()}",
        )
    }

    override fun onPlaybackStateChanged(eventTime: AnalyticsListener.EventTime, state: Int) {
        val name = when (state) {
            Player.STATE_IDLE -> "IDLE"
            Player.STATE_BUFFERING -> "BUFFERING"
            Player.STATE_READY -> "READY"
            Player.STATE_ENDED -> "ENDED"
            else -> "UNKNOWN($state)"
        }
        PlaybackDiagnosticLog.info(MEDIA3_PLAYBACK_TAG, "State -> $name")
    }

    override fun onTracksChanged(eventTime: AnalyticsListener.EventTime, tracks: Tracks) {
        val selectedVideo = tracks.groups.asSequence()
            .filter { it.type == C.TRACK_TYPE_VIDEO }
            .flatMap { group ->
                (0 until group.length).asSequence().filter(group::isTrackSelected).map { index ->
                    "support=${group.getTrackSupport(index).formatSupportName()} ${group.getTrackFormat(index).formatDetails()}"
                }
            }
            .take(4)
            .joinToString("; ")
        val summary = "${tracks.describeForDiagnostics()} selectedVideo=[$selectedVideo]"
        if (summary != lastTracksSummary) {
            lastTracksSummary = summary
            PlaybackDiagnosticLog.info(MEDIA3_PLAYBACK_TAG, summary)
        }
    }

    override fun onVideoEnabled(eventTime: AnalyticsListener.EventTime, decoderCounters: DecoderCounters) {
        videoEnabled = true
        videoDecoder = null
        videoFirstFrameRendered = false
        PlaybackDiagnosticLog.info(MEDIA3_PLAYBACK_TAG, "Video enabled phase=${videoPhase()}")
    }

    override fun onVideoDecoderInitialized(
        eventTime: AnalyticsListener.EventTime,
        decoderName: String,
        initializedTimestampMs: Long,
        initializationDurationMs: Long,
    ) {
        videoDecoder = decoderName.diagnosticIdentifier()
        PlaybackDiagnosticLog.info(
            MEDIA3_PLAYBACK_TAG,
            "Video decoder=$videoDecoder initMs=$initializationDurationMs phase=${videoPhase()}",
        )
    }

    override fun onVideoInputFormatChanged(
        eventTime: AnalyticsListener.EventTime,
        format: Format,
        decoderReuseEvaluation: DecoderReuseEvaluation?,
    ) {
        PlaybackDiagnosticLog.info(
            MEDIA3_PLAYBACK_TAG,
            "Video format ${format.formatDetails()} phase=${videoPhase()}",
        )
    }

    override fun onSurfaceSizeChanged(eventTime: AnalyticsListener.EventTime, width: Int, height: Int) {
        PlaybackDiagnosticLog.info(MEDIA3_PLAYBACK_TAG, "Video output size=${width}x$height phase=${videoPhase()}")
        android.util.Log.i("FerrexVideoOutput", "renderer_size=${width}x$height phase=${videoPhase()}")
    }

    override fun onRenderedFirstFrame(eventTime: AnalyticsListener.EventTime, output: Any, renderTimeMs: Long) {
        // A renderer callback is not physical-display or sustained-playback evidence.
        videoFirstFrameRendered = true
        android.util.Log.i("FerrexVideoOutput", "renderer_first_frame phase=${videoPhase()}")
        PlaybackDiagnosticLog.info(MEDIA3_PLAYBACK_TAG, "Video first frame decoder=${videoDecoder ?: "?"} phase=${videoPhase()}")
    }

    override fun onVideoCodecError(eventTime: AnalyticsListener.EventTime, videoCodecError: Exception) {
        PlaybackDiagnosticLog.error(
            MEDIA3_PLAYBACK_TAG,
            "Video codec error decoder=${videoDecoder ?: "?"} phase=${videoPhase()} ${videoCodecError.failureDetails()}",
        )
    }

    override fun onVideoDisabled(eventTime: AnalyticsListener.EventTime, decoderCounters: DecoderCounters) {
        decoderCounters.ensureUpdated()
        PlaybackDiagnosticLog.info(
            MEDIA3_PLAYBACK_TAG,
            "Video disabled phase=${videoPhase()} decoder=${videoDecoder ?: "?"}" +
                " initialized=${decoderCounters.decoderInitCount} released=${decoderCounters.decoderReleaseCount}" +
                " queued=${decoderCounters.queuedInputBufferCount} rendered=${decoderCounters.renderedOutputBufferCount}" +
                " skipped=${decoderCounters.skippedOutputBufferCount} dropped=${decoderCounters.droppedBufferCount}",
        )
        // Keep the last enable/decoder/frame observations for a queued terminal error callback.
    }

    override fun onAudioInputFormatChanged(
        eventTime: AnalyticsListener.EventTime,
        format: Format,
        decoderReuseEvaluation: DecoderReuseEvaluation?,
    ) {
        PlaybackDiagnosticLog.info(
            MEDIA3_PLAYBACK_TAG,
            "Audio format mime=${format.sampleMimeType.diagnosticMime()} channels=${format.channelCount.valueOrUnknown()} sampleRate=${format.sampleRate.valueOrUnknown()}",
        )
    }

    override fun onAudioDecoderInitialized(
        eventTime: AnalyticsListener.EventTime,
        decoderName: String,
        initializedTimestampMs: Long,
        initializationDurationMs: Long,
    ) {
        PlaybackDiagnosticLog.info(MEDIA3_PLAYBACK_TAG, "Audio decoder=${decoderName.diagnosticIdentifier()} initMs=$initializationDurationMs")
    }

    override fun onAudioSinkError(eventTime: AnalyticsListener.EventTime, audioSinkError: Exception) {
        PlaybackDiagnosticLog.error(MEDIA3_PLAYBACK_TAG, "Audio output error ${audioSinkError.failureDetails()}")
    }

    override fun onPlayerError(eventTime: AnalyticsListener.EventTime, error: PlaybackException) {
        val renderer = (error as? ExoPlaybackException)?.takeIf { it.type == ExoPlaybackException.TYPE_RENDERER }
        PlaybackDiagnosticLog.error(
            MEDIA3_PLAYBACK_TAG,
            buildString {
                append("Player error code=${error.errorCode} videoPhase=${videoPhase()} decoder=${videoDecoder ?: "?"}")
                if (renderer != null) {
                    append(" renderer=${renderer.rendererName.diagnosticIdentifier()} index=${renderer.rendererIndex}")
                    append(" support=${renderer.rendererFormatSupport.formatSupportName()}")
                    renderer.rendererFormat?.let { append(" ${it.formatDetails()}") }
                }
                append(" ${error.failureDetails()}")
            },
        )
    }

    private fun videoPhase(): String = when {
        videoFirstFrameRendered -> "after-first-frame"
        videoDecoder != null -> "before-first-frame"
        videoEnabled -> "before-decoder-init"
        else -> "before-video-enabled"
    }

    private fun Format.formatDetails(): String =
        "mime=${sampleMimeType.diagnosticMime()} codecs=${codecs.diagnosticIdentifier()}" +
            " size=${width.valueOrUnknown()}x${height.valueOrUnknown()}" +
            " fps=${frameRate.takeIf { it.isFinite() && it > 0 } ?: "?"} bitrate=${bitrate.valueOrUnknown()}"

    private fun Throwable.failureDetails(): String {
        val causes = generateSequence(this) { it.cause }.take(4).toList()
        val types = causes.joinToString(">") { it.javaClass.simpleName.diagnosticIdentifier() }
        val codec = causes.filterIsInstance<MediaCodec.CodecException>().firstOrNull()
        return "causes=$types" + if (codec == null) "" else
            " codecCode=${codec.errorCode} recoverable=${codec.isRecoverable} transient=${codec.isTransient}"
    }

    // Accept bounded identifiers only; never log arbitrary exception/format text or surface objects.
    private fun String?.diagnosticIdentifier(): String =
        this?.takeIf { it.length in 1..128 && it.all { c -> c in 'a'..'z' || c in 'A'..'Z' || c in '0'..'9' || c in "._,-" } } ?: "?"

    private fun String?.diagnosticMime(): String = this?.takeIf { value ->
        value.substringBefore('/') in setOf("audio", "video", "text", "application", "image") &&
            value.count { it == '/' } == 1 && value.substringAfter('/').diagnosticIdentifier() != "?"
    } ?: "?"

    private fun Int.formatSupportName(): String = when (this) {
        C.FORMAT_HANDLED -> "handled"
        C.FORMAT_EXCEEDS_CAPABILITIES -> "exceeds-capabilities"
        C.FORMAT_UNSUPPORTED_DRM -> "unsupported-drm"
        C.FORMAT_UNSUPPORTED_SUBTYPE -> "unsupported-subtype"
        C.FORMAT_UNSUPPORTED_TYPE -> "unsupported-type"
        else -> "unknown($this)"
    }

    private fun Tracks.describeForDiagnostics(): String {
        val mediaGroups = toPlaybackTrackGroupSnapshots().filter { group ->
            group.type == C.TRACK_TYPE_AUDIO || group.type == C.TRACK_TYPE_TEXT || group.type == C.TRACK_TYPE_VIDEO
        }
        return PlaybackTrackOptions.describeTracksForDiagnostics(mediaGroups)
    }

    private fun Int.dataTypeName(): String = when (this) {
        C.DATA_TYPE_MEDIA -> "MEDIA"
        C.DATA_TYPE_MEDIA_INITIALIZATION -> "MEDIA_START"
        C.DATA_TYPE_DRM -> "DRM"
        C.DATA_TYPE_MANIFEST -> "MANIFEST"
        else -> "TYPE_$this"
    }

    private fun Int.valueOrUnknown(): String = if (this == Format.NO_VALUE) "?" else toString()
}
