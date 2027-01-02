package com.ferrex.android.core.playback

import com.ferrex.android.core.api.ApiResult
import com.ferrex.android.core.channels.*
import com.ferrex.android.core.companion.wire.ReceiverSnapshot
import com.ferrex.android.core.companion.wire.RuntimeState
import com.ferrex.android.core.companion.wire.WireUuid
import com.ferrex.android.core.playback.receiver.toReceiverWireContext
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.CoroutineStart
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.Flow
import kotlinx.coroutines.launch
import kotlin.math.roundToLong

/** Exact frozen Channel DTO, including personal viewing binding/policy/cursor and issued revisions. */
internal data class ChannelExecutionContext(val channel: ChannelPlaybackContext, val servicesPrepared: ChannelPreparedPlayback? = null) : PlaybackContext {
    init { require(servicesPrepared == null || servicesPrepared.context === channel) }
    // The decoder can send a second end event or reset its clock when
    // released. Keep the first short sample with this execution alone.
    var interruptedEnd: NativePlaybackEnd? = null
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
    data class Personal(val command: PersonalCommand, val interruptedExit: Boolean = false) : ChannelRuntimeCommand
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
    /** Whether a submitted command waited for a server that was away. Returns once it no longer does. */
    suspend fun outwaited(): Boolean = false
}

