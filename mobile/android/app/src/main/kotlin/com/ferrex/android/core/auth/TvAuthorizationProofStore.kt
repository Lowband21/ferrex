package com.ferrex.android.core.auth

import android.content.Context
import android.content.SharedPreferences
import androidx.security.crypto.EncryptedSharedPreferences
import androidx.security.crypto.MasterKey
import com.ferrex.android.core.auth.tv.TvProofSigner
import com.google.crypto.tink.subtle.Ed25519Sign
import com.google.crypto.tink.subtle.Ed25519Verify
import kotlinx.serialization.Serializable
import kotlinx.serialization.json.Json
import java.security.MessageDigest
import java.util.Base64
import java.util.UUID

/** No secret bytes leave this handle. Software Ed25519 is encrypted by an Android Keystore AES key. */
class TvLocalProofIdentity internal constructor(val deviceId: String, val signer: TvProofSigner) {
    override fun toString() = "TvLocalProofIdentity(redacted)"
}

/** Process-owned store; failed/unreadable or mismatched existing material never rotates itself. */
class TvAuthorizationProofStore internal constructor(private val preferences: () -> SharedPreferences) {
    constructor(context: Context) : this({
        val master = MasterKey.Builder(context.applicationContext, "ferrex_tv_proof_master_v1")
            .setKeyScheme(MasterKey.KeyScheme.AES256_GCM).build()
        EncryptedSharedPreferences.create(context.applicationContext, PREFERENCES, master,
            EncryptedSharedPreferences.PrefKeyEncryptionScheme.AES256_SIV,
            EncryptedSharedPreferences.PrefValueEncryptionScheme.AES256_GCM)
    })
    private val prefs by lazy(preferences)
    private var failedCommit = false
    @Serializable private class Stored(val version: Int, val deviceId: String, val publicKey: String, val seed: String) {
        override fun toString() = "TvProofRecord(redacted)"
    }
    @Synchronized fun existingDeviceId(): String? {
        check(!failedCommit) { "TV proof storage requires recovery" }
        return prefs.getString(KEY, null)?.let { decode(it).deviceId }
    }
    @Synchronized fun open(deviceId: String): TvLocalProofIdentity {
        require(uuid(deviceId)) { "TV device identity is invalid" }
        check(!failedCommit) { "TV proof storage requires recovery" }
        val encoded = prefs.getString(KEY, null)
        val stored = if (encoded != null) decode(encoded).also {
            check(it.deviceId == deviceId) { "TV proof belongs to another local device" }
        } else {
            val pair = Ed25519Sign.KeyPair.newKeyPair()
            val seed = pair.privateKey
            val created = try { Stored(1, deviceId, b64(pair.publicKey), b64(seed)) } finally { seed.fill(0) }
            created
        }
        val raw = bytes(stored.seed)
        val signer = try { Ed25519Sign(raw) } finally { raw.fill(0) }
        val public = bytes(stored.publicKey)
        Ed25519Verify(public).verify(signer.sign(CHECK), CHECK)
        // An earlier failed commit may have changed SharedPreferences' process memory. A fresh
        // store must establish a successful durability barrier before exposing that material too.
        val committed = try { prefs.edit().putString(KEY, Json.encodeToString(Stored.serializer(), stored)).commit() }
            catch (_: Exception) { false }
        if (!committed) { failedCommit = true; error("TV proof could not be saved") }
        return TvLocalProofIdentity(deviceId, object : TvProofSigner {
            override val publicKeyBase64 = stored.publicKey
            override fun sign(transcript: ByteArray): ByteArray = synchronized(this@TvAuthorizationProofStore) {
                check(!failedCommit) { "TV proof storage requires recovery" }
                val current = prefs.getString(KEY, null)?.let(::decode)
                check(current?.deviceId == deviceId && current.publicKey == publicKeyBase64) { "TV proof identity was replaced" }
                val currentSeed = bytes(current.seed)
                val expectedSeed = bytes(stored.seed)
                try { check(MessageDigest.isEqual(currentSeed, expectedSeed)) { "TV proof identity was replaced" } }
                finally { currentSeed.fill(0); expectedSeed.fill(0) }
                signer.sign(transcript).also { check(it.size == 64) }
            }
            override fun toString() = "TvProofSigner(redacted)"
        })
    }
    private fun decode(encoded: String): Stored {
        check(encoded.length <= 1024) { "TV proof storage is invalid" }
        val value = try { Json.decodeFromString(Stored.serializer(), encoded) }
            catch (_: Exception) { error("TV proof storage is invalid") }
        val seed = bytes(value.seed)
        try { check(value.version == 1 && uuid(value.deviceId) && seed.size == 32 && bytes(value.publicKey).size == 32) {
            "TV proof storage is invalid"
        } } finally { seed.fill(0) }
        return value
    }
    private fun bytes(value: String): ByteArray = Base64.getDecoder().decode(value).also { check(b64(it) == value) }
    private fun b64(value: ByteArray) = Base64.getEncoder().encodeToString(value)
    private fun uuid(value: String) = runCatching { UUID.fromString(value).let { it.toString() == value && it != UUID(0, 0) } }.getOrDefault(false)
    companion object {
        const val PREFERENCES = "ferrex_secure_tv_proof"
        private const val KEY = "ed25519_device_v1"
        private val CHECK = "Ferrex-TV-local-proof-check-v1".toByteArray(Charsets.UTF_8)
    }
}
