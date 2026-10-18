package com.ferrex.android.core.collections

import com.ferrex.android.core.browse.*
import com.ferrex.android.core.home.HomeJsonBounds
import com.ferrex.android.core.library.LibraryKind
import kotlinx.serialization.*
import kotlinx.serialization.json.*
import java.security.MessageDigest
import java.util.UUID

internal const val COLLECTION_TITLE_MAX_UTF8_BYTES = 512
internal fun collectionTitleError(value: String): String? = when {
    value.isBlank() -> "Enter a collection name"
    value.toByteArray(Charsets.UTF_8).size > COLLECTION_TITLE_MAX_UTF8_BYTES -> "Collection names can use up to 512 UTF-8 bytes"
    else -> null
}

internal val collectionAuthoringJson = Json { ignoreUnknownKeys = true; encodeDefaults = true; explicitNulls = true }
private val proposalCommandJson = Json { ignoreUnknownKeys = false }
internal fun authoringUuid(value: String) { require(UUID.fromString(value).toString() == value) }
internal fun authoringHash(value: String) { require(value.matches(Regex("v1:[0-9a-f]{64}"))) }

/** Stable journal namespace excludes bearer, login generation and grant. Executable binding does not. */
@Serializable internal data class CollectionAuthoringScope(val origin: String, val server: String, val account: String)
internal data class CollectionAuthoringBinding(val authority: CollectionAuthority, val index: LibraryIndexBinding) {
    init {
        require(authority.serverUrl == index.origin && authority.userId == index.route.identity.accountId &&
            authority.sessionKey == index.route.sessionKey && authority.contentAccessKey == index.route.grantKey &&
            authority.contentAccessEpoch == index.route.epoch)
    }
    val scope get() = CollectionAuthoringScope(index.origin, index.route.identity.serverId, authority.userId)
    val observationAuthority get() = CollectionAuthoringAuthority(scope.server, index.policy, index.corpus)
}
internal class CollectionAuthoringCredentials(val bearer: String, val stillCurrent: () -> Boolean)
@Serializable internal data class CollectionAuthoringAuthority(val server_id: String, val policy_revision: Long, val corpus_revision: Long)
@Serializable internal data class CollectionAuthoringCapabilities(
    val schema_version: Int,
    val browse_query_v1: Boolean = false,
    val atomic_edit_v1: Boolean = false,
    val live_order_v1: Boolean = false,
    val live_order_intent_v1: Boolean = false,
    val terminal_operation_resolution_v1: Boolean = false,
    val supported_media_types: List<String> = emptyList(),
    val supported_sorts: List<String> = emptyList(),
    val supported_search_modes: List<String> = emptyList(),
    val max_query_members: Int = 0,
    val max_batch_edits: Int = 0,
) {
    fun supports(query: LibraryBrowseQuery, kind: BrowseMediaType) = schema_version == 1 && browse_query_v1 &&
        kind.routeValue in supported_media_types && query.sort.wire in supported_sorts &&
        (query.search.isNullOrBlank() || "exact_fields_v1" in supported_search_modes) && max_query_members in 1..100_000
}
@Serializable internal data class CollectionBrowseObservation(
    val query_hash: String, val authority: CollectionAuthoringAuthority,
    val ordered_membership_hash: String, val member_count: Int,
)
@Serializable internal data class CollectionBrowsePreview(
    val schema_version: Int, val normalized_query: JsonObject,
    val observation: CollectionBrowseObservation, val complete: Boolean,
    val sample: List<CollectionMediaId>, val warnings: List<String>,
)
@Serializable internal data class CollectionAuthoringDefinitionState(
    val schema_version: Int, val collection_id: String, val definition_revision: Long,
    val title: String, val duplicate_policy: String = "deduplicate_media",
    // Retain unknown definitions/clauses in full. Unsupported editors never reconstruct them.
    val definition: JsonObject, val authority: CollectionAuthoringAuthority,
)
@Serializable internal data class CollectionLiveVersion(val policy: Long, val membership: Long, val overlay: Long)
@Serializable internal data class CollectionEditObservation(
    val definition_revision: Long, val authority: CollectionAuthoringAuthority,
    val live_version: CollectionLiveVersion? = null,
    val ordered_membership_hash: String, val member_count: Int,
)
@Serializable internal data class CollectionEditableItem(
    val item_key: String, val position: Int, val media_id: CollectionMediaId? = null,
    val title: String? = null, val availability: String,
)
@Serializable internal data class CollectionEditableSnapshot(
    val schema_version: Int, val state: CollectionAuthoringDefinitionState,
    val observation: CollectionEditObservation, val items: List<CollectionEditableItem>, val complete: Boolean,
) {
    fun validate(binding: CollectionAuthoringBinding) {
        require(schema_version == 1 && state.schema_version == 1 && complete)
        authoringUuid(state.collection_id)
        require(state.authority == binding.observationAuthority && observation.authority == state.authority)
        require(observation.definition_revision == state.definition_revision && state.definition_revision >= 0)
        authoringHash(observation.ordered_membership_hash)
        require(items.size <= 100_000 && items.size == observation.member_count)
        require(items.map { it.item_key }.distinct().size == items.size)
        require(items.map { it.position } == items.indices.toList())
        require(observation.ordered_membership_hash == collectionCanonicalHash(JsonArray(items.map {
            JsonArray(listOf(JsonPrimitive(it.item_key), JsonPrimitive(it.position)))
        })))
        items.forEach {
            require(it.item_key.isNotBlank() && it.item_key.toByteArray().size <= 256)
            require(it.availability in setOf("available", "unavailable", "restricted"))
            require(it.availability != "restricted" || (it.media_id == null && it.title == null))
        }
    }
}
@Serializable internal data class CollectionAuthoringEditOutcome(
    val edit_index: Int, val client_key: String? = null, val member_key: String? = null, val status: String,
)
@Serializable internal data class CollectionAuthoringReceipt(
    val schema_version: Int, val operation_id: String, val payload_hash: String,
    val collection_id: String, val base_revision: Long? = null, val result_revision: Long,
    val definition_hash: String, val membership_hash: String, val member_count: Int,
    val outcomes: List<CollectionAuthoringEditOutcome> = emptyList(),
    val live_version: CollectionLiveVersion? = null, val available: Boolean, val replayed: Boolean,
)
@Serializable internal data class CollectionAuthoringOperationResult(
    val schema_version: Int, val account_id: String, val server_id: String, val outcome: JsonObject,
)

