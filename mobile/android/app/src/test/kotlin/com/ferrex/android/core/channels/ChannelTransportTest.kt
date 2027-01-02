package com.ferrex.android.core.channels

import com.ferrex.android.core.collections.CollectionMediaId
import com.ferrex.android.navigation.*
import kotlinx.coroutines.*
import kotlinx.serialization.*
import kotlinx.serialization.json.*
import okhttp3.mockwebserver.*
import org.junit.Assert.*
import org.junit.Test
import java.util.concurrent.TimeUnit
import java.util.concurrent.CountDownLatch
import java.util.concurrent.Executors
import java.util.concurrent.atomic.AtomicReference
import kotlin.coroutines.CoroutineContext
import okhttp3.ConnectionPool
import java.util.concurrent.atomic.AtomicBoolean
import java.util.concurrent.atomic.AtomicInteger

internal const val CH_CHANNEL = "10000000-0000-0000-0000-000000000001"
internal const val CH_DEVICE = "20000000-0000-0000-0000-000000000001"
internal const val CH_SESSION = "30000000-0000-0000-0000-000000000001"
internal const val CH_MEDIA = "40000000-0000-0000-0000-000000000001"
internal const val CH_OPERATION = "50000000-0000-0000-0000-000000000001"
internal const val CH_SOURCE = "60000000-0000-0000-0000-000000000001"
internal const val CH_VIEWING = "70000000-0000-0000-0000-000000000001"
internal const val CH_TURN = "80000000-0000-0000-0000-000000000001"
internal const val CH_OCCURRENCE = "90000000-0000-0000-0000-000000000001"
internal fun channelBinding(origin: String = "http://localhost:8080", login: String = "login") = ChannelBinding(
    RouteRestoreBinding(RouteRestoreIdentity(origin.trimEnd('/'), CH_CHANNEL, login, CH_SESSION), login, "grant", 1, setOf(CH_CHANNEL)), 1, 2, CH_DEVICE)
internal fun finiteTicket() = FinitePlaybackTicket(CH_OPERATION, CH_CHANNEL, CH_SESSION, CH_OCCURRENCE, 3, null, CollectionMediaId("episode", CH_MEDIA), 700)
internal fun personalTicket() = PersonalPlaybackTicket(finiteTicket(), ChannelViewingBinding(1, CH_TURN, CH_SOURCE, CH_VIEWING,
    CanonicalMediaKey.Episode("tmdb", 999, 2, 4), ProgressPolicy.Independent, CH_VIEWING, 0))
internal fun personalSkip() = ChannelMutation.personal(CH_CHANNEL, PersonalCommandRequest(CH_OPERATION, 3, 2, 1, CH_DEVICE,
    PersonalCommand.SkipTurn(personalTicket(), PersonalObservation(personalTicket(), 1, 8, 950, 1000))), ChannelNegotiation(true, true))
internal fun channelCapabilities(personal: Boolean = true) = ChannelCapabilities(1, 50, "selected_channel_only_v1", listOf("stop"), true, false, false,
    CollectionChannelCapability(1, true, 10000, 100000, 50, 5, "inactive_start_ack_v1"), if (personal) PersonalChannelCapability(1, 2, 2,
        listOf(SourceOrder.Ordered, SourceOrder.ShuffledRounds), listOf("one_item"), listOf(CollectionProcessing.AfterTurn),
        listOf(ProgressPolicy.Ordinary, ProgressPolicy.Independent), listOf(IndependentStart.FromOrdinary, IndependentStart.Beginning), listOf(CaughtUp.Wait),
        max_sources = 50, max_turn_items = 1, max_forecast_items = 50) else null)
internal inline fun <reified T> channelResponse(value: T) = MockResponse().setBody("""{"status":"success","data":${channelJson.encodeToString(value)}}""")
internal fun homeSummaryFixture(ids: List<String> = listOf(CH_CHANNEL, CH_SOURCE)) = HomeChannelSummariesV1(1,
    ChannelMode(80, CH_CHANNEL, CH_DEVICE, 90), listOf(HomeChannelSummaryV1(CH_CHANNEL, HomeChannelKindV1.Personal, "Weeknight mix", 2, CH_SESSION, 75,
        HomeChannelServerStateV1.Personal(PersonalSessionStatus.Playing), source_count = 0, future_empty = true,
        current = ChannelSummaryItemV1(CollectionMediaId("episode", CH_MEDIA), CanonicalMediaKey.Episode("tmdb", 999, 2, 8), "Leap to Faith", CH_OCCURRENCE, CH_TURN, CH_SOURCE),
        preview_stale = true)).filter { it.channel_id in ids }, ids.filter { it != CH_CHANNEL })

