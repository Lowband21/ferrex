package com.ferrex.android.core.companion

/** Internal client boundary, deliberately not a wire protocol. No credentials or executable tickets. */
data class CompanionRecoveryScope(val serverOrigin: String, val accountId: String, val loginGeneration: String)
data class CompanionAuthority(
    val serverOrigin: String,
    val accountId: String,
    /** Stable authenticated login identity, retained across same-login token refresh. */
    val loginGeneration: String,
    /** In-memory publication fence only; never part of the durable journal key. */
    val credentialPublication: String? = null,
    /** Actual server Full auth-session ID; never inferred from the logical login or JWT text. */
    val serverAuthSessionId: String? = null,
    val controllerDeviceSessionId: String? = null,
    val controllerClientDeviceId: String? = null,
) {
    val recoveryScope: CompanionRecoveryScope get() = CompanionRecoveryScope(serverOrigin, accountId, loginGeneration)
}
data class ReceiverKey(val deviceSessionId: String, val incarnation: String)
enum class CompanionPlatform { AndroidPhone, AndroidTv, Iced }
enum class CompanionCapability { Play, Pause, Stop, Seek, NextEpisode, NextItem, NextTurn, Volume, Mute, AudioTrack, SubtitleTrack, PlayNow, PlayNext, RemoveOneOff, MoveOneOff, Transfer }

data class CompanionTarget(
    val key: ReceiverKey,
    val label: String,
    val platform: CompanionPlatform,
    /** Monotonic deadline calculated by the reviewed transport, never a local guess at presence. */
    val eligibleUntilMillis: Long,
    val capabilities: Set<CompanionCapability> = emptySet(),
    val channelRecovery: CompanionChannelRecoveryOrigin? = null,
    val transferRecovery: CompanionTransferRecoveryOrigin? = null,
)

data class CompanionSelection(
    val authority: CompanionAuthority,
    val target: CompanionTarget,
    val grantId: String,
    val grantRevision: Long,
    val validUntilMillis: Long,
    val allowed: Set<CompanionCapability>,
    /** Ordinary control authority is the current socket, never these durable grant fields. */
    val liveConnectionId: String? = null,
)

data class DestinationIntent(val key: ReceiverKey, val label: String)
enum class DestinationStatus { None, Selecting, Selected, Unavailable }
enum class CompanionPlaybackStatus { Idle, Loading, Seeking, Playing, Paused, Ended, Failed }
enum class CompanionNext { Episode, Item, Turn }
enum class CompanionContextKind { OrdinaryMovie, OrdinaryEpisode, FiniteChannel, PersonalChannel }

data class CompanionTrack(val id: String, val label: String, val selected: Boolean)
data class CompanionOneOff(val id: String, val title: String, val available: Boolean = true)
enum class CompanionContinuation { Ordinary, FiniteChannel, PersonalChannel }

/** All identity, cursor, next-kind and queue values must come from a reviewed authoritative read. */
data class CompanionObservation(
    val receiver: ReceiverKey,
    val sequence: Long,
    val sessionId: String?,
    val sessionRevision: Long,
    val controlEpoch: Long,
    val contextReference: String?,
    val title: String,
    val subtitle: String? = null,
    val status: CompanionPlaybackStatus,
    val positionMillis: Long?,
    val durationMillis: Long?,
    val observedAtMillis: Long,
    val freshUntilMillis: Long,
    val capabilities: Set<CompanionCapability>,
    val next: CompanionNext? = null,
    val volume: Float? = null,
    val muted: Boolean? = null,
    val audioTracks: List<CompanionTrack> = emptyList(),
    val subtitleTracks: List<CompanionTrack> = emptyList(),
    val queueRevision: Long = 0,
    val oneOffs: List<CompanionOneOff> = emptyList(),
    val causedByOperationId: String? = null,
    val localGeneration: Long = 1,
    val contextKind: CompanionContextKind? = CompanionContextKind.OrdinaryEpisode,
    val continuation: CompanionContinuation? = null,
    val queueBoundaryPending: Boolean = false,
    val logicalSession: com.ferrex.android.core.companion.wire.PlaybackSessionFence? = null,
    /** Intention/output/clock facts remain separate from this actual native observation. */
    val sessionPlayback: ReceivedSessionPlayback? = null,
)

