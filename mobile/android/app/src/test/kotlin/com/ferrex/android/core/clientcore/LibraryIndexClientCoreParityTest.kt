package com.ferrex.android.core.clientcore

import com.ferrex.android.core.browse.BrowseSortField
import com.ferrex.android.core.browse.LIBRARY_INDEX_MAX_MEMBERS
import com.ferrex.android.core.browse.LibraryBrowseQuery
import com.ferrex.android.core.browse.LibraryCatalogEntry
import com.ferrex.android.core.browse.LibraryCatalogRequest
import com.ferrex.android.core.browse.LibraryCatalogResponse
import com.ferrex.android.core.browse.LibraryIndexBinding
import com.ferrex.android.core.browse.LibraryIndexCapabilities
import com.ferrex.android.core.browse.LibraryIndexCredentials
import com.ferrex.android.core.browse.LibraryIndexResult
import com.ferrex.android.core.browse.OkHttpLibraryIndexTransport
import com.ferrex.android.core.browse.decodeIndexEnvelope
import com.ferrex.android.core.browse.indexJson
import com.ferrex.android.core.collections.CollectionMediaId
import com.ferrex.android.core.collections.collectionCanonicalHash
import com.ferrex.android.navigation.RouteRestoreBinding
import com.ferrex.android.navigation.RouteRestoreIdentity
import com.ferrex.connectivity.CatalogIndexCount
import com.ferrex.connectivity.CatalogIndexHandle
import com.ferrex.connectivity.CatalogIndexItem
import com.ferrex.connectivity.CatalogIndexStamp
import com.ferrex.connectivity.CatalogIndexSummary
import com.ferrex.connectivity.CatalogMediaKind
import com.ferrex.connectivity.ResponseException
import kotlinx.coroutines.runBlocking
import kotlinx.coroutines.withTimeout
import kotlinx.serialization.builtins.ListSerializer
import kotlinx.serialization.json.JsonArray
import kotlinx.serialization.json.JsonElement
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.JsonPrimitive
import kotlinx.serialization.json.jsonArray
import kotlinx.serialization.json.jsonObject
import kotlinx.serialization.json.jsonPrimitive
import kotlinx.serialization.json.long
import okhttp3.mockwebserver.Dispatcher
import okhttp3.mockwebserver.MockResponse
import okhttp3.mockwebserver.MockWebServer
import okhttp3.mockwebserver.RecordedRequest
import org.junit.AfterClass
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test

/**
 * The library catalog index (`POST /api/v1/libraries/indices/all`) through both decoders, on ferrex-client-core's
 * corpus (catalog_index, and the AppError bodies in errors).
 *
 * Android's side is production code: [OkHttpLibraryIndexTransport.read] (byte bound, UTF-8, HomeJsonBounds, envelope,
 * DTOs, error classification) over MockWebServer answering with the corpus bytes, then
 * [LibraryCatalogResponse.validateAllForCollection], the check LibraryIndexController applies before it admits an
 * index. The request is the one LibraryCatalogRequest.forCollection builds for the default query and both kinds, with
 * the answer's request ID; the session is the one the answer is stamped for, reading the libraries its normalized
 * query names. client-core's side is CatalogIndexHandle (summary and every window) plus the checks CatalogIndex's
 * documentation leaves to the caller. [Divergence] names every disagreement.
 */
class LibraryIndexClientCoreParityTest {
    private data class IndexProjection(val summary: CatalogIndexSummary, val items: List<CatalogIndexItem>)
    private data class Preparing(val retryAfterSeconds: Long)