/** Maps real engine observations into existing Channel commands without an ordinary writer. */
internal class ChannelPlaybackExecutionAdapter(
    private val host: PlaybackSessionHost,
    private val port: ChannelPlaybackRuntimePort,
    private val processScope: CoroutineScope,
) {
    private class Attempt(var context: ChannelExecutionContext, val route: PlaybackRouteContract) {
        var generation: Long? = null
        var sourceEpoch = 0L
        var continuationCurrent: () -> Boolean = { true }
        var sequence = 0L
        var steeringConsumed = false
        var serviceCheckpoint: ServiceCheckpoint? = null
    }
    private data class ServiceCheckpoint(val executionId: WireUuid, val source: ReceiverSnapshot, val command: ChannelRuntimeCommand)
    private var active: Attempt? = null

    fun launch(context: ChannelPlaybackContext, startPaused: Boolean = false, origin: PlaybackInputOrigin = PlaybackInputOrigin.Local,
        allowed: () -> Boolean = { true }, onNativeAttempt: (ChannelExecutionContext) -> Unit = {}, tracks: PlaybackTrackPreferences? = null): Boolean = launch(context, null, null,
        startState = PlaybackStartState(!startPaused, tracks ?: PlaybackTrackPreferences()), origin = origin,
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
        val attempt = Attempt(ChannelExecutionContext(context, issued), route).also { it.continuationCurrent = continuationCurrent }
        fun sourceCurrent(source: ChannelPlaybackContext, epoch: Long) = attempt.sourceEpoch == epoch &&
            attempt.context.channel == source && port.isCurrent(source) && attempt.continuationCurrent()
        fun current() = sourceCurrent(attempt.context.channel, attempt.sourceEpoch)
        fun sample(source: ChannelPlaybackContext, epoch: Long, position: Long, duration: Long?): ChannelRuntimeCommand? {
            val generation = attempt.generation ?: return null
            if (!sourceCurrent(source, epoch)) return null
            val sequence = ++attempt.sequence
            return when (source) {
                is ChannelPlaybackContext.Finite -> ChannelRuntimeCommand.Finite(FiniteCommand.Checkpoint(
                    FiniteObservation(source.ticket, generation, sequence, position.coerceAtLeast(0), duration?.takeIf { it > 0 })))
                is ChannelPlaybackContext.Personal -> ChannelRuntimeCommand.Personal(PersonalCommand.Checkpoint(
                    PersonalObservation(source.ticket, generation, sequence, position.coerceAtLeast(0), duration?.takeIf { it > 0 })))
            }
        }
        fun terminal(position: Long, duration: Long, eof: Boolean) {
            val source = attempt.context.channel
            val epoch = attempt.sourceEpoch
            val interrupted = if (eof) null else attempt.context.interruptedEnd
            val bounded = if (eof && duration > 0) position.coerceIn(0, duration) else position.coerceAtLeast(0)
            val observation = sample(source, epoch, interrupted?.positionMs ?: bounded, interrupted?.durationMs ?: duration)
            if (observation == null && eof) return
            val command = when (observation) {
                null -> when (source) {
                    is ChannelPlaybackContext.Finite -> ChannelRuntimeCommand.Finite(FiniteCommand.Exit())
                    is ChannelPlaybackContext.Personal -> ChannelRuntimeCommand.Personal(PersonalCommand.Exit(), interruptedExit = interrupted != null)
                }
                is ChannelRuntimeCommand.Finite -> {
                    val value = (observation.command as FiniteCommand.Checkpoint).observation
                    ChannelRuntimeCommand.Finite(if (eof) FiniteCommand.Advance(value.ticket, FiniteAdvanceReason.Eof, value) else FiniteCommand.Exit(value))
                }
                is ChannelRuntimeCommand.Personal -> {
                    val value = (observation.command as PersonalCommand.Checkpoint).observation
                    if (eof) ChannelRuntimeCommand.Personal(PersonalCommand.CompleteItem(value.ticket, value, PersonalCompletionReason.Eof))
                    else ChannelRuntimeCommand.Personal(PersonalCommand.Exit(value), interruptedExit = interrupted != null)
                }
            }
            // Bound the ended presentation independently of the durable command. A
            // timeout never cancels/replays its uncertain submission or clears its journal.
            val execution = attempt.context
            val end = host.channelNativeEnd(execution)
            fun retireEnded() {
                if (eof && end != null && active === attempt && attempt.sourceEpoch == epoch) {
                    host.finishEndedChannel(execution, end)
                }
            }
            processScope.launch(start = CoroutineStart.UNDISPATCHED) {
                // What follows begins with the answer of a server that restarts, so its picture stays until then.
                val deadline = if (eof) launch { do delay(5_000) while (port.outwaited()); retireEnded() } else null
                try {
                    if (!eof || sourceCurrent(source, epoch)) {
                        if (port.submit(source, command) !is ApiResult.Success) retireEnded()
                    }
                } catch (cancelled: CancellationException) { throw cancelled }
                catch (failure: Exception) { if (eof) retireEnded() else throw failure }
                finally { deadline?.cancel() }
            }
        }
        val binding = BoundPlaybackSession(
            ticket = null, streamUrl = null, resume = null,
            progress = object : PlaybackProgressReporter {
                override suspend fun reportProgress(route: PlaybackRouteContract, positionSeconds: Double, durationSeconds: Double): ApiResult<Unit> {
                    if (attempt.steeringConsumed) return ApiResult.Success(Unit)
                    if (route != attempt.route || active !== attempt || !current()) return stale()
                    val source = attempt.context.channel
                    val epoch = attempt.sourceEpoch
                    val command = sample(source, epoch, (positionSeconds * 1000).roundToLong(), (durationSeconds * 1000).roundToLong()) ?: return stale()
                    return port.submit(source, command)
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
                port.prepare(attempt.context.channel, route, if (first && issued != null) issued.resumePositionMs else position)
            },
        )
        val execution = PlaybackExecution(attempt.context, route, binding, port.changes, startState)
        // Retain this actual execution object before the host can begin asynchronous preparation.
        onNativeAttempt(attempt.context)
        // Native prepare can deliver EOF inline. Install this attempt before that
        // callback so even an immediate terminal refusal can retire its presentation.
        val previous = active
        active = attempt
        val admitted = if (nativeGeneration == null) host.launchExecution(execution, origin = origin)
            else host.launchAllocatedExecution(execution, nativeGeneration, beforeEffectCurrent)
        if (!admitted && active === attempt) active = previous
        return admitted
    }

    /** Continuation may retain a terminal/quiescent engine, but never a finished or replaced one. */
    fun ownsPlayback(context: ChannelPlaybackContext): Boolean = active?.let {
        (it.context.channel == context || it.context.receiverSourceContext() == context) && it.generation == host.launchId && host.context == it.context
    } == true

    internal class RetainedResume internal constructor(
        val source: ChannelPlaybackContext, val execution: ChannelExecutionContext,
        val player: androidx.media3.common.Player, internal val current: () -> Boolean,
        internal val epoch: Long,
    )

    fun captureRetainedResume(source: ChannelPlaybackContext): RetainedResume? {
        val attempt = active ?: return null
        val player = host.player ?: return null
        if (!ownsPlayback(source) || !port.isCurrent(source) || host.state.value !is PlaybackPlayerState.Ready ||
            player.playbackState != androidx.media3.common.Player.STATE_READY || player.playWhenReady || player.playerError != null) return null
        val execution = attempt.context; val launch = host.launchId; val generation = host.nativeGeneration
        val controls = host.controlGeneration; val input = host.localMutationSequence; val epoch = attempt.sourceEpoch
        fun current() = active === attempt && attempt.context === execution && attempt.sourceEpoch == epoch &&
            host.context === execution && host.player === player && host.launchId == launch && host.nativeGeneration == generation &&
            host.controlGeneration == controls && host.localMutationSequence == input && !host.remoteControlSelected &&
            host.state.value is PlaybackPlayerState.Ready && player.playbackState == androidx.media3.common.Player.STATE_READY &&
            !player.playWhenReady && player.playerError == null && host.activeRoute?.let(host.definiteAuthorityLoss) == null
        return RetainedResume(source, execution, player, ::current, epoch).takeIf { current() }
    }

    fun sameRetainedItem(old: ChannelPlaybackContext, next: ChannelPlaybackContext): Boolean {
        if (old.binding != next.binding || next.modeRevision <= old.modeRevision || next.sessionRevision <= old.sessionRevision) return false
        fun same(a: FinitePlaybackTicket, b: FinitePlaybackTicket) = a.channel_id == b.channel_id && a.session_id == b.session_id &&
            a.occurrence_id == b.occurrence_id && a.media_id == b.media_id && a.lease_epoch == b.lease_epoch &&
            b.server_generation > a.server_generation && b.directive_id != a.directive_id
        return when {
            old is ChannelPlaybackContext.Finite && next is ChannelPlaybackContext.Finite -> same(old.ticket, next.ticket)
            old is ChannelPlaybackContext.Personal && next is ChannelPlaybackContext.Personal ->
                same(old.ticket.ticket, next.ticket.ticket) && old.ticket.viewing_binding == next.ticket.viewing_binding
            else -> false
        }
    }

    fun adoptRetainedResume(capture: RetainedResume, next: ChannelPlaybackContext): Boolean {
        val attempt = active ?: return false
        if (!capture.current() || !sameRetainedItem(capture.source, next) || !port.isCurrent(next)) return false
        val execution = ChannelExecutionContext(next)
        return host.adoptRetainedChannelSource(capture.execution, execution, capture.player, capture.current) {
            attempt.context = execution
            attempt.sourceEpoch++
            attempt.continuationCurrent = { true }
            attempt.steeringConsumed = false
            attempt.serviceCheckpoint = null
        }
    }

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
