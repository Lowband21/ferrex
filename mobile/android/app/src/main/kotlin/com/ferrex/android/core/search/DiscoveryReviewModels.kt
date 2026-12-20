@file:OptIn(kotlinx.serialization.ExperimentalSerializationApi::class)

package com.ferrex.android.core.search

import com.ferrex.android.core.contentaccess.ContentAccessSnapshot
import kotlinx.serialization.SerialName
import kotlinx.serialization.Serializable
import kotlinx.serialization.KSerializer
import kotlinx.serialization.SerializationException
import kotlinx.serialization.descriptors.SerialDescriptor
import kotlinx.serialization.encoding.Decoder
import kotlinx.serialization.encoding.Encoder
import kotlinx.serialization.json.*
import java.util.UUID

/** A server-owned proposal handle. Local review decisions never establish authority. */
@Serializable
data class DiscoveryAuthority(
    @SerialName("owner_id") val ownerId: String,
    @SerialName("server_id") val serverId: String,
    @SerialName("policy_revision") val policyRevision: Long,
    @SerialName("corpus_revision") val corpusRevision: Long,
) {
    fun matches(grant: ContentAccessSnapshot) = ownerId == grant.accountId && serverId == grant.serverId &&
        policyRevision == grant.policyRevision && corpusRevision == grant.corpusRevision
}

@Serializable
@JsonClassDiscriminator("kind")
sealed interface DiscoveryRefinementTarget {
    @Serializable @SerialName("results") data object Results : DiscoveryRefinementTarget
    @Serializable @SerialName("title") data class Title(@SerialName("media_id") val mediaId: SearchMediaId) : DiscoveryRefinementTarget
    @Serializable @SerialName("quality") data class Quality(@SerialName("media_id") val mediaId: SearchMediaId, val quality: String) : DiscoveryRefinementTarget
}

@Serializable
@JsonClassDiscriminator("kind")
sealed interface DiscoveryRefinementScope {
    @Serializable @SerialName("remaining") data object Remaining : DiscoveryRefinementScope
    @Serializable @SerialName("selection") data class Selection(@SerialName("media_ids") val mediaIds: List<SearchMediaId>) : DiscoveryRefinementScope
}

@Serializable
data class DiscoverySteering(val target: DiscoveryRefinementTarget, val instruction: String)

@Serializable
data class DiscoveryRefinementRequest(
    @SerialName("request_id") val requestId: String,
    @SerialName("base_proposal_id") val baseProposalId: String,
    @SerialName("base_revision") val baseRevision: String,
    @SerialName("reviewed_media_ids") val reviewedMediaIds: List<SearchMediaId>,
    @SerialName("continue_evaluation") val continueEvaluation: Boolean = false,
    val scope: DiscoveryRefinementScope,
    val steering: DiscoverySteering,
    @SerialName("keep_media_ids") val keepMediaIds: List<SearchMediaId> = emptyList(),
    @SerialName("exclude_media_ids") val excludeMediaIds: List<SearchMediaId> = emptyList(),
)

/** Executable rule is typed and retained verbatim in meaning; no request-envelope editor. */
@Serializable
data class DiscoveryRule(
    val version: Int,
    @SerialName("original_filters") val originalFilters: DiscoveryHardFilters? = null,
    val pipeline: DiscoveryPipelineOptions,
    val prompt: String,
    @SerialName("library_ids") val libraryIds: List<String>,
    val filters: DiscoveryHardFilters,
    @SerialName("reference_media_ids") val referenceMediaIds: List<SearchMediaId>,
    @SerialName("target_count") val targetCount: Int,
    @SerialName("use_watch_history") val useWatchHistory: Boolean,
    val language: String? = null,
    val steering: List<DiscoverySteering> = emptyList(),
)

@Serializable(with = DiscoveryOperationSerializer::class)
data class DiscoveryOperation(
    @SerialName("request_id") val requestId: String,
    val authority: DiscoveryAuthority,
    val record: DiscoveryRunRecord,
    @SerialName("proposal_revision") val proposalRevision: String? = null,
    val rule: DiscoveryRule,
    val refinement: DiscoveryRefinementRequest? = null,
    val canonicalAuthority: JsonObject = DiscoveryCommandJson.encodeToJsonElement(authority).jsonObject,
    val canonicalRule: JsonObject = DiscoveryCommandJson.encodeToJsonElement(rule).jsonObject,
    // Status only for this read. Never part of a saved proposal or rule.
    val activeStage: String? = null,
) {
    val interpretation: String? get() = (record.proposal?.queryPlan?.get("assumptions") as? JsonArray)
        ?.filterIsInstance<JsonObject>()?.firstOrNull { (it["id"] as? JsonPrimitive)?.contentOrNull == "summary" }
        ?.let { (it["interpretation"] as? JsonPrimitive)?.contentOrNull }?.take(1024)
}