    private class Session(
        val requestId: String, val account: String, val server: String, val policy: Long, val corpus: Long,
        val libraries: Set<String>, val query: LibraryBrowseQuery,
    ) {
        /** What LibraryIndexController sends for this query and both kinds, with the answer's request ID. */
        val request = LibraryCatalogRequest.forCollection(query.canonical(), null).copy(request_id = requestId)

        companion object {
            /** The session and request [fixture] answers, read from it as rendered. */
            fun of(fixture: CorpusFixture): Session {
                val data = fixture.data
                val stamp = data.getValue("stamp").jsonObject
                val normalized = data["normalized_query"] as? JsonObject
                val libraries = normalized?.getValue("filters")?.jsonObject?.getValue("library_ids")?.jsonArray
                    ?.mapTo(linkedSetOf()) { it.jsonPrimitive.content }.orEmpty()
                val query = LibraryBrowseQuery()
                if (normalized != null) assertEquals("$fixture answers the default query over its libraries; update the " +
                    "parity test's request if the corpus changed its query", query.normalizedAllForCollection(libraries, null), normalized)
                return Session(data.getValue("request_id").jsonPrimitive.content, stamp.getValue("account_id").jsonPrimitive.content,
                    stamp.getValue("server_id").jsonPrimitive.content, stamp.getValue("policy_revision").jsonPrimitive.long,
                    stamp.getValue("corpus_revision").jsonPrimitive.long, libraries, query)
            }
        }
    }

    /** One MockWebServer and one production transport for the class. */
    private class AndroidIndex : AutoCloseable {
        private val server = MockWebServer()
        @Volatile private var answer: Case? = null
        init {
            server.dispatcher = object : Dispatcher() {
                override fun dispatch(request: RecordedRequest): MockResponse =
                    answer?.takeIf { request.path == "/api/v1/libraries/indices/all" }?.response() ?: MockResponse().setResponseCode(404)
            }
            server.start()
        }
        private val origin = server.url("/").newBuilder().host("127.0.0.1").build().toString().trimEnd('/')
        private val transport = OkHttpLibraryIndexTransport { LibraryIndexCredentials("parity") { true } }

        fun binding(session: Session) = LibraryIndexBinding(RouteRestoreBinding(RouteRestoreIdentity(origin, session.account,
            "parity", session.server), "parity", "grant", 1, session.libraries), session.policy, session.corpus)

        fun read(session: Session, case: Case): LibraryIndexResult<LibraryCatalogResponse> {
            answer = case
            return runBlocking { withTimeout(15_000) { transport.read(binding(session), session.request) } }
        }

        override fun close() = server.shutdown()
    }

    companion object {
        private val android by lazy { AndroidIndex() }
        @JvmStatic @AfterClass fun shutdown() = android.close()
    }

    // ---- client-core

    private fun core(case: Case): Outcome = try {
        CatalogIndexHandle.decode(case.status.toUShort(), case.retryAfter, case.body).use { handle ->
            val items = mutableListOf<CatalogIndexItem>()
            var window = handle.window(0u, UInt.MAX_VALUE)
            while (true) {
                items += window.items
                if (!window.hasMore) break
                window = handle.window(window.offset + window.items.size.toUInt(), UInt.MAX_VALUE)
            }
            Outcome.Reads(IndexProjection(handle.summary(), items))
        }
    } catch (e: ResponseException) {
        if (e is ResponseException.Preparing) Outcome.Reads(Preparing(e.retryAfterSeconds.toLong())) else Outcome.Fails(e.describe())
    }

    /** The caller's checks CatalogIndex documents, for this request (no `expected`, both kinds) and session. */
    private fun hosted(outcome: Outcome, session: Session): Outcome {
        val index = (outcome as? Outcome.Reads)?.projection as? IndexProjection ?: return outcome
        val summary = index.summary
        val refusal = when {
            summary.requestId != session.requestId -> "another request's index"
            summary.stamp.accountId != session.account || summary.stamp.serverId != session.server ||
                summary.stamp.policyRevision != session.policy || summary.stamp.corpusRevision != session.corpus -> "another session's stamp"
            summary.total > LIBRARY_INDEX_MAX_MEMBERS.toUInt() -> "more keys than asked for"
            !session.query.narrowsMembership && (summary.movies.total != summary.movies.matched ||
                summary.series.total != summary.series.matched) -> "an unnarrowed query's totals are not its matches"
            index.items.any { it.libraryId !in session.libraries } -> "a key from a library the session may not read"
            else -> null
        }
        return refusal?.let { Outcome.Fails("host: $it") } ?: outcome
    }

