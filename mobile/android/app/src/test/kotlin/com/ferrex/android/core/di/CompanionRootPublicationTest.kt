package com.ferrex.android.core.di

import com.ferrex.android.core.api.AuthInterceptor
import com.ferrex.android.core.auth.AuthenticatedDeviceIdentity
import com.ferrex.android.core.channels.*
import com.ferrex.android.core.companion.*
import kotlinx.coroutines.*
import okhttp3.OkHttpClient
import okhttp3.mockwebserver.*
import org.junit.Assert.*
import org.junit.Rule
import org.junit.Test
import org.junit.rules.TemporaryFolder
import java.util.concurrent.CountDownLatch
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicReference

class CompanionRootPublicationTest {
    @get:Rule val temporary = TemporaryFolder()

    @Test fun sameCredentialsGrantReplacementFencesDelayedFactsAndSelectionButRetainsRecoveryScope() = runBlocking {
        MockWebServer().use { server ->
            server.start()
            val origin = server.url("/").toString().trimEnd('/')
            val auth = AuthInterceptor().apply { beginAuthOperation(origin); setAccessToken("unchanged") }
            val original = channelBinding(origin).let { it.copy(route = it.route.copy(identity = it.route.identity.copy(accountId = CH_CHANNEL))) }
            original.validate()
            val current = AtomicReference(original)
            val device = AuthenticatedDeviceIdentity(origin, CH_CHANNEL, "login", original.route.sessionKey,
                CH_SESSION, CH_OPERATION, CH_DEVICE)
            fun capture() = requireNotNull(captureCompanionRootPublication(auth, device, current.get(),
                { device.serverAuthSessionId }, { device }, { current.get() }))
            val controller = CompanionController(object : CompanionOperationTransport {
                override fun submit(operation: CompanionOperation, complete: (CompanionReceipt) -> Unit) = error("No command authorized")
                override fun readback(operation: CompanionOperation, complete: (CompanionReceipt) -> Unit) = error("No command authorized")
            }, { 0L })
            val publications = CompanionRootPublications(controller)
            val first = capture()
            assertTrue(publications.publish(first))
            val target = CompanionTarget(ReceiverKey(CH_OPERATION, CH_OCCURRENCE), "fixture", CompanionPlatform.AndroidPhone, 100_000)
            assertTrue(controller.publishTargets(requireNotNull(controller.readFence()), listOf(target)))
            val selectedFence = requireNotNull(controller.chooseDestination(target.key))
            assertTrue(controller.publishSelection(selectedFence, CompanionSelection(first.http.authority, target, CH_SOURCE, 1, 100_000, emptySet())))
            val oldFence = requireNotNull(controller.readFence())
            // A renewed lease whose exact binding remains equal keeps the retained selection.
            current.set(original.copy())
            assertFalse(publications.publish(capture()))
            assertEquals(oldFence, controller.readFence())
            assertNotNull(controller.state.value.selection)

            val release = CountDownLatch(1)
            server.dispatcher = object : Dispatcher() {
                override fun dispatch(request: RecordedRequest): MockResponse {
                    check(release.await(5, TimeUnit.SECONDS))
                    return MockResponse().setBody("""{"status":"success","data":[]}""")
                }
            }
            val journal = CompanionCommandJournal(temporary.newFolder())
            val old = ConnectedCompanionClient(first.http, OkHttpClient(), journal)
            val delayed = async(Dispatchers.Default) { old.targets() }
            try {
                val sent = withContext(Dispatchers.IO) { requireNotNull(server.takeRequest(5, TimeUnit.SECONDS)) }
                assertEquals("GET", sent.method)
                assertEquals("Bearer unchanged", sent.getHeader("Authorization"))
                current.set(original.copy(route = original.route.copy(grantKey = "replacement", epoch = 2), policyRevision = 2, corpusRevision = 3))
                val replacement = capture()
                assertEquals(first.http.authority, replacement.http.authority)
                assertEquals(first.http.authority.recoveryScope, replacement.http.authority.recoveryScope)
                assertNotEquals(first.key, replacement.key)
                assertTrue(publications.publish(replacement))
                assertNull(controller.state.value.selection)
                assertFalse(controller.publishTargets(oldFence, listOf(target)))
                assertFalse(first.http.current())
                assertTrue(replacement.http.current())
                release.countDown()
                val stale = delayed.await() as CompanionHttpResult.Failure
                assertEquals(CompanionHttpFailure.BindingChanged, stale.reason)
                assertEquals(CompanionDelivery.ReadOnly, stale.delivery)
                val latest = ConnectedCompanionClient(replacement.http, OkHttpClient(), journal)
                assertTrue(latest.targets() is CompanionHttpResult.Success)
                val fresh = requireNotNull(server.takeRequest(5, TimeUnit.SECONDS))
                assertEquals("GET", fresh.method)
                assertEquals(sent.path, fresh.path)
                assertEquals("Bearer unchanged", fresh.getHeader("Authorization"))
                assertEquals(2, server.requestCount)
            } finally { release.countDown() }
        }
    }
}
