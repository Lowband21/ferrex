package com.ferrex.android.core.clientcore

import com.ferrex.android.core.artwork.ArtworkVariant
import com.ferrex.android.core.diagnostics.DiagnosticLog
import com.ferrex.android.core.home.HomeBinding
import com.ferrex.android.core.home.HomeChannelsConfigState
import com.ferrex.android.core.home.HomeController
import com.ferrex.android.core.home.HomeCredentials
import com.ferrex.android.core.home.HomeMediaType
import com.ferrex.android.core.home.HomePendingStore
import com.ferrex.android.core.home.HomePlaybackHint
import com.ferrex.android.core.home.HomeResponse
import com.ferrex.android.core.home.HomeRowKind
import com.ferrex.android.core.home.HomeRowState
import com.ferrex.android.core.home.HomeSource
import com.ferrex.android.core.home.HomeStatus
import com.ferrex.android.core.home.HomeWatchState
import com.ferrex.android.core.home.OkHttpHomeTransport
import com.ferrex.android.core.home.channelsManagement
import com.ferrex.android.core.home.HomeCatalogStatus as AndroidCatalogStatus
import com.ferrex.android.core.home.HomeEnrollment as AndroidEnrollment
import com.ferrex.android.core.home.HomeItem as AndroidItem
import com.ferrex.android.core.home.HomeRow as AndroidRow
import com.ferrex.android.core.noDelayServer
import com.ferrex.android.navigation.RouteRestoreBinding
import com.ferrex.android.navigation.RouteRestoreIdentity
import com.ferrex.connectivity.HomeArtworkCategory
import com.ferrex.connectivity.HomeCatalogStatus
import com.ferrex.connectivity.HomeChannelArtwork
import com.ferrex.connectivity.HomeChannelList
import com.ferrex.connectivity.HomeChannelPlacement
import com.ferrex.connectivity.HomeChannelsConfig
import com.ferrex.connectivity.HomeEnrollment
import com.ferrex.connectivity.HomeHandle
import com.ferrex.connectivity.HomeItem
import com.ferrex.connectivity.HomeItemPlayback
import com.ferrex.connectivity.HomeItemWatch
import com.ferrex.connectivity.HomeMediaKind
import com.ferrex.connectivity.HomePlayHint
import com.ferrex.connectivity.HomeRead
import com.ferrex.connectivity.HomeRow
import com.ferrex.connectivity.HomeRowSource
import com.ferrex.connectivity.HomeRowSources
import com.ferrex.connectivity.HomeRowStatus
import com.ferrex.connectivity.HomeRowType
import com.ferrex.connectivity.HomeSuggestions
import com.ferrex.connectivity.HomeSummary
import com.ferrex.connectivity.HomeWatchStatus
import com.ferrex.connectivity.ResponseException
import com.ferrex.connectivity.decodeHomeCapabilities
import kotlinx.coroutines.runBlocking
import kotlinx.coroutines.withTimeout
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
import okhttp3.mockwebserver.RecordedRequest
import org.junit.AfterClass
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test
import java.nio.file.Files
import java.util.Collections

/** The account the parity sessions sign in as; no corpus answer names it. */
private const val ACCOUNT = "00000000-0000-4000-8000-0000000000ac"

/**
 * Home through both decoders, on ferrex-client-core's corpus: the capabilities that choose the read
 * (home_capabilities) and the legacy and source-aware answers (home_legacy, home_sources).
 *
 * Android's side is production code end to end: [OkHttpHomeTransport] (byte bound, client-core's decode, windows, the
 * mapping into Android's Home types) and [HomeController.load] (the read client-core chose, and the session's checks
 * before Home is Ready), over MockWebServer answering with the corpus bytes. client-core's side is
 * `decodeHomeCapabilities` and `HomeHandle` through the generated JNA bindings alone, plus the checks their
 * documentation leaves to the host: the server ID, and the policy and corpus revisions, against the session. Each
 * comparison is of the whole projection: Android's [HomeResponse] restated in client-core's projection types, against
 * the summary, every row window and every channel list. Android reads Home through client-core, so [Divergence] lists
 * nothing for it: any disagreement is a mapping fault.
 */
