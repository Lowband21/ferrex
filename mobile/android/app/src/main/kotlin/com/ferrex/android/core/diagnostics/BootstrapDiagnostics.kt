package com.ferrex.android.core.diagnostics

import android.util.Log
import com.ferrex.android.BuildConfig
import java.util.Locale

/** Fixed values only. Diagnostic entry points accept no message, body, identity or credential string. */
internal object BootstrapDiagnostics {
    enum class Flag { Yes, No, NotEvaluated }
    private enum class Channel(val limit: Int) { Gate(64) }
    private data class Budget(var remaining: Int, var previous: String? = null)
    private val budgets = Channel.entries.associateWith { Budget(it.limit) }
    private val wordBoundary = Regex("(?<=[a-z])(?=[A-Z])")
    val enabled: Boolean get() = BuildConfig.DEBUG

    fun flag(value: Boolean) = if (value) Flag.Yes else Flag.No
    private fun wire(value: Enum<*>) = value.name.replace(wordBoundary, "_").lowercase(Locale.ROOT)

    private fun emit(channel: Channel, projection: String) {
        if (!enabled) return
        // Diagnostics cannot replace the production decision, exception or cancellation.
        runCatching {
            synchronized(budgets) {
                val budget = budgets.getValue(channel)
                if (budget.remaining > 0 && budget.previous != projection) {
                    budget.remaining--
                    budget.previous = projection
                    Log.i("FerrexContentAccess", "channel=${BootstrapDiagnostics.wire(channel)} $projection")
                }
            }
        }
    }

    class GateProbe(snapshotPresent: Boolean) {
        private val present = flag(snapshotPresent)
        var emissionCurrent = Flag.NotEvaluated
        var serverMatches = Flag.NotEvaluated
        var userMatches = Flag.NotEvaluated
        var accountMatches = Flag.NotEvaluated
        fun emit(homeAdmitted: Boolean) {
            if (!enabled) return
            runCatching {
                BootstrapDiagnostics.emit(Channel.Gate, "snapshot_present=${BootstrapDiagnostics.wire(present)} collected_emission_current=${BootstrapDiagnostics.wire(emissionCurrent)} " +
                    "canonical_server_matches=${BootstrapDiagnostics.wire(serverMatches)} user_matches=${BootstrapDiagnostics.wire(userMatches)} " +
                    "account_matches=${BootstrapDiagnostics.wire(accountMatches)} home_admitted=${BootstrapDiagnostics.wire(flag(homeAdmitted))}")
            }
        }
    }
    fun gateProbe(snapshotPresent: Boolean): GateProbe? = if (enabled) GateProbe(snapshotPresent) else null
}
