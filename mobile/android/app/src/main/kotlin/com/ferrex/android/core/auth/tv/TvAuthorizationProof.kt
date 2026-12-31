package com.ferrex.android.core.auth.tv

import java.io.ByteArrayOutputStream
import java.io.DataOutputStream
import java.nio.ByteBuffer
import java.security.MessageDigest
import java.security.SecureRandom
import java.util.Base64
import java.util.UUID

/** Foundation supplies a stable per-device private-key handle. Private bytes never enter a DTO. */
interface TvProofSigner {
    val publicKeyBase64: String
    fun sign(transcript: ByteArray): ByteArray
}
object TvProof {
    fun digest(bytes: ByteArray): String = sha(bytes).joinToString("") { "%02x".format(it) }
    private fun sha(bytes: ByteArray) = MessageDigest.getInstance("SHA-256").digest(bytes)
    internal fun decode(value: String, length: Int): ByteArray = Base64.getDecoder().decode(value).also {
        require(it.size == length && Base64.getEncoder().encodeToString(it) == value)
    }
    private fun uuid(value: String): ByteArray = canonicalUuid(value).let {
        ByteBuffer.allocate(16).putLong(it.mostSignificantBits).putLong(it.leastSignificantBits).array()
    }
    private fun long(value: String) = ByteBuffer.allocate(8).putLong(decimal(value)).array()
    private fun text(value: String, max: Int): ByteArray = value.toByteArray(Charsets.UTF_8).also {
        require(it.size <= max && value.none { c -> Character.isISOControl(c) })
    }
    private fun transcript(block: DataOutputStream.() -> Unit): ByteArray {
        val out = ByteArrayOutputStream(); DataOutputStream(out).use { it.block() }; return out.toByteArray()
    }
    private fun DataOutputStream.field(value: ByteArray) { writeInt(value.size); write(value) }
    private fun DataOutputStream.common(domain: String, serverId: String) {
        field(domain.toByteArray()); writeShort(1); field(uuid(serverId))
    }
    fun device(device: TvDevice): ByteArray = transcript {
        require(device.key_algorithm == "ed25519")
        // A newer TV may report a platform this phone cannot name. Keep that
        // token verbatim in the transcript. Only the UI substitutes a label.
        require(device.platform.matches(Regex("[A-Za-z0-9._-]{1,64}")))
        require(device.device_name.codePointCount(0, device.device_name.length) <= 128)
        val hw = device.hardware_id?.let { require(it.isNotEmpty()); byteArrayOf(1) + text(it, 256) } ?: byteArrayOf()
        listOf("Ferrex-TV-device-v1".toByteArray(), uuid(device.device_id), "ed25519".toByteArray(),
            decode(device.public_key, 32), device.platform.toByteArray(), text(device.app_version, 64),
            text(device.device_name, 512), hw, text(device.user_agent, 256), byteArrayOf(if (device.remember_device) 1 else 0))
            .forEach { field(it) }
    }
    fun create(request: TvCreate): ByteArray = transcript {
        common("Ferrex-TV-create-v1", request.server_id); field(uuid(request.create_id)); field(long(request.issued_at_ms))
        field(device(request.device)); field(sha(decode(request.poll_secret, 32)))
    }
    fun action(kind: String, challengeId: String, request: TvAction): ByteArray = transcript {
        require(kind in setOf("redeem", "cancel", "abandon"))
        require((kind == "abandon") == (request.original_redeem_id != null))
        require(request.request_digest.matches(Regex("[0-9a-f]{64}")))
        val digest = request.request_digest.chunked(2).map { it.toInt(16).toByte() }.toByteArray()
        common("Ferrex-TV-$kind-v1", request.server_id)
        listOf(uuid(challengeId), uuid(request.create_id), uuid(request.action_id), long(request.expected_revision),
            digest, sha(decode(request.poll_secret, 32))).forEach { field(it) }
        request.original_redeem_id?.let { field(uuid(it)) }
    }
}
internal fun uuidV7(nowMillis: Long, random: SecureRandom = SecureRandom()): String {
    require(nowMillis in 0..0xffffffffffffL)
    val bytes = ByteArray(16).also { random.nextBytes(it) }
    for (i in 0..5) bytes[i] = (nowMillis ushr ((5 - i) * 8)).toByte()
    bytes[6] = ((bytes[6].toInt() and 15) or 0x70).toByte()
    bytes[8] = ((bytes[8].toInt() and 63) or 0x80).toByte()
    return ByteBuffer.wrap(bytes).let { UUID(it.long, it.long).toString() }
}
internal fun TvProofSigner.signature(bytes: ByteArray): String = Base64.getEncoder().encodeToString(sign(bytes).also { require(it.size == 64) })