/** Exact bytes are durable before dispatch. Readback correlates payload as well as operation ID. */
@Serializable internal data class CollectionAuthoringCommand(
    val kind: String, val operation: String, val collection: String?, val body: String,
) {
    val protocol get() = if (kind == COLLECTION_PROPOSAL_COMMAND) CollectionAuthoringProtocol.ProposalCreation else CollectionAuthoringProtocol.BrowseEdit
    val proposalRequest: CollectionProposalCreationRequest by lazy {
        require(protocol == CollectionAuthoringProtocol.ProposalCreation)
        proposalCommandJson.decodeFromString(CollectionProposalCreationRequest.serializer(), body)
    }
    val method get() = if (kind == "update_browse") "PUT" else "POST"
    val endpoint get() = when (kind) {
        "create_browse" -> "/api/v1/collections/browse"
        "update_browse" -> "/api/v1/collections/$collection/browse"
        "save_edits" -> "/api/v1/collections/$collection/edits"
        COLLECTION_PROPOSAL_COMMAND -> "/api/v1/collections/live:create-from-proposal"
        else -> error("Unsupported collection command")
    }
    fun validate() {
        authoringUuid(operation); collection?.let(::authoringUuid)
        if (protocol == CollectionAuthoringProtocol.ProposalCreation) {
            require(collection == null && body.toByteArray(Charsets.UTF_8).size <= COLLECTION_PROPOSAL_MAX_BYTES)
            HomeJsonBounds.check(body, maxArray = 100_000)
            proposalRequest.also { require(it.request_id == operation); it.validate() }
            return
        }
        require((kind == "create_browse") == (collection == null))
        require(kind in setOf("create_browse", "update_browse", "save_edits"))
        require(body.toByteArray(Charsets.UTF_8).size <= 1024 * 1024)
        HomeJsonBounds.check(body, maxString = 32768, maxArray = 100_000)
        val request = collectionAuthoringJson.parseToJsonElement(body).jsonObject
        require(request.getValue("schema_version").jsonPrimitive.int == 1)
        require(request.getValue("operation_id").jsonPrimitive.content == operation)
        val title = request["title"]?.takeUnless { it == JsonNull }?.jsonPrimitive?.content
        if (kind != "save_edits") require(title != null)
        title?.let { require(collectionTitleError(it) == null) }
    }
    val payloadHash: String get() {
        require(protocol == CollectionAuthoringProtocol.BrowseEdit)
        validate()
        val request = collectionAuthoringJson.parseToJsonElement(body)
        val tuple = if (kind == "create_browse") JsonArray(listOf(JsonPrimitive(kind), request))
        else JsonArray(listOf(JsonPrimitive(if (kind == "save_edits") "collection_edits_v1" else kind), JsonPrimitive(collection), request))
        return collectionCanonicalHash(tuple)
    }
    fun validateReceipt(receipt: CollectionAuthoringReceipt) {
        require(protocol == CollectionAuthoringProtocol.BrowseEdit)
        validate(); require(receipt.schema_version == 1 && receipt.operation_id == operation && receipt.payload_hash == payloadHash)
        authoringUuid(receipt.collection_id); authoringHash(receipt.definition_hash); authoringHash(receipt.membership_hash)
        require(collection == null || receipt.collection_id == collection)
        require(receipt.result_revision >= 0 && receipt.member_count in 0..100_000)
        val request = collectionAuthoringJson.parseToJsonElement(body).jsonObject
        when (kind) {
            "create_browse" -> require(receipt.base_revision == null && receipt.outcomes.isEmpty())
            "update_browse" -> require(receipt.base_revision == request.getValue("expected_revision").jsonPrimitive.long && receipt.outcomes.isEmpty())
            "save_edits" -> {
                val expected = request.getValue("expected").jsonObject.getValue("definition_revision").jsonPrimitive.long
                require(receipt.base_revision == expected)
                val edits = request.getValue("edits").jsonArray
                require(receipt.outcomes.size == edits.size && receipt.outcomes.map { it.edit_index } == edits.indices.toList())
            }
        }
        require(receipt.base_revision == null || receipt.result_revision >= receipt.base_revision)
    }
}

