package com.ferrex.android.core.playback

import android.content.Context
import androidx.media3.common.C
import androidx.media3.common.MediaItem
import androidx.media3.common.PlaybackException
import androidx.media3.common.Player
import androidx.media3.common.Tracks
import androidx.media3.datasource.okhttp.OkHttpDataSource
import androidx.media3.exoplayer.DefaultLoadControl
import androidx.media3.exoplayer.ExoPlayer
import androidx.media3.exoplayer.source.DefaultMediaSourceFactory
import androidx.media3.exoplayer.trackselection.DefaultTrackSelector
import androidx.media3.exoplayer.upstream.DefaultLoadErrorHandlingPolicy
import okhttp3.OkHttpClient
import com.ferrex.android.ui.player.unsupportedAudioWarning
import android.os.SystemClock
import android.os.Handler
import android.os.Looper


/** Only operations consumed by the owner; the production instance below owns the actual Media3 player. */
internal interface SessionPlayer {
    val media3: Player?
    val positionMs: Long
    val durationMs: Long
    val renderingObserved: Boolean get() = false
    val playing: Boolean
    fun signals(nowMs: Long): PlaybackFeedbackSignals? = null
    fun surfaceAttached(attached: Boolean) {}
    fun prepare(playback: PreparedPlayback)
    fun listen(events: Events)
    fun release()
    interface Events {
        fun audioDecoderRetryAuthorization(): (() -> Boolean)? = null
        fun audioDecoderRetryCompleted() {}
        fun changed()
        fun ready()
        fun activity()
        fun ended()
        fun paused()
        fun error(failure: PlaybackFailure)
        fun audioWarning(warning: String?)
    }
}