/** Preserve the complete server objects, including which optional fields were actually present. */
object DiscoveryOperationSerializer : KSerializer<DiscoveryOperation> {
    override val descriptor: SerialDescriptor = JsonElement.serializer().descriptor
    override fun deserialize(decoder: Decoder): DiscoveryOperation {
        val input = decoder as? JsonDecoder ?: throw SerializationException("Discovery requires JSON")
        val objectValue = input.decodeJsonElement().jsonObject
        val authority = objectValue.getValue("authority").jsonObject
        val rule = objectValue.getValue("rule").jsonObject
        val id = objectValue.getValue("request_id").jsonPrimitive.content
        val record = input.json.decodeFromJsonElement<DiscoveryRunRecord>(objectValue.getValue("record"))
        val snapshot = (objectValue["progress"] as? JsonObject)?.get("snapshot") as? JsonObject
        // Ignore unknown or mismatched progress without hiding an authoritative result.
        val active = snapshot?.takeIf { record.status in setOf("queued", "running") && record.runId != null &&
            (it["schema_version"] as? JsonPrimitive)?.intOrNull == 1 &&
            (it["request_id"] as? JsonPrimitive)?.contentOrNull == id &&
            (it["run_id"] as? JsonPrimitive)?.contentOrNull == record.runId }
            ?.let { it["stages"] as? JsonArray }?.filterIsInstance<JsonObject>()
            ?.lastOrNull { !(it["active"] as? JsonArray).isNullOrEmpty() }
            ?.let { (it["stage"] as? JsonPrimitive)?.contentOrNull }
        return DiscoveryOperation(id,
            input.json.decodeFromJsonElement(authority), record,
            objectValue["proposal_revision"]?.jsonPrimitive?.contentOrNull,
            input.json.decodeFromJsonElement(rule),
            objectValue["refinement"]?.takeUnless { it == JsonNull }?.let { input.json.decodeFromJsonElement(it) }, authority, rule, active)
    }
    override fun serialize(encoder: Encoder, value: DiscoveryOperation) {
        val output = encoder as? JsonEncoder ?: throw SerializationException("Discovery requires JSON")
        output.encodeJsonElement(buildJsonObject {
            put("request_id", value.requestId); put("authority", value.canonicalAuthority)
            put("record", output.json.encodeToJsonElement(value.record))
            put("proposal_revision", value.proposalRevision?.let(::JsonPrimitive) ?: JsonNull)
            put("rule", value.canonicalRule)
            value.refinement?.let { put("refinement", output.json.encodeToJsonElement(it)) }
        })
    }
}

/** Read-only review input for the existing collection actor's proposal protocol. */
@Serializable
data class ReviewedDiscoveryForSave(
    val authority: DiscoveryAuthority,
    val proposalId: String,
    val proposalRevision: String,
    val evidenceRevision: String? = null,
    val reviewedMediaIds: List<SearchMediaId>,
    val rule: DiscoveryRule,
    val excludedMediaIds: List<SearchMediaId>,
    val pinnedMediaIds: List<SearchMediaId> = emptyList(),
    val canonicalAuthority: JsonObject = DiscoveryCommandJson.encodeToJsonElement(authority).jsonObject,
    val canonicalRule: JsonObject = DiscoveryCommandJson.encodeToJsonElement(rule).jsonObject,
)

internal fun discoveryUuid(value: String): Boolean = runCatching {
    UUID.fromString(value).let { it != UUID(0, 0) && it.toString().equals(value, ignoreCase = true) }
}.getOrDefault(false)

internal fun SearchMediaId.isDiscoveryWork() = type in setOf(SearchMediaType.Movie, SearchMediaType.Series) && discoveryUuid(id)

/** All operation/proposal links must agree before any reviewed order can be executable. */
internal fun DiscoveryOperation.admissionError(grant: ContentAccessSnapshot, expectedRequest: String): String? {
    if (!authority.matches(grant) || requestId != expectedRequest || !discoveryUuid(requestId)) return "Library access or request changed."
    if (runCatching { DiscoveryCommandJson.decodeFromJsonElement<DiscoveryAuthority>(canonicalAuthority) != authority ||
        DiscoveryCommandJson.decodeFromJsonElement<DiscoveryRule>(canonicalRule) != rule }.getOrDefault(true)) return "Discovery returned an unsupported executable rule."
    if (!discoveryUuid(authority.ownerId) || !discoveryUuid(authority.serverId) || rule.version != 1) return "This review uses an unsupported contract."
    if (!discoveryUuid(record.proposalId.orEmpty()) || !discoveryUuid(record.runId.orEmpty())) return "Discovery returned an incomplete operation."
    val p = record.proposal ?: return if (record.status == "succeeded") "Discovery finished without a proposal." else null
    if (p.id != record.proposalId || p.runId != record.runId || p.ownerId != authority.ownerId || p.serverId != authority.serverId ||
        p.policyRevision != authority.policyRevision || p.corpusRevision != authority.corpusRevision || p.request?.requestId != requestId ||
        proposalRevision.isNullOrBlank() || proposalRevision.length > 128) return "Discovery returned a mismatched proposal."
    if (p.choices.map { it.mediaId }.distinct().size != p.choices.size || p.choices.any { choice ->
        val card = choice.card
        !choice.mediaId.isDiscoveryWork() || card == null || card.mediaId != choice.mediaId || card.libraryId !in grant.permittedLibraryIds
    }) return "Discovery returned unavailable or invalid titles."
    if (rule.libraryIds.any { it !in grant.permittedLibraryIds }) return "These libraries are no longer available."
    return null
}

