package com.ferrex.android.core.playback.cut

import android.graphics.Bitmap
import android.graphics.Canvas
import android.graphics.Color
import android.graphics.Paint
import android.os.Looper
import android.os.SystemClock
import androidx.media3.common.C
import androidx.media3.common.Player
import androidx.media3.common.PlaybackParameters
import androidx.media3.common.TrackSelectionParameters
import androidx.media3.common.Tracks
import androidx.media3.common.VideoSize
import com.ferrex.android.core.api.ApiResult
import com.ferrex.android.core.browse.BrowseMediaType
import com.ferrex.android.core.playback.BoundPlaybackSession
import com.ferrex.android.core.playback.BoundPlaybackTarget
import com.ferrex.android.core.playback.EpisodeSequence
import com.ferrex.android.core.playback.PlaybackAdmission
import com.ferrex.android.core.playback.PlaybackContext
import com.ferrex.android.core.playback.PlaybackContextKind
import com.ferrex.android.core.playback.PlaybackExecution
import com.ferrex.android.core.playback.PlaybackFeedbackSignals
import com.ferrex.android.core.playback.PlaybackPreparationSource
import com.ferrex.android.core.playback.PlaybackProgressReporter
import com.ferrex.android.core.playback.PlaybackQueueBinding
import com.ferrex.android.core.playback.PlaybackQueueSnapshot
import com.ferrex.android.core.playback.PlaybackRouteContract
import com.ferrex.android.core.playback.PlaybackSessionHost
import com.ferrex.android.core.playback.PlaybackStartState
import com.ferrex.android.core.playback.PlaybackTrackPreferences
import com.ferrex.android.core.playback.PreparedPlayback
import com.ferrex.android.core.playback.QueueSeriesReturn
import com.ferrex.android.core.playback.SessionPlayer
import com.ferrex.presentation.core.QueueFacts
import com.ferrex.presentation.core.QueueItem
import com.ferrex.presentation.core.QueueSource
import java.lang.reflect.Proxy
import java.time.Duration
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.launch
import org.robolectric.Shadows

/**
 * An evening in front of one player: a series of [episodes], or a film when there are none. The host, its queue and the cut
 * are the real ones. The decoder, the server's answers and the screen are in the hands of the test, and so is the time.
 */
