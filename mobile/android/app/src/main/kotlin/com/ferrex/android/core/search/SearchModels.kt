package com.ferrex.android.core.search

import kotlinx.serialization.KSerializer
import kotlinx.serialization.SerialName
import kotlinx.serialization.Serializable
import kotlinx.serialization.Transient
import kotlinx.serialization.SerializationException
import kotlinx.serialization.descriptors.SerialDescriptor
import kotlinx.serialization.descriptors.buildClassSerialDescriptor
import kotlinx.serialization.encoding.Decoder
import kotlinx.serialization.encoding.Encoder
import kotlinx.serialization.json.JsonDecoder
import kotlinx.serialization.json.JsonElement
import kotlinx.serialization.json.JsonEncoder
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.JsonPrimitive
import kotlinx.serialization.json.buildJsonObject
import kotlinx.serialization.json.intOrNull
import kotlinx.serialization.json.jsonObject
import kotlinx.serialization.json.put

@Serializable
data class SearchMediaQuery(
    val filters: SearchMediaFilters = SearchMediaFilters(),
    val sort: SearchSortCriteria = SearchSortCriteria(),
    val search: SearchQuery,
    val pagination: SearchPagination,
    @SerialName("user_context") val userContext: String? = null,
)

@Serializable
data class SearchMediaFilters(
    @SerialName("media_type") val mediaType: String? = null,
    @SerialName("watch_status") val watchStatus: JsonElement? = null,
    val genres: List<String> = emptyList(),
    @SerialName("year_range") val yearRange: JsonElement? = null,
    @SerialName("rating_range") val ratingRange: JsonElement? = null,
    @SerialName("resolution_range") val resolutionRange: JsonElement? = null,
    @SerialName("library_ids") val libraryIds: List<String> = emptyList(),
    // Result organization is sent at the request root, independently of deliberate hard filters.
    @Transient val groupType: PhoneSearchResultTab? = null,
)

@Serializable
data class SearchSortCriteria(
    val primary: String = "title",
    val order: String = "ascending",
    val secondary: String? = null,
)

@Serializable
data class SearchQuery(
    val text: String,
    val fields: List<String> = listOf("all"),
    val fuzzy: Boolean = true,
)

@Serializable
data class SearchPagination(
    val offset: Int = 0,
    val limit: Int = SearchLimits.DEFAULT,
)

@Serializable
data class SearchMediaWithStatus(
    val id: SearchMediaId,
    @SerialName("watch_status") val watchStatus: JsonElement? = null,
)

@Serializable(with = SearchMediaIdSerializer::class)
data class SearchMediaId(
    val type: SearchMediaType,
    val id: String,
)

enum class SearchMediaType(
    val jsonVariant: String,
    val routeSegment: String,
) {
    Movie("Movie", "movie"),
    Series("Series", "series"),
    Season("Season", "season"),
    Episode("Episode", "episode"),
    ;

    companion object {
        fun fromJsonVariant(value: String): SearchMediaType? = entries.firstOrNull {
            it.jsonVariant.equals(value, ignoreCase = true) || it.routeSegment.equals(value, ignoreCase = true)
        }

        fun fromRouteSegment(value: String?): SearchMediaType? = entries.firstOrNull {
            it.routeSegment.equals(value, ignoreCase = true) || it.jsonVariant.equals(value, ignoreCase = true)
        }
    }
}

object SearchLimits {
    const val DEFAULT = 50
    const val MAX = 100

    fun normalize(limit: Int): Int = when {
        limit <= 0 -> DEFAULT
        limit > MAX -> MAX
        else -> limit
    }
}

object SearchMediaIdSerializer : KSerializer<SearchMediaId> {
    override val descriptor: SerialDescriptor = buildClassSerialDescriptor("SearchMediaId")

    override fun deserialize(decoder: Decoder): SearchMediaId {
        val jsonDecoder = decoder as? JsonDecoder
            ?: throw SerializationException("SearchMediaId requires JSON decoding")
        return parse(jsonDecoder.decodeJsonElement())
            ?: throw SerializationException("MediaID must be an enum object with Movie, Series, Season, or Episode")
    }