@androidx.annotation.OptIn(androidx.media3.common.util.UnstableApi::class)
internal class Media3SessionPlayer(context: Context, streaming: OkHttpClient) : SessionPlayer {
    private val renderers = FerrexRenderersFactory(context)
    private val telemetry = PlaybackStreamTelemetry(SystemClock::elapsedRealtime)
    private val baseStreaming = streaming
    @Volatile private var connection = freshConnection()
    private fun freshConnection() = baseStreaming.newBuilder().connectionPool(okhttp3.ConnectionPool())
        .dispatcher(okhttp3.Dispatcher()).build()
    private val handler = Handler(Looper.getMainLooper())
    private var callbacks: SessionPlayer.Events? = null
    private var hasVideo = false
    private var firstVideoFrame = false
    private var audioAdvancing = false
    private var surface = false
    private var videoReadiness = VideoReadiness()
    private var droppedFrames = 0
    private var lastDiagnosticMs = 0L
    private val watchdog = object : Runnable {
        override fun run() { sampleWatchdog(); handler.postDelayed(this, 250) }
    }
    private val audioRecovery = AudioDecoderRecovery(renderers::preferSoftware)
    private var recoveringAudio = false
    private var errorDelivered = false
    override val media3: ExoPlayer
    override var renderingObserved = false
        private set
    private var listener: Player.Listener? = null
    init {
        val selector = DefaultTrackSelector(context).apply {
            setParameters(
                buildUponParameters()
                    .setConstrainAudioChannelCountToDeviceCapabilities(false)
                    .setAllowInvalidateSelectionsOnRendererCapabilitiesChange(true)
                    .build(),
            )
        }
        val dataSource = OkHttpDataSource.Factory(object : okhttp3.Call.Factory {
            override fun newCall(request: okhttp3.Request): okhttp3.Call = connection.newCall(request)
        }).setUserAgent("Ferrex-Android/0.1").setTransferListener(telemetry)
        val mediaSource = DefaultMediaSourceFactory(dataSource)
            .setLoadErrorHandlingPolicy(PlaybackLoadErrorPolicy(telemetry))
        val tv = context.packageManager.hasSystemFeature(android.content.pm.PackageManager.FEATURE_LEANBACK)
        val memory = context.getSystemService(android.app.ActivityManager::class.java).let { if (tv) it.largeMemoryClass else it.memoryClass }
        val bufferBytes = playbackBufferBytes(tv, memory)
        PlaybackDiagnosticLog.info("Media3Playback", "buffer targetBytes=$bufferBytes memoryClassMb=$memory tv=$tv")
        val loadControl = DefaultLoadControl.Builder()
            .setBufferDurationsMs(30_000, 120_000, 2_500, 8_000)
            .setTargetBufferBytes(bufferBytes)
            .setPrioritizeTimeOverSizeThresholds(false)
            .build()
        media3 = ExoPlayer.Builder(context, renderers)
            .setAudioAttributes(androidx.media3.common.AudioAttributes.DEFAULT, true)
            .setHandleAudioBecomingNoisy(true)
            .setWakeMode(C.WAKE_MODE_LOCAL)
            .setTrackSelector(selector)
            .setMediaSourceFactory(mediaSource)
            .setLoadControl(loadControl)
            .build()
            .also { it.addAnalyticsListener(Media3PlaybackDiagnostics())
                it.addAnalyticsListener(object : androidx.media3.exoplayer.analytics.AnalyticsListener {
                    override fun onRenderedFirstFrame(eventTime: androidx.media3.exoplayer.analytics.AnalyticsListener.EventTime, output: Any, renderTimeMs: Long) { firstVideoFrame = true; renderingObserved = true; videoReadiness = VideoReadiness() }
                    override fun onAudioPositionAdvancing(eventTime: androidx.media3.exoplayer.analytics.AnalyticsListener.EventTime, playoutStartSystemTimeMs: Long) {
                        audioAdvancing = true
                        if (!hasVideo && media3.currentTracks.groups.isNotEmpty() && media3.currentTracks.groups.none { it.type == C.TRACK_TYPE_VIDEO }) renderingObserved = true
                    }
                    override fun onDroppedVideoFrames(eventTime: androidx.media3.exoplayer.analytics.AnalyticsListener.EventTime, dropped: Int, elapsedMs: Long) { droppedFrames += dropped }
                })
            }
    }
    override val positionMs get() = media3.currentPosition.coerceAtLeast(0)
    override val durationMs get() = media3.duration.takeIf { it > 0 && it != C.TIME_UNSET } ?: 0
    override val playing get() = media3.isPlaying
    override fun prepare(playback: PreparedPlayback) {
        renderers.resetForMediaItem()
        audioRecovery.resetForMediaItem()
        recoveringAudio = false
        errorDelivered = false
        renderingObserved = false
        firstVideoFrame = false; audioAdvancing = false; hasVideo = false
        videoReadiness = VideoReadiness(); droppedFrames = 0
        telemetry.reset()
        connection.dispatcher.cancelAll()
        connection.connectionPool.evictAll()
        connection = freshConnection()
        handler.removeCallbacks(watchdog); handler.post(watchdog)
        playback.trackPreferences?.let { preferences ->
            media3.trackSelectionParameters = media3.trackSelectionParameters.buildUpon()
                .clearOverridesOfType(C.TRACK_TYPE_AUDIO).clearOverridesOfType(C.TRACK_TYPE_TEXT)
                .setPreferredAudioLanguage(preferences.audioLanguage)
                .setPreferredTextLanguage(preferences.subtitleLanguage)
                .setTrackTypeDisabled(C.TRACK_TYPE_TEXT, preferences.subtitlesDisabled).build()
        }
        media3.playWhenReady = playback.playWhenReady
        media3.setMediaItem(MediaItem.Builder().setMediaId(playback.route.logicalMediaId).setUri(playback.streamUrl).build())
        media3.prepare()
        if (playback.startPositionMs > 0) media3.seekTo(playback.startPositionMs)
    }
    override fun listen(events: SessionPlayer.Events) {
        check(listener == null)
        callbacks = events
        listener = object : Player.Listener {
            override fun onEvents(player: Player, eventsMask: Player.Events) {
                if (!recoveringAudio) events.changed()
            }
            override fun onPlaybackStateChanged(state: Int) {
                if (state == Player.STATE_READY) {
                    if (recoveringAudio) { recoveringAudio = false; events.audioDecoderRetryCompleted() }
                    events.ready()
                }
                if (!recoveringAudio && state == Player.STATE_ENDED) events.ended()
            }
            override fun onIsPlayingChanged(isPlaying: Boolean) {
                if (recoveringAudio) return
                if (isPlaying) {
                    events.activity()
                } else if (media3.playbackState != Player.STATE_ENDED) {
                    events.paused()
                }
            }
            override fun onPositionDiscontinuity(
                oldPosition: Player.PositionInfo,
                newPosition: Player.PositionInfo,
                reason: Int,
            ) {
                if (!recoveringAudio && reason == Player.DISCONTINUITY_REASON_SEEK &&
                    durationMs > 0 && newPosition.positionMs < durationMs) {
                    events.activity()
                }
            }
            override fun onTracksChanged(tracks: Tracks) {
                hasVideo = tracks.groups.any { it.type == C.TRACK_TYPE_VIDEO && it.length > 0 }
                renderingObserved = if (hasVideo) firstVideoFrame else audioAdvancing && tracks.groups.isNotEmpty()
                events.audioWarning(tracks.unsupportedAudioWarning())
                tracks.unplayableTrackFailure()?.let(::deliverFailure)
            }
            override fun onPlayerError(error: PlaybackException) {
                if (errorDelivered) return
                // Suppress retry-generated Stop/IDLE/pause callbacks before invoking the helper.
                // The same owner rechecks its captured fence at both Stop and prepare.
                val authorization = if (!recoveringAudio) events.audioDecoderRetryAuthorization() else null
                if (authorization != null) {
                    recoveringAudio = true
                    if (runCatching { audioRecovery.retry(media3, error, authorization) }.getOrDefault(false)) return
                }
                recoveringAudio = false
                events.audioDecoderRetryCompleted()
                deliverFailure(error.mediaFailure())
            }
        }.also(media3::addListener)
    }
    override fun surfaceAttached(attached: Boolean) {
        surface = attached
        if (!attached) videoReadiness = VideoReadiness()
    }
    override fun signals(nowMs: Long): PlaybackFeedbackSignals {
        val sample = telemetry.sample(nowMs)
        val bitrate = media3.currentTracks.groups.filter { it.type in listOf(C.TRACK_TYPE_VIDEO, C.TRACK_TYPE_AUDIO) }
            .sumOf { group -> (0 until group.length).filter(group::isTrackSelected).sumOf { group.getTrackFormat(it).bitrate.coerceAtLeast(0).toLong() } }
        return PlaybackFeedbackSignals(nowMs, rendered = renderingObserved, wanted = media3.playWhenReady,
            buffering = media3.playbackState == Player.STATE_BUFFERING, loading = media3.isLoading,
            ended = media3.playbackState == Player.STATE_ENDED, bufferedAheadMs = media3.totalBufferedDuration.coerceAtLeast(0),
            lastByteAtMs = sample.lastByteAtMs, throughputBps = sample.rateBps, bitrateBps = bitrate,
            retryCount = sample.retryCount, loadFailure = sample.failure)
    }
    private fun deliverFailure(failure: PlaybackFailure) {
        if (errorDelivered) return
        errorDelivered = true
        // Synthetic track/output failures must silence native playback just like a Media3
        // fatal error. Stop retains the item/position and wanted state for an explicit Retry.
        media3.stop()
        PlaybackDiagnosticLog.warn("Media3Playback", "failure kind=${failure.kind}: ${failure.message}")
        callbacks?.error(failure)
    }
    private fun sampleWatchdog() {
        val now = SystemClock.elapsedRealtime()
        val ready = media3.playbackState == Player.STATE_READY
        val selectedVideo = media3.currentTracks.groups.any { it.type == C.TRACK_TYPE_VIDEO && it.isSelected }
        val readiness = VideoReadinessPolicy.reduce(videoReadiness, now, hasVideo, selectedVideo,
            ready && !recoveringAudio, surface, firstVideoFrame,
            media3.currentTracks.groups.firstOrNull { it.type == C.TRACK_TYPE_VIDEO && it.isSelected }?.getTrackFormat(0)?.codecLabel())
        videoReadiness = readiness.state
        readiness.failure?.let(::deliverFailure)
        if (now - lastDiagnosticMs >= 1_000) {
            lastDiagnosticMs = now
            val sample = signals(now)
            val network = telemetry.sample(now)
            PlaybackDiagnosticLog.debug("PlaybackSample", "positionMs=$positionMs bufferedAheadMs=${sample.bufferedAheadMs} loading=${sample.loading} buffering=${sample.buffering} wanted=${sample.wanted} droppedFrames=$droppedFrames bytes=${network.bytes} throughputBitsPerSecond=${sample.throughputBps} byteRateBytesPerSecond=${sample.throughputBps / 8} bitrateBps=${sample.bitrateBps} surface=$surface firstVideoFrame=$firstVideoFrame")
        }
    }
    override fun release() {
        handler.removeCallbacks(watchdog)
        callbacks = null
        connection.dispatcher.cancelAll(); connection.connectionPool.evictAll()
        listener?.let(media3::removeListener)
        listener = null
        media3.release()
    }
}
