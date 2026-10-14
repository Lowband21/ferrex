package com.ferrex.android.core.auth

import android.content.SharedPreferences
import com.google.crypto.tink.subtle.Ed25519Verify
import java.lang.reflect.Proxy
import java.util.Base64
import org.junit.Assert.*
import org.junit.Test

class TvAuthorizationProofStoreTest {
    @Test fun storedSignerMatchesIndependentRfc8032EmptyMessageVector() {
        // RFC 8032 section 7.1 TEST 1; public test seed, not application credentials.
        val prefs = TvProofTestPreferences()
        val seed = hex("9d61b19deffd5a60ba844af492ec2cc44449c5697b326919703bac031cae7f60")
        val public = hex("d75a980182b10ab7d54bfed3c964073a0ee172f3daa62325af021a68f707511a")
        prefs.memory[KEY] = record(seed, public)
        val identity = TvAuthorizationProofStore { prefs.instance }.open(DEVICE)
        assertEquals(DEVICE, identity.deviceId)
        assertArrayEquals(public, Base64.getDecoder().decode(identity.signer.publicKeyBase64))
        assertArrayEquals(hex("e5564300c360ac729086e2cc806e828a84877f1eb8e5d974d873e065224901555f" +
            "b8821590a33bacc61e39701cf9b46bd25bf5f0595bbe24655141438e7a100b"), identity.signer.sign(byteArrayOf()))
        assertEquals(prefs.memory, prefs.disk)
    }
    @Test fun generatedIdentityAndSignaturesRemainStableAcrossStoreRecreation() {
        val prefs = TvProofTestPreferences(); prefs.memory["other"] = "keep"
        val first = TvAuthorizationProofStore { prefs.instance }.open(DEVICE)
        val stored = prefs.disk[KEY]
        val secondStore = TvAuthorizationProofStore { prefs.instance }
        assertEquals(DEVICE, secondStore.existingDeviceId())
        val second = secondStore.open(DEVICE)
        assertEquals(stored, prefs.disk[KEY]); assertEquals("keep", prefs.disk["other"])
        assertEquals(first.signer.publicKeyBase64, second.signer.publicKeyBase64)
        val message = "actual proof input".toByteArray()
        assertArrayEquals(first.signer.sign(message), second.signer.sign(message))
        Ed25519Verify(Base64.getDecoder().decode(second.signer.publicKeyBase64)).verify(second.signer.sign(message), message)
        assertEquals("TvLocalProofIdentity(redacted)", first.toString())
        assertEquals("TvProofSigner(redacted)", first.signer.toString())
    }
    @Test fun malformedMaterialAndAnotherDeviceNeverRotateOrOverwriteExistingRecord() {
        val prefs = TvProofTestPreferences(); prefs.memory[KEY] = "malformed"
        assertTrue(runCatching { TvAuthorizationProofStore { prefs.instance }.open(DEVICE) }.isFailure)
        assertEquals("malformed", prefs.memory[KEY]); assertEquals(0, prefs.commits)
        prefs.memory.clear()
        TvAuthorizationProofStore { prefs.instance }.open(DEVICE)
        val stored = prefs.memory[KEY]; val commits = prefs.commits
        assertTrue(runCatching { TvAuthorizationProofStore { prefs.instance }.open(OTHER) }.isFailure)
        assertEquals(stored, prefs.memory[KEY]); assertEquals(commits, prefs.commits)
    }
    @Test fun failedCommitCannotExposeMemoryOnlySeedEvenThroughANewStoreInstance() {
        val prefs = TvProofTestPreferences(); prefs.succeed = false
        val first = TvAuthorizationProofStore { prefs.instance }
        assertTrue(runCatching { first.open(DEVICE) }.isFailure)
        assertTrue(prefs.disk.isEmpty()); assertNotNull(prefs.memory[KEY])
        assertTrue(runCatching { first.existingDeviceId() }.isFailure)
        assertTrue(runCatching { TvAuthorizationProofStore { prefs.instance }.open(DEVICE) }.isFailure)
        val stored = prefs.memory[KEY]
        prefs.succeed = true
        assertEquals(DEVICE, TvAuthorizationProofStore { prefs.instance }.open(DEVICE).deviceId)
        assertEquals(stored, prefs.disk[KEY]) // Successful recovery establishes durability without rotation.
    }
    @Test fun unavailableStorageAndReplacedIdentityFailClosed() {
        assertTrue(runCatching { TvAuthorizationProofStore { error("Keystore unavailable") }.open(DEVICE) }.isFailure)
        val prefs = TvProofTestPreferences()
        val identity = TvAuthorizationProofStore { prefs.instance }.open(DEVICE)
        prefs.memory[KEY] = "malformed"
        assertTrue(runCatching { identity.signer.sign(byteArrayOf(1)) }.isFailure)
        assertEquals("malformed", prefs.memory[KEY])
    }
    private fun record(seed: ByteArray, public: ByteArray) = """{"version":1,"deviceId":"$DEVICE","publicKey":"${Base64.getEncoder().encodeToString(public)}","seed":"${Base64.getEncoder().encodeToString(seed)}"}"""
    private fun hex(value: String) = value.chunked(2).map { it.toInt(16).toByte() }.toByteArray()
    private companion object {
        const val KEY = "ed25519_device_v1"
        const val DEVICE = "10000000-0000-0000-0000-000000000010"
        const val OTHER = "10000000-0000-0000-0000-000000000011"
    }
}

/** Commit semantics only; this fake does not claim Android Keystore/encryption acceptance. */
internal class TvProofTestPreferences {
    val memory = mutableMapOf<String, String?>()
    var disk = emptyMap<String, String?>()
    var succeed = true
    var commits = 0
    val instance: SharedPreferences = proxy { name, args -> when (name) {
        "getString" -> memory[args[0]] ?: args[1]
        "edit" -> editor()
        else -> error("Unexpected preference call: $name")
    } }
    private fun editor(): SharedPreferences.Editor {
        val staged = mutableMapOf<String, String?>()
        lateinit var editor: SharedPreferences.Editor
        editor = proxy { name, args -> when (name) {
            "putString" -> { staged[args[0] as String] = args[1] as String?; editor }
            "commit" -> {
                commits++; memory.putAll(staged)
                if (succeed) disk = memory.toMap()
                succeed
            }
            else -> error("Unexpected editor call: $name")
        } }
        return editor
    }
    private inline fun <reified T> proxy(crossinline invoke: (String, Array<out Any?>) -> Any?): T =
        Proxy.newProxyInstance(T::class.java.classLoader, arrayOf(T::class.java)) { _, method, args -> invoke(method.name, args ?: emptyArray()) } as T
}