/** Mirrors server ferrex-lab-v1 canonical JSON hashing. Arrays retain their semantic order. */
internal fun collectionCanonicalHash(value: JsonElement): String {
    fun sorted(v: JsonElement): JsonElement = when (v) {
        is JsonObject -> JsonObject(v.entries.sortedBy { it.key }.associate { it.key to sorted(it.value) })
        is JsonArray -> JsonArray(v.map(::sorted))
        else -> v
    }
    val digest = MessageDigest.getInstance("SHA-256")
    digest.update("ferrex-lab-v1\u0000".toByteArray(Charsets.UTF_8))
    digest.update(sorted(value).toString().toByteArray(Charsets.UTF_8))
    return "v1:" + digest.digest().joinToString("") { "%02x".format(it) }
}

/** Captures a complete admitted query, never an unsent filter draft or visible card prefix. */
internal data class CollectionBrowseCapture(val binding: CollectionAuthoringBinding, val order: ResolvedLibraryQueryIndex) {
    init {
        require(order.binding == binding.index && order.library.id in binding.index.route.permittedLibraries)
        require(order.library.kind in setOf(LibraryKind.Movies, LibraryKind.Series))
        require(order.counts.matched == order.items.size && order.items.size <= 100_000)
        require(order.items.map { it.media_id }.distinct().size == order.items.size)
        require(order.items.all { it.library_id == order.library.id && it.media_id.kind == mediaType.routeValue })
        require(order.stamp.account_id == binding.scope.account && order.stamp.server_id == binding.scope.server &&
            order.stamp.policy_revision == binding.index.policy && order.stamp.corpus_revision == binding.index.corpus)
    }
    val mediaType get() = if (order.library.kind == LibraryKind.Movies) BrowseMediaType.Movie else BrowseMediaType.Series
    val input: JsonObject get() = buildJsonObject {
        put("kind", "library_controls"); put("library_id", order.library.id)
        put("filters", collectionAuthoringJson.encodeToJsonElement(order.query.requestFilters(mediaType)))
    }
    fun validate(preview: CollectionBrowsePreview) {
        require(preview.schema_version == 1 && preview.complete)
        require(preview.observation.authority == binding.observationAuthority)
        require(preview.normalized_query == order.query.normalizedQuery(order.library.id, mediaType))
        require(preview.observation.query_hash == collectionCanonicalHash(preview.normalized_query))
        require(preview.observation.member_count == order.items.size)
        require(preview.observation.ordered_membership_hash == collectionCanonicalHash(
            collectionAuthoringJson.encodeToJsonElement(order.items.map { it.media_id })))
        require(preview.sample == order.items.take(24).map { it.media_id })
    }
}

