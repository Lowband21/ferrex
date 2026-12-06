package com.ferrex.android.core.clientcore

import com.ferrex.connectivity.ResponseException
import okhttp3.mockwebserver.MockResponse
import okio.Buffer
import org.junit.Assert.fail
import java.io.File

/** What one decoder made of one body: a projection a host could use, or a refusal. */
internal sealed interface Outcome {
    data class Reads(val projection: Any) : Outcome
    data class Fails(val why: String) : Outcome
}

/** An Android decode whose result has no client-core projection (a value out of the projection's range or format). */
internal data class Unrepresentable(val why: String)

internal enum class Direction(val description: String) {
    ANDROID_ONLY("Android reads it and client-core refuses it: client-core is stricter"),
    CLIENT_CORE_ONLY("client-core reads it and Android refuses it: client-core is more tolerant"),
    PROJECTIONS_DIFFER("both read it, to different projections"),
}

internal fun direction(android: Outcome, core: Outcome): Direction? = when {
    android is Outcome.Fails && core is Outcome.Fails -> null
    android is Outcome.Reads && core is Outcome.Reads -> if (android.projection == core.projection) null else Direction.PROJECTIONS_DIFFER
    android is Outcome.Reads -> Direction.ANDROID_ONLY
    else -> Direction.CLIENT_CORE_ONLY
}

private const val INDEX = "catalog_index"
private const val ERRORS = "errors"
private const val CAPABILITIES = "home_capabilities"
private const val SOURCES = "home_sources"
private const val LEGACY = "home_legacy"
private val HOME = setOf(CAPABILITIES, SOURCES, LEGACY)
private val HOME_READS = setOf(SOURCES, LEGACY)
private val BOUNDS = setOf(Probe.BOUNDS_DEPTH, Probe.BOUNDS_KEYS, Probe.BOUNDS_ARRAY, Probe.BOUNDS_STRING, Probe.BOUNDS_SCALAR,
    Probe.BOUNDS_KEY_LENGTH, Probe.DUPLICATE_KEY)

private val UUID_SPELLINGS = setOf(Probe.UUID_UPPERCASE, Probe.UUID_UNHYPHENATED)
private val SHAPE_PROBES = setOf(Probe.REMOVE, Probe.NULL, Probe.UNKNOWN_KEY, Probe.UNKNOWN_STRING, Probe.UNKNOWN_VARIANT) +
    UUID_SPELLINGS

/**
 * Every way Android's Kotlin decoders and ferrex-client-core disagree today on the index and Home: the Android
 * switch's checklist. Each entry names the corpus roots where the sweep must observe it (none for a gap with no
 * client-core counterpart), the directions it may take,
 * the probes (and, where it is one line per field, the exact paths) that show it, why the two differ, and what the
 * switch changes for a user. The sweep fails on a disagreement no entry explains, on an entry a root no longer
 * observes, and, once every root of an entry has run, on a listed path no root observed. So this list stays exact
 * both ways. The wording follows docs/client-contracts.md ("Known divergences from Android").
 */
