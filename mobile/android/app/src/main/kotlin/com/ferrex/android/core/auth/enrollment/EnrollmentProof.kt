package com.ferrex.android.core.auth.enrollment

import org.bouncycastle.crypto.generators.Argon2BytesGenerator
import org.bouncycastle.crypto.params.Argon2Parameters
import java.nio.ByteBuffer
import java.util.Base64
import java.util.UUID

/** Same PHC contract as ferrex-player-auth::AuthManager::derive_client_pin_proof. */
internal object EnrollmentProof {
    fun derive(pin: CharArray, salt: ByteArray): String {
        require(salt.size in 8..48)
        val encoded = Charsets.UTF_8.encode(java.nio.CharBuffer.wrap(pin))
        val material = ByteArray(encoded.remaining() + salt.size)
        encoded.get(material, 0, material.size - salt.size)
        salt.copyInto(material, material.size - salt.size)
        val output = ByteArray(32)
        val params = Argon2Parameters.Builder(Argon2Parameters.ARGON2_id).withVersion(Argon2Parameters.ARGON2_VERSION_13)
            .withMemoryAsKB(65536).withIterations(3).withParallelism(1).withSalt(salt).build()
        try {
            Argon2BytesGenerator().apply { init(params) }.generateBytes(material, output)
            val b64 = Base64.getEncoder().withoutPadding()
            return "\$argon2id\$v=19\$m=65536,t=3,p=1\$${b64.encodeToString(salt)}\$${b64.encodeToString(output)}"
        } finally {
            material.fill(0); output.fill(0); params.clear()
            if (encoded.hasArray()) encoded.array().fill(0)
        }
    }
    fun transcript(challenge: String, nonce: String, user: String): ByteArray {
        val decoded = Base64.getDecoder().decode(nonce)
        require(decoded.size in 32..1024 && Base64.getEncoder().encodeToString(decoded) == nonce)
        fun uuid(value: String): ByteArray = UUID.fromString(value).let {
            require(it.toString() == value && it != UUID(0, 0))
            ByteBuffer.allocate(16).putLong(it.mostSignificantBits).putLong(it.leastSignificantBits).array()
        }
        return "Ferrex-PIN-v1".toByteArray(Charsets.UTF_8) + uuid(challenge) + decoded + uuid(user)
    }
}
