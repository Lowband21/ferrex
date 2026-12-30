package com.ferrex.android.core.playback.cut

import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableFloatStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.media3.common.C
import androidx.media3.common.Player
import androidx.media3.common.TrackSelectionParameters
import com.ferrex.android.core.api.ApiResult
import com.ferrex.android.core.playback.EpisodeSequence
import com.ferrex.android.core.playback.FilmCalls
import com.ferrex.android.core.playback.FilmOpening
import com.ferrex.android.core.playback.PlaybackDiagnosticLog
import com.ferrex.android.core.playback.PlaybackFailure
import com.ferrex.android.core.playback.PlaybackTrackPreferences
import com.ferrex.android.core.playback.PreparedPlayback
import com.ferrex.android.core.playback.SessionPlayer
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Job
import kotlinx.coroutines.delay
import kotlinx.coroutines.ensureActive
import kotlinx.coroutines.launch
import kotlinx.coroutines.withTimeoutOrNull

/**
 * Reads a file once more for the screen it was just watched on, with the login and the grant of that viewing. It has no
 * writer: what is seen again is not a viewing, and neither progress nor a queue can hear of it.
 */
internal class ExcerptSource(
    /** The same login, online and with the same grant. */
    val current: () -> Boolean,
    val calls: FilmCalls,
    /** The original file with a ticket of its own. */
    val open: suspend (positionMs: Long) -> ApiResult<PreparedPlayback>,
)

/** What a viewer had chosen to hear and read when the title ended, for it alone or, as [dialogue], for its series. */
internal class ChosenTracks(val intent: PlaybackTrackPreferences?, val parameters: TrackSelectionParameters?, val dialogue: String? = null) {
    /** The same tracks of the same file. Languages alone cannot tell a commentary from the film. */
    fun applyTo(player: Player) {
        val chosen = parameters?.overrides?.values?.filter { it.type == C.TRACK_TYPE_AUDIO || it.type == C.TRACK_TYPE_TEXT }.orEmpty()
        if (parameters == null || !player.isCommandAvailable(Player.COMMAND_SET_TRACK_SELECTION_PARAMETERS)) return
        player.trackSelectionParameters = player.trackSelectionParameters.buildUpon()
            .apply { chosen.forEach(::addOverride) }
            .setTrackTypeDisabled(C.TRACK_TYPE_TEXT, C.TRACK_TYPE_TEXT in parameters.disabledTrackTypes)
            .setIgnoredTextSelectionFlags(parameters.ignoredTextSelectionFlags)
            .build()
    }
}

/**
 * A few seconds of what this screen has just shown, on a player of its own. The host, its media session and its queue know
 * nothing of it, so whatever happens here leaves both episodes where they are.
 */