    override fun serialize(encoder: Encoder, value: SearchMediaId) {
        val jsonEncoder = encoder as? JsonEncoder
            ?: throw SerializationException("SearchMediaId requires JSON encoding")
        jsonEncoder.encodeJsonElement(
            buildJsonObject {
                put(value.type.jsonVariant, value.id)
            },
        )
    }

    private fun parse(element: JsonElement): SearchMediaId? {
        val obj = element as? JsonObject ?: return null
        parseInternallyTagged(obj)?.let { return it }
        obj.entries.forEach { (variant, value) ->
            val type = SearchMediaType.fromJsonVariant(variant) ?: return@forEach
            val id = value.uuidStringOrNull() ?: return@forEach
            return SearchMediaId(type, id)
        }
        return null
    }

    private fun parseInternallyTagged(obj: JsonObject): SearchMediaId? {
        val typeName = obj["type"]?.uuidStringOrNull()
            ?: obj["media_type"]?.uuidStringOrNull()
            ?: obj["variant"]?.uuidStringOrNull()
            ?: return null
        val type = SearchMediaType.fromJsonVariant(typeName) ?: return null
        val id = obj["id"]?.uuidStringOrNull()
            ?: obj["uuid"]?.uuidStringOrNull()
            ?: obj["media_id"]?.uuidStringOrNull()
            ?: return null
        return SearchMediaId(type, id)
    }

    private fun JsonElement.uuidStringOrNull(): String? {
        (this as? JsonPrimitive)?.let { primitive ->
            return primitive.content.trim().takeIf { it.isNotEmpty() }
        }
        val obj = runCatching { jsonObject }.getOrNull() ?: return null
        return obj["id"]?.uuidStringOrNull()
            ?: obj["uuid"]?.uuidStringOrNull()
            ?: obj["value"]?.uuidStringOrNull()
            ?: obj["0"]?.uuidStringOrNull()
    }
}

@Serializable
data class GlobalSearchRequest(
    val text: String,
    val fuzzy: Boolean = true,
    val fields: List<String> = listOf("title", "cast", "crew"),
    val filters: SearchMediaFilters = SearchMediaFilters(),
    @SerialName("page_size") val pageSize: Int = SearchLimits.DEFAULT,
    val cursor: String? = null,
    @SerialName("group_type") val groupType: String? = null,
)

@Serializable
data class GlobalSearchResponse(
    val groups: List<GlobalSearchGroup>,
    @SerialName("total_groups") val totalGroups: Int,
    @SerialName("next_cursor") val nextCursor: String? = null,
    @SerialName("policy_revision") val policyRevision: Long,
    @SerialName("group_type") val groupType: String? = null,
)

@Serializable
data class GlobalSearchGroup(
    val id: String,
    val card: GlobalSearchCard,
    @SerialName("primary_match") val primaryMatch: GlobalSearchMatch? = null,
    val episodes: List<GlobalSearchEpisode> = emptyList(),
    @SerialName("total_matching_episodes") val totalMatchingEpisodes: Int = episodes.size,
)

@Serializable
data class GlobalSearchEpisode(val card: GlobalSearchCard, val matched: GlobalSearchMatch)

@Serializable
data class GlobalSearchMatch(val tier: String, val field: String, val label: String)

@Serializable
data class GlobalSearchCard(
    val id: String,
    @SerialName("media_id") val mediaId: SearchMediaId,
    @SerialName("library_id") val libraryId: String,
    val title: String,
    val subtitle: String? = null,
    val year: Int? = null,
    @SerialName("poster_iid") val posterIid: String? = null,
    @SerialName("poster_path") val posterPath: String? = null,
)

