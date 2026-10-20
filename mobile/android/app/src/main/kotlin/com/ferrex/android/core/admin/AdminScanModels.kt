package com.ferrex.android.core.admin

import kotlinx.serialization.Serializable
import java.util.UUID

/** Exact admin-scoped mapping of scan recovery contract v1; no shared API codec change. */
@Serializable internal data class AdminScanCapabilities(
    val version: Int,
    val durable_run_status: Boolean = false,
    val durable_start_commands: Boolean = false,
    val start_command_replay: Boolean = false,
    val library_active_runs: Boolean = false,
) { val supported get() = version == 1 && durable_run_status && durable_start_commands }
@Serializable internal data class AdminDurableRun(
    val scan_id: String, val library_id: String, val mode: String, val correlation_id: String,
    val status: String, val sequence: Long, val completed_items: Long, val total_items: Long,
    val retrying_items: Long, val dead_lettered_items: Long,
    val started_at: String, val updated_at: String, val terminal_at: String? = null, val last_error: String? = null,
) {
    fun validateScope(library: String, expectedScan: String? = null) {
        if (library_id != library || expectedScan?.let { it != scan_id } == true || mode !in setOf("manual", "maintenance", "resume") ||
            !scanUuid(scan_id) || !scanUuid(correlation_id) || status !in scanLifecycles ||
            sequence < 0 || completed_items < 0 || total_items < 0 || retrying_items < 0 || dead_lettered_items < 0 ||
            (status in scanTerminals && terminal_at == null)) throw AdminFailure(null, "The durable scan response names a different or invalid run.")
    }
    fun validate(library: String, expectedScan: String? = null) {
        validateScope(library, expectedScan)
        if (mode != "manual") throw AdminFailure(null, "The response names a different scan mode.")
    }
    fun observation() = AdminScanStatus(scan_id, correlation_id, status, sequence, completed_items, total_items, dead_lettered_items)
}
@Serializable internal data class AdminDurableAdmission(
    val scan_id: String, val correlation_id: String, val status: String,
    val mode: String, val idempotency_key: String, val run_key: String, val disposition: String,
) {
    fun validate() {
        if (!scanUuid(scan_id) || !scanUuid(correlation_id) || mode != "manual" ||
            status !in scanLifecycles || disposition !in setOf("created", "reused")) {
            throw AdminFailure(null, "Unexpected manual scan admission.")
        }
    }
}
@Serializable internal data class AdminScanCommand(
    val command_id: String, val library_id: String, val mode: String,
    val admission: AdminDurableAdmission, val run: AdminDurableRun, val admitted_at: String,
) {
    fun validate(library: String, command: String) {
        admission.validate()
        if (command_id != command || library_id != library || mode != "manual" || admission.mode != "manual" ||
            admission.correlation_id != run.correlation_id || admission.disposition !in setOf("created", "reused") ||
            admission.status !in scanLifecycles) throw AdminFailure(null, "The durable command response does not match the original request.")
        // Neither actual ID is required to equal the caller-private command UUID.
        run.validate(library, admission.scan_id)
    }
}
@Serializable internal data class AdminRunLookup(val version: Int, val run: AdminDurableRun? = null)
@Serializable internal data class AdminActiveRuns(val version: Int, val runs: List<AdminDurableRun>)
@Serializable internal data class AdminCommandLookup(val version: Int, val command: AdminScanCommand? = null)

internal val scanTerminals = setOf("completed", "failed", "canceled")
internal val scanLifecycles = scanTerminals + setOf("pending", "running", "paused")
private fun scanUuid(value: String) = runCatching { UUID.fromString(value).toString() == value.lowercase() && value != "00000000-0000-0000-0000-000000000000" }.getOrDefault(false)
@Serializable internal data class AdminScanOwner(val origin: String, val userId: String)
@Serializable internal data class AdminScanFact(val scanId: String, val canonical: String? = null, val status: String, val sequence: Long, val observedAt: Long)
@Serializable internal data class AdminScanReceipt(
    val commandId: String, val dispatched: Boolean = false,
    val acceptedId: String? = null, val canonical: String? = null, val disposition: String? = null,
    val terminal: AdminScanFact? = null, val previous: List<AdminScanReceipt> = emptyList(),
) {
    fun retain() = copy(previous = emptyList())
}
internal data class AdminScanStatus(
    val scanId: String, val canonical: String?, val status: String, val sequence: Long = 0,
    val completed: Long? = null, val total: Long? = null, val failed: Long? = null,
) { fun fact() = AdminScanFact(scanId, canonical, status, sequence, System.currentTimeMillis()) }
internal enum class AdminScanConsent { First, Terminal, KeepUnresolved }
internal data class AdminScanObservation(
    val receipt: AdminScanReceipt?, val run: AdminScanStatus? = null, val savedTerminal: Boolean = false,
    val checked: Boolean = false, val active: Boolean? = null,
    val previous: Map<String, AdminScanStatus> = emptyMap(),
) {
    val consent: AdminScanConsent? get() {
        if (!checked || active != false) return null
        return when {
            receipt == null -> AdminScanConsent.First
            run?.status in scanTerminals -> AdminScanConsent.Terminal
            receipt.dispatched && run == null -> AdminScanConsent.KeepUnresolved
            else -> null
        }
    }
    companion object {
        fun local(receipt: AdminScanReceipt?): AdminScanObservation {
            val fact = receipt?.terminal
            return AdminScanObservation(receipt, fact?.let { AdminScanStatus(it.scanId, it.canonical, it.status, it.sequence) }, fact != null)
        }
    }
}
internal data class AdminScanTarget(val identity: AdminIdentity, val library: String, val visit: Long, val command: String?)
internal data class AdminScanPreview(val id: String, val target: AdminScanTarget, val observation: AdminScanObservation? = null) {
    val reading get() = observation == null
}
