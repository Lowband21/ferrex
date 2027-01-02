package com.ferrex.android.core.playback

import android.content.Context
import androidx.media3.common.C
import androidx.media3.common.Format
import androidx.media3.common.MediaItem
import androidx.media3.common.PlaybackException
import androidx.media3.common.Player
import androidx.media3.common.Tracks
import androidx.media3.exoplayer.DefaultLoadControl
import androidx.media3.exoplayer.ExoPlayer
import androidx.media3.exoplayer.audio.AudioSink
import androidx.media3.exoplayer.source.ClippingMediaSource
import androidx.media3.exoplayer.source.DefaultMediaSourceFactory
import androidx.media3.exoplayer.source.MediaSource
import androidx.media3.exoplayer.source.MergingMediaSource
import androidx.media3.exoplayer.trackselection.DefaultTrackSelector
import androidx.media3.exoplayer.upstream.DefaultAllocator
import androidx.media3.extractor.DefaultExtractorsFactory
import androidx.media3.extractor.ts.DefaultTsPayloadReaderFactory
import androidx.media3.exoplayer.LoadControl
import androidx.media3.common.util.Util
import kotlinx.coroutines.Dispatchers
import kotlin.coroutines.EmptyCoroutineContext
import kotlin.math.roundToInt
import okhttp3.OkHttpClient
import com.ferrex.android.ui.player.unsupportedAudioWarning
import com.ferrex.connectivity.FilmAdvice
import com.ferrex.connectivity.FilmLoading
import com.ferrex.connectivity.FilmStart
import com.ferrex.connectivity.FilmSoundtrack
import com.ferrex.connectivity.FilmSubtitleChoice
import android.os.SystemClock
import android.os.Handler
import android.os.Looper


/** Only operations consumed by the owner; the production instance below owns the actual Media3 player. */
internal interface SessionPlayer {
    val media3: Player?
    val trackIntent: PlaybackTrackPreferences? get() = null
    val positionMs: Long
    val durationMs: Long
    val renderingObserved: Boolean get() = false
    val playing: Boolean
    fun signals(nowMs: Long): PlaybackFeedbackSignals? = null
    fun surfaceAttached(attached: Boolean) {}
    /** Whether the app is on the screen. Otherwise nobody misses the picture. */
    fun visible(visible: Boolean) {}
    fun prepare(playback: PreparedPlayback)
    /** Back to the subtitles from before the last [Events.subtitlesShown] that was refused. */
    fun restoreSubtitles() {}
    /** The picture on the screen, before it is scaled to it. */
    val pictureSize: Pair<Int, Int>? get() = null
    /** The most bits a second that the connection was seen to carry. */
    val connectionSpeed: Long? get() = null
    /** This device is on another network now. */
    fun moved() {}
    /** Plays this many parts in a million faster, which nobody hears or sees. */
    fun pace(ppm: Int) {}
    /** The soundtrack that plays, by its index in the file. */
    val soundtrack: UInt? get() = null
    /** Loads a little of the original while the film plays. [done] gets the bytes and the milliseconds they took. */
    fun measure(wanted: FilmAdvice.Measure, done: (Long, Long) -> Unit) = done(0, 0)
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
        fun systemPaused() {}
        fun error(failure: PlaybackFailure)
        fun audioWarning(warning: String?)
        /** Null for a track that the server did not name. False when the player cannot show [choice] in what it plays. */
        fun subtitlesShown(choice: FilmSubtitleChoice?): Boolean = true
        /** About once a second. */
        fun loading(loading: FilmLoading) {}
        /** The decoder leaves out most of [picture]. False when nobody can do something about it now. */
        fun struggles(picture: DecodedPicture): Boolean = true
    }
}

