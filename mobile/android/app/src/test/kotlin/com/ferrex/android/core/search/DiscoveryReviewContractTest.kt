package com.ferrex.android.core.search

import com.ferrex.android.core.api.ApiResult
import com.ferrex.android.core.api.ServerConfig
import com.ferrex.android.core.contentaccess.ContentAccessSnapshot
import com.ferrex.android.core.library.ServerCacheScope
import kotlinx.coroutines.test.runTest
import kotlinx.serialization.encodeToString
import kotlinx.serialization.json.Json
import kotlinx.serialization.json.jsonObject
import kotlinx.serialization.json.jsonPrimitive
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.JsonPrimitive
import okhttp3.OkHttpClient
import okhttp3.mockwebserver.MockResponse
import okhttp3.mockwebserver.MockWebServer
import org.junit.Assert.*
import org.junit.Test

class DiscoveryReviewContractTest {
    private fun id(n: Int) = "00000000-0000-4000-8000-${n.toString().padStart(12, '0')}"
    private val work = SearchMediaId(SearchMediaType.Movie, id(5))
    private val authority = DiscoveryAuthority(id(1), id(2), 3, 4)
    private val grant = ContentAccessSnapshot(id(1), id(2), 3, 4, listOf(id(3)), "2026-10-18T00:00:00Z", "2026-10-19T00:00:00Z")
    private val request = DiscoveryRequest(id(4), "Quiet space adventures", DiscoveryPipelineOptions())
    private val rule = DiscoveryRule(1, request.filters, request.pipeline, request.prompt, emptyList(), request.filters, emptyList(), 8, false)
    private fun operation() = DiscoveryOperation(id(4), authority,
        DiscoveryRunRecord("succeeded", DiscoveryProposal(
            choices = listOf(DiscoveryChoice(work, "A title", GlobalSearchCard(id(5), work, id(3), "A title"), emptyList(), "")),
            coverage = DiscoveryCoverage(1, 1, true), id = id(6), runId = id(7), ownerId = id(1), serverId = id(2),
            policyRevision = 3, corpusRevision = 4, request = request,
        ), proposalId = id(6), runId = id(7)), "review-v1", rule)

    @Test fun operationRequiresCurrentAuthorityAndEveryProposalLink() {
        val op = operation()
        assertNull(op.admissionError(grant, id(4)))
        assertNotNull(op.admissionError(grant.copy(policyRevision = 5), id(4)))
        assertNotNull(op.admissionError(grant, id(8)))
        assertNotNull(op.copy(record = op.record.copy(proposalId = id(9))).admissionError(grant, id(4)))
        assertNotNull(op.copy(record = op.record.copy(proposal = op.record.proposal!!.copy(serverId = id(9)))).admissionError(grant, id(4)))
        assertNotNull(op.copy(record = op.record.copy(proposal = op.record.proposal!!.copy(request = request.copy(requestId = id(9))))).admissionError(grant, id(4)))
        assertNotNull(op.admissionError(grant.copy(permittedLibraryIds = emptyList()), id(4)))
    }

    @Test fun immutableRefinementUsesRealKindDiscriminatorsAndRejectsBodyChanges() {
        val request = DiscoveryRefinementRequest(id(8), id(6), "review-v1", listOf(work),
            scope = DiscoveryRefinementScope.Remaining, steering = DiscoverySteering(DiscoveryRefinementTarget.Title(work), "Less bleak"),
            keepMediaIds = listOf(work))
        val prepared = DiscoveryPreparedCommand.refine(request)
        val restored = DiscoveryCommandJson.decodeFromString<DiscoveryPreparedCommand>(DiscoveryCommandJson.encodeToString(prepared))
        restored.validate()
        assertEquals(prepared, restored)
        val wire = Json.parseToJsonElement(prepared.body).jsonObject
        assertEquals("remaining", wire.getValue("scope").jsonObject.getValue("kind").jsonPrimitive.content)
        assertEquals("title", wire.getValue("steering").jsonObject.getValue("target").jsonObject.getValue("kind").jsonPrimitive.content)
        assertThrows(IllegalArgumentException::class.java) { restored.copy(body = restored.body.replace("Less bleak", "Different")).validate() }
        assertThrows(IllegalArgumentException::class.java) { DiscoveryPreparedCommand.refine(request.copy(excludeMediaIds = listOf(work))) }
    }

