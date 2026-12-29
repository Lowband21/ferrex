package com.ferrex.android.core.admin

import androidx.lifecycle.SavedStateHandle
import androidx.lifecycle.ViewModelStore
import com.ferrex.android.core.api.AuthInterceptor
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.test.resetMain
import kotlinx.coroutines.test.setMain
import okhttp3.OkHttpClient
import okhttp3.mockwebserver.Dispatcher
import okhttp3.mockwebserver.MockResponse
import okhttp3.mockwebserver.MockWebServer
import okhttp3.mockwebserver.RecordedRequest
import org.junit.After
import org.junit.Before
import org.junit.Test
import org.junit.Assert.*
import java.util.concurrent.CountDownLatch
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicBoolean

@OptIn(ExperimentalCoroutinesApi::class)
class AdminWorkspaceTest {
    private val owners = ViewModelStore()
    private val scanStores = java.util.WeakHashMap<SavedStateHandle, AdminScanReceiptStore>()
    @Before fun before() { Dispatchers.setMain(Dispatchers.Unconfined) }
    @After fun after() { owners.clear(); Dispatchers.resetMain() }
    private fun response(data: String) = MockResponse().setBody("""{"status":"success","data":$data}""")
    private fun model(server: MockWebServer, saved: SavedStateHandle = SavedStateHandle()): AdminWorkspace {
        val identity = AdminIdentity(server.url("/").toString().trimEnd('/'), "self", "session")
        val auth = AuthInterceptor().apply { beginAuthOperation(identity.origin); setAccessToken("test-bearer") }
        return AdminWorkspace(saved, AdminTransport(OkHttpClient.Builder().addInterceptor(auth).build(), auth) { identity }, identity,
            scanStores.getOrPut(saved) { AdminScanMemoryStore() }).also { owners.put("account", it); idle(it) }
    }
    private fun idle(model: AdminWorkspace) { val until = System.nanoTime() + TimeUnit.SECONDS.toNanos(5); while(model.busy && System.nanoTime() < until) Thread.sleep(10); assertFalse("Operation did not settle", model.busy) }
    private val permissionData = """{"user_id":"self","roles":[],"permissions":{"users:read":true,"users:manage_roles":true}}"""
    @Test fun signOutAllRequiresConfirmedAccountWideLogout() {
        MockWebServer().use { server ->
            server.enqueue(response(permissionData))
            server.start()
            val model = model(server)
            requireNotNull(server.takeRequest(1, TimeUnit.SECONDS)) // Initial permissions
            var signedOut = 0
            for (status in listOf(403, 503, 204)) {
                server.enqueue(MockResponse().setResponseCode(status))
                model.signOutAll { signedOut++ }
                idle(model)
                val request = requireNotNull(server.takeRequest(1, TimeUnit.SECONDS))
                assertEquals("POST", request.method)
                assertEquals("/api/v1/auth/logout-everywhere", request.path)
                assertEquals("Bearer test-bearer", request.getHeader("Authorization"))
                if (status == 204) {
                    assertFalse(model.error)
                    assertEquals(1, signedOut)
                } else {
                    assertTrue(model.error)
                    assertFalse(model.notice.isNullOrBlank())
                    assertEquals(0, signedOut)
                }
            }
            assertEquals(4, server.requestCount)
        }
    }
    @Test fun scanDetailsReadsLatestSnapshotAndRejectsDifferentScanIdentity() {
        MockWebServer().use { server ->
            var progress = """{"scan_id":"scan","latest":{"scan_id":"scan","library_id":"library","status":"canceled","completed_items":2553,"total_items":4880,"failed_items":616,"needs_attention_items":616}}"""
            val detailRequests = java.util.concurrent.atomic.AtomicInteger(0)
            server.dispatcher = object : Dispatcher() { override fun dispatch(request: RecordedRequest): MockResponse = when(request.path) {
                "/api/v1/users/self/permissions" -> response("""{"user_id":"self","permissions":{"libraries:scan":true}}""")
                "/api/v1/scan/active" -> response("""{"scans":[]}""")
                "/api/v1/scan/history?limit=100" -> response("""{"history":[]}""")
                "/api/v1/scan/progress?scan_id=scan" -> { detailRequests.incrementAndGet(); response(progress) }
                else -> MockResponse().setResponseCode(404)
            } }; server.start()
            val model = model(server); model.open("scans:library"); idle(model)
            val scan = AdminScan(scan_id = "scan", library_id = "library")
            model.scanDetails(scan); idle(model)
            assertFalse(model.error)
            assertEquals("Canceled · 2553 of 4880 items · 616 failed · 616 need attention.", model.scanProgress)
            progress = """{"scan_id":"scan"}"""
            model.scanDetails(scan); idle(model)
            assertEquals("No progress events yet.", model.scanProgress)
            progress = """{"scan_id":"scan","latest":{"scan_id":"other","library_id":"library"}}"""
            model.scanDetails(scan); idle(model)
            assertTrue(model.error); assertNull(model.scanProgress)
            assertTrue(model.notice!!.contains("different scan"))
            assertEquals(3, detailRequests.get())
        }
    }
    @Test fun backDuringScanDetailsDoesNotPublishProgressOnTheReturnRoute() {
        MockWebServer().use { server ->
            val entered = CountDownLatch(1); val release = CountDownLatch(1)
            server.dispatcher = object : Dispatcher() { override fun dispatch(request: RecordedRequest): MockResponse = when(request.path) {
                "/api/v1/users/self/permissions" -> response("""{"user_id":"self","permissions":{"libraries:scan":true}}""")
                "/api/v1/scan/active" -> response("""{"scans":[]}""")
                "/api/v1/scan/history?limit=100" -> response("""{"history":[]}""")
                "/api/v1/scan/progress?scan_id=scan" -> {
                    entered.countDown(); release.await(5, TimeUnit.SECONDS)
                    response("""{"scan_id":"scan","latest":{"scan_id":"scan","library_id":"library","status":"running"}}""")
                }
                else -> MockResponse().setResponseCode(404)
            } }; server.start()
            val model = model(server); model.open("scans:library"); idle(model)
            model.scanDetails(AdminScan(scan_id = "scan", library_id = "library"))
            assertTrue(entered.await(5, TimeUnit.SECONDS)); assertTrue(model.back())
            assertEquals("account", model.route)
            release.countDown(); idle(model)
            assertNull(model.scanProgress); assertNull(model.notice); assertFalse(model.error)
        }
    }
    @Test fun backDuringReadDoesNotSeedTheReturnRouteOrPublishLateProfile() {
        MockWebServer().use { server ->
            val entered = CountDownLatch(1); val release = CountDownLatch(1)
            server.dispatcher = object : Dispatcher() { override fun dispatch(request: RecordedRequest): MockResponse = when(request.path) {
                "/api/v1/users/self/permissions" -> response(permissionData)
                "/api/v1/users/me" -> { entered.countDown(); release.await(5, TimeUnit.SECONDS); response("""{"display_name":"Late profile"}""") }
                else -> MockResponse().setResponseCode(404)
            } }; server.start()
            val model = model(server); model.open("profile")
            assertTrue(entered.await(5, TimeUnit.SECONDS)); assertTrue(model.back()); release.countDown(); idle(model)
            assertEquals("account", model.route); assertFalse(model.drafts.containsKey("account")); assertFalse(model.drafts.containsKey("profile")); assertNull(model.notice)
        }
    }
    @Test fun revokeTrustAcceptsUntrustedDeviceWithoutRequiringDeviceDeletion() {
        MockWebServer().use { server ->
            val revoked = AtomicBoolean(false)
            server.dispatcher = object : Dispatcher() { override fun dispatch(request: RecordedRequest): MockResponse = when(request.path) {
                "/api/v1/users/self/permissions" -> response(permissionData)
                "/api/v1/auth/device/list" -> response("""[{"id":"device","name":"Phone","status":"active"}]""")
                "/api/v1/auth/device/trusted" -> response(if (revoked.get()) "[]" else """[{"device_id":"device","device_name":"Phone","platform":"android"}]""")
                "/api/v1/auth/device/revoke-trust" -> { revoked.set(true); response("null") }
                else -> MockResponse().setResponseCode(404)
            } }; server.start()
            val model = model(server); model.open("devices"); idle(model); model.confirmDeviceRemoval(requireNotNull(model.deviceRemoval("device", AdminDeviceAction.ForgetTrust))); idle(model)
            assertEquals("Trust forgotten.", model.notice); assertFalse(model.error); assertEquals(1, model.devices.size); assertTrue(model.trusted.isEmpty())
        }
    }
    @Test fun delegatedRoleManagerCanSaveRolesWithoutUserUpdateOrDeletePermission() {
        MockWebServer().use { server ->
            val assigned = AtomicBoolean(false)
            server.dispatcher = object : Dispatcher() { override fun dispatch(request: RecordedRequest): MockResponse = when {
                request.path == "/api/v1/users/self/permissions" -> response(permissionData)
                request.path!!.startsWith("/api/v1/users?") -> response("""{"total":1,"users":[{"id":"target","username":"qa","display_name":"QA"}]}""")
                request.path == "/api/v1/roles" -> response("""{"roles":[{"id":"role","name":"guest"}]}""")
                request.path == "/api/v1/users/target/permissions" -> response(if (assigned.get()) """{"user_id":"target","roles":[{"id":"role","name":"guest"}]}""" else """{"user_id":"target","roles":[]}""")
                request.path == "/api/v1/users/target/roles" && request.method == "PUT" -> { assertEquals("[\"role\"]", request.body.readUtf8()); assigned.set(true); response("null") }
                else -> MockResponse().setResponseCode(403)
            } }; server.start()
            val model = model(server); assertTrue(model.allowed("users:manage_roles")); assertFalse(model.canAdmin)
            model.open("user:target"); idle(model); model.select("role"); model.saveRoles(); idle(model)
            assertTrue(assigned.get()); assertEquals("Roles saved and verified.", model.notice); assertFalse(model.error)
        }
    }
    @Test fun forbiddenDestinationRetainsAccountAndDraftAndAllowsBack() {
        MockWebServer().use { server ->
            server.dispatcher = object : Dispatcher() { override fun dispatch(request: RecordedRequest): MockResponse = when(request.path) {
                "/api/v1/users/self/permissions" -> response(permissionData)
                "/api/v1/roles" -> MockResponse().setResponseCode(403).setBody("""{"error":"Permission denied"}""")
                else -> MockResponse().setResponseCode(404)
            } }; server.start()
            val model = model(server); model.edit("retained", "draft"); model.open("roles"); idle(model)
            assertTrue(model.error); assertFalse(model.mustSignIn); assertNotNull(model.permissions)
            assertTrue(model.refreshFailed)
            assertTrue(model.back()); idle(model)
            assertFalse(model.refreshFailed)
            assertEquals("account", model.route); assertEquals("draft", model.draft().text("retained"))
        }
    }