sealed interface CompanionCommand {
    data object Play : CompanionCommand
    data object Pause : CompanionCommand
    data object Stop : CompanionCommand
    data class Seek(val positionMillis: Long) : CompanionCommand
    data class Next(val kind: CompanionNext) : CompanionCommand
    data class Volume(val value: Float) : CompanionCommand
    data class Mute(val muted: Boolean) : CompanionCommand
    data class AudioTrack(val id: String) : CompanionCommand
    data class SubtitleTrack(val id: String?) : CompanionCommand
    /** Reference is obtained from the current authorized media owner; never a title/URL surrogate. */
    data class PlayItem(val target: CompanionStartTarget, val placement: Placement,
        val recovery: CompanionChannelRecoveryOrigin? = null, val queueReturn: CompanionQueueReturnFrame? = null,
        val queuedRecovery: CompanionQueuedPlaybackRecoveryFrame? = null,
        val transferRecovery: CompanionTransferRecoveryFrame? = null,
        val playbackRecovery: CompanionPlaybackRecoveryFrame? = null,
        val separatePlayback: CompanionSeparatePlaybackFrame? = null) : CompanionCommand
    data class RemoveOneOff(val id: String) : CompanionCommand
    data class MoveOneOff(val id: String, val beforeId: String?) : CompanionCommand
    /** Source can be any explicitly selected eligible receiver, including TV -> Iced. */
    data class Transfer(
        val destination: CompanionSelection,
        val source: CompanionSelection? = null,
        val sourceObservation: CompanionObservation? = null,
        val destinationBusy: Boolean = false,
        val replaceBusyDestination: Boolean = false,
        val frame: CompanionTransferFrame? = null,
    ) : CompanionCommand
}
enum class Placement { Now, Next }
enum class CompanionStartIntent { Resume, ReplayFromBeginning }
sealed interface CompanionStartTarget {
    data class Movie(val mediaId: String, val intent: CompanionStartIntent) : CompanionStartTarget
    data class Episode(val mediaId: String, val intent: CompanionStartIntent) : CompanionStartTarget
    data class FiniteChannel(val channelId: String) : CompanionStartTarget
    data class PersonalChannel(val channelId: String) : CompanionStartTarget
}

/** Immutable for the entire submit/readback lifecycle, including after an unknown acknowledgement. */
data class CompanionOperation(
    val id: String,
    val authority: CompanionAuthority,
    val generation: Long,
    val selection: CompanionSelection,
    val expectedSessionId: String?,
    val expectedSessionRevision: Long?,
    val expectedControlEpoch: Long?,
    val expectedQueueRevision: Long?,
    val command: CompanionCommand,
    val expectedObservation: CompanionObservation?,
    val selectionSequence: Long,
    val normalDestination: ReceiverKey? = null,
)

enum class CompanionOperationStatus { Sending, Accepted, Observed, Rejected, Unknown, Superseded }
/** A validated DestinationStarted receipt with committed ownership, independent of later live playback. */
@kotlin.ConsistentCopyVisibility
data class CompanionTransferCompletion internal constructor(val operationId: String, val serverSequence: Long,
    val source: ReceiverKey, val destination: ReceiverKey) {
    internal fun matches(operation: CompanionOperation, sequence: Long?): Boolean {
        val transfer = operation.command as? CompanionCommand.Transfer ?: return false
        return operationId == operation.id && serverSequence > 0 && serverSequence == sequence &&
            source == (transfer.source ?: operation.selection).target.key && destination == transfer.destination.target.key
    }
}
data class CompanionMoveOwner(val session: com.ferrex.android.core.companion.wire.PlaybackSessionFence,
    val receiver: ReceiverKey, val outputObserved: Boolean = false, val restoringSource: Boolean = false)
data class CompanionReceipt(val operationId: String, val status: CompanionOperationStatus,
    /** Actual validated server receipt sequence; a transport failure has no sequence. */
    val serverSequence: Long? = null, val transferCompletion: CompanionTransferCompletion? = null,
    val failure: CompanionProblem? = null, val moveOwner: CompanionMoveOwner? = null)
data class CompanionPendingOperation(val operation: CompanionOperation, val status: CompanionOperationStatus,
    val serverSequence: Long? = null, val transferCompletion: CompanionTransferCompletion? = null,
    val failure: CompanionProblem? = null, val moveOwner: CompanionMoveOwner? = null)

data class CompanionState(
    val authority: CompanionAuthority? = null,
    val generation: Long = 0,
    val targets: List<CompanionTarget> = emptyList(),
    val destination: DestinationIntent? = null,
    val destinationStatus: DestinationStatus = DestinationStatus.None,
    val selection: CompanionSelection? = null,
    val observation: CompanionObservation? = null,
    /** Explicit service-tick transition; retains the last observation without claiming it is live. */
    val observationFresh: Boolean = false,
    val operation: CompanionPendingOperation? = null,
    val problem: String? = null,
    val controlFailure: CompanionProblem? = null,
    val operationJournal: List<CompanionPendingOperation> = emptyList(),
    /** Factual successor issuance consumes only its recorded repair origin, without rewriting history. */
    internal val consumedRepairOrigins: Set<String> = emptySet(),
    /** Actual explicit-choice fence published in the same state as its displayed observation. */
    val selectionSequence: Long = 0,
    /** Null denotes a legacy HTTP projection; false means no live directory is available. */
    val liveConnected: Boolean? = null,
)

