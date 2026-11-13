package com.ferrex.android.core.playback

import com.ferrex.android.core.api.ApiResult
import com.ferrex.android.core.channels.*
import com.ferrex.android.core.companion.wire.ReceiverSnapshot
import com.ferrex.android.core.companion.wire.RuntimeState
import com.ferrex.android.core.companion.wire.WireUuid
import com.ferrex.android.core.playback.receiver.toReceiverWireContext
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.CoroutineStart
import kotlinx.coroutines.flow.Flow
import kotlinx.coroutines.launch
import kotlin.math.roundToLong

/** Exact frozen Channel DTO, including personal viewing binding/policy/cursor and issued revisions. */
internal data class ChannelExecutionContext(val channel: ChannelPlaybackContext, val servicesPrepared: ChannelPreparedPlayback? = null) : PlaybackContext {
    init { require(servicesPrepared == null || servicesPrepared.context === channel) }
    private var acknowledgedSource = channel
    private var receiverStarted = servicesPrepared == null
    fun receiverSourceContext(): ChannelPlaybackContext = if (receiverStarted) acknowledgedSource else channel
    fun acknowledgeSource(next: ChannelPlaybackContext): Boolean {
        val sameTicket = when {
            channel is ChannelPlaybackContext.Finite && next is ChannelPlaybackContext.Finite -> channel.ticket == next.ticket
            channel is ChannelPlaybackContext.Personal && next is ChannelPlaybackContext.Personal -> channel.ticket == next.ticket
            else -> false
        }
        if (!sameTicket || next.binding != channel.binding || next.modeRevision < acknowledgedSource.modeRevision ||
            next.sessionRevision < acknowledgedSource.sessionRevision) return false
        val previous = receiverSourceContext()
        acknowledgedSource = next
        return receiverSourceContext() != previous
    }
    fun confirmReceiverStarted(): Boolean {
        val previous = receiverSourceContext(); receiverStarted = true
        return receiverSourceContext() != previous
    }
    override val kind get() = when (channel) {
        is ChannelPlaybackContext.Finite -> PlaybackContextKind.FiniteChannel
        is ChannelPlaybackContext.Personal -> PlaybackContextKind.PersonalChannel
    }
}
internal sealed interface ChannelRuntimeCommand {
    data class Finite(val command: FiniteCommand) : ChannelRuntimeCommand
    data class Personal(val command: PersonalCommand) : ChannelRuntimeCommand
}

/**
 * Implemented by the ONE Channel controller/authority owner. submit enters its durable-before-effect
 * journal/ordered command path; it must preserve an unknown operation for readback and must not
 * infer acknowledgement from equal aggregate state. This runtime never mints command IDs or HTTP calls.
 */
internal interface ChannelPlaybackRuntimePort {
    val changes: Flow<*>
    fun isCurrent(context: ChannelPlaybackContext): Boolean
    fun resolveRoute(context: ChannelPlaybackContext): PlaybackRouteContract?
    suspend fun prepare(context: ChannelPlaybackContext, route: PlaybackRouteContract, positionMs: Long?): ApiResult<PreparedPlayback>
    /** Success can mean local admission only; actual acknowledgement/effects remain with the command owner. */
    suspend fun submit(context: ChannelPlaybackContext, command: ChannelRuntimeCommand): ApiResult<Unit>
}