class HomeClientCoreParityTest {
    private data class HomeProjection(
        val summary: HomeSummary, val rows: List<HomeRow>,
        val rowChannels: List<String>, val savedChannels: List<String>, val resumeChannels: List<String>,
        val placements: List<HomeChannelPlacement>,
    )
    /** The Home read a capabilities answer leads to: its path, or none when the client does not read this Home. */
    private data class ReadChoice(val path: String?)
    private data class Session(val server: String, val policy: Long, val corpus: Long)

    private class AndroidLoad(val status: HomeStatus, val home: HomeResponse?, val requested: List<String>, val stage: String?)

    /** One MockWebServer for the class; each load runs a fresh HomeController over production transport. */
    private class AndroidHome : AutoCloseable {
        private val server = noDelayServer()
        private val store = Files.createTempDirectory("home-parity-")
        @Volatile private var capabilities: Case? = null
        @Volatile private var answer: (String) -> Case? = { null }
        private val requested = Collections.synchronizedList(mutableListOf<String>())
        init {
            server.dispatcher = object : Dispatcher() {
                override fun dispatch(request: RecordedRequest): MockResponse {
                    val path = request.path ?: return MockResponse().setResponseCode(400)
                    val case = if (path == "/api/v1/native-capabilities") capabilities else { requested += path; answer(path) }
                    return case?.response() ?: MockResponse().setResponseCode(404)
                }
            }
            server.start()
        }
        private val origin = server.url("/").newBuilder().host("127.0.0.1").build().toString().trimEnd('/')
        /** One transport (one OkHttp client) for every load; it holds no state but its connection pool. */
        private val transport = OkHttpHomeTransport({ HomeCredentials("parity") { true } })

        fun load(session: Session, capabilities: Case, answer: (String) -> Case?): AndroidLoad {
            this.capabilities = capabilities; this.answer = answer; requested.clear(); DiagnosticLog.clear()
            val binding = HomeBinding(RouteRestoreBinding(RouteRestoreIdentity(origin, ACCOUNT, "parity", session.server),
                "parity", "grant", 1, emptySet()), session.policy, session.corpus)
            val controller = HomeController(transport, HomePendingStore(store), { true })
            try {
                controller.bind(binding)
                runBlocking { withTimeout(15_000) { controller.load().await() } }
                val state = controller.state.value
                val stage = DiagnosticLog.recentEntries(50).lastOrNull { it.tag == "HomeRead" && it.level == DiagnosticLog.Level.Warn }
                    ?.message?.let { Regex("stage=(\\w+)").find(it)?.groupValues?.get(1) }
                return AndroidLoad(state.status, state.home, requested.toList(), stage)
            } finally {
                controller.close(); runBlocking { controller.awaitClosed() }
            }
        }

        override fun close() { server.shutdown(); store.toFile().deleteRecursively() }
    }

    companion object {
        private val android by lazy { AndroidHome() }
        @JvmStatic @AfterClass fun shutdown() = android.close()
    }

    private val capabilities = ClientCoreCorpus.fixtures("home_capabilities")
    private val sourceAware = ClientCoreCorpus.fixtures("home_sources")
    private val legacy = ClientCoreCorpus.fixtures("home_legacy")

    private fun rendered(fixture: CorpusFixture) = Case(fixture.family, fixture.name, "", "$", null, fixture.bytes)
    private fun server(fixture: CorpusFixture) = fixture.data.getValue("server_id").jsonPrimitive.content
    private fun session(capabilities: CorpusFixture, home: CorpusFixture): Session {
        val authority = home.data.getValue("authority") as JsonObject
        return Session(server(capabilities), authority.getValue("policy_revision").jsonPrimitive.long,
            authority.getValue("corpus_revision").jsonPrimitive.long)
    }

    /** client-core's read for the capabilities fixture whose read is [sourcesVersion]: what each Home family answers. */
    private fun capabilitiesFor(sourcesVersion: UInt): Pair<CorpusFixture, HomeRead> = capabilities.firstNotNullOf { fixture ->
        decodeHomeCapabilities(200.toUShort(), null, fixture.bytes).read?.takeIf { it.sourcesVersion == sourcesVersion }?.let { fixture to it }
    }