internal class CutReplay(
    val atMs: Long,
    length: Long,
    private val source: ExcerptSource,
    private val film: FilmOpening?,
    private val tracks: ChosenTracks,
    private val volume: Float,
    private val makePlayer: () -> SessionPlayer,
    private val scope: CoroutineScope,
    private val clock: () -> Long,
    /** Once, and never after [close]. */
    private val over: (failed: Boolean) -> Unit,
) {
    val lengthMs = length.coerceIn(0, EXCERPT_MS)

    /** A stretch of a film, and one whose end the player can still count in its own, smaller units. */
    private val real = atMs in 0..Long.MAX_VALUE / 1_000 - EXCERPT_MS && lengthMs > 0

    private var job: Job? = null
    private var native: SessionPlayer? = null
    private var closed = false

    /** The player is being set up, and may report from within. */
    private var beginning = false

    var player by mutableStateOf<Player?>(null)
        private set

    /** Its first frame is there. Until then the picture it starts from stays. */
    var shown by mutableStateOf(false)
        private set
    var paused by mutableStateOf(false)
        private set
    var progress by mutableFloatStateOf(0f)
        private set

    fun start() {
        if (job != null || closed) return
        if (!real) return end(failed = true)
        val asked = clock()
        job = scope.launch {
            val prepared = try { withTimeoutOrNull(OPENING_MS) { open() } }
                catch (problem: Exception) {
                    ensureActive()
                    ApiResult.NetworkError(problem.javaClass.simpleName)
                }
            if (closed) return@launch
            if (prepared !is ApiResult.Success || !source.current()) {
                PlaybackDiagnosticLog.info(TAG, "A moment could not be opened again: ${prepared?.javaClass?.simpleName ?: "no answer"}")
                return@launch end(failed = true)
            }
            val playing = try { begin(prepared.data) } catch (problem: Exception) {
                PlaybackDiagnosticLog.info(TAG, "A second player could not begin: ${problem.javaClass.simpleName}")
                return@launch end(failed = true)
            } ?: return@launch
            player = playing.media3
            follow(playing, asked)
        }
    }

    /** Null when it was over before it had begun. */
    private fun begin(prepared: PreparedPlayback): SessionPlayer? {
        beginning = true
        try {
            val playing = makePlayer().also { native = it }
            playing.listen(events)
            if (closed) return null
            playing.media3?.volume = volume
            // It ends by itself, on its own thread. What follows below only tells the screen, and notices what does not end.
            playing.prepare(prepared.copy(startPositionMs = atMs, endPositionMs = atMs + lengthMs, playWhenReady = !paused, trackPreferences = tracks.intent,
                // Nothing follows a moment. Only the language of its series still holds.
                episodeSequence = tracks.dialogue?.let { EpisodeSequence(emptyList(), dialogue = it) }))
            if (closed) return null
            playing.media3?.let(tracks::applyTo)
            return playing.takeUnless { closed }
        } finally {
            beginning = false
            if (closed) letGo()
        }
    }

    private suspend fun follow(playing: SessionPlayer, asked: Long) {
        var at = playing.positionMs
        /** When it last moved, or nobody wanted it to. Until the first picture it has been still since [asked]. */
        var movedAt = asked
        /** How long it has been wanted in all, however often it stopped. */
        var wantedMs = 0L
        var then = clock()
        while (!closed) {
            delay(TICK_MS)
            if (closed) return
            if (!source.current()) return end(failed = true)
            shown = shown || playing.renderingObserved
            val now = clock()
            val position = playing.positionMs
            if (shown) progress = ((position - atMs).toFloat() / lengthMs.coerceAtLeast(1)).coerceIn(0f, 1f)
            // Sound alone was no replay.
            if (position >= atMs + lengthMs) return end(failed = !shown)
            // Neither is a still that does not begin to move, or stops again.
            if (paused || shown && position != at) movedAt = now
            if (!paused) wantedMs += now - then
            at = position
            then = now
            if (now - movedAt >= (if (shown) STALL_MS else OPENING_MS) || wantedMs >= LONGEST_MS) return end(failed = true)
        }
    }

    private suspend fun open(): ApiResult<PreparedPlayback> {
        val film = film ?: return source.open(atMs)
        film.begin()
        return film.open(atMs) { source.open(atMs) }
    }

    fun toggle() {
        if (closed) return
        paused = !paused
        native?.media3?.playWhenReady = !paused
    }

    private val events = object : SessionPlayer.Events {
        override fun audioDecoderRetryAuthorization(): (() -> Boolean) = { !closed }
        override fun changed() { native?.media3?.let { if (!closed) paused = !it.playWhenReady } }
        override fun ready() = Unit
        override fun activity() = Unit
        override fun paused() = Unit
        override fun ended() = end(failed = !shown && native?.renderingObserved != true)
        /** Headphones came out, or a call came in. Nothing starts over on the loudspeaker. */
        override fun systemPaused() = end(failed = false)
        override fun error(failure: PlaybackFailure) {
            PlaybackDiagnosticLog.info(TAG, "A moment stopped: ${failure.kind}")
            end(failed = true)
        }
        override fun audioWarning(warning: String?) = Unit
    }

    private fun end(failed: Boolean) {
        if (closed) return
        close()
        over(failed)
    }

    fun close() {
        if (closed) return
        closed = true
        player = null
        job?.cancel()
        // One that reports while it is being set up goes as soon as that call has returned, and is not touched after.
        if (!beginning) letGo()
        film?.close()
    }

    private fun letGo() {
        native?.release()
        native = null
    }

    private companion object {
        const val TAG = "CutReplay"
        const val OPENING_MS = 12_000L
        const val STALL_MS = 8_000L
        /** Enough for a slow opening and a stop or two in between. */
        const val LONGEST_MS = 30_000L
        const val TICK_MS = 40L
    }
}