@Serializable
data class DiscoveryRequest(
    @SerialName("request_id") val requestId: String = java.util.UUID.randomUUID().toString(),
    val prompt: String,
    val pipeline: DiscoveryPipelineOptions,
    @SerialName("library_ids") val libraryIds: List<String> = emptyList(),
    val filters: DiscoveryHardFilters = DiscoveryHardFilters(),
    @SerialName("reference_media_ids") val referenceMediaIds: List<SearchMediaId> = emptyList(),
    @SerialName("pinned_media_ids") val pinnedMediaIds: List<SearchMediaId> = emptyList(),
    @SerialName("target_count") val targetCount: Int = 8,
    @SerialName("use_watch_history") val useWatchHistory: Boolean = false,
    val language: String? = null,
)
@Serializable
enum class DiscoveryPipelineProfile {
    @SerialName("super") Super,
    @SerialName("luna") Hosted,
}
@Serializable
data class DiscoveryPipelineOptions(
    @SerialName("planner_profile") val plannerProfile: DiscoveryPipelineProfile = DiscoveryPipelineProfile.Hosted,
    @SerialName("selector_profile") val selectorProfile: DiscoveryPipelineProfile = DiscoveryPipelineProfile.Hosted,
    @SerialName("classifier_enabled") val classifierEnabled: Boolean = true,
    @SerialName("max_evaluated_candidates") val maxEvaluatedCandidates: Int = 4096,
)
@Serializable
data class DiscoveryHardFilters(
    @SerialName("media_kinds") val mediaKinds: List<String> = emptyList(),
    @SerialName("genres_any") val genresAny: List<String> = emptyList(),
    @SerialName("genres_all") val genresAll: List<String> = emptyList(),
    @SerialName("min_year") val minYear: Int? = null,
    @SerialName("max_year") val maxYear: Int? = null,
    @SerialName("max_runtime_minutes") val maxRuntimeMinutes: Int? = null,
    @SerialName("exclude_media_ids") val excludeMediaIds: List<SearchMediaId> = emptyList(),
    @SerialName("available_only") val availableOnly: Boolean = true,
)
@Serializable
data class DiscoveryStartResponse(@SerialName("proposal_id") val proposalId: String, @SerialName("run_id") val runId: String)
@Serializable
data class DiscoveryRunRecord(
    val status: String, val proposal: DiscoveryProposal? = null, val error: String? = null,
    @SerialName("proposal_id") val proposalId: String? = null,
    @SerialName("run_id") val runId: String? = null,
)
@Serializable
data class DiscoveryEligibility(
    val version: Long,
    val filters: DiscoveryHardFilters,
    @SerialName("recognized_clauses") val recognizedClauses: List<String> = emptyList(),
)
@Serializable
data class DiscoveryProposal(
    val choices: List<DiscoveryChoice>,
    val coverage: DiscoveryCoverage,
    val notices: List<String> = emptyList(),
    @SerialName("selection_contract_version") val selectionContractVersion: Long? = null,
    val eligibility: DiscoveryEligibility? = null,
    @SerialName("query_plan") val queryPlan: JsonObject? = null,
    val evaluation: JsonObject? = null,
    val id: String? = null,
    @SerialName("run_id") val runId: String? = null,
    @SerialName("owner_id") val ownerId: String? = null,
    @SerialName("server_id") val serverId: String? = null,
    @SerialName("policy_revision") val policyRevision: Long? = null,
    @SerialName("corpus_revision") val corpusRevision: Long? = null,
    val request: DiscoveryRequest? = null,
) {
    val supportsCurrentExplanation: Boolean get() = selectionContractVersion == 5L &&
        (queryPlan?.get("version") as? JsonPrimitive)?.intOrNull in listOf(3, 4) &&
        (evaluation == null || (evaluation["version"] as? JsonPrimitive)?.intOrNull == 2)
}
@Serializable
data class DiscoveryChoice(@SerialName("media_id") val mediaId: SearchMediaId, val title: String, val card: GlobalSearchCard? = null, val facts: List<String>, val interpretation: String,
    @SerialName("selection_rationale") val selectionRationale: DiscoverySelectionRationale? = null)
@Serializable
data class DiscoverySelectionRationale(
    val version: Int,
    val text: String,
    val caveat: String? = null,
    val basis: List<String> = emptyList(),
) {
    fun displayText(): String? {
        if (version !in listOf(1, 2) || text.isBlank() || text.codePointCount(0, text.length) > 640 ||
            caveat?.let { it.codePointCount(0, it.length) > 640 || it.any(Character::isISOControl) } == true) return null
        return buildList {
            add("Model interpretation: $text")
            if ("model_knowledge" in basis) add("Includes model knowledge")
            caveat?.takeIf { it.isNotBlank() }?.let { add("Caveat: $it") }
        }.joinToString("\n")
    }
}
@Serializable
data class DiscoveryCoverage(@SerialName("scanned_works") val scannedWorks: Long, @SerialName("candidate_works") val candidateWorks: Int, val complete: Boolean, @SerialName("eligible_works") val eligibleWorks: Long? = null)
