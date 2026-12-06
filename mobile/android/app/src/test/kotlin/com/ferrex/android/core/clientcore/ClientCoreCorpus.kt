package com.ferrex.android.core.clientcore

import kotlinx.serialization.json.Json
import kotlinx.serialization.json.JsonArray
import kotlinx.serialization.json.JsonElement
import kotlinx.serialization.json.JsonNull
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.JsonPrimitive
import java.io.File
import java.util.UUID

/**
 * ferrex-client-core's server-rendered corpus (crates/ferrex-client-core/fixtures). app/build.gradle.kts puts that
 * directory on the test classpath, so these tests read the files client-core's wire_contract test renders and checks,
 * never a copy. A family is one directory; its fixtures are the `*.json` files directly inside it (an `archive/`
 * subdirectory of older renders is not read), and `shape.txt` is client-core's probed shape of the family.
 */
internal object ClientCoreCorpus {
    private val root: File by lazy {
        val marker = requireNotNull(ClientCoreCorpus::class.java.classLoader?.getResource("catalog_index/shape.txt")) {
            "ferrex-client-core's fixtures are not on the test classpath (app/build.gradle.kts test resources)"
        }
        requireNotNull(File(marker.toURI()).parentFile?.parentFile)
    }

    fun fixtures(family: String): List<CorpusFixture> {
        val directory = File(root, family)
        val files = requireNotNull(directory.listFiles { file -> file.isFile && file.extension == "json" }) { "no corpus family $family" }
        require(files.isNotEmpty()) { "corpus family $family has no fixtures" }
        return files.sortedBy { it.name }.map { CorpusFixture(family, it.nameWithoutExtension, it.readBytes()) }
    }

    fun fixture(family: String, name: String): CorpusFixture =
        requireNotNull(fixtures(family).singleOrNull { it.name == name }) { "corpus fixture $family/$name is missing" }

    fun shape(family: String): CorpusShape = CorpusShape.parse(File(File(root, family), "shape.txt").readText())
}

internal class CorpusFixture(val family: String, val name: String, val bytes: ByteArray) {
    val json: JsonElement by lazy { Json.parseToJsonElement(bytes.decodeToString()) }
    val data: JsonObject get() = (json as JsonObject).getValue("data") as JsonObject
    override fun toString() = "$family/$name"
}

/** One enum client-core's shape names at a path: `enum MediaID(external): Movie Series !Season !Episode`. */
internal data class ShapeEnum(val name: String, val tagging: String, val variants: List<String>)

/** The parts of client-core's `shape.txt` these tests use: its paths, and which of them are enums. */
internal class CorpusShape(val paths: Set<String>, val enums: Map<String, ShapeEnum>) {
    /** A shape path with its internally tagged variant markers (`<catalog>`) removed, as the probes name paths. */
    val plainPaths: Set<String> get() = paths.mapTo(sortedSetOf()) { it.replace(Regex("<[^>]*>"), "") }

    companion object {
        fun parse(text: String): CorpusShape {
            val paths = linkedSetOf<String>()
            val enums = linkedMapOf<String, ShapeEnum>()
            // The strict-path table after "# Strict paths" restates paths; only the probed lines describe the shape.
            for (line in text.substringBefore("\n# Strict paths").lines()) {
                if (!line.startsWith("$")) continue
                val tokens = line.split(Regex(" {2,}"))
                val path = tokens.first()
                paths += path
                tokens.firstOrNull { it.startsWith("enum ") }?.let { token ->
                    val match = requireNotNull(Regex("""enum (\w+)\((\w+)\): (.*)""").matchEntire(token)) { "unreadable enum: $line" }
                    val (name, tagging, variants) = match.destructured
                    enums[path] = ShapeEnum(name, tagging, variants.split(' ').map { it.removePrefix("!") })
                }
            }
            return CorpusShape(paths, enums)
        }
    }
}

