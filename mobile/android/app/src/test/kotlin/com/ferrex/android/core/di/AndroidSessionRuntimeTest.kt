package com.ferrex.android.core.di

import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import kotlinx.coroutines.launch
import kotlinx.coroutines.test.StandardTestDispatcher
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import org.junit.Assert.*
import org.junit.Test

@OptIn(ExperimentalCoroutinesApi::class)
class AndroidSessionRuntimeTest {
    private class Services : AndroidSessionServices {
        var starts = 0
        var initializations = 0
        var closes = 0
        var initializationExited = false
        val initialized = CompletableDeferred<Unit>()
        override fun start() { starts++ }
        override suspend fun initializeAuthentication() {
            initializations++
            try { initialized.await() } finally { initializationExited = true }
        }
        override fun close() { closes++ }
    }

    @Test
    fun disposedEntryCannotCancelInitializationAndReentryCannotRestartIt() = runTest {
        val dispatcher = StandardTestDispatcher(testScheduler)
        val services = Services()
        var created = 0
        val runtime = AndroidSessionRuntime(createServices = { _: String -> created++; services }, dispatcher = dispatcher)
        val firstEntry = CoroutineScope(SupervisorJob() + dispatcher)
        try {
            firstEntry.launch { runtime.getOrStart("phone") }
            runCurrent()
            firstEntry.cancel()
            runCurrent()
            assertFalse(services.initializationExited)
            assertSame(services, runtime.getOrStart("phone"))
            runCurrent()
            services.initialized.complete(Unit)
            runCurrent()
            assertTrue(services.initializationExited)
            assertSame(services, runtime.getOrStart("phone"))
            runCurrent()
            assertEquals(1, created)
            assertEquals(1, services.starts)
            assertEquals(1, services.initializations)
            assertEquals(0, services.closes)
        } finally {
            firstEntry.cancel()
            runtime.close()
        }
    }

    @Test
    fun explicitOwnerDisposalCancelsInitializationClosesServicesOnceAndRejectsReentry() = runTest {
        val services = Services()
        val runtime = AndroidSessionRuntime({ _: String -> services }, StandardTestDispatcher(testScheduler))
        runtime.getOrStart("tv")
        runCurrent()
        runtime.close()
        runtime.close()
        runCurrent()
        assertTrue(services.initializationExited)
        assertEquals(1, services.closes)
        assertThrows(IllegalStateException::class.java) { runtime.getOrStart("tv") }
    }

    @Test
    fun conflictingDeviceIdentityDoesNotCreateOrInitializeAnotherGraph() = runTest {
        val services = Services()
        var created = 0
        val runtime = AndroidSessionRuntime({ _: String -> created++; services }, StandardTestDispatcher(testScheduler))
        try {
            runtime.getOrStart("phone")
            assertThrows(IllegalStateException::class.java) { runtime.getOrStart("tv") }
            runCurrent()
            assertEquals(1, created)
            assertEquals(1, services.initializations)
        } finally { runtime.close() }
    }

    @Test
    fun failedServiceStartDisposesPartialRegistrationWithoutLaunchingAuthentication() = runTest {
        var closes = 0
        var initializations = 0
        val failure = IllegalStateException("registration failed")
        val runtime = AndroidSessionRuntime({ _: String -> object : AndroidSessionServices {
            override fun start() { throw failure }
            override suspend fun initializeAuthentication() { initializations++ }
            override fun close() { closes++ }
        } }, StandardTestDispatcher(testScheduler))
        assertSame(failure, assertThrows(IllegalStateException::class.java) { runtime.getOrStart("phone") })
        runCurrent()
        runtime.close()
        assertEquals(0, initializations)
        assertEquals(1, closes)
    }
}
