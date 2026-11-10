package com.ferrex.android.core.playback

import android.os.SystemClock
import com.ferrex.android.core.api.ApiResult
import com.ferrex.android.core.watch.WatchMediaProgress
import com.ferrex.presentation.core.Activation
import com.ferrex.presentation.core.Authority
import com.ferrex.presentation.core.EffectResult
import com.ferrex.presentation.core.EpisodeWatch
import com.ferrex.presentation.core.LaunchDecision
import com.ferrex.presentation.core.LaunchGate
import com.ferrex.presentation.core.Now
import com.ferrex.presentation.core.PlayIntentEffect
import com.ferrex.presentation.core.PlayIntentEvent
import com.ferrex.presentation.core.PlayIntentView
import com.ferrex.presentation.core.PlayTarget
import com.ferrex.presentation.core.ProgressFact
import com.ferrex.presentation.core.ReadFailure
import com.ferrex.presentation.core.Readiness
import com.ferrex.presentation.core.ResumePolicy
import com.ferrex.presentation.core.StartRequest
import com.ferrex.presentation.ffi.PlayIntentHandle
import com.ferrex.presentation.ffi.PlayIntentStep
import com.ferrex.presentation.ffi.episodeWatch
import com.ferrex.presentation.ffi.launchGate
import com.ferrex.presentation.ffi.progressRowFromSeconds
import com.ferrex.presentation.ffi.serverResumePolicy
import java.util.UUID
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.launch

/** The resume thresholds (D9): the server's defaults, until a server response carries them. */
object PlayIntentPolicy {
    val resume: ResumePolicy by lazy { serverResumePolicy() }

    /** How the shared rule classifies an episode whose progress is not read yet. */
    val unreadWatch: EpisodeWatch by lazy { episodeWatch(ProgressFact.Unread, resume) }
}

/**
 * Positional keys for next-episode rows: the shared rule picks a row, and the host maps the
 * position back to its own episode, so host identities never need to be UUIDs.
 */
fun episodeRowKey(index: Int): String = UUID(0L, index.toLong()).toString()

/** The row position [episodeRowKey] encoded, if [key] is one. */
fun episodeRowIndex(key: String?): Int? = key?.let { runCatching { UUID.fromString(it) }.getOrNull() }
    ?.takeIf { it.mostSignificantBits == 0L && it.leastSignificantBits in 0L..Int.MAX_VALUE.toLong() }
    ?.leastSignificantBits?.toInt()

/** A host progress record as the Rust fact; `null` is no saved progress. */
fun WatchMediaProgress?.toProgressFact(): ProgressFact = this?.let {
    ProgressFact.Recorded(progressRowFromSeconds(it.positionSeconds, it.durationSeconds, it.isCompleted, it.pendingMutation))
} ?: ProgressFact.Absent

/** A progress read's reply as the controller's effect result. */
fun ApiResult<WatchMediaProgress?>?.toProgressResult(): EffectResult = when (this) {
    is ApiResult.Success -> EffectResult.Progress(data.toProgressFact())
    is ApiResult.HttpError -> EffectResult.ProgressFailed(
        if (PlaybackFailureMapper.fromHttpStatus(code, message).isAuthFailure) ReadFailure.UNAUTHORIZED else ReadFailure.UNAVAILABLE,
    )
    else -> EffectResult.ProgressFailed(ReadFailure.UNAVAILABLE)
}

/** Host-minted authority for one surface, until the connection lifecycle (D6) mints it. */
class PlayIntentAuthority {
    private var key: Triple<String, String, String>? = null
    private var epoch = 0uL

    fun of(serverUrl: String, accountId: String, sessionKey: String): Authority {
        val next = Triple(serverUrl, accountId, sessionKey)
        if (next != key) {
            key = next
            epoch++
        }
        return Authority(account = accountId, server = serverUrl, epoch = epoch, corpusRevision = 0uL)
    }
}

/** Suspend-inclusive host time (user plan, section 2.5). */
fun elapsedNow(): Now = Now(
    monoUs = (SystemClock.elapsedRealtimeNanos() / 1_000L).toULong(),
    unixMs = System.currentTimeMillis(),
)