/**
 * The one-change edits applied to a corpus fixture. The first five are client-core's own shape probes
 * (wire_contract/shape.rs) and the two UUID spellings are added to them, all applied at every instance; the rest are
 * the fixed cases those probes cannot reach.
 */
internal enum class Probe(val description: String) {
    REMOVE("the member is removed"),
    NULL("the value is null"),
    UNKNOWN_KEY("an unknown key is added to the object"),
    UNKNOWN_STRING("the string is replaced by an unknown one"),
    UNKNOWN_VARIANT("an externally tagged enum names an unknown variant"),
    UUID_UPPERCASE("a canonical UUID that has letters is spelled in upper case"),
    UUID_UNHYPHENATED("a canonical UUID is spelled without hyphens (the uuid crate's simple form)"),
    // HomeJsonBounds' lexical limits, each exceeded once by an unknown key added to `data`.
    BOUNDS_DEPTH("an unknown value nested deeper than 16"),
    BOUNDS_KEYS("an object with more than 64 keys"),
    BOUNDS_ARRAY("an array of 2049 elements"),
    BOUNDS_STRING("a string over 32 KiB"),
    BOUNDS_SCALAR("a number token over 64 characters"),
    BOUNDS_KEY_LENGTH("a key over 128 characters"),
    DUPLICATE_KEY("a key of `data` appears twice, the server's value last"),
    // The structural rules each decoder states (a count, a range, a key, a position or a cross-field agreement),
    // one labelled edit each; see Case.label.
    RULE("a structural rule of the decoders"),
    // Values a newer server could send that the server's own types bound.
    VERSION_ABOVE_U32("a version above u32"),
    RECOMMENDATIONS_ABOVE_256("257 recommended row keys"),
    // A refusal the error corpus has no file for, built in the test as the server answers it; see Case.label.
    REFUSAL("a refusal status the corpus has no body for"),
    // The index capabilities' edges, one labelled edit of the server's answer each; see Case.label.
    CAPABILITY("an unknown or unoffered sort or filter mode, a list's limit, a max_members or schema bound, the byte bound"),
    // An answer decode reads that answers another request, or the limit such a check allows; see Case.label.
    ANSWER("a check of an index answer against its request"),
    // A valid answer for another session or request: what each handle's documentation leaves to its caller.
    HOST_SERVER("another server's answer"),
    HOST_AUTHORITY("an answer at another policy revision"),
    HOST_REQUEST_ID("an answer to another request"),
    HOST_ACCOUNT("an answer stamped for another account"),
    HOST_LIBRARY("a key from a library the session may not read"),
}

/** The two other spellings of a canonical UUID. */
internal val UUID_SPELLING_PROBES = setOf(Probe.UUID_UPPERCASE, Probe.UUID_UNHYPHENATED)

/** HomeJsonBounds' lexical limits, each exceeded once ([boundsProbes]). */
internal val BOUNDS_PROBES = setOf(Probe.BOUNDS_DEPTH, Probe.BOUNDS_KEYS, Probe.BOUNDS_ARRAY, Probe.BOUNDS_STRING, Probe.BOUNDS_SCALAR,
    Probe.BOUNDS_KEY_LENGTH, Probe.DUPLICATE_KEY)

/** One body both decoders read: a corpus fixture as rendered, or with one probe applied at [pointer]. */
internal class Case(
    val root: String,
    val fixture: String,
    val pointer: String,
    val path: String,
    val probe: Probe?,
    val body: ByteArray,
    val status: Int = 200,
    val retryAfter: String? = null,
    /** What a [Probe.RULE] edit breaks or reaches, such as "21 items", or which server answer a [Probe.REFUSAL] is. */
    val label: String? = null,
    /** For a [Probe.RULE] edit: whether Android reads it (a limit's boundary) or refuses it (the rule broken). */
    val androidReads: Boolean? = null,
) {
    override fun toString() = if (probe == null) "$root/$fixture as rendered"
        else "$root/$fixture ${probe.name}${label?.let { " \"$it\"" }.orEmpty()} at ${pointer.ifEmpty { "/" }} ($path)"
}

