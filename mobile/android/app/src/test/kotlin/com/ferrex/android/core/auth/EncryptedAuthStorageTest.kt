package com.ferrex.android.core.auth

import android.content.SharedPreferences
import com.ferrex.android.core.api.AuthTokens
import java.lang.reflect.Proxy
import org.junit.Assert.*
import org.junit.Test

class EncryptedAuthStorageTest {
    @Test
    fun newLoginRefreshAndClearCommitWholeIdentityWithoutErasingOtherData() {
        val prefs = Preferences()
        prefs.memory["server_url"] = "http://server"
        prefs.memory["local_device_id"] = "device"
        prefs.memory["unrelated_setting"] = "keep"
        val storage = EncryptedAuthStorage { prefs.instance }
        assertTrue(storage.storeNewLogin(AuthTokens("access", "refresh", userId = "user"), "name", "generation-1"))
        assertEquals(1, prefs.commits)
        assertEquals("generation-1", prefs.disk["login_generation"])
        assertEquals("access", prefs.disk["access_token"])
        assertTrue(storage.storeRefreshedTokens(AuthTokens("rotated", "rotated-refresh"), "generation-1"))
        assertEquals("generation-1", storage.loginGeneration)
        assertFalse(storage.storeRefreshedTokens(AuthTokens("stale", "stale"), "other-generation"))
        assertEquals(2, prefs.commits)
        assertTrue(storage.clearTokens())
        assertNull(storage.loginGeneration)
        assertNull(prefs.disk["refresh_token"])
        assertEquals("device", storage.localDeviceId)
        assertEquals("http://server", storage.serverUrl)
        assertEquals("keep", prefs.disk["unrelated_setting"])
    }

    @Test
    fun failedCommitDoesNotClaimDurabilityEvenIfPreferencesMemoryChanged() {
        val prefs = Preferences()
        val storage = EncryptedAuthStorage { prefs.instance }
        assertTrue(storage.storeNewLogin(AuthTokens("old", "old-refresh"), "name", "old-generation"))
        prefs.succeed = false
        assertFalse(storage.storeNewLogin(AuthTokens("new", "new-refresh"), "name", "new-generation"))
        assertEquals("new-generation", storage.loginGeneration)
        assertEquals("old-generation", prefs.disk["login_generation"])
        assertFalse(storage.clearTokens())
        assertNull(storage.loginGeneration)
        assertEquals("old", prefs.disk["access_token"])
    }

    @Test
    fun storageExceptionIsReportedAsFailedCommit() {
        val storage = EncryptedAuthStorage { throw IllegalStateException("storage unavailable") }
        val record = AuthSessionRecord(null, null, null, null, null, null, null, null, null, null, false, null)
        assertFalse(storage.commitSession(record))
    }

    @Test
    fun aDownloadKeyBelongsToOneRememberedLoginAndSurvivesOnlyItsOwnRotations() {
        val prefs = Preferences()
        val storage = EncryptedAuthStorage { prefs.instance }
        val token = AuthTokens("access", "refresh", userId = "user")
        assertTrue(storage.storeNewLogin(token, "name", "first-login"))
        assertNull(storage.downloads("first-login", "user", "host", create = false))
        val saved = mapOf("copy_key" to "secret", "copy_installation" to "installation", "copy_server" to "host")
        prefs.memory.putAll(saved)
        assertTrue(storage.storeRefreshedTokens(AuthTokens("rotation", "refresh2"), "first-login"))
        saved.forEach { (k, v) -> assertEquals(v, prefs.disk[k]) }
        assertNull(storage.downloads("first-login", "user", "other-host", create = false))
        assertNull(storage.downloads("first-login", "other-user", "host", create = false))
        assertNull(storage.downloads("different", "user", "host", create = false))
        assertTrue(storage.storeNewLogin(token, "name", "second-login"))
        saved.keys.forEach { assertNull(prefs.disk[it]) }
        prefs.memory.putAll(saved)
        assertTrue(storage.clearTokens())
        saved.keys.forEach { assertNull(prefs.disk[it]) }
    }

    /** Models commit failure with changed in-memory preferences but unchanged disk. Not crypto/framework proof. */
    private class Preferences {
        val memory = mutableMapOf<String, Any?>()
        var disk = emptyMap<String, Any?>()
        var succeed = true
        var commits = 0
        val instance = proxy<SharedPreferences> { name, args -> when (name) {
            "getString", "getBoolean" -> memory[args[0]] ?: args[1]
            "edit" -> editor()
            else -> error("Unexpected preference call: $name")
        } }
        private fun editor(): SharedPreferences.Editor {
            val staged = mutableMapOf<String, Any?>()
            lateinit var editor: SharedPreferences.Editor
            editor = proxy { name, args -> when (name) {
                "putString", "putBoolean" -> { staged[args[0] as String] = args[1]; editor }
                "remove" -> { staged[args[0] as String] = null; editor }
                "commit" -> {
                    commits++
                    staged.forEach { (key, value) -> if (value == null) memory.remove(key) else memory[key] = value }
                    if (succeed) disk = memory.toMap()
                    succeed
                }
                else -> error("Unexpected editor call: $name")
            } }
            return editor
        }
    }
}

private inline fun <reified T> proxy(crossinline invoke: (String, Array<out Any?>) -> Any?): T =
    Proxy.newProxyInstance(T::class.java.classLoader, arrayOf(T::class.java)) { _, method, args ->
        invoke(method.name, args ?: emptyArray())
    } as T