    // ---- Android

    private fun androidDecoded(session: Session, case: Case): Outcome = decoded(android.read(session, case))

    private fun decoded(read: LibraryIndexResult<LibraryCatalogResponse>): Outcome = when (read) {
        is LibraryIndexResult.Success -> Outcome.Reads(projection(read.value))
        is LibraryIndexResult.Preparing -> Outcome.Reads(Preparing(read.retryAfterSeconds))
        is LibraryIndexResult.Failure -> Outcome.Fails(read.message)
        is LibraryIndexResult.Unsupported -> Outcome.Fails(read.message)
        is LibraryIndexResult.Incomplete -> Outcome.Fails("incomplete")
    }

    /** Android's index as LibraryIndexController admits it: the transport's read, then validateAllForCollection. */
    private fun androidAdmitted(session: Session, case: Case): Outcome = when (val read = android.read(session, case)) {
        is LibraryIndexResult.Success -> try {
            read.value.validateAllForCollection(android.binding(session), session.request, LIBRARY_INDEX_MAX_MEMBERS)
            Outcome.Reads(projection(read.value))
        } catch (e: Exception) {
            val line = e.stackTrace.firstOrNull { it.methodName == "validateAllForCollection" }?.lineNumber
            Outcome.Fails("validateAllForCollection" + (line?.let { " line $it" } ?: ""))
        }
        else -> decoded(read)
    }

    /** Android's index, restated in client-core's projection types. */
    private fun projection(index: LibraryCatalogResponse): Any = runCatching {
        fun count(total: Int, matched: Int) = CatalogIndexCount(total.u64(), matched.u64())
        IndexProjection(
            CatalogIndexSummary(index.request_id, with(index.stamp) {
                CatalogIndexStamp(account_id, server_id, policy_revision, corpus_revision, catalog_sequence, watch_sequence)
            }, index.items.size.toUInt(), count(index.counts.movies.total, index.counts.movies.matched),
                count(index.counts.series.total, index.counts.series.matched)),
            index.items.map { entry ->
                CatalogIndexItem(entry.media_id.id, when (entry.media_id.kind) {
                    "movie" -> CatalogMediaKind.MOVIE
                    "series" -> CatalogMediaKind.SERIES
                    else -> error("a ${entry.media_id.kind} key")
                }, entry.library_id)
            },
        )
    }.getOrElse { Unrepresentable(it.message ?: it.toString()) }

    /**
     * [fixture] made an answer Android admits for its own request: an unnarrowed query's totals set to its matches,
     * and the observation's two hashes set to the canonical hashes Android computes. Nothing else changes.
     */
    private fun admissible(fixture: CorpusFixture, session: Session): JsonObject {
        var body = fixture.json
        val data = fixture.data
        if (!session.query.narrowsMembership) for (kind in listOf("movies", "series")) {
            val matched = data.getValue("counts").jsonObject.getValue(kind).jsonObject.getValue("matched")
            body = body.edited(listOf("data", "counts", kind, "total")) { matched }
        }
        if (data["observation"] is JsonObject) {
            val normalized = session.query.normalizedAllForCollection(session.libraries, null)
            val entries = indexJson.decodeFromJsonElement(ListSerializer(LibraryCatalogEntry.serializer()), data.getValue("items"))
            body = body.edited(listOf("data", "observation", "query_hash")) { JsonPrimitive(collectionCanonicalHash(normalized)) }
            body = body.edited(listOf("data", "observation", "ordered_membership_hash")) {
                JsonPrimitive(collectionCanonicalHash(indexJson.encodeToJsonElement(ListSerializer(CollectionMediaId.serializer()), entries.map { it.media_id })))
            }
        }
        val changed = jsonDifferences(fixture.json, body).toSet()
        assertTrue("$fixture: the admissible answer changes only totals and the proof's hashes, not $changed",
            changed.all { it in setOf("/data/counts/movies/total", "/data/counts/series/total",
                "/data/observation/query_hash", "/data/observation/ordered_membership_hash") })
        return body as JsonObject
    }

