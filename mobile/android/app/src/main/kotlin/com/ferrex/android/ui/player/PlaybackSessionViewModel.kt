package com.ferrex.android.ui.player

import android.content.Context
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.lifecycle.ViewModel
import androidx.lifecycle.viewModelScope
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
import com.ferrex.android.core.playback.BoundPlaybackSession
import com.ferrex.android.core.playback.Media3PlaybackDiagnostics
import com.ferrex.android.core.playback.PlaybackController
import com.ferrex.android.core.playback.PlaybackFailure
import com.ferrex.android.core.playback.PlaybackPlayerState
import com.ferrex.android.core.playback.PlaybackRouteContract
import com.ferrex.android.core.playback.PlaybackSessionDependencies
import com.ferrex.android.core.playback.PreparedPlayback
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Job
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import kotlinx.coroutines.delay
import kotlinx.coroutines.isActive
import kotlinx.coroutines.launch
import kotlinx.coroutines.flow.Flow
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.collectLatest
import kotlinx.coroutines.flow.combine
import okhttp3.OkHttpClient

/** A real per-Activity session. Only explicit launch/retry prepares; attaching is read-only. */
class PlaybackSessionViewModel internal constructor(
    private val bind: (PlaybackRouteContract) -> BoundPlaybackSession?,
    private val changes: Flow<*>,
    private val makePlayer: () -> SessionPlayer,
) : ViewModel() {
    internal constructor(
        context: Context,
        dependencies: PlaybackSessionDependencies,
        streaming: OkHttpClient,
    ) : this(
        dependencies::bind,
        combine(dependencies.sessions, dependencies.authorities) { session, authority -> session to authority },
        {
            Media3SessionPlayer(
                context.applicationContext,
                streaming.newBuilder().followRedirects(false).followSslRedirects(false).build(),
            )
        },
    )

    var activeRoute: PlaybackRouteContract? by mutableStateOf(null)
        private set
    var returnSurface: PlaybackReturnSurface? = null
        private set
    var launchId by mutableStateOf(0L)
        private set
    private val _state = MutableStateFlow<PlaybackPlayerState>(PlaybackPlayerState.Idle)
    val state = _state.asStateFlow()
    private val _audioWarning = MutableStateFlow<String?>(null)
    val audioWarning = _audioWarning.asStateFlow()
    private val _updates = MutableStateFlow(0L)
    val updates = _updates.asStateFlow()
    private var live: Live? = null
    private var attachmentSequence = 0L
    private var currentAttachment: Long? = null
    private var cleared = false
    val player: Player? get() = live?.player?.media3

    private class Live(
        val id: Long,
        val dependencies: BoundPlaybackSession,
        val player: SessionPlayer,
        val scope: CoroutineScope,
        val controller: PlaybackController,
    ) {
        var preparation = -1L
        var terminalReported = false
    }

    fun launch(
        route: PlaybackRouteContract,
        caller: PlaybackReturnSurface? = null,
        expectedSessionKey: String? = null,
    ): Boolean {
        if (cleared) return false
        val dependencies = bind(route) ?: return false
        if (expectedSessionKey != null && dependencies.sessionKey != expectedSessionKey) return false
        finish()
        val id = ++launchId
        val scope = CoroutineScope(viewModelScope.coroutineContext + SupervisorJob(viewModelScope.coroutineContext[Job]))
        val player = makePlayer()
        val controller = PlaybackController(
            route = route,
            ticketTransport = dependencies.ticket,
            streamUrlFactory = dependencies.streamUrl,
            progressReporter = dependencies.progress,
            resumeProgressProvider = dependencies.resume,
            scope = scope,
            onSessionInvalidated = {
                if (live?.id == id && dependencies.isCurrent()) {
                    finish(id, authorized = false)
                    dependencies.onInvalidated()
                }
            },
            onProgressCommitted = dependencies.onProgress,
            isCurrent = { live?.id == id && dependencies.isCurrent() },
        )
        val session = Live(id, dependencies, player, scope, controller)
        live = session
        activeRoute = route
        returnSurface = caller
        _state.value = PlaybackPlayerState.Idle
        _audioWarning.value = null
        player.listen(object : SessionPlayer.Events {
            override fun changed() {
                if (accepts(id)) _updates.value += 1
            }
            override fun ready() {
                if (accepts(id)) controller.onPlaybackReady()
            }
            override fun activity() {
                if (accepts(id) && session.terminalReported) {
                    // A real seek/replay starts another reporting segment, not another player launch.
                    dependencies.rearmProgress()
                    session.terminalReported = false
                }
            }
            override fun ended() {
                if (accepts(id) && !session.terminalReported) {
                    session.terminalReported = true
                    dependencies.flush(player.durationMs, player.durationMs)
                }
            }
            override fun paused() {
                report(session)
            }
            override fun error(failure: PlaybackFailure) {
                if (accepts(id)) controller.onPlayerError(failure, player.positionMs)
            }
            override fun audioWarning(warning: String?) {
                if (accepts(id)) _audioWarning.value = warning
            }
        })
        scope.launch {
            controller.state.collect { state ->
                if (!accepts(id)) return@collect
                if (state is PlaybackPlayerState.Ready && state.preparationId != session.preparation) {
                    session.preparation = state.preparationId
                    player.prepare(state.prepared)
                }
                _state.value = state
            }
        }
        scope.launch {
            changes.collectLatest {
                while (live?.id == id) {
                    if (!dependencies.isCurrent()) {
                        finish(id, authorized = false)
                        break
                    }
                    // Grants can expire without a new StateFlow value. No playback work is triggered here.
                    delay(dependencies.expiresInMillis().coerceAtLeast(1))
                }
            }
        }
        scope.launch {
            while (isActive) {
                delay(10_000)
                if (player.playing) report(session)
            }
        }
        controller.prepare()
        return true
    }

    private fun accepts(id: Long): Boolean = live?.let { it.id == id && it.dependencies.isCurrent() } == true
    private fun report(session: Live) {
        if (accepts(session.id) && !session.terminalReported && session.player.durationMs > 0) {
            session.controller.reportProgress(session.player.positionMs, session.player.durationMs)
        }
    }
    fun retry(id: Long) {
        if (accepts(id)) live?.controller?.retry()
    }
    fun attach(id: Long): Long? {
        if (!accepts(id)) return null
        return (++attachmentSequence).also { currentAttachment = it }
    }
    fun detach(token: Long) {
        if (currentAttachment == token) currentAttachment = null
    }
    internal fun attached(token: Long) = currentAttachment == token && live?.dependencies?.isCurrent() == true

    fun finish(id: Long = launchId, authorized: Boolean = true) {
        val session = live?.takeIf { it.id == id } ?: return
        live = null // Revoke every callback before cancelling or releasing.
        currentAttachment = null
        activeRoute = null
        returnSurface = null
        _state.value = PlaybackPlayerState.Idle
        val position = session.player.positionMs
        val duration = session.player.durationMs
        session.controller.close()
        session.scope.cancel()
        session.player.release()
        if (authorized && !session.terminalReported && session.dependencies.isCurrent() && duration > 0) {
            session.terminalReported = true
            session.dependencies.flush(position, duration)
        }
    }

    override fun onCleared() {
        cleared = true
        finish()
    }
}

