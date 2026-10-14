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
) {
    override fun toString() = "RecoveredCompanionCommand(operationId=${operationId.value}, phase=$phase)"
}
@Serializable enum class CompanionJournalPhase { Prepared, DispatchIntent, Uncertain, Settled }
internal data class CompanionJournalState(val phase: CompanionJournalPhase, val receipt: CommandReceipt?)
internal class CompanionJournalConflict : IllegalArgumentException("Conflicting companion receipt")
/** Released Pending -> Expired has no permit/effect. Authorized expiry is Unknown and stays unresolved. */
internal fun CommandReceipt.definiteTerminal(): Boolean = execution in setOf(Execution.Observed, Execution.FailedBeforeEffect,
    Execution.Cancelled, Execution.Superseded) || (execution == Execution.Expired && executionId == null)

@Serializable private data class JournalRecord(val schema: Int, val serverOrigin: String, val accountId: String,
    val loginGeneration: String, val requestJson: String, val phase: CompanionJournalPhase, val receipt: CommandReceipt? = null)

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
        write(file, JournalRecord(1, authority.serverOrigin, authority.accountId, authority.loginGeneration, body, CompanionJournalPhase.Prepared))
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
            if (prior != null || old.phase == CompanionJournalPhase.Settled) return old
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
        return old.copy(phase = if (receipt.definiteTerminal()) CompanionJournalPhase.Settled else CompanionJournalPhase.Uncertain, receipt = receipt)
    }
    internal fun recover(authority: CompanionAuthority): List<RecoveredCompanionCommand> = synchronized(lock) {
        val directory = directory(authority)
        val files = directory.listFiles { f -> f.extension == "json" } ?: emptyArray()
        require(files.size <= 256) { "Companion journal capacity exceeded" }
        files.sortedBy { it.name }.map { file ->
            val record = read(file, authority)
            val request = connectedJson.decodeFromString<SubmitCommand>(record.requestJson)
            require(file.nameWithoutExtension == request.operationId.value)
            RecoveredCompanionCommand(request.operationId, authority, record.phase, request)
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
        require(record.schema == 1 && record.serverOrigin == authority.serverOrigin && record.accountId == authority.accountId &&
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
