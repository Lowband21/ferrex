package com.ferrex.android.core.playback.ordinary

import com.ferrex.android.core.companion.wire.*
import com.ferrex.android.core.companion.controllerAuthorityRetired
import com.ferrex.android.core.playback.receiver.ReceiverEndpointIdentity
import com.ferrex.android.core.playback.receiver.receiverSha256
import com.ferrex.android.core.playback.receiver.validateOrdinarySourceSettlement
import kotlinx.coroutines.CoroutineDispatcher
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import kotlinx.serialization.Serializable
import kotlinx.serialization.encodeToString
import java.nio.ByteBuffer
import java.nio.channels.FileChannel
import java.nio.file.Files
import java.nio.file.Path
import java.nio.file.StandardCopyOption
import java.nio.file.StandardOpenOption.*
import java.util.UUID

@Serializable internal enum class OrdinaryJournalPhase { Prepared, DispatchIntent, Uncertain, Issued, Installed, Closed, Rejected }
@Serializable internal enum class OrdinaryPreparedKind { Command, QueueBoundary, TransferDestination, TransferReturn }
@Serializable internal data class OrdinaryPendingObservation(val body: String, val uncertain: Boolean = false)
@Serializable internal data class OrdinaryTerminalIntent(val commandId: WireUuid, val generation: Long, val eventSequence: Long,
    val positionMs: Long, val durationMs: Long?, val terminal: OrdinaryTerminal, val serviceBoundaryId: WireUuid? = null)