    /** The answer Android's controller gets for a Home read: the family's base fixture as rendered. */
    private fun homeFor(path: String): Case? = when {
        path.contains("sources_version=2") -> rendered(sourceAware.first())
        path.startsWith("/api/v1/home?") -> rendered(legacy.first())
        else -> null
    }

    // ---- client-core

    private fun coreChoice(case: Case, session: Session): Outcome = try {
        val decoded = decodeHomeCapabilities(case.status.toUShort(), case.retryAfter, case.body)
        // Host check (decodeHomeCapabilities' doc): the server ID is the session's, as Android's controller requires.
        Outcome.Reads(ReadChoice(decoded.read?.path?.takeIf { decoded.serverId == session.server }))
    } catch (e: ResponseException) { Outcome.Fails(e.describe()) }

    private fun coreHome(read: HomeRead, case: Case): Outcome = try {
        HomeHandle.decode(read, case.status.toUShort(), case.retryAfter, case.body).use { handle ->
            val rows = mutableListOf<HomeRow>()
            var window = handle.rows(0u, UInt.MAX_VALUE)
            while (true) {
                rows += window.rows
                if (!window.hasMore) break
                check(window.rows.isNotEmpty()) { "a row window that is not past the end carries a row" }
                window = handle.rows(window.offset + window.rows.size.toUInt(), UInt.MAX_VALUE)
            }
            fun list(list: HomeChannelList): List<String> {
                val ids = mutableListOf<String>()
                var part = handle.channelIds(list, 0u, UInt.MAX_VALUE)
                while (true) {
                    ids += part.channelIds
                    if (!part.hasMore) break
                    part = handle.channelIds(list, part.offset + part.channelIds.size.toUInt(), UInt.MAX_VALUE)
                }
                return ids
            }
            val placements = buildList {
                do {
                    val page = handle.channelPlacements(size.toUInt(), 2u)
                    addAll(page)
                } while (page.size == 2)
            }
            Outcome.Reads(HomeProjection(handle.summary(), rows, list(HomeChannelList.ROW), list(HomeChannelList.SAVED),
                list(HomeChannelList.RESUME), placements))
        }
    } catch (e: ResponseException) { Outcome.Fails(e.describe()) }

    /** Host checks (HomeHandle's doc): the summary's server and authority are the session's. */
    private fun hosted(outcome: Outcome, session: Session): Outcome {
        val summary = ((outcome as? Outcome.Reads)?.projection as? HomeProjection)?.summary ?: return outcome
        return when {
            summary.serverId != session.server -> Outcome.Fails("host: another server's Home")
            summary.policyRevision != session.policy || summary.corpusRevision != session.corpus -> Outcome.Fails("host: another authority's Home")
            else -> outcome
        }
    }

    // ---- Android

    private fun androidChoice(session: Session, case: Case): Outcome {
        val load = android.load(session, case, ::homeFor)
        return when {
            load.requested.isNotEmpty() -> Outcome.Reads(ReadChoice(load.requested.first()))
            load.status == HomeStatus.Unsupported -> Outcome.Reads(ReadChoice(null))
            else -> Outcome.Fails("${load.status} at ${load.stage}")
        }
    }

    private fun androidHome(session: Session, capabilities: CorpusFixture, read: HomeRead, case: Case): Outcome {
        val load = android.load(session, rendered(capabilities)) { path -> case.takeIf { path == read.path } }
        assertEquals("$case: Android sends client-core's read", listOf(read.path), load.requested)
        return if (load.status == HomeStatus.Ready) Outcome.Reads(runCatching { projection(requireNotNull(load.home)) }
            .getOrElse { Unrepresentable(it.message ?: it.toString()) })
        else Outcome.Fails("${load.status} at ${load.stage}")
    }