/** Maps real engine observations into existing Channel commands without an ordinary writer. */
internal class ChannelPlaybackExecutionAdapter(
    private val host: PlaybackSessionHost,
    private val port: ChannelPlaybackRuntimePort,
    private val processScope: CoroutineScope,
) {
    private class Attempt(val context: ChannelExecutionContext, val route: PlaybackRouteContract) {
        var generation: Long? = null
        var sequence = 0L
        var steeringConsumed = false
        var serviceCheckpoint: ServiceCheckpoint? = null
    }
    private data class ServiceCheckpoint(val executionId: WireUuid, val source: ReceiverSnapshot, val command: ChannelRuntimeCommand)
    private var active: Attempt? = null

    fun launch(context: ChannelPlaybackContext, startPaused: Boolean = false, origin: PlaybackInputOrigin = PlaybackInputOrigin.Local,
        allowed: () -> Boolean = { true }, onNativeAttempt: (ChannelExecutionContext) -> Unit = {}): Boolean = launch(context, null, null,
        startState = PlaybackStartState(!startPaused, PlaybackTrackPreferences()), origin = origin,
        continuationCurrent = allowed, onNativeAttempt = onNativeAttempt, beforeEffectCurrent = allowed)

    /** Existing receiver dispatcher owns freshness; retain the SAME admitted seed/hint in this one reporter. */
    fun launchPreparedAllocated(issued: ChannelPreparedPlayback, nativeGeneration: Long, beforeEffectCurrent: () -> Boolean): Boolean {
        if (runCatching { issued.validate() }.isFailure || !beforeEffectCurrent()) return false
        return launch(issued.context, issued, nativeGeneration, beforeEffectCurrent = beforeEffectCurrent)
    }

    fun launchPreparedTransfer(issued: ChannelPreparedPlayback, nativeGeneration: Long, startState: PlaybackStartState,
        beforeEffectCurrent: () -> Boolean): Boolean {
        if (runCatching { issued.validate() }.isFailure || !beforeEffectCurrent()) return false
        return launch(issued.context, issued, nativeGeneration, startState, beforeEffectCurrent = beforeEffectCurrent)
    }
    private fun launch(context: ChannelPlaybackContext, issued: ChannelPreparedPlayback?, nativeGeneration: Long?,
        startState: PlaybackStartState? = null, origin: PlaybackInputOrigin = PlaybackInputOrigin.Local,
        continuationCurrent: () -> Boolean = { true }, onNativeAttempt: (ChannelExecutionContext) -> Unit = {}, beforeEffectCurrent: () -> Boolean): Boolean {
        if (!port.isCurrent(context) || !continuationCurrent() || !beforeEffectCurrent()) return false
        val ticket = when (context) {
            is ChannelPlaybackContext.Finite -> context.ticket.also { it.validate() }
            is ChannelPlaybackContext.Personal -> context.ticket.also { it.validate() }.ticket
        }
        context.binding.validate()
        if (context.modeRevision < 0 || context.sessionRevision < 0) return false
        val route = port.resolveRoute(context) ?: return false
        if (route.logicalMediaId != ticket.media_id.id || route.mediaType.routeValue != ticket.media_id.kind) return false
        val attempt = Attempt(ChannelExecutionContext(context, issued), route)
        fun current() = port.isCurrent(context) && continuationCurrent()
        fun sample(position: Long, duration: Long?): ChannelRuntimeCommand? {
            val generation = attempt.generation ?: return null
            if (!current()) return null
            val sequence = ++attempt.sequence
            return when (context) {
                is ChannelPlaybackContext.Finite -> ChannelRuntimeCommand.Finite(FiniteCommand.Checkpoint(
                    FiniteObservation(context.ticket, generation, sequence, position.coerceAtLeast(0), duration?.takeIf { it > 0 })))
                is ChannelPlaybackContext.Personal -> ChannelRuntimeCommand.Personal(PersonalCommand.Checkpoint(
                    PersonalObservation(context.ticket, generation, sequence, position.coerceAtLeast(0), duration?.takeIf { it > 0 })))
            }
        }
        fun terminal(position: Long, duration: Long, eof: Boolean) {
            val bounded = if (eof && duration > 0) position.coerceIn(0, duration) else position.coerceAtLeast(0)
            val observation = sample(bounded, duration)
            if (observation == null && eof) return
            val command = when (observation) {
                null -> when (context) {
                    is ChannelPlaybackContext.Finite -> ChannelRuntimeCommand.Finite(FiniteCommand.Exit())
                    is ChannelPlaybackContext.Personal -> ChannelRuntimeCommand.Personal(PersonalCommand.Exit())
                }
                is ChannelRuntimeCommand.Finite -> {
                    val value = (observation.command as FiniteCommand.Checkpoint).observation
                    ChannelRuntimeCommand.Finite(if (eof) FiniteCommand.Advance(value.ticket, FiniteAdvanceReason.Eof, value) else FiniteCommand.Exit(value))
                }
                is ChannelRuntimeCommand.Personal -> {
                    val value = (observation.command as PersonalCommand.Checkpoint).observation
                    ChannelRuntimeCommand.Personal(if (eof) PersonalCommand.CompleteItem(value.ticket, value, PersonalCompletionReason.Eof) else PersonalCommand.Exit(value))
                }
            }
            // Capture the entire outgoing context/observation before any dispatcher hop or replacement.
            processScope.launch(start = CoroutineStart.UNDISPATCHED) {
                if (!eof || current()) port.submit(context, command)
            }
        }
        val binding = BoundPlaybackSession(
            ticket = null, streamUrl = null, resume = null,
            progress = object : PlaybackProgressReporter {
                override suspend fun reportProgress(route: PlaybackRouteContract, positionSeconds: Double, durationSeconds: Double): ApiResult<Unit> {
                    if (attempt.steeringConsumed) return ApiResult.Success(Unit)
                    if (route != attempt.route || active !== attempt || !current()) return stale()
                    val command = sample((positionSeconds * 1000).roundToLong(), (durationSeconds * 1000).roundToLong()) ?: return stale()
                    return port.submit(context, command)
                }
            },
            isCurrent = ::current,
            onInvalidated = {}, onProgress = {},
            flush = { position, duration -> terminal(position, duration, eof = false) },
            ended = { position, duration -> terminal(position, duration, eof = true) },
            sessionKey = context.binding.route.sessionKey,
            preparationSource = PlaybackPreparationSource { position ->
                if (!current()) return@PlaybackPreparationSource stale()
                val first = attempt.generation == null
                attempt.generation = host.launchId
                port.prepare(context, route, if (first && issued != null) issued.resumePositionMs else position)
            },
        )
        val execution = PlaybackExecution(attempt.context, route, binding, port.changes, startState)
        // Retain this actual execution object before the host can begin asynchronous preparation.
        onNativeAttempt(attempt.context)
        val admitted = if (nativeGeneration == null) host.launchExecution(execution, origin = origin)
            else host.launchAllocatedExecution(execution, nativeGeneration, beforeEffectCurrent)
        if (!admitted) return false
        active = attempt
        return true
    }

    /** Continuation may retain a terminal/quiescent engine, but never a finished or replaced one. */
    fun ownsPlayback(context: ChannelPlaybackContext): Boolean = active?.let {
        (it.context.channel == context || it.context.receiverSourceContext() == context) && it.generation == host.launchId && host.context == it.context
    } == true

    /** Canonical normal ACK updates current source CAS only; issued authority and the bound player stay immutable. */
    fun acknowledgedSource(binding: ChannelBinding, response: ChannelCommandResponse) {
        val attempt = active ?: return
        val original = attempt.context.channel
        if (binding != original.binding || !ownsPlayback(original) || !port.isCurrent(original)) return
        val mode = response.mode
        val next = when (val session = response.session) {
            is ChannelSessionDocument.Finite -> session.session.ticket?.let { ChannelPlaybackContext.Finite(binding, mode.revision, session.session.revision, it) }
            is ChannelSessionDocument.Personal -> session.session.ticket?.let { ChannelPlaybackContext.Personal(binding, mode.revision, session.session.revision, it) }
            null -> null
        } ?: return
        val ticket = when (next) { is ChannelPlaybackContext.Finite -> next.ticket; is ChannelPlaybackContext.Personal -> next.ticket.ticket }
        if (mode.active_channel_id != ticket.channel_id || mode.device_id != binding.deviceId || mode.generation != ticket.server_generation) return
        if (attempt.context.acknowledgeSource(next)) refreshSource()
    }
    fun refreshSource() { active?.let { attempt -> attempt.generation?.let { host.refreshReceiverContext(it, attempt.context) } } }

    fun releaseCancelledCheckpoint(executionId: WireUuid) {
        active?.takeIf { it.serviceCheckpoint?.executionId == executionId }?.serviceCheckpoint = null
    }

    /** Actual paused native sample, using this SAME reporter generation/counter. Controller still owns staging/CAS/HTTP. */
    fun captureServiceCheckpoint(executionId: WireUuid, source: ReceiverSnapshot): ChannelRuntimeCommand? {
        val attempt = active ?: return null
        val context = attempt.context.receiverSourceContext()
        val generation = attempt.generation ?: return null
        val position = source.position ?: return null
        if (!ownsPlayback(context) || !port.isCurrent(context) || source.state != RuntimeState.Paused ||
            source.fence.localGeneration != host.nativeGeneration || host.context?.toReceiverWireContext() != source.context) return null
        attempt.serviceCheckpoint?.let { return it.command.takeIf { _ -> it.executionId == executionId && it.source == source } }
        if (attempt.steeringConsumed || attempt.sequence == Long.MAX_VALUE) return null
        val sequence = ++attempt.sequence
        val command = when (context) {
            is ChannelPlaybackContext.Finite -> ChannelRuntimeCommand.Finite(FiniteCommand.Checkpoint(
                FiniteObservation(context.ticket, generation, sequence, position.positionMs, position.durationMs)))
            is ChannelPlaybackContext.Personal -> ChannelRuntimeCommand.Personal(PersonalCommand.Checkpoint(
                PersonalObservation(context.ticket, generation, sequence, position.positionMs, position.durationMs)))
        }
        attempt.serviceCheckpoint = ServiceCheckpoint(executionId, source, command)
        return command
    }

    fun canSteer(context: ChannelPlaybackContext): Boolean = active?.let {
        it.context.channel == context && !it.steeringConsumed && it.generation?.let { generation ->
            port.isCurrent(context) && host.acceptsExecution(generation, it.context)
        } == true && host.player != null
    } == true

    /** One same-kind Switch, with the outgoing native sample captured before suspension. */
    suspend fun switchCurrent(expected: ChannelPlaybackContext, target: ChannelSwitchTarget): ApiResult<Unit> {
        val attempt = active ?: return stale()
        if (!canSteer(expected)) return stale()
        val generation = attempt.generation ?: return stale()
        val destination = when (target) {
            is ChannelSwitchTarget.Finite -> if (expected is ChannelPlaybackContext.Finite) target.channelId else return stale()
            is ChannelSwitchTarget.Personal -> if (expected is ChannelPlaybackContext.Personal) target.channelId else return stale()
        }
        if (runCatching { channelUuid(destination) }.isFailure) return stale()
        val source = when (expected) {
            is ChannelPlaybackContext.Finite -> expected.ticket.channel_id
            is ChannelPlaybackContext.Personal -> expected.ticket.ticket.channel_id
        }
        if (destination == source) return stale()
        val player = host.player ?: return stale()
        val position = player.currentPosition.coerceAtLeast(0)
        val duration = player.duration.takeIf { it > 0 && it != androidx.media3.common.C.TIME_UNSET }
        val sequence = ++attempt.sequence
        val command = when (expected) {
            is ChannelPlaybackContext.Finite -> ChannelRuntimeCommand.Finite(FiniteCommand.Switch(destination,
                FiniteObservation(expected.ticket, generation, sequence, position, duration)))
            is ChannelPlaybackContext.Personal -> ChannelRuntimeCommand.Personal(PersonalCommand.Switch(destination,
                PersonalObservation(expected.ticket, generation, sequence, position, duration)))
        }
        attempt.steeringConsumed = true
        host.applyAuthorizedControl(PlaybackControl.SetPlaying(false), host.nativeGeneration) { ownsPlayback(expected) }
        return port.submit(expected, command).also { if (it !is ApiResult.Success) attempt.steeringConsumed = false }
    }

    /** Personal Next is ONE skip_turn; finite Next is ONE advance(user_skip). No pre-checkpoint. */
    suspend fun skipCurrent(): ApiResult<Unit> {
        val attempt = active ?: return stale()
        val context = attempt.context.channel
        val generation = attempt.generation ?: return stale()
        if (attempt.steeringConsumed || !port.isCurrent(context) || !host.acceptsExecution(generation, attempt.context)) return stale()
        val player = host.player ?: return stale()
        // The native read is captured before suspension/reset, never after the destination prepares.
        val position = player.currentPosition.coerceAtLeast(0)
        val duration = player.duration.takeIf { it > 0 && it != androidx.media3.common.C.TIME_UNSET }
        val sequence = ++attempt.sequence
        val command = when (context) {
            is ChannelPlaybackContext.Finite -> ChannelRuntimeCommand.Finite(FiniteCommand.Advance(context.ticket, FiniteAdvanceReason.UserSkip,
                FiniteObservation(context.ticket, generation, sequence, position, duration)))
            is ChannelPlaybackContext.Personal -> ChannelRuntimeCommand.Personal(PersonalCommand.SkipTurn(context.ticket,
                PersonalObservation(context.ticket, generation, sequence, position, duration)))
        }
        attempt.steeringConsumed = true
        host.applyAuthorizedControl(PlaybackControl.SetPlaying(false), host.nativeGeneration) { ownsPlayback(context) }
        // A failure releases local steering; Resume/Next/Exit remain usable.
        return port.submit(context, command).also { if (it !is ApiResult.Success) attempt.steeringConsumed = false }
    }

    /** Centered transport moves one occurrence and never fabricates an EOF. */
    suspend fun navigateItem(previous: Boolean): ApiResult<Unit> {
        val attempt = active ?: return stale()
        val context = attempt.context.channel
        val generation = attempt.generation ?: return stale()
        if (attempt.steeringConsumed || !port.isCurrent(context) || !host.acceptsExecution(generation, attempt.context)) return stale()
        val sample = capturedObservation(context) ?: return stale()
        val command = when (sample) {
            is ChannelSourceSample.Finite -> ChannelRuntimeCommand.Finite(if (previous)
                FiniteCommand.PreviousItem(sample.observation.ticket, sample.observation)
                else FiniteCommand.NextItem(sample.observation.ticket, sample.observation))
            is ChannelSourceSample.Personal -> ChannelRuntimeCommand.Personal(if (previous)
                PersonalCommand.PreviousItem(sample.observation.ticket, sample.observation)
                else PersonalCommand.NextItem(sample.observation.ticket, sample.observation))
        }
        attempt.steeringConsumed = true
        host.applyAuthorizedControl(PlaybackControl.SetPlaying(false), host.nativeGeneration) { ownsPlayback(context) }
        return port.submit(context, command).also { if (it !is ApiResult.Success) attempt.steeringConsumed = false }
    }

    fun capturedObservation(context: ChannelPlaybackContext): ChannelSourceSample? {
        val attempt = active?.takeIf { ownsPlayback(context) } ?: return null
        val generation = attempt.generation ?: return null
        val player = host.player ?: return null
        val position = player.currentPosition.coerceAtLeast(0)
        val duration = player.duration.takeIf { it > 0 && it != androidx.media3.common.C.TIME_UNSET }
        val sequence = ++attempt.sequence
        return when (context) {
            is ChannelPlaybackContext.Finite -> ChannelSourceSample.Finite(FiniteObservation(context.ticket, generation, sequence, position, duration))
            is ChannelPlaybackContext.Personal -> ChannelSourceSample.Personal(PersonalObservation(context.ticket, generation, sequence, position, duration))
        }
    }
    suspend fun pauseCurrent(context: ChannelPlaybackContext): ApiResult<Unit> {
        val sample = capturedObservation(context) ?: return stale()
        val attempt = active ?: return stale()
        attempt.steeringConsumed = true
        host.applyAuthorizedControl(PlaybackControl.SetPlaying(false), host.nativeGeneration) { ownsPlayback(context) }
        val command = when (sample) {
            is ChannelSourceSample.Finite -> ChannelRuntimeCommand.Finite(FiniteCommand.Pause(sample.observation))
            is ChannelSourceSample.Personal -> ChannelRuntimeCommand.Personal(PersonalCommand.Pause(sample.observation))
        }
        return port.submit(context, command).also { attempt.steeringConsumed = false }
    }

    private fun stale(): ApiResult.HttpError = ApiResult.HttpError(409, "Channel execution is no longer current or needs reconciliation")
}