    private fun rendered(fixture: CorpusFixture) = Case(fixture.family, fixture.name, "", "$", null, fixture.bytes)

    /** [body] with its observation's membership hash recomputed from its keys, as Android computes it. */
    private fun reproved(body: JsonElement): JsonElement {
        val data = (body as JsonObject).getValue("data").jsonObject
        if (data["observation"] !is JsonObject) return body
        val entries = runCatching {
            indexJson.decodeFromJsonElement(ListSerializer(LibraryCatalogEntry.serializer()), data.getValue("items"))
        }.getOrNull() ?: return body
        return body.edited(listOf("data", "observation", "ordered_membership_hash")) {
            JsonPrimitive(collectionCanonicalHash(indexJson.encodeToJsonElement(ListSerializer(CollectionMediaId.serializer()), entries.map { it.media_id })))
        }
    }

    /**
     * The structural rules CatalogIndex::decode states it checks (catalog_index.rs `validated`), each broken once, so
     * each one Android refuses (checked by the ledger). An
     * edit to the keys keeps the observation's membership hash true to the edited keys, so Android refuses for the
     * rule itself, not for the proof.
     */
    private fun indexRules(fixture: String, base: JsonObject): List<Case> {
        val cases = mutableListOf<Case>()
        fun rule(label: String, pointer: String, change: (JsonElement) -> JsonElement?) {
            val edited = base.edited(pointer.split('/').drop(1), change)
            cases += editedBody("catalog_index", fixture, if (pointer.startsWith("/data/items")) reproved(edited) else edited,
                pointer, Probe.RULE, label, androidReads = false)
        }
        val data = base.getValue("data").jsonObject
        rule("schema version 2", "/data/schema_version") { JsonPrimitive(2) }
        rule("an incomplete index", "/data/complete") { JsonPrimitive(false) }
        rule("a nil request id", "/data/request_id") { JsonPrimitive(NIL_ID) }
        rule("a nil account", "/data/stamp/account_id") { JsonPrimitive(NIL_ID) }
        rule("a nil server", "/data/stamp/server_id") { JsonPrimitive(NIL_ID) }
        rule("a negative catalog sequence", "/data/stamp/catalog_sequence") { JsonPrimitive(-1) }
        rule("a negative watch sequence", "/data/stamp/watch_sequence") { JsonPrimitive(-1) }
        val items = data.getValue("items").jsonArray.map { it.jsonObject }
        if (items.isEmpty()) return cases
        val (kind, id) = items.first().getValue("media_id").jsonObject.entries.single()
        rule("a nil media id", "/data/items/0/media_id/$kind") { JsonPrimitive(NIL_ID) }
        rule("a nil library id", "/data/items/0/library_id") { JsonPrimitive(NIL_ID) }
        for (other in listOf("Season", "Episode")) rule("a $other key", "/data/items/0/media_id") { JsonObject(mapOf(other to id)) }
        val twin = items.indices.drop(1).firstOrNull { items[it].getValue("media_id").jsonObject.keys == setOf(kind) }
        if (twin != null) rule("a duplicate media id", "/data/items/$twin/media_id") { items.first().getValue("media_id") }
        val partition = if (kind == "Movie") "movies" else "series"
        val positions = data.getValue(partition).jsonArray
        if (positions.size >= 2) rule("positions out of order", "/data/$partition") { JsonArray(positions.reversed()) }
        rule("a missing position", "/data/$partition") { JsonArray(positions.dropLast(1)) }
        rule("an extra position", "/data/$partition") { JsonArray(positions + JsonPrimitive(items.size)) }
        val matched = data.getValue("counts").jsonObject.getValue(partition).jsonObject.getValue("matched").jsonPrimitive.long
        rule("matched is not the listed count", "/data/counts/$partition") {
            JsonObject(mapOf("matched" to JsonPrimitive(matched + 1), "total" to JsonPrimitive(matched + 1)))
        }
        rule("total below matched", "/data/counts/$partition/total") { JsonPrimitive(matched - 1) }
        return cases
    }