@Serializable internal data class OrdinaryTransferOwnershipFact(val original: SubmitTransfer, val receipt: TransferReceipt)
@Serializable internal data class OrdinaryReplacementSourceFact(val sourceExecutionId: WireUuid, val receipt: CommandReceipt, val noLoadOutcome: ChannelStartOutcome? = null)
@Serializable internal data class OrdinaryViewingRecord(
    val version: Int = 1,
    val scope: ReceiverEndpointIdentity,
    val operationId: WireUuid,
    val beginBody: String,
    val phase: OrdinaryJournalPhase,
    val binding: OrdinaryViewingBinding? = null,
    val reporterRevision: Long? = null,
    val reporterGeneration: Long? = null,
    val eventSequence: Long = 0,
    val pending: OrdinaryPendingObservation? = null,
    val terminalIntent: OrdinaryTerminalIntent? = null,
    val lastReceipt: OrdinaryViewingReceipt? = null,
    val lastDispatchEndpoint: ReceiverEndpointIdentity? = null,
    /** Original fresh authorization permit, instead of a fabricated Begin for a Services-issued viewing. */
    val preparedPermitJson: String? = null,
    val serviceEofFactJson: String? = null,
    val replacementSourceExecutionId: WireUuid? = null,
    val preparedKind: OrdinaryPreparedKind = OrdinaryPreparedKind.Command,
    val normalEofDecisionJson: String? = null,
    val transferSourceExecutionId: WireUuid? = null,
    val transferOwnershipFact: OrdinaryTransferOwnershipFact? = null,
    val parkedTransferFact: OrdinaryTransferOwnershipFact? = null,
    val returnedTransferFact: OrdinaryTransferOwnershipFact? = null,
    val cancelledTransfers: List<OrdinaryTransferOwnershipFact> = emptyList(),
    /** Authority retired while source pause history remains factual; this is not a cancellation receipt. */
    val retiredTransfers: List<OrdinaryTransferOwnershipFact> = emptyList(),
    val replacementSourceFact: OrdinaryReplacementSourceFact? = null,
) {
    fun validate() {
        require(version == 1 && beginBody.toByteArray().size <= 65536 && eventSequence >= 0)
        val media = if (preparedPermitJson == null) {
            val request = connectedJson.decodeFromString<BeginOrdinaryViewingRequest>(beginBody)
            require(request.commandId == operationId && request.mediaId.playable)
            request.mediaId
        } else {
            require(beginBody.isEmpty() && preparedPermitJson.toByteArray().size <= 131072)
            val (preparedOperation, issued) = when (preparedKind) {
                OrdinaryPreparedKind.Command -> connectedJson.decodeFromString<ExecutionPermit>(preparedPermitJson).let { it.operationId to it.prepared }
                OrdinaryPreparedKind.QueueBoundary -> connectedJson.decodeFromString<QueueBoundaryPermit>(preparedPermitJson).let { it.operationId to it.prepared }
                OrdinaryPreparedKind.TransferReturn -> connectedJson.decodeFromString<TransferSourceReturnPermit>(preparedPermitJson).let { it.successorOperationId to it.prepared }
                OrdinaryPreparedKind.TransferDestination -> connectedJson.decodeFromString<TransferDestinationPermit>(preparedPermitJson).let { it.destinationOperationId to it.prepared }
            }
            val prepared = issued as? PreparedPlayback.Ordinary ?: error("Ordinary prepared context required")
            require(preparedOperation == operationId && prepared.initialViewingRevision > 0 && prepared.resumePositionMs >= 0)
            require(prepared.binding == binding && reporterRevision != null && reporterRevision >= prepared.initialViewingRevision)
            prepared.binding.mediaId
        }
        if (binding != null) {
            PlaybackContext.Ordinary(binding).validate()
            require(binding.deviceId == scope.clientDeviceId && binding.mediaId == media && reporterRevision != null && reporterRevision >= binding.revision)
        }
        require(phase !in setOf(OrdinaryJournalPhase.Issued, OrdinaryJournalPhase.Installed, OrdinaryJournalPhase.Closed) || binding != null)
        require(reporterGeneration == null || reporterGeneration > 0)
        require(lastDispatchEndpoint == null || scope.sameNativePlaybackOwner(lastDispatchEndpoint))
        require(replacementSourceExecutionId == null || terminalIntent?.terminal == OrdinaryTerminal.Stop)
        replacementSourceFact?.let {
            require(phase == OrdinaryJournalPhase.Closed && pending == null && replacementSourceExecutionId == it.sourceExecutionId &&
                (it.receipt.expected.context as? PlaybackContext.Ordinary)?.binding == binding)
            validateOrdinarySourceSettlement(it.sourceExecutionId, it.receipt.expected, it.receipt, it.noLoadOutcome)
        }
        require(transferSourceExecutionId == null || (replacementSourceExecutionId == null && terminalIntent == null && (transferOwnershipFact != null || parkedTransferFact != null || returnedTransferFact != null || pending?.let {
            connectedJson.decodeFromString<OrdinaryViewingObservationRequest>(it.body).terminal == OrdinaryTerminal.Heartbeat
        } == true)))
        require(cancelledTransfers.size <= 64)
        require(retiredTransfers.size <= 64)
        retiredTransfers.forEach { fact ->
            fact.original.validate(); fact.receipt.validateFor(fact.original)
            val session = requireNotNull(fact.receipt.reliable).session
            require(fact.receipt.controllerAuthorityRetired() &&
                (fact.original.source.expected.context as? PlaybackContext.Ordinary)?.binding == binding &&
                session.context == PlaybackContext.Ordinary(requireNotNull(binding)) && session.ownerClientDeviceId == scope.clientDeviceId)
        }
        cancelledTransfers.forEach { fact ->
            fact.original.validate(); fact.receipt.validateFor(fact.original)
            require(fact.receipt.state == TransferState.Cancelled && !fact.receipt.ownershipCommitted && fact.receipt.sourceOwnershipVerifiedAtClose &&
                (fact.original.source.expected.context as? PlaybackContext.Ordinary)?.binding == binding)
        }
        returnedTransferFact?.let {
            it.original.validate(); it.receipt.validateFor(it.original)
            require(phase == OrdinaryJournalPhase.Closed && pending == null && transferSourceExecutionId == it.receipt.sourceExecutionId &&
                it.receipt.reliable?.compensation != null && (it.original.source.expected.context as? PlaybackContext.Ordinary)?.binding == binding)
        }
        parkedTransferFact?.let {
            it.original.validate(); it.receipt.validateFor(it.original)
            require(phase == OrdinaryJournalPhase.Closed && pending == null && transferSourceExecutionId != null &&
                it.original.version == 2 && it.receipt.reliable?.destinationReady == true &&
                (it.original.destination.expected.context as? PlaybackContext.Ordinary)?.binding == binding)
        }
        transferOwnershipFact?.let {
            it.original.validate(); it.receipt.validateFor(it.original)
            require(phase == OrdinaryJournalPhase.Closed && pending == null && transferSourceExecutionId == it.receipt.sourceExecutionId &&
                it.receipt.ownershipCommitted && (it.original.source.expected.context as? PlaybackContext.Ordinary)?.binding == binding)
        }
        require(serviceEofFactJson == null || (serviceEofFactJson.toByteArray().size <= 131072 && phase == OrdinaryJournalPhase.Closed && terminalIntent?.serviceBoundaryId != null))
        normalEofDecisionJson?.let {
            require(it.toByteArray().size in 1..131072 && serviceEofFactJson == null && terminalIntent?.terminal == OrdinaryTerminal.Eof)
            val decision = connectedJson.decodeFromString<QueueBoundaryReceipt>(it)
            require(decision.version == 1 && decision.operationId == terminalIntent.serviceBoundaryId && decision.sequence > 0 &&
                decision.choice == QueueBoundaryChoice.AdvanceNormally && decision.state == QueueBoundaryState.NormalAdvanceSelected && !decision.eofAccepted &&
                decision.executionId == null && decision.observed == null && (decision.expected.context as? PlaybackContext.Ordinary)?.binding == binding)
        }
        pending?.let {
            require(it.body.toByteArray().size <= 65536)
            val observation = connectedJson.decodeFromString<OrdinaryViewingObservationRequest>(it.body)
            require(observation.binding == binding && observation.localEngineGeneration == reporterGeneration && observation.eventSequence <= eventSequence &&
                observation.positionMs >= 0 && observation.expectedViewingRevision == reporterRevision)
        }
    }
}
internal interface OrdinaryViewingStore {
    suspend fun read(scope: ReceiverEndpointIdentity, id: WireUuid): OrdinaryViewingRecord?
    suspend fun write(record: OrdinaryViewingRecord)
}
/** Foundation supplies an application-private no-backup directory; no credentials are retained. */
internal class OrdinaryViewingFileStore(private val directory: () -> Path, private val io: CoroutineDispatcher = Dispatchers.IO) : OrdinaryViewingStore {
    companion object { private val locks = java.util.concurrent.ConcurrentHashMap<Path, Mutex>() }
    private fun root() = Files.createDirectories(directory()).toRealPath()
    private fun readText(file: Path): String {
        require(Files.size(file) <= 262144)
        return Charsets.UTF_8.newDecoder().onMalformedInput(java.nio.charset.CodingErrorAction.REPORT)
            .onUnmappableCharacter(java.nio.charset.CodingErrorAction.REPORT).decode(ByteBuffer.wrap(Files.readAllBytes(file))).toString()
    }
    private fun path(root: Path, scope: ReceiverEndpointIdentity, id: WireUuid): Path =
        root.resolve(receiverSha256(connectedJson.encodeToString(scope).toByteArray()) + "-${id.value}.json")
    override suspend fun read(scope: ReceiverEndpointIdentity, id: WireUuid): OrdinaryViewingRecord? = withContext(io) {
        val root = root()
        locks.computeIfAbsent(root) { Mutex() }.withLock {
            val file = path(root, scope, id)
            if (!Files.exists(file)) return@withLock null
            require(Files.size(file) <= 262144)
            connectedJson.decodeFromString<OrdinaryViewingRecord>(readText(file)).also {
                it.validate(); require(it.scope == scope && it.operationId == id)
            }
        }
    }
    override suspend fun write(record: OrdinaryViewingRecord) = withContext(io) {
        val root = root()
        locks.computeIfAbsent(root) { Mutex() }.withLock {
            record.validate()
            val file = path(root, record.scope, record.operationId)
            if (Files.exists(file)) {
                val old = connectedJson.decodeFromString<OrdinaryViewingRecord>(readText(file))
                require(old.scope == record.scope && old.operationId == record.operationId && old.beginBody == record.beginBody &&
                    old.preparedPermitJson == record.preparedPermitJson && old.preparedKind == record.preparedKind)
                require(old.binding == null || old.binding == record.binding)
                require(old.terminalIntent == null || old.terminalIntent == record.terminalIntent)
                require(old.normalEofDecisionJson == null || old.normalEofDecisionJson == record.normalEofDecisionJson)
                require(old.replacementSourceExecutionId == null || old.replacementSourceExecutionId == record.replacementSourceExecutionId)
                require(old.replacementSourceFact == null || old.replacementSourceFact == record.replacementSourceFact)
                require(old.transferSourceExecutionId == null || old.transferSourceExecutionId == record.transferSourceExecutionId ||
                    record.transferSourceExecutionId == null && (record.cancelledTransfers + record.retiredTransfers).any { it.receipt.sourceExecutionId == old.transferSourceExecutionId })
                require(record.cancelledTransfers.take(old.cancelledTransfers.size) == old.cancelledTransfers)
                require(record.retiredTransfers.take(old.retiredTransfers.size) == old.retiredTransfers)
                require(old.transferOwnershipFact == null || old.transferOwnershipFact == record.transferOwnershipFact)
                require(old.parkedTransferFact == null || old.parkedTransferFact == record.parkedTransferFact)
                require(old.returnedTransferFact == null || old.returnedTransferFact == record.returnedTransferFact)
                require(record.eventSequence >= old.eventSequence && (old.reporterRevision == null || (record.reporterRevision ?: -1) >= old.reporterRevision))
                val allowed = when (old.phase) {
                    OrdinaryJournalPhase.Prepared -> setOf(OrdinaryJournalPhase.DispatchIntent, OrdinaryJournalPhase.Rejected)
                    OrdinaryJournalPhase.DispatchIntent -> setOf(OrdinaryJournalPhase.Uncertain, OrdinaryJournalPhase.Issued, OrdinaryJournalPhase.Rejected)
                    OrdinaryJournalPhase.Uncertain -> setOf(OrdinaryJournalPhase.Uncertain, OrdinaryJournalPhase.Issued, OrdinaryJournalPhase.Rejected)
                    OrdinaryJournalPhase.Issued -> setOf(OrdinaryJournalPhase.Issued, OrdinaryJournalPhase.Installed)
                    OrdinaryJournalPhase.Installed -> setOf(OrdinaryJournalPhase.Installed, OrdinaryJournalPhase.Closed, OrdinaryJournalPhase.Rejected)
                    OrdinaryJournalPhase.Closed, OrdinaryJournalPhase.Rejected -> emptySet()
                }
                require(record == old || record.phase in allowed)
                require(old.pending == null || (record.pending?.body == old.pending.body && (!old.pending.uncertain || record.pending.uncertain)) || record.lastReceipt?.commandId == connectedJson.decodeFromString<OrdinaryViewingObservationRequest>(old.pending.body).commandId ||
                    record.transferOwnershipFact != null || record.parkedTransferFact != null || record.returnedTransferFact != null || (record.replacementSourceFact != null && old.replacementSourceExecutionId != null &&
                        connectedJson.decodeFromString<OrdinaryViewingObservationRequest>(old.pending.body).terminal == OrdinaryTerminal.Stop) ||
                    (record.serviceEofFactJson != null && record.terminalIntent?.serviceBoundaryId?.let { id ->
                        connectedJson.parseToJsonElement(record.serviceEofFactJson).let { it as? kotlinx.serialization.json.JsonObject }?.acceptedServiceEof(id)
                    } == true))
            }
            val bytes = connectedJson.encodeToString(record).toByteArray()
            require(bytes.size <= 262144)
            val temporary = root.resolve(".ordinary-${UUID.randomUUID()}.tmp")
            try {
                FileChannel.open(temporary, CREATE_NEW, WRITE).use { channel ->
                    val data = ByteBuffer.wrap(bytes); while (data.hasRemaining()) channel.write(data)
                    channel.force(true)
                }
                Files.move(temporary, file, StandardCopyOption.ATOMIC_MOVE, StandardCopyOption.REPLACE_EXISTING)
                FileChannel.open(root, READ).use { it.force(true) }
            } finally { Files.deleteIfExists(temporary) }
        }
    }
}