internal fun collectionBrowseCommand(
    title: String, input: JsonObject, preview: CollectionBrowsePreview,
    collectionId: String? = null, revision: Long? = null,
    operationId: String = UUID.randomUUID().toString(),
): CollectionAuthoringCommand {
    require(collectionTitleError(title) == null)
    require((collectionId == null) == (revision == null)); revision?.let { require(it >= 0) }
    val request = buildJsonObject {
        put("schema_version", 1); put("operation_id", operationId); put("title", title.trim())
        collectionId?.let { put("expected_revision", requireNotNull(revision)) }
        put("input", input); put("expected_observation", collectionAuthoringJson.encodeToJsonElement(preview.observation))
    }
    return CollectionAuthoringCommand(if (collectionId == null) "create_browse" else "update_browse", operationId, collectionId, request.toString()).also { it.validate() }
}

/** View sort/filter/layout belongs outside this edit plan and cannot generate a Save. */
internal data class CollectionEditPlan(
    val snapshot: CollectionEditableSnapshot,
    val title: String = snapshot.state.title,
    val removedKeys: Set<String> = emptySet(),
    val additions: List<CollectionStagedAddition> = emptyList(),
    val orderKeys: List<String> = snapshot.items.map { it.item_key },
) {
    fun command(capabilities: CollectionAuthoringCapabilities, operationId: String = UUID.randomUUID().toString()): CollectionAuthoringCommand {
        val state = snapshot.state
        val kind = state.definition.getValue("kind").jsonPrimitive.content
        require(kind == "manual" || kind == "live")
        require(capabilities.schema_version == 1 && capabilities.atomic_edit_v1)
        require(collectionTitleError(title) == null)
        val existing = snapshot.items.map { it.item_key }.toSet()
        require(existing.containsAll(removedKeys))
        require(additions.all { it.clientKey !in existing } && additions.map { it.clientKey }.distinct().size == additions.size)
        val survivingMedia = snapshot.items.filterNot { it.item_key in removedKeys }.mapNotNull { it.media_id }.toSet()
        require(additions.map { it.mediaId }.distinct().size == additions.size && additions.none { it.mediaId in survivingMedia })
        val survivors = existing - removedKeys
        require(orderKeys.toSet() == survivors + additions.map { it.clientKey } && orderKeys.distinct().size == orderKeys.size)
        val edits = removedKeys.sorted().map { key -> buildJsonObject { put("kind", "remove"); put("item_key", key) } } +
            additions.map { added -> buildJsonObject { put("kind", "add"); put("client_key", added.clientKey)
                put("media_id", collectionAuthoringJson.encodeToJsonElement(added.mediaId)); put("title_override", JsonNull) } }
        require(edits.size <= capabilities.max_batch_edits.coerceAtMost(512))
        val live = if (kind == "live") collectionAuthoringJson.decodeFromJsonElement<CollectionLiveVersion>(state.definition.getValue("version")) else null
        if (live != null) require(capabilities.live_order_v1 && capabilities.live_order_intent_v1 && live == snapshot.observation.live_version)
        val keys = JsonArray(orderKeys.map { key -> buildJsonObject {
            put("kind", if (key in existing) "existing" else "added"); put(if (key in existing) "item_key" else "client_key", key)
        } })
        val body = buildJsonObject {
            put("schema_version", 1); put("operation_id", operationId)
            putJsonObject("expected") { put("kind", kind); put("definition_revision", state.definition_revision)
                live?.let { put("version", collectionAuthoringJson.encodeToJsonElement(it)) } }
            put("expected_observation", collectionAuthoringJson.encodeToJsonElement(snapshot.observation))
            put("title", title.trim().takeIf { it != state.title }?.let(::JsonPrimitive) ?: JsonNull)
            put("duplicate_policy", JsonNull); put("edits", JsonArray(edits))
            put("order", if (live == null) keys else JsonNull)
            if (live != null) putJsonObject("live_order_intent") { put("kind", "survivors_then_append_v1"); put("keys", keys) }
        }
        return CollectionAuthoringCommand("save_edits", operationId, state.collection_id, body.toString()).also { it.validate() }
    }
}
internal data class CollectionStagedAddition(val clientKey: String, val mediaId: CollectionMediaId)