private const val UNKNOWN_KEY = "zz_unknown_key"
private const val UNKNOWN_STRING = "zz_unknown"
private const val UNKNOWN_EXTERNAL = "ZzUnknown"

internal fun isCanonicalUuid(value: String) = runCatching { UUID.fromString(value).toString() == value }.getOrDefault(false)

/** [this] with the value at [tokens] replaced by [change]'s result, or removed when that is null. */
internal fun JsonElement.edited(tokens: List<String>, change: (JsonElement) -> JsonElement?): JsonElement {
    if (tokens.isEmpty()) return requireNotNull(change(this)) { "the root cannot be removed" }
    val head = tokens.first()
    val rest = tokens.drop(1)
    return when (this) {
        is JsonObject -> {
            val child = getValue(head)
            val next = if (rest.isEmpty()) change(child) else child.edited(rest, change)
            JsonObject(LinkedHashMap(this).apply { if (next == null) remove(head) else put(head, next) })
        }
        is JsonArray -> {
            val index = head.toInt()
            JsonArray(mapIndexed { at, element ->
                if (at != index) element
                else if (rest.isEmpty()) requireNotNull(change(element)) { "an array element is never removed" }
                else element.edited(rest, change)
            })
        }
        else -> error("pointer /${tokens.joinToString("/")} goes through a scalar")
    }
}

internal fun JsonElement.at(pointer: String): JsonElement? =
    pointer.split('/').drop(1).fold(this as JsonElement?) { node, token ->
        when (node) { is JsonObject -> node[token]; is JsonArray -> token.toIntOrNull()?.let(node::getOrNull); else -> null }
    }

/**
 * client-core's shape probes, applied to every instance of [base] one at a time, as wire_contract/shape.rs applies them:
 * removal of each member, null for each value, an unknown key in each object (an unknown variant in each externally
 * tagged enum instead), an unknown string for each string, and, added here, other spellings of each canonical UUID
 * (upper case where that differs, and without hyphens). Every probe changes the body (checked). An
 * unknown variant of a unit or internally tagged enum is the unknown string at its value or tag. [visited] collects
 * every probed path, so the caller can check the corpus reaches all of client-core's shape.
 */
internal fun shapeProbes(root: String, fixture: String, base: JsonElement, shape: CorpusShape,
                         visited: MutableSet<String> = mutableSetOf()): List<Case> {
    val cases = mutableListOf<Case>()
    fun visit(node: JsonElement, tokens: List<String>, path: String, member: Boolean) {
        visited += path
        fun probe(probe: Probe, change: (JsonElement) -> JsonElement?) {
            val edited = base.edited(tokens, change)
            check(edited != base) { "$fixture: $probe at /${tokens.joinToString("/")} changes nothing" }
            cases += Case(root, fixture, tokens.joinToString("") { "/$it" }, path, probe, edited.toString().encodeToByteArray())
        }
        if (member) probe(Probe.REMOVE) { null }
        if (node !is JsonNull) probe(Probe.NULL) { JsonNull }
        when (node) {
            is JsonObject -> {
                if (shape.enums[path]?.tagging == "external") {
                    if (node.size == 1) probe(Probe.UNKNOWN_VARIANT) { JsonObject(mapOf(UNKNOWN_EXTERNAL to node.values.single())) }
                } else probe(Probe.UNKNOWN_KEY) { JsonObject(LinkedHashMap(node).apply { put(UNKNOWN_KEY, JsonPrimitive(1)) }) }
                node.forEach { (key, value) -> visit(value, tokens + key, "$path.$key", member = true) }
            }
            is JsonArray -> node.forEachIndexed { index, value -> visit(value, tokens + index.toString(), "$path[]", member = false) }
            is JsonPrimitive -> if (node.isString) {
                probe(Probe.UNKNOWN_STRING) { JsonPrimitive(UNKNOWN_STRING) }
                if (isCanonicalUuid(node.content)) {
                    // Most corpus IDs are digits only, which upper case leaves unchanged; every ID has a simple form.
                    if (node.content.any { it in 'a'..'f' }) probe(Probe.UUID_UPPERCASE) { JsonPrimitive(node.content.uppercase()) }
                    probe(Probe.UUID_UNHYPHENATED) { JsonPrimitive(node.content.replace("-", "")) }
                }
            }
        }
    }
    visit(base, emptyList(), "$", member = false)
    return cases
}

