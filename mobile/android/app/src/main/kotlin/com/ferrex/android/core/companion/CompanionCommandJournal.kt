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
) {
    override fun toString() = "RecoveredCompanionCommand(operationId=${operationId.value}, phase=$phase)"
}
@Serializable enum class CompanionJournalPhase { Prepared, DispatchIntent, Uncertain, Retired, Settled }
internal data class CompanionJournalState(val phase: CompanionJournalPhase, val receipt: CommandReceipt?)
internal class CompanionJournalConflict : IllegalArgumentException("Conflicting companion receipt")
/** Released Pending -> Expired has no permit/effect. Authorized expiry is Unknown and stays unresolved. */
internal fun CommandReceipt.definiteTerminal(): Boolean = execution in setOf(Execution.Observed, Execution.FailedBeforeEffect,
    Execution.Cancelled, Execution.Superseded) || (execution == Execution.Expired && executionId == null)

@Serializable private data class JournalRecord(val schema: Int, val serverOrigin: String, val accountId: String,
    val loginGeneration: String, val requestJson: String, val phase: CompanionJournalPhase, val receipt: CommandReceipt? = null,
    val originalAuthSessionId: WireUuid? = null, val originalDeviceSessionId: WireUuid? = null,
    val originalClientDeviceId: WireUuid? = null, val retiredFacts: RetiredCommandFacts? = null)

/** One service writer, private app storage supplied by Foundation. Never contains credentials. */
class CompanionCommandJournal(private val privateRoot: File) {
    // Same-login client replacement can briefly overlap the previous writer. Share its read/merge/
    // atomic-write lock by canonical storage root, including across journal instances.
    private val lock by lazy { locks.computeIfAbsent(privateRoot.canonicalPath) { Any() } }
    internal fun prepare(authority: CompanionAuthority, body: String, request: SubmitCommand) = synchronized(lock) {
        val file = path(authority, request.operationId)
        require(!file.exists()) { "Operation already journaled" }
        val entries = file.parentFile!!.listFiles { f -> f.extension == "json" } ?: emptyArray()
        require(entries.size < 256) { "Companion journal capacity reached" }
        write(file, JournalRecord(2, authority.serverOrigin, authority.accountId, authority.loginGeneration, body, CompanionJournalPhase.Prepared,
            originalAuthSessionId = authority.serverAuthSessionId?.let(::WireUuid),
            originalDeviceSessionId = authority.controllerDeviceSessionId?.let(::WireUuid),
            originalClientDeviceId = authority.controllerClientDeviceId?.let(::WireUuid)))
    }
    internal fun transition(authority: CompanionAuthority, id: WireUuid, phase: CompanionJournalPhase,
                            receipt: CommandReceipt? = null): CompanionJournalState = synchronized(lock) {
        val file = path(authority, id)
        val old = read(file, authority)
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
            if (prior.executionId != null && receipt.executionId != prior.executionId) throw CompanionJournalConflict()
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
        val original = connectedJson.decodeFromString<SubmitCommand>(old.requestJson)
        if (old.originalAuthSessionId != facts.originalAuthSessionId || facts.endpoint != RecoveredEndpoint.Controller ||
            facts.lastReceipt.operationId != id || facts.lastReceipt.expected != original.expected || facts.lastReceipt.action != original.action)
            throw CompanionJournalConflict()
        val merged = merge(old, CompanionJournalPhase.Uncertain, facts.lastReceipt)
        // Admit the receipt and retirement facts together under the shared storage lock. A delayed
        // packet proves retirement but cannot replace an already admitted newer historical outcome.
        val known = merged.receipt ?: throw CompanionJournalConflict()
        val settled = known.execution in setOf(Execution.Observed, Execution.FailedBeforeEffect)
        val admitted = merged.retiredFacts?.takeIf { it.lastReceipt == known } ?: facts.copy(
            lastReceipt = known, effectUnknown = !settled)
        val next = merged.copy(retiredFacts = admitted, phase = if (settled) CompanionJournalPhase.Settled else CompanionJournalPhase.Retired)
        if (next != old) write(file, next)
        admitted
    }
    internal fun recover(authority: CompanionAuthority): List<RecoveredCompanionCommand> = synchronized(lock) {
        val directory = directory(authority)
        val files = directory.listFiles { f -> f.extension == "json" } ?: emptyArray()
        require(files.size <= 256) { "Companion journal capacity exceeded" }
        files.sortedBy { it.name }.map { file ->
            val record = read(file, authority)
            val request = connectedJson.decodeFromString<SubmitCommand>(record.requestJson)
            require(file.nameWithoutExtension == request.operationId.value)
            RecoveredCompanionCommand(request.operationId, authority, record.phase, request, record.originalAuthSessionId,
                record.originalDeviceSessionId, record.originalClientDeviceId, record.receipt, record.retiredFacts)
        }.filter { it.phase != CompanionJournalPhase.Settled }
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
        require(record.schema in 1..2 && record.serverOrigin == authority.serverOrigin && record.accountId == authority.accountId &&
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