    @Test fun transportSendsFrozenBytesAndReadsRequestIdentityWithoutStartingAgain() = runTest {
        MockWebServer().use { server ->
            val op = operation()
            server.enqueue(MockResponse().setResponseCode(200).setBody("""{"status":"success","data":{"proposal_id":"${id(6)}","run_id":"${id(7)}"}}"""))
            server.enqueue(MockResponse().setResponseCode(200).setBody("""{"status":"success","data":${DiscoveryCommandJson.encodeToString(op)}}"""))
            server.start()
            val scope = ServerCacheScope.from(server.url("/").toString(), id(1))
            val transport = OkHttpMediaSearchTransport(OkHttpClient(), ServerConfig().apply { setUrl(server.url("/").toString()) },
                captureReview = { DiscoveryReviewCredentials("fixture-token") { true } })
            val prepared = DiscoveryPreparedCommand.discover(request)
            assertTrue(transport.submitDiscoveryCommand(scope, prepared) is ApiResult.Success)
            val posted = server.takeRequest()
            assertEquals("/api/v1/discovery/runs", posted.path)
            assertEquals(prepared.body, posted.body.readUtf8())
            val read = transport.readDiscoveryOperation(scope, prepared.requestId) as ApiResult.Success
            assertNull(read.data.admissionError(grant, prepared.requestId))
            val get = server.takeRequest()
            assertEquals("GET", get.method)
            assertEquals("/api/v1/discovery/requests/${prepared.requestId}", get.path)
            assertEquals(0, get.bodySize)
            assertEquals(2, server.requestCount)
        }
    }

    @Test fun canonicalRuleRetainsAbsentOptionalFieldsThroughRecoveryAndSave() {
        val op = operation()
        val wire = Json.parseToJsonElement(DiscoveryCommandJson.encodeToString(op)).jsonObject
        val original = wire.getValue("rule").jsonObject
        val rawRule = JsonObject(original.filterKeys { it != "language" })
        val restored = DiscoveryCommandJson.decodeFromString<DiscoveryOperation>(JsonObject(wire + ("rule" to rawRule)).toString())
        assertEquals(rawRule, restored.canonicalRule)
        val again = DiscoveryCommandJson.decodeFromString<DiscoveryOperation>(DiscoveryCommandJson.encodeToString(restored))
        assertEquals(rawRule, again.canonicalRule)
        assertFalse(again.canonicalRule.containsKey("language"))
        assertNull(again.admissionError(grant, id(4)))
    }

    @Test fun scopedTransportCannotFollowMutableServerOrCredentialReplacement() = runTest {
        MockWebServer().use { server ->
            server.enqueue(MockResponse().setResponseCode(200).setBody("""{"status":"success","data":{"proposal_id":"${id(6)}","run_id":"${id(7)}"}}"""))
            server.start()
            val scope = ServerCacheScope.from(server.url("/").toString(), id(1))
            val config = ServerConfig().apply { setUrl(server.url("/").toString()) }
            var current = true
            val transport = OkHttpMediaSearchTransport(OkHttpClient(), config, captureReview = { DiscoveryReviewCredentials("fixture-token") { current } })
            config.setUrl("http://replacement.invalid")
            val command = DiscoveryPreparedCommand.discover(request)
            assertTrue(transport.submitDiscoveryCommand(scope, command) is ApiResult.Success)
            assertEquals("Bearer fixture-token", server.takeRequest().getHeader("Authorization"))
            current = false
            assertFalse(transport.submitDiscoveryCommand(scope, command) is ApiResult.Success)
            assertEquals(1, server.requestCount)
        }
    }
}
