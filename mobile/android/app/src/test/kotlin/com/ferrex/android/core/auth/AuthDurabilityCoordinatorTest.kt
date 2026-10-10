package com.ferrex.android.core.auth

import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.test.StandardTestDispatcher
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import org.junit.Assert.*
import org.junit.Test

@OptIn(ExperimentalCoroutinesApi::class)
class AuthDurabilityCoordinatorTest {
    @Test
    fun orderlyCloseDrainsAcceptedWritesInOrderAndSupersededWriteIsSkipped() = runTest {
        val storage = Storage()
        val worker = AuthDurabilityCoordinator(storage, StandardTestDispatcher(testScheduler))
        val superseded = worker.submit({ false }, { it.copy(accessToken = "stale") })
        val login = worker.submit({ true }, { it.copy(accessToken = "login", loginGeneration = "generation") })
        val clear = worker.submit({ true }, { it.withoutAuthentication() })
        worker.close()
        runCurrent()
        assertTrue(superseded.await().isFailure)
        assertTrue(login.await().isSuccess)
        assertTrue(clear.await().isSuccess)
        assertEquals(listOf("login", null), storage.writes)
        assertNull(storage.value.loginGeneration)
        assertTrue(worker.submit({ true }).await().isFailure)
    }

    /** Transaction fake: only the worker uses its record methods, never preference-style properties. */
    private class Storage : AuthStorage {
        var value = AuthSessionRecord(null, null, null, null, null, null, null, null, null, null, false, null)
        val writes = mutableListOf<String?>()
        override fun readSession() = value
        override fun commitSession(record: AuthSessionRecord): Boolean {
            writes += record.accessToken
            value = record
            return true
        }
        override var serverUrl: String? = null
        override var accessToken: String? = null
        override var refreshToken: String? = null
        override var username: String? = null
        override var userId: String? = null
        override var userDisplayName: String? = null
        override var userAvatarUrl: String? = null
        override var sessionId: String? = null
        override var deviceSessionId: String? = null
        override var localDeviceId: String? = null
        override var requiresPinSetup = false
        override val loginGeneration: String? = null
    }
}
