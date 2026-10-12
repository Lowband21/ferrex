package com.ferrex.android.core.diagnostics

import android.util.Log
import com.ferrex.android.BuildConfig
import com.ferrex.android.core.contentaccess.ContentAccessSnapshot
import java.time.Instant
import java.time.Duration
import com.ferrex.android.core.contentaccess.ContentAccessState
import com.ferrex.android.core.contentaccess.VerificationResult
import com.ferrex.android.core.contentaccess.VerificationFailure
import java.util.Locale

/** Fixed values only. Diagnostic entry points accept no message, body, identity or credential string. */
internal object BootstrapDiagnostics {
    enum class Flag { Yes, No, NotEvaluated }
    enum class MonitorOutcome { Response, NoTokenRevoke, HttpRejectedRevoke, SnapshotRejectedRevoke, DecodeFailedRevoke, NonIoFailedRevoke, TransportIoRetained, RequestStaleIgnored, RevisionRegressionIgnored, ScopeReplacementRevoke, ObserveAdmitted, ObserveRefused }
    private enum class Channel(val limit: Int) { Monitor(32), Gate(64) }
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

    data class ClockFlags(
        val current: Flag = Flag.NotEvaluated,
        val timestampsParse: Flag = Flag.NotEvaluated,
        val positiveRevisions: Flag = Flag.NotEvaluated,
        val verifiedNotFuture: Flag = Flag.NotEvaluated,
        val notExpired: Flag = Flag.NotEvaluated,
        val positiveInterval: Flag = Flag.NotEvaluated,
        val intervalAtMost24h: Flag = Flag.NotEvaluated,
    ) {
        internal fun wire() = "snapshot_current=${BootstrapDiagnostics.wire(current)} timestamps_parse=${BootstrapDiagnostics.wire(timestampsParse)} " +
            "positive_revisions=${BootstrapDiagnostics.wire(positiveRevisions)} verified_not_future=${BootstrapDiagnostics.wire(verifiedNotFuture)} " +
            "not_expired=${BootstrapDiagnostics.wire(notExpired)} positive_interval=${BootstrapDiagnostics.wire(positiveInterval)} interval_at_most_24h=${BootstrapDiagnostics.wire(intervalAtMost24h)}"
    }

    /** Re-explains the same immutable timestamps at the exact production-check time; never decides admission. */
    fun clock(snapshot: ContentAccessSnapshot, nowMillis: Long, actualCurrent: Boolean): ClockFlags = runCatching {
        val verified = Instant.parse(snapshot.verifiedAt)
        val expires = Instant.parse(snapshot.expiresAt)
        val interval = Duration.between(verified, expires)
        ClockFlags(flag(actualCurrent), Flag.Yes, flag(snapshot.policyRevision > 0 && snapshot.corpusRevision > 0),
            flag(verified.toEpochMilli() <= nowMillis), flag(nowMillis < expires.toEpochMilli()), flag(!interval.isZero && !interval.isNegative),
            flag(interval <= Duration.ofHours(24)))
    }.getOrElse { ClockFlags(current = flag(actualCurrent), timestampsParse = Flag.No) }

    enum class VerificationProtocol { None, Legacy, V2, Rejected }
    data class VerificationFlags(
        val protocol: VerificationProtocol = VerificationProtocol.None,
        val admitted: Flag = Flag.NotEvaluated,
        val failure: VerificationFailure? = null,
    ) {
        internal fun wire() = "verification_protocol=${BootstrapDiagnostics.wire(protocol)} " +
            "verification_current=${BootstrapDiagnostics.wire(admitted)} " +
            "verification_failure=${failure?.let { BootstrapDiagnostics.wire(it) } ?: "none"}"
    }

    fun verification(result: VerificationResult): VerificationFlags = when (result) {
        is VerificationResult.Accepted -> VerificationFlags(
            if (result.verification.isV2) VerificationProtocol.V2 else VerificationProtocol.Legacy, Flag.Yes)
        is VerificationResult.Rejected -> VerificationFlags(VerificationProtocol.Rejected, Flag.No, result.reason)
    }

    fun gateVerification(state: ContentAccessState, current: Boolean) = VerificationFlags(
        if (state.verification?.isV2 == true) VerificationProtocol.V2 else VerificationProtocol.Legacy, flag(current))

    class MonitorProbe {
        var httpSuccess = Flag.NotEvaluated
        var envelopeDecoded = Flag.NotEvaluated
        var envelopeSuccess = Flag.NotEvaluated
        var snapshotPresent = Flag.NotEvaluated
        var accountMatches = Flag.NotEvaluated
        var clock = ClockFlags()
        var verification = VerificationFlags()
        var activeAuthenticated = Flag.NotEvaluated
        var serverMatches = Flag.NotEvaluated
        var userMatches = Flag.NotEvaluated
        var tokenMatches = Flag.NotEvaluated
        var sessionEpochMatches = Flag.NotEvaluated
        fun emit(outcome: MonitorOutcome) {
            if (!enabled) return
            runCatching {
                BootstrapDiagnostics.emit(Channel.Monitor, "outcome=${BootstrapDiagnostics.wire(outcome)} http_success=${BootstrapDiagnostics.wire(httpSuccess)} " +
                    "envelope_decoded=${BootstrapDiagnostics.wire(envelopeDecoded)} envelope_success=${BootstrapDiagnostics.wire(envelopeSuccess)} " +
                    "snapshot_present=${BootstrapDiagnostics.wire(snapshotPresent)} account_matches=${BootstrapDiagnostics.wire(accountMatches)} ${clock.wire()} ${verification.wire()} " +
                    "active_authenticated=${BootstrapDiagnostics.wire(activeAuthenticated)} server_matches=${BootstrapDiagnostics.wire(serverMatches)} " +
                    "user_matches=${BootstrapDiagnostics.wire(userMatches)} token_matches=${BootstrapDiagnostics.wire(tokenMatches)} session_epoch_matches=${BootstrapDiagnostics.wire(sessionEpochMatches)}")
            }
        }
    }
    fun monitorProbe(): MonitorProbe? = if (enabled) MonitorProbe() else null

    class GateProbe(snapshotPresent: Boolean) {
        private val present = flag(snapshotPresent)
        var emissionCurrent = Flag.NotEvaluated
        var serverMatches = Flag.NotEvaluated
        var userMatches = Flag.NotEvaluated
        var accountMatches = Flag.NotEvaluated
        var clock = ClockFlags()
        var verification = VerificationFlags()
        fun emit(homeAdmitted: Boolean) {
            if (!enabled) return
            runCatching {
                BootstrapDiagnostics.emit(Channel.Gate, "snapshot_present=${BootstrapDiagnostics.wire(present)} collected_emission_current=${BootstrapDiagnostics.wire(emissionCurrent)} " +
                    "canonical_server_matches=${BootstrapDiagnostics.wire(serverMatches)} user_matches=${BootstrapDiagnostics.wire(userMatches)} " +
                    "account_matches=${BootstrapDiagnostics.wire(accountMatches)} ${clock.wire()} ${verification.wire()} home_admitted=${BootstrapDiagnostics.wire(flag(homeAdmitted))}")
            }
        }
    }
    fun gateProbe(snapshotPresent: Boolean): GateProbe? = if (enabled) GateProbe(snapshotPresent) else null
}