@androidx.annotation.OptIn(androidx.media3.common.util.UnstableApi::class)
internal class Media3SessionPlayer(
    context: Context,
    streaming: OkHttpClient,
    /** Only a few seconds, beside a player that keeps its own buffer. It starts early and loads no more than that. */
    excerpt: Boolean = false,
) : SessionPlayer {
    private val tv = context.packageManager.hasSystemFeature(android.content.pm.PackageManager.FEATURE_LEANBACK)
    private val renderers = FerrexRenderersFactory(context, beside = excerpt)
    private val selector = FerrexTrackSelector(context, outputChanged = renderers::outputChanged)
    private var preparedMediaId: String? = null
    private var playbackDefaults: PlaybackDefaults? = null
    private var startTrackPreferences: PlaybackTrackPreferences? = null
    private var film: FilmStart? = null
    private var shownSubtitles: androidx.media3.common.TrackSelectionParameters? = null
    private val telemetry = PlaybackStreamTelemetry(SystemClock::elapsedRealtime)
    @Volatile private var fastest = 0L
    private val bandwidth = FilmBandwidth()
    private var original: String? = null
    private var measuring: okhttp3.Call? = null
    private val baseStreaming = streaming
    private var connection: OkHttpClient? = null
    private var reads: PlaybackStreamDataSource.Factory? = null
    private fun freshConnection() = baseStreaming.newBuilder().connectionPool(okhttp3.ConnectionPool())
        .dispatcher(okhttp3.Dispatcher()).build()

    private fun retireConnection() {
        val retired = connection ?: return
        connection = null
        // Closing an idle HTTPS socket can write a TLS close_notify. Retire the
        // outgoing item's client off the player looper, even after its session ends.
        Dispatchers.IO.dispatch(EmptyCoroutineContext) {
            try {
                retired.dispatcher.cancelAll()
                retired.connectionPool.evictAll()
            } catch (failure: RuntimeException) {
                PlaybackDiagnosticLog.warn("Media3Playback", "Stream cleanup failed: ${failure.javaClass.simpleName}")
            }
        }
    }

    /**
     * Media3 loads from where a viewer jumps to only once the read under way has returned. On a connection that has
     * gone silent that takes as long as its timeout, and to jump is what people try when a film hangs.
     */
    private fun dropSilentRead(targetMs: Long) {
        if (!media3.isLoading || media3.bufferedPosition > targetMs) return // It goes on with what it loads.
        val now = SystemClock.elapsedRealtime()
        val heardAt = telemetry.sample(now).lastByteAtMs ?: return
        val silent = reads?.takeIf { now - heardAt >= 500 } ?: return
        Dispatchers.IO.dispatch(EmptyCoroutineContext) { silent.cancelReads() }
    }
    private val handler = Handler(Looper.getMainLooper())
    private var callbacks: SessionPlayer.Events? = null
    private var channelVideo: ChannelLibraryVideo? = null
    private fun leaveLibraryVideo(ended: Boolean = false) {
        val current = channelVideo ?: return
        channelVideo = null
        current.retire(media3.currentPosition, durationMs, renderingObserved, ended)
    }
    private var hasVideo = false
    private var firstVideoFrame = false
    private var audioAdvancing = false
    private var surface = false
    private var visible = true
    private var videoReadiness = VideoReadiness()
    private var standstill = Standstill()
    private var pace = PicturePace()
    private var struggled = false
    private var droppedFrames = 0
    private var lastDiagnosticMs = 0L
    private val watchdog = object : Runnable {
        override fun run() { sampleWatchdog(); handler.postDelayed(this, 250) }
    }
    private val audioRecovery = AudioDecoderRecovery(renderers::preferSoftware, outputRefused = renderers::outputRefused)
    private var recoveringAudio = false
    private var errorDelivered = false
    private var released = false
    override val media3: ExoPlayer
    override var renderingObserved = false
        private set
    private var listener: Player.Listener? = null
    private val readiness = PlaybackBufferReadiness()
    private val loadControl: PlaybackReadinessLoadControl
    private val stalls = PlaybackStallLog()
    init {
        selector.apply {
            setParameters(
                buildUponParameters()
                    .setConstrainAudioChannelCountToDeviceCapabilities(true)
                    .setAllowInvalidateSelectionsOnRendererCapabilitiesChange(true)
                    .build(),
            )
        }
        val activityManager = context.getSystemService(android.app.ActivityManager::class.java)
        // Only the TV manifest asks for a large heap; a phone build on a TV keeps the normal one.
        val largeHeap = context.applicationInfo.flags and android.content.pm.ApplicationInfo.FLAG_LARGE_HEAP != 0
        val memory = activityManager.let { if (tv && largeHeap) it.largeMemoryClass else it.memoryClass }
        val ramBytes = android.app.ActivityManager.MemoryInfo().also(activityManager::getMemoryInfo).totalMem
        val bufferBytes = playbackBufferBytes(tv, memory, ramBytes).let { if (excerpt) minOf(it, EXCERPT_BYTES) else it }
        // TVs hold 50 s of lower-bitrate media; the byte target still binds first for 4K.
        val minBufferMs = if (excerpt) EXCERPT_BUFFER_MS else if (tv) 50_000 else 30_000
        PlaybackDiagnosticLog.info("Media3Playback", "buffer targetBytes=$bufferBytes minBufferMs=$minBufferMs memoryClassMb=$memory ramMb=${ramBytes shr 20} tv=$tv")
        val startBufferMs = if (excerpt) 500 else 2_500
        val rebufferMs = if (excerpt) 1_500 else 8_000
        val nativeLoadControl = PlaybackReadinessLoadControl(
            bufferBytes, readiness, startBufferMs, rebufferMs, minBufferMs,
            maxBufferMs = if (excerpt) EXCERPT_BUFFER_MS else 120_000,
        )
        loadControl = nativeLoadControl
        media3 = ExoPlayer.Builder(context, renderers)
            .apply { if (!tv) { setSeekBackIncrementMs(15_000); setSeekForwardIncrementMs(30_000) } }
            .setAudioAttributes(androidx.media3.common.AudioAttributes.Builder().setUsage(C.USAGE_MEDIA)
                .setContentType(C.AUDIO_CONTENT_TYPE_MOVIE).build(), true)
            .setHandleAudioBecomingNoisy(true)
            // Also keeps Wi-Fi from saving power between the parts of a film, which costs speed and time to answer.
            .setWakeMode(C.WAKE_MODE_NETWORK)
            .setTrackSelector(selector)
            .setBandwidthMeter(bandwidth)
            .setLoadControl(nativeLoadControl)
            .build()
            .also { it.addAnalyticsListener(Media3PlaybackDiagnostics())
                it.addAnalyticsListener(object : androidx.media3.exoplayer.analytics.AnalyticsListener {
                    override fun onRenderedFirstFrame(eventTime: androidx.media3.exoplayer.analytics.AnalyticsListener.EventTime, output: Any, renderTimeMs: Long) { firstVideoFrame = true; renderingObserved = true; videoReadiness = VideoReadiness() }
                    override fun onAudioPositionAdvancing(eventTime: androidx.media3.exoplayer.analytics.AnalyticsListener.EventTime, playoutStartSystemTimeMs: Long) {
                        audioAdvancing = true
                        stalls.soundMoves(eventTime.realtimeMs)
                        if (!hasVideo && media3.currentTracks.groups.isNotEmpty() && media3.currentTracks.groups.none { it.type == C.TRACK_TYPE_VIDEO }) renderingObserved = true
                    }
                    override fun onRendererReadyChanged(eventTime: androidx.media3.exoplayer.analytics.AnalyticsListener.EventTime, rendererIndex: Int, rendererTrackType: Int, isRendererReady: Boolean) {
                        if (!isRendererReady) readiness.clear()
                    }
                    override fun onDroppedVideoFrames(eventTime: androidx.media3.exoplayer.analytics.AnalyticsListener.EventTime, dropped: Int, elapsedMs: Long) { droppedFrames += dropped }
                    // Media3 reports a seek's discontinuity before its BUFFERING state, so the stall can name
                    // it, and has already masked the buffered position to the post-seek buffer front.
                    override fun onPositionDiscontinuity(eventTime: androidx.media3.exoplayer.analytics.AnalyticsListener.EventTime,
                        oldPosition: Player.PositionInfo, newPosition: Player.PositionInfo, reason: Int) {
                        if (reason == Player.DISCONTINUITY_REASON_SEEK)
                            stalls.seek(eventTime.realtimeMs, oldPosition.positionMs, newPosition.positionMs, media3.bufferedPosition)
                    }
                    override fun onIsPlayingChanged(eventTime: androidx.media3.exoplayer.analytics.AnalyticsListener.EventTime, isPlaying: Boolean) =
                        stalls.playing(eventTime.realtimeMs, isPlaying)
                    override fun onAudioTrackInitialized(eventTime: androidx.media3.exoplayer.analytics.AnalyticsListener.EventTime, config: AudioSink.AudioTrackConfig) =
                        stalls.soundOutput(config.encoding, config.channelConfig, config.sampleRate, config.bufferSize)
                    override fun onAudioUnderrun(eventTime: androidx.media3.exoplayer.analytics.AnalyticsListener.EventTime, bufferSize: Int, bufferSizeMs: Long, elapsedSinceLastFeedMs: Long) =
                        stalls.soundGap(eventTime.realtimeMs)
                    override fun onAudioSinkError(eventTime: androidx.media3.exoplayer.analytics.AnalyticsListener.EventTime, error: Exception) {
                        val jump = error as? AudioSink.UnexpectedDiscontinuityException ?: return
                        stalls.soundGap(eventTime.realtimeMs, (jump.actualPresentationTimeUs - jump.expectedPresentationTimeUs) / 1_000)
                    }
                    override fun onPlaybackStateChanged(eventTime: androidx.media3.exoplayer.analytics.AnalyticsListener.EventTime, state: Int) {
                        stalls.stateChanged(eventTime.realtimeMs, state, stallProbe(eventTime.realtimeMs))
                    }
                })
            }
    }
    override val positionMs get() = media3.currentPosition.coerceAtLeast(0)
    override fun pace(ppm: Int) { renderers.pace.ppm = ppm }
    override val durationMs get() = media3.duration.takeIf { it > 0 && it != C.TIME_UNSET } ?: 0
    override val playing get() = media3.isPlaying
    override val pictureSize get() = media3.videoSize.takeIf { it.width > 0 && it.height > 0 }?.let { it.width to it.height }
    // An original comes in one piece, as fast as the connection allows whenever there is room for more of it. A stream
    // comes no faster than the server makes it.
    override val connectionSpeed get() = fastest.takeIf { film?.stream == null && it > 0 }
    override fun moved() { fastest = 0 }
    override val soundtrack get() = film?.soundtrackOf(media3.currentTracks)
    override val trackIntent: PlaybackTrackPreferences?
        get() = playbackDefaults?.let { captureTrackIntent(media3.trackSelectionParameters, startTrackPreferences, it) }
    override fun prepare(playback: PreparedPlayback) {
        if (channelVideo !== playback.libraryVideo) leaveLibraryVideo()
        channelVideo = playback.libraryVideo
        renderers.resetForMediaItem()
        audioRecovery.resetForMediaItem()
        endAudioRecovery()
        errorDelivered = false
        renderingObserved = false
        firstVideoFrame = false; audioAdvancing = false; hasVideo = false
        videoReadiness = VideoReadiness(); standstill = Standstill(); droppedFrames = 0
        pace = PicturePace(); struggled = false
        // Before the reset, so a stall this retry cuts short still reports what it received.
        SystemClock.elapsedRealtime().let { stalls.prepared(it, stallProbe(it)) }
        telemetry.reset()
        fastest = 0
        readiness.clear()
        retireConnection()
        val client = freshConnection().also { connection = it }
        measuring?.cancel()
        film = playback.film
        original = playback.streamUrl
        bandwidth.begin(playback.film?.connection?.toLong())
        val original = android.net.Uri.parse(playback.streamUrl)
        // The server names the parts of a film without a credential. The ticket goes along as a header.
        val ticket = original.getQueryParameter(PLAYBACK_TICKET_QUERY_PARAMETER).orEmpty()
        fun network() = PlaybackStreamDataSource.Factory(client).setUserAgent("Ferrex-Android/0.1")
        // Not before the connection has shown that it carries much more: the next film goes by its speed.
        fun file() = network().setPace { loadControl.pace?.takeIf { tv && fastest > it * 16 } }
        fun parts() = network().setDefaultRequestProperties(mapOf("Authorization" to "Bearer $ticket"))
        fun part(address: String) = original.buildUpon().encodedQuery(address.removePrefix("?")).build()
        val stream = playback.film?.stream
        val item = MediaItem.Builder().setMediaId(playback.route.logicalMediaId).setUri(if (stream == null) original else part(stream))
            .apply { if (stream != null) setMimeType(androidx.media3.common.MimeTypes.APPLICATION_M3U8) }.build()
        // Recordings say DTS with a number that American cable gives to something else. Media3 plays it when told to.
        val extractors = DefaultExtractorsFactory().setTsExtractorFlags(DefaultTsPayloadReaderFactory.FLAG_ENABLE_HDMV_DTS_AUDIO_STREAMS)
        // Reaches the progressive extractors and HLS alike; PGS subtitles stay raw for the renderer.
        val main = channelVideo?.source(item) ?: DefaultMediaSourceFactory((if (stream == null) file() else parts()).setTransferListener(telemetry).also { reads = it }, extractors)
            .setSubtitleParserFactory(ExtractionSubtitleParsers)
            .setLoadErrorHandlingPolicy(PlaybackLoadErrorPolicy(telemetry)).createMediaSource(item)
        val added = playback.film?.addedSubtitles(parts(), ::part).orEmpty()
        val source = (if (added.isEmpty()) main else MergingMediaSource(main, *added.toTypedArray())).until(playback.endPositionMs)
        handler.removeCallbacks(watchdog); handler.post(watchdog)
        // A new file cannot inherit a native group override from its predecessor. Retrying the
        // same file keeps explicit choices, including Off, while the policy remaps track groups.
        if (preparedMediaId != playback.route.targetMediaId) {
            startTrackPreferences = playback.trackPreferences
            shownSubtitles = null
            media3.trackSelectionParameters = media3.trackSelectionParameters.buildUpon()
                .clearOverridesOfType(C.TRACK_TYPE_AUDIO).clearOverridesOfType(C.TRACK_TYPE_TEXT)
                .setIgnoredTextSelectionFlags(0)
                .setTrackTypeDisabled(C.TRACK_TYPE_TEXT, playback.playbackDefaults == null && playback.trackPreferences?.subtitlesDisabled == true)
                .setPreferredAudioLanguage(playback.trackPreferences?.audioLanguage ?: playback.playbackDefaults?.language)
                .setPreferredTextLanguage(playback.trackPreferences?.subtitleLanguage ?: playback.playbackDefaults?.language)
                .build()
        }
        else startTrackPreferences = captureTrackIntent(media3.trackSelectionParameters, startTrackPreferences, null)
        playbackDefaults = playback.playbackDefaults
        preparedMediaId = playback.route.targetMediaId
        selector.prepare(playback.playbackDefaults, startTrackPreferences, playback.film,
            playback.episodeSequence?.dialogue)
        media3.playWhenReady = playback.playWhenReady
        // Give the start with the source instead of seeking after prepare. Zero keeps the
        // window's default start position, as before.
        if (playback.startPositionMs > 0) media3.setMediaSource(source, playback.startPositionMs)
        else media3.setMediaSource(source)
        media3.prepare()
        channelVideo?.let { video ->
            video.begin(media3, { renderingObserved }) {
                if (channelVideo === video && !released) {
                    leaveLibraryVideo()
                    deliverFailure(PlaybackFailure(PlaybackFailureKind.Unavailable, "Library playback could not be verified. Retry this programme."))
                }
            }
        }
        // A player that was BUFFERING stays BUFFERING through setMediaSource without a state event.
        SystemClock.elapsedRealtime().let { stalls.stateChanged(it, media3.playbackState, stallProbe(it)) }
    }
    override fun listen(events: SessionPlayer.Events) {
        check(listener == null)
        callbacks = events
        listener = object : Player.Listener {
            override fun onEvents(player: Player, eventsMask: Player.Events) {
                if (!recoveringAudio && eventsMask.tellMoreThanLoading()) events.changed()
            }
            override fun onPlaybackStateChanged(state: Int) {
                if (state != Player.STATE_BUFFERING) readiness.clear()
                if (state == Player.STATE_READY) {
                    endAudioRecovery()
                    events.ready()
                }
                // A retried item may reach its end without passing READY; its EOF is still real.
                if (state == Player.STATE_ENDED) { leaveLibraryVideo(true); endAudioRecovery(); events.ended() }
            }
            override fun onPlayWhenReadyChanged(playWhenReady: Boolean, reason: Int) {
                if (!playWhenReady && (reason == Player.PLAY_WHEN_READY_CHANGE_REASON_AUDIO_BECOMING_NOISY ||
                    reason == Player.PLAY_WHEN_READY_CHANGE_REASON_AUDIO_FOCUS_LOSS)) {
                    events.systemPaused()
                }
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
                if (reason == Player.DISCONTINUITY_REASON_SEEK) {
                    channelVideo?.seek()
                    readiness.clear()
                    dropSilentRead(newPosition.positionMs)
                }
                if (!recoveringAudio && reason == Player.DISCONTINUITY_REASON_SEEK &&
                    durationMs > 0 && newPosition.positionMs < durationMs) {
                    events.activity()
                }
            }
            override fun onTracksChanged(tracks: Tracks) {
                hasVideo = tracks.groups.any { it.type == C.TRACK_TYPE_VIDEO && it.length > 0 }
                renderingObserved = if (hasVideo) firstVideoFrame else audioAdvancing && tracks.groups.isNotEmpty()
                events.audioWarning(tracks.unsupportedAudioWarning())
                tracks.unplayableTrackFailure()?.let(::deliverFailure) ?: reportSubtitles(tracks)
            }
            override fun onPlayerError(error: PlaybackException) {
                if (errorDelivered || media3.goOnAfter(error)) return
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
    private fun reportSubtitles(tracks: Tracks) {
        val film = film ?: return
        if (tracks.isEmpty || recoveringAudio) return
        val shown = tracks.groups.firstOrNull { it.type == C.TRACK_TYPE_TEXT && it.isSelected }
        val choice = if (shown == null) FilmSubtitleChoice.Off
            else film.choiceOf(shown.getTrackFormat((0 until shown.length).first(shown::isTrackSelected)))
        if (callbacks?.subtitlesShown(choice) == true) shownSubtitles = media3.trackSelectionParameters
    }
    override fun restoreSubtitles() {
        val before = shownSubtitles ?: return
        media3.trackSelectionParameters = media3.trackSelectionParameters.buildUpon()
            .clearOverridesOfType(C.TRACK_TYPE_TEXT)
            .setTrackTypeDisabled(C.TRACK_TYPE_TEXT, C.TRACK_TYPE_TEXT in before.disabledTrackTypes)
            .setIgnoredTextSelectionFlags(before.ignoredTextSelectionFlags)
            .apply { before.overrides.values.filter { it.type == C.TRACK_TYPE_TEXT }.forEach(::addOverride) }
            .build()
    }
    override fun measure(wanted: FilmAdvice.Measure, done: (Long, Long) -> Unit) {
        val address = original ?: return done(0, 0)
        val request = okhttp3.Request.Builder().url(address).header("Range", "bytes=0-${wanted.bytes.toLong() - 1}").build()
        // On a connection of its own. What plays goes on over the other one.
        val client = freshConnection()
        val call = client.newCall(request).also { measuring = it }
        Dispatchers.IO.dispatch(EmptyCoroutineContext) {
            val (bytes, ms) = call.measure(wanted.withinMs.toLong(), SystemClock::elapsedRealtime)
            client.connectionPool.evictAll()
            handler.post { if (!released) done(bytes, ms) }
        }
    }
    override fun surfaceAttached(attached: Boolean) {
        surface = attached
        if (!attached) videoReadiness = VideoReadiness()
    }
    override fun visible(visible: Boolean) {
        this.visible = visible
        videoReadiness = VideoReadiness()
    }
    override fun signals(nowMs: Long): PlaybackFeedbackSignals {
        val sample = telemetry.sample(nowMs)
        val bitrate = media3.currentTracks.groups.filter { it.type in listOf(C.TRACK_TYPE_VIDEO, C.TRACK_TYPE_AUDIO) }
            .sumOf { group -> (0 until group.length).filter(group::isTrackSelected).sumOf { group.getTrackFormat(it).bitrate.coerceAtLeast(0).toLong() } }
        return PlaybackFeedbackSignals(nowMs, rendered = renderingObserved, wanted = media3.playWhenReady,
            playing = media3.isPlaying,
            buffering = media3.playbackState == Player.STATE_BUFFERING, loading = media3.isLoading,
            ended = media3.playbackState == Player.STATE_ENDED, bufferedAheadMs = media3.totalBufferedDuration.coerceAtLeast(0),
            bufferReadinessPercent = readiness.percent(nowMs).takeIf {
                media3.playbackState == Player.STATE_BUFFERING && media3.isLoading && media3.playWhenReady && !media3.isPlaying
            },
            lastByteAtMs = sample.lastByteAtMs, throughputBps = sample.rateBps, bitrateBps = bitrate,
            retryCount = sample.retryCount, loadFailure = sample.failure)
    }
    private fun stallProbe(nowMs: Long): PlaybackStallLog.Probe {
        val network = telemetry.sample(nowMs)
        return PlaybackStallLog.Probe(positionMs, media3.bufferedPosition, media3.totalBufferedDuration.coerceAtLeast(0),
            loadControl.allocator.totalBytesAllocated, loadControl.targetBytes, media3.isLoading, network.bytes, network.rateBps)
    }
    /** Every exit from a software audio retry releases the host's matching recovery fence. */
    private fun endAudioRecovery() {
        if (recoveringAudio) { recoveringAudio = false; callbacks?.audioDecoderRetryCompleted() }
    }
    private fun deliverFailure(failure: PlaybackFailure) {
        endAudioRecovery()
        if (errorDelivered) return
        errorDelivered = true
        leaveLibraryVideo()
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
        val readiness = VideoReadinessPolicy.reduce(videoReadiness, now, hasVideo && visible, selectedVideo,
            ready && !recoveringAudio, surface, firstVideoFrame,
            media3.currentTracks.groups.firstOrNull { it.type == C.TRACK_TYPE_VIDEO && it.isSelected }?.getTrackFormat(0)?.codecLabel())
        videoReadiness = readiness.state
        readiness.failure?.let(::deliverFailure)
        val still = StandstillPolicy.reduce(standstill, now, media3.isPlaying && !recoveringAudio, positionMs, telemetry.sample(now).failure)
        standstill = still.state
        still.failure?.let(::deliverFailure)
        stalls.soundClock(now, media3.currentPosition, media3.isPlaying && media3.playbackParameters.speed == 1f &&
            renderers.pace.ppm == 0)
        if (now - lastDiagnosticMs >= 1_000) {
            lastDiagnosticMs = now
            val sample = signals(now)
            val network = telemetry.sample(now)
            fastest = maxOf(fastest, network.rateBps)
            if (film != null && sample.wanted && !sample.ended) callbacks?.loading(FilmLoading(
                waiting = sample.buffering && !recoveringAudio, positionMs = positionMs.toULong(),
                loadedMs = media3.bufferedPosition.coerceAtLeast(0).toULong(), received = network.bytes.toULong(),
                pace = (media3.playbackParameters.speed * 100).roundToInt().toUInt()))
            samplePace(now)
            PlaybackDiagnosticLog.debug("PlaybackSample", "positionMs=$positionMs bufferedAheadMs=${sample.bufferedAheadMs} loading=${sample.loading} buffering=${sample.buffering} wanted=${sample.wanted} droppedFrames=$droppedFrames bytes=${network.bytes} throughputBitsPerSecond=${sample.throughputBps} byteRateBytesPerSecond=${sample.throughputBps / 8} bitrateBps=${sample.bitrateBps} surface=$surface firstVideoFrame=$firstVideoFrame")
        }
    }
    private fun samplePace(now: Long) {
        val pictures = media3.videoDecoderCounters?.apply { ensureUpdated() }
        val step = PicturePacePolicy.reduce(pace, now,
            playing = media3.isPlaying && surface && visible && media3.playbackParameters.speed <= 1f,
            shown = pictures?.renderedOutputBufferCount ?: 0, missed = pictures?.droppedBufferCount ?: 0)
        pace = step.state
        val format = media3.videoFormat
        if (film == null || struggled || step.tooFast == null || format == null) return
        // Files often do not say how fast they are.
        val rate = format.frameRate.takeIf { it > 0 }?.toDouble() ?: step.tooFast
        struggled = callbacks?.struggles(DecodedPicture(format.filmCodec() ?: return, format.width, format.height, rate)) == true
    }
    override fun release() {
        // Both owner shutdown and disposal may retire the same player. Media3's
        // track selector owns platform listeners that can only be removed once.
        if (released) return
        released = true
        leaveLibraryVideo()
        handler.removeCallbacks(watchdog)
        measuring?.cancel()
        SystemClock.elapsedRealtime().let { stalls.released(it, stallProbe(it)) }
        callbacks = null
        retireConnection()
        listener?.let(media3::removeListener)
        listener = null
        media3.release()
    }

    private companion object {
        const val EXCERPT_BYTES = 32 * 1024 * 1024
        const val EXCERPT_BUFFER_MS = 8_000
    }
}

/**
 * The same media with its own times, but over at [endMs]. The player finds its end there by itself, picture and sound, so
 * it does not matter how late anybody else notices.
 */
@androidx.annotation.OptIn(androidx.media3.common.util.UnstableApi::class)
internal fun MediaSource.until(endMs: Long?): MediaSource {
    if (endMs == null) return this
    require(endMs > 0) { "An excerpt ends after the beginning of its file" }
    return ClippingMediaSource(this, 0, Math.multiplyExact(endMs, 1_000L))
}

/** Loading goes on and off all through a film. Nothing that is shown or kept depends on it. */
internal fun Player.Events.tellMoreThanLoading() = (0 until size()).any { get(it) != Player.EVENT_IS_LOADING_CHANGED }

/** Observe the exact Media3 readiness decision without changing its byte/time buffer policy.
 * A denied decision is the only point at which we know buffer readiness is blocking playback.
 * Both alternate thresholds matter: Media3 permits playback once time OR allocated bytes suffice.
 */
@androidx.annotation.OptIn(androidx.media3.common.util.UnstableApi::class)
internal class PlaybackBufferReadiness {
    private data class Sample(val atMs: Long, val percent: Int)
    @Volatile private var sample: Sample? = null

    fun clear() { sample = null }

    fun record(parameters: LoadControl.Parameters, ready: Boolean, allocatedBytes: Int,
        targetBytes: Int, startBufferMs: Int, rebufferMs: Int, nowMs: Long) {
        var targetUs = (if (parameters.rebuffering) rebufferMs else startBufferMs).toLong() * 1_000
        if (parameters.targetLiveOffsetUs != C.TIME_UNSET)
            targetUs = minOf(targetUs, parameters.targetLiveOffsetUs / 2)
        val durationUs = Util.getPlayoutDurationForMediaDuration(parameters.bufferedDurationUs, parameters.playbackSpeed)
        val progress = if (!ready && parameters.playWhenReady && targetUs > 0 && targetBytes > 0)
            maxOf(durationUs.toDouble() / targetUs, allocatedBytes.toDouble() / targetBytes) else Double.NaN
        // Rounding is the display format, not invented/clamped progress. Endpoints disappear.
        val percent = progress.takeIf { it.isFinite() && it > 0 && it < 1 }
            ?.let { (it * 100).roundToInt() }?.takeIf { it in 1..99 }
        sample = percent?.let { Sample(nowMs, it) }
    }

    // A callback is absent if another readiness stage is blocking. Do not retain an old target
    // through that stage or a later seek; the next active native decision supplies a fresh sample.
    fun percent(nowMs: Long): Int? = sample?.takeIf { nowMs - it.atMs in 0..500 }?.percent
}

/** Inherit Media3's lifecycle and Java default-method implementations as one load control. */
@androidx.annotation.OptIn(androidx.media3.common.util.UnstableApi::class)
internal class PlaybackReadinessLoadControl(
    val targetBytes: Int,
    private val readiness: PlaybackBufferReadiness,
    private val startBufferMs: Int = 2_500,
    private val rebufferMs: Int = 8_000,
    minBufferMs: Int = 30_000,
    private val nowMs: () -> Long = SystemClock::elapsedRealtime,
    allocator: DefaultAllocator = DefaultAllocator(true, C.DEFAULT_BUFFER_SEGMENT_SIZE),
    maxBufferMs: Int = 120_000,
) : DefaultLoadControl(allocator, minBufferMs, maxBufferMs, startBufferMs, rebufferMs,
    targetBytes, false, 0, false) {
    /** When there was last next to nothing to play, and how much. */
    private var low: Pair<Long, Long>? = null

    private fun note(bufferedMs: Long) { if (bufferedMs < 250) low = nowMs() to bufferedMs }

    private var full = false

    /**
     * Bytes a second that are enough once a film has [ENOUGH_MS] in store, or null as long as it has not. At full speed
     * a large film comes in bursts. A TV that mixes, converts and copies its sound on the way to the speakers holds a
     * few hundredths of a second of it there, and is busy with the film meanwhile.
     */
    @Volatile var pace: Long? = null
        private set

    /**
     * Media3 asks a hundred times a second. A large film fills [targetBytes] long before it has the least time that is
     * wanted, and then Media3 by itself loads another megabyte for each one that has played. It tells everyone each time
     * that it begins and that it stops, twenty times a second in all, on the thread that also answers the remote. An
     * eighth of the buffer has to be free first.
     */
    override fun shouldContinueLoading(parameters: LoadControl.Parameters): Boolean {
        val buffered = playoutMs(parameters)
        note(buffered)
        pace = if (buffered < ENOUGH_MS) null else maxOf(LEAST_PACE, allocator.totalBytesAllocated * 1_500L / buffered)
        if (full && buffered > 2_000 && allocator.totalBytesAllocated > targetBytes - targetBytes / 8) return false
        return super.shouldContinueLoading(parameters).also { full = !it && allocator.totalBytesAllocated >= targetBytes }
    }

    /**
     * Whether the film comes so much faster than it plays that a reserve builds up by itself. To wait for all of it
     * would only keep the viewer waiting: eight seconds of a large film take a TV on Wi-Fi four.
     */
    private fun comesFast(parameters: LoadControl.Parameters): Boolean {
        val buffered = playoutMs(parameters)
        note(buffered)
        val (since, before) = low ?: return false
        val took = nowMs() - since
        return buffered >= (if (parameters.rebuffering) 3_000 else 1_500) &&
            took >= 200 && (buffered - before) * 2 >= took * 3 // Half as fast again, and for more than a burst.
    }

    private fun playoutMs(parameters: LoadControl.Parameters) =
        Util.getPlayoutDurationForMediaDuration(parameters.bufferedDurationUs, parameters.playbackSpeed) / 1_000

    override fun shouldStartPlayback(parameters: LoadControl.Parameters): Boolean {
        val ready = super.shouldStartPlayback(parameters) || comesFast(parameters)
        readiness.record(parameters, ready, allocator.totalBytesAllocated,
            targetBytes, startBufferMs, rebufferMs, nowMs())
        return ready
    }

    private companion object {
        const val ENOUGH_MS = 12_000L
        const val LEAST_PACE = 8_000_000L
    }
}

/** The soundtrack that plays, by its index in the file. */
internal fun FilmStart.soundtrackOf(tracks: Tracks): UInt? {
    val all = tracks.groups.filter { it.type == C.TRACK_TYPE_AUDIO }
    val playing = all.firstOrNull { it.isSelected }?.getTrackFormat(0) ?: return null
    return soundtracksFor(all.map { it.getTrackFormat(0) })[playing]?.track
}

/** Match streams by their unique playlist names. Media3 groups original tracks by decoder,
 * so only their numeric IDs recover source order. Ignore incomplete or ambiguous mappings. */
internal fun FilmStart.soundtracksFor(formats: List<Format>): Map<Format, FilmSoundtrack> {
    if (soundtracks.isEmpty()) return emptyMap()
    if (stream != null) {
        val named = soundtracks.groupBy { it.name }
        return formats.mapNotNull { format ->
            val label = format.label ?: return@mapNotNull null
            named[label]?.singleOrNull()?.let { format to it }
        }.toMap()
    }
    if (formats.size != soundtracks.size) return emptyMap()
    val numbered = formats.map { format ->
        val number = format.id?.split(':', '/')?.last()?.toIntOrNull() ?: return emptyMap()
        number to format
    }
    if (numbered.distinctBy { it.first }.size != formats.size) return emptyMap()
    return numbered.sortedBy { it.first }.map { it.second }.zip(soundtracks).toMap()
}

/** Only native user overrides become semantic overrides. Inherited account mode stays refreshable. */
@androidx.annotation.OptIn(androidx.media3.common.util.UnstableApi::class)
internal fun captureTrackIntent(params: androidx.media3.common.TrackSelectionParameters,
    transferred: PlaybackTrackPreferences?, defaults: PlaybackDefaults?): PlaybackTrackPreferences {
    fun manualLanguage(type: Int, previous: String?): String? {
        val override = params.overrides.values.firstOrNull { it.type == type } ?: return previous
        return override.trackIndices.firstOrNull()?.let { override.mediaTrackGroup.getFormat(it).language }
    }
    val textOverride = params.overrides.values.any { it.type == C.TRACK_TYPE_TEXT && it.trackIndices.isNotEmpty() }
    // How the subtitle menu on phones, Media3's own, says "None".
    val none = !textOverride && params.ignoredTextSelectionFlags == C.SELECTION_FLAG_FORCED.inv()
    val mode = when {
        C.TRACK_TYPE_TEXT in params.disabledTrackTypes || none -> "off"
        textOverride -> "on"
        else -> transferred?.subtitleMode ?: when {
            transferred?.subtitlesDisabled == true -> "off"
            transferred?.subtitleLanguage != null -> "on"
            else -> defaults?.subtitleMode
        }
    }
    return PlaybackTrackPreferences(manualLanguage(C.TRACK_TYPE_AUDIO, transferred?.audioLanguage),
        if (mode == "off") null else manualLanguage(C.TRACK_TYPE_TEXT, transferred?.subtitleLanguage), mode == "off", mode)
}