    @Test fun revokingCurrentSessionOffersSignInWithoutReplayingDeletion() {
        MockWebServer().use { server ->
            val deletes = java.util.concurrent.atomic.AtomicInteger(0)
            server.dispatcher = object : Dispatcher() { override fun dispatch(request: RecordedRequest): MockResponse = when {
                request.path == "/api/v1/users/self/permissions" -> response(permissionData)
                request.path == "/api/v1/users/sessions/current" && request.method == "DELETE" -> { deletes.incrementAndGet(); MockResponse().setResponseCode(204) }
                request.path == "/api/v1/users/sessions" && deletes.get() == 0 -> response("""[{"id":"current","user_id":"self"}]""")
                else -> MockResponse().setResponseCode(401).setBody("""{"error":"Session revoked"}""")
            } }; server.start()
            val model = model(server); model.open("sessions:self"); idle(model)
            model.revokeSession("current"); idle(model)
            assertTrue(model.mustSignIn); assertTrue(model.error); assertTrue(model.notice!!.contains("session has ended"))
            assertEquals(1, deletes.get())
        }
    }

    @Test fun rejectedPasswordRetainsSessionAndNonSecretProfileDraft() {
        MockWebServer().use { server ->
            val writes = java.util.concurrent.atomic.AtomicInteger(0)
            val saved = SavedStateHandle()
            server.dispatcher = object : Dispatcher() { override fun dispatch(request: RecordedRequest): MockResponse = when {
                request.path == "/api/v1/users/self/permissions" -> response(permissionData)
                request.path == "/api/v1/users/me" && request.method == "PUT" -> { writes.incrementAndGet(); MockResponse().setResponseCode(401).setBody("""{"error":"Current password is incorrect"}""") }
                request.path == "/api/v1/users/me" -> response("""{"display_name":"QA"}""")
                else -> MockResponse().setResponseCode(404)
            } }; server.start()
            val model = model(server, saved); model.open("profile"); idle(model); model.edit("display_name", "Retained QA")
            model.saveProfile("wrong-secret", "intended-secret"); idle(model)
            assertFalse(model.refreshFailed)
            assertFalse(model.mustSignIn); assertTrue(model.error); assertEquals("Retained QA", model.draft().text("display_name"))
            assertEquals(1, writes.get())
            val serialized = saved.get<String>("drafts").orEmpty()
            assertFalse(serialized.contains("wrong-secret")); assertFalse(serialized.contains("intended-secret"))
        }
    }

