@file:androidx.annotation.OptIn(androidx.media3.common.util.UnstableApi::class)
package com.ferrex.android.core.playback.receiver

import androidx.media3.common.C
import androidx.media3.common.Player
import androidx.media3.exoplayer.ExoPlayer
import com.ferrex.android.core.playback.PlaybackSessionHost
import com.ferrex.android.core.playback.PlaybackControl
import com.ferrex.android.core.playback.PlaybackRouteContract
import com.ferrex.android.core.playback.ChannelRuntimeControllerBinding
import com.ferrex.android.core.channels.ChannelResult
import com.ferrex.android.core.playback.ordinary.OrdinaryPlaybackOwner
import com.ferrex.android.core.playback.ordinary.OrdinaryStartResult
import com.ferrex.android.core.companion.wire.*
import com.ferrex.android.core.companion.controllerAuthorityRetired
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.NonCancellable
import kotlinx.coroutines.flow.combine
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.withContext
import kotlinx.coroutines.withTimeoutOrNull
import kotlinx.serialization.json.buildJsonObject
import kotlinx.serialization.json.put

/** Existing service engine only. A setter/seek submission never serves as its completion witness. */
internal class Media3ReceiverNativePort(
    private val host: PlaybackSessionHost,
    private val snapshots: ReceiverNativeSnapshotOwner,
    private val ordinary: OrdinaryPlaybackOwner? = null,
    private val channels: ChannelRuntimeControllerBinding? = null,
    private val prepareOrdinaryTarget: suspend (MediaId) -> Boolean = { true },
    private val resolvePreparedRoute: (MediaId) -> PlaybackRouteContract? = { null },
) : ReceiverNativePort {
    private data class Pending(val player: ExoPlayer, val queue: Media3NativeQueue)
    private val pending = mutableListOf<Pending>()
    private var brokenQueue = false
    private val boundaryMetadata = linkedMapOf<WireUuid, String>()
    override fun snapshot() = snapshots.snapshot()
    fun publicationSnapshot() = snapshots.publicSnapshot()
    override fun localMutationSequence() = host.localMutationSequence
    override fun endedSourceCurrent(source: ReceiverSnapshot): Boolean = host.nativeGeneration == source.fence.localGeneration &&
        host.context?.toReceiverWireContext() == source.context && host.player?.playbackState == Player.STATE_ENDED

    /** EOF broker's actual final source sample; no normal EOF submission, load or completion delegation. */
    override suspend fun captureEndedSource(expected: ExpectedPlayback): ReceiverSnapshot? = withContext(Dispatchers.Main.immediate + NonCancellable) {
        val current = snapshot() ?: return@withContext null
        if (current.fence != expected.fence || current.context != expected.context || !current.reachesExpectedCursor(expected.snapshotSequence)) return@withContext null
        val player = host.player as? ExoPlayer ?: return@withContext null
        val context = host.context ?: return@withContext null
        val token = host.beginEndedObservation(host.launchId, context) ?: return@withContext null
        try {
            val queue = try { Media3NativeQueue.after(player) } catch (_: Exception) { brokenQueue = true; return@withContext null }
            pending += Pending(player, queue)
            queue.join()
            snapshots.completed(player, expected)?.takeIf { it.state == RuntimeState.Ended && it.position != null && it.advancesExpectedCursor(expected.snapshotSequence) }
        } finally { host.endNativeObservation(token) }
    }

    /** Passive sampling joins the native queue without reserving control authority.
     * Source identity is checked again after the barrier; actual source quiescence
     * and Started confirmation keep their own exclusive observation boundaries. */
    suspend fun refreshPosition(): ReceiverSnapshot? = withContext(Dispatchers.Main.immediate + NonCancellable) {
        val expected = snapshot()?.expected() ?: return@withContext null
        val player = host.player as? ExoPlayer ?: return@withContext null
        val barrier = try { Media3NativeQueue.after(player) } catch (_: Exception) { brokenQueue = true; return@withContext null }
        pending += Pending(player, barrier)
        barrier.join()
        snapshots.completed(player, expected)
    }

    /** Delivery owner calls before Authorize, never after receiving a permit or from factual recovery. */
    suspend fun allocateIdleAuthorization(delivery: CommandDelivery, authorityCurrent: () -> Boolean): ReceiverSnapshot? {
        val action = delivery.receipt.action as? Action.PlaySelected ?: return null
        if (action.placement != Placement.Now || delivery.receipt.expected.context != null ||
            (if (action.target is StartTarget.OrdinaryMedia) ordinary == null else channels == null)) return null
        val before = snapshot() ?: return null
        if (ActionKind.PlaySelected !in before.capabilities.actions || action.target.contextKind() !in before.capabilities.contexts) return null
        if (before.context != null || before.state != RuntimeState.Idle || before.fence != delivery.receipt.expected.fence ||
            !before.reachesExpectedCursor(delivery.receipt.expected.snapshotSequence)) return null
        snapshots.withholdAllocation()
        val generation = host.allocateIdleReceiverRuntime(before.fence.localGeneration) {
            authorityCurrent() && snapshot()?.fence == before.fence && host.context == null
        } ?: return null
        return snapshots.captureAllocation()?.takeIf { it.fence.localGeneration == generation && it.sequence > before.sequence && it.context == null }
    }
    suspend fun allocateTransferDestination(delivery: TransferDelivery, authorityCurrent: () -> Boolean): ReceiverSnapshot? {
        val before = snapshot() ?: return null
        if (runCatching { delivery.validateFor(before.fence, destination = true) }.isFailure) return null
        val expected = delivery.request.destination.expected
        val source = delivery.request.source.expected.context ?: return null
        if (before.fence != expected.fence || !before.reachesExpectedCursor(expected.snapshotSequence) || before.context != null || before.state != RuntimeState.Idle ||
            ActionKind.Transfer !in before.capabilities.actions || source.contextKind() !in before.capabilities.contexts ||
            (if (source is PlaybackContext.Ordinary) ordinary == null else channels == null)) return null
        snapshots.withholdAllocation()
        val generation = host.allocateIdleReceiverRuntime(before.fence.localGeneration) {
            authorityCurrent() && snapshot()?.fence == before.fence && host.context == null
        } ?: return null
        return snapshots.captureAllocation()?.takeIf { it.fence.localGeneration == generation && it.sequence > before.sequence && it.context == null && it.position == null }
    }

    suspend fun allocateTransferReturn(closed: ReceiverTransferClosedSource, current: () -> Boolean): ReceiverSnapshot? {
        val source = closed.source.snapshot
        if (snapshots.scope.predecessorClosureWitness != closed.closed.witnessId || closed.closed.scope.endpoint != snapshots.scope.endpoint || !current()) return null
        if (host.context != null) {
            val context = host.context ?: return null
            if (host.nativeGeneration != source.fence.localGeneration || !transferContextCompatible(source.context, context.toReceiverWireContext()) ||
                !host.retireTransferred(host.launchId, context)) return null
        }
        val before = snapshots.captureAllocation()?.takeIf { it.context == null && it.state == RuntimeState.Idle && it.fence.localGeneration > source.fence.localGeneration } ?: return null
        snapshots.withholdAllocation()
        val generation = host.allocateIdleReceiverRuntime(before.fence.localGeneration, current) ?: return null
        return snapshots.captureAllocation()?.takeIf { it.context == null && it.fence.localGeneration == generation }
    }
    suspend fun confirmReturnOwnership(closed: ReceiverTransferClosedSource, receipt: TransferReceipt): Boolean =
        closed.source.snapshot.context !is PlaybackContext.Ordinary || ordinary?.confirmReturnedTransferOwnership(
            requireNotNull(closed.record.transferRequest).delivery().request, receipt, closed.source) == true
    fun confirmSourceReturned(record: ReceiverExecutionRecord, receipt: TransferReceipt): Boolean {
        if (record.scope != snapshots.scope || record.authorizationKind != ReceiverAuthorizationKind.TransferReturn || record.observedPacketJson == null ||
            record.transferFacts != receipt || record.executionId != receipt.reliable?.compensation?.executionId) return false
        return snapshots.confirmSourceReturned(connectedJson.decodeFromString(record.observedPacketJson), receipt)
    }

    fun releasePreparedDestination(closed: ReceiverClosedTransferDestination): Boolean {
        val source = closed.preparation.closure ?: return false
        val context = host.context ?: return false
        if (closed.closed.scope != snapshots.scope || closed.preparation.scope != snapshots.scope ||
            host.nativeGeneration != source.snapshot.fence.localGeneration || host.localMutationSequence != closed.preparation.localMutationSequence ||
            !transferContextCompatible(source.snapshot.context, context.toReceiverWireContext())) return false
        return host.retireTransferred(host.launchId, context)
    }
    suspend fun allocateClosedDestination(closed: ReceiverClosedTransferDestination, current: () -> Boolean): ReceiverSnapshot? {
        val source = closed.preparation.closure ?: return null
        val before = snapshot() ?: return null
        if (snapshots.scope.predecessorClosureWitness != closed.closed.witnessId || closed.closed.scope.endpoint != snapshots.scope.endpoint ||
            before.context != null || before.state != RuntimeState.Idle || before.fence.localGeneration <= source.snapshot.fence.localGeneration ||
            before.sequence <= source.snapshot.sequence || !current()) return null
        snapshots.withholdAllocation()
        val generation = host.allocateIdleReceiverRuntime(before.fence.localGeneration, current) ?: return null
        return snapshots.captureAllocation()?.takeIf { it.fence.localGeneration == generation && it.context == null && it.state == RuntimeState.Idle }
    }
    suspend fun confirmParkedDestination(closed: ReceiverClosedTransferDestination, receipt: TransferReceipt): Boolean {
        val source = closed.preparation.closure ?: return false
        if (receipt.operationId != closed.preparation.operationId || receipt.reliable?.destinationReady != true) return false
        return source.snapshot.context !is PlaybackContext.Ordinary || ordinary?.confirmParkedTransfer(
            closed.preparation.delivery().request, receipt, source) == true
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
            if (envelope.authorizationKind == ReceiverAuthorizationKind.ChannelSource && envelope.permit.channelSourceQuiesce())
                return quiesceChannelSource(envelope, beforeEffectCurrent)
            if (envelope.permit.ordinarySourceQuiesce())
                return quiesceOrdinarySource(envelope, beforeEffectCurrent)
            return dispatch(envelope.permit)
        }
        val prepared = envelope.permit.prepared ?: return completedUnknown()
        if (runCatching { prepared.validateIssued() }.isFailure ||
            !prepared.matchesCommand(envelope.permit.action, envelope.authorizationKind, envelope.originalExpected, envelope.scope.endpoint)) return completedUnknown()
        return dispatchPrepared(envelope.scope, prepared, envelope.permit.expected, envelope.permit.executionId, beforeEffectCurrent,
            (envelope.authorizationKind == ReceiverAuthorizationKind.ChannelReplacement ||
                envelope.authorizationKind == ReceiverAuthorizationKind.OrdinaryReplacement && envelope.permit.action.channelStartContext() != null) &&
                boundaryMetadata.remove(envelope.permit.executionId) == envelope.originalJson) { route ->
            val issued = (ordinary!!.acceptFreshPrepared(envelope, route) as? OrdinaryStartResult.Issued)?.playback
            issued != null && ordinary.launchAllocated(issued, envelope.permit.expected.fence.localGeneration, beforeEffectCurrent)
        }
    }
    private fun quiesceChannelSource(envelope: ReceiverAuthorizedPermit, beforeEffectCurrent: () -> Boolean): ReceiverNativeTask {
        val permit = envelope.permit
        val player = host.player as? ExoPlayer ?: return completedUnknown()
        val context = host.context ?: return completedUnknown()
        if (channels?.receiverCheckpointAvailable(permit.expected.context) != true || !beforeEffectCurrent() ||
            snapshot()?.fence != permit.expected.fence || context.toReceiverWireContext() != permit.expected.context ||
            !host.quiesceForTransfer(host.launchId, context)) return completedUnknown()
        val queue = try { Media3NativeQueue.after(player) } catch (failure: Exception) { brokenQueue = true; throw failure }
        pending += Pending(player, queue)
        return object : ReceiverNativeTask {
            private var source: ReceiverChannelSourceClosure? = null
            private var joinedSample: ReceiverSnapshot? = null
            override suspend fun join(): ReceiverObservedPacket? = withContext(NonCancellable + Dispatchers.Main.immediate) {
                queue.join()
                val actual = snapshots.completed(player, permit.expected)?.takeIf { it.state == RuntimeState.Paused } ?: return@withContext null
                joinedSample = actual
                capture(actual)
                null // Source suspension alone cannot be target Started or whole-command Observed.
            }
            private suspend fun capture(actual: ReceiverSnapshot): ReceiverChannelSourceClosure? {
                val checkpoint = channels?.captureReceiverCheckpoint(permit.operationId, permit.executionId, actual,
                    if (permit.action.channelManualNextContext(permit.expected.context) != null) ReceiverChannelCheckpointPurpose.ManualNext
                    else ReceiverChannelCheckpointPurpose.SelectedNow) ?: return null
                return ReceiverChannelSourceClosure(permit.executionId, actual, checkpoint).also { source = it }
            }
            override suspend fun repairChannelSourceCapture(current: () -> Boolean): ReceiverChannelSourceClosure? =
                withContext(NonCancellable + Dispatchers.Main.immediate) {
                    val actual = joinedSample ?: return@withContext null
                    if (!current() || host.player !== player || host.context !== context ||
                        host.nativeGeneration != actual.fence.localGeneration || player.isPlaying || player.playWhenReady ||
                        player.playbackState != Player.STATE_READY || context.toReceiverWireContext() != actual.context) return@withContext null
                    // The original positive queue join/sample already happened. Only SDK force/capture is retried.
                    capture(actual)?.takeIf { current() }
                }
            override fun channelSourceClosure() = source
        }
    }
    suspend fun confirmChannelSourceSuspended(record: ReceiverExecutionRecord, receipt: CommandReceipt): Boolean =
        record.scope == snapshots.scope && record.channelSourceFact == receipt && channels?.confirmReceiverCheckpointSuspended(record, receipt) == true

    suspend fun allocateChannelReplacement(source: ReceiverClosedChannelSource, authorityCurrent: () -> Boolean): ReceiverSnapshot? {
        val closed = source.closed; val actual = source.source.sourceSnapshot
        if (closed.scope.endpoint != snapshots.scope.endpoint || closed.scope.incarnation != snapshots.scope.incarnation ||
            closed.scope.controlEpoch != snapshots.scope.controlEpoch || snapshots.scope.predecessorClosureWitness != closed.witnessId ||
            host.nativeGeneration != actual.fence.localGeneration || host.context?.toReceiverWireContext() != actual.context ||
            host.player?.playbackState != Player.STATE_READY || host.player?.let { it.isPlaying || it.playWhenReady } != false || !authorityCurrent()) return null
        val before = snapshot() ?: return null
        if (before.fence != actual.fence || before.context != actual.context || before.state != RuntimeState.Paused) return null
        snapshots.withholdAllocation()
        host.finish(authorized = false) // Preserve the held original Checkpoint; no normal Exit/EOF is synthesized.
        val generation = host.allocateIdleReceiverRuntime(host.nativeGeneration, authorityCurrent) ?: return null
        return snapshots.captureAllocation()?.takeIf { it.context == null && it.position == null && it.fence.localGeneration == generation &&
            it.fence.localGeneration > actual.fence.localGeneration && it.sequence > actual.sequence }
    }
    suspend fun prepareBoundaryMetadata(permit: QueueBoundaryPermit, permitJson: String, captured: ReceiverAuthorizationSnapshot,
        beforeEffectCurrent: () -> Boolean): Boolean = withContext(NonCancellable + Dispatchers.Main.immediate) {
        if (!beforeEffectCurrent() || captured.localMutationSequence != host.localMutationSequence || permit.expected != captured.snapshot.expected() ||
            connectedJson.decodeFromString<QueueBoundaryPermit>(permitJson) != permit) return@withContext false
        prepareTargetMetadata(permit.prepared, permit.expected, permit.executionId, permitJson, captured, beforeEffectCurrent)
    }
    suspend fun prepareChannelReplacementMetadata(permit: ExecutionPermit, permitJson: String, captured: ReceiverAuthorizationSnapshot,
        beforeEffectCurrent: () -> Boolean): Boolean = withContext(NonCancellable + Dispatchers.Main.immediate) {
        if (connectedJson.decodeFromString<ExecutionPermit>(permitJson) != permit || permit.expected != captured.snapshot.expected() ||
            permit.prepared == null || !beforeEffectCurrent() || captured.localMutationSequence != host.localMutationSequence) return@withContext false
        prepareTargetMetadata(permit.prepared, permit.expected, permit.executionId, permitJson, captured, beforeEffectCurrent)
    }
    fun channelReplacementMetadataReady(executionId: WireUuid, permitJson: String): Boolean = boundaryMetadata[executionId] == permitJson
    private suspend fun prepareTargetMetadata(prepared: PreparedPlayback, expected: ExpectedPlayback, executionId: WireUuid,
        permitJson: String, captured: ReceiverAuthorizationSnapshot, beforeEffectCurrent: () -> Boolean): Boolean {
        val media = when (prepared) {
            is PreparedPlayback.Ordinary -> prepared.binding.mediaId
            is PreparedPlayback.FiniteChannel -> prepared.ticket.mediaId
            is PreparedPlayback.PersonalChannel -> prepared.ticket.mediaId
        }
        if (!prepareOrdinaryTarget(media) || !beforeEffectCurrent() || captured.localMutationSequence != host.localMutationSequence) return false
        val actual = snapshot() ?: return false
        if (actual.fence != expected.fence || actual.context != null || actual.state != RuntimeState.Idle || actual.sequence < captured.snapshot.sequence ||
            host.nativeGeneration != expected.fence.localGeneration || boundaryMetadata.size >= 256 && executionId !in boundaryMetadata) return false
        boundaryMetadata[executionId] = permitJson
        return true
    }
    override fun dispatchBoundary(envelope: ReceiverAuthorizedBoundary, beforeEffectCurrent: () -> Boolean): ReceiverNativeTask =
        dispatchPrepared(envelope.scope, envelope.permit.prepared, envelope.permit.expected, envelope.permit.executionId, beforeEffectCurrent,
            boundaryMetadata.remove(envelope.permit.executionId) == envelope.permitJson) { route ->
            val issued = (ordinary!!.acceptFreshBoundaryPrepared(envelope, route) as? OrdinaryStartResult.Issued)?.playback
            issued != null && ordinary.launchAllocated(issued, envelope.permit.expected.fence.localGeneration, beforeEffectCurrent)
        }
    override suspend fun quiesceTransferDestination(delivery: TransferDelivery, preparationId: WireUuid,
        beforeEffectCurrent: () -> Boolean): ReceiverTransferSourceClosure? = withContext(NonCancellable + Dispatchers.Main.immediate) {
        val expected = snapshot()?.expected() ?: return@withContext null
        val original = delivery.request.destination.expected
        val player = host.player as? ExoPlayer ?: return@withContext null
        val context = host.context ?: return@withContext null
        if (delivery.request.version != 2 || original.context == null || expected.fence != original.fence ||
            !transferContextCompatible(original.context, expected.context) ||
            !transferContextCompatible(expected.context, host.context?.toReceiverWireContext()) || !beforeEffectCurrent() ||
            !host.quiesceForTransfer(host.launchId, context)) return@withContext null
        val queue = try { Media3NativeQueue.after(player) } catch (_: Exception) { brokenQueue = true; return@withContext null }
        pending += Pending(player, queue); queue.join()
        val actual = snapshots.completed(player, expected)?.takeIf { it.state == RuntimeState.Paused && it.position != null } ?: return@withContext null
        val heartbeat = if (actual.context is PlaybackContext.Ordinary) {
            val packet = ordinary?.captureTransferHeartbeat(preparationId, actual) ?: return@withContext null
            buildJsonObject { put("kind", "ordinary"); put("request", connectedJson.encodeToJsonElement(
                com.ferrex.android.core.playback.ordinary.OrdinaryViewingObservationRequest.serializer(), packet)) }
        } else channels?.captureReceiverCheckpoint(delivery.request.operationId, preparationId, actual) ?: return@withContext null
        ReceiverTransferSourceClosure(preparationId, actual, heartbeat)
    }
    override fun dispatchTransferSource(envelope: ReceiverAuthorizedTransferSource, beforeEffectCurrent: () -> Boolean): ReceiverNativeTask {
        val permit = envelope.permit
        val player = host.player as? ExoPlayer ?: return completedUnknown()
        val context = host.context ?: return completedUnknown()
        val sourceOwner = when (permit.expected.context) {
            is PlaybackContext.Ordinary -> ordinary != null
            is PlaybackContext.FiniteChannel, is PlaybackContext.PersonalChannel -> channels?.receiverCheckpointAvailable(permit.expected.context) == true
            null -> false
        }
        if (!sourceOwner || !beforeEffectCurrent() ||
            snapshot()?.fence != permit.expected.fence || host.context?.toReceiverWireContext() != permit.expected.context ||
            !host.quiesceForTransfer(host.launchId, context)) return completedUnknown()
        val queue = try { Media3NativeQueue.after(player) } catch (failure: Exception) { brokenQueue = true; throw failure }
        pending += Pending(player, queue)
        return object : ReceiverNativeTask {
            private var closure: ReceiverTransferSourceClosure? = null
            override suspend fun join(): ReceiverObservedPacket? = withContext(NonCancellable + Dispatchers.Main.immediate) {
                queue.join()
                val actual = snapshots.completed(player, permit.expected)?.takeIf { it.state == RuntimeState.Paused } ?: return@withContext null
                val original = if (actual.context is PlaybackContext.Ordinary) {
                    val heartbeat = ordinary!!.captureTransferHeartbeat(permit.executionId, actual) ?: return@withContext null
                    buildJsonObject { put("kind", "ordinary"); put("request", connectedJson.encodeToJsonElement(
                        com.ferrex.android.core.playback.ordinary.OrdinaryViewingObservationRequest.serializer(), heartbeat)) }
                } else channels?.captureReceiverCheckpoint(permit.operationId, permit.executionId, actual) ?: return@withContext null
                closure = ReceiverTransferSourceClosure(permit.executionId, actual, original)
                ReceiverObservedPacket(permit.executionId, effect = ObservedEffect.PlaybackState(false), snapshot = actual)
            }
            override fun transferSourceClosure() = closure
        }
    }
    override fun dispatchTransferDestination(envelope: ReceiverAuthorizedTransferDestination, beforeEffectCurrent: () -> Boolean): ReceiverNativeTask {
        val desired = envelope.permit.reliable?.let { reliable ->
            com.ferrex.android.core.playback.PlaybackStartState(reliable.desiredState == RuntimeState.Playing,
                com.ferrex.android.core.playback.PlaybackTrackPreferences(reliable.trackPreferences.audioLanguage,
                    reliable.trackPreferences.subtitleLanguage, reliable.trackPreferences.subtitlesDisabled))
        }
        return dispatchPrepared(envelope.scope, envelope.permit.prepared, envelope.permit.expected, envelope.permit.executionId,
            beforeEffectCurrent, startState = desired) { route ->
            val issued = (ordinary!!.acceptFreshTransferPrepared(envelope, route) as? OrdinaryStartResult.Issued)?.playback
            issued != null && if (desired == null) ordinary.launchAllocated(issued, envelope.permit.expected.fence.localGeneration, beforeEffectCurrent)
                else ordinary.launchAllocatedTransfer(issued, envelope.permit.expected.fence.localGeneration, desired.copy(playing = false), beforeEffectCurrent)
        }
    }
    override fun dispatchTransferReturn(envelope: ReceiverAuthorizedTransferReturn, beforeEffectCurrent: () -> Boolean): ReceiverNativeTask {
        val facts = envelope.permit.reliable
        val desired = com.ferrex.android.core.playback.PlaybackStartState(facts.desiredState == RuntimeState.Playing,
            com.ferrex.android.core.playback.PlaybackTrackPreferences(facts.trackPreferences.audioLanguage,
                facts.trackPreferences.subtitleLanguage, facts.trackPreferences.subtitlesDisabled))
        return dispatchPrepared(envelope.scope, envelope.permit.prepared, envelope.permit.expected, envelope.permit.executionId,
            beforeEffectCurrent, startState = desired) { route ->
            val issued = (ordinary!!.acceptFreshTransferReturnPrepared(envelope, route) as? OrdinaryStartResult.Issued)?.playback
            issued != null && ordinary.launchAllocatedTransfer(issued, envelope.permit.expected.fence.localGeneration, desired.copy(playing = false), beforeEffectCurrent)
        }
    }
    private fun dispatchPrepared(scope: ReceiverExecutionScope, prepared: PreparedPlayback, expected: ExpectedPlayback, executionId: WireUuid,
        beforeEffectCurrent: () -> Boolean, metadataPrepared: Boolean = false,
        startState: com.ferrex.android.core.playback.PlaybackStartState? = null, launchOrdinary: suspend (PlaybackRouteContract) -> Boolean): ReceiverNativeTask {
        if (if (prepared is PreparedPlayback.Ordinary) ordinary == null else channels == null) return completedUnknown()
        val player = host.player as? ExoPlayer ?: return completedUnknown()
        if (!beforeEffectCurrent() || host.nativeGeneration != expected.fence.localGeneration ||
            !snapshots.beginPreparedStart(expected)) return completedUnknown()
        val initial = try { Media3NativeQueue.after(player) } catch (failure: Exception) { brokenQueue = true; throw failure }
        pending += Pending(player, initial)
        return object : ReceiverNativeTask {
            override suspend fun join(): ReceiverObservedPacket? = withContext(NonCancellable + Dispatchers.Main.immediate) {
                initial.join()
                if (!beforeEffectCurrent()) return@withContext null
                // Content preparation belongs to this already journaled original task. Drain joins it;
                // a late route lookup cannot discard the first permit or recreate execution from GET.
                val route = if (prepared is PreparedPlayback.Ordinary) {
                    if ((!metadataPrepared && withTimeoutOrNull(5_000) { prepareOrdinaryTarget(prepared.binding.mediaId) } != true) || !beforeEffectCurrent() || host.player !== player ||
                        host.nativeGeneration != expected.fence.localGeneration || host.context != null) return@withContext null
                    resolvePreparedRoute(prepared.binding.mediaId) ?: return@withContext null
                } else null
                val launched = when (prepared) {
                    is PreparedPlayback.Ordinary -> {
                        launchOrdinary(route!!)
                    }
                    is PreparedPlayback.FiniteChannel, is PreparedPlayback.PersonalChannel -> {
                        val media = when (prepared) {
                            is PreparedPlayback.FiniteChannel -> prepared.ticket.mediaId
                            is PreparedPlayback.PersonalChannel -> prepared.ticket.mediaId
                            else -> error("Channel preparation required")
                        }
                        if ((!metadataPrepared && withTimeoutOrNull(5_000) { prepareOrdinaryTarget(media) } != true) ||
                            !beforeEffectCurrent() || host.player !== player ||
                            host.nativeGeneration != expected.fence.localGeneration || host.context != null) return@withContext null
                        val issued = (channels!!.admitReceiverPrepared(prepared, scope.endpoint, beforeEffectCurrent) as? ChannelResult.Success)?.value ?: return@withContext null
                        if (startState == null) channels.launchReceiverPrepared(issued, expected.fence.localGeneration, beforeEffectCurrent)
                        else channels.launchReceiverTransfer(issued, expected.fence.localGeneration, startState.copy(playing = false), beforeEffectCurrent)
                    }
                }
                if (!launched) return@withContext null
                // Real native readiness/error/replacement, rather than controller Ready or requested offset.
                val ready = withTimeoutOrNull(5_000) { combine(host.engine, host.state) { _, state -> state }.first { state ->
                    host.player !== player || host.nativeGeneration != expected.fence.localGeneration ||
                        host.context?.toReceiverWireContext() != prepared.issuedContext() ||
                        state is com.ferrex.android.core.playback.PlaybackPlayerState.Error || player.playerError != null ||
                        (state is com.ferrex.android.core.playback.PlaybackPlayerState.Ready && player.playbackState in setOf(Player.STATE_READY, Player.STATE_ENDED))
                } }
                if (ready == null || host.player !== player || player.playbackState != Player.STATE_READY) return@withContext null
                if (startState != null) {
                    if (!beforeEffectCurrent() || host.nativeGeneration != expected.fence.localGeneration) return@withContext null
                    if (!host.applyAuthorizedControl(PlaybackControl.SetPlaying(startState.playing), expected.fence.localGeneration, beforeEffectCurrent)) return@withContext null
                    if (withTimeoutOrNull(3_000) { combine(host.engine, host.updates) { _, _ -> Unit }.first {
                            host.player !== player || host.nativeGeneration != expected.fence.localGeneration ||
                                (if (startState.playing) player.isPlaying else !player.isPlaying && !player.playWhenReady)
                        } } == null || host.player !== player) return@withContext null
                }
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
        val player = host.player as? ExoPlayer ?: return completedUnknown()
        val context = host.context ?: return completedUnknown()
        if (!permit.ordinarySourceQuiesce() || !beforeEffectCurrent() ||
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

    suspend fun confirmReplacementSourceClosed(record: ReceiverExecutionRecord, receipt: CommandReceipt, noLoadOutcome: ChannelStartOutcome? = null): Boolean {
        if (record.scope != snapshots.scope || record.originalExpected != receipt.expected || record.operationId != receipt.operationId ||
            record.stage != ReceiverExecutionStage.Unknown || record.sourceClosureJson == null) return false
        val permit = connectedJson.decodeFromString<ExecutionPermit>(record.permitJson)
        if (!permit.ordinarySourceQuiesce() || receipt.action != permit.action) return false
        return ordinary?.confirmReplacementSourceClosed(receipt, connectedJson.decodeFromString(record.sourceClosureJson), noLoadOutcome) == true
    }

    /** Correlated current-scope fact opens publication only for this journal's already observed native packet. */
    fun confirmStarted(record: ReceiverExecutionRecord, receipt: CommandReceipt): Boolean {
        if (record.scope != snapshots.scope || record.authorizationKind !in setOf(ReceiverAuthorizationKind.Standard, ReceiverAuthorizationKind.OrdinaryReplacement,
                ReceiverAuthorizationKind.ChannelReplacement) || record.observedPacketJson == null) return false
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
    fun confirmTransferStarted(record: ReceiverExecutionRecord, receipt: TransferReceipt): Boolean {
        if (record.scope != snapshots.scope || record.authorizationKind != ReceiverAuthorizationKind.TransferDestination || record.observedPacketJson == null ||
            record.transferFacts != receipt || receipt.destinationOperationId != record.operationId || receipt.destinationExecutionId != record.executionId) return false
        val packet = connectedJson.decodeFromString<ReceiverObservedPacket>(record.observedPacketJson)
        return packet.execution_id == record.executionId && packet.effect is ObservedEffect.Started && snapshots.confirmTransferStarted(packet, receipt)
    }
    suspend fun confirmSourceTransferRetained(record: ReceiverExecutionRecord): Boolean {
        if (record.scope != snapshots.scope || record.authorizationKind != ReceiverAuthorizationKind.TransferSource ||
            record.transferFacts?.let { it.controllerAuthorityRetired() ||
                it.state == TransferState.Cancelled && !it.ownershipCommitted && it.sourceOwnershipVerifiedAtClose } != true) return false
        val closure = connectedJson.decodeFromString<ReceiverTransferSourceClosure>(record.sourceClosureJson ?: return false)
        val context = host.context ?: return false
        if (host.nativeGeneration != closure.snapshot.fence.localGeneration || !transferContextCompatible(closure.snapshot.context, context.toReceiverWireContext()) ||
            host.localMutationSequence != record.transferRequest?.localMutationSequence || host.player?.let { it.isPlaying || it.playWhenReady } != false) return false
        val original = record.transferRequest?.delivery()?.request ?: return false
        val receipt = record.transferFacts ?: return false
        if (closure.snapshot.context is PlaybackContext.Ordinary) {
            if (ordinary?.confirmTransferSourceRetained(original, receipt, closure) != true) return false
        } else if (channels?.confirmReceiverCheckpointCancelled(original, receipt, closure) != true) return false
        return host.cancelTransferSuspension(host.launchId, context)
    }
    suspend fun confirmSourceOwnershipMoved(record: ReceiverExecutionRecord): Boolean {
        if (record.scope != snapshots.scope || record.authorizationKind != ReceiverAuthorizationKind.TransferSource ||
            record.transferFacts?.ownershipCommitted != true || record.observedPacketJson == null) return false
        val closure = connectedJson.decodeFromString<ReceiverTransferSourceClosure>(record.sourceClosureJson ?: return false)
        val context = host.context
        val originalLaunch = host.launchId
        val originalStillPaused = host.nativeGeneration == closure.snapshot.fence.localGeneration && context?.toReceiverWireContext() == closure.snapshot.context &&
            host.player?.let { it.isPlaying || it.playWhenReady } == false && host.localMutationSequence == record.transferRequest?.localMutationSequence
        val request = record.transferRequest ?: return false
        if (request.role != TransferEndpointRole.Source) return false
        val known = record.transferFacts ?: return false
        if (closure.snapshot.context is PlaybackContext.Ordinary) {
            if (ordinary?.confirmTransferredOwnership(request.delivery().request, known, closure) != true) return false
        } else if (channels?.confirmReceiverCheckpointOwnership(request.delivery().request, known, closure) != true) return false
        // The watch's Closed publication may already have released exactly this source. Never release a replacement.
        if (originalStillPaused && host.context != null && host.launchId == originalLaunch && host.nativeGeneration == closure.snapshot.fence.localGeneration && host.context === context)
            host.finish(originalLaunch, authorized = false)
        return true // Original writer is closed; a newer local runtime is neither released nor resumed here.
    }

    // Historical ordinary permits are receipts only. This adapter retains the
    // consequential source/target operations above; live controls execute at
    // PlaybackSessionHost through LivePlaybackTarget, never this journal port.
    override fun dispatch(permit: ExecutionPermit): ReceiverNativeTask = completedUnknown()
    private fun completedUnknown() = object : ReceiverNativeTask { override suspend fun join(): ReceiverObservedPacket? = null }

    override suspend fun joinDispatchBarrier() = withContext(NonCancellable) {
        check(!brokenQueue) { "A partial Media3 dispatch has no positively joined queue handle" }
        // Each original queue handle must complete; releasing/cancelling the player isn't an attestation.
        pending.toList().forEach { it.queue.join() }
        // The executor has joined its dispatch tasks before reaching this boundary.
        // Their original handles cover the issued work, including passive samples.
        // A local stop may already have released the old player; sending another
        // message there cannot establish any additional completion fact.
        pending.clear()
    }
}
