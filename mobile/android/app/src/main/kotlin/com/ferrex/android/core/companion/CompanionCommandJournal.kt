package com.ferrex.android.core.companion

import com.ferrex.android.core.companion.wire.*
import java.io.File
import java.io.FileOutputStream
import java.nio.channels.FileChannel
import java.nio.file.Files
import java.nio.file.StandardCopyOption
import java.nio.file.StandardOpenOption
import java.security.MessageDigest
import java.util.UUID
import java.util.concurrent.ConcurrentHashMap
import kotlinx.serialization.Serializable
import kotlinx.serialization.encodeToString

/** Facts recovered on cold start have no submit API. Only an explicit scoped GET reconciliation. */
class RecoveredCompanionCommand internal constructor(
    val operationId: WireUuid,
    val authority: CompanionAuthority,
    val phase: CompanionJournalPhase,
    internal val original: SubmitCommand,
    val originalAuthSessionId: WireUuid? = null,
    val originalDeviceSessionId: WireUuid? = null,
    val originalClientDeviceId: WireUuid? = null,
    val lastReceipt: CommandReceipt? = null,
    val retiredFacts: RetiredCommandFacts? = null,
    val channelFacts: ChannelStartReply.Facts? = null,
    val recoveryIntent: SubmitChannelRecovery? = null,
    val originalReceiverDeviceSessionId: WireUuid? = null,
    val queueReturnIntent: SubmitQueueReturnResume? = null,
    val queuedRecoveryIntent: SubmitQueuedPlaybackRecovery? = null,
    val transferRecoveryIntent: SubmitTransferRecovery? = null,
    val playbackRecoveryIntent: SubmitPlaybackRecovery? = null,
    val separateIntent: SubmitSeparatePlayback? = null,
) {
    override fun toString() = "RecoveredCompanionCommand(operationId=${operationId.value}, phase=$phase)"
}
/** Cold boundary facts have no submit/directive/native-execution constructor. */
class RecoveredCompanionBoundary internal constructor(val operationId: WireUuid, val authority: CompanionAuthority,
    val originalAuthSessionId: WireUuid, val originalClientDeviceId: WireUuid, val receiver: ReceiverKey, val phase: CompanionJournalPhase,
    val original: SubmitQueueBoundary, private val originalJson: String, val lastReceipt: QueueBoundaryReceipt?,
    val preparation: PrepareQueueBoundary? = null, private val preparationJson: String? = null,
    val retiredFacts: RetiredQueueBoundaryFacts? = null) {
    fun originalBytes(): ByteArray = originalJson.toByteArray(Charsets.UTF_8)
    fun preparationBytes(): ByteArray? = preparationJson?.toByteArray(Charsets.UTF_8)
}
class RecoveredCompanionTransfer internal constructor(val authority: CompanionAuthority, val original: SubmitTransfer,
    val originalAuthSessionId: WireUuid, val originalDeviceSessionId: WireUuid, val originalClientDeviceId: WireUuid,
    val phase: CompanionJournalPhase, private val originalJson: String, val lastReceipt: TransferReceipt?, val retiredFacts: RetiredTransferFacts?,
    val sourceReceiver: ReceiverKey? = null, val destinationReceiver: ReceiverKey? = null,
    val reliable: SubmitReliableTransfer? = null, private val reliableJson: String? = null) {
    val operationId get() = original.operationId
    fun originalBytes() = (reliableJson ?: originalJson).toByteArray(Charsets.UTF_8)
}
@Serializable private enum class CompanionJournalKind { Command, QueueBoundary, Transfer }
@Serializable enum class CompanionJournalPhase { Prepared, DispatchIntent, Uncertain, Retired, Settled }
internal data class CompanionJournalState(val phase: CompanionJournalPhase, val receipt: CommandReceipt?)
internal class CompanionJournalConflict : IllegalArgumentException("Conflicting companion receipt")
/** Released Pending -> Expired has no permit/effect. Authorized expiry is Unknown and stays unresolved. */
internal fun CommandReceipt.definiteTerminal(): Boolean = execution in setOf(Execution.Observed, Execution.FailedBeforeEffect,
    Execution.Cancelled, Execution.Superseded) || (execution == Execution.Expired && executionId == null)