    @Test fun whitespacePasswordIsSentOnceAndRejectedInsteadOfReportedAsProfileOnlySave() {
        MockWebServer().use { server ->
            val writes = java.util.concurrent.atomic.AtomicInteger(0)
            server.dispatcher = object : Dispatcher() { override fun dispatch(request: RecordedRequest): MockResponse = when {
                request.path == "/api/v1/users/self/permissions" -> response(permissionData)
                request.path == "/api/v1/users/me" && request.method == "PUT" -> {
                    writes.incrementAndGet()
                    val body = kotlinx.serialization.json.Json.parseToJsonElement(request.body.readUtf8()).objectValue()
                    // Password bytes are not trimmed or silently discarded by the client.
                    if (body.text("new_password") == "   " && body.text("current_password") == "current-secret")
                        MockResponse().setResponseCode(400).setBody("""{"error":"Password does not meet the policy"}""")
                    else response("""{"display_name":"QA"}""")
                }
                request.path == "/api/v1/users/me" -> response("""{"display_name":"QA"}""")
                else -> MockResponse().setResponseCode(404)
            } }; server.start()
            val model = model(server); model.open("profile"); idle(model)
            model.saveProfile("current-secret", "   "); idle(model)
            assertEquals(1, writes.get()); assertTrue(model.error); assertFalse(model.mustSignIn)
            assertTrue(model.notice!!.contains("Password does not meet"))
        }
    }

