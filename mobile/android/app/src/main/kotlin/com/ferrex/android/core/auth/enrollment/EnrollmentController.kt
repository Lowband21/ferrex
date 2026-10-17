package com.ferrex.android.core.auth.enrollment

import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.withContext
import java.time.Instant
import java.util.Base64
import java.util.UUID

/** Commands run in the application owner. A presentation can detach without losing an accepted POST. */
internal class EnrollmentController(
    private val transport: EnrollmentTransport, private val store: EnrollmentStore,
    private val now: () -> Long = System::currentTimeMillis,
    private val derive: (CharArray, ByteArray) -> String = EnrollmentProof::derive,
) {
    @Volatile private var binding: EnrollmentBinding? = null
    @Volatile private var generation = 0L
    private val storageMutex = Mutex()
    private var recovery: EnrollmentRecovery? = null
    private val mutable = MutableStateFlow(EnrollmentState())
    val state = mutable.asStateFlow()
    fun bind(value: EnrollmentBinding?) {
        generation++; binding = value; recovery = null; mutable.value = EnrollmentState()
    }
    private fun current(value: EnrollmentBinding, version: Long) = binding === value && generation == version && value.current()
    suspend fun open(code: String?) {
        val b = binding ?: return; if (state.value.busy) return
        val v = generation
        mutable.value = EnrollmentState(EnrollmentStage.Loading, code = code)
        try {
            val saved = withContext(Dispatchers.IO) { storageMutex.withLock { if (current(b, v)) store.read() else null } }
            if (!current(b, v)) return
            if (saved != null && saved.owner != b.owner) withContext(Dispatchers.IO) { storageMutex.withLock { if (current(b, v)) store.clear() } }
            if (!current(b, v)) return
            recovery = saved?.takeIf { it.owner == b.owner }
            if (saved != null && saved.owner.let { it.origin == b.owner.origin && it.serverId == b.owner.serverId &&
                    it.userId == b.owner.userId && it.localDeviceId == b.owner.localDeviceId && it.keyDigest == b.owner.keyDigest })
                mutable.value = mutable.value.copy(code = code ?: saved.code)
            recovery?.let { mutable.value = mutable.value.copy(code = code ?: it.code) }
        } catch (_: Exception) { if (!current(b, v)) return; fail("Phone enrollment recovery could not be read. Reopen this page after checking device storage."); return }
        readStatus(b, v, recovery?.challengeId)
    }
    suspend fun refresh(plain: Boolean = false) {
        val b = binding ?: return; if (state.value.busy) return
        if (plain && recovery != null && !state.value.receiptMissing) return
        val v = generation; mutable.value = mutable.value.copy(stage = EnrollmentStage.Loading)
        readStatus(b, v, if (plain) null else recovery?.challengeId, plain)
    }
    private suspend fun readStatus(b: EnrollmentBinding, v: Long, id: String?, explicitPlain: Boolean = false) {
        val result = transport.status(b, id)
        if (!current(b, v)) return
        when (result) {
            is EnrollmentResult.Ok -> {
                if (!valid(result.value, b) || id != null && (result.value.operation?.challenge_id != id || result.value.operation.purpose != recovery?.purpose)) {
                    fail("The enrollment response did not match this phone. Reopen TV sign-in."); return
                }
                if (explicitPlain && recovery != null && !clearRecovery(b, v)) return
                publish(result.value, b, v, recovering = id != null)
            }
            is EnrollmentResult.Failed -> failure(result, unknown = id != null)
        }
    }
    suspend fun submit(pin: CharArray, confirmation: CharArray) {
        try {
            val b = binding ?: return
            if (!b.current() || state.value.stage != EnrollmentStage.Ready || recovery != null) return
            val status = state.value.status ?: return
            val v = generation
            val creating = !status.account_has_pin
            val validation = validatePin(pin, confirmation, status, creating)
            if (validation != null) { mutable.value = mutable.value.copy(message = validation); return }
            mutable.value = mutable.value.copy(stage = EnrollmentStage.Submitting, message = null)
            val purpose = if (creating) "create_if_absent" else "verify_existing"
            val issued = transport.challenge(b, purpose)
            if (!current(b, v)) return
            if (issued !is EnrollmentResult.Ok) { failure(issued as EnrollmentResult.Failed); return }
            val challenge = issued.value
            if (!valid(challenge.status, b) || challenge.status.account_has_pin != status.account_has_pin ||
                challenge.status.operation?.let { it.challenge_id != challenge.challenge_id || it.purpose != purpose || it.state != "pending" } != false ||
                runCatching { UUID.fromString(challenge.challenge_id).toString() != challenge.challenge_id || Instant.parse(challenge.expires_at).toEpochMilli() <= now() }.getOrDefault(true)) {
                fail("The PIN or enrollment challenge changed. Refresh phone status before continuing."); return
            }
            val proof = try { withContext(Dispatchers.Default) {
                val salt = Base64.getDecoder().decode(challenge.pin_salt)
                try { derive(pin, salt) } finally { salt.fill(0) }
            } } catch (_: Exception) { if (!current(b, v)) return; fail("This phone could not prepare its PIN proof. Refresh status and try again."); return }
            pin.fill('\u0000'); confirmation.fill('\u0000')
            if (!current(b, v)) return
            if (Instant.parse(challenge.expires_at).toEpochMilli() <= now()) { fail("The enrollment challenge expired. Refresh status to start again."); return }
            val signature = try {
                Base64.getEncoder().encodeToString(b.signer.sign(EnrollmentProof.transcript(challenge.challenge_id, challenge.nonce, b.owner.userId)))
            } catch (_: Exception) { if (!current(b, v)) return; fail("The phone's saved device key could not be used. Reopen TV sign-in after checking device storage."); return }
            if (!current(b, v)) return
            val receipt = EnrollmentRecovery(b.owner, challenge.challenge_id, purpose, state.value.code)
            try { withContext(Dispatchers.IO) { storageMutex.withLock { if (current(b, v)) store.write(receipt) } } }
            catch (_: Exception) { if (!current(b, v)) return; fail("Enrollment was not submitted because its recovery record could not be saved."); return }
            if (!current(b, v)) return
            recovery = receipt
            val result = transport.enroll(b, EnrollmentRequest(b.owner.deviceId, challenge.challenge_id, proof, signature))
            if (!current(b, v)) return
            when (result) {
                is EnrollmentResult.Ok -> {
                    if (!valid(result.value, b) || result.value.operation?.challenge_id != receipt.challengeId || result.value.operation.purpose != purpose) {
                        mutable.value = mutable.value.copy(stage = EnrollmentStage.Unknown, message = "The result could not be confirmed. Check this enrollment's status before another attempt.")
                    } else publish(result.value, b, v, recovering = true)
                }
                is EnrollmentResult.Failed -> failure(result, unknown = true)
            }
        } finally { pin.fill('\u0000'); confirmation.fill('\u0000') }
    }
    private fun valid(s: EnrollmentStatus, b: EnrollmentBinding): Boolean = s.server_id == b.owner.serverId && s.user_id == b.owner.userId &&
        s.session_id == b.owner.sessionId && s.device_id == b.owner.deviceId && s.remaining_attempts in 0..255 &&
        s.pin_policy.minLength in 1..128 && s.pin_policy.maxLength in s.pin_policy.minLength..128 &&
        (s.locked_until == null || runCatching { Instant.parse(s.locked_until) }.isSuccess)
    private suspend fun publish(s: EnrollmentStatus, b: EnrollmentBinding, v: Long, recovering: Boolean) {
        val op = s.operation
        if (recovering && op?.state !in setOf("pending", "succeeded", "pin_invalid", "locked", "pin_state_changed", "expired", "proof_invalid")) {
            mutable.value = mutable.value.copy(stage = EnrollmentStage.Unknown, message = "This enrollment result is not understood. Check its status again."); return
        }
        if (s.trusted) {
            if (!clearRecovery(b, v)) return
            mutable.value = mutable.value.copy(stage = EnrollmentStage.Trusted, status = s, message = null); return
        }
        if (recovering && op?.state == "pending") {
            mutable.value = mutable.value.copy(stage = EnrollmentStage.Unknown, status = s, message = "The server has not confirmed this attempt yet. Check status; the PIN will not be submitted again."); return
        }
        if (!clearRecovery(b, v)) return
        val message = when (op?.state) {
            "pin_invalid" -> "That PIN was not accepted. ${s.remaining_attempts} attempts remain."
            "locked" -> "PIN attempts are locked. Refresh status after ${s.locked_until ?: "the lockout ends"}."
            "pin_state_changed" -> "The account PIN changed while this phone was enrolling. Review the current PIN setup before continuing."
            "expired" -> "The enrollment challenge expired. Enter the PIN again to start a new attempt."
            "proof_invalid" -> "The device proof was not accepted. Refresh status before another attempt."
            "succeeded" -> "This enrollment completed, but this phone is no longer trusted. Refresh its status before continuing."
            else -> null
        }
        mutable.value = mutable.value.copy(stage = EnrollmentStage.Ready, status = s, message = message, receiptMissing = false)
    }
    private suspend fun clearRecovery(b: EnrollmentBinding, v: Long): Boolean = try {
        withContext(Dispatchers.IO) { storageMutex.withLock { if (current(b, v)) store.clear() } }; if (current(b, v)) { recovery = null; true } else false
    } catch (_: Exception) { if (current(b, v)) fail("The enrollment result could not be saved. Reopen this page to check its status."); false }
    private fun failure(result: EnrollmentResult.Failed, unknown: Boolean = false) {
        if (result.stale) { fail("The account or server changed. Reopen TV sign-in."); return }
        if (unknown && result.status in setOf(401, 403)) {
            mutable.value = mutable.value.copy(stage = EnrollmentStage.Password,
                message = "The earlier attempt cannot be checked in this session. Verify your password, then check this phone's current enrollment. The PIN will not be sent again automatically.")
            return
        }
        if (unknown) {
            mutable.value = mutable.value.copy(stage = EnrollmentStage.Unknown, receiptMissing = result.status == 404, message = if (result.status == 404)
                "The earlier enrollment receipt is unavailable. Refresh phone status before deciding whether to try again."
                else "The enrollment result is unknown. Check status before another PIN attempt.")
            return
        }
        when (result.status) {
            401, 403 -> mutable.value = mutable.value.copy(stage = EnrollmentStage.Password,
                message = "Verify your password and register this phone's device key before enrolling it.")
            404 -> fail("This server does not provide phone enrollment yet.")
            409 -> fail("The account PIN changed. Refresh phone status and review the current setup.")
            429 -> fail("Too many enrollment requests. Wait before refreshing phone status.")
            else -> fail("Phone enrollment could not be reached. Check your connection and refresh status.")
        }
    }
    private fun fail(message: String) { mutable.value = mutable.value.copy(stage = EnrollmentStage.Unavailable, message = message) }
    private fun validatePin(pin: CharArray, confirm: CharArray, s: EnrollmentStatus, creating: Boolean): String? {
        if (s.locked_until?.let { Instant.parse(it).toEpochMilli() > now() } == true || s.remaining_attempts == 0)
            return "PIN attempts are locked. Refresh phone status after the lockout ends."
        if (pin.isEmpty() || pin.size > 128) return "Enter your account PIN."
        if (!creating) return null
        if (!pin.contentEquals(confirm)) return "The PINs do not match."
        val p = s.pin_policy
        if (pin.size !in p.minLength..p.maxLength) return "Use ${p.minLength}–${p.maxLength} characters for the account PIN."
        if (p.requireNumeric && pin.any { it !in '0'..'9' }) return "Use digits only for this account PIN."
        if (p.rejectRepeatedDigits && p.maxConsecutiveIdentical > 0) {
            var run = 1
            for (i in 1 until pin.size) { run = if (pin[i] == pin[i - 1]) run + 1 else 1; if (run > p.maxConsecutiveIdentical) return "Avoid repeated consecutive digits." }
        }
        if (p.rejectSequentialDigits && pin.size > 1 && ((1 until pin.size).all { pin[it] - pin[it - 1] == 1 } || (1 until pin.size).all { pin[it] - pin[it - 1] == -1 }))
            return "Choose a PIN without sequential digits."
        return null
    }
}
