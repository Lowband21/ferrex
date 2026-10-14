@file:androidx.annotation.OptIn(androidx.media3.common.util.UnstableApi::class)
package com.ferrex.android.core.playback.receiver

import androidx.media3.common.C
import androidx.media3.common.Player
import androidx.media3.exoplayer.ExoPlayer
import com.ferrex.android.core.playback.PlaybackSessionHost
import com.ferrex.android.core.playback.PlaybackRouteContract
import com.ferrex.android.core.playback.ChannelRuntimeControllerBinding
import com.ferrex.android.core.channels.ChannelResult
import com.ferrex.android.core.playback.ordinary.OrdinaryPlaybackOwner
import com.ferrex.android.core.playback.ordinary.OrdinaryStartResult
import com.ferrex.android.core.companion.wire.*
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.NonCancellable
import kotlinx.coroutines.flow.combine
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.withContext

/** Existing service engine only. A setter/seek submission never serves as its completion witness. */
internal class Media3ReceiverNativePort(
    private val host: PlaybackSessionHost,
    private val snapshots: ReceiverNativeSnapshotOwner,
    private val ordinary: OrdinaryPlaybackOwner? = null,
    private val channels: ChannelRuntimeControllerBinding? = null,
    private val resolvePreparedRoute: (MediaId) -> PlaybackRouteContract? = { null },
) : ReceiverNativePort {
    private data class Pending(val player: ExoPlayer, val queue: Media3NativeQueue)
    private val pending = mutableListOf<Pending>()
    private var brokenQueue = false
    override fun snapshot() = snapshots.snapshot()
    fun publicationSnapshot() = snapshots.publicSnapshot()
    override fun localMutationSequence() = host.localMutationSequence
    override fun endedSourceCurrent(source: ReceiverSnapshot): Boolean = host.nativeGeneration == source.fence.localGeneration &&
        host.context?.toReceiverWireContext() == source.context && host.player?.playbackState == Player.STATE_ENDED

    /** EOF broker's actual final source sample; no normal EOF submission, load or completion delegation. */
    override suspend fun captureEndedSource(expected: ExpectedPlayback): ReceiverSnapshot? = withContext(Dispatchers.Main.immediate + NonCancellable) {
        val current = snapshot() ?: return@withContext null
        if (current.fence != expected.fence || current.context != expected.context || current.sequence < expected.snapshotSequence) return@withContext null
        val player = host.player as? ExoPlayer ?: return@withContext null
        val context = host.context ?: return@withContext null
        val token = host.beginEndedObservation(host.launchId, context) ?: return@withContext null
        try {
            val queue = try { Media3NativeQueue.after(player) } catch (_: Exception) { brokenQueue = true; return@withContext null }
            pending += Pending(player, queue)
            queue.join()
            snapshots.completed(player, expected)?.takeIf { it.state == RuntimeState.Ended && it.position != null && it.sequence > expected.snapshotSequence }
        } finally { host.endNativeObservation(token) }
    }

    /** Explicit status sampling after a real native queue event; useful before advertising Seek. */
    suspend fun refreshPosition(): ReceiverSnapshot? = withContext(Dispatchers.Main.immediate + NonCancellable) {
        val expected = snapshot()?.expected() ?: return@withContext null
        val player = host.player as? ExoPlayer ?: return@withContext null
        val context = host.context ?: return@withContext null
        val token = host.beginNativeObservation(host.launchId, context) ?: return@withContext null
        try {
            val barrier = try { Media3NativeQueue.after(player) } catch (_: Exception) { brokenQueue = true; return@withContext null }
            pending += Pending(player, barrier)
            barrier.join()
            snapshots.completed(player, expected)
        } finally { host.endNativeObservation(token) }
    }

    /** Delivery owner calls before Authorize, never after receiving a permit or from factual recovery. */
    suspend fun allocateIdleAuthorization(delivery: CommandDelivery, authorityCurrent: () -> Boolean): ReceiverSnapshot? {
        val action = delivery.receipt.action as? Action.PlaySelected ?: return null
        if (action.placement != Placement.Now || delivery.receipt.expected.context != null ||
            (if (action.target is StartTarget.OrdinaryMedia) ordinary == null else channels == null)) return null
        val before = snapshot() ?: return null
        if (ActionKind.PlaySelected !in before.capabilities.actions || action.target.contextKind() !in before.capabilities.contexts) return null
        if (before.context != null || before.state != RuntimeState.Idle || before.fence != delivery.receipt.expected.fence ||
            before.sequence < delivery.receipt.expected.snapshotSequence) return null
        snapshots.withholdAllocation()
        val generation = host.allocateIdleReceiverRuntime(before.fence.localGeneration) {
            authorityCurrent() && snapshot()?.fence == before.fence && host.context == null
        } ?: return null
        return snapshots.captureAllocation()?.takeIf { it.fence.localGeneration == generation && it.sequence > before.sequence && it.context == null }
    }

    /** After a positive original-executor drain, preserve its source packet and allocate privately for the coupled POST. */
    suspend fun allocateOrdinaryReplacement(closed: ReceiverExecutorDrain, sourceExecutionId: WireUuid, authorityCurrent: () -> Boolean): ReceiverSnapshot? {
        val record = closed.records.find { it.executionId == sourceExecutionId } ?: return null
        val closure = record.sourceClosureJson?.let { connectedJson.decodeFromString<ReceiverOrdinarySourceClosure>(it) } ?: return null
        if (closed.scope.endpoint != snapshots.scope.endpoint || closed.scope.incarnation != snapshots.scope.incarnation ||
            closed.scope.controlEpoch != snapshots.scope.controlEpoch || snapshots.scope.predecessorClosureWitness != closed.witnessId ||
            record.scope != closed.scope || closed.dispatchBarrier != closed.drainedThrough ||
            host.context?.toReceiverWireContext() != closure.source_snapshot.context || !authorityCurrent()) return null
        val before = snapshot() ?: snapshots.captureAllocation() ?: return null
        if (before.fence != closure.source_snapshot.fence || before.context != closure.source_snapshot.context ||
            before.state !in setOf(RuntimeState.Paused, RuntimeState.Ended)) return null
        snapshots.withholdAllocation()
        host.finish(authorized = false) // Coupled server phase alone owns the original Stop, never a synthetic flush.
        val generation = host.allocateIdleReceiverRuntime(host.nativeGeneration, authorityCurrent) ?: return null
        return snapshots.captureAllocation()?.takeIf { it.context == null && it.position == null && it.fence.localGeneration == generation &&
            it.fence.localGeneration > closure.source_snapshot.fence.localGeneration && it.sequence > closure.source_snapshot.sequence }
    }

    /** First AwaitRuntime only; same source's actual closed engine, private newer empty generation. */
    suspend fun allocateQueueBoundary(decision: ReceiverQueueBoundaryDecision, authorityCurrent: () -> Boolean): ReceiverSnapshot? {
        val source = decision.source
        val closed = source.closed
        if (closed.scope.endpoint != snapshots.scope.endpoint || closed.scope.incarnation != snapshots.scope.incarnation ||
            closed.scope.controlEpoch != snapshots.scope.controlEpoch || snapshots.scope.predecessorClosureWitness != closed.witnessId ||
            closed.dispatchBarrier != closed.drainedThrough || host.context?.toReceiverWireContext() != source.snapshot.context ||
            host.nativeGeneration != source.snapshot.fence.localGeneration || host.localMutationSequence != source.localMutationSequence ||
            !decision.claimAllocation(authorityCurrent)) return null
        val before = snapshot() ?: return null
        if (before.fence != source.snapshot.fence || before.context != source.snapshot.context || before.state != RuntimeState.Ended) return null
        snapshots.withholdAllocation()
        host.finish(authorized = false)
        val generation = host.allocateIdleReceiverRuntime(host.nativeGeneration, authorityCurrent) ?: return null
        return snapshots.captureAllocation()?.takeIf { it.context == null && it.position == null && it.fence.localGeneration == generation &&
            it.fence.localGeneration > source.snapshot.fence.localGeneration && it.sequence > source.snapshot.sequence }
            ?.also { decision.allocatedGeneration = it.fence.localGeneration }
    }

    override fun dispatchAuthorized(envelope: ReceiverAuthorizedPermit, beforeEffectCurrent: () -> Boolean): ReceiverNativeTask {
        if (envelope.permit.prepared == null) {
            if (envelope.permit.action is Action.PlaySelected && envelope.permit.expected.context is PlaybackContext.Ordinary)
                return quiesceOrdinarySource(envelope, beforeEffectCurrent)
            return dispatch(envelope.permit)
        }
        val prepared = envelope.permit.prepared ?: return completedUnknown()
        if (runCatching { prepared.validateIssued() }.isFailure ||
            !prepared.matchesSelected(envelope.permit.action as? Action.PlaySelected ?: return completedUnknown())) return completedUnknown()
        return dispatchPrepared(envelope.scope, prepared, envelope.permit.expected, envelope.permit.executionId, beforeEffectCurrent) { route ->
            val issued = (ordinary!!.acceptFreshPrepared(envelope, route) as? OrdinaryStartResult.Issued)?.playback
            issued != null && ordinary.launchAllocated(issued, envelope.permit.expected.fence.localGeneration, beforeEffectCurrent)
        }
    }
    override fun dispatchBoundary(envelope: ReceiverAuthorizedBoundary, beforeEffectCurrent: () -> Boolean): ReceiverNativeTask =
        dispatchPrepared(envelope.scope, envelope.permit.prepared, envelope.permit.expected, envelope.permit.executionId, beforeEffectCurrent) { route ->
            val issued = (ordinary!!.acceptFreshBoundaryPrepared(envelope, route) as? OrdinaryStartResult.Issued)?.playback
            issued != null && ordinary.launchAllocated(issued, envelope.permit.expected.fence.localGeneration, beforeEffectCurrent)
        }
    private fun dispatchPrepared(scope: ReceiverExecutionScope, prepared: PreparedPlayback, expected: ExpectedPlayback, executionId: WireUuid,
        beforeEffectCurrent: () -> Boolean, launchOrdinary: suspend (PlaybackRouteContract) -> Boolean): ReceiverNativeTask {
        if (if (prepared is PreparedPlayback.Ordinary) ordinary == null else channels == null) return completedUnknown()
        val player = host.player as? ExoPlayer ?: return completedUnknown()
        val route = if (prepared is PreparedPlayback.Ordinary) resolvePreparedRoute(prepared.binding.mediaId) ?: return completedUnknown() else null
        if (!beforeEffectCurrent() || host.nativeGeneration != expected.fence.localGeneration ||
            !snapshots.beginPreparedStart(expected)) return completedUnknown()
        val initial = try { Media3NativeQueue.after(player) } catch (failure: Exception) { brokenQueue = true; throw failure }
        pending += Pending(player, initial)
        return object : ReceiverNativeTask {
            override suspend fun join(): ReceiverObservedPacket? = withContext(NonCancellable + Dispatchers.Main.immediate) {
                initial.join()
                if (!beforeEffectCurrent()) return@withContext null
                val launched = when (prepared) {
                    is PreparedPlayback.Ordinary -> {
                        launchOrdinary(route!!)
                    }
                    is PreparedPlayback.FiniteChannel, is PreparedPlayback.PersonalChannel -> {
                        val issued = (channels!!.admitReceiverPrepared(prepared, scope.endpoint, beforeEffectCurrent) as? ChannelResult.Success)?.value ?: return@withContext null
                        channels.launchReceiverPrepared(issued, expected.fence.localGeneration, beforeEffectCurrent)
                    }
                }
                if (!launched) return@withContext null
                // Real native readiness/error/replacement, rather than controller Ready or requested offset.
                combine(host.engine, host.state) { _, state -> state }.first { state ->
                    host.player !== player || state is com.ferrex.android.core.playback.PlaybackPlayerState.Error ||
                        state is com.ferrex.android.core.playback.PlaybackPlayerState.Idle || player.playerError != null ||
                        player.playbackState in setOf(Player.STATE_READY, Player.STATE_ENDED)
                }
                if (host.player !== player || player.playbackState != Player.STATE_READY) return@withContext null
                val context = host.context ?: return@withContext null
                val token = host.beginNativeObservation(host.launchId, context) ?: return@withContext null
                try {
                    val queue = try { Media3NativeQueue.after(player) } catch (failure: Exception) { brokenQueue = true; throw failure }
                    pending += Pending(player, queue)
                    queue.join()
                    val wire = prepared.issuedContext()
                    val actual = snapshots.completedPreparedStart(player, expected, wire) ?: return@withContext null
                    ReceiverObservedPacket(executionId, effect = ObservedEffect.Started(wire, actual.position), snapshot = actual)
                } finally { host.endNativeObservation(token) }
            }
        }
    }

    private fun quiesceOrdinarySource(envelope: ReceiverAuthorizedPermit, beforeEffectCurrent: () -> Boolean): ReceiverNativeTask {
        val owner = ordinary ?: return completedUnknown()
        val permit = envelope.permit
        val action = permit.action as? Action.PlaySelected ?: return completedUnknown()
        val player = host.player as? ExoPlayer ?: return completedUnknown()
        val context = host.context ?: return completedUnknown()
        if (action.placement != Placement.Now || action.target !is StartTarget.OrdinaryMedia || !beforeEffectCurrent() ||
            snapshot()?.fence != permit.expected.fence || host.context?.toReceiverWireContext() != permit.expected.context ||
            !host.quiesceForTransfer(host.launchId, context)) return completedUnknown()
        val queue = try { Media3NativeQueue.after(player) } catch (failure: Exception) { brokenQueue = true; throw failure }
        pending += Pending(player, queue)
        return object : ReceiverNativeTask {
            private var closure: ReceiverOrdinarySourceClosure? = null
            override suspend fun join(): ReceiverObservedPacket? = withContext(NonCancellable + Dispatchers.Main.immediate) {
                queue.join()
                val actual = snapshots.completed(player, permit.expected) ?: return@withContext null
                if (actual.state !in setOf(RuntimeState.Paused, RuntimeState.Ended)) return@withContext null
                val stopped = owner.captureReplacementStop(permit.executionId, actual) ?: return@withContext null
                closure = ReceiverOrdinarySourceClosure(permit.executionId, actual, stopped)
                null // Source quiescence is not target Started/whole-operation Observed.
            }
            override fun sourceClosure() = closure
        }
    }

    /** Correlated current-scope fact opens publication only for this journal's already observed native packet. */
    fun confirmStarted(record: ReceiverExecutionRecord, receipt: CommandReceipt): Boolean {
        if (record.scope != snapshots.scope || record.authorizationKind == ReceiverAuthorizationKind.QueueBoundary || record.observedPacketJson == null) return false
        val permit = connectedJson.decodeFromString<ExecutionPermit>(record.permitJson)
        val packet = connectedJson.decodeFromString<ReceiverObservedPacket>(record.observedPacketJson)
        if (receipt.operationId != record.operationId || receipt.executionId != record.executionId ||
            record.originalExpected == null || receipt.expected != record.originalExpected || receipt.action != permit.action || packet.execution_id != record.executionId ||
            packet.effect !is ObservedEffect.Started) return false
        return snapshots.confirmStarted(packet, receipt)
    }
    fun confirmBoundaryStarted(record: ReceiverExecutionRecord, receipt: QueueBoundaryReceipt): Boolean {
        if (record.scope != snapshots.scope || record.authorizationKind != ReceiverAuthorizationKind.QueueBoundary || record.observedPacketJson == null ||
            record.boundaryFacts?.receipt != receipt || receipt.operationId != record.operationId || receipt.executionId != record.executionId ||
            receipt.expected != record.originalExpected) return false
        val packet = connectedJson.decodeFromString<ReceiverObservedPacket>(record.observedPacketJson)
        if (packet.execution_id != record.executionId || packet.effect !is ObservedEffect.Started) return false
        return snapshots.confirmBoundaryStarted(packet, receipt)
    }

    override fun dispatch(permit: ExecutionPermit): ReceiverNativeTask {
        val context = host.context
        val player = host.player as? ExoPlayer
        val current = snapshot()
        if (context == null || player == null || current == null || current.fence != permit.expected.fence ||
            current.context != permit.expected.context || !host.acceptsExecution(host.launchId, context) ||
            permit.action.actionKind() !in current.capabilities.actions || permit.prepared != null) return completedUnknown()
        val action = permit.action
        val track = when (action) {
            is Action.SelectAudio -> snapshots.address(action.trackId)?.takeIf { it.type == C.TRACK_TYPE_AUDIO } ?: return completedUnknown()
            is Action.SelectSubtitle -> action.trackId?.let { snapshots.address(it)?.takeIf { it.type == C.TRACK_TYPE_TEXT } ?: return completedUnknown() }
            else -> null
        }
        // No transport hops between this exact native ownership check and the setter.
        if (host.nativeGeneration != permit.expected.fence.localGeneration || host.player !== player ||
            !host.acceptsExecution(host.launchId, context)) return completedUnknown()
        if (action is Action.Seek && (action.positionMs < 0 || (player.duration > 0 && player.duration != C.TIME_UNSET && action.positionMs > player.duration))) return completedUnknown()
        if (action is Action.SetVolume && action.level !in 0..1000) return completedUnknown()
        if (action !is Action.Seek && action !is Action.SetVolume && action !is Action.SetMuted &&
            action !is Action.SelectAudio && action !is Action.SelectSubtitle && action != Action.Play && action != Action.Pause) return completedUnknown()
        val token = host.beginNativeObservation(host.launchId, context) ?: return completedUnknown()
        var failed = false
        try {
            when (action) {
                Action.Play -> player.playWhenReady = true
                Action.Pause -> player.playWhenReady = false
                is Action.Seek -> {
                    player.seekTo(action.positionMs)
                }
                is Action.SetVolume -> host.setVolume(action.level / 1000f)
                is Action.SetMuted -> host.setMuted(action.muted)
                is Action.SelectAudio, is Action.SelectSubtitle -> {
                    val type = if (action is Action.SelectAudio) C.TRACK_TYPE_AUDIO else C.TRACK_TYPE_TEXT
                    player.trackSelectionParameters = player.trackSelectionParameters.buildUpon()
                        .clearOverridesOfType(type).setTrackTypeDisabled(type, track == null)
                        .apply { if (track != null) addOverride(track.override) }.build()
                }
                else -> error("Unsupported receiver setter")
            }
        } catch (_: Exception) { failed = true }
        // Retain a barrier even if a setter partially dispatched then threw. Never claim before-effect.
        val queue = try { Media3NativeQueue.after(player) } catch (failure: Exception) {
            brokenQueue = true
            host.endNativeObservation(token)
            throw failure
        }
        pending += Pending(player, queue)
        return object : ReceiverNativeTask {
            override suspend fun join(): ReceiverObservedPacket? = withContext(NonCancellable + Dispatchers.Main.immediate) {
                try {
                    queue.join()
                    val actual = snapshots.completed(player, permit.expected) ?: return@withContext null
                    if (failed) return@withContext null
                    val effect = when (action) {
                        Action.Play -> ObservedEffect.PlaybackState(true).takeIf { actual.state == RuntimeState.Playing }
                        Action.Pause -> ObservedEffect.PlaybackState(false).takeIf { actual.state == RuntimeState.Paused }
                        is Action.Seek -> actual.position?.let(ObservedEffect::Seek)
                        is Action.SetVolume -> actual.volume?.let(ObservedEffect::Volume)
                        is Action.SetMuted -> actual.volume?.let(ObservedEffect::Volume)
                        is Action.SelectAudio -> actual.selectedAudio?.let(ObservedEffect::Audio)
                        is Action.SelectSubtitle -> ObservedEffect.Subtitle(actual.selectedSubtitle)
                        else -> null
                    } ?: return@withContext null
                    ReceiverObservedPacket(permit.executionId, effect = effect, snapshot = actual)
                } finally { host.endNativeObservation(token) }
            }
        }
    }
    private fun completedUnknown() = object : ReceiverNativeTask { override suspend fun join(): ReceiverObservedPacket? = null }

    override suspend fun joinDispatchBarrier() = withContext(NonCancellable) {
        check(!brokenQueue) { "A partial Media3 dispatch has no positively joined queue handle" }
        // Each original queue handle must complete; releasing/cancelling the player isn't an attestation.
        pending.toList().forEach { it.queue.join() }
        val players = pending.map { it.player }.distinct()
        players.forEach { player ->
            val final = withContext(Dispatchers.Main.immediate) { Media3NativeQueue.after(player) }
            final.join()
        }
        pending.clear()
    }
}