/** The HomeJsonBounds cases: each adds one unknown member to `data` that exceeds exactly one lexical limit. */
internal fun boundsProbes(root: String, fixture: String, base: JsonObject): List<Case> {
    fun withData(probe: Probe, extra: Map<String, JsonElement>) = Case(root, fixture, "/data", "$.data", probe,
        base.edited(listOf("data")) { data -> JsonObject(LinkedHashMap(data as JsonObject).apply { putAll(extra) }) }
            .toString().encodeToByteArray())
    val data = base.getValue("data") as JsonObject
    val nested = (1..20).fold(JsonArray(emptyList()) as JsonElement) { inner, _ -> JsonArray(listOf(inner)) }
    // A string member where `data` has one; the index capabilities have only booleans, numbers and lists.
    val duplicate = data.keys.firstOrNull { (data.getValue(it) as? JsonPrimitive)?.isString == true }
        ?: data.keys.first { data.getValue(it) is JsonPrimitive }
    val duplicated = base.toString().replaceFirst("\"data\":{", "\"data\":{${JsonPrimitive(duplicate)}:\"parity-duplicate\",")
    return listOf(
        withData(Probe.BOUNDS_DEPTH, mapOf(UNKNOWN_KEY to nested)),
        withData(Probe.BOUNDS_KEYS, (0 until 64).associate { "${UNKNOWN_KEY}_$it" to JsonPrimitive(it) }),
        withData(Probe.BOUNDS_ARRAY, mapOf(UNKNOWN_KEY to JsonArray(List(2049) { JsonPrimitive(0) }))),
        withData(Probe.BOUNDS_STRING, mapOf(UNKNOWN_KEY to JsonPrimitive("a".repeat(32 * 1024 + 1)))),
        withData(Probe.BOUNDS_SCALAR, mapOf(UNKNOWN_KEY to JsonPrimitive("1".repeat(65).toBigInteger()))),
        withData(Probe.BOUNDS_KEY_LENGTH, mapOf("k".repeat(129) to JsonPrimitive(1))),
        Case(root, fixture, "/data/$duplicate", "$.data.$duplicate", Probe.DUPLICATE_KEY, duplicated.encodeToByteArray()),
    )
}

/** [base] with one edit at [pointer], as a [Case] of [probe]. */
internal fun editedCase(root: String, fixture: String, base: JsonElement, pointer: String, probe: Probe,
                        label: String? = null, androidReads: Boolean? = null, change: (JsonElement) -> JsonElement?): Case =
    editedBody(root, fixture, base.edited(pointer.split('/').drop(1), change), pointer, probe, label, androidReads)

/** [body] as a [Case] of [probe] at [pointer], for an edit made in more than one place. */
internal fun editedBody(root: String, fixture: String, body: JsonElement, pointer: String, probe: Probe, label: String? = null,
                        androidReads: Boolean? = null): Case {
    val tokens = pointer.split('/').drop(1)
    return Case(root, fixture, pointer, "$" + tokens.joinToString("") { if (it.toIntOrNull() != null) "[]" else ".$it" }, probe,
        body.toString().encodeToByteArray(), label = label, androidReads = androidReads)
}

internal const val NIL_ID = "00000000-0000-0000-0000-000000000000"