    @Test fun acceptedScanIsReconciledByIdWhenHistoryOmitsCorrelation() {
        MockWebServer().use { server ->
            val starts = java.util.concurrent.atomic.AtomicInteger(0)
            val scan = java.util.UUID.randomUUID().toString()
            val canonical = java.util.UUID.randomUUID().toString()
            server.dispatcher = object : Dispatcher() { override fun dispatch(request: RecordedRequest): MockResponse = when(request.path) {
                "/api/v1/users/self/permissions" -> response("""{"user_id":"self","permissions":{"libraries:scan":true}}""")
                "/api/v1/scan/active" -> response("""{"scans":[]}""")
                "/api/v1/scan/history?limit=100" -> response(if (starts.get() == 0) """{"history":[]}""" else """{"history":[{"scan_id":"$scan","library_id":"library","status":"completed"}]}""")
                "/api/v1/libraries/library/scans:start" -> { starts.incrementAndGet(); response("""{"scan_id":"$scan","correlation_id":"$canonical","mode":"manual","status":"running","idempotency_key":"library-run-key","run_key":"library:library:mode:manual","disposition":"created"}""") }
                else -> MockResponse().setResponseCode(404)
            } }; server.start()
            val model = model(server); model.open("scans:library"); idle(model)
            model.startScan(); idle(model); model.startScan(); idle(model)
            assertEquals(1, starts.get()); assertEquals("Scan completed.", model.notice); assertFalse(model.error)
        }
    }

