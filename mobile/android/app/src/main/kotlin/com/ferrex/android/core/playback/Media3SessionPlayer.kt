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
import com.ferrex.android.ui.player.toPlaybackFailure


/** Only operations consumed by the owner; the production instance below owns the actual Media3 player. */
internal interface SessionPlayer {
    val media3: Player?
    val positionMs: Long
    val durationMs: Long
    val renderingObserved: Boolean get() = false
    val playing: Boolean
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
        val dataSource = OkHttpDataSource.Factory(streaming).setUserAgent("Ferrex-Android/0.1")
        val mediaSource = DefaultMediaSourceFactory(dataSource)
            .setLoadErrorHandlingPolicy(DefaultLoadErrorHandlingPolicy(6))
        val loadControl = DefaultLoadControl.Builder()
            .setBufferDurationsMs(15_000, 45_000, 2_500, 5_000)
            .setTargetBufferBytes(48 * 1024 * 1024)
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
                    override fun onRenderedFirstFrame(eventTime: androidx.media3.exoplayer.analytics.AnalyticsListener.EventTime, output: Any, renderTimeMs: Long) { renderingObserved=true }
                    override fun onAudioPositionAdvancing(eventTime: androidx.media3.exoplayer.analytics.AnalyticsListener.EventTime, playoutStartSystemTimeMs: Long) { renderingObserved=true }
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
                events.audioWarning(tracks.unsupportedAudioWarning())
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
                errorDelivered = true
                events.error(error.toPlaybackFailure())
            }
        }.also(media3::addListener)
    }
    override fun release() {
        listener?.let(media3::removeListener)
        listener = null
        media3.release()
    }
}
