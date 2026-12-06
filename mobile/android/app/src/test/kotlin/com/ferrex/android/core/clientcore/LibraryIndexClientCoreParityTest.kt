package com.ferrex.android.core.clientcore

import com.ferrex.android.core.browse.BrowseFilterField
import com.ferrex.android.core.browse.BrowseMediaType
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
import com.ferrex.android.core.browse.LibraryIndexStamp
import com.ferrex.android.core.browse.OkHttpLibraryIndexTransport
import com.ferrex.android.core.browse.decodeIndexEnvelope
import com.ferrex.android.core.browse.indexJson
import com.ferrex.android.core.collections.CollectionMediaId
import com.ferrex.android.core.collections.collectionCanonicalHash
import com.ferrex.android.navigation.RouteRestoreBinding
import com.ferrex.android.navigation.RouteRestoreIdentity
import com.ferrex.connectivity.CatalogFilterMode
import com.ferrex.connectivity.CatalogIndexAnswerException
import com.ferrex.connectivity.CatalogIndexCapabilities
import com.ferrex.connectivity.CatalogIndexCount
import com.ferrex.connectivity.CatalogIndexHandle
import com.ferrex.connectivity.CatalogIndexItem
import com.ferrex.connectivity.CatalogIndexQuery
import com.ferrex.connectivity.CatalogIndexRequest
import com.ferrex.connectivity.CatalogIndexRequestException
import com.ferrex.connectivity.CatalogIndexScope
import com.ferrex.connectivity.CatalogIndexStamp
import com.ferrex.connectivity.CatalogIndexSummary
import com.ferrex.connectivity.CatalogMediaKind
import com.ferrex.connectivity.CatalogSort
import com.ferrex.connectivity.CatalogSortOrder
import com.ferrex.connectivity.ResponseException
import com.ferrex.connectivity.decodeCatalogIndexCapabilities
import kotlinx.coroutines.runBlocking
import kotlinx.coroutines.withTimeout
import kotlinx.serialization.builtins.ListSerializer
import kotlinx.serialization.json.Json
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

private const val INDEX_PATH = "/api/v1/libraries/indices/all"
private const val CAPABILITIES_PATH = "/api/v1/libraries/indices/capabilities"
/** decodeAnswer's refusal of a valid index that does not answer its request. */
private const val MISMATCH = "Mismatch"

/** A client-core sort or filter mode as the capabilities name it: the generated enum's name is the wire name. */
private val CatalogSort.wire: String get() = name.lowercase()
private val CatalogFilterMode.wire: String get() = name.lowercase()

/**
 * The library catalog index (`POST /api/v1/libraries/indices/all`) and its capabilities
 * (`GET /api/v1/libraries/indices/capabilities`) through both decoders, on ferrex-client-core's corpus
 * (catalog_index, catalog_index_library, catalog_index_capabilities, and the AppError bodies in errors).
 *
 * Android's side is production code: [OkHttpLibraryIndexTransport] (byte bound, UTF-8, HomeJsonBounds, envelope,
 * DTOs, error classification) over MockWebServer answering with the corpus bytes, then the check LibraryIndexController
 * applies before it admits an index: [LibraryCatalogResponse.validateAllForCollection] for the all-libraries read and
 * [LibraryCatalogResponse.validate] for one library's, against the request the controller builds (forCollection or
 * create, for the default query, with the answer's request ID) and the max_members of the corpus capabilities. The
 * session is the one the answer is stamped for, reading the libraries its normalized query names.
 *
 * client-core's side runs in Rust through ferrex-connect-ffi's generated bindings:
 * - [indexReadsTheSame]: CatalogIndexHandle.decode, plus the checks CatalogIndex's documentation leaves to a caller of
 *   decode;
 * - [indexAnswersTheSame] and [libraryIndexAnswersTheSame]: CatalogIndexHandle.decodeAnswer against the
 *   CatalogIndexRequest built in Rust for the same read from the same capabilities, plus the authority checks it
 *   leaves to its caller;
 * - [capabilitiesOfferTheSame]: decodeCatalogIndexCapabilities, and the requests it lets a host build.
 *
 * [Divergence] names every disagreement.
 */
class LibraryIndexClientCoreParityTest {
    private data class IndexProjection(val summary: CatalogIndexSummary, val items: List<CatalogIndexItem>)
    private data class Preparing(val retryAfterSeconds: Long)

    /**
     * What a host offers from the index capabilities for one read: the sorts and filter modes its controls list
     * (Android's available*Fields; client-core's lists while the read's flag holds), the sorts whose default query it
     * may send (Android's supports or supportsAllForCollection; a CatalogIndexRequest client-core builds), and the
     * max_members an answer is checked against once it sends one (0 when it sends none).
     */
    private data class Offer(val sorts: List<String>, val filterModes: List<String>, val reads: List<String>, val maximum: Long)
    private data class Offers(val library: Offer, val allLibraries: Offer)

    /**
     * [case] read for [session], whose request client-core builds from capabilities offering [maximum] keys (the corpus
     * capabilities' when null) and Android checks with the same maximum; [coreReads] is decodeAnswer's outcome, a
     * Mismatch when false.
     */
    private class AnswerCheck(val case: Case, val session: Session, val coreReads: Boolean, val maximum: Int?)