    @Test fun lostScanAcknowledgementUsesDurableHistoryWithoutAnotherStart() {
        MockWebServer().use { server ->
            val starts = java.util.concurrent.atomic.AtomicInteger(0)
            var createdId: String? = null
            server.dispatcher = object : Dispatcher() { override fun dispatch(request: RecordedRequest): MockResponse = when(request.path) {
                "/api/v1/users/self/permissions" -> response("""{"user_id":"self","permissions":{"libraries:scan":true}}""")
                "/api/v1/scan/active" -> response("""{"scans":[]}""")
                "/api/v1/scan/history?limit=100" -> response(createdId?.let { """{"history":[{"scan_id":"$it","library_id":"library","status":"completed"}]}""" } ?: """{"history":[]}""")
                "/api/v1/libraries/library/scans:start" -> {
                    starts.incrementAndGet()
                    createdId = kotlinx.serialization.json.Json.parseToJsonElement(request.body.readUtf8()).objectValue().text("correlation_id")
                    MockResponse().setResponseCode(503).setBody("""{"error":"Acknowledgement unavailable"}""")
                }
                else -> MockResponse().setResponseCode(404)
            } }; server.start()
            val model = model(server); model.open("scans:library"); idle(model)
            model.startScan(); idle(model); model.startScan(); idle(model)
            assertEquals(1, starts.get()); assertEquals("Scan completed.", model.notice); assertFalse(model.error)
        }
    }

    @Test fun uncertainReusedScanIsNotReplayedAfterRecreation() {
        MockWebServer().use { server ->
            val starts = java.util.concurrent.atomic.AtomicInteger(0)
            server.dispatcher = object : Dispatcher() { override fun dispatch(request: RecordedRequest): MockResponse = when(request.path) {
                "/api/v1/users/self/permissions" -> response("""{"user_id":"self","permissions":{"libraries:scan":true}}""")
                "/api/v1/scan/active" -> response("""{"scans":[]}""")
                "/api/v1/scan/history?limit=100" -> response("""{"history":[{"scan_id":"other-run","library_id":"library","status":"completed"}]}""")
                "/api/v1/libraries/library/scans:start" -> { starts.incrementAndGet(); MockResponse().setResponseCode(503).setBody("""{"error":"Acknowledgement unavailable"}""") }
                else -> MockResponse().setResponseCode(404)
            } }; server.start()
            val saved = SavedStateHandle()
            var model = model(server, saved); model.open("scans:library"); idle(model)
            model.startScan(); idle(model)
            model = model(server, saved); model.startScan(); idle(model)
            assertEquals(1, starts.get()); assertTrue(model.error)
            assertTrue(model.notice!!.contains("no scan was started"))
            val original = model.scanObservation!!.receipt!!.commandId
            model.checkScan(model.scanTarget()!!); idle(model)
            model.prepareScan(model.scanTarget()!!); idle(model)
            val preview = model.scanPreview!!
            assertEquals(AdminScanConsent.KeepUnresolved, preview.observation!!.consent)
            model.confirmScanPreview(preview); idle(model)
            assertEquals("Only an explicitly confirmed separate intent may start again", 2, starts.get())
            assertEquals(original, model.scanObservation!!.receipt!!.previous.single().commandId)
            assertNull(model.scanObservation!!.receipt!!.previous.single().terminal)
        }
    }

}
