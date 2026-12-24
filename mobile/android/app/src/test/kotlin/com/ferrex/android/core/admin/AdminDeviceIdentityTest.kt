package com.ferrex.android.core.admin

import androidx.lifecycle.SavedStateHandle
import androidx.lifecycle.ViewModelStore
import com.ferrex.android.core.api.AuthInterceptor
import com.ferrex.android.core.api.FerrexApiClient
import com.ferrex.android.ui.admin.accountDevicePresentation
import com.ferrex.android.ui.admin.accountDeviceRemovalBody
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.test.resetMain
import kotlinx.coroutines.test.setMain
import kotlinx.serialization.encodeToString
import okhttp3.OkHttpClient
import okhttp3.mockwebserver.Dispatcher
import okhttp3.mockwebserver.MockResponse
import okhttp3.mockwebserver.MockWebServer
import okhttp3.mockwebserver.RecordedRequest
import org.junit.After
import org.junit.Assert.*
import org.junit.Before
import org.junit.Test
import java.time.Instant
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicInteger
import java.util.concurrent.atomic.AtomicReference

@OptIn(ExperimentalCoroutinesApi::class)
class AdminDeviceIdentityTest {
    private val owner = AdminIdentity("http://server", "account", "runtime")
    private val own = "01900000-0000-7000-8000-112233445566"
    private val other = "01900000-0000-7000-8000-aabbccddeeff"
    private val devices = listOf(
        AdminDevice(other, "Ferrex Android", "trusted", platform = "android", last_activity = "2026-10-19T20:00:00Z"),
        AdminDevice(own, "Ferrex Android", "pending", platform = "android", last_activity = "2026-10-19T21:00:00Z"),
    )
    private val misleadingTrust = listOf(AdminTrustedDevice(other, "Ferrex Android", "android", is_current = true))

    @Before fun before() { Dispatchers.setMain(Dispatchers.Unconfined) }
    @After fun after() { Dispatchers.resetMain() }

    @Test fun unrememberedCurrentDeviceUsesBoundIdRegardlessOfTrustOrRowOrder() {
        val rows = adminDeviceRows(owner, devices, misleadingTrust, own)
        val current = rows.single { it.isCurrent }
        assertEquals(own, current.device.id)
        assertFalse(current.remembered)
        assertFalse(rows.single { it.device.id == other }.isCurrent)
        assertEquals(rows.associateBy { it.device.id },
            adminDeviceRows(owner, devices.reversed(), misleadingTrust, own).associateBy { it.device.id })
        assertEquals("…112233445566", current.identifier)
        val decoded = FerrexApiClient.DefaultJson.decodeFromString<AdminDevice>(
            """{"id":"$own","name":"Ferrex Android","status":"pending","platform":"android","last_activity":"2026-10-19T21:00:00Z","last_seen_at":"2026-10-19T19:00:00Z"}""")
        val display = accountDevicePresentation(current.copy(device = decoded))
        assertEquals(Instant.parse(decoded.last_activity), display.activity)
        assertTrue(display.detail.contains("Android"))
        assertTrue(display.isCurrent)
    }

    @Test fun duplicateNamesAndSuffixCollisionKeepConfirmationTargetsDistinct() {
        val collision = devices[0].copy(id = "02900000-0000-7000-8000-112233445566")
        val rows = adminDeviceRows(owner, listOf(devices[1], collision), emptyList(), own)
        assertEquals(setOf(own, collision.id), rows.map { it.identifier }.toSet())
        val self = rows.single { it.isCurrent }
        val remote = rows.single { !it.isCurrent }
        val selfBody = accountDeviceRemovalBody(AdminDeviceRemoval(self, AdminDeviceAction.Revoke))
        val remoteBody = accountDeviceRemovalBody(AdminDeviceRemoval(remote, AdminDeviceAction.ForgetTrust))
        assertTrue(selfBody.contains(own)); assertFalse(selfBody.contains(collision.id))
        assertTrue(remoteBody.contains(collision.id)); assertFalse(remoteBody.contains(own))
        assertTrue(selfBody.contains("Your current session will end."))
        assertFalse(remoteBody.contains("Your current session will end."))
        assertTrue(remoteBody.contains("remembered trust"))
        assertEquals(rows.associateBy { it.device.id },
            adminDeviceRows(owner, listOf(collision, devices[1]), emptyList(), own).associateBy { it.device.id })
    }

