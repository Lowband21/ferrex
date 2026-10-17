package com.ferrex.android.core.auth.enrollment

import com.ferrex.android.core.api.PinPolicy
import com.ferrex.android.core.api.DeviceTrustPolicy
import com.ferrex.android.core.auth.tv.TvProofSigner
import kotlinx.serialization.Serializable

@Serializable internal data class EnrollmentOwner(
    val origin: String, val serverId: String, val userId: String, val sessionId: String,
    val deviceId: String, val localDeviceId: String, val loginGeneration: String,
    val keyDigest: String,
) { override fun toString() = "EnrollmentOwner(redacted)" }
internal class EnrollmentBinding(val owner: EnrollmentOwner, val signer: TvProofSigner, val current: () -> Boolean) {
    override fun toString() = "EnrollmentBinding(redacted)"
}
@Serializable internal data class EnrollmentOperation(val challenge_id: String, val purpose: String, val state: String, val expires_at: String)
@Serializable internal data class EnrollmentStatus(
    val server_id: String, val user_id: String, val session_id: String, val device_id: String,
    val account_has_pin: Boolean, val trusted: Boolean, val remaining_attempts: Int,
    val locked_until: String? = null, val pin_policy: PinPolicy, val device_trust_policy: DeviceTrustPolicy,
    val operation: EnrollmentOperation? = null,
)
@Serializable internal data class EnrollmentChallenge(
    val challenge_id: String, val nonce: String, val pin_salt: String, val expires_at: String, val status: EnrollmentStatus,
) { override fun toString() = "EnrollmentChallenge(redacted)" }
@Serializable internal data class EnrollmentChallengeRequest(val device_id: String, val purpose: String)
@Serializable internal class EnrollmentRequest(val device_id: String, val challenge_id: String, val client_proof: String, val device_signature: String) {
    override fun toString() = "EnrollmentRequest(redacted)"
}
internal sealed interface EnrollmentResult<out T> {
    data class Ok<T>(val value: T) : EnrollmentResult<T>
    data class Failed(val status: Int? = null, val stale: Boolean = false) : EnrollmentResult<Nothing>
}
internal enum class EnrollmentStage { Idle, Loading, Password, Ready, Submitting, Unknown, Unavailable, Trusted }
internal data class EnrollmentState(
    val stage: EnrollmentStage = EnrollmentStage.Idle, val status: EnrollmentStatus? = null,
    val message: String? = null, val code: String? = null, val receiptMissing: Boolean = false,
) {
    val busy get() = stage == EnrollmentStage.Loading || stage == EnrollmentStage.Submitting
    override fun toString() = "EnrollmentState($stage)"
}
/** Deliberately contains no secret, proof, signature, nonce, salt or bearer. */
@Serializable internal data class EnrollmentRecovery(val owner: EnrollmentOwner, val challengeId: String, val purpose: String, val code: String?)
internal interface EnrollmentStore {
    fun read(): EnrollmentRecovery?
    fun write(value: EnrollmentRecovery)
    fun clear()
}
internal interface EnrollmentTransport {
    suspend fun status(binding: EnrollmentBinding, challengeId: String? = null): EnrollmentResult<EnrollmentStatus>
    suspend fun challenge(binding: EnrollmentBinding, purpose: String): EnrollmentResult<EnrollmentChallenge>
    suspend fun enroll(binding: EnrollmentBinding, request: EnrollmentRequest): EnrollmentResult<EnrollmentStatus>
}