    /** [case] with what Android and client-core each offer for it (null when that side refuses it). */
    private class CapabilityCase(val case: Case, val android: Offers?, val core: Offers? = android)

    private class Session(
        val requestId: String, val account: String, val server: String, val policy: Long, val corpus: Long,
        val libraries: Set<String>, val query: LibraryBrowseQuery,
        /** The library of one library's read, and its kind; null for the all-libraries read of both kinds. */
        val library: String?, val kind: BrowseMediaType?,
        /** The stamp the request sends as `expected`, or null. */
        val expected: LibraryIndexStamp? = null,
    ) {
        /**
         * What LibraryIndexController sends for this read and query, with the answer's request ID:
         * LibraryCatalogRequest.forCollection for both kinds, or create for one library. create takes no `expected`;
         * [expecting] sets one only to show what validate does with it.
         */
        val request: LibraryCatalogRequest = if (library == null)
            LibraryCatalogRequest.forCollection(query.canonical(), null, expected).copy(request_id = requestId)
        else LibraryCatalogRequest.create(library, requireNotNull(kind), query.canonical()).copy(request_id = requestId, expected = expected)

        /** This read's request built in client-core from [capabilities], for the same query. The caller closes it. */
        fun coreRequest(capabilities: CatalogIndexCapabilities) = CatalogIndexRequest(requestId,
            if (library == null) CatalogIndexScope.AllLibraries(null, libraries.toList())
            else CatalogIndexScope.Library(library, if (kind == BrowseMediaType.Series) CatalogMediaKind.SERIES else CatalogMediaKind.MOVIE),
            DEFAULT_QUERY, capabilities, expected?.let {
                CatalogIndexStamp(it.account_id, it.server_id, it.policy_revision, it.corpus_revision, it.catalog_sequence, it.watch_sequence)
            })

        fun expecting(stamp: LibraryIndexStamp) = Session(requestId, account, server, policy, corpus, libraries, query, library, kind, stamp)

        /** The same read for a session that may read [readable]: the requests do not change, the binding does. */
        fun reading(readable: Set<String>) = Session(requestId, account, server, policy, corpus, readable, query, library, kind, expected)

        companion object {
            /** client-core's spelling of LibraryBrowseQuery(): title, ascending, no filter. */
            val DEFAULT_QUERY = CatalogIndexQuery(CatalogSort.TITLE, CatalogSortOrder.ASCENDING, emptyList(), null, null, null, null, null)

            /**
             * The session and read [fixture] answers, read from it as rendered: one library's read for the
             * catalog_index_library family (the library and kind its normalized query names), the all-libraries read
             * for both kinds otherwise.
             */
            fun of(fixture: CorpusFixture): Session {
                val data = fixture.data
                val stamp = data.getValue("stamp").jsonObject
                val normalized = data["normalized_query"] as? JsonObject
                val filters = normalized?.getValue("filters")?.jsonObject
                val libraries = filters?.getValue("library_ids")?.jsonArray?.mapTo(linkedSetOf()) { it.jsonPrimitive.content }.orEmpty()
                val query = LibraryBrowseQuery()
                val library = if (fixture.family == INDEX_LIBRARY) libraries.single() else null
                val kind = library?.let { BrowseMediaType.fromApi(filters?.getValue("media_type")?.jsonPrimitive?.content) }
                if (normalized != null) assertEquals("$fixture answers the default query over its libraries; update the " +
                    "parity test's request if the corpus changed its query",
                    if (library == null) query.normalizedAllForCollection(libraries, null)
                    else query.normalizedQuery(library, requireNotNull(kind)), normalized)
                return Session(data.getValue("request_id").jsonPrimitive.content, stamp.getValue("account_id").jsonPrimitive.content,
                    stamp.getValue("server_id").jsonPrimitive.content, stamp.getValue("policy_revision").jsonPrimitive.long,
                    stamp.getValue("corpus_revision").jsonPrimitive.long, libraries, query, library, kind)
            }
        }
    }

    /** One MockWebServer and one production transport for the class. */
    private class AndroidIndex : AutoCloseable {
        private val server = MockWebServer()
        /** The path the next request asks for, and the answer to it. */
        @Volatile private var answer: Pair<String, Case>? = null
        init {
            server.dispatcher = object : Dispatcher() {
                override fun dispatch(request: RecordedRequest): MockResponse =
                    answer?.takeIf { request.path == it.first }?.second?.response() ?: MockResponse().setResponseCode(404)
            }
            server.start()
        }
        private val origin = server.url("/").newBuilder().host("127.0.0.1").build().toString().trimEnd('/')
        private val transport = OkHttpLibraryIndexTransport { LibraryIndexCredentials("parity") { true } }

        fun binding(session: Session) = LibraryIndexBinding(RouteRestoreBinding(RouteRestoreIdentity(origin, session.account,
            "parity", session.server), "parity", "grant", 1, session.libraries), session.policy, session.corpus)

        fun read(session: Session, case: Case): LibraryIndexResult<LibraryCatalogResponse> {
            answer = INDEX_PATH to case
            return runBlocking { withTimeout(15_000) { transport.read(binding(session), session.request) } }
        }

