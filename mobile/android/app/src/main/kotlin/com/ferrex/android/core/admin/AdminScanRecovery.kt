package com.ferrex.android.core.admin

import kotlinx.coroutines.CancellationException
import kotlinx.serialization.json.*
import java.net.URLEncoder
import java.util.UUID

/** Single scan-operation owner; all server reads/writes use the existing auth transport. */
internal class AdminScanRecovery(
    private val transport: AdminTransport,
    private val identity: AdminIdentity,
    private val store: AdminScanReceiptStore,
) {
    private val owner = AdminScanOwner(identity.origin, identity.userId)
    private val json = transport.json
    private fun path(library: String) = "/libraries/${URLEncoder.encode(library, "UTF-8")}"
    suspend fun local(library: String) = AdminScanObservation.local(store.read(owner, library))
    suspend fun migrate(library: String, draft: AdminDraft) {
        val command = draft.text("correlation_id").takeIf { it.isNotBlank() } ?: return
        store.update(owner, library) { current ->
            val legacy = AdminScanReceipt(command, draft.flag("dispatched"), draft.text("scan_id").ifBlank { null })
            when {
                current == null -> legacy
                current.commandId == command -> current.copy(dispatched = current.dispatched || legacy.dispatched, acceptedId = current.acceptedId ?: legacy.acceptedId)
                current.previous.any { it.commandId == command } -> current
                else -> current.copy(previous = current.previous + legacy)
            }
        }
    }
    private suspend fun capabilities(library: String, guard: () -> Unit): AdminScanCapabilities {
        val response = try { transport.read<AdminScanCapabilities>(identity, "${path(library)}/scans:capabilities") }
        catch (e: AdminFailure) { if (e.status == 404) { guard(); return AdminScanCapabilities(0) }; throw e }
        guard()
        if (!response.supported) throw AdminFailure(null, "This server advertises an unsupported scan recovery contract. Original requests and observed facts are retained.")
        return response
    }
    private suspend fun active(library: String, capability: AdminScanCapabilities, guard: () -> Unit): Boolean? {
        try {
            if (capability.supported && capability.library_active_runs) {
                val response = transport.read<AdminActiveRuns>(identity, "${path(library)}/scans:active"); guard()
                if (response.version != 1) return null
                response.runs.forEach { run -> run.validateScope(library); if (run.status in scanTerminals) return null }
                return response.runs.any { it.mode == "manual" }
            }
            val response = transport.request(identity, "/scan/active").objectValue(); guard()
            val rows = response["scans"] as? JsonArray ?: return null
            return rows.any { value -> val row = value.objectValue()
                row.text("library_id") == library && row.text("mode").ifBlank { "manual" } == "manual" && row.text("status") in setOf("pending", "running", "paused") }
        } catch (e: CancellationException) { throw e }
        catch (_: Exception) { guard(); return null }
    }
    private fun legacyStatus(value: JsonElement, library: String, command: String, accepted: String?): AdminScanStatus? {
        val row = value.objectValue(); val scan = row.text("scan_id"); val canonical = row.text("correlation_id").ifBlank { null }
        if (row.text("library_id") != library || row.text("mode").ifBlank { "manual" } != "manual" ||
            !(if (accepted != null) scan == accepted else canonical == command || scan == command) || row.text("status") !in scanLifecycles) return null
        return AdminScanStatus(scan, canonical, row.text("status"), row["sequence"]?.jsonPrimitive?.longOrNull ?: 0,
            row["completed_items"]?.jsonPrimitive?.longOrNull, row["total_items"]?.jsonPrimitive?.longOrNull,
            row["failed_items"]?.jsonPrimitive?.longOrNull)
    }
    private suspend fun resolve(library: String, receipt: AdminScanReceipt, durable: Boolean, guard: () -> Unit): Pair<AdminScanStatus?, String?> {
        if (durable) {
            val document = transport.request(identity, "${path(library)}/scan-commands/${URLEncoder.encode(receipt.commandId, "UTF-8")}").objectValue(); guard()
            if (!document.containsKey("command")) throw AdminFailure(null, "Incomplete durable command response.")
            val response = json.decodeFromJsonElement<AdminCommandLookup>(document)
            if (response.version != 1) throw AdminFailure(null, "Unsupported durable command response version.")
            response.command?.let { command ->
                command.validate(library, receipt.commandId)
                if ((receipt.acceptedId != null && receipt.acceptedId != command.run.scan_id) ||
                    (receipt.canonical != null && receipt.canonical != command.run.correlation_id)) throw AdminFailure(null, "The durable command binding differs from the saved admission.")
                return command.run.observation() to command.admission.disposition
            }
            receipt.acceptedId?.let { scan ->
                val document = transport.request(identity, "${path(library)}/scans/${URLEncoder.encode(scan, "UTF-8")}").objectValue(); guard()
                if (!document.containsKey("run")) throw AdminFailure(null, "Incomplete durable run response.")
                val run = json.decodeFromJsonElement<AdminRunLookup>(document)
                if (run.version != 1) throw AdminFailure(null, "Unsupported durable run response version.")
                run.run?.let { it.validate(library, scan); return it.observation() to null }
            }
            // Null never acquires a caller-private alias from a matching history row.
            return null to null
        }
        val current = transport.request(identity, "/scan/active").objectValue(); guard()
        val history = transport.request(identity, "/scan/history?limit=100").objectValue(); guard()
        val rows = (current["scans"] as? JsonArray ?: throw AdminFailure(null, "Unexpected active scan response.")) +
            (history["history"] as? JsonArray ?: throw AdminFailure(null, "Unexpected scan history response."))
        rows.firstNotNullOfOrNull { legacyStatus(it, library, receipt.commandId, receipt.acceptedId) }?.let { return it to null }
        receipt.acceptedId?.let { scan ->
            val point = try { transport.request(identity, "/scan/progress?scan_id=${URLEncoder.encode(scan, "UTF-8")}").objectValue() }
                catch (e: AdminFailure) { if (e.status == 404 || e.status == 403) { guard(); return null to null }; throw e }
            guard()
            if (point.text("scan_id") != scan) throw AdminFailure(null, "Progress response names a different scan.")
            point["latest"]?.takeUnless { it == JsonNull }?.let { legacyStatus(it, library, receipt.commandId, scan)?.let { result -> return result to null } }
        }
        return null to null
    }
    suspend fun list(library: String, guard: () -> Unit): List<AdminScan> {
        val capability = capabilities(library, guard)
        if (capability.supported && capability.library_active_runs) {
            val response = transport.read<AdminActiveRuns>(identity, "${path(library)}/scans:active"); guard()
            if (response.version != 1) throw AdminFailure(null, "Unsupported active scan response version.")
            return response.runs.map { run ->
                run.validateScope(library)
                if (run.status in scanTerminals) throw AdminFailure(null, "An active scan response contains a terminal run.")
                AdminScan(scan_id = run.scan_id, library_id = run.library_id, correlation_id = run.correlation_id,
                    status = run.status, sequence = run.sequence, completed_items = run.completed_items, total_items = run.total_items,
                    failed_items = run.dead_lettered_items, needs_attention_items = run.dead_lettered_items, started_at = run.started_at)
            }
        }
        val active = transport.read<AdminScans>(identity, "/scan/active").scans; guard()
        val history = transport.request(identity, "/scan/history?limit=100").objectValue(); guard()
        val rows = history["history"] as? JsonArray ?: throw AdminFailure(null, "Unexpected scan history response.")
        return (active + json.decodeFromJsonElement<List<AdminScan>>(rows)).filter { it.library_id == library }.distinctBy { it.scan_id }
    }
    private fun remember(receipt: AdminScanReceipt, run: AdminScanStatus, disposition: String?): AdminScanReceipt {
        if ((receipt.acceptedId != null && receipt.acceptedId != run.scanId) ||
            (receipt.canonical != null && run.canonical != null && receipt.canonical != run.canonical) ||
            receipt.terminal?.let { it.scanId != run.scanId || it.status != run.status } == true) {
            throw AdminFailure(null, "The scan response contradicts the saved run binding or terminal observation. The original evidence is retained.")
        }
        val terminal = if (run.status in scanTerminals) {
            receipt.terminal?.takeIf { it.scanId == run.scanId && it.status == run.status && it.sequence >= run.sequence } ?: run.fact()
        } else receipt.terminal
        return receipt.copy(acceptedId = run.scanId, canonical = run.canonical ?: receipt.canonical,
            disposition = disposition ?: receipt.disposition, terminal = terminal)
    }
    suspend fun check(library: String, guard: () -> Unit, previous: String? = null): AdminScanObservation {
        val original = store.read(owner, library); guard()
        val selected = when {
            previous == null -> original
            else -> original?.previous?.firstOrNull { it.commandId == previous }
                ?: throw AdminFailure(null, "This previous request is no longer selected.")
        }
        val capability = capabilities(library, guard)
        val (run, disposition) = if (selected != null) resolve(library, selected, capability.supported, guard) else null to null
        val running = active(library, capability, guard); guard()
        var updated = original
        if (original != null) updated = store.update(owner, library) { current ->
            val saved = current ?: throw AdminFailure(null, "The saved request changed. Check again.")
            if (saved.commandId != original.commandId) throw AdminFailure(null, "The saved request changed. Check again.")
            if (run == null) saved
            else if (previous == null) remember(saved, run, disposition)
            else saved.copy(previous = saved.previous.map { if (it.commandId == previous) remember(it, run, disposition) else it })
        }
        guard()
        val local = AdminScanObservation.local(updated)
        return if (previous == null) local.copy(run = run ?: local.run, savedTerminal = run == null && local.savedTerminal,
            checked = true, active = running)
        else local.copy(checked = true, active = running, previous = if (run == null) emptyMap() else mapOf(previous to run))
    }
    suspend fun start(library: String, expected: String?, guard: () -> Unit): AdminScanObservation {
        guard()
        val initial = store.update(owner, library) { current ->
            if (current?.commandId != expected) throw AdminFailure(null, "The saved request changed. Check again.")
            current ?: AdminScanReceipt(UUID.randomUUID().toString())
        }; guard()
        val before = check(library, guard)
        if (before.receipt?.commandId != initial.commandId) throw AdminFailure(null, "The saved request changed. Check again.")
        if (before.run != null) return before
        if (initial.dispatched) throw AdminFailure(null, "The original result is unresolved. Check its status; no scan was started.")
        if (before.active == true) throw AdminFailure(null, "A manual scan is active. Check status before another scan.")
        guard()
        store.update(owner, library) { current ->
            val saved = current ?: throw AdminFailure(null, "The saved request changed.")
            if (saved.commandId != initial.commandId || saved.dispatched) throw AdminFailure(null, "This request was already sent. Check its status.")
            saved.copy(dispatched = true)
        }; guard()
        var failure: Exception? = null
        var accepted: AdminDurableAdmission? = null
        try {
            val value = transport.request(identity, "${path(library)}/scans:start", "POST", payload("correlation_id" to initial.commandId)); guard()
            val ack = json.decodeFromJsonElement<AdminDurableAdmission>(value)
            ack.validate()
            store.update(owner, library) { current ->
                val saved = current ?: throw AdminFailure(null, "The saved request changed.")
                if (saved.commandId != initial.commandId) throw AdminFailure(null, "The saved request changed.")
                saved.copy(acceptedId = ack.scan_id, canonical = ack.correlation_id, disposition = ack.disposition)
            }; guard()
            accepted = ack
        } catch (e: CancellationException) { throw e }
        catch (e: Exception) { failure = e }
        try { val result = check(library, guard); if (result.run != null) return result }
        catch (e: CancellationException) { throw e }
        catch (e: Exception) { if (failure == null) failure = e }
        guard()
        accepted?.let { ack ->
            return AdminScanObservation.local(store.read(owner, library)).copy(
                run = AdminScanStatus(ack.scan_id, ack.correlation_id, ack.status), savedTerminal = false)
        }
        throw failure ?: AdminFailure(null, "The original result is unresolved. Check its status. No automatic retry was sent.")
    }
    suspend fun separate(library: String, expected: String?, consent: AdminScanConsent, guard: () -> Unit): AdminScanObservation {
        val before = check(library, guard)
        if (before.receipt?.commandId != expected || !(before.consent == consent ||
            (consent == AdminScanConsent.KeepUnresolved && before.consent == AdminScanConsent.Terminal))) {
            throw AdminFailure(null, "The original request or current scan state changed. Its receipt was preserved; check again.")
        }
        val next = store.update(owner, library) { current ->
            if (current?.commandId != expected) throw AdminFailure(null, "The saved request changed.")
            AdminScanReceipt(UUID.randomUUID().toString(), previous = current?.let { it.previous + it.retain() }.orEmpty())
        }; guard()
        return start(library, next.commandId, guard)
    }
}