/**
 * Host adapter for the Rust play-intent controller on one Android surface (phone or TV).
 *
 * Every Play activation steps the controller first: the launch gate (D8) and the start
 * decision (D2, D9, D16) come from Rust. A route that resumes from the server's saved
 * position reads that position as a controller effect. The surface reports Back and
 * authority changes as events and delivers every read result to `step`, which drops a late
 * one (I2, S6); the host never filters results itself. Call on the main thread.
 */
class PlayIntentSession(
    private val scope: CoroutineScope,
    private val readProgress: suspend (logicalMediaId: String) -> EffectResult,
    private val clock: () -> Now = ::elapsedNow,
) {
    private val handle = PlayIntentHandle()
    private var activation: Pending? = null

    /** What the controller shows; `Resolving` carries Rust copy while a position is read. */
    var view: PlayIntentView = PlayIntentView.Idle
        private set

    private class Pending(
        val route: PlaybackRouteContract,
        val launch: (PlaybackRouteContract) -> Unit,
        val refuse: (String) -> Unit,
        val invalidated: () -> Unit,
    )

    /**
     * Play [route]: [launch] receives the route carrying Rust's start, or [refuse] receives
     * Rust's copy. A route without a position and not starting over resumes from the
     * server's saved position, read first.
     */
    fun activate(
        route: PlaybackRouteContract,
        authority: Authority,
        readiness: Readiness,
        launch: (PlaybackRouteContract) -> Unit,
        refuse: (String) -> Unit,
        invalidated: () -> Unit = {},
    ) {
        val id = route.logicalMediaId
        if (id.length != 36 || runCatching { UUID.fromString(id) }.isFailure) {
            // Not a controller identity; the launch policy still gates it, and admission refuses it.
            // It still supersedes any pending activation.
            back()
            when (val gate = launchGate(readiness)) {
                is LaunchGate.Open -> launch(route)
                is LaunchGate.Blocked -> refuse(gate.copy.en)
            }
            return
        }
        activation = Pending(route, launch, refuse, invalidated)
        val start = route.startRequest()
        val target = PlayTarget.Media(
            media = route.logicalMediaId,
            progress = if (start is StartRequest.Saved) ProgressFact.Unread else ProgressFact.Absent,
        )
        val step = handle.step(PlayIntentEvent.Activate(Activation(authority, target, start, readiness, PlayIntentPolicy.resume)), clock())
        apply(step)
        if (step.effects.isEmpty()) {
            when (val current = view) {
                is PlayIntentView.Blocked -> refuse(current.copy.en)
                is PlayIntentView.Unavailable -> refuse(current.copy.en)
                else -> Unit
            }
        }
    }

    /** Back, Stop, Home or leaving the surface abandons a pending activation. */
    fun back() = apply(handle.step(PlayIntentEvent.Back, clock()))

    /** The account, server or session changed. */
    fun authorityChanged(authority: Authority) = apply(handle.step(PlayIntentEvent.AuthorityChanged(authority), clock()))

    private fun apply(step: PlayIntentStep) {
        step.view?.let { view = it }
        for (effect in step.effects) {
            when (effect) {
                is PlayIntentEffect.ReadProgress -> scope.launch {
                    val result = readProgress(effect.media)
                    apply(handle.step(PlayIntentEvent.Effect(effect.op, result), clock()))
                }
                is PlayIntentEffect.Launch -> activation?.let { it.launch(it.route.resolved(effect.decision)) }
                is PlayIntentEffect.InvalidateSession -> activation?.invalidated?.invoke()
                // Android resolves a series' next episode in its detail model.
                is PlayIntentEffect.ReadNextUp -> Unit
            }
        }
    }
}

/** How this route asks playback to start. */
fun PlaybackRouteContract.startRequest(): StartRequest = when {
    startOver -> StartRequest.FromBeginning
    startPositionSeconds != null -> StartRequest.At(requireNotNull(startPositionSeconds))
    else -> StartRequest.Saved
}

/** The route carrying Rust's start; a route that already names its start is unchanged. */
internal fun PlaybackRouteContract.resolved(decision: LaunchDecision): PlaybackRouteContract =
    if (startOver || startPositionSeconds != null) this
    else copy(startPositionSeconds = decision.startMs.toDouble() / 1000.0)
