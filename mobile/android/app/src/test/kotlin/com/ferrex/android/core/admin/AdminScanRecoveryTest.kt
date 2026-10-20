package com.ferrex.android.core.admin

import com.ferrex.android.core.api.AuthInterceptor
import kotlinx.coroutines.runBlocking
import kotlinx.serialization.json.*
import okhttp3.OkHttpClient
import okhttp3.mockwebserver.*
import org.junit.Assert.*
import org.junit.Test
import java.nio.file.Files
import java.util.UUID
import java.util.concurrent.ConcurrentHashMap
import java.util.concurrent.atomic.AtomicInteger

class AdminScanRecoveryTest {
    private val json = com.ferrex.android.core.api.FerrexApiClient.DefaultJson
    private val library = UUID.randomUUID().toString()
    private fun response(value: JsonElement, code: Int = 200) = MockResponse().setResponseCode(code).setBody(buildJsonObject { put("status", "success"); put("data", value) }.toString())
    private fun row(scan: String, canonical: String, status: String) = buildJsonObject {
        put("scan_id", scan); put("library_id", library); put("mode", "manual"); put("correlation_id", canonical); put("status", status)
        put("sequence", 3); put("completed_items", 0); put("total_items", 0); put("retrying_items", 0); put("dead_lettered_items", 0)
        put("started_at", "2026-10-20T00:00:00Z"); put("updated_at", "2026-10-20T00:00:01Z")
        put("terminal_at", if (status in scanTerminals) JsonPrimitive("2026-10-20T00:00:01Z") else JsonNull); put("last_error", JsonNull)
    }
    private inner class Server : AutoCloseable {
        val server = MockWebServer()
        val posts = AtomicInteger(0); val globals = AtomicInteger(0)
        val rows = ConcurrentHashMap<String, JsonObject>(); val commands = ConcurrentHashMap<String, JsonObject>()
        var capabilityVersion = 1
        var capability = true; var hideCommands = false; var loseAck = false; var reused = false; var historyEmpty = false
        var initialReadFailure = false; var denyActive = false; var wrongCommand = false
        init {
            server.dispatcher = object : Dispatcher() {
                override fun dispatch(request: RecordedRequest): MockResponse {
                    val path = request.requestUrl!!.encodedPath
                    val prefix = "/api/v1/libraries/$library"
                    if (path == "$prefix/scans:capabilities") return if (!capability) MockResponse().setResponseCode(404) else response(buildJsonObject {
                        put("version",capabilityVersion); put("durable_run_status",true); put("durable_start_commands",true); put("start_command_replay",true); put("library_active_runs",true)
                    })
                    if (path == "$prefix/scans:active") return if (denyActive) MockResponse().setResponseCode(403) else response(buildJsonObject {
                        put("version",1); put("runs",JsonArray(rows.values.filter { it.text("status") !in scanTerminals }))
                    })
                    if (path.startsWith("$prefix/scan-commands/")) {
                        if (initialReadFailure) return MockResponse().setResponseCode(503)
                        val command = commands[path.substringAfterLast('/')].takeUnless { hideCommands }
                        val current = command?.let { c -> JsonObject(c + ("run" to rows.getValue(c["admission"]!!.objectValue().text("scan_id")))) }
                        return response(buildJsonObject { put("version",1); put("command", if (wrongCommand && current != null) JsonObject(current + ("command_id" to JsonPrimitive(UUID.randomUUID().toString()))) else current ?: JsonNull) })
                    }
                    if (path.startsWith("$prefix/scans/")) return response(buildJsonObject { put("version",1); put("run",rows[path.substringAfterLast('/')] ?: JsonNull) })
                    if (path == "$prefix/scans:start") {
                        posts.incrementAndGet()
                        val command = json.parseToJsonElement(request.body.readUtf8()).objectValue().text("correlation_id")
                        val actual = if (capability) UUID.randomUUID().toString() else command
                        val canonical = actual
                        val run = row(actual, canonical, "completed"); rows[actual] = run
                        val admission = buildJsonObject {
                            put("scan_id",actual); put("correlation_id",canonical); put("mode","manual"); put("status","pending")
                            put("idempotency_key","library-run-key"); put("run_key","library:$library:mode:manual"); put("disposition",if(reused) "reused" else "created")
                        }
                        if (capability) commands[command] = buildJsonObject {
                            put("command_id",command); put("library_id",library); put("mode","manual"); put("admission",admission)
                            put("run",run); put("admitted_at","2026-10-20T00:00:00Z")
                        }
                        return if (loseAck) MockResponse().setResponseCode(503).setBody("""{"error":"Acknowledgement unavailable"}""") else response(admission,if(reused)200 else 202)
                    }
                    if (path == "/api/v1/scan/active") {
                        globals.incrementAndGet()
                        if (capability) return MockResponse().setResponseCode(403)
                        if (initialReadFailure) return MockResponse().setResponseCode(503)
                        return response(buildJsonObject { put("scans",JsonArray(rows.values.filter { it.text("status") !in scanTerminals })) })
                    }
                    if (path == "/api/v1/scan/history") {
                        globals.incrementAndGet()
                        return if (capability) MockResponse().setResponseCode(403) else response(buildJsonObject { put("history",JsonArray(if(historyEmpty)emptyList()else rows.values.toList())) })
                    }
                    if (path == "/api/v1/scan/progress") return MockResponse().setResponseCode(404)
                    return MockResponse().setResponseCode(404)
                }
            }
            server.start()
        }
        fun engine(store: AdminScanReceiptStore, session: String = "session"): Pair<AdminScanRecovery, AdminScanOwner> {
            val identity = AdminIdentity(server.url("/").toString().trimEnd('/'),"self",session)
            val auth = AuthInterceptor().apply { beginAuthOperation(identity.origin); setAccessToken("test-bearer") }
            val transport = AdminTransport(OkHttpClient.Builder().addInterceptor(auth).build(),auth) { identity }
            return AdminScanRecovery(transport,identity,store) to AdminScanOwner(identity.origin,identity.userId)
        }
        override fun close() { server.close() }
    }
    @Test fun createdAndReusedLostAckResolveDifferentActualIdsWithoutGlobalMonitor() = runBlocking {
        for (reused in listOf(false,true)) Server().use { s ->
            s.reused=reused;s.loseAck=true;s.hideCommands=true
            val store=AdminScanMemoryStore();val (engine,owner)=s.engine(store)
            assertTrue(runCatching { engine.start(library,null,{}) }.isFailure)
            val original=store.read(owner,library)!!;assertTrue(original.dispatched);assertNull(original.acceptedId)
            s.hideCommands=false
            val checked=engine.check(library,{})
            assertEquals(original.commandId,checked.receipt!!.commandId)
            assertNotEquals(original.commandId,checked.run!!.scanId);assertNotEquals(original.commandId,checked.run.canonical)
            assertEquals(if(reused)"reused" else "created",checked.receipt.disposition)
            assertEquals("completed",checked.run.status);assertEquals(1,s.posts.get());assertEquals(0,s.globals.get())
        }
    }
    @Test fun diskReceiptAndTerminalFactSurviveNewLoginAndEmptyOldServerHistory() = runBlocking<Unit> {
        val directory=Files.createTempDirectory("admin-scan-test")
        Server().use { s ->
            s.capability=false
            val (engine,owner)=s.engine(AdminScanFileStore(directory={directory}))
            val first=engine.start(library,null,{})
            assertNotNull(first.receipt!!.terminal)
            s.historyEmpty=true
            val (reopened,_)=s.engine(AdminScanFileStore(directory={directory}),"new-session")
            assertTrue(reopened.local(library).savedTerminal)
            val checked=reopened.check(library,{})
            assertTrue(checked.savedTerminal);assertEquals(AdminScanConsent.Terminal,checked.consent)
            assertEquals(first.receipt.commandId,checked.receipt!!.commandId)
            assertNull(AdminScanFileStore(directory={directory}).read(owner.copy(userId="other"),library))
            assertEquals(1,s.posts.get())
        }
        directory.toFile().deleteRecursively()
    }
    @Test fun unknownOriginalRequiresDistinctConsentAndRemainsCheckable() = runBlocking {
        Server().use { s ->
            val store=AdminScanMemoryStore();val (engine,owner)=s.engine(store)
            val original=AdminScanReceipt(UUID.randomUUID().toString(),dispatched=true)
            store.update(owner,library){original}
            val checked=engine.check(library,{})
            assertNull(checked.run);assertEquals(AdminScanConsent.KeepUnresolved,checked.consent)
            assertTrue(runCatching{engine.separate(library,original.commandId,AdminScanConsent.Terminal,{})}.isFailure)
            val next=engine.separate(library,original.commandId,AdminScanConsent.KeepUnresolved,{})
            val old=next.receipt!!.previous.single();assertEquals(original.commandId,old.commandId);assertTrue(old.dispatched);assertNull(old.terminal)
            assertNotEquals(original.commandId,next.receipt.commandId);assertEquals(1,s.posts.get())
            assertNull(engine.check(library,{},original.commandId).previous[original.commandId]);assertEquals(1,s.posts.get())
            // The original caller-private receipt becomes readable later; Check
            // settles only that retained attempt without another admission.
            val binding = s.commands.getValue(next.receipt.commandId)
            s.commands[original.commandId] = JsonObject(binding + ("command_id" to JsonPrimitive(original.commandId)))
            val settled = engine.check(library,{},original.commandId)
            assertEquals("completed",settled.previous[original.commandId]!!.status)
            assertEquals(next.receipt.commandId,settled.receipt!!.commandId)
            assertEquals("completed",settled.receipt.previous.single().terminal!!.status)
            assertEquals(1,s.posts.get())
        }
    }
    @Test fun nullAndNoActivePermissionNeverBecomeTerminalOrNewAuthorization() = runBlocking {
        Server().use { s ->
            s.denyActive=true
            val store=AdminScanMemoryStore();val (engine,owner)=s.engine(store)
            val original=AdminScanReceipt(UUID.randomUUID().toString(),dispatched=true);store.update(owner,library){original}
            val checked=engine.check(library,{})
            assertNull(checked.run);assertNull(checked.consent);assertNull(checked.receipt!!.terminal)
            assertTrue(runCatching{engine.separate(library,original.commandId,AdminScanConsent.KeepUnresolved,{})}.isFailure)
            assertEquals(original,store.read(owner,library));assertEquals(0,s.posts.get())
        }
    }
    @Test fun initialReadFailureThenCheckNeverPostsUntilExplicitSameUuidStart() = runBlocking {
        Server().use { s ->
            s.initialReadFailure=true
            val store=AdminScanMemoryStore();val (engine,owner)=s.engine(store)
            assertTrue(runCatching{engine.start(library,null,{})}.isFailure)
            val original=store.read(owner,library)!!;assertFalse(original.dispatched);assertEquals(0,s.posts.get())
            s.initialReadFailure=false
            val checked=engine.check(library,{})
            assertNull(checked.consent);assertEquals(original.commandId,checked.receipt!!.commandId);assertEquals(0,s.posts.get())
            engine.start(library,original.commandId,{})
            assertEquals(original.commandId,store.read(owner,library)!!.commandId);assertEquals(1,s.posts.get())
        }
    }
    @Test fun bindingMismatchAndExpiredActionGuardPreserveReceipts() = runBlocking {
        Server().use { s ->
            val store=AdminScanMemoryStore();val (engine,owner)=s.engine(store)
            val first=engine.start(library,null,{})
            val saved=store.read(owner,library)
            s.wrongCommand=true
            assertTrue(runCatching{engine.check(library,{})}.isFailure)
            assertEquals(saved,store.read(owner,library));assertEquals(1,s.posts.get())
            assertTrue(runCatching{engine.separate(library,first.receipt!!.commandId,AdminScanConsent.Terminal){error("Expired visit/permission")}}.isFailure)
            assertEquals(saved,store.read(owner,library));assertEquals(1,s.posts.get())
        }
    }
    @Test fun corruptDurableStoreNeverDispatches() = runBlocking<Unit> {
        val directory=Files.createTempDirectory("admin-scan-corrupt")
        Server().use { s ->
            val store=AdminScanFileStore(directory={directory});val (engine,owner)=s.engine(store)
            val receipt=AdminScanReceipt(UUID.randomUUID().toString())
            store.update(owner,library){receipt}
            val file=Files.list(directory).use { it.findFirst().get() };Files.write(file,"broken".toByteArray())
            assertTrue(runCatching{engine.start(library,receipt.commandId,{})}.isFailure)
            assertEquals("broken",String(Files.readAllBytes(file)));assertEquals(0,s.posts.get())
        }
        directory.toFile().deleteRecursively()
    }
    @Test fun unsupportedAdvertisementIsNotLegacyAbsenceOrAliasRecovery() = runBlocking {
        Server().use { s ->
            val store=AdminScanMemoryStore();val (engine,owner)=s.engine(store)
            val original=AdminScanReceipt(UUID.randomUUID().toString(),dispatched=true)
            store.update(owner,library){original};s.rows[original.commandId]=row(original.commandId,original.commandId,"completed")
            s.capabilityVersion=2
            val failure=runCatching{engine.check(library,{})}.exceptionOrNull()
            assertTrue(failure is AdminFailure);assertTrue(failure!!.message!!.contains("unsupported"))
            assertEquals(original,store.read(owner,library));assertEquals(0,s.globals.get());assertEquals(0,s.posts.get())
        }
    }

    @Test fun terminalEvidenceRejectsContradictoryRunStateWithoutReplacingReceipt() = runBlocking {
        Server().use { s ->
            val store=AdminScanMemoryStore();val (engine,owner)=s.engine(store)
            val first=engine.start(library,null,{})
            val saved=store.read(owner,library)
            val scan=first.run!!.scanId
            s.rows[scan]=row(scan,scan,"running")
            val failure=runCatching{engine.check(library,{})}.exceptionOrNull()
            assertTrue(failure is AdminFailure);assertTrue(failure!!.message!!.contains("contradicts"))
            assertEquals(saved,store.read(owner,library));assertTrue(engine.local(library).savedTerminal)
            assertEquals(1,s.posts.get())
        }
    }

}