    /** Android's admitted Home, restated in client-core's projection types field by field. */
    private fun projection(home: HomeResponse): HomeProjection {
        val config = home.channels_config_v1
        val summary = HomeSummary(
            schemaVersion = home.schema_version.u32(),
            serverId = home.server_id,
            policyRevision = home.authority.policy_revision,
            corpusRevision = home.authority.corpus_revision,
            catalogStatus = when (home.catalog_status) {
                AndroidCatalogStatus.Ready -> HomeCatalogStatus.READY
                AndroidCatalogStatus.Unconfigured -> HomeCatalogStatus.UNCONFIGURED
            },
            catalogRevision = home.catalog_revision,
            layoutRevision = home.layout_revision,
            tasteSupported = home.taste.supported,
            tasteEnabled = home.taste.enabled,
            suggestions = home.suggestions?.let { suggestions ->
                if (suggestions.version == 1L) HomeSuggestions.V1(enrollment(requireNotNull(suggestions.enrollment)), suggestions.recommended_row_keys)
                else HomeSuggestions.Unsupported(suggestions.version.u32())
            },
            rowSources = home.row_sources?.let {
                HomeRowSources(it.version.u32(), it.max_rows.u32(), it.max_attached_collections.u32(), it.channels_supported)
            },
            channelsConfig = when (config) {
                null -> null
                HomeChannelsConfigState.NotConfigured -> HomeChannelsConfig.NotConfigured
                is HomeChannelsConfigState.Configured -> HomeChannelsConfig.Configured(config.config.channel_ids.size.toUInt())
                HomeChannelsConfigState.Unsupported -> HomeChannelsConfig.Unsupported
            },
            channelsManageable = home.channelsManagement != null,
            rowCount = home.rows.size.toUInt(),
            itemCount = home.rows.sumOf { it.items.size }.toUInt(),
            resumeChannelCount = home.continue_channel_ids.size.toUInt(),
        )
        return HomeProjection(summary, home.rows.map(::row),
            home.rows.firstNotNullOfOrNull { it.source as? HomeSource.Channels }?.channel_ids.orEmpty(),
            (config as? HomeChannelsConfigState.Configured)?.config?.channel_ids.orEmpty(), home.continue_channel_ids,
            home.channelPlacements.map { (id, card) ->
                HomeChannelPlacement(id, requireNotNull(card.title), card.poster?.core(), card.backdrop?.core(),
                    card.personal, card.sessionId, card.sessionRevision, card.hasPosition, card.progress,
                    card.continueIndex?.toUInt())
            })
    }

    private fun ArtworkVariant.core(): HomeChannelArtwork {
        val source = requireNotNull(image_source)
        val category = when (source.kind) {
            "attached_blob" -> null
            "catalog" -> HomeArtworkCategory.valueOf(requireNotNull(source.category).uppercase())
            else -> error("Unrecognized artwork source")
        }
        return HomeChannelArtwork(iid, category, crop.x.toUShort(), crop.y.toUShort(), crop.width.toUShort(), crop.height.toUShort())
    }

    private fun row(row: AndroidRow) = HomeRow(
        catalog = emptyList(),
        rowKey = row.row_key,
        rowType = when (row.kind) {
            HomeRowKind.ContinueWatching -> HomeRowType.CONTINUE_WATCHING
            HomeRowKind.Collection -> HomeRowType.COLLECTION
            HomeRowKind.Channels -> HomeRowType.CHANNELS
        },
        title = row.title,
        reason = row.reason,
        collectionId = row.collection_id,
        definitionRevision = row.definition_revision,
        position = row.position.u32(),
        pinned = row.pinned,
        hidden = row.hidden,
        status = when (row.state) {
            HomeRowState.Ready -> HomeRowStatus.READY
            HomeRowState.Empty -> HomeRowStatus.EMPTY
            HomeRowState.Hidden -> HomeRowStatus.HIDDEN
            HomeRowState.Unavailable -> HomeRowStatus.UNAVAILABLE
        },
        evaluatedAtMs = row.evaluated_at_ms,
        canCopy = row.can_copy,
        unavailableReason = row.unavailable_reason,
        source = row.source?.let { source ->
            when (source) {
                HomeSource.Operational -> HomeRowSource.Operational
                is HomeSource.Channels -> HomeRowSource.Channels(source.version.u32(), source.channel_ids.size.toUInt())
                is HomeSource.Catalog -> HomeRowSource.Catalog(source.definition_revision)
                is HomeSource.Collection -> HomeRowSource.Collection(source.collection_id, source.definition_revision.toULong(),
                    source.rule_hash, source.window_limit?.u16(), source.membership_fingerprint, source.evaluated_at_ms)
                HomeSource.Unsupported -> HomeRowSource.Unsupported
            }
        },
        items = row.items.map(::item),
    )