        fun capabilities(session: Session, case: Case): LibraryIndexResult<LibraryIndexCapabilities> {
            answer = CAPABILITIES_PATH to case
            return runBlocking { withTimeout(15_000) { transport.capabilities(binding(session)) } }
        }

        override fun close() = server.shutdown()
    }

    companion object {
        private val android by lazy { AndroidIndex() }
        @JvmStatic @AfterClass fun shutdown() = android.close()

        /** The server's capabilities in the corpus (catalog_index_capabilities/current), as each side reads them. */
        private val serverCapabilities by lazy { ClientCoreCorpus.fixture(INDEX_CAPABILITIES, "current") }
        private val androidCorpusCapabilities by lazy { decodeIndexEnvelope<LibraryIndexCapabilities>(serverCapabilities.bytes.decodeToString()) }
        private val coreCorpusCapabilities by lazy { decodeCatalogIndexCapabilities(200.toUShort(), null, serverCapabilities.bytes) }
        /** A session to read the capabilities for: the transport binds every request to one. */
        private val anySession by lazy { Session.of(ClientCoreCorpus.fixtures(INDEX).first()) }

        private val allSorts = BrowseSortField.entries.map { it.wire }
        private val allModes = BrowseFilterField.entries.map { it.capability }
        /** Every read the server's answer offers. */
        private val full = Offer(allSorts, allModes, allSorts, LIBRARY_INDEX_MAX_MEMBERS.toLong())
        private val none = Offer(emptyList(), emptyList(), emptyList(), 0)
    }

    // ---- client-core

    private fun CatalogIndexHandle.projection(): IndexProjection {
        val items = mutableListOf<CatalogIndexItem>()
        var page = window(0u, UInt.MAX_VALUE)
        while (true) {
            items += page.items
            if (!page.hasMore) break
            page = window(page.offset + page.items.size.toUInt(), UInt.MAX_VALUE)
        }
        return IndexProjection(summary(), items)
    }

    private fun core(case: Case): Outcome = try {
        CatalogIndexHandle.decode(case.status.toUShort(), case.retryAfter, case.body).use { Outcome.Reads(it.projection()) }
    } catch (e: ResponseException) {
        if (e is ResponseException.Preparing) Outcome.Reads(Preparing(e.retryAfterSeconds.toLong())) else Outcome.Fails(e.describe())
    }

    /** decodeAnswer against [request]: a read, a [MISMATCH], or "Unusable" with decode's refusal. */
    private fun answered(case: Case, request: CatalogIndexRequest): Outcome = try {
        CatalogIndexHandle.decodeAnswer(request, case.status.toUShort(), case.retryAfter, case.body).use { Outcome.Reads(it.projection()) }
    } catch (e: CatalogIndexAnswerException) {
        val error = (e as? CatalogIndexAnswerException.Unusable)?.error
        if (e is CatalogIndexAnswerException.Mismatch) Outcome.Fails(MISMATCH)
        else if (error is ResponseException.Preparing) Outcome.Reads(Preparing(error.retryAfterSeconds.toLong()))
        else Outcome.Fails("Unusable: ${error?.describe() ?: e}")
    }

    /** The caller's checks CatalogIndex documents for decode, for this request (no `expected`, both kinds) and session. */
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

    /**
     * What CatalogIndex documents decodeAnswer leaves to its caller: the stamp's account, server, policy and corpus are
     * the session's, and one library's read is of a library the session may read (checked before sending).
     */
    private fun authorized(outcome: Outcome, session: Session): Outcome {
        val stamp = ((outcome as? Outcome.Reads)?.projection as? IndexProjection)?.summary?.stamp ?: return outcome
        val another = stamp.accountId != session.account || stamp.serverId != session.server ||
            stamp.policyRevision != session.policy || stamp.corpusRevision != session.corpus
        return when {
            another -> Outcome.Fails("host: another session's stamp")
            session.library != null && session.library !in session.libraries -> Outcome.Fails("host: a library the session may not read")
            else -> outcome
        }
    }

    private fun offers(capabilities: CatalogIndexCapabilities): Offers {
        fun offer(offered: Boolean, scope: CatalogIndexScope): Offer {
            val reads = CatalogSort.entries.filter { sort ->
                try {
                    CatalogIndexRequest(OTHER_ID, scope, Session.DEFAULT_QUERY.copy(sort = sort), capabilities, null).close()
                    true
                } catch (_: CatalogIndexRequestException) { false }
            }.map { it.wire }
            return Offer(if (offered) capabilities.sorts.map { it.wire } else emptyList(),
                if (offered) capabilities.filterModes.map { it.wire } else emptyList(), reads,
                if (reads.isEmpty()) 0 else capabilities.maxMembers.toLong())
        }
        return Offers(offer(capabilities.libraryReads, CatalogIndexScope.Library(OTHER_ID, CatalogMediaKind.MOVIE)),
            offer(capabilities.allLibraryReads, CatalogIndexScope.AllLibraries(null, listOf(OTHER_ID))))
    }

    private fun coreOffers(case: Case): Outcome = try {
        Outcome.Reads(offers(decodeCatalogIndexCapabilities(case.status.toUShort(), case.retryAfter, case.body)))
    } catch (e: ResponseException) { Outcome.Fails(e.describe()) }