/** Immutable rendered identity. Passive sample/position updates do not refresh this action. */
@kotlin.ConsistentCopyVisibility
data class CompanionActionFence private constructor(
    val readFence: CompanionReadFence, val receiver: ReceiverKey, val grantId: String, val grantRevision: Long,
    val sessionId: String?, val sessionRevision: Long, val controlEpoch: Long, val localGeneration: Long,
    val contextReference: String?, val contextKind: CompanionContextKind?, val queueRevision: Long,
    val logicalSession: com.ferrex.android.core.companion.wire.PlaybackSessionFence?,
    val moveOperationId: String?, val moveOwner: CompanionMoveOwner?,
) {
    private fun matchesIdentity(state: CompanionState): Boolean {
        val selection = state.selection ?: return false
        val observation = state.observation ?: return false
        if (state.authority != readFence.authority || state.generation != readFence.generation ||
            state.selectionSequence != readFence.selectionSequence || state.destination?.key != receiver ||
            selection.target.key != receiver || selection.grantId != grantId || selection.grantRevision != grantRevision ||
            observation.receiver != receiver || observation.sessionId != sessionId || observation.sessionRevision != sessionRevision ||
            observation.controlEpoch != controlEpoch || observation.localGeneration != localGeneration ||
            observation.contextReference != contextReference || observation.contextKind != contextKind) return false
        return true
    }
    internal fun matchesRead(state: CompanionState): Boolean = matchesIdentity(state) && state.observation?.queueRevision == queueRevision
    internal fun matches(state: CompanionState, command: CompanionCommand): Boolean {
        if (command == CompanionCommand.Stop && moveOperationId != null) {
            val pending = state.activeMoveOwner() ?: return false
            return state.authority == readFence.authority && state.generation == readFence.generation &&
                state.selectionSequence == readFence.selectionSequence && pending.operation.id == moveOperationId && pending.moveOwner == moveOwner
        }
        if (command.isOrdinaryControl() && state.selection?.liveConnectionId != null) {
            if (state.authority != readFence.authority || state.generation != readFence.generation ||
                state.selectionSequence != readFence.selectionSequence || state.selection.target.key != receiver ||
                state.observation?.logicalSession != logicalSession || logicalSession != null && state.observation?.controlEpoch != controlEpoch) return false
            return when (command) {
                is CompanionCommand.Seek, is CompanionCommand.AudioTrack, is CompanionCommand.SubtitleTrack -> state.observation?.localGeneration == localGeneration
                else -> true
            }
        }
        if (!matchesIdentity(state)) return false
        val observation = state.observation ?: return false
        return when (command) {
            is CompanionCommand.RemoveOneOff, is CompanionCommand.MoveOneOff -> observation.queueRevision == queueRevision
            is CompanionCommand.PlayItem -> command.placement != Placement.Next && command.recovery == null && command.queueReturn == null && command.queuedRecovery == null && command.transferRecovery == null && command.playbackRecovery == null && command.separatePlayback == null || observation.queueRevision == queueRevision
            is CompanionCommand.Transfer -> false // Explicit pair has its separately captured choice fence.
            else -> true
        }
    }
    companion object {
        fun capture(displayed: CompanionState): CompanionActionFence? {
            val authority = displayed.authority ?: return null
            val selection = displayed.selection ?: return null
            val observation = displayed.observation ?: return null
            if (selection.authority != authority || selection.target.key != observation.receiver ||
                displayed.destination?.key != observation.receiver) return null
            return CompanionActionFence(CompanionReadFence(authority, displayed.generation, displayed.selectionSequence),
                observation.receiver, selection.grantId, selection.grantRevision, observation.sessionId, observation.sessionRevision,
                observation.controlEpoch, observation.localGeneration, observation.contextReference, observation.contextKind, observation.queueRevision, observation.logicalSession, displayed.activeMoveOwner()?.operation?.id, displayed.activeMoveOwner()?.moveOwner)
        }
    }
}
/** Feature callbacks carry their rendered identity all the way to atomic command capture. */
data class CompanionDisplayedCommand internal constructor(val command: CompanionCommand, val fence: CompanionActionFence)

/** Presentation-only retained source. It grants no controls and never claims the source is still playing. */
internal fun CompanionState.pendingMoveSource(): CompanionObservation? {
    val pending = operation ?: return null
    val move = pending.operation.command as? CompanionCommand.Transfer ?: return null
    if (pending.status in setOf(CompanionOperationStatus.Rejected, CompanionOperationStatus.Superseded) ||
        pending.operation.authority != authority || pending.operation.generation != generation ||
        destination?.key != pending.operation.normalDestination || selectionSequence != pending.operation.selectionSequence) return null
    if (pending.moveOwner?.let { it.outputObserved && it.receiver == pending.operation.normalDestination } == true) return null
    val source = move.sourceObservation ?: pending.operation.expectedObservation ?: return null
    if (source.receiver != destination?.key || observation?.sessionId?.let { it != source.sessionId } == true) return null
    return source
}

internal fun CompanionState.activeMoveOwner(): CompanionPendingOperation? = operation?.takeIf { pending ->
    pending.operation.command is CompanionCommand.Transfer && pending.moveOwner != null &&
        pending.operation.authority == authority && pending.operation.generation == generation &&
        pending.operation.selectionSequence == selectionSequence && pending.operation.normalDestination == destination?.key &&
        pending.status !in setOf(CompanionOperationStatus.Rejected, CompanionOperationStatus.Superseded)
}