    @Test fun unknownCurrentIdentityDoesNotGuessFromTrustedFlagsOrDuplicateName() {
        for (unknown in listOf(null, "")) {
            val rows = adminDeviceRows(owner, devices, misleadingTrust, unknown)
            assertTrue(rows.none { it.isCurrent })
            for (row in rows) {
                val body = accountDeviceRemovalBody(AdminDeviceRemoval(row, AdminDeviceAction.Remove))
                assertTrue(body.contains(row.identifier))
                assertTrue(body.contains("If you are using this device"))
                assertFalse(body.contains("Your current session will end."))
            }
        }
    }

    @Test fun currentDeviceProviderFencesServerAccountAndRuntimeChangesIncludingDuringProjection() {
        var bound: AdminIdentity? = owner
        var calls = 0
        var replaceInsideProvider = false
        val transport = AdminTransport(OkHttpClient(), AuthInterceptor(), deviceSessionId = {
            calls++
            if (replaceInsideProvider) bound = owner.copy(userId = "replacement")
            own
        }) { bound }
        assertEquals(own, transport.currentDeviceSessionId(owner))
        for (next in listOf(owner.copy(origin = "http://other"), owner.copy(userId = "other"),
            owner.copy(sessionKey = "replacement"), null)) {
            bound = next
            assertNull(transport.currentDeviceSessionId(owner))
        }
        assertEquals(1, calls)
        bound = owner; replaceInsideProvider = true
        assertNull(transport.currentDeviceSessionId(owner))
        assertEquals(2, calls)
    }

    @Test fun staleRemovalCannotCrossDeviceIdentityOrAccountRebindAndNewOwnerStartsClean() {
        Fixture().use { f ->
            val model = f.model()
            model.open("devices"); f.idle(model)
            val initial = model.deviceRemoval(own, AdminDeviceAction.Remove)!!
            assertTrue(initial.target.isCurrent)
            f.currentDevice.set(other)
            assertFalse(model.acceptsDeviceRemoval(initial))
            model.confirmDeviceRemoval(initial)
            assertEquals(0, f.writes.get())
            assertEquals(other, model.deviceRows.single { it.isCurrent }.device.id)
            val next = model.deviceRemoval(other, AdminDeviceAction.ForgetTrust)!!
            val replacement = f.identity.copy(userId = "second", sessionKey = "new-runtime")
            f.bound.set(replacement)
            assertTrue(model.deviceRows.isEmpty())
            assertFalse(model.acceptsDeviceRemoval(next))
            model.confirmDeviceRemoval(next)
            assertEquals(0, f.writes.get())
            val rebound = f.model(replacement)
            assertEquals("account", rebound.route)
            assertTrue(rebound.devices.isEmpty()); assertTrue(rebound.trusted.isEmpty())
            assertNull(rebound.deviceRemoval(other, AdminDeviceAction.ForgetTrust))
        }
    }

    @Test fun duplicateRemoteConfirmationDispatchesOnlyTheCapturedDeviceIdThroughExistingReadback() {
        Fixture().use { f ->
            val model = f.model()
            model.open("devices"); f.idle(model)
            val removal = model.deviceRemoval(other, AdminDeviceAction.Revoke)!!
            assertFalse(removal.target.isCurrent)
            val body = accountDeviceRemovalBody(removal)
            assertTrue(body.contains(other.takeLast(12)))
            assertFalse(body.contains(own.takeLast(12)))
            model.confirmDeviceRemoval(removal); f.idle(model)
            assertEquals(1, f.writes.get())
            assertEquals(other, f.writtenDevice.get())
            assertFalse(model.error); assertEquals("Device access revoked.", model.notice)
            assertEquals("pending", model.devices.single { it.id == own }.status)
            assertEquals("revoked", model.devices.single { it.id == other }.status)
            assertNull(model.deviceRemoval(other, AdminDeviceAction.Revoke))
            val forget = requireNotNull(model.deviceRemoval(other, AdminDeviceAction.Remove))
            val message = accountDeviceRemovalBody(forget)
            assertTrue(message.contains("free its name"))
            assertFalse(message.contains("Your current session will end"))
            model.confirmDeviceRemoval(forget); f.idle(model)
            assertEquals(2, f.writes.get())
            assertEquals(other, f.removed.get())
            assertEquals(listOf(own), model.devices.map { it.id })
            assertTrue(model.trusted.isEmpty())
            assertFalse(model.mustSignIn)
            assertEquals("Device removed. Its name is available again.", model.notice)
            model.confirmDeviceRemoval(forget); f.idle(model)
            assertEquals(2, f.writes.get())
        }
    }