class ChannelTransportTest {
    @Test fun directoryVisitClosesAnIdleSocketOnIoBeforeTheNextRequestUsesANewConnection() = runBlocking {
        val server = MockWebServer(); server.start()
        val pool = ConnectionPool()
        val caller = Thread.currentThread()
        val retired = CountDownLatch(1)
        val retirementThread = AtomicReference<Thread>()
        val observeRetirement = AtomicBoolean(false)
        val executor = Executors.newSingleThreadExecutor { work -> Thread(work, "channel-cleanup-io") }
        val io = object : CoroutineDispatcher() {
            override fun dispatch(context: CoroutineContext, block: Runnable) {
                executor.execute {
                    val before = pool.idleConnectionCount()
                    block.run()
                    if (observeRetirement.get() && before == 1 && pool.idleConnectionCount() == 0) {
                        retirementThread.set(Thread.currentThread()); retired.countDown()
                    }
                }
            }
        }
        try {
            val transport = OkHttpChannelTransport({ ChannelCredentials("fixture") { true } }, io, pool)
            val binding = channelBinding(server.url("/").toString())
            repeat(2) { server.enqueue(channelResponse(ChannelModeResponse(ChannelMode(1, null, null, 1), emptyList()))) }
            assertTrue(transport.mode(binding, ChannelNegotiation(false, false)) is ChannelResult.Success)
            assertEquals(1, pool.idleConnectionCount())
            assertEquals(0, server.takeRequest(2, TimeUnit.SECONDS)!!.sequenceNumber)
            observeRetirement.set(true)
            // This call originates on the directory caller, as the Android Compose effect does.
            transport.beginDirectoryReadVisit()
            assertTrue("Idle socket retirement must execute on the injected I/O dispatcher", retired.await(2, TimeUnit.SECONDS))
            assertNotSame(caller, retirementThread.get())
            assertEquals(0, pool.idleConnectionCount())
            assertTrue(transport.mode(binding, ChannelNegotiation(false, false)) is ChannelResult.Success)
            val fresh = server.takeRequest(2, TimeUnit.SECONDS)!!
            assertEquals(0, fresh.sequenceNumber)
            assertEquals("GET", fresh.method)
            assertEquals(2, server.requestCount)
        } finally { pool.evictAll(); executor.shutdownNow(); server.shutdown() }
    }