internal class CutEvening(
    val episodes: Int = 4,
    val season: (Int) -> Int = { 1 },
    val number: (Int) -> Int = { it },
    val stopAfter: List<Int> = emptyList(),
    val last: Following.Last? = Following.Last(finale = false),
    val hydrated: Boolean = true,
    /** Whether the server sends an order with the ticket. It does for some series only. */
    val ordered: Boolean = true,
    /** Two episodes can be in one file. */
    val file: (Int) -> Int = { it },
) : AutoCloseable {
    /** What a decoder would do, for one launch. */
    class Native {
        var position = 0L
        var duration = 1_440_000L
        var wants = false
        var state = Player.STATE_IDLE
        var rendered = false
        var released = false
        var volume = 1f
        var prepared: PreparedPlayback? = null
        var parameters: TrackSelectionParameters = TrackSelectionParameters.DEFAULT_WITHOUT_CONTEXT
        lateinit var events: SessionPlayer.Events
        private val listeners = java.util.concurrent.CopyOnWriteArrayList<Player.Listener>()
        private val commands = Player.Commands.Builder().add(Player.COMMAND_PLAY_PAUSE).add(Player.COMMAND_SET_VOLUME)
            .add(Player.COMMAND_SEEK_IN_CURRENT_MEDIA_ITEM).add(Player.COMMAND_SET_TRACK_SELECTION_PARAMETERS).build()
        val player: Player = Proxy.newProxyInstance(Player::class.java.classLoader, arrayOf(Player::class.java)) { self, method, args ->
            when (method.name) {
                "getApplicationLooper" -> Looper.getMainLooper()
                "getAvailableCommands" -> commands
                "isCommandAvailable" -> commands.contains(args!![0] as Int)
                "addListener" -> { listeners += args!![0] as Player.Listener; null }
                "removeListener" -> { listeners -= args!![0] as Player.Listener; null }
                "getPlaybackState" -> state
                "getPlayWhenReady" -> wants
                "isPlaying" -> wants && state == Player.STATE_READY
                "play" -> want(true)
                "pause" -> want(false)
                "setPlayWhenReady" -> want(args!![0] as Boolean)
                "seekTo" -> { position = args!!.last() as Long; null }
                "getCurrentPosition", "getContentPosition" -> position
                "getBufferedPosition", "getContentBufferedPosition" -> position
                "getDuration", "getContentDuration" -> if (prepared == null) C.TIME_UNSET else duration
                "getVolume" -> volume
                "setVolume" -> { volume = args!![0] as Float; null }
                "getPlaybackParameters" -> PlaybackParameters.DEFAULT
                "getTrackSelectionParameters" -> parameters
                "setTrackSelectionParameters" -> { parameters = args!![0] as TrackSelectionParameters; null }
                "getCurrentTracks" -> Tracks.EMPTY
                "getVideoSize" -> VideoSize(1920, 1080)
                "getCurrentTimeline" -> androidx.media3.common.Timeline.EMPTY
                "getMediaMetadata" -> androidx.media3.common.MediaMetadata.EMPTY
                "getCurrentCues" -> androidx.media3.common.text.CueGroup.EMPTY_TIME_ZERO
                "getSurfaceSize" -> androidx.media3.common.util.Size.UNKNOWN
                "getSeekBackIncrement" -> 10_000L
                "getSeekForwardIncrement" -> 30_000L
                "hashCode" -> System.identityHashCode(self)
                "equals" -> self === args?.get(0)
                "toString" -> "Native"
                else -> when (method.returnType) {
                    Boolean::class.javaPrimitiveType -> false
                    Int::class.javaPrimitiveType -> 0
                    Long::class.javaPrimitiveType -> 0L
                    Float::class.javaPrimitiveType -> 0f
                    else -> null
                }
            }
        } as Player

        private fun want(playing: Boolean): Any? {
            if (wants == playing) return null
            wants = playing
            events.changed()
            if (playing) events.activity() else events.paused()
            return null
        }

        val session = object : SessionPlayer {
            override val media3 = player
            override val positionMs get() = position
            override val durationMs get() = if (prepared == null) 0 else duration
            override val renderingObserved get() = rendered
            override val playing get() = wants && state == Player.STATE_READY
            override fun signals(nowMs: Long) = PlaybackFeedbackSignals(nowMs, rendered = rendered, wanted = wants, playing = playing,
                buffering = state == Player.STATE_BUFFERING, ended = state == Player.STATE_ENDED)
            override fun prepare(playback: PreparedPlayback) {
                prepared = playback
                wants = playback.playWhenReady
                position = playback.startPositionMs
                state = Player.STATE_BUFFERING
            }
            override fun listen(events: SessionPlayer.Events) { this@Native.events = events }
            override fun release() { released = true }
        }

        /** The first frame is on the screen. */
        fun show() {
            state = Player.STATE_READY
            rendered = true
            events.ready()
            events.changed()
        }

        fun end() {
            position = duration
            state = Player.STATE_ENDED
            events.changed()
            events.ended()
        }
    }

    class Start(val route: PlaybackRouteContract, val current: () -> Boolean, val complete: (String?) -> Unit)

    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.Main.immediate)
    private val changes = MutableStateFlow(0)
    val natives = mutableListOf<Native>()
    val excerpts = mutableListOf<Native>()
    /** What the ordinary owner was asked to begin, by the queue or from the cut. */
    val starts = mutableListOf<Start>()
    val progress = mutableListOf<Pair<String, Double>>()
    val stops = mutableListOf<String>()
    val ends = mutableListOf<String>()
    /** How often what is over was asked to begin once more. */
    var replays = 0
    /** The server's receipt for the end of what plays. */
    var receipt = CompletableDeferred<Boolean>()
    var login = true
    var follower = false
    var visible = true
    /** Whether the rest of the series is there for whoever asks again. */
    var lookup: suspend () -> Boolean = { false }
    var lookups = 0
    /** Episodes that the library has lost in the meantime, and files that it has replaced. */
    var gone = emptySet<Int>()
    var replaced = emptySet<Int>()
    /** What the login may see. Another one of these makes the last one worthless. */
    var grant = 0
    var opened = mutableListOf<Long>()
    var excerptAnswer: suspend (PlaybackRouteContract, Long) -> ApiResult<PreparedPlayback> = { route, at ->
        ApiResult.Success(PreparedPlayback(route, "https://example.test/again", at, 60))
    }

    val host = PlaybackSessionHost({ null }, changes, { Native().also(natives::add).session }, ownerScope = scope, clock = SystemClock::elapsedRealtime)
    val cut get() = host.cut
    val native get() = natives.last()
    val queue: PlaybackQueueBinding

    fun id(n: Int) = "00000000-0000-4000-8000-%012d".format(n)
    fun route(n: Int = 1) = PlaybackRouteContract(id(100 + file(n)), id(n), if (episodes == 0) BrowseMediaType.Movie else BrowseMediaType.Episode,
        0.0, true, "source")
    private fun row(n: Int) = QueueItem(id(n), id(n), "Title $n", "S01 E%02d".format(n), null, 1_440_000uL, 0uL, false, false, true)
    private val order = if (episodes == 0 || !ordered) null else EpisodeSequence((1..episodes).map(::id), stopAfter.map(::id))

    init {
        fun series(key: String): PlaybackQueueSnapshot {
            val here = (1..episodes) - gone
            val rows = here.map(::row)
            val at = rows.indexOfFirst { it.key == key }
            return PlaybackQueueSnapshot(QueueFacts(QueueSource.SERIES, "Signal Grove", key, rows.size.toUInt(),
                rows.getOrNull(at - 1), rows.getOrNull(at + 1), false, upNext = null, channelNextTurn = false), rows,
                here.associate { id(it) to route(it).let { file -> if (it in replaced) file.copy(targetMediaId = id(200 + it)) else file } },
                QueueSeriesReturn(id(50), id(51), key, id(52)),
                here.associate { id(it) to EpisodePlace(season(it), number(it)) }, last.takeIf { here.drop(at + 1).all { file(it) == file(here[at]) } })
        }
        host.queueBinding = PlaybackQueueBinding(host, read = read@{
            val current = host.activeRoute ?: return@read null
            if (episodes > 0 && hydrated) return@read series(current.logicalMediaId)
            val title = if (episodes == 0) "The Far Shore" else "Title 1"
            PlaybackQueueSnapshot(QueueFacts(QueueSource.ONE_OFF, title, current.logicalMediaId, 1u, null, null, false, upNext = null, channelNextTurn = false),
                listOf(row(1).copy(key = current.logicalMediaId, title = title)))
        }, start = { route, current, complete -> starts += Start(route, current, complete); true }, follower = { follower },
            search = { route, _ ->
                lookups++
                if (lookup()) series(route.logicalMediaId) else null
            }).also { queue = it }
        host.startAfterCut = { route, current, complete -> starts += Start(route, current, complete); true }
        host.makeExcerptPlayer = { Native().also(excerpts::add).session }
        host.login = { { login } }
        host.excerpts = { route ->
            val mine = grant
            ExcerptSource({ login && mine == grant }, { null }, { at -> opened += at; excerptAnswer(route, at) })
        }
        host.cut.watch({ visible }) { into -> into.eraseColor(Color.GRAY); true }
    }

    fun launch(n: Int = 1) = launch(route(n))

    /** [received]: another device sent it here. */
    fun launch(route: PlaybackRouteContract, received: Boolean = false) {
        receipt = CompletableDeferred()
        val answer = receipt
        val binding = BoundPlaybackSession(null, null, null, object : PlaybackProgressReporter {
            override suspend fun reportProgress(route: PlaybackRouteContract, positionSeconds: Double, durationSeconds: Double): ApiResult<Unit> {
                progress += route.logicalMediaId to positionSeconds
                return ApiResult.Success(Unit)
            }
        }, { login }, {}, {}, { _, _ -> stops += route.logicalMediaId },
            preparationSource = PlaybackPreparationSource { ApiResult.Success(PreparedPlayback(route, "https://example.test/stream", 0, 60, episodeSequence = order)) },
            ended = { _, _ ->
                ends += route.logicalMediaId
                val launch = host.launchId
                scope.launch {
                    if (answer.await()) queue.ended(route, launch) else {
                        host.queueProblem("Playback progress could not be confirmed. Try Next or return to the series.")
                        host.finish(launch, authorized = false, priorityStop = true, rest = true)
                    }
                }
            }, replay = { _, _ -> replays++; true })
        val viewing = object : PlaybackContext { override val kind = PlaybackContextKind.Ordinary }
        if (received) check(host.launchReceived(BoundPlaybackTarget(route, binding), 0.0, startPaused = false) is PlaybackAdmission.Ready)
        else check(host.launchExecution(PlaybackExecution(viewing, route, binding, changes, PlaybackStartState(true, PlaybackTrackPreferences()))))
        pass(0)
    }

    /** Plays [n] and has seen a few things in it. */
    fun watching(n: Int = 1, shots: List<Long> = listOf(60_000, 600_000, 1_434_000)) {
        launch(n)
        native.show()
        remember(shots)
    }

    fun remember(shots: List<Long>) {
        val sitting = cut.sitting(host.launchId)
        sitting.runs.observe(0, 0, 1f)
        for (at in 1_000L..native.duration step 1_000) sitting.runs.observe(at, at, 1f)
        shots.forEachIndexed { index, at -> sitting.reel.add(Shot(at, look(index), picture(index))) }
    }

    /** What the ordinary owner does with the oldest start: a viewing begins, unless nobody waits for it any more. */
    fun answerStart(problem: String? = null, start: Start = starts.last()) {
        if (problem == null && start.current()) {
            launch(start.route)
            start.complete(null)
        } else start.complete(problem ?: "The selected screen changed.")
        pass(0)
    }

    fun confirmEnd(confirmed: Boolean = true) {
        receipt.complete(confirmed)
        pass(0)
    }

    /** Ends what plays, and lets the next episode begin [afterMs] later. */
    fun carryOn(afterMs: Long = 400) {
        native.end()
        confirmEnd()
        pass(afterMs / 2)
        answerStart()
        pass(afterMs - afterMs / 2)
        native.show()
        pass(60)
    }

    fun pass(ms: Long) = Shadows.shadowOf(Looper.getMainLooper()).idleFor(Duration.ofMillis(ms))

    /** For what another thread has a hand in. */
    fun until(what: String, reached: () -> Boolean) {
        repeat(400) {
            if (reached()) return
            Thread.sleep(5)
            pass(1)
        }
        error("Never happened: $what")
    }

    override fun close() {
        host.close()
        scope.cancel()
    }

    companion object {
        /** Shots that can be told apart, each with something in it. */
        fun look(seed: Int): FrameLook {
            val width = FrameLook.COLUMNS
            val height = 54
            return FrameLook.of(IntArray(width * height) { at ->
                val stripe = if ((at / 4 + at / width) % 2 == 0) 40 else 0
                val red = (60 + seed * 47) % 200 + stripe
                val green = (90 + seed * 83) % 200 + stripe
                val blue = (130 + seed * 29) % 200 + stripe
                0xff shl 24 or (red shl 16) or (green shl 8) or blue
            }, width, height)
        }

        /** Something to look at: a sky, a sun and a shore, in other colors for each [seed]. */
        fun picture(seed: Int, width: Int = 960, height: Int = 540): Bitmap = Bitmap.createBitmap(width, height, Bitmap.Config.ARGB_8888).apply {
            val canvas = Canvas(this)
            val paint = Paint(Paint.ANTI_ALIAS_FLAG)
            canvas.drawColor(Color.HSVToColor(floatArrayOf(seed * 67f % 360, .55f, .42f)))
            paint.color = Color.HSVToColor(floatArrayOf((seed * 67f + 170) % 360, .35f, .92f))
            canvas.drawCircle(width * (.3f + seed % 4 * .13f), height * .4f, height * .2f, paint)
            paint.color = Color.HSVToColor(floatArrayOf(seed * 67f % 360, .7f, .16f))
            canvas.drawRect(0f, height * .74f, width.toFloat(), height.toFloat(), paint)
            // A town by the water, so that there is something in it.
            val chance = java.util.Random(seed.toLong())
            repeat(460) {
                val x = chance.nextFloat() * width
                val y = height * (.56f + chance.nextFloat() * .42f)
                paint.color = Color.HSVToColor(floatArrayOf(28f + chance.nextInt(24), .5f, .3f + chance.nextFloat() * .65f))
                canvas.drawRect(x, y, x + width / 58f, y + height / 44f, paint)
            }
        }
    }
}