    private fun item(item: AndroidItem) = HomeItem(
        id = item.id,
        mediaId = item.media_id.id,
        mediaKind = kind(item.media_type),
        title = item.title,
        subtitle = item.subtitle,
        posterIid = item.poster_iid,
        backdropIid = item.backdrop_iid,
        releaseDate = item.release_date,
        releaseYear = item.release_year?.u16(),
        runtimeMinutes = item.runtime_minutes?.u32(),
        audienceRating = item.ratings.audience,
        criticRating = item.ratings.critic,
        watch = item.watch?.let {
            HomeItemWatch(
                status = when (it.state) {
                    HomeWatchState.Unwatched -> HomeWatchStatus.UNWATCHED
                    HomeWatchState.InProgress -> HomeWatchStatus.IN_PROGRESS
                    HomeWatchState.Completed -> HomeWatchStatus.COMPLETED
                },
                progress = it.progress,
                positionSeconds = it.position_seconds?.toFloat(),
                durationSeconds = it.duration_seconds?.toFloat(),
                lastWatchedEpochSeconds = it.last_watched_epoch_seconds,
            )
        },
        playback = item.playback?.let {
            HomeItemPlayback(it.target_media_id, kind(it.target_media_type), when (it.hint) {
                HomePlaybackHint.Play -> HomePlayHint.PLAY
                HomePlaybackHint.Resume -> HomePlayHint.RESUME
                HomePlaybackHint.NextEpisode -> HomePlayHint.NEXT_EPISODE
            })
        },
        reason = item.reason,
    )

    private fun kind(type: HomeMediaType) = when (type) {
        HomeMediaType.Movie -> HomeMediaKind.MOVIE
        HomeMediaType.Series -> HomeMediaKind.SERIES
        HomeMediaType.Season -> HomeMediaKind.SEASON
        HomeMediaType.Episode -> HomeMediaKind.EPISODE
    }

    private fun enrollment(value: AndroidEnrollment) = when (value) {
        AndroidEnrollment.Pending -> HomeEnrollment.PENDING
        AndroidEnrollment.Skipped -> HomeEnrollment.SKIPPED
        AndroidEnrollment.Configured -> HomeEnrollment.CONFIGURED
    }

    // ---- the comparisons

    @Test fun capabilitiesChooseTheSameRead() {
        val ledger = ParityLedger("home_capabilities")
        val visited = mutableSetOf<String>()
        for (fixture in capabilities) {
            val session = session(fixture, sourceAware.first())
            fun compare(case: Case) = ledger.compare(case, androidChoice(session, case), coreChoice(case, session))
            val asRendered = rendered(fixture)
            assertEquals("$asRendered", coreChoice(asRendered, session), androidChoice(session, asRendered))
            compare(asRendered)
            shapeProbes(fixture.family, fixture.name, fixture.json, ClientCoreCorpus.shape(fixture.family), visited).forEach(::compare)
            boundsProbes(fixture.family, fixture.name, fixture.json as JsonObject).forEach(::compare)
            // Another server's capabilities: client-core decodes a read; the host check withholds it, as Android does.
            val other = editedCase(fixture.family, fixture.name, fixture.json, "/data/server_id", Probe.HOST_SERVER) { JsonPrimitive(OTHER_ID) }
            assertEquals("$other", decodeHomeCapabilities(200.toUShort(), null, fixture.bytes).read != null,
                decodeHomeCapabilities(200.toUShort(), null, other.body).read != null)
            assertEquals("$other", Outcome.Reads(ReadChoice(null)), coreChoice(other, session))
            compare(other)
        }
        assertReachesShape("home_capabilities", visited)
        ledger.finish()
    }