    @Test fun removalRequiresTheRegistrationToDisappearEvenAfterASuccessResponse() {
        Fixture(onlyRevoke = true).use { f ->
            val model = f.model()
            model.open("devices"); f.idle(model)
            model.confirmDeviceRemoval(requireNotNull(model.deviceRemoval(other, AdminDeviceAction.Remove)))
            f.idle(model)
            assertTrue(model.error)
            assertEquals("revoked", model.devices.single { it.id == other }.status)
            assertFalse(model.mustSignIn)
            assertEquals(1, f.writes.get())
        }
    }

    @Test fun removingThisDeviceEndsTheSessionWithoutAnotherReadThroughTheRetiredBearer() {
        Fixture().use { f ->
            val model = f.model()
            model.open("devices"); f.idle(model)
            val reads = f.reads.get()
            val removal = requireNotNull(model.deviceRemoval(own, AdminDeviceAction.Remove))
            assertTrue(accountDeviceRemovalBody(removal).contains("Your current session will end."))
            model.confirmDeviceRemoval(removal); f.idle(model)
            assertEquals(own, f.removed.get())
            assertEquals(reads, f.reads.get())
            assertTrue(model.mustSignIn)
            assertFalse(model.error)
            assertTrue(model.devices.isEmpty() && model.trusted.isEmpty())
        }
    }

    private inner class Fixture(private val onlyRevoke: Boolean = false) : AutoCloseable {
        private val server = MockWebServer()
        private val owners = ViewModelStore()
        private val saved = SavedStateHandle()
        val identity: AdminIdentity
        val bound: AtomicReference<AdminIdentity?>
        val currentDevice = AtomicReference<String?>(own)
        val writes = AtomicInteger()
        val writtenDevice = AtomicReference<String?>()
        val removed = AtomicReference<String?>()
        val reads = AtomicInteger()
        private val transport: AdminTransport

        init {
            server.dispatcher = object : Dispatcher() {
                override fun dispatch(request: RecordedRequest): MockResponse {
                    val json = FerrexApiClient.DefaultJson
                    fun response(data: String) = MockResponse().setBody("""{"status":"success","data":$data}""")
                    if (request.method == "GET") reads.incrementAndGet()
                    return when {
                        request.path!!.endsWith("/permissions") -> response("""{"user_id":"${bound.get()?.userId}","permissions":{}}""")
                        request.path == "/api/v1/auth/device/list" -> response(json.encodeToString(devices.filterNot { it.id == removed.get() }.map {
                            if (it.id == writtenDevice.get()) it.copy(status = "revoked") else it
                        }))
                        request.path == "/api/v1/auth/device/trusted" -> response(json.encodeToString(misleadingTrust.filterNot { it.device_id == writtenDevice.get() }))
                        request.path == "/api/v1/auth/device/remove" && request.method == "POST" -> {
                            writes.incrementAndGet()
                            val id = json.parseToJsonElement(request.body.readUtf8()).objectValue().text("device_id")
                            writtenDevice.set(id)
                            if (!onlyRevoke) removed.set(id)
                            response("null")
                        }
                        request.path == "/api/v1/auth/device/revoke" && request.method == "POST" -> {
                            writes.incrementAndGet()
                            writtenDevice.set(json.parseToJsonElement(request.body.readUtf8()).objectValue().text("device_id"))
                            response("null")
                        }
                        else -> MockResponse().setResponseCode(404)
                    }
                }
            }
            server.start()
            identity = owner.copy(origin = server.url("/").toString().trimEnd('/'))
            bound = AtomicReference(identity)
            val auth = AuthInterceptor().apply { beginAuthOperation(identity.origin); setAccessToken("test-bearer") }
            transport = AdminTransport(OkHttpClient.Builder().addInterceptor(auth).build(), auth,
                deviceSessionId = { currentDevice.get() }) { bound.get() }
        }
        fun model(identity: AdminIdentity = this.identity) = AdminWorkspace(saved, transport, identity, AdminScanMemoryStore()).also {
            owners.put("owner", it); idle(it)
        }
        fun idle(model: AdminWorkspace) {
            val until = System.nanoTime() + TimeUnit.SECONDS.toNanos(5)
            while (model.busy && System.nanoTime() < until) Thread.sleep(10)
            assertFalse("Device read did not settle", model.busy)
        }
        override fun close() { owners.clear(); server.close() }
    }
}