internal enum class Divergence(
    val roots: Set<String>,
    val directions: Set<Direction>,
    val reason: String,
    val atSwitch: String,
    val probes: Set<Probe>,
    /** The exact paths, each one a line of the checklist; null when any path under [within] (or any path) counts. */
    val paths: Set<String>? = null,
    val within: Set<String>? = null,
) {
    // Before UUID_SPELLING: a respelled ID inside the normalized query or the observation reads in client-core
    // because it drops both, whatever the spelling.
    INDEX_PROOF_UNCHECKED(setOf(INDEX), setOf(Direction.CLIENT_CORE_ONLY),
        "Android's validateAllForCollection checks that normalized_query is the one its request implies, verifies the " +
            "observation proof (authority, query_hash, member_count, ordered_membership_hash), and requires both to be " +
            "absent exactly when no library is readable; client-core decodes both and drops them (CatalogIndex: " +
            "\"Nobody can check the rest yet\")",
        "Lost at the switch unless decoding takes the request: keep these checks in Kotlin, or move them into " +
            "client-core first.",
        SHAPE_PROBES, within = setOf("$.data.normalized_query", "$.data.observation")),
    UUID_SPELLING(setOf(INDEX) + HOME, setOf(Direction.CLIENT_CORE_ONLY, Direction.PROJECTIONS_DIFFER),
        "client-core reads a UUID in any spelling the uuid crate parses and projects it canonical lowercase; Android " +
            "requires canonical lowercase wherever it checks an ID (CollectionMediaId, homeUuid, homeChannelIds, the " +
            "server, stamp and normalized-query comparisons) and keeps the raw string where it does not",
        "More tolerant, and IDs Android kept raw arrive lowercased; a saved Channels selection Android reads as " +
            "Unsupported (not editable) reads as Configured. The server writes canonical lowercase only.",
        UUID_SPELLINGS),
    INDEX_STAMP_STRICT(setOf(INDEX), setOf(Direction.ANDROID_ONLY),
        "AllLibraryIndexStamp is deny_unknown_fields because the server reads it back as the next request's `expected`; " +
            "Android's indexJson ignores unknown keys (LibraryIndexTransport.kt indexJson)",
        "A stamp key from a newer server makes the index unavailable, so sorting falls back to disabled, where Android " +
            "ignores the key today (verdict: Index stamp).",
        setOf(Probe.UNKNOWN_KEY), paths = setOf("$.data.stamp")),
    INDEX_OBSERVATION_STRICT(setOf(INDEX), setOf(Direction.ANDROID_ONLY),
        "BrowseCollectionObservation and CollectionAuthoringAuthority are deny_unknown_fields (they are " +
            "`expected_observation` in collection-authoring requests); Android ignores unknown keys there",
        "An observation key from a newer server makes the index unavailable.",
        setOf(Probe.UNKNOWN_KEY), paths = setOf("$.data.observation", "$.data.observation.authority")),
    ENVELOPE_STATUS_OPTIONAL(HOME, setOf(Direction.ANDROID_ONLY),
        "Android's Home transport reads ApiEnvelope, whose status is optional, so a body without a status, or with a " +
            "null one, reads; client-core requires status \"success\" (the index transport requires it too)",
        "Stricter. The server always writes status.",
        setOf(Probe.REMOVE, Probe.NULL), paths = setOf("$.status")),
    MISSING_FIELD_DEFAULTS(HOME, setOf(Direction.ANDROID_ONLY),
        "Where Android's DTO fills in a missing field (row sources' max_rows and max_attached_collections as 0, " +
            "suggestions' recommended_row_keys as empty), client-core requires what the server's type requires",
        "Stricter: a version-1 row sources without its bounds, or version-1 suggestions without recommended_row_keys, " +
            "fails the capabilities or Home read. The server writes none of these.",
        setOf(Probe.REMOVE), paths = setOf("$.data.row_sources.max_rows", "$.data.row_sources.max_attached_collections",
            "$.data.suggestions.recommended_row_keys", "$.data.home.row_sources.max_rows",
            "$.data.home.row_sources.max_attached_collections")),
    RAW_STRINGS(HOME, setOf(Direction.ANDROID_ONLY),
        "Android keeps these as strings it never parses (HomeItem.poster_iid and backdrop_iid, " +
            "continue_channel_ids, HomeRow.evaluated_at and collection_id, the Collection source's evaluated_at, and the " +
            "capabilities' server_id, which it only compares); client-core reads the server's types, UUIDs and RFC 3339 times",
        "Stricter: a value that is not a UUID or a time fails Home (or the capabilities read) instead of reaching the UI " +
            "as text; a capabilities server_id that is not a UUID is an error rather than \"Home unsupported\". " +
            "The server writes none of these.",
        setOf(Probe.UNKNOWN_STRING), paths = setOf("$.data.continue_channel_ids[]", "$.data.rows[].collection_id",
            "$.data.rows[].evaluated_at", "$.data.rows[].source.evaluated_at", "$.data.rows[].items[].poster_iid",
            "$.data.rows[].items[].backdrop_iid", "$.data.server_id")),
    HOME_JSON_BOUNDS(setOf(INDEX) + HOME, setOf(Direction.CLIENT_CORE_ONLY),
        "Android runs HomeJsonBounds before decoding Home and index bodies (depth 16, 64 keys, 128-character keys, " +
            "2048 elements on Home, 32 KiB strings, 64-character scalars, no duplicate key); client-core applies only " +
            "byte bounds, and a duplicate key in Home's `data` keeps its last value (the index's typed decode refuses one)",
        "More tolerant. The server's renderings stay inside every bound.",
        BOUNDS),
    RUST_BOUNDED_VALUES(HOME_READS, setOf(Direction.ANDROID_ONLY),
        "The server's types bound a suggestions or row-sources version to u32 and client-core allows at most 256 " +
            "recommended row keys; Android reads a version as Long and any number of keys",
        "Stricter. The server writes none of these.",
        setOf(Probe.VERSION_ABOVE_U32, Probe.RECOMMENDATIONS_ABOVE_256)),
    PREPARING_NEEDS_EXACT_BODY(setOf(ERRORS), setOf(Direction.ANDROID_ONLY),
        "client-core reads the 409 as Preparing only when the body is exactly the server's, including error.status " +
            "409; Android's classifyIndexError does not look at error.status",
        "A preparing answer without error.status becomes a Conflict with no code instead of a retry after 1 s. " +
            "The server always writes error.status.",
        setOf(Probe.REMOVE, Probe.NULL), paths = setOf("$.error.status")),
    /** Not a sweep outcome: the errors test records it for each refusal client-core gives a code. */
    INDEX_REFUSAL_CODES(setOf(ERRORS), setOf(Direction.PROJECTIONS_DIFFER),
        "client-core gives the index's reason token as a refusal code (Conflict index_changed); Android's " +
            "classifyIndexError keeps only Preparing and a status message",
        "The switch can branch on the codes CatalogIndex.decode documents, which Android cannot today.",
        emptySet()),
    /** Not a sweep outcome: the errors test records it for each refusal it builds whose client-core class it checks. */
    INDEX_REFUSAL_CLASSES(setOf(ERRORS), setOf(Direction.PROJECTIONS_DIFFER),
        "client-core classifies a refusal by its status: 401 Unauthorized, 403 Forbidden, and 429 or 503 Busy with " +
            "Retry-After as delay-seconds (none when absent). Android's index transport returns a Failure message for " +
            "each (its own message for a JSON 503, and \"not understood\" for an empty body, which HomeJsonBounds " +
            "refuses before classifyIndexError runs) and reads Retry-After only for the preparing answer",
        "The switch can tell a busy server, and how long it asks to wait, from a signed-out session or a forbidden " +
            "read; Android's transport hands its caller only a message for each. The server's rate limiter answers 429 " +
            "with an empty body and the delay only in Retry-After.",
        emptySet()),
    /** A gap, not a sweep outcome: client-core has nothing to compare (no roots). Android's side is pinned in a test. */
    INDEX_CAPABILITIES_NO_DECODER(emptySet(), emptySet(),
        "Android decodes GET /api/v1/libraries/indices/capabilities itself and reads supported_sorts and " +
            "supported_filter_modes as strings, dropping values it does not know (LibraryIndexCapabilities); " +
            "client-core has no decoder for it and the corpus no fixture",
        "The index cannot switch until client-core decodes these capabilities. api-types' SortBy is a closed enum " +
            "that requests share, so that decoder must drop unknown sorts as Android does, or one new server sort " +
            "disables sorting on every installed client (refutation B1).",
        emptySet()),
    ;

    fun matches(case: Case): Boolean = case.probe in probes && (paths == null || case.path in paths) &&
        (within == null || within.any { case.path == it || case.path.startsWith("$it.") || case.path.startsWith("$it[") })
}

