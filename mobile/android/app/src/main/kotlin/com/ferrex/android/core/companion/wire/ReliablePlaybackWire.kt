package com.ferrex.android.core.companion.wire

import java.time.Instant
import kotlinx.serialization.SerialName
import kotlinx.serialization.Serializable
import kotlinx.serialization.json.JsonElement

/** Frozen shared wire 64b817a2. Distinct logical, process and native execution identities. */
@Serializable data class PlaybackSessionFence(val id: WireUuid, @SerialName("ownership_revision") val ownershipRevision: Long)
@Serializable data class PlaybackSession(val id: WireUuid, @SerialName("ownership_revision") val ownershipRevision: Long,
    @SerialName("owner_client_device_id") val ownerClientDeviceId: WireUuid, @SerialName("owner_incarnation") val ownerIncarnation: WireUuid,
    val context: PlaybackContext, @SerialName("queue_revision") val queueRevision: Long) {
    fun fence() = PlaybackSessionFence(id, ownershipRevision)
    fun validate() { require(ownershipRevision > 0 && queueRevision > 0); context.validate() }
}
@Serializable data class SemanticTrackPreferences(@SerialName("audio_language") val audioLanguage: String?,
    @SerialName("subtitle_language") val subtitleLanguage: String?, @SerialName("subtitles_disabled") val subtitlesDisabled: Boolean) {
    fun validate() { require(listOfNotNull(audioLanguage, subtitleLanguage).all { it.isNotBlank() && it.length <= 32 && it.none(Char::isISOControl) }) }
    companion object {
        fun from(snapshot: ReceiverSnapshot) = SemanticTrackPreferences(
            snapshot.audioTracks.singleOrNull { it.id == snapshot.selectedAudio }?.language,
            snapshot.subtitleTracks.singleOrNull { it.id == snapshot.selectedSubtitle }?.language, snapshot.selectedSubtitle == null)
    }
}
@Serializable enum class TransferRecovery {
    @SerialName("none") None, @SerialName("wait_for_source_closure") WaitForSourceClosure,
    @SerialName("wait_for_destination_closure") WaitForDestinationClosure,
    @SerialName("source_resume_available") SourceResumeAvailable, @SerialName("choose_fresh_playback") ChooseFreshPlayback,
}
@Serializable enum class CompensationState { @SerialName("authorized") Authorized, @SerialName("unknown") Unknown, @SerialName("observed") Observed }
@Serializable data class TransferCompensationReceipt(@SerialName("operation_id") val operationId: WireUuid,
    @SerialName("execution_id") val executionId: WireUuid, val state: CompensationState,
    @SerialName("ownership_revision") val ownershipRevision: Long, @SerialName("expires_at") val expiresAt: String)
@OptIn(kotlinx.serialization.ExperimentalSerializationApi::class)
@Serializable data class ReliableTransferFacts(val session: PlaybackSession, @SerialName("destination_ready") val destinationReady: Boolean,
    @SerialName("desired_state") val desiredState: RuntimeState, @SerialName("track_preferences") val trackPreferences: SemanticTrackPreferences,
    val recovery: TransferRecovery,
    @kotlinx.serialization.EncodeDefault(kotlinx.serialization.EncodeDefault.Mode.NEVER) val compensation: TransferCompensationReceipt? = null) {
    fun validate() {
        session.validate(); trackPreferences.validate(); require(desiredState in setOf(RuntimeState.Playing, RuntimeState.Paused))
        compensation?.let { require(it.ownershipRevision >= session.ownershipRevision); Instant.parse(it.expiresAt) }
    }
}
@Serializable data class ReplacePlaybackConsent(val session: PlaybackSessionFence, val expected: ExpectedPlayback,
    @SerialName("expected_queue_revision") val expectedQueueRevision: Long)