@Serializable private data class JournalRecord(val schema: Int, val serverOrigin: String, val accountId: String,
    val loginGeneration: String, val requestJson: String, val phase: CompanionJournalPhase, val receipt: CommandReceipt? = null,
    val originalAuthSessionId: WireUuid? = null, val originalDeviceSessionId: WireUuid? = null,
    val originalClientDeviceId: WireUuid? = null, val retiredFacts: RetiredCommandFacts? = null,
    val kind: CompanionJournalKind = CompanionJournalKind.Command, val receiverIncarnation: WireUuid? = null,
    val boundaryReceipt: QueueBoundaryReceipt? = null, val boundaryPreparationJson: String? = null,
    val retiredBoundaryFacts: RetiredQueueBoundaryFacts? = null,
    val transferReceipt: TransferReceipt? = null, val retiredTransferFacts: RetiredTransferFacts? = null,
    val channelFacts: ChannelStartReply.Facts? = null, val channelRecoveryJson: String? = null,
    val selectedReceiverDeviceSessionId: WireUuid? = null, val queueReturnResumeJson: String? = null,
    val queuedPlaybackRecoveryJson: String? = null, val transferRecoveryJson: String? = null,
    val transferSourceDeviceSessionId: WireUuid? = null, val transferDestinationDeviceSessionId: WireUuid? = null,
    val playbackRecoveryJson: String? = null, val reliableTransferJson: String? = null, val separatePlaybackJson: String? = null)