/**
 * One family's comparison: every case is either an agreement or explained by a [Divergence], the first in declaration
 * order that matches it (entries can overlap, so the more specific one comes first).
 */
internal class ParityLedger(private val root: String) {
    private val observed = linkedMapOf<Divergence, MutableList<Pair<Case?, String>>>()
    private val unclassified = linkedMapOf<String, MutableList<String>>()
    private val expectationMisses = mutableListOf<String>()
    private var cases = 0
    private var agreements = 0

    fun compare(case: Case, android: Outcome, core: Outcome): Direction? {
        cases++
        // A rule edit that both sides refuse for some other reason would pass as an agreement; its stated outcome
        // on Android's side is checked too.
        if (case.androidReads != null && (android is Outcome.Reads) != case.androidReads)
            expectationMisses += "$case: Android ${android.brief()}, not what the rule states"
        val direction = direction(android, core) ?: run { agreements++; return null }
        val line = "$case: Android ${android.brief()}; client-core ${core.brief()}" +
            if (direction == Direction.PROJECTIONS_DIFFER) "; first difference: ${firstDifference(android, core)}" else ""
        val divergence = Divergence.entries.firstOrNull { root in it.roots && direction in it.directions && it.matches(case) }
        if (divergence == null) unclassified.getOrPut("[$direction] ${case.probe ?: "as rendered"} ${case.path}") { mutableListOf() } += line
        else observed.getOrPut(divergence) { mutableListOf() } += case to line
        return direction
    }

    fun observe(divergence: Divergence, line: String) {
        cases++
        observed.getOrPut(divergence) { mutableListOf() } += null to line
    }