@Serializable data class SubmitReliableTransfer(val transfer: SubmitTransfer, @SerialName("source_session") val sourceSession: PlaybackSessionFence,
    @SerialName("desired_state") val desiredState: RuntimeState, @SerialName("track_preferences") val trackPreferences: SemanticTrackPreferences,
    @SerialName("automatic_source_resume") val automaticSourceResume: Boolean, val replacement: ReplacePlaybackConsent?) {
    fun validate() {
        transfer.validate(); trackPreferences.validate()
        require(transfer.version == 2 && sourceSession.ownershipRevision > 0 && desiredState in setOf(RuntimeState.Playing, RuntimeState.Paused))
        require((replacement != null) == (transfer.destination.expected.context != null))
        replacement?.let { require(it.session.ownershipRevision > 0 && it.expected == transfer.destination.expected &&
            it.expectedQueueRevision == transfer.destination.expectedQueueRevision) }
    }
}
@Serializable data class RegisterReceiverExecutor(@SerialName("request_id") val requestId: WireUuid, @SerialName("issued_at") val issuedAt: String,
    @SerialName("executor_instance_id") val executorInstanceId: WireUuid, @SerialName("reliable_transfer_version") val reliableTransferVersion: Int = 2,
    @kotlinx.serialization.EncodeDefault(kotlinx.serialization.EncodeDefault.Mode.NEVER)
    @SerialName("passive_quiescence_version") val passiveQuiescenceVersion: Int? = null)
@Serializable data class ClosedTransferDestination(val snapshot: ReceiverSnapshot, @SerialName("closed_executor") val closedExecutor: RetiredExecutorQuiescence,
    val heartbeat: JsonElement)
@Serializable data class ReadyTransferDestination(@SerialName("request_id") val requestId: WireUuid, @SerialName("issued_at") val issuedAt: String,
    @SerialName("preparation_id") val preparationId: WireUuid, val runtime: ReceiverSnapshot, val replaced: ClosedTransferDestination?)
@Serializable data class TransferPreflightDescriptor(val version: Int, @SerialName("operation_id") val operationId: WireUuid,
    @SerialName("preparation_id") val preparationId: WireUuid, @SerialName("media_id") val mediaId: MediaId, @SerialName("file_id") val fileId: WireUuid,
    @SerialName("ticket_path") val ticketPath: String, @SerialName("stream_path") val streamPath: String,
    @SerialName("expires_at") val expiresAt: String, @SerialName("desired_state") val desiredState: RuntimeState,
    @SerialName("track_preferences") val trackPreferences: SemanticTrackPreferences) {
    fun validateFor(delivery: TransferDelivery) {
        require(version == 1 && operationId == delivery.request.operationId && mediaId.playable &&
            ticketPath == "/api/v1/stream/${fileId.value}/ticket" && streamPath == "/api/v1/stream/${fileId.value}" &&
            Instant.parse(expiresAt) == Instant.parse(delivery.request.expiresAt) && desiredState == delivery.receipt.reliable?.desiredState &&
            trackPreferences == delivery.receipt.reliable?.trackPreferences)
        val source = delivery.request.source.expected.context
        val expected = when (source) {
            is PlaybackContext.Ordinary -> source.binding.mediaId
            is PlaybackContext.FiniteChannel -> source.ticket.mediaId
            is PlaybackContext.PersonalChannel -> source.ticket.mediaId
            null -> error("Source context absent")
        }
        require(mediaId == expected); trackPreferences.validate(); Instant.parse(expiresAt)
    }
}
@Serializable data class RestoreTransferSource(@SerialName("request_id") val requestId: WireUuid, @SerialName("issued_at") val issuedAt: String,
    @SerialName("expected_sequence") val expectedSequence: Long, val runtime: ReceiverSnapshot)
@Serializable data class TransferSourceReturnPermit(@SerialName("operation_id") val operationId: WireUuid,
    @SerialName("successor_operation_id") val successorOperationId: WireUuid, @SerialName("execution_id") val executionId: WireUuid,
    @SerialName("expires_at") val expiresAt: String, val expected: ExpectedPlayback, val prepared: PreparedPlayback, val reliable: ReliableTransferFacts)