    @Test fun sourceAwareHomeReadsTheSame() = homeReadsTheSame("home_sources", sourceAware, 2u)

    @Test fun legacyHomeReadsTheSame() = homeReadsTheSame("home_legacy", legacy, 1u)

    private fun homeReadsTheSame(root: String, fixtures: List<CorpusFixture>, sourcesVersion: UInt) {
        val (capabilityFixture, read) = capabilitiesFor(sourcesVersion)
        val ledger = ParityLedger(root)
        val visited = mutableSetOf<String>()
        for (fixture in fixtures) {
            val session = session(capabilityFixture, fixture)
            fun core(case: Case) = hosted(coreHome(read, case), session)
            fun compare(case: Case) = ledger.compare(case, androidHome(session, capabilityFixture, read, case), core(case))
            val asRendered = rendered(fixture)
            val coreRendered = core(asRendered)
            assertTrue("$asRendered: client-core reads it", coreRendered is Outcome.Reads)
            assertEquals("$asRendered: the same projection", coreRendered, androidHome(session, capabilityFixture, read, asRendered))
            compare(asRendered)
            val base = fixture.json as JsonObject
            shapeProbes(root, fixture.name, base, ClientCoreCorpus.shape(root), visited).forEach(::compare)
            boundsProbes(root, fixture.name, base).forEach(::compare)
            homeRules(root, fixture.name, base, sourcesVersion == 2u).forEach(::compare)
            if (fixture.data["suggestions"] is JsonObject) {
                compare(editedCase(root, fixture.name, base, "/data/suggestions/version", Probe.VERSION_ABOVE_U32) { JsonPrimitive(1L shl 32) })
                compare(editedCase(root, fixture.name, base, "/data/suggestions/recommended_row_keys", Probe.RECOMMENDATIONS_ABOVE_256) {
                    JsonArray(List(257) { JsonPrimitive("k$it") })
                })
            }
            if (fixture.data["row_sources"] is JsonObject)
                compare(editedCase(root, fixture.name, base, "/data/row_sources/version", Probe.VERSION_ABOVE_U32) { JsonPrimitive(1L shl 32) })
            // Valid answers for another session: client-core decodes them; the host checks refuse them, as Android does.
            val policy = (fixture.data.getValue("authority") as JsonObject).getValue("policy_revision").jsonPrimitive.long
            for (other in listOf(
                editedCase(root, fixture.name, base, "/data/server_id", Probe.HOST_SERVER) { JsonPrimitive(OTHER_ID) },
                editedCase(root, fixture.name, base, "/data/authority/policy_revision", Probe.HOST_AUTHORITY) { JsonPrimitive(policy + 1) },
            )) {
                assertTrue("$other: client-core decodes it", coreHome(read, other) is Outcome.Reads)
                assertTrue("$other: the host check refuses it", core(other) is Outcome.Fails)
                compare(other)
            }
        }
        assertReachesShape(root, visited)
        ledger.finish()
    }