/** Only operations consumed by the owner; the production instance below owns the actual Media3 player. */
internal interface SessionPlayer {
    val media3: Player?
    val positionMs: Long
    val durationMs: Long
    val playing: Boolean
    fun prepare(playback: PreparedPlayback)
    fun listen(events: Events)
    fun release()
    interface Events {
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
private class Media3SessionPlayer(context: Context, streaming: OkHttpClient) : SessionPlayer {
    override val media3: ExoPlayer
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
        media3 = ExoPlayer.Builder(context)
            .setTrackSelector(selector)
            .setMediaSourceFactory(mediaSource)
            .setLoadControl(loadControl)
            .build()
            .also { it.addAnalyticsListener(Media3PlaybackDiagnostics()) }
    }
    override val positionMs get() = media3.currentPosition.coerceAtLeast(0)
    override val durationMs get() = media3.duration.takeIf { it > 0 && it != C.TIME_UNSET } ?: 0
    override val playing get() = media3.isPlaying
    override fun prepare(playback: PreparedPlayback) {
        media3.setMediaItem(MediaItem.fromUri(playback.streamUrl))
        media3.prepare()
        if (playback.startPositionMs > 0) media3.seekTo(playback.startPositionMs)
        media3.playWhenReady = true
    }
    override fun listen(events: SessionPlayer.Events) {
        check(listener == null)
        listener = object : Player.Listener {
            override fun onEvents(player: Player, eventsMask: Player.Events) {
                events.changed()
            }
            override fun onPlaybackStateChanged(state: Int) {
                if (state == Player.STATE_READY) events.ready()
                if (state == Player.STATE_ENDED) events.ended()
            }
            override fun onIsPlayingChanged(isPlaying: Boolean) {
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
                if (reason == Player.DISCONTINUITY_REASON_SEEK &&
                    durationMs > 0 && newPosition.positionMs < durationMs) {
                    events.activity()
                }
            }
            override fun onTracksChanged(tracks: Tracks) {
                events.audioWarning(tracks.unsupportedAudioWarning())
            }
            override fun onPlayerError(error: PlaybackException) {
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

/** TV playback caller only; this is not a retained TV shell or saved executable route. */
enum class PlaybackReturnSurface { Home, Search, Collections, Movies, Series }