@Serializable sealed class TransferSourceReturnReply {
    @Serializable @SerialName("prepare") data class Prepare(val receipt: TransferReceipt, val permit: TransferSourceReturnPermit) : TransferSourceReturnReply()
    @Serializable @SerialName("facts") data class Facts(val receipt: TransferReceipt) : TransferSourceReturnReply()
}
@Serializable enum class PlaybackRecoveryAction {
    @SerialName("wait_for_source_closure") WaitForSourceClosure, @SerialName("wait_for_destination_closure") WaitForDestinationClosure,
    @SerialName("restore_source") RestoreSource, @SerialName("choose_fresh_playback") ChooseFreshPlayback,
    @SerialName("confirm_replacement") ConfirmReplacement, @SerialName("upgrade_receiver") UpgradeReceiver,
}
@OptIn(kotlinx.serialization.ExperimentalSerializationApi::class)
@Serializable data class PlaybackBlocker(@SerialName("operation_id") val operationId: WireUuid?,
    @SerialName("client_device_id") val clientDeviceId: WireUuid?, val incarnation: WireUuid?,
    @SerialName("recovery_actions") val recoveryActions: List<PlaybackRecoveryAction>,
    @kotlinx.serialization.EncodeDefault(kotlinx.serialization.EncodeDefault.Mode.NEVER)
    @SerialName("expected_sequence") val expectedSequence: Long? = null)
@Serializable sealed class ExecutorClosureProof {
    @Serializable @SerialName("exclusive_process_lock") data class ExclusiveProcessLock(@SerialName("witness_id") val witnessId: WireUuid,
        @SerialName("exclusive_lock_id") val exclusiveLockId: WireUuid,
        @SerialName("terminated_executor_instance_id") val terminatedExecutorInstanceId: WireUuid?) : ExecutorClosureProof()
}
@Serializable data class ClosePreviousExecutor(val version: Int, @SerialName("request_id") val requestId: WireUuid,
    @SerialName("issued_at") val issuedAt: String, @SerialName("previous_incarnation") val previousIncarnation: WireUuid,
    val expected: ReceiverFence, @SerialName("executor_instance_id") val executorInstanceId: WireUuid, val proof: ExecutorClosureProof)
@Serializable data class ExecutorClosureFacts(@SerialName("authority_retired") val authorityRetired: Boolean,
    @SerialName("effect_unknown") val effectUnknown: Boolean, @SerialName("requires_fresh_selection") val requiresFreshSelection: Boolean,
    @SerialName("retired_operations") val retiredOperations: Long)
@Serializable data class ReceiverPlaybackAuthority(val incarnation: WireUuid, @SerialName("control_epoch") val controlEpoch: Long,
    val session: PlaybackSessionFence?, val context: PlaybackContext?)
@Serializable data class StoppedReceiverPlayback(val version: Int, @SerialName("request_id") val requestId: WireUuid,
    @SerialName("issued_at") val issuedAt: String, val expected: ReceiverFence, val snapshot: ReceiverSnapshot,
    @SerialName("closed_executor") val closedExecutor: RetiredExecutorQuiescence)
@Serializable data class SubmitSeparatePlayback(val command: SubmitCommand, @SerialName("blocker_operation_id") val blockerOperationId: WireUuid,
    @SerialName("expected_blocker_sequence") val expectedBlockerSequence: Long,
    @SerialName("acknowledge_previous_output_may_continue") val acknowledgePreviousOutputMayContinue: Boolean)
@Serializable data class ReconcileExecutorClosure(@SerialName("request_id") val requestId: WireUuid, @SerialName("issued_at") val issuedAt: String,
    @SerialName("original_endpoint_incarnation") val originalEndpointIncarnation: WireUuid,
    @SerialName("original_request") val originalRequest: ClosePreviousExecutor, val replacement: ClosePreviousExecutor?)
@Serializable sealed class ExecutorClosureReconciliation {
    @Serializable @SerialName("facts") data class Facts(val facts: ExecutorClosureFacts) : ExecutorClosureReconciliation()
    @Serializable @SerialName("fenced") data class Fenced(@SerialName("original_request_id") val originalRequestId: WireUuid,
        @SerialName("previous_incarnation") val previousIncarnation: WireUuid,
        @SerialName("original_endpoint_incarnation") val originalEndpointIncarnation: WireUuid,
        @SerialName("current_incarnation") val currentIncarnation: WireUuid,
        @SerialName("replacement_required") val replacementRequired: Boolean) : ExecutorClosureReconciliation()
}