    /**
     * The structural rules Home's decode states it checks as Android's controller does (home.rs, and its test
     * answers_that_disagree_with_the_read_or_themselves_are_malformed), each broken once, with the boundary each limit
     * still admits; each edit states whether Android reads it, and the ledger checks that as well as the agreement.
     * Rows are found by what they are, not by position, and an edit whose row this fixture lacks is skipped.
     */
    private fun homeRules(root: String, fixture: String, base: JsonObject, sourceAware: Boolean): List<Case> {
        val cases = mutableListOf<Case>()
        fun rule(label: String, pointer: String, reads: Boolean = false, change: (JsonElement) -> JsonElement?) {
            cases += editedCase(root, fixture, base, pointer, Probe.RULE, label, reads, change)
        }
        val data = base.getValue("data").jsonObject
        val rows = data.getValue("rows").jsonArray.map { it.jsonObject }
        fun sourceKind(row: JsonObject) = (row["source"] as? JsonObject)?.get("kind")?.jsonPrimitive?.content
        val channels = rows.indexOfFirst { it.getValue("row_key").jsonPrimitive.content == "channels" }
        val collection = rows.indexOfFirst { sourceKind(it) == "collection" }
        val plain = rows.indices.filter { it != channels && sourceKind(rows[it]) !in setOf("collection", "channels") }
        val withItems = rows.indexOfFirst { it.getValue("items").jsonArray.isNotEmpty() }

        rule("the other read's schema", "/data/schema_version") { JsonPrimitive(if (sourceAware) 1 else 2) }
        rule("layout revision -1", "/data/layout_revision") { JsonPrimitive(-1) }
        rule("catalog revision of 256 bytes", "/data/catalog_revision", reads = true) { JsonPrimitive("r".repeat(256)) }
        rule("catalog revision of 257 bytes", "/data/catalog_revision") { JsonPrimitive("r".repeat(257)) }
        if ((data["row_sources"] as? JsonObject)?.get("channels") is JsonObject)
            rule("a channels descriptor of another summary window", "/data/row_sources/channels/summary_window_limit", reads = !sourceAware) { JsonPrimitive(30) }
        if (plain.size >= 2) rule("a duplicate row key", "/data/rows/${plain[1]}/row_key") { rows[plain[0]].getValue("row_key") }
        if (plain.isNotEmpty()) {
            val at = plain.last()
            rule("a row key with a space", "/data/rows/$at/row_key") { JsonPrimitive("row key") }
            rule("a row key of 128 characters", "/data/rows/$at/row_key", reads = true) { JsonPrimitive("k".repeat(128)) }
            rule("a row key of 129 characters", "/data/rows/$at/row_key") { JsonPrimitive("k".repeat(129)) }
            val most = if (sourceAware && channels >= 0) 34 else 33
            for (count in listOf(most, most + 1)) rule("$count rows", "/data/rows", reads = count == most) {
                JsonArray(rows + (rows.size until count).map { n ->
                    JsonObject(LinkedHashMap(rows[at]).apply { put("row_key", JsonPrimitive("extra_$n")); put("position", JsonPrimitive(n)) })
                })
            }
        }
        val last = rows.indices.maxByOrNull { rows[it].getValue("position").jsonPrimitive.long }
        if (last != null) rule("a position gap", "/data/rows/$last/position") { JsonPrimitive(rows.size) }
        if (channels >= 0) {
            val at = "/data/rows/$channels"
            if (withItems >= 0) rule("the Channels row with items", "$at/items") { rows[withItems].getValue("items") }
            rule("the Channels row copyable", "$at/can_copy") { JsonPrimitive(true) }
            rule("the Channels row with a collection", "$at/collection_id") { JsonPrimitive(OTHER_ID) }
            rule("the Channels row of another kind", "$at/kind") { JsonPrimitive("collection") }
            rule("the Channels row with another source", "$at/source") { JsonObject(mapOf("kind" to JsonPrimitive("operational"))) }
            if (plain.isNotEmpty()) rule("a Channels source on another row", "/data/rows/${plain.last()}/source") { rows[channels].getValue("source") }
            rule("a Channels source of version 2", "$at/source/version") { JsonPrimitive(2) }
            val ids = rows[channels].getValue("source").jsonObject.getValue("channel_ids").jsonArray
            if (ids.isNotEmpty()) {
                rule("a duplicate channel", "$at/source/channel_ids") { JsonArray(ids + ids.first()) }
                rule("a nil channel", "$at/source/channel_ids/0") { JsonPrimitive(NIL_ID) }
            }
            if (rows[channels].getValue("state").jsonPrimitive.content == "ready")
                rule("a Ready Channels row without channels", "$at/source/channel_ids") { JsonArray(emptyList()) }
        } else if (!sourceAware) {
            // A Channels row answers only the source-aware read.
            val row = this.sourceAware.firstNotNullOfOrNull { other ->
                other.data.getValue("rows").jsonArray.map { it.jsonObject }.firstOrNull { it.getValue("row_key").jsonPrimitive.content == "channels" }
            }
            if (row != null) rule("a Channels row under the legacy read", "/data/rows") {
                JsonArray(rows + JsonObject(LinkedHashMap(row).apply { put("position", JsonPrimitive(rows.size)) }))
            }
        }
        if (collection >= 0) {
            val at = "/data/rows/$collection"
            rule("a collection row's key not its collection's", "$at/row_key") { JsonPrimitive("collection_other") }
            rule("a collection row's collection_id not its source's", "$at/collection_id") { JsonPrimitive(OTHER_ID) }
            rule("a collection window of 40", "$at/source/window_limit", reads = true) { JsonPrimitive(40) }
            rule("a collection window of 41", "$at/source/window_limit") { JsonPrimitive(41) }
        }
        if (withItems >= 0) {
            val items = rows[withItems].getValue("items").jsonArray
            // Typed Resume positions share the twenty-card window with media.
            // A legacy list of channel IDs alone has no placement in that window.
            val mixed = rows[withItems].getValue("kind").jsonPrimitive.content == "continue_watching" &&
                (data["channel_slots"] as? JsonArray).orEmpty().isNotEmpty()
            val channelCount = if (mixed) (data["continue_channel_ids"] as? JsonArray).orEmpty().size else 0
            for (count in setOf(20 - channelCount, 21 - channelCount, 20, 21)) {
                rule("$count media items and $channelCount channel cards", "/data/rows/$withItems/items",
                    reads = count + channelCount <= 20) {
                    JsonArray(List(count) { items[it % items.size] })
                }
            }
            val (kind, id) = items.first().jsonObject.getValue("media_id").jsonObject.entries.single()
            val other = if (kind == "Movie") "series" else "movie"
            rule("an item id of another kind", "/data/rows/$withItems/items/0/id") { JsonPrimitive("$other:${id.jsonPrimitive.content}") }
            rule("an item kind not its media's", "/data/rows/$withItems/items/0/media_type") { JsonPrimitive(other) }
        }
        if (data["suggestions"] is JsonObject)
            rule("256 recommended row keys", "/data/suggestions/recommended_row_keys", reads = true) { JsonArray(List(256) { JsonPrimitive("k$it") }) }
        return cases
    }