    // ---- the comparisons

    /**
     * Each fixture as rendered decodes to the same projection on both sides; the shape probes, the HomeJsonBounds
     * cases and the caller's checks then run against the admissible form of each fixture, which both sides admit.
     */
    @Test fun indexReadsTheSame() {
        val ledger = ParityLedger("catalog_index")
        val visited = mutableSetOf<String>()
        for (fixture in ClientCoreCorpus.fixtures("catalog_index")) {
            val session = Session.of(fixture)
            fun compare(case: Case) = ledger.compare(case, androidAdmitted(session, case), hosted(core(case), session))
            val asRendered = rendered(fixture)
            val decoded = core(asRendered)
            assertTrue("$asRendered: client-core decodes it", decoded is Outcome.Reads)
            assertEquals("$asRendered: both decoders project the same index", decoded, androidDecoded(session, asRendered))

            val base = admissible(fixture, session)
            val admitted = Case(fixture.family, fixture.name, "", "$", null, base.toString().encodeToByteArray())
            val coreAdmitted = core(admitted)
            assertTrue("$fixture, admissible: client-core decodes it", coreAdmitted is Outcome.Reads)
            assertEquals("$fixture, admissible: Android admits it, to the same projection", coreAdmitted, androidAdmitted(session, admitted))
            assertEquals("$fixture, admissible: the host checks admit it", coreAdmitted, hosted(coreAdmitted, session))
            compare(admitted)
            shapeProbes(fixture.family, fixture.name, base, ClientCoreCorpus.shape(fixture.family), visited).forEach(::compare)
            boundsProbes(fixture.family, fixture.name, base).forEach(::compare)
            // Against the decode alone: every rule is one CatalogIndex::decode states, and several (the nil request,
            // account, server and library ids, a total below matched) would also fail the caller's checks, which
            // would hide a rule the decode stopped enforcing.
            indexRules(fixture.name, base).forEach { ledger.compare(it, androidAdmitted(session, it), core(it)) }

            // Valid answers to another request or session: client-core decodes them; the caller's checks refuse them.
            val data = base.getValue("data").jsonObject
            val policy = data.getValue("stamp").jsonObject.getValue("policy_revision").jsonPrimitive.long
            val others = mutableListOf(
                editedCase(fixture.family, fixture.name, base, "/data/request_id", Probe.HOST_REQUEST_ID) { JsonPrimitive(OTHER_ID) },
                editedCase(fixture.family, fixture.name, base, "/data/stamp/account_id", Probe.HOST_ACCOUNT) { JsonPrimitive(OTHER_ID) },
                editedCase(fixture.family, fixture.name, base, "/data/stamp/policy_revision", Probe.HOST_AUTHORITY) { JsonPrimitive(policy + 1) },
            )
            if (data.getValue("items").jsonArray.isNotEmpty())
                others += editedCase(fixture.family, fixture.name, base, "/data/items/0/library_id", Probe.HOST_LIBRARY) { JsonPrimitive(OTHER_ID) }
            for (other in others) {
                assertTrue("$other: client-core decodes it", core(other) is Outcome.Reads)
                assertTrue("$other: the caller's check refuses it", hosted(core(other), session) is Outcome.Fails)
                compare(other)
            }
        }
        val unreached = ClientCoreCorpus.shape("catalog_index").plainPaths - visited
        assertTrue("the probes reach every path of client-core's catalog_index shape, not $unreached", unreached.isEmpty())
        ledger.finish()
    }