    // ---- Android

    private fun androidDecoded(session: Session, case: Case): Outcome = decoded(android.read(session, case))

    private fun decoded(read: LibraryIndexResult<LibraryCatalogResponse>): Outcome = when (read) {
        is LibraryIndexResult.Success -> Outcome.Reads(projection(read.value))
        is LibraryIndexResult.Preparing -> Outcome.Reads(Preparing(read.retryAfterSeconds))
        is LibraryIndexResult.Failure -> Outcome.Fails(read.message)
        is LibraryIndexResult.Unsupported -> Outcome.Fails(read.message)
        is LibraryIndexResult.Incomplete -> Outcome.Fails("incomplete")
    }

    /**
     * Android's index as LibraryIndexController admits it: the transport's read, then validateAllForCollection (all
     * libraries) or validate (one library) with [maximum] keys.
     */
    private fun androidAdmitted(session: Session, case: Case, maximum: Int = androidCorpusCapabilities.max_members): Outcome =
        when (val read = android.read(session, case)) {
            is LibraryIndexResult.Success -> {
                val check = if (session.library == null) "validateAllForCollection" else "validate"
                try {
                    if (session.library == null) read.value.validateAllForCollection(android.binding(session), session.request, maximum)
                    else read.value.validate(android.binding(session), session.request, maximum)
                    Outcome.Reads(projection(read.value))
                } catch (e: Exception) {
                    val line = e.stackTrace.firstOrNull { it.methodName == check }?.lineNumber
                    Outcome.Fails(check + (line?.let { " line $it" } ?: ""))
                }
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

    private fun offers(capabilities: LibraryIndexCapabilities): Offers = with(capabilities) {
        val library = BrowseSortField.entries.filter { supports(LibraryBrowseQuery(sort = it)) }.map { it.wire }
        val all = BrowseSortField.entries.filter { supportsAllForCollection(LibraryBrowseQuery(sort = it)) }.map { it.wire }
        Offers(
            Offer(availableSortFields.map { it.wire }, availableFilterFields.map { it.capability }, library,
                if (library.isEmpty()) 0 else max_members.toLong()),
            Offer(availableCollectionSortFields.map { it.wire }, availableCollectionFilterFields.map { it.capability }, all,
                if (all.isEmpty()) 0 else max_members.toLong()),
        )
    }

    /** Android's capabilities through the production transport (byte bound, 404 and 501 as unsupported, bounds, DTO). */
    private fun androidOffers(case: Case): Outcome = when (val read = android.capabilities(anySession, case)) {
        is LibraryIndexResult.Success -> Outcome.Reads(offers(read.value))
        is LibraryIndexResult.Unsupported -> Outcome.Fails("unsupported (${read.message})")
        is LibraryIndexResult.Failure -> Outcome.Fails(read.message)
        is LibraryIndexResult.Preparing -> Outcome.Fails("preparing")
        is LibraryIndexResult.Incomplete -> Outcome.Fails("incomplete")
    }

    // ---- the cases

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
     * each one Android refuses (checked by the ledger). An edit to the keys keeps the observation's membership hash true
     * to the edited keys, so Android refuses for the rule itself, not for the proof.
     */
    private fun indexRules(family: String, fixture: String, base: JsonObject): List<Case> {
        val cases = mutableListOf<Case>()
        fun rule(label: String, pointer: String, change: (JsonElement) -> JsonElement?) {
            val edited = base.edited(pointer.split('/').drop(1), change)
            cases += editedBody(family, fixture, if (pointer.startsWith("/data/items")) reproved(edited) else edited,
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

    /**
     * Answers decode reads that answer another request, one for each check decodeAnswer makes against its request
     * (CatalogIndex: request ID and expected stamp, key count, scope, totals, normalized query, proof) and Android's
     * validate or validateAllForCollection makes too, with the limit a check allows where it has one.
     */
    private fun answerChecks(fixture: CorpusFixture, session: Session): List<AnswerCheck> {
        val base = fixture.json as JsonObject
        val data = fixture.data
        val scoped = session.library != null
        val checks = mutableListOf<AnswerCheck>()
        fun body(label: String, pointer: String, body: JsonElement, androidReads: Boolean = false,
                 coreReads: Boolean = androidReads, on: Session = session, maximum: Int? = null) {
            checks += AnswerCheck(editedBody(fixture.family, fixture.name, body, pointer, Probe.ANSWER, label, androidReads), on,
                coreReads, maximum)
        }
        fun edit(label: String, pointer: String, androidReads: Boolean = false, coreReads: Boolean = androidReads,
                 on: Session = session, maximum: Int? = null, change: (JsonElement) -> JsonElement) =
            body(label, pointer, base.edited(pointer.split('/').drop(1), change), androidReads, coreReads, on, maximum)
        fun number(pointer: String) = requireNotNull(base.at(pointer)) { "$fixture has no $pointer" }.jsonPrimitive.long
        fun counts(movies: Int, series: Int) = JsonObject(mapOf(
            "movies" to JsonObject(mapOf("matched" to JsonPrimitive(movies), "total" to JsonPrimitive(movies))),
            "series" to JsonObject(mapOf("matched" to JsonPrimitive(series), "total" to JsonPrimitive(series)))))

        edit("another request's answer", "/data/request_id") { JsonPrimitive(OTHER_ID) }
        edit("a movie total above matched under an unfiltered query", "/data/counts/movies/total") {
            JsonPrimitive(number("/data/counts/movies/matched") + 1)
        }
        val normalized = data["normalized_query"] as? JsonObject
        val byRating = normalized?.edited(listOf("sort", "primary")) { JsonPrimitive("rating") }
        if (byRating != null) edit("another query's echo (sorted by rating)", "/data/normalized_query") { byRating }
        else {
            val query = LibraryBrowseQuery().normalizedAllForCollection(setOf(OTHER_ID), null)
            val authority = data.getValue("stamp").jsonObject.let { stamp ->
                JsonObject(listOf("server_id", "policy_revision", "corpus_revision").associateWith { stamp.getValue(it) })
            }
            edit("a normalized query for a session that reads no library", "/data/normalized_query") { query }
            edit("an observation for a session that reads no library", "/data/observation") {
                JsonObject(mapOf(
                    "query_hash" to JsonPrimitive(collectionCanonicalHash(query)),
                    "authority" to authority,
                    "ordered_membership_hash" to JsonPrimitive(collectionCanonicalHash(JsonArray(emptyList()))),
                    "member_count" to JsonPrimitive(0)))
            }
        }
        val items = data.getValue("items").jsonArray
        if (items.isNotEmpty()) {
            edit("a key from a library the session may not read", "/data/items/0/library_id") { JsonPrimitive(OTHER_ID) }
            edit("max_members ${items.size} for ${items.size} keys", "/data/items", androidReads = true, maximum = items.size) { it }
            if (items.size > 1) edit("max_members ${items.size - 1} for ${items.size} keys", "/data/items", maximum = items.size - 1) { it }
        }
        val stamp = indexJson.decodeFromJsonElement(LibraryIndexStamp.serializer(), data.getValue("stamp"))
        val expecting = session.expecting(stamp)
        edit("the expected stamp", "/data/stamp", androidReads = true, on = expecting) { it }
        edit("a stamp other than the expected one", "/data/stamp/catalog_sequence", androidReads = scoped, coreReads = false,
            on = expecting) { JsonPrimitive(stamp.catalog_sequence + 1) }
        if (data["observation"] is JsonObject) {
            if (scoped) edit("a proof that does not hold, which neither checks on one library's read",
                "/data/observation/member_count", androidReads = true) { JsonPrimitive(number("/data/observation/member_count") + 1) }
            else {
                edit("a proof of another member count", "/data/observation/member_count") {
                    JsonPrimitive(number("/data/observation/member_count") + 1)
                }
                edit("a proof at another corpus revision", "/data/observation/authority/corpus_revision") {
                    JsonPrimitive(number("/data/observation/authority/corpus_revision") + 1)
                }
                edit("a proof of another query (sorted by rating)", "/data/observation/query_hash") {
                    JsonPrimitive(collectionCanonicalHash(requireNotNull(byRating)))
                }
                val ids = indexJson.decodeFromJsonElement(ListSerializer(LibraryCatalogEntry.serializer()), items).map { it.media_id }
                if (ids.toSet().size > 1) edit("a proof of the keys in reverse order", "/data/observation/ordered_membership_hash") {
                    JsonPrimitive(collectionCanonicalHash(indexJson.encodeToJsonElement(ListSerializer(CollectionMediaId.serializer()), ids.reversed())))
                }
            }
        }
        if (scoped) {
            val other = if (session.kind == BrowseMediaType.Series) "movies" else "series"
            edit("a $other total in a ${session.kind?.routeValue} library", "/data/counts/$other/total") { JsonPrimitive(1) }
            if (session.kind == BrowseMediaType.Movie && items.size > 1) {
                // A series key with its position and counts, so decode reads it.
                var mixed: JsonElement = base.edited(listOf("data", "items", "1", "media_id")) { id ->
                    JsonObject(mapOf("Series" to id.jsonObject.values.single()))
                }
                mixed = mixed.edited(listOf("data", "movies")) { JsonArray(items.indices.filter { it != 1 }.map { JsonPrimitive(it) }) }
                mixed = mixed.edited(listOf("data", "series")) { JsonArray(listOf(JsonPrimitive(1))) }
                mixed = mixed.edited(listOf("data", "counts")) { counts(items.size - 1, 1) }
                body("a series key in a movie read", "/data/items/1/media_id", mixed)
            }
        }
        return checks
    }

    /**
     * The capabilities edges client-core's tests name, each a labelled edit of the server's answer (or its status), with
     * what each side offers for it. Where they differ, the [Divergence] the ledger names for it says why.
     */
    private fun capabilityCases(fixture: CorpusFixture): List<CapabilityCase> {
        val base = fixture.json as JsonObject
        fun case(label: String, pointer: String, androidReads: Boolean, value: JsonElement) =
            editedCase(fixture.family, fixture.name, base, pointer, Probe.CAPABILITY, label, androidReads) { value }
        fun strings(vararg values: String) = JsonArray(values.map { JsonPrimitive(it) })
        fun listed(known: String, unknown: Int) = JsonArray(listOf(JsonPrimitive(known)) + List(unknown) { JsonPrimitive("zz_unknown_$it") })
        fun sized(bytes: Int, androidReads: Boolean): Case {
            val text = base.toString()
            return Case(fixture.family, fixture.name, "", "$", Probe.CAPABILITY, (text + " ".repeat(bytes - text.length)).encodeToByteArray(),
                label = "a body of $bytes bytes", androidReads = androidReads)
        }
        fun refused(status: Int) = Case(fixture.family, fixture.name, "", "$", Probe.CAPABILITY, ByteArray(0), status,
            label = "no index service: $status", androidReads = false)
        fun both(offer: Offer) = Offers(offer, offer)
        val sorts = "/data/supported_sorts"
        val modes = "/data/supported_filter_modes"
        val members = "/data/max_members"
        val titleAndRuntime = listOf("title", "runtime")
        // Above 100,000 members only the library read is offered, which client-core bounds to 100,000 keys.
        val libraryOnly = Offers(full, none)
        return listOf(
            CapabilityCase(case("unknown, repeated and out-of-order sorts, and watch_progress", sorts, true,
                strings("runtime", "zz_new_sort", "title", "watch_progress", "runtime")), both(full.copy(sorts = titleAndRuntime, reads = titleAndRuntime))),
            CapabilityCase(case("watch_progress alone, which the index does not prepare", sorts, true, strings("watch_progress")),
                both(Offer(emptyList(), allModes, emptyList(), 0))),
            CapabilityCase(case("an unknown filter mode among known ones", modes, true, strings("watch_status", "zz_new_mode", "media_type")),
                both(full.copy(filterModes = listOf("media_type", "watch_status")))),
            CapabilityCase(case("no media_type, which every query needs", modes, true, strings("genres_any")),
                both(Offer(allSorts, listOf("genres_any"), emptyList(), 0))),
            CapabilityCase(case("32 sorts as sent", sorts, true, listed("title", 31)), both(full.copy(sorts = listOf("title"), reads = listOf("title")))),
            CapabilityCase(case("33 sorts as sent", sorts, true, listed("title", 32)), both(none)),
            CapabilityCase(case("32 filter modes as sent", modes, true, listed("media_type", 31)), both(full.copy(filterModes = listOf("media_type")))),
            CapabilityCase(case("33 filter modes as sent", modes, true, listed("media_type", 32)), both(none)),
            CapabilityCase(case("a number among the sorts", sorts, false, JsonArray(listOf(JsonPrimitive("title"), JsonPrimitive(7)))), null),
            CapabilityCase(case("max_members 0", members, true, JsonPrimitive(0)), both(none)),
            CapabilityCase(case("max_members 1", members, true, JsonPrimitive(1)), both(full.copy(maximum = 1))),
            CapabilityCase(case("max_members 100,001", members, true, JsonPrimitive(100_001)),
                Offers(full.copy(maximum = 100_001), none), core = libraryOnly),
            CapabilityCase(case("max_members Int.MAX_VALUE", members, true, JsonPrimitive(Int.MAX_VALUE)),
                Offers(full.copy(maximum = Int.MAX_VALUE.toLong()), none), core = libraryOnly),
            CapabilityCase(case("max_members above Int.MAX_VALUE", members, false, JsonPrimitive(Int.MAX_VALUE.toLong() + 1)), null,
                core = libraryOnly),
            CapabilityCase(case("a negative max_members", members, true, JsonPrimitive(-1)), both(none), core = null),
            CapabilityCase(case("schema version 2", "/data/schema_version", true, JsonPrimitive(2)), both(none)),
            CapabilityCase(case("schema version above u16", "/data/schema_version", true, JsonPrimitive(65_536)), both(none), core = null),
            CapabilityCase(case("no all-libraries index", "/data/all_libraries_v1", true, JsonPrimitive(false)), both(none)),
            CapabilityCase(case("no library-scoped index", "/data/library_scoped_indices_v1", true, JsonPrimitive(false)), Offers(none, full)),
            CapabilityCase(sized(65_536, androidReads = true), both(full)),
            CapabilityCase(sized(65_537, androidReads = false), null),
            CapabilityCase(refused(404), null),
            CapabilityCase(refused(501), null),
        )
    }

    // ---- the comparisons

    /**
     * catalog_index through decode and the caller's checks: each fixture as rendered decodes to the same projection on
     * both sides and Android admits it; then the shape probes, the HomeJsonBounds cases, the structural rules and the
     * caller's checks.
     */
    @Test fun indexReadsTheSame() {
        val ledger = ParityLedger(INDEX)
        val visited = mutableSetOf<String>()
        for (fixture in ClientCoreCorpus.fixtures(INDEX)) {
            val session = Session.of(fixture)
            fun compare(case: Case) = ledger.compare(case, androidAdmitted(session, case), hosted(core(case), session))
            val asRendered = rendered(fixture)
            val decoded = core(asRendered)
            assertTrue("$asRendered: client-core decodes it", decoded is Outcome.Reads)
            assertEquals("$asRendered: both decoders project the same index", decoded, androidDecoded(session, asRendered))
            assertEquals("$asRendered: Android admits it as rendered", decoded, androidAdmitted(session, asRendered))
            assertEquals("$asRendered: the caller's checks admit it", decoded, hosted(decoded, session))
            compare(asRendered)
            val base = fixture.json as JsonObject
            shapeProbes(fixture.family, fixture.name, base, ClientCoreCorpus.shape(fixture.family), visited).forEach(::compare)
            boundsProbes(fixture.family, fixture.name, base).forEach(::compare)
            // Against the decode alone: every rule is one CatalogIndex::decode states, and several (the nil request,
            // account, server and library ids, a total below matched) would also fail the caller's checks, which
            // would hide a rule the decode stopped enforcing.
            indexRules(fixture.family, fixture.name, base).forEach { ledger.compare(it, androidAdmitted(session, it), core(it)) }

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
        val unreached = ClientCoreCorpus.shape(INDEX).plainPaths - visited
        assertTrue("the probes reach every path of client-core's catalog_index shape, not $unreached", unreached.isEmpty())
        ledger.finish()
    }

    /** catalog_index (the all-libraries read) through decodeAnswer, against validateAllForCollection. */
    @Test fun indexAnswersTheSame() = answersTheSame(INDEX_ANSWER, INDEX)

    /** catalog_index_library (one library's read) through decodeAnswer, against validate. */
    @Test fun libraryIndexAnswersTheSame() = answersTheSame(INDEX_LIBRARY, INDEX_LIBRARY)

    /**
     * [family]'s answers through decodeAnswer, against the request client-core builds for the read Android makes from
     * the same capabilities (checked to be the request Android sends), and through Android's transport and validate or
     * validateAllForCollection: as rendered, the shape probes, the HomeJsonBounds cases, decode's structural rules
     * (which decodeAnswer must refuse as an unusable index, not as an answer to another request), the checks against
     * the request ([answerChecks]: decode reads each, decodeAnswer finds a Mismatch), and valid answers for another
     * session (another stamp, or one library's read the session may not read), which only the caller's check refuses.
     */
    private fun answersTheSame(root: String, family: String) {
        val ledger = ParityLedger(root)
        val visited = mutableSetOf<String>()
        for (fixture in ClientCoreCorpus.fixtures(family)) {
            val session = Session.of(fixture)
            session.coreRequest(coreCorpusCapabilities).use { request ->
                assertEquals("$fixture: client-core builds the request Android sends",
                    indexJson.encodeToJsonElement(LibraryCatalogRequest.serializer(), session.request),
                    Json.parseToJsonElement(request.body().decodeToString()))
                fun compare(case: Case) = ledger.compare(case, androidAdmitted(session, case), authorized(answered(case, request), session))
                val asRendered = rendered(fixture)
                val answer = answered(asRendered, request)
                assertTrue("$asRendered: decodeAnswer reads it, not $answer", answer is Outcome.Reads)
                assertEquals("$asRendered: Android admits it, to the same projection", answer, androidAdmitted(session, asRendered))
                assertEquals("$asRendered: the caller's authority check admits it", answer, authorized(answer, session))
                compare(asRendered)
                val base = fixture.json as JsonObject
                shapeProbes(fixture.family, fixture.name, base, ClientCoreCorpus.shape(family), visited).forEach(::compare)
                boundsProbes(fixture.family, fixture.name, base).forEach(::compare)
                for (rule in indexRules(family, fixture.name, base)) {
                    val refused = answered(rule, request)
                    assertTrue("$rule: decodeAnswer refuses it as an unusable index, as decode does, not $refused",
                        refused is Outcome.Fails && refused.why.startsWith("Unusable"))
                    ledger.compare(rule, androidAdmitted(session, rule), refused)
                }

                // Valid answers for another session: decodeAnswer reads them; the caller's authority check refuses them.
                // The proof's authority moves with the stamp's, so only the caller's check can tell.
                val data = base.getValue("data").jsonObject
                val policy = data.getValue("stamp").jsonObject.getValue("policy_revision").jsonPrimitive.long
                fun elsewhere(probe: Probe, field: String, value: JsonElement): Case {
                    var body: JsonElement = base.edited(listOf("data", "stamp", field)) { value }
                    if (data["observation"] is JsonObject && field != "account_id")
                        body = body.edited(listOf("data", "observation", "authority", field)) { value }
                    return editedBody(fixture.family, fixture.name, body, "/data/stamp/$field", probe)
                }
                val others = listOf(elsewhere(Probe.HOST_ACCOUNT, "account_id", JsonPrimitive(OTHER_ID)),
                    elsewhere(Probe.HOST_SERVER, "server_id", JsonPrimitive(OTHER_ID)),
                    elsewhere(Probe.HOST_AUTHORITY, "policy_revision", JsonPrimitive(policy + 1)))
                for (other in others) {
                    val read = answered(other, request)
                    assertTrue("$other: decodeAnswer reads it, not $read", read is Outcome.Reads)
                    assertTrue("$other: the caller's authority check refuses it", authorized(read, session) is Outcome.Fails)
                    compare(other)
                }
                // One library's read for a session that may not read that library: the request and the answer are the
                // same, so only the caller's check can tell, as Android's validate does.
                if (session.library != null) {
                    val outsider = session.reading(setOf(OTHER_ID))
                    val unread = editedBody(fixture.family, fixture.name, base, "/data/items", Probe.HOST_LIBRARY,
                        "the rendered answer, for a session that may not read its library")
                    val read = answered(unread, request)
                    val admitted = androidAdmitted(outsider, unread)
                    assertTrue("$unread: decodeAnswer reads it, not $read", read is Outcome.Reads)
                    assertTrue("$unread: the caller's check refuses it", authorized(read, outsider) is Outcome.Fails)
                    assertTrue("$unread: Android's validate refuses it, not $admitted",
                        admitted is Outcome.Fails && admitted.why.startsWith("validate"))
                    ledger.compare(unread, admitted, authorized(read, outsider))
                }
            }
            for (check in answerChecks(fixture, session)) {
                val maximum = check.maximum ?: androidCorpusCapabilities.max_members
                check.session.coreRequest(coreCorpusCapabilities.copy(maxMembers = maximum.u32())).use { request ->
                    val answer = answered(check.case, request)
                    val admitted = androidAdmitted(check.session, check.case, maximum)
                    assertTrue("${check.case}: decode reads it, so what refuses it is the request", core(check.case) is Outcome.Reads)
                    if (check.coreReads) assertTrue("${check.case}: decodeAnswer reads it, not $answer", answer is Outcome.Reads)
                    else assertEquals("${check.case}: decodeAnswer finds it answers another request", Outcome.Fails(MISMATCH), answer)
                    if (admitted is Outcome.Fails) assertTrue("${check.case}: Android's transport reads it and its check refuses it, " +
                        "not $admitted", admitted.why.startsWith("validate"))
                    ledger.compare(check.case, admitted, authorized(answer, check.session))
                }
            }
        }
        val unreached = ClientCoreCorpus.shape(family).plainPaths - visited
        assertTrue("the probes reach every path of client-core's $family shape, not $unreached", unreached.isEmpty())
        ledger.finish()
    }

    /**
     * The index capabilities through Android's transport and LibraryIndexCapabilities, and through
     * decodeCatalogIndexCapabilities and the requests client-core then builds: the corpus answers as rendered, the shape
     * probes, the HomeJsonBounds cases, and [capabilityCases] (unknown and unoffered sorts and filter modes, the limit
     * of 32 as sent, max_members and schema bounds, the byte bound, no index service), whose offer on each side is
     * checked.
     */
    @Test fun capabilitiesOfferTheSame() {
        assertEquals("client-core offers Android's sorts, in Android's order", allSorts, CatalogSort.entries.map { it.wire })
        assertEquals("client-core offers Android's filter modes, in Android's order", allModes, CatalogFilterMode.entries.map { it.wire })
        val ledger = ParityLedger(INDEX_CAPABILITIES)
        val visited = mutableSetOf<String>()
        fun compare(case: Case) = ledger.compare(case, androidOffers(case), coreOffers(case))
        val asServed = mapOf("current" to Offers(full, full), "all_libraries_only" to Offers(none, full))
        for (fixture in ClientCoreCorpus.fixtures(INDEX_CAPABILITIES)) {
            val asRendered = rendered(fixture)
            val core = coreOffers(asRendered)
            assertTrue("$asRendered: client-core reads it, not $core", core is Outcome.Reads)
            assertEquals("$asRendered: both offer the same reads", core, androidOffers(asRendered))
            asServed[fixture.name]?.let { assertEquals("$asRendered: what it offers", Outcome.Reads(it), core) }
            compare(asRendered)
            val base = fixture.json as JsonObject
            shapeProbes(fixture.family, fixture.name, base, ClientCoreCorpus.shape(fixture.family), visited).forEach(::compare)
            boundsProbes(fixture.family, fixture.name, base).forEach(::compare)
        }
        for (edge in capabilityCases(ClientCoreCorpus.fixture(INDEX_CAPABILITIES, "current"))) {
            val android = androidOffers(edge.case)
            val core = coreOffers(edge.case)
            assertEquals("${edge.case}: what Android offers (null: it refuses it), not $android", edge.android,
                (android as? Outcome.Reads)?.projection)
            assertEquals("${edge.case}: what client-core offers (null: it refuses it), not $core", edge.core,
                (core as? Outcome.Reads)?.projection)
            ledger.compare(edge.case, android, core)
        }
        val unreached = ClientCoreCorpus.shape(INDEX_CAPABILITIES).plainPaths - visited
        assertTrue("the probes reach every path of client-core's catalog_index_capabilities shape, not $unreached", unreached.isEmpty())
        ledger.finish()
    }

    /**
     * The AppError corpus at the index endpoint, as rendered and probed, and the refusals [refusalCases] builds:
     * Android's classifyIndexError and client-core agree on what is a retry after the preparing delay and what is a
     * refusal, and the refusal codes and classes only client-core gives are recorded.
     */
    @Test fun errorBodiesClassifyTheSame() {
        val ledger = ParityLedger("errors")
        val session = Session.of(ClientCoreCorpus.fixtures(INDEX).first())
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
}