    /**
     * Fails when a disagreement is unexplained, a rule edit's outcome on Android is not the one it states, a divergence
     * this root lists was not observed, or (once every root of a divergence has finished in this JVM) one of its listed
     * paths was observed by no root. Writes the report.
     */
    fun finish() {
        val missing = Divergence.entries.filter { root in it.roots && it !in observed }
        synchronized(ParityLedger) {
            observed.forEach { (divergence, lines) -> observedPaths.getOrPut(divergence) { sortedSetOf() } += lines.mapNotNull { it.first?.path } }
            finishedRoots += root
        }
        val unobservedPaths = synchronized(ParityLedger) {
            Divergence.entries.filter { it.paths != null && root in it.roots && finishedRoots.containsAll(it.roots) }
                .flatMap { divergence -> (divergence.paths!! - observedPaths[divergence].orEmpty()).map { "${divergence.name} $it" } }
        }
        val report = buildString {
            appendLine("client-core parity: $root")
            appendLine("cases $cases, agreements $agreements, named divergences ${observed.values.sumOf { it.size }}, " +
                "unexplained ${unclassified.values.sumOf { it.size }}")
            for ((divergence, lines) in observed) {
                appendLine("== ${divergence.name} (${lines.size})")
                appendLine("   why: ${divergence.reason}")
                appendLine("   at the switch: ${divergence.atSwitch}")
                lines.mapNotNull { it.first }.groupingBy { "${it.probe} ${it.path}" }.eachCount()
                    .forEach { (line, count) -> appendLine("   seen: $line ($count)") }
                lines.take(4).forEach { appendLine("   e.g. ${it.second}") }
            }
            for ((group, lines) in unclassified) {
                appendLine("!! UNEXPLAINED $group (${lines.size})")
                lines.take(3).forEach { appendLine("   e.g. $it") }
            }
            missing.forEach { appendLine("!! NOT OBSERVED ${it.name}") }
            unobservedPaths.forEach { appendLine("!! LISTED PATH NOT OBSERVED BY ANY ROOT $it") }
            expectationMisses.forEach { appendLine("!! RULE $it") }
        }
        println(report)
        // Each unit-test variant writes its own copy, named from the classpath it runs on.
        val variant = System.getProperty("java.class.path").orEmpty().let { classpath ->
            listOf("mobileDebug", "tvDebug", "mobileRelease", "tvRelease").firstOrNull { it in classpath } ?: "unit"
        }
        runCatching { File("build/client-core-parity/$variant").apply { mkdirs() }.resolve("$root.txt").writeText(report) }
        if (unclassified.isNotEmpty() || missing.isNotEmpty() || unobservedPaths.isNotEmpty() || expectationMisses.isNotEmpty()) fail(report)
    }

    companion object {
        /** Across this JVM's ledgers: the paths each divergence was observed at, and the roots that finished. */
        private val observedPaths = mutableMapOf<Divergence, MutableSet<String>>()
        private val finishedRoots = mutableSetOf<String>()
    }
}

private fun Outcome.brief(): String = when (this) {
    is Outcome.Fails -> "refuses ($why)"
    is Outcome.Reads -> if (projection is Unrepresentable) "reads (no client-core projection: ${projection.why})" else "reads"
}

private fun firstDifference(android: Outcome, core: Outcome): String {
    val a = (android as Outcome.Reads).projection.toString()
    val b = (core as Outcome.Reads).projection.toString()
    val at = a.zip(b).indexOfFirst { (x, y) -> x != y }.let { if (it < 0) minOf(a.length, b.length) else it }
    fun around(text: String) = text.substring(maxOf(0, at - 60), minOf(text.length, at + 60))
    return "Android …${around(a)}… client-core …${around(b)}…"
}

internal fun ResponseException.describe(): String = javaClass.simpleName + (message?.takeIf { it.isNotBlank() }?.let { "($it)" } ?: "")

internal fun Case.response(): MockResponse = MockResponse().setResponseCode(status)
    .setHeader("Content-Type", "application/json").setBody(Buffer().write(body))
    .apply { retryAfter?.let { setHeader("Retry-After", it) } }

internal fun Long.u32(): UInt { require(this in 0..UInt.MAX_VALUE.toLong()) { "$this is not a u32" }; return toUInt() }
internal fun Int.u32(): UInt { require(this >= 0) { "$this is not a u32" }; return toUInt() }
internal fun Int.u16(): UShort { require(this in 0..UShort.MAX_VALUE.toInt()) { "$this is not a u16" }; return toUShort() }
internal fun Int.u64(): ULong { require(this >= 0) { "$this is not a u64" }; return toULong() }

/** A valid ID that is no session's, for the answers to another session or request. */
internal const val OTHER_ID = "ffffffff-ffff-4fff-bfff-ffffffffffff"