    /**
     * Finding for the corpus owner: catalog_index/all_libraries is not an answer to any request this client sends.
     * Its totals exceed its matches under an unfiltered query, and its observation carries placeholder hashes.
     * Android refuses it; client-core decodes it, and only the caller's documented totals check refuses it. With the
     * totals made consistent, Android still refuses the placeholder proof and client-core does not
     * ([Divergence.INDEX_PROOF_UNCHECKED]). The admissible form [indexReadsTheSame] probes changes exactly these fields.
     */
    @Test fun aRenderedFixtureThatAnswersNoRequest() {
        for (fixture in ClientCoreCorpus.fixtures("catalog_index")) {
            val session = Session.of(fixture)
            val asRendered = rendered(fixture)
            val base = admissible(fixture, session)
            if (base == fixture.json) {
                assertTrue("$asRendered: Android admits it", androidAdmitted(session, asRendered) is Outcome.Reads)
                continue
            }
            assertTrue("$asRendered: Android refuses it", androidAdmitted(session, asRendered) is Outcome.Fails)
            assertTrue("$asRendered: client-core decodes it", core(asRendered) is Outcome.Reads)
            val totalsOnly = (fixture.json as JsonObject).let { body ->
                listOf("movies", "series").fold(body as JsonElement) { partial, kind ->
                    partial.edited(listOf("data", "counts", kind, "total")) { base.getValue("data").jsonObject.getValue("counts").jsonObject.getValue(kind).jsonObject.getValue("total") }
                }
            }
            val consistent = Case(fixture.family, fixture.name, "/data/counts", "$.data.counts", null, totalsOnly.toString().encodeToByteArray())
            if (jsonDifferences(fixture.json, totalsOnly).isNotEmpty())
                assertEquals("$asRendered: only the caller's totals check refuses it", Outcome.Fails("host: an unnarrowed query's totals are not its matches"),
                    hosted(core(asRendered), session))
            if (fixture.data["observation"] is JsonObject && jsonDifferences(totalsOnly, base).isNotEmpty()) {
                assertTrue("$consistent: Android refuses the placeholder proof", androidAdmitted(session, consistent) is Outcome.Fails)
                assertTrue("$consistent: client-core does not check the proof", hosted(core(consistent), session) is Outcome.Reads)
            }
        }
    }

    /**
     * The AppError corpus at the index endpoint, as rendered and probed, and the refusals [refusalCases] builds:
     * Android's classifyIndexError and client-core agree on what is a retry after the preparing delay and what is a
     * refusal, and the refusal codes and classes only client-core gives are recorded.
     */
    @Test fun errorBodiesClassifyTheSame() {
        val ledger = ParityLedger("errors")
        val session = Session.of(ClientCoreCorpus.fixtures("catalog_index").first())
        val visited = mutableSetOf<String>()
        for (case in errorCases()) {
            fun compare(probe: Case) = ledger.compare(probe, androidDecoded(session, probe), core(probe))
            val android = androidDecoded(session, case)
            val core = core(case)
            assertEquals("$case: the same classification", android is Outcome.Reads, core is Outcome.Reads)
            compare(case)
            try { CatalogIndexHandle.decode(case.status.toUShort(), case.retryAfter, case.body).close() }
            catch (e: ResponseException) {
                val code = when (e) { is ResponseException.Conflict -> e.code; is ResponseException.NotFound -> e.code; is ResponseException.Rejected -> e.code; else -> null }
                if (code != null) ledger.observe(Divergence.INDEX_REFUSAL_CODES, "$case: client-core ${e.describe()}; Android ${(android as Outcome.Fails).why}")
            }
            val fixture = ClientCoreCorpus.fixture("errors", case.fixture)
            shapeProbes(case.root, case.fixture, fixture.json, ClientCoreCorpus.shape("errors"), visited)
                .map { Case(it.root, it.fixture, it.pointer, it.path, it.probe, it.body, case.status, case.retryAfter) }.forEach(::compare)
        }
        // Refusals the corpus has no file for. Both sides refuse each one (a read on either side is unexplained);
        // client-core's class, checked exactly, carries what Android's Failure message does not.
        for ((case, expected) in refusalCases()) {
            val android = androidDecoded(session, case)
            ledger.compare(case, android, core(case))
            assertTrue("$case: Android refuses it, not $android", android is Outcome.Fails)
            val refusal = try {
                CatalogIndexHandle.decode(case.status.toUShort(), case.retryAfter, case.body).close(); "a read"
            } catch (e: ResponseException) { e.refusalClass() }
            assertEquals("$case: client-core's class", expected, refusal)
            ledger.observe(Divergence.INDEX_REFUSAL_CLASSES, "$case: client-core $refusal; Android ${(android as Outcome.Fails).why}")
        }
        val unreached = ClientCoreCorpus.shape("errors").plainPaths - visited
        assertTrue("the probes reach every path of client-core's errors shape, not $unreached", unreached.isEmpty())
        ledger.finish()
    }