    @Test fun authorityLostBeforeHeadersIsDistinctFromPeerDisconnectAndNeitherReadRetries() = runBlocking {
        val server = MockWebServer(); server.start()
        try {
            val binding = channelBinding(server.url("/").toString())
            val checks = AtomicInteger()
            val fenced = OkHttpChannelTransport({ ChannelCredentials("fenced") { checks.incrementAndGet() == 1 } })
            val refused = (fenced.mode(binding, ChannelNegotiation(false, false)) as ChannelResult.Failure).error
            assertEquals("channel_authority_changed", refused.code); assertNull(refused.httpStatus)
            assertEquals(ChannelDelivery.ReadOnly, refused.delivery)
            assertEquals(ChannelTransportFailure(ChannelTransportCause.AuthorityChanged, ChannelTransportRequest.Mode,
                false, ChannelTransportConnection.New), refused.transport)
            assertEquals(0, server.requestCount)

            server.enqueue(MockResponse().setSocketPolicy(SocketPolicy.DISCONNECT_AFTER_REQUEST))
            val live = OkHttpChannelTransport({ ChannelCredentials("current") { true } })
            val lost = (live.list(binding, ChannelNegotiation(false, false)) as ChannelResult.Failure).error
            assertEquals("channel_transport_unavailable", lost.code); assertNull(lost.httpStatus)
            assertEquals(ChannelDelivery.ReadOnly, lost.delivery)
            assertEquals(ChannelTransportFailure(ChannelTransportCause.PeerClosed, ChannelTransportRequest.Directory,
                true, ChannelTransportConnection.New), lost.transport)
            assertEquals(1, server.requestCount)
            assertEquals("GET", server.takeRequest().method)
        } finally { server.shutdown() }
    }
    /** A gateway answers for a server that restarts, and knows nothing of the command. What the server says itself is signed. */
    @Test fun onlyWhatTheServerSaysItselfIsAnAnswer() = runBlocking {
        val server = MockWebServer(); server.start()
        try {
            val binding = channelBinding(server.url("/").toString())
            val unheard = AtomicInteger()
            val transport = OkHttpChannelTransport({ ChannelCredentials("current", unanswered = { unheard.incrementAndGet() }) { true } })
            fun next(status: Int, signed: Boolean) = server.enqueue(MockResponse().setResponseCode(status)
                .setBody("""{"error":{"code":"channel_temporarily_unavailable"}}""").apply { if (signed) setHeader("X-Ferrex-Boot", "run") })
            for (status in 502..504) {
                next(status, signed = false)
                val lost = (transport.mutate(binding, personalSkip()) as ChannelResult.Failure).error
                assertEquals(ChannelFailure("channel_transport_unavailable", status, ChannelDelivery.Uncertain, CH_OPERATION), lost)
                assertTrue(lost.isAbsence)
                next(status, signed = false)
                val unread = (transport.mode(binding, ChannelNegotiation(false, false)) as ChannelResult.Failure).error
                assertTrue(unread.isAbsence); assertEquals(ChannelDelivery.ReadOnly, unread.delivery)
            }
            assertEquals(6, unheard.get())
            for ((status, signed) in listOf(502 to true, 503 to true, 504 to true, 500 to false)) {
                next(status, signed)
                val said = (transport.mutate(binding, personalSkip()) as ChannelResult.Failure).error
                assertEquals("channel_temporarily_unavailable", said.code); assertFalse(said.isAbsence)
            }
            assertEquals(6, unheard.get())
            server.shutdown()
            assertTrue((transport.mutate(binding, personalSkip()) as ChannelResult.Failure).error.isAbsence)
            assertEquals(7, unheard.get())
        } finally { server.shutdown() }
    }
    @Test fun homeReadsUseExactVersionedWireAndRefuseInvalidOrExecutableSummaryData() = runBlocking {
        val server = MockWebServer(); server.start()
        try {
            val binding = channelBinding(server.url("/ferrex/").toString()); val transport = OkHttpChannelTransport({ ChannelCredentials("current") { true } })
            server.enqueue(MockResponse().setBody("""{"status":"success","data":{"version":1,"presets":[{"preset":"future_kind","unsupported":{"x":1}}],"home_summaries_version":1,"independent_selection_version":null,"recent_activity_version":null}}"""))
            server.enqueue(channelResponse(homeSummaryFixture()))
            val descriptors = transport.standardDesktopCapabilities(binding) as ChannelResult.Success
            assertEquals(1, descriptors.value!!.home_summaries_version); assertTrue(descriptors.value.presets.isEmpty())
            val request = HomeChannelSummariesRequestV1(channel_ids = listOf(CH_CHANNEL, CH_SOURCE))
            val response = (transport.homeSummaries(binding, request, ChannelNegotiation(true, true)) as ChannelResult.Success).value!!
            assertEquals(HomeChannelServerStateV1.Personal(PersonalSessionStatus.Playing), response.cards.single().server_state)
            assertEquals(listOf(CH_SOURCE), response.unavailable_channel_ids); assertTrue(response.cards.single().future_empty); assertNotNull(response.cards.single().current)
            assertEquals("/ferrex/api/v1/channels/standard-desktop/capabilities?version=1", server.takeRequest().path)
            val post = server.takeRequest(); assertEquals("POST", post.method); assertEquals("Bearer current", post.getHeader("Authorization"))
            assertEquals("/ferrex/api/v1/channels/home-summaries?personal_channels_version=1&collection_source_version=1", post.path)
            assertEquals(channelRequestJson.encodeToString(request), post.body.readUtf8())
            assertTrue(transport.homeSummaries(binding, request.copy(channel_ids = listOf(CH_CHANNEL, CH_CHANNEL)), ChannelNegotiation(true, true)) is ChannelResult.Failure)
            assertTrue(transport.homeSummaries(binding, request.copy(channel_ids = List(21) { CH_CHANNEL }), ChannelNegotiation(true, true)) is ChannelResult.Failure)
            assertTrue(transport.homeSummaries(binding, request, ChannelNegotiation(true, false)) is ChannelResult.Failure); assertEquals(2, server.requestCount)
            val injected = channelJson.parseToJsonElement(channelJson.encodeToString(homeSummaryFixture())).jsonObject.let { JsonObject(it + ("ticket" to channelJson.encodeToJsonElement(personalTicket()))) }
            server.enqueue(MockResponse().setBody("""{"status":"success","data":$injected}"""))
            val malformed = transport.homeSummaries(binding, request, ChannelNegotiation(true, true)) as ChannelResult.Failure
            assertEquals(ChannelDelivery.ReadOnly, malformed.error.delivery); assertNull(malformed.error.operationId)
            server.takeRequest()
            server.enqueue(MockResponse().setBody("""{"status":"success","data":{"version":2,"mode":"future-shape"}}"""))
            assertNull((transport.homeSummaries(binding, request, ChannelNegotiation(true, true)) as ChannelResult.Success).value); server.takeRequest()
            server.enqueue(MockResponse().setResponseCode(404).setBody("""{"error":{"code":"not_found"}}"""))
            assertNull((transport.standardDesktopCapabilities(binding) as ChannelResult.Success).value); server.takeRequest()
            val missingId = homeSummaryFixture().copy(unavailable_channel_ids = emptyList())
            assertFalse(validHomeSummaries(request, missingId))
            val staleForecast = homeSummaryFixture().let { it.copy(cards = it.cards.map { card -> card.copy(next_preview = card.current!!.copy(occurrence_id = null, turn_id = null)) }) }
            assertFalse(validHomeSummaries(request, staleForecast))
            val finiteWire = channelJson.encodeToString(homeSummaryFixture().cards.single().copy(kind = HomeChannelKindV1.Finite,
                server_state = HomeChannelServerStateV1.Finite(FiniteSessionStatus.Exhausted), source_count = 1, future_empty = false))
            assertTrue(finiteWire.contains("\"server_state\":{\"finite\":\"exhausted\"}"))
            assertEquals(5, server.requestCount)
        } finally { server.shutdown() }
    }
    @Test fun followAndFollowingUseQualifiedOriginalWireWithoutACommandEchoOrImplicitRetry() = runBlocking {
        val server = MockWebServer(); server.start()
        try {
            val binding = channelBinding(server.url("/ferrex/").toString())
            val transport = OkHttpChannelTransport({ ChannelCredentials("scoped") { true } })
            val target = ChannelFollowTarget(CollectionMediaId("series", CH_MEDIA), CanonicalSeriesKey("tmdb", 999))
            val mutation = ChannelMutation.follow(target, ChannelNegotiation(true, true), CH_OPERATION)
            val receipt = FollowChannelResponse(personalDefinition().copy(follow_role = "normal_personal", sources = listOf(personalDraft().sources.single().copy(
                source = PersonalSource.Series(CollectionMediaId("series", CH_SESSION)), progress_policy = ProgressPolicy.Ordinary, independent_start = null))),
                CH_SOURCE, target.canonicalSeriesKey, true)
            server.enqueue(channelResponse(receipt))
            server.enqueue(channelResponse(FollowingResponse(listOf(FollowingMember(target.canonicalSeriesKey, CH_CHANNEL, CH_SOURCE)))))
            server.enqueue(MockResponse().setResponseCode(503).setBody("""{"error":{"code":"channel_temporarily_unavailable"}}"""))
            val ack = transport.mutate(binding, mutation) as ChannelResult.Success
            assertEquals(receipt, (ack.value as ChannelMutationValue.Follow).value)
            assertTrue(validAcknowledgement(binding, mutation, ack.value))
            val request = server.takeRequest(); assertEquals("POST", request.method)
            assertEquals("/ferrex/api/v1/channels/follow?personal_channels_version=1&collection_source_version=1", request.path)
            assertEquals("Bearer scoped", request.getHeader("Authorization")); assertEquals(mutation.body, request.body.readUtf8())
            val body = channelJson.parseToJsonElement(mutation.body).jsonObject
            assertEquals(setOf("command_id", "media_id"), body.keys)
            assertEquals(target.mediaId, channelJson.decodeFromJsonElement<CollectionMediaId>(body.getValue("media_id")))
            assertTrue(transport.following(binding, mutation.negotiation) is ChannelResult.Success)
            val get = server.takeRequest(); assertEquals("GET", get.method)
            assertEquals("/ferrex/api/v1/channels/following?personal_channels_version=1&collection_source_version=1", get.path)
            val failed = transport.mutate(binding, mutation) as ChannelResult.Failure
            assertEquals(ChannelDelivery.Uncertain, failed.error.delivery); assertEquals(mutation.operationId, failed.error.operationId)
            assertEquals(mutation.body, server.takeRequest().body.readUtf8()); assertEquals(3, server.requestCount)
            assertTrue(transport.following(binding, ChannelNegotiation(false, false)) is ChannelResult.Failure); assertEquals(3, server.requestCount)
        } finally { server.shutdown() }
    }
    @Test fun personalWrapperCannotDecodeFiniteTicketAndSkipRetainsBinding() {
        val ticket = personalTicket(); val raw = channelJson.encodeToString(ticket)
        assertTrue(raw.contains("\"viewing_binding\"")); assertFalse(raw.contains("\"ticket\""))
        assertEquals(ticket, channelJson.decodeFromString<PersonalPlaybackTicket>(raw))
        assertThrows(Exception::class.java) { channelJson.decodeFromString<PersonalPlaybackTicket>(channelJson.encodeToString(ticket.ticket)) }
        val command = personalSkip(); command.validate(CH_DEVICE)
        val body = channelJson.parseToJsonElement(command.body).jsonObject
        assertEquals("skip_turn", body.getValue("command").jsonObject.getValue("kind").jsonPrimitive.content)
        assertEquals("independent", body.getValue("command").jsonObject.getValue("ticket").jsonObject.getValue("viewing_binding").jsonObject.getValue("progress_policy").jsonPrimitive.content)
        assertThrows(Exception::class.java) { command.validate(CH_SESSION) }
    }
    @Test fun unknownCapabilityIsNotInterpretedAndMissingCapabilityRetainsFinite() {
        val raw = channelJson.encodeToString(channelCapabilities())
        val obj = channelJson.parseToJsonElement(raw).jsonObject
        val future = JsonObject(obj + ("personal_channels" to buildJsonObject { put("version", 99); put("progress_policies", buildJsonObject {}) }))
        val decoded = channelJson.decodeFromJsonElement<ChannelCapabilities>(future)
        assertFalse(decoded.personalSupported); assertTrue(decoded.finiteSupported)
        assertFalse(channelCapabilities(false).personalSupported)
    }
    @Test fun endpointsNegotiateAndMutationHasOneExactRequestWithoutOrdinaryReporter() = runBlocking {
        val server = MockWebServer(); server.start()
        try {
            val binding = channelBinding(server.url("/ferrex/").toString())
            val transport = OkHttpChannelTransport({ ChannelCredentials("frozen") { true } })
            server.enqueue(channelResponse(channelCapabilities()))
            server.enqueue(MockResponse().setBody("""{"status":"success","data":[]}"""))
            server.enqueue(MockResponse().setResponseCode(409).setBody("""{"error":{"code":"channel_preview_stale","delivery":"rejected"}}"""))
            assertTrue(transport.capabilities(binding) is ChannelResult.Success)
            assertTrue(transport.list(binding, ChannelNegotiation(true, true)) is ChannelResult.Success)
            val result = transport.mutate(binding, personalSkip()) as ChannelResult.Failure
            assertEquals(ChannelDelivery.Rejected, result.error.delivery); assertEquals("channel_preview_stale", result.error.code)
            assertEquals(CH_OPERATION, result.error.operationId)
            assertEquals("/ferrex/api/v1/channels/capabilities", server.takeRequest().path)
            assertEquals("/ferrex/api/v1/channels?personal_channels_version=1&collection_source_version=1", server.takeRequest().path)
            val request = server.takeRequest(); assertEquals("POST", request.method)
            assertEquals("/ferrex/api/v1/channel-mode/commands?personal_channels_version=1&collection_source_version=1", request.path)
            assertEquals(personalSkip().body, request.body.readUtf8()); assertEquals("Bearer frozen", request.getHeader("Authorization"))
            assertEquals(3, server.requestCount)
        } finally { server.shutdown() }
    }
    @Test fun absentAuthorityDoesNotDispatchAndRedirectsAndLostResponsesAreUncertain() = runBlocking {
        val server = MockWebServer(); val other = MockWebServer(); server.start(); other.start()
        try {
            val binding = channelBinding(server.url("/").toString())
            val absent = OkHttpChannelTransport({ null })
            assertEquals(ChannelDelivery.NotDispatched, (absent.mutate(binding, personalSkip()) as ChannelResult.Failure).error.delivery)
            assertEquals(0, server.requestCount)
            val transport = OkHttpChannelTransport({ ChannelCredentials("secret") { true } })
            server.enqueue(MockResponse().setResponseCode(307).setHeader("Location", other.url("/")))
            server.enqueue(MockResponse().setSocketPolicy(SocketPolicy.DISCONNECT_AFTER_REQUEST))
            server.enqueue(MockResponse().setBody("""{"status":"success","data":{}}"""))
            repeat(3) { assertEquals(ChannelDelivery.Uncertain, (transport.mutate(binding, personalSkip()) as ChannelResult.Failure).error.delivery) }
            assertEquals(0, other.requestCount); assertEquals(3, server.requestCount)
            repeat(3) { assertEquals(personalSkip().body, server.takeRequest().body.readUtf8()) }
        } finally { server.shutdown(); other.shutdown() }
    }
    @Test fun lateResponseCannotEnterReplacementAuthorityOrInvalidateItsLogin() = runBlocking {
        val server = MockWebServer(); server.start(); val current = AtomicBoolean(true)
        try {
            val binding = channelBinding(server.url("/").toString())
            val transport = OkHttpChannelTransport({ ChannelCredentials("old") { current.get() } })
            server.enqueue(MockResponse().setResponseCode(401).setBody("""{"error":{"code":"channel_authentication_required","delivery":"rejected"}}""").setBodyDelay(250, TimeUnit.MILLISECONDS))
            val pending = async(Dispatchers.Default) { transport.mutate(binding, personalSkip()) }
            assertNotNull(withContext(Dispatchers.IO) { server.takeRequest(2, TimeUnit.SECONDS) }); current.set(false)
            val failure = (pending.await() as ChannelResult.Failure).error
            assertEquals("channel_authority_changed", failure.code); assertEquals(ChannelDelivery.Uncertain, failure.delivery)
        } finally { server.shutdown() }
    }
    @Test fun finiteArchiveWithPersonalOnlyNegotiationDecodesActualLegacyDefinition() = runBlocking {
        val server = MockWebServer(); server.start()
        try {
            val binding = channelBinding(server.url("/").toString())
            val transport = OkHttpChannelTransport({ ChannelCredentials("token") { true } })
            val definition = FiniteChannelDefinition(CH_CHANNEL, 1, 2,
                FiniteChannelPreview(CH_OPERATION, 1, Long.MAX_VALUE, "hash",
                    FinitePreviewRequest("Saved lineup", CH_CHANNEL, source = FiniteSource.Manual(emptyList())), emptyList(), emptyList()), true)
            server.enqueue(channelResponse(definition))
            val mutation = ChannelMutation.archive(CH_CHANNEL, ChannelArchiveRequest(1, true), ChannelNegotiation(true, false), ChannelArchiveTarget.Finite)
            val result = transport.mutate(binding, mutation) as ChannelResult.Success
            assertEquals(definition, (result.value as ChannelMutationValue.LegacyArchive).value)
            val request = server.takeRequest()
            assertEquals("POST", request.method)
            assertEquals("/api/v1/channels/$CH_CHANNEL/archive?personal_channels_version=1", request.path)
            assertEquals("""{"expected_revision":1,"archived":true}""", request.body.readUtf8())
            assertFalse(mutation.canRetryIdentically)
            val unsupported = ChannelMutation.archive(CH_CHANNEL, ChannelArchiveRequest(1, true), ChannelNegotiation(false, false), ChannelArchiveTarget.Personal)
            assertEquals(ChannelDelivery.NotDispatched, (transport.mutate(binding, unsupported) as ChannelResult.Failure).error.delivery)
            assertEquals(1, server.requestCount)
        } finally { server.shutdown() }
    }
    @Test fun statusAloneDoesNotSettleMutationAndReadFailuresStayReadOnly() = runBlocking {
        val server = MockWebServer(); server.start()
        try {
            val binding = channelBinding(server.url("/").toString()); val transport = OkHttpChannelTransport({ ChannelCredentials("token") { true } })
            server.enqueue(MockResponse().setResponseCode(409).setBody("""{"error":"watch_state_initialization_required"}"""))
            server.enqueue(MockResponse().setResponseCode(409).setBody("""{"error":{"code":"watch_state_initialization_required","delivery":"rejected"}}"""))
            server.enqueue(MockResponse().setResponseCode(503).setBody("bad"))
            assertEquals(ChannelDelivery.Uncertain, (transport.mutate(binding, personalSkip()) as ChannelResult.Failure).error.delivery)
            assertEquals(ChannelDelivery.Rejected, (transport.mutate(binding, personalSkip()) as ChannelResult.Failure).error.delivery)
            assertEquals(ChannelDelivery.ReadOnly, (transport.list(binding, ChannelNegotiation(false, false)) as ChannelResult.Failure).error.delivery)
        } finally { server.shutdown() }
    }
}
