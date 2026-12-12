package com.ferrex.android.core.playback

import com.ferrex.presentation.ffi.resolvingCopy
import com.ferrex.android.core.api.ApiResult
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

private const val PLAYBACK_CONTROLLER_TAG = "PlaybackController"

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
) {
    private val _state = MutableStateFlow<PlaybackPlayerState>(PlaybackPlayerState.Idle)
    val state: StateFlow<PlaybackPlayerState> = _state.asStateFlow()

    private var closed = false
    private var preparationId = 0L
    private var workJob: Job? = null
    private var lastKnownPositionMs: Long = route.initialStartPositionMs
    private var autoRetryCount: Int = 0
    private var invalidatedSession: Boolean = false
    private var authRetryUsed = false

    fun prepare() {
        if (closed || !isCurrent()) return
        autoRetryCount = 0
        invalidatedSession = false
        prepareInitial()
    }

    fun retry(positionMs: Long? = null) {
        if (positionMs != null) lastKnownPositionMs = positionMs.coerceAtLeast(0)
        if (closed || !isCurrent()) return
        autoRetryCount = 0
        invalidatedSession = false
        prepareFrom(lastKnownPositionMs)
    }

    fun close() {
        ticketTransport?.close()
        closed = true
        workJob?.cancel()
        workJob = null
    }

    fun onPlaybackReady() {
        if (closed || !isCurrent()) return
        PlaybackDiagnosticLog.debug(PLAYBACK_CONTROLLER_TAG, "Playback renderer reached READY")
    }

    fun onPlayerError(failure: PlaybackFailure, positionMs: Long) {
        if (closed || !isCurrent()) return
        lastKnownPositionMs = positionMs.coerceAtLeast(0L)
        PlaybackDiagnosticLog.warn(
            PLAYBACK_CONTROLLER_TAG,
            "Playback error kind=${failure.kind} http=${failure.httpStatusCode ?: "none"} positionMs=$lastKnownPositionMs attempt=$autoRetryCount/${retryPolicy.maxAutoRetries}: ${failure.message}",
        )
        handleFailure(failure, interruptedPlayback = true)
    }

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

    private fun prepareInitial() {
        workJob?.cancel()
        workJob = scope.launch {
            if (preparationSource != null) {
                prepareAuthoritative(null)
            } else {
                val positionMs = resolveInitialStartPosition() ?: return@launch
                fetchTicketAndPublish(positionMs)
            }
        }
    }

    private fun prepareFrom(positionMs: Long) {
        workJob?.cancel()
        workJob = scope.launch {
            if (preparationSource != null) prepareAuthoritative(positionMs.coerceAtLeast(0L))
            else fetchTicketAndPublish(positionMs.coerceAtLeast(0L))
        }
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
                PlaybackDiagnosticLog.info(
                    PLAYBACK_CONTROLLER_TAG,
                    "Resolved server resume media=${route.logicalMediaId} positionMs=$lastKnownPositionMs",
                )
                lastKnownPositionMs
            }
            is ApiResult.HttpError -> {
                val failure = PlaybackFailureMapper.fromHttpStatus(result.code, result.message)
                if (failure.isAuthFailure) {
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

    private suspend fun fetchTicketAndPublish(positionMs: Long) {
        _state.value = PlaybackPlayerState.Loading(
            retryAttempt = autoRetryCount,
            maxRetryAttempts = retryPolicy.maxAutoRetries,
        )
        PlaybackDiagnosticLog.info(
            PLAYBACK_CONTROLLER_TAG,
            "Preparing ticketed playback media=${route.targetMediaId} positionMs=$positionMs attempt=$autoRetryCount/${retryPolicy.maxAutoRetries}",
        )

        val result = requireNotNull(ticketTransport).fetchTicket(route.targetMediaId)
        currentCoroutineContext().ensureActive()
        if (closed || !isCurrent()) return
        when (result) {
            is ApiResult.Success -> {
                val streamUrl = try {
                    requireNotNull(streamUrlFactory).streamUrl(route.targetMediaId, result.data)
                } catch (e: IllegalArgumentException) {
                    handleFailure(PlaybackFailureMapper.network(e.localizedMessage ?: "Invalid stream URL"))
                    return
                } catch (e: IllegalStateException) {
                    handleFailure(PlaybackFailureMapper.network(e.localizedMessage ?: "Server URL is not configured"))
                    return
                }
                val prepared = PreparedPlayback(
                    route = route,
                    streamUrl = streamUrl,
                    startPositionMs = positionMs,
                    ticketExpiresInSeconds = result.data.expiresInSeconds,
                    playbackDefaults = result.data.playbackDefaults,
                )
                PlaybackDiagnosticLog.info(
                    PLAYBACK_CONTROLLER_TAG,
                    "Playback ready url=${prepared.redactedStreamUrl} start=${prepared.startPositionMs}ms ticketTtl=${prepared.ticketExpiresInSeconds}s",
                )
                _state.value = PlaybackPlayerState.Ready(prepared, ++preparationId)
            }
            else -> handleFailure(PlaybackFailureMapper.fromApiResult(result))
        }
    }

    private suspend fun prepareAuthoritative(positionMs: Long?) {
        _state.value = PlaybackPlayerState.Loading()
        val result = requireNotNull(preparationSource).prepare(positionMs)
        currentCoroutineContext().ensureActive()
        if (closed || !isCurrent()) return
        when (result) {
            is ApiResult.Success -> {
                if (result.data.route != route) {
                    handleFailure(PlaybackFailureMapper.unknown("Playback context changed during preparation."))
                    return
                }
                lastKnownPositionMs = result.data.startPositionMs
                _state.value = PlaybackPlayerState.Ready(result.data, ++preparationId)
            }
            else -> handleFailure(PlaybackFailureMapper.fromApiResult(result))
        }
    }

    private fun handleFailure(failure: PlaybackFailure, interruptedPlayback: Boolean = false) {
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

        _state.value = PlaybackPlayerState.Error(failure)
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
            )
            delay(delayMs)
            if (closed || !isCurrent()) return@launch
            if (preparationSource != null) prepareAuthoritative(lastKnownPositionMs)
            else fetchTicketAndPublish(lastKnownPositionMs)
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
