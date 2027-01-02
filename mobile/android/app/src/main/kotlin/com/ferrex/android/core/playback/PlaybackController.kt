package com.ferrex.android.core.playback

import com.ferrex.connectivity.FilmAdvice
import com.ferrex.connectivity.FilmLoading
import com.ferrex.connectivity.FilmQuality
import com.ferrex.connectivity.FilmSource
import com.ferrex.presentation.ffi.resolvingCopy
import com.ferrex.android.core.api.ApiResult
import com.ferrex.android.core.api.mapSuccess
import kotlinx.coroutines.CoroutineStart
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Job
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.launch
import kotlinx.coroutines.currentCoroutineContext
import kotlinx.coroutines.ensureActive
import kotlinx.coroutines.withContext
import kotlin.coroutines.EmptyCoroutineContext

private const val PLAYBACK_CONTROLLER_TAG = "PlaybackController"

/** A film that has not gone on by itself after this long needs its viewer. */
private const val LONGEST_INTERRUPTION_MS = 180_000L

data class PlaybackRetryPolicy(
    val maxAutoRetries: Int = 2,
    val backoffMillis: (attempt: Int) -> Long = { attempt -> 1_500L * attempt },
)

class PlaybackController(
    private val route: PlaybackRouteContract,
    private val ticketTransport: PlaybackTicketTransport?,
    private val streamUrlFactory: PlaybackStreamUrlFactory?,
    private val progressReporter: PlaybackProgressReporter?,
    private val resumeProgressProvider: PlaybackResumeProgressProvider? = null,
    private val scope: CoroutineScope,
    private val retryPolicy: PlaybackRetryPolicy = PlaybackRetryPolicy(),
    private val onSessionInvalidated: (PlaybackFailure) -> Unit,
    private val onProgressCommitted: () -> Unit = {},
    private val isCurrent: () -> Boolean = { true },
    private val preparationSource: PlaybackPreparationSource? = null,
    /** Absent where nothing but the original file is ever played. */
    private val film: FilmOpening? = null,
    /** Where the viewer is, once something has played. */
    private val position: () -> Long? = { null },
    /** Stops what plays. */
    private val halt: () -> Unit = {},
    private val clock: () -> Long = { System.nanoTime() / 1_000_000 },
    /** Whether a film that has not begun waits for a server that is away, as one that plays does. */
    private val patient: Boolean = false,
) {
    private val _state = MutableStateFlow<PlaybackPlayerState>(PlaybackPlayerState.Idle)
    val state: StateFlow<PlaybackPlayerState> = _state.asStateFlow()

    private var closed = false
    private var preparationId = 0L
    private var workJob: Job? = null
    private var lastKnownPositionMs: Long = route.initialStartPositionMs

    /** Whether [lastKnownPositionMs] is where the film begins or is, and not only where it began for want of an answer. */
    private var placed = false
    private var autoRetryCount: Int = 0
    private var invalidatedSession: Boolean = false
    private var authRetryUsed = false

    /** What stopped the film, until another stream of it is there. */
    private var interruption: PlaybackFailure? = null

    /** Since when the film has not gone on. */
    private var stoppedAtMs: Long? = null

    /** How often the server was away when a film was to begin that has not begun yet. */
    private var absences = 0

    /** Tell a viewer that what they chose does not come. Each gets what the server has to say about it, if anything. */
    private var noSubtitles: ((String?) -> Unit)? = null
    private var noQuality: ((String?) -> Unit)? = null

    /** The same for the file that they picked, until the server has answered. */
    private var noSource: Pair<String, (String?) -> Unit>? = null

    /** Null once that one plays. Another file can be as good and take its place. */
    private val missedSource get() = noSource?.takeUnless { film?.plays(it.first) == true }?.second

    /** A film plays, and no other form of it is on its way. */
    private val plays get() = !closed && isCurrent() && _state.value is PlaybackPlayerState.Ready && workJob?.isActive != true

    /** Loads the film: at first, and again from where it is. */
    fun prepare() {
        if (closed || !isCurrent()) return
        autoRetryCount = 0
        absences = 0
        invalidatedSession = false
        workJob?.cancel()
        workJob = scope.launch { proceed() }
    }

    /** The viewer wants to try again. What has failed before may work by now. */
    fun retry() {
        if (closed || !isCurrent()) return
        film?.startOver()
        stoppedAtMs = null
        prepare()
    }

    /**
     * Another stream of the same film. Until the server has it the film plays on. When there is none it stays with this
     * one, unless that takes more than the viewer allows, or is not what others see who watch along.
     */
    private fun change() {
        if (closed || !isCurrent()) return
        // The answer to a running request comes too early to know of the change.
        if (_state.value !is PlaybackPlayerState.Ready) return prepare()
        workJob?.cancel()
        workJob = scope.launch {
            val result = load(position() ?: lastKnownPositionMs) ?: return@launch
            if (result is ApiResult.Success && film?.unchanged != true) return@launch publish(result.data)
            val lacking = film?.kept() == true
            if (film?.ends == true) {
                halt()
                // They can allow more, leave the connection that costs them, or leave the others.
                return@launch handleFailure(PlaybackFailureMapper.fromApiResult(result).copy(userRetryable = true), offer = film.offer)
            }
            // What plays already can be just what the viewer chose.
            val refuse = if (lacking) noSubtitles else missedSource ?: noQuality.takeIf { result !is ApiResult.Success }
            forgetChoices()
            // Only what the server says about the film is meant for the viewer.
            refuse?.invoke((result as? ApiResult.HttpError)?.takeIf { it.code == 422 }?.message?.takeIf { it.isNotBlank() })
        }
    }

    /** The viewer chose subtitles that only another stream has. */
    internal fun changeSubtitles(refused: (String?) -> Unit) {
        noSubtitles = refused
        change()
    }

    /** The viewer chose subtitles that what plays can show. */
    internal fun keepSubtitles() {
        noSubtitles = null
        // A running request asks for others.
        if (_state.value is PlaybackPlayerState.Ready && workJob?.isActive == true) change()
    }

    /** The viewer chose how much of the film to get. */
    internal fun choose(quality: FilmQuality, refused: (String?) -> Unit) {
        if (film?.choose(quality) != true) return
        noQuality = refused
        change()
    }

    /** The viewer picked one of the files that can play the title. It can be the one that plays, to stay with that after all. */
    internal fun pick(file: String, refused: (String?) -> Unit) {
        if (film == null || noSource == null && film.plays(file)) return
        film.pick(file)
        stoppedAtMs = null
        noSource = file to refused
        change()
    }

    /** Others watch along from now on, or nobody does any more. Whoever has another cut, or one on its way, changes to theirs. */
    internal fun watchTogether(together: Boolean) {
        val picks = together && noSource != null
        if (picks) noSource = null
        if (film?.watchTogether(together) == true || picks) change()
    }

    private fun forgetChoices() { noSubtitles = null; noQuality = null; noSource = null }

    /**
     * How the film loads, about once a second. It changes when the connection is too slow for it, and again when more
     * fits. To know that, [measure] loads a little of the original.
     */
    internal fun onLoading(loading: FilmLoading, measure: (FilmAdvice.Measure, (Long, Long) -> Unit) -> Unit) {
        // While a request is on its way, its answer comes first.
        if (!plays) return
        when (val advice = film?.loading(loading)) {
            FilmAdvice.Ask -> change()
            is FilmAdvice.Measure -> measure(advice) { bytes, ms ->
                PlaybackDiagnosticLog.info(PLAYBACK_CONTROLLER_TAG, "The connection carried $bytes bytes of the original in ${ms}ms")
                // The next request says so as well, whatever it is for.
                if (film.measured(bytes, ms) && plays) change()
            }
            FilmAdvice.GoOn, null -> Unit
        }
    }

    /**
     * The device does not show [picture] in time. The film plays on until the server has a smaller one. False while
     * something else is on its way.
     */
    internal fun onStruggle(picture: DecodedPicture): Boolean {
        if (!plays) return false
        if (film?.struggles(picture) == true) change()
        return true
    }

    /** Nothing else is to play any more. Whether a [change] was on its way. */
    fun stay(): Boolean {
        if (_state.value !is PlaybackPlayerState.Ready || workJob?.isActive != true) return false
        workJob?.cancel()
        forgetChoices()
        film?.forget()
        film?.kept()
        return true
    }

    fun close() {
        closed = true
        workJob?.cancel()
        workJob = null
        film?.close()
    }

    fun onPlaybackReady() {
        if (closed || !isCurrent()) return
        stoppedAtMs = null
        PlaybackDiagnosticLog.debug(PLAYBACK_CONTROLLER_TAG, "Playback renderer reached READY")
    }

    fun onPlayerError(failure: PlaybackFailure, positionMs: Long) {
        if (closed || !isCurrent()) return
        // The answer to a running request replaces what still plays.
        if (film != null && _state.value is PlaybackPlayerState.Loading) return
        if (_state.value is PlaybackPlayerState.Ready) workJob?.cancel()
        lastKnownPositionMs = positionMs.coerceAtLeast(0L)
        PlaybackDiagnosticLog.warn(
            PLAYBACK_CONTROLLER_TAG,
            "Playback error kind=${failure.kind} http=${failure.httpStatusCode ?: "none"} positionMs=$lastKnownPositionMs attempt=$autoRetryCount/${retryPolicy.maxAutoRetries}: ${failure.message}",
        )
        interruption = failure
        if (!goOn(failure)) handleFailure(failure, interruptedPlayback = true)
    }

    /** Whether the film goes on by itself: in another form, or as it was once the server is back. */
    private fun goOn(failure: PlaybackFailure): Boolean {
        // Each try can take long where a server accepts connections and says nothing.
        val since = stoppedAtMs ?: clock().also { stoppedAtMs = it }
        if (clock() - since >= LONGEST_INTERRUPTION_MS) return false
        val waitMs = (if (begun) film?.stopped(failure, lastKnownPositionMs) else beginsIn(failure)) ?: return false
        val waiting = if (failure.isAbsence) PlaybackPlayerState.Loading("Reconnecting…", reconnecting = true) else PlaybackPlayerState.Loading()
        _state.value = waiting
        workJob?.cancel()
        workJob = scope.launch {
            delay(waitMs)
            if (!closed && isCurrent()) proceed(waiting)
        }
        return true
    }

    private val begun get() = preparationId > 0

    /** Nothing has shown yet how this film plays here, so only a server that is away is asked again. */
    private fun beginsIn(failure: PlaybackFailure): Long? =
        if (patient && failure.isAbsence) (1_000L shl absences++.coerceAtMost(3)).coerceAtMost(5_000L) else null

    fun reportProgress(positionMs: Long, durationMs: Long) {
        if (closed || !isCurrent()) return
        val safePositionMs = positionMs.coerceAtLeast(0L)
        val safeDurationMs = durationMs.coerceAtLeast(0L)
        if (safeDurationMs <= 0L) return
        lastKnownPositionMs = safePositionMs
        // Enter the ordered reporter before a same-turn terminal event can seal this segment.
        scope.launch(start = CoroutineStart.UNDISPATCHED) {
            when (val result = progressReporter?.reportProgress(
                route = route,
                positionSeconds = safePositionMs / 1000.0,
                durationSeconds = safeDurationMs / 1000.0,
            ) ?: ApiResult.Success(Unit)) {
                is ApiResult.Success -> if (!closed && isCurrent()) onProgressCommitted()
                is ApiResult.HttpError -> {
                    val failure = PlaybackFailureMapper.fromHttpStatus(result.code, result.message)
                    if (failure.isAuthFailure) {
                        // A definitive protected-progress refusal retires only
                        // this still-current native owner; an error state alone
                        // leaves its player and route installed indefinitely.
                        invalidateSession(failure)
                    } else {
                        PlaybackDiagnosticLog.warn(PLAYBACK_CONTROLLER_TAG, "Progress report failed: HTTP ${result.code}")
                    }
                }
                else -> PlaybackDiagnosticLog.warn(PLAYBACK_CONTROLLER_TAG, "Progress report failed: ${PlaybackFailureMapper.fromApiResult(result).kind}")
            }
        }
    }

    fun onPlaybackExit(positionMs: Long, durationMs: Long) {
        reportProgress(positionMs, durationMs)
    }

    fun onPlaybackEnded(durationMs: Long) {
        lastKnownPositionMs = durationMs.coerceAtLeast(0L)
        reportProgress(lastKnownPositionMs, durationMs)
    }

    /** From where the film is. Before anything of it has played, that is up to the launch. */
    private suspend fun proceed(waiting: PlaybackPlayerState.Loading? = null) {
        val place = position() ?: lastKnownPositionMs.takeIf { placed }
            ?: if (preparationSource != null) null else resolveInitialStartPosition() ?: return
        prepareAt(place, waiting)
    }

    private suspend fun resolveInitialStartPosition(): Long? {
        if (!PlaybackStartPositionResolver.requiresServerResume(route)) {
            lastKnownPositionMs = route.initialStartPositionMs
            return lastKnownPositionMs
        }

        _state.value = PlaybackPlayerState.Loading(
            // Rust-owned copy (D5), the same text the play-intent controller shows.
            message = resolvingCopy().en,
            retryAttempt = autoRetryCount,
            maxRetryAttempts = retryPolicy.maxAutoRetries,
        )

        val result = resumeProgressProvider?.fetchResumeProgress(route.logicalMediaId)
        currentCoroutineContext().ensureActive()
        if (closed || !isCurrent()) return null
        if (result == null) {
            lastKnownPositionMs = 0L
            return lastKnownPositionMs
        }

        return when (result) {
            is ApiResult.Success -> {
                lastKnownPositionMs = PlaybackStartPositionResolver.fromServerProgress(result.data)
                placed = true
                PlaybackDiagnosticLog.info(
                    PLAYBACK_CONTROLLER_TAG,
                    "Resolved server resume media=${route.logicalMediaId} positionMs=$lastKnownPositionMs",
                )
                lastKnownPositionMs
            }
            is ApiResult.HttpError -> {
                val failure = PlaybackFailureMapper.fromHttpStatus(result.code, result.message)
                // Asked again with a fresh login, which may still know the place.
                if (failure.isAuthFailure && !authRetryUsed) {
                    handleFailure(failure)
                    null
                } else {
                    PlaybackDiagnosticLog.warn(
                        PLAYBACK_CONTROLLER_TAG,
                        "Resume lookup failed with HTTP ${result.code}; starting at 0",
                    )
                    lastKnownPositionMs = 0L
                    lastKnownPositionMs
                }
            }
            else -> {
                PlaybackDiagnosticLog.warn(
                    PLAYBACK_CONTROLLER_TAG,
                    "Resume lookup failed: ${PlaybackFailureMapper.fromApiResult(result).kind}; starting at 0",
                )
                lastKnownPositionMs = 0L
                lastKnownPositionMs
            }
        }
    }

    /** [waiting]: the film was interrupted, and this is what the viewer sees until it goes on. */
    private suspend fun prepareAt(positionMs: Long?, waiting: PlaybackPlayerState.Loading? = null) {
        _state.value = waiting ?: if (preparationSource != null) PlaybackPlayerState.Loading() else PlaybackPlayerState.Loading(
            retryAttempt = autoRetryCount,
            maxRetryAttempts = retryPolicy.maxAutoRetries,
        )
        val result = load(positionMs) ?: return
        if (result is ApiResult.Success) return publish(result.data)
        val failure = PlaybackFailureMapper.fromApiResult(result)
        if ((waiting != null || patient && !begun) && goOn(failure)) return
        // With no word from the server, the viewer reads what stopped the film.
        val said = interruption?.message.takeIf { failure.isAbsence || failure.httpStatusCode == null }
        val busy = film?.busy == true
        // What the server refuses now can be due to what has failed here before. Trying again starts over.
        handleFailure(failure.copy(message = said ?: failure.message,
            kind = if (busy) PlaybackFailureKind.Unavailable else failure.kind,
            userRetryable = failure.userRetryable || interruption?.userRetryable == true || busy), offer = film?.offer)
    }

    /** What to play from [positionMs] on. Null when nobody waits for it any more. */
    private suspend fun load(positionMs: Long?): ApiResult<PreparedPlayback>? {
        film?.begin()
        val result = when {
            preparationSource != null -> withContext(film ?: EmptyCoroutineContext) { preparationSource.prepare(positionMs) }
            film != null -> film.open(positionMs ?: 0L) { fetchTicket(positionMs ?: 0L) }
            else -> fetchTicket(positionMs ?: 0L)
        }
        currentCoroutineContext().ensureActive()
        if (closed || !isCurrent()) return null
        if (result is ApiResult.Success && result.data.route != route)
            return ApiResult.HttpError(409, "Playback context changed during preparation.")
        return result
    }

    private suspend fun fetchTicket(positionMs: Long): ApiResult<PreparedPlayback> {
        PlaybackDiagnosticLog.info(
            PLAYBACK_CONTROLLER_TAG,
            "Preparing ticketed playback media=${route.targetMediaId} positionMs=$positionMs attempt=$autoRetryCount/${retryPolicy.maxAutoRetries}",
        )
        val result = requireNotNull(ticketTransport).fetchTicket(route.targetMediaId)
        return try {
            result.mapSuccess { ticket ->
                PreparedPlayback(
                    route = route,
                    streamUrl = requireNotNull(streamUrlFactory).streamUrl(route.targetMediaId, ticket),
                    startPositionMs = positionMs,
                    ticketExpiresInSeconds = ticket.expiresInSeconds,
                    playbackDefaults = ticket.playbackDefaults,
                    episodeSequence = ticket.episodeSequence,
                )
            }
        } catch (e: IllegalArgumentException) {
            ApiResult.NetworkError(e.localizedMessage ?: "Invalid stream URL")
        } catch (e: IllegalStateException) {
            ApiResult.NetworkError(e.localizedMessage ?: "Server URL is not configured")
        }
    }

    private fun publish(answer: PreparedPlayback) {
        // The film may have played on, or been moved, while the server prepared this. That place means nothing in
        // another cut, for which the server names one.
        val place = answer.film?.startsAtMs?.toLong() ?: position()
        val prepared = place?.let { answer.copy(startPositionMs = it) } ?: answer
        PlaybackDiagnosticLog.info(
            PLAYBACK_CONTROLLER_TAG,
            "Playback ready url=${prepared.redactedStreamUrl} start=${prepared.startPositionMs}ms ticketTtl=${prepared.ticketExpiresInSeconds}s",
        )
        lastKnownPositionMs = prepared.startPositionMs
        placed = true
        interruption = null
        val missed = missedSource
        forgetChoices()
        film?.replaced()
        _state.value = PlaybackPlayerState.Ready(prepared, ++preparationId)
        missed?.invoke(null)
    }

    /** [offer] would play if the viewer agreed. */
    private fun handleFailure(failure: PlaybackFailure, interruptedPlayback: Boolean = false, offer: FilmSource? = null) {
        if (closed || !isCurrent()) return
        if (failure.isAuthFailure) {
            if (!authRetryUsed) {
                authRetryUsed = true
                scheduleRetry(failure)
            } else _state.value = PlaybackPlayerState.Error(failure)
            return
        }
        if (failure.autoRetryable && autoRetryCount < retryPolicy.maxAutoRetries) {
            scheduleRetry(failure, interruptedPlayback)
            return
        }

        // Nothing is wrong with the format of a file that does not come.
        _state.value = if (offer == null) PlaybackPlayerState.Error(failure)
            else PlaybackPlayerState.Error(failure.copy(kind = PlaybackFailureKind.Unavailable), offer = offer)
    }

    private fun scheduleRetry(failure: PlaybackFailure, interruptedPlayback: Boolean = false) {
        autoRetryCount += 1
        val attempt = autoRetryCount
        // A dropped stream can use the route the bridge has just recovered.
        // Leave ticket preparation, HTTP replies and later retries on the
        // normal policy, with the same retry budget for the item.
        val quick = interruptedPlayback && attempt == 1 && failure.httpStatusCode == null &&
            (failure.kind == PlaybackFailureKind.Network || failure.kind == PlaybackFailureKind.Timeout)
        val configured = retryPolicy.backoffMillis(attempt).coerceAtLeast(0L)
        val delayMs = if (quick) minOf(250L, configured) else configured
        PlaybackDiagnosticLog.info(
            PLAYBACK_CONTROLLER_TAG,
            "Retrying playback after ${failure.kind} in ${delayMs}ms attempt=$attempt/${retryPolicy.maxAutoRetries}",
        )
        workJob = scope.launch {
            _state.value = PlaybackPlayerState.Loading(
                message = "Reconnecting…",
                retryAttempt = attempt,
                maxRetryAttempts = retryPolicy.maxAutoRetries,
                reconnecting = true,
            )
            delay(delayMs)
            if (closed || !isCurrent()) return@launch
            proceed()
        }
    }

    private fun invalidateSession(failure: PlaybackFailure) {
        if (closed || !isCurrent() || invalidatedSession) return
        invalidatedSession = true
        _state.value = PlaybackPlayerState.SessionInvalidated(failure)
        PlaybackDiagnosticLog.warn(
            PLAYBACK_CONTROLLER_TAG,
            "Invalidating app session after playback auth failure http=${failure.httpStatusCode ?: "none"}",
        )
        onSessionInvalidated(failure)
    }
}
