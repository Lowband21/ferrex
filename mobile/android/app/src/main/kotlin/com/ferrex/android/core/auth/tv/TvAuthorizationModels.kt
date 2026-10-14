package com.ferrex.android.core.auth.tv

import com.ferrex.android.core.api.AuthTokens
import kotlinx.serialization.SerialName
import kotlinx.serialization.Serializable
import java.time.Instant
import java.util.UUID

/** Origin, actual capability server identity and root-owned connection generation. */
data class TvServerLocation(val origin: String, val generation: Long)

data class TvServerBinding(val origin: String, val serverId: String, val generation: Long) {
    init { canonicalUuid(serverId); require(origin.isNotBlank() && !origin.endsWith('/')) }
}
data class TvPhoneBinding(val server: TvServerBinding, val accountId: String, val sessionGeneration: String) {
    init { canonicalUuid(accountId); require(sessionGeneration.isNotBlank()) }
}
/** Capture once before dispatch. Never install the app's refreshing/intercepting HTTP client. */
class TvPhoneCredentials(val bearer: String, val stillCurrent: () -> Boolean) {
    override fun toString() = "TvPhoneCredentials(redacted)"
}
@Serializable
data class TvCapabilities(
    val protocol_version: Int, val enabled: Boolean, val server_id: String,
    val proof_format: String, val key_algorithm: String, val challenge_ttl_seconds: Int,
    val poll_interval_seconds: Int, val native_client_verified: Boolean,
) {
    fun supported(binding: TvServerBinding) = enabled && protocol_version == 1 && server_id == binding.serverId &&
        proof_format == "ferrex-tv-proof-v1" && key_algorithm == "ed25519" &&
        challenge_ttl_seconds in 1..300 && poll_interval_seconds in 1..300
}
@Serializable
data class TvDevice(
    val device_id: String, val key_algorithm: String, val public_key: String,
    val platform: String, val app_version: String, val device_name: String,
    val hardware_id: String?, val user_agent: String, val remember_device: Boolean,
)
@Serializable
class TvCreate(
    val server_id: String, val create_id: String, val issued_at_ms: String,
    val device: TvDevice, val poll_secret: String, val signature: String,
) { override fun toString() = "TvCreate(redacted)" }
@Serializable
class TvAction(
    val server_id: String, val create_id: String, val action_id: String,
    val expected_revision: String, val request_digest: String, val poll_secret: String,
    val signature: String, val original_redeem_id: String? = null,
) { override fun toString() = "TvAction(redacted)" }
@Serializable
class TvPoll(val poll_secret: String) { override fun toString() = "TvPoll(redacted)" }
@Serializable
class TvReviewRequest(val code: String) { override fun toString() = "TvReviewRequest(redacted)" }
@Serializable
class TvDecision(
    val decision_id: String, val expected_revision: String, val request_digest: String,
    val review_handle: String, val approve: Boolean,
) { override fun toString() = "TvDecision(redacted)" }
@Serializable
enum class TvState {
    @SerialName("pending") Pending, @SerialName("approved") Approved, @SerialName("issued") Issued,
    @SerialName("denied") Denied, @SerialName("cancelled") Cancelled, @SerialName("expired") Expired,
    @SerialName("authority_unavailable") AuthorityUnavailable, @SerialName("abandoned") Abandoned,
}
@Serializable
data class TvStatus(
    val challenge_id: String, val state: TvState, val revision: String, val expires_at: String,
    val recovery_until: String? = null, val poll_interval_seconds: Int,
) {
    fun validate() {
        canonicalUuid(challenge_id); decimal(revision); Instant.parse(expires_at)
        recovery_until?.let { Instant.parse(it) }; require(poll_interval_seconds in 1..300)
    }
    fun follows(old: TvStatus) = challenge_id == old.challenge_id && decimal(revision) >= decimal(old.revision) &&
        (revision != old.revision || state == old.state)
}
@Serializable
class TvCreated(val status: TvStatus, val code: String?, val request_digest: String) {
    override fun toString() = "TvCreated(redacted)"
}
@Serializable
class TvReview(
    val status: TvStatus, val account_id: String, val device: TvDevice,
    val request_digest: String, val review_handle: String,
) { override fun toString() = "TvReview(redacted)" }
@Serializable
class TvRedemption(val status: TvStatus, val credentials: AuthTokens? = null) {
    override fun toString() = "TvRedemption(redacted)"
}
sealed interface TvResult<out T> {
    class Ok<T>(val value: T) : TvResult<T> { override fun toString() = "TvResult.Ok(redacted)" }
    data class Failed(val failure: TvFailure, val retryAfterSeconds: Int? = null) : TvResult<Nothing>
}
enum class TvFailure { StaleScope, Network, InvalidResponse, InvalidRequest, Unavailable, NotFound, Conflict, Denied, RateLimited, AuthenticationRequired, Http }

internal fun canonicalUuid(value: String): UUID = UUID.fromString(value).also { require(it.toString() == value) }
internal fun decimal(value: String): Long {
    require(value.matches(Regex("0|[1-9][0-9]*")))
    return value.toLong().also { require(it >= 0) }
}
fun normalizeTvCode(value: String): String? = value.trim().uppercase(java.util.Locale.ROOT).filterNot { it == ' ' || it == '-' }
    .takeIf { it.length == 8 && it.all { c -> c in "0123456789ABCDEFGHJKMNPQRSTVWXYZ" } }

interface TvClock { fun epochMillis(): Long; fun elapsedMillis(): Long }
object SystemTvClock : TvClock {
    override fun epochMillis() = System.currentTimeMillis()
    override fun elapsedMillis() = System.nanoTime() / 1_000_000
}
internal fun deadline(status: TvStatus, clock: TvClock, maximumSeconds: Int = 300): Long =
    clock.elapsedMillis() + (Instant.parse(status.expires_at).toEpochMilli() - clock.epochMillis()).coerceIn(0, maximumSeconds * 1000L)