    /**
     * The refusals [errorBodiesClassifyTheSame] builds, each with the client-core class it must decode to. They are
     * answers as ferrex-server gives them: the rate limiter's 429 (an empty body, the delay only in Retry-After;
     * infra/http_app.rs) and AppError's JSON body (`ApiErrorBody::new`, infra/errors.rs) for a capacity limit, an
     * unavailable service, a signed-out session and a forbidden read; and an empty 503 with a delay, as a proxy in
     * front of the server answers.
     */
    private fun refusalCases(): List<Pair<Case, String>> {
        fun appError(status: Int, message: String) = """{"error":{"message":"$message","status":$status}}"""
        fun refusal(label: String, status: Int, retryAfter: String?, body: String) =
            Case("errors", "http_$status", "", "$", Probe.REFUSAL, body.encodeToByteArray(), status, retryAfter, label = label)
        return listOf(
            refusal("the rate limiter: an empty body, Retry-After 30", 429, "30", "") to "Busy(retry after 30 s)",
            refusal("a capacity limit: AppError's body", 429, null, appError(429, "capacity_exceeded")) to "Busy(no delay)",
            refusal("an unavailable service: AppError's body", 503, null, appError(503, "Service unavailable")) to "Busy(no delay)",
            refusal("a proxy: an empty body, Retry-After 30", 503, "30", "") to "Busy(retry after 30 s)",
            refusal("a signed-out session: AppError's body", 401, null, appError(401, "Invalid or expired token")) to "Unauthorized",
            refusal("a forbidden read: AppError's body", 403, null, appError(403, "Access denied")) to "Forbidden",
        )
    }

    private fun ResponseException.refusalClass(): String = when (this) {
        is ResponseException.Busy -> "Busy(" + (retryAfterSeconds?.let { "retry after $it s" } ?: "no delay") + ")"
        is ResponseException.Unauthorized -> "Unauthorized"
        is ResponseException.Forbidden -> "Forbidden"
        else -> describe()
    }

    /**
     * [Divergence.INDEX_CAPABILITIES_NO_DECODER]: `GET /api/v1/libraries/indices/capabilities` has no client-core
     * decoder and no corpus fixture, so there is nothing to compare. This pins Android's side for that decoder's parity
     * test: unknown sort and filter-mode strings are dropped and sorting stays enabled.
     */
    @Test fun androidIndexCapabilitiesDropUnknownSorts() {
        val known = BrowseSortField.entries.first().wire
        val body = """{"status":"success","data":{"schema_version":1,"all_libraries_v1":true,"library_scoped_indices_v1":true,""" +
            """"supported_sorts":["$known","zz_unknown_sort"],"supported_filter_modes":["media_type","zz_unknown_mode"],"max_members":100000}}"""
        val capabilities = decodeIndexEnvelope<LibraryIndexCapabilities>(body)
        // The unknown sort and filter mode are dropped; the known ones stay usable.
        assertEquals(listOf(known), capabilities.availableCollectionSortFields.map { it.wire })
        assertTrue(capabilities.supportsAllForCollection(LibraryBrowseQuery(sort = BrowseSortField.entries.first())))
        assertTrue(Divergence.INDEX_CAPABILITIES_NO_DECODER.roots.isEmpty())
    }
}