    @Test fun errorBodiesAreRefusedByBoth() {
        val (sourceCapabilities, sourceRead) = capabilitiesFor(2u)
        val (legacyCapabilities, legacyRead) = capabilitiesFor(1u)
        val session = session(sourceCapabilities, sourceAware.first())
        for (case in errorCases()) {
            assertTrue("$case: Android capabilities", androidChoice(session, case) is Outcome.Fails)
            assertTrue("$case: client-core capabilities", coreChoice(case, session) is Outcome.Fails)
            for ((capabilities, read) in listOf(sourceCapabilities to sourceRead, legacyCapabilities to legacyRead)) {
                assertTrue("$case: Android Home", androidHome(session, capabilities, read, case) is Outcome.Fails)
                assertTrue("$case: client-core Home", coreHome(read, case) is Outcome.Fails)
            }
        }
    }

    private fun assertReachesShape(root: String, visited: Set<String>) {
        val unreached = ClientCoreCorpus.shape(root).plainPaths - visited
        assertTrue("$root: the probes reach every path of client-core's shape, not $unreached", unreached.isEmpty())
    }
}

/**
 * The error corpus with the status and `Retry-After` each body is served with. The files hold only bodies; these are
 * the answers client-core's errors root renders them from (server.rs `app_error`). An unmapped file fails.
 */
internal fun errorCases(): List<Case> = ClientCoreCorpus.fixtures("errors").map { fixture ->
    val (status, retryAfter) = requireNotNull(mapOf(
        "catalog_index_preparing" to (409 to "1"),
        "reason_token" to (409 to null),
        "reason_prose" to (404 to null),
    )[fixture.name]) { "errors/${fixture.name}: add its status and Retry-After to errorCases" }
    val error = (fixture.json as JsonObject).getValue("error") as JsonObject
    assertEquals("errors/${fixture.name}: error.status", status.toLong(), error.getValue("status").jsonPrimitive.long)
    Case(fixture.family, fixture.name, "", "$", null, fixture.bytes, status, retryAfter)
}