/** One service writer, private app storage supplied by Foundation. Never contains credentials. */
class CompanionCommandJournal(private val privateRoot: File) {
    // Same-login client replacement can briefly overlap the previous writer. Share its read/merge/
    // atomic-write lock by canonical storage root, including across journal instances.
    private val lock by lazy { locks.computeIfAbsent(privateRoot.canonicalPath) { Any() } }
    internal fun prepare(authority: CompanionAuthority, body: String, request: SubmitCommand, recoveryBody: String? = null,
                         receiver: ReceiverKey? = null, queueResumeBody: String? = null, queuedRecoveryBody: String? = null,
                         transferRecoveryBody: String? = null, playbackRecoveryBody: String? = null, separateBody: String? = null) = synchronized(lock) {
        require(receiver == null || receiver.incarnation == request.expected.fence.incarnation.value)
        require(listOfNotNull(recoveryBody, queueResumeBody, queuedRecoveryBody, transferRecoveryBody, playbackRecoveryBody, separateBody).size <= 1)
        separateBody?.let { require(connectedJson.decodeFromString<SubmitSeparatePlayback>(it).let { wrapper -> wrapper.command == request && wrapper.acknowledgePreviousOutputMayContinue && wrapper.expectedBlockerSequence > 0 }) }
        val file = path(authority, request.operationId)
        require(!file.exists()) { "Operation already journaled" }
        val entries = file.parentFile!!.listFiles { f -> f.extension == "json" } ?: emptyArray()
        require(entries.size < 256) { "Companion journal capacity reached" }
        write(file, JournalRecord(if (separateBody != null) 12 else if (playbackRecoveryBody != null) 10 else if (transferRecoveryBody != null) 9 else if (queuedRecoveryBody != null) 8 else if (queueResumeBody != null) 7 else if (recoveryBody != null) 6 else 2, authority.serverOrigin, authority.accountId, authority.loginGeneration, body, CompanionJournalPhase.Prepared,
            originalAuthSessionId = authority.serverAuthSessionId?.let(::WireUuid),
            originalDeviceSessionId = authority.controllerDeviceSessionId?.let(::WireUuid),
            originalClientDeviceId = authority.controllerClientDeviceId?.let(::WireUuid), channelRecoveryJson = recoveryBody,
            selectedReceiverDeviceSessionId = receiver?.deviceSessionId?.let(::WireUuid), queueReturnResumeJson = queueResumeBody,
            queuedPlaybackRecoveryJson = queuedRecoveryBody, transferRecoveryJson = transferRecoveryBody, playbackRecoveryJson = playbackRecoveryBody, separatePlaybackJson = separateBody))
    }
    internal fun transition(authority: CompanionAuthority, id: WireUuid, phase: CompanionJournalPhase,
                            receipt: CommandReceipt? = null): CompanionJournalState = synchronized(lock) {
        val file = path(authority, id)
        val old = read(file, authority)
        require(old.kind == CompanionJournalKind.Command)
        val original = connectedJson.decodeFromString<SubmitCommand>(old.requestJson)
        require(original.operationId == id)
        if (receipt != null && (receipt.version != 1 || receipt.sequence < 1 || receipt.operationId != id ||
                receipt.expected != original.expected || receipt.action != original.action)) throw CompanionJournalConflict()
        val next = merge(old, phase, receipt)
        if (next != old) write(file, next)
        CompanionJournalState(next.phase, next.receipt)
    }
    private fun merge(old: JournalRecord, phase: CompanionJournalPhase, receipt: CommandReceipt?): JournalRecord {
        val prior = old.receipt
        if (receipt == null) {
            // A transport failure/dispatch callback is not a newer server fact and cannot erase one.
            if (prior != null || old.phase == CompanionJournalPhase.Settled || old.phase == CompanionJournalPhase.Retired) return old
            return if (phase.ordinal > old.phase.ordinal) old.copy(phase = phase) else old
        }
        if (prior != null) {
            if (receipt.sequence < prior.sequence) return old
            if (receipt.sequence == prior.sequence) {
                if (receipt != prior) throw CompanionJournalConflict()
                return old
            }
            // Definitive terminal facts cannot turn back into Pending/Unknown or another outcome.
            if (prior.definiteTerminal() && prior.copy(sequence = receipt.sequence) != receipt) return old
            old.retiredFacts?.targetFailedBeforeEffect?.validateFor(receipt)
            if (prior.executionId != null && receipt.executionId != prior.executionId &&
                !receipt.advancesOrdinaryReplacement(prior) && !receipt.advancesChannelSourceReplacement(prior) && !receipt.advancesChannelNext(prior)) throw CompanionJournalConflict()
        } else if (old.phase == CompanionJournalPhase.Settled) {
            return old // An already definite local rejection cannot be reopened by a delayed reply.
        }
        val nextPhase = if (old.retiredFacts != null) {
            if (receipt.execution in setOf(Execution.Observed, Execution.FailedBeforeEffect)) CompanionJournalPhase.Settled else CompanionJournalPhase.Retired
        } else if (receipt.definiteTerminal()) CompanionJournalPhase.Settled else CompanionJournalPhase.Uncertain
        return old.copy(phase = nextPhase, receipt = receipt, retiredFacts = old.retiredFacts?.copy(
            lastReceipt = receipt,
            effectUnknown = receipt.execution !in setOf(Execution.Observed, Execution.FailedBeforeEffect)))
    }
    /** Factual retirement removes old authority from active command gating, retaining effect uncertainty. */
    internal fun retire(authority: CompanionAuthority, id: WireUuid, facts: RetiredCommandFacts) = synchronized(lock) {
        facts.validate()
        val file = path(authority, id)
        val old = read(file, authority)
        require(old.kind == CompanionJournalKind.Command)
        val original = connectedJson.decodeFromString<SubmitCommand>(old.requestJson)
        if (old.originalAuthSessionId != facts.originalAuthSessionId || facts.endpoint != RecoveredEndpoint.Controller ||
            facts.lastReceipt.operationId != id || facts.lastReceipt.expected != original.expected || facts.lastReceipt.action != original.action)
            throw CompanionJournalConflict()
        val merged = merge(old, CompanionJournalPhase.Uncertain, facts.lastReceipt)
        // Admit the receipt and retirement facts together under the shared storage lock. A delayed
        // packet proves retirement but cannot replace an already admitted newer historical outcome.
        val known = merged.receipt ?: throw CompanionJournalConflict()
        val settled = known.execution in setOf(Execution.Observed, Execution.FailedBeforeEffect)
        val priorTarget = old.retiredFacts?.targetFailedBeforeEffect
        if (priorTarget != null && facts.targetFailedBeforeEffect != null && priorTarget != facts.targetFailedBeforeEffect) throw CompanionJournalConflict()
        val target = priorTarget ?: facts.targetFailedBeforeEffect
        if (target != null) { if (settled) throw CompanionJournalConflict(); target.validateFor(known) }
        val admitted = (merged.retiredFacts?.takeIf { it.lastReceipt == known } ?: facts.copy(
            lastReceipt = known, effectUnknown = !settled)).copy(targetFailedBeforeEffect = target)
        val next = merged.copy(retiredFacts = admitted, phase = if (settled) CompanionJournalPhase.Settled else CompanionJournalPhase.Retired)
        if (next != old) write(file, next)
        admitted
    }
    internal fun recover(authority: CompanionAuthority, includeSettled: Boolean = false): List<RecoveredCompanionCommand> = synchronized(lock) {
        val directory = directory(authority)
        val files = directory.listFiles { f -> f.extension == "json" } ?: emptyArray()
        require(files.size <= 256) { "Companion journal capacity exceeded" }
        files.sortedBy { it.name }.mapNotNull { file ->
            val record = read(file, authority)
            if (record.kind != CompanionJournalKind.Command) return@mapNotNull null
            val request = connectedJson.decodeFromString<SubmitCommand>(record.requestJson)
            require(file.nameWithoutExtension == request.operationId.value)
            recoveredCommand(authority, record, request)
        }.filter { includeSettled || it.phase != CompanionJournalPhase.Settled }
    }
    private fun recoveredCommand(authority: CompanionAuthority, record: JournalRecord, request: SubmitCommand) =
            RecoveredCompanionCommand(request.operationId, authority, record.phase, request, record.originalAuthSessionId,
                record.originalDeviceSessionId, record.originalClientDeviceId, record.receipt, record.retiredFacts, record.channelFacts,
                record.channelRecoveryJson?.let { connectedJson.decodeFromString<SubmitChannelRecovery>(it) }, record.selectedReceiverDeviceSessionId,
                record.queueReturnResumeJson?.let { connectedJson.decodeFromString<SubmitQueueReturnResume>(it) },
                record.queuedPlaybackRecoveryJson?.let { connectedJson.decodeFromString<SubmitQueuedPlaybackRecovery>(it) },
                record.transferRecoveryJson?.let { connectedJson.decodeFromString<SubmitTransferRecovery>(it) },
                record.playbackRecoveryJson?.let { connectedJson.decodeFromString<SubmitPlaybackRecovery>(it) },
                record.separatePlaybackJson?.let { connectedJson.decodeFromString<SubmitSeparatePlayback>(it).also { require(it.command == request && it.acknowledgePreviousOutputMayContinue) } })
    /** Explicit immutable factual lookup, including definite historical failure; no submission constructor. */
    internal fun recoverCommandFacts(authority: CompanionAuthority, id: WireUuid): RecoveredCompanionCommand? = synchronized(lock) {
        val file = path(authority, id)
        if (!file.exists()) return@synchronized null
        val record = read(file, authority)
        if (record.kind != CompanionJournalKind.Command) return@synchronized null
        val request = connectedJson.decodeFromString<SubmitCommand>(record.requestJson)
        require(request.operationId == id)
        recoveredCommand(authority, record, request)
    }
    internal fun recordChannelFacts(authority: CompanionAuthority, original: SubmitCommand, facts: ChannelStartReply.Facts): CommandReceipt = synchronized(lock) {
        require(facts.validFor(original.operationId, original.expected, original.action))
        val file = path(authority, original.operationId); val old = read(file, authority)
        require(old.kind == CompanionJournalKind.Command && connectedJson.decodeFromString<SubmitCommand>(old.requestJson) == original)
        val merged = merge(old, CompanionJournalPhase.Uncertain, facts.receipt)
        val known = requireNotNull(merged.receipt)
        val previous = old.channelFacts?.targetFailedBeforeEffect ?: old.retiredFacts?.targetFailedBeforeEffect
        val incoming = facts.targetFailedBeforeEffect
        if (previous != null && incoming != null && previous != incoming) throw CompanionJournalConflict()
        val target = previous ?: incoming
        val admitted = facts.copy(receipt = known, outcome = if (facts.receipt.sequence < known.sequence) old.channelFacts?.outcome else facts.outcome,
            targetFailedBeforeEffect = target)
        if (!admitted.validFor(original.operationId, original.expected, original.action)) throw CompanionJournalConflict()
        write(file, merged.copy(channelFacts = admitted))
        known
    }
    internal fun prepareChannelRecovery(authority: CompanionAuthority, intent: SubmitChannelRecovery, body: String, receiver: ReceiverKey) = synchronized(lock) {
        require(connectedJson.decodeFromString<SubmitChannelRecovery>(body) == intent)
        prepare(authority, connectedJson.encodeToString(intent.command), intent.command, body, receiver)
    }
    internal fun prepareQueueReturnResume(authority: CompanionAuthority, intent: SubmitQueueReturnResume, body: String, receiver: ReceiverKey) = synchronized(lock) {
        require(connectedJson.decodeFromString<SubmitQueueReturnResume>(body) == intent)
        prepare(authority, connectedJson.encodeToString(intent.command), intent.command, receiver = receiver, queueResumeBody = body)
    }
    internal fun prepareQueuedPlaybackRecovery(authority: CompanionAuthority, intent: SubmitQueuedPlaybackRecovery, body: String, receiver: ReceiverKey) = synchronized(lock) {
        require(connectedJson.decodeFromString<SubmitQueuedPlaybackRecovery>(body) == intent)
        prepare(authority, connectedJson.encodeToString(intent.command), intent.command, receiver = receiver, queuedRecoveryBody = body)
    }
    internal fun prepareTransferRecovery(authority: CompanionAuthority, intent: SubmitTransferRecovery, body: String, receiver: ReceiverKey) = synchronized(lock) {
        require(connectedJson.decodeFromString<SubmitTransferRecovery>(body) == intent)
        prepare(authority, connectedJson.encodeToString(intent.command), intent.command, receiver = receiver, transferRecoveryBody = body)
    }
    internal fun preparePlaybackRecovery(authority: CompanionAuthority, intent: SubmitPlaybackRecovery, body: String, receiver: ReceiverKey) = synchronized(lock) {
        require(connectedJson.decodeFromString<SubmitPlaybackRecovery>(body) == intent)
        prepare(authority, connectedJson.encodeToString(intent.command), intent.command, receiver = receiver, playbackRecoveryBody = body)
    }
    /** Same private store/lock/fsync, distinct receiver-owned kind with no controller grant. */
    internal fun prepareBoundary(authority: CompanionAuthority, receiver: ReceiverKey, original: SubmitQueueBoundary, body: String) = synchronized(lock) {
        require(authority.serverAuthSessionId != null && authority.controllerDeviceSessionId == receiver.deviceSessionId && authority.controllerClientDeviceId != null)
        require(original.expected.fence.incarnation.value == receiver.incarnation && connectedJson.decodeFromString<SubmitQueueBoundary>(body) == original)
        require(original.version == 1 && original.expectedQueueRevision >= 0)
        original.expected.fence.validate(); original.expected.context?.validate(); original.snapshot.validate()
        require(original.snapshot.fence == original.expected.fence && original.snapshot.context == original.expected.context && original.snapshot.reachesExpectedCursor(original.expected.snapshotSequence))
        val issued = java.time.Instant.parse(original.issuedAt); val expires = java.time.Instant.parse(original.expiresAt)
        require(expires > issued)
        val file = path(authority, original.operationId)
        require(!file.exists()) { "Boundary operation already captured; use original facts" }
        require((file.parentFile!!.listFiles { it.extension == "json" }?.size ?: 0) < 256)
        write(file, JournalRecord(3, authority.serverOrigin, authority.accountId, authority.loginGeneration, body, CompanionJournalPhase.Prepared,
            originalAuthSessionId = WireUuid(authority.serverAuthSessionId), originalDeviceSessionId = WireUuid(receiver.deviceSessionId),
            originalClientDeviceId = WireUuid(authority.controllerClientDeviceId), kind = CompanionJournalKind.QueueBoundary,
            receiverIncarnation = WireUuid(receiver.incarnation)))
    }
    internal fun boundaryTransition(authority: CompanionAuthority, id: WireUuid, phase: CompanionJournalPhase,
                                    receipt: QueueBoundaryReceipt? = null): QueueBoundaryReceipt? = synchronized(lock) {
        val file = path(authority, id); val old = read(file, authority)
        require(old.kind == CompanionJournalKind.QueueBoundary)
        val request = connectedJson.decodeFromString<SubmitQueueBoundary>(old.requestJson)
        require(request.operationId == id)
        receipt?.validateFor(request)
        val prior = old.boundaryReceipt
        if (receipt == null) {
            if (prior == null && phase.ordinal > old.phase.ordinal) write(file, old.copy(phase = phase))
            return@synchronized prior
        }
        val next = mergeBoundary(old, request, receipt)
        if (next != old) write(file, next)
        next.boundaryReceipt
    }
    private fun mergeBoundary(old: JournalRecord, request: SubmitQueueBoundary, receipt: QueueBoundaryReceipt): JournalRecord {
        receipt.validateFor(request)
        val prior = old.boundaryReceipt
        if (prior != null) {
            if (receipt.sequence < prior.sequence) return old
            if (receipt.sequence == prior.sequence) { if (receipt != prior) throw CompanionJournalConflict(); return old }
            if (prior.eofAccepted && !receipt.eofAccepted) throw CompanionJournalConflict()
            if (prior.choice != receipt.choice || (prior.executionId != null && prior.executionId != receipt.executionId)) throw CompanionJournalConflict()
            if (prior.observed != null && receipt.observed != prior.observed) throw CompanionJournalConflict()
        }
        val priorFailure = prior?.targetFailedBeforeEffect
        if (priorFailure != null && receipt.targetFailedBeforeEffect != null && receipt.targetFailedBeforeEffect != priorFailure) throw CompanionJournalConflict()
        val admitted = if (priorFailure != null && receipt.targetFailedBeforeEffect == null) receipt.copy(targetFailedBeforeEffect = priorFailure) else receipt
        admitted.validateFor(request)
        val preparation = old.boundaryPreparationJson?.let { connectedJson.decodeFromString<PrepareQueueBoundary>(it) }
        if (preparation != null && admitted.targetFailedBeforeEffect?.expected?.let { it != preparation.runtime.fence } == true) throw CompanionJournalConflict()
        // EOF acceptance and later native outcome are separate. Do not infer native settlement here.
        return old.copy(phase = if (old.retiredBoundaryFacts == null) CompanionJournalPhase.Uncertain else CompanionJournalPhase.Retired,
            boundaryReceipt = admitted, retiredBoundaryFacts = old.retiredBoundaryFacts?.copy(lastReceipt = admitted,
                loadEffectUnknown = admitted.executionId != null && admitted.observed == null && admitted.targetFailedBeforeEffect == null))
    }
    /** Monotonic historical facts in the existing store; Runtime retains the physical retirement packet. */
    internal fun retireBoundary(authority: CompanionAuthority, original: RecoveredCompanionBoundary,
                                facts: RetiredQueueBoundaryFacts): RetiredQueueBoundaryFacts = synchronized(lock) {
        facts.validateFor(original.original)
        val file = path(authority, original.operationId); val old = read(file, authority)
        require(old.kind == CompanionJournalKind.QueueBoundary && old.originalAuthSessionId == facts.originalAuthSessionId)
        val request = connectedJson.decodeFromString<SubmitQueueBoundary>(old.requestJson)
        if (request != original.original) throw CompanionJournalConflict()
        val merged = mergeBoundary(old, request, facts.lastReceipt)
        val known = merged.boundaryReceipt ?: throw CompanionJournalConflict()
        val prior = merged.retiredBoundaryFacts
        if (prior?.retirementRequestId != null && facts.retirementRequestId != null &&
            (prior.retirementRequestId != facts.retirementRequestId || prior.witnessId != facts.witnessId)) throw CompanionJournalConflict()
        val queue = if (prior != null && prior.queue.revision > facts.queue.revision) prior.queue else facts.queue
        if (prior != null && prior.queue.revision == facts.queue.revision &&
            (prior.queue.entries != facts.queue.entries || prior.queue.continuation != facts.queue.continuation)) throw CompanionJournalConflict()
        val admitted = facts.copy(lastReceipt = known, queue = queue,
            loadEffectUnknown = known.executionId != null && known.observed == null && known.targetFailedBeforeEffect == null,
            retirementRequestId = prior?.retirementRequestId ?: facts.retirementRequestId, witnessId = prior?.witnessId ?: facts.witnessId)
        admitted.validateFor(original.original)
        write(file, merged.copy(retiredBoundaryFacts = admitted, phase = CompanionJournalPhase.Retired))
        admitted
    }
    /** Exact second request in the SAME store, before its first POST; no replacement or cold remint. */
    internal fun prepareBoundaryRuntime(authority: CompanionAuthority, id: WireUuid, body: String, packet: PrepareQueueBoundary) = synchronized(lock) {
        val file = path(authority, id); val old = read(file, authority)
        require(old.kind == CompanionJournalKind.QueueBoundary && old.originalAuthSessionId?.value == authority.serverAuthSessionId &&
            old.originalDeviceSessionId?.value == authority.controllerDeviceSessionId && old.originalClientDeviceId?.value == authority.controllerClientDeviceId)
        val original = connectedJson.decodeFromString<SubmitQueueBoundary>(old.requestJson)
        require(connectedJson.decodeFromString<PrepareQueueBoundary>(body) == packet && packet.validFor(original))
        require(old.boundaryReceipt?.eofAccepted == true && old.boundaryReceipt.state == QueueBoundaryState.Selected && old.boundaryPreparationJson == null)
        write(file, old.copy(schema = 4, boundaryPreparationJson = body, phase = CompanionJournalPhase.DispatchIntent))
    }
    internal fun recoverBoundaries(authority: CompanionAuthority): List<RecoveredCompanionBoundary> = synchronized(lock) {
        val files = directory(authority).listFiles { it.extension == "json" } ?: emptyArray()
        require(files.size <= 256)
        files.sortedBy { it.name }.mapNotNull { file ->
            val record = read(file, authority)
            if (record.kind != CompanionJournalKind.QueueBoundary) return@mapNotNull null
            val request = connectedJson.decodeFromString<SubmitQueueBoundary>(record.requestJson)
            require(file.nameWithoutExtension == request.operationId.value)
            RecoveredCompanionBoundary(request.operationId, authority, requireNotNull(record.originalAuthSessionId), requireNotNull(record.originalClientDeviceId),
                ReceiverKey(requireNotNull(record.originalDeviceSessionId).value, requireNotNull(record.receiverIncarnation).value),
                record.phase, request, record.requestJson, record.boundaryReceipt,
                record.boundaryPreparationJson?.let { connectedJson.decodeFromString<PrepareQueueBoundary>(it) }, record.boundaryPreparationJson,
                record.retiredBoundaryFacts)
        }
    }
    internal fun prepareTransfer(authority: CompanionAuthority, request: SubmitTransfer, body: String,
        source: ReceiverKey? = null, destination: ReceiverKey? = null, reliableBody: String? = null) = synchronized(lock) {
        request.validate()
        if (reliableBody != null) require(connectedJson.decodeFromString<SubmitReliableTransfer>(reliableBody).also { it.validate() }.transfer == request)
        require((request.version == 2) == (reliableBody != null))
        require(connectedJson.decodeFromString<SubmitTransfer>(body) == request && authority.serverAuthSessionId != null &&
            authority.controllerDeviceSessionId != null && authority.controllerClientDeviceId != null)
        val file = path(authority, request.operationId)
        require(!file.exists() && (file.parentFile!!.listFiles { it.extension == "json" }?.size ?: 0) < 256)
        require((source == null) == (destination == null))
        require(source == null || source.incarnation == request.source.expected.fence.incarnation.value)
        require(destination == null || destination.incarnation == request.destination.expected.fence.incarnation.value)
        write(file, JournalRecord(if (reliableBody != null) 11 else if (source == null) 5 else 9, authority.serverOrigin, authority.accountId, authority.loginGeneration, body, CompanionJournalPhase.Prepared,
            originalAuthSessionId = WireUuid(authority.serverAuthSessionId), originalDeviceSessionId = WireUuid(authority.controllerDeviceSessionId),
            originalClientDeviceId = WireUuid(authority.controllerClientDeviceId), kind = CompanionJournalKind.Transfer,
            transferSourceDeviceSessionId = source?.deviceSessionId?.let(::WireUuid), transferDestinationDeviceSessionId = destination?.deviceSessionId?.let(::WireUuid), reliableTransferJson = reliableBody))
    }
    internal fun transferTransition(authority: CompanionAuthority, id: WireUuid, phase: CompanionJournalPhase,
                                    receipt: TransferReceipt? = null): TransferReceipt? = synchronized(lock) {
        val file = path(authority, id); val old = read(file, authority)
        require(old.kind == CompanionJournalKind.Transfer)
        val request = connectedJson.decodeFromString<SubmitTransfer>(old.requestJson)
        require(request.operationId == id)
        if (receipt == null) {
            if (old.transferReceipt == null && phase.ordinal > old.phase.ordinal) write(file, old.copy(phase = phase))
            return@synchronized old.transferReceipt
        }
        // A delayed reply cannot reopen a definite pre-effect rejection.
        if (old.phase == CompanionJournalPhase.Settled && old.transferReceipt == null) throw CompanionJournalConflict()
        val known = mergeTransferReceipt(request, old.transferReceipt, receipt)
        val nextPhase = if (old.phase == CompanionJournalPhase.Retired || old.retiredTransferFacts != null || known.controllerAuthorityRetired()) CompanionJournalPhase.Retired else if (
            known.state in setOf(TransferState.DestinationStarted, TransferState.Cancelled) ||
            known.state == TransferState.Expired && known.sourceExecutionId == null) CompanionJournalPhase.Settled else CompanionJournalPhase.Uncertain
        write(file, old.copy(transferReceipt = known, phase = nextPhase,
            retiredTransferFacts = old.retiredTransferFacts?.copy(receipt = known,
                destinationLoadEffectUnknown = known.destinationExecutionId != null && known.observed == null && known.targetFailedBeforeEffect == null)))
        known
    }
    internal fun retireTransfer(authority: CompanionAuthority, original: RecoveredCompanionTransfer,
                                facts: RetiredTransferFacts): RetiredTransferFacts = synchronized(lock) {
        facts.validateFor(original.original)
        val file = path(authority, original.operationId); val old = read(file, authority)
        require(old.kind == CompanionJournalKind.Transfer && old.originalAuthSessionId == facts.originalAuthSessionId && facts.endpoint == TransferEndpointRole.Controller)
        val request = connectedJson.decodeFromString<SubmitTransfer>(old.requestJson)
        if (request != original.original) throw CompanionJournalConflict()
        val known = mergeTransferReceipt(request, old.transferReceipt, facts.receipt)
        val prior = old.retiredTransferFacts
        val sourceUnknown = when {
            prior != null && facts.receipt.sequence < prior.receipt.sequence -> prior.sourcePauseEffectUnknown
            prior != null && facts.receipt.sequence == prior.receipt.sequence -> {
                if (prior.sourcePauseEffectUnknown != facts.sourcePauseEffectUnknown) throw CompanionJournalConflict()
                prior.sourcePauseEffectUnknown
            }
            else -> facts.sourcePauseEffectUnknown
        }
        fun queue(previous: QueueSnapshot?, incoming: QueueSnapshot): QueueSnapshot {
            if (previous == null) return incoming
            if (previous.revision > incoming.revision) return previous
            if (previous.revision == incoming.revision && (previous.entries != incoming.entries || previous.continuation != incoming.continuation)) throw CompanionJournalConflict()
            return incoming
        }
        fun witness(previous: WireUuid?, incoming: WireUuid?): WireUuid? {
            if (previous != null && incoming != null && previous != incoming) throw CompanionJournalConflict()
            return previous ?: incoming
        }
        val admitted = facts.copy(receipt = known, sourceQueue = queue(prior?.sourceQueue, facts.sourceQueue),
            destinationQueue = queue(prior?.destinationQueue, facts.destinationQueue),
            sourcePauseEffectUnknown = sourceUnknown && known.sourceFailedBeforeEffect == null && !known.ownershipCommitted,
            destinationLoadEffectUnknown = known.destinationExecutionId != null && known.observed == null && known.targetFailedBeforeEffect == null,
            sourceRetirementWitnessId = witness(prior?.sourceRetirementWitnessId, facts.sourceRetirementWitnessId),
            destinationRetirementWitnessId = witness(prior?.destinationRetirementWitnessId, facts.destinationRetirementWitnessId))
        admitted.validateFor(request)
        write(file, old.copy(transferReceipt = known, retiredTransferFacts = admitted, phase = CompanionJournalPhase.Retired))
        admitted
    }
    internal fun recoverTransfers(authority: CompanionAuthority): List<RecoveredCompanionTransfer> = synchronized(lock) {
        val files = directory(authority).listFiles { it.extension == "json" } ?: emptyArray()
        require(files.size <= 256)
        files.sortedBy { it.name }.mapNotNull { file ->
            val record = read(file, authority)
            if (record.kind != CompanionJournalKind.Transfer) return@mapNotNull null
            val request = connectedJson.decodeFromString<SubmitTransfer>(record.requestJson)
            require(file.nameWithoutExtension == request.operationId.value)
            RecoveredCompanionTransfer(authority, request, requireNotNull(record.originalAuthSessionId), requireNotNull(record.originalDeviceSessionId),
                requireNotNull(record.originalClientDeviceId), record.phase, record.requestJson, record.transferReceipt, record.retiredTransferFacts,
                record.transferSourceDeviceSessionId?.let { ReceiverKey(it.value, request.source.expected.fence.incarnation.value) },
                record.transferDestinationDeviceSessionId?.let { ReceiverKey(it.value, request.destination.expected.fence.incarnation.value) },
                record.reliableTransferJson?.let { connectedJson.decodeFromString<SubmitReliableTransfer>(it).also { it.validate(); require(it.transfer == request) } }, record.reliableTransferJson)
        }
    }
    private fun directory(authority: CompanionAuthority): File {
        val stable = authority.recoveryScope
        val key = listOf(stable.serverOrigin, stable.accountId, stable.loginGeneration).joinToString("\n")
        val digest = MessageDigest.getInstance("SHA-256").digest(key.toByteArray()).joinToString("") { "%02x".format(it) }
        return File(privateRoot, digest)
    }
    private fun path(authority: CompanionAuthority, id: WireUuid) = File(directory(authority), "${id.value}.json")
    private fun read(file: File, authority: CompanionAuthority): JournalRecord {
        require(file.length() in 1..131_072) { "Invalid companion journal" }
        val record = connectedJson.decodeFromString<JournalRecord>(file.readText(Charsets.UTF_8))
        require(record.schema in 1..12 && record.serverOrigin == authority.serverOrigin && record.accountId == authority.accountId &&
            record.loginGeneration == authority.loginGeneration) { "Companion journal scope mismatch" }
        return record
    }
    private companion object { val locks = ConcurrentHashMap<String, Any>() }
    private fun write(file: File, record: JournalRecord) {
        val directory = requireNotNull(file.parentFile)
        check(directory.isDirectory || directory.mkdirs()) { "Companion journal unavailable" }
        val bytes = connectedJson.encodeToString(record).toByteArray(Charsets.UTF_8)
        require(bytes.size <= 131_072) { "Companion journal too large" }
        val temp = File(directory, ".${file.name}.${UUID.randomUUID()}.tmp")
        try {
            FileOutputStream(temp).use { out -> out.write(bytes); out.fd.sync() }
            Files.move(temp.toPath(), file.toPath(), StandardCopyOption.ATOMIC_MOVE, StandardCopyOption.REPLACE_EXISTING)
            FileChannel.open(directory.toPath(), StandardOpenOption.READ).use { it.force(true) }
        } finally { temp.delete() }
    }
}
