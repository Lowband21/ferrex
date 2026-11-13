package com.ferrex.android.core.home

import com.ferrex.android.core.collections.CollectionMediaId
import com.ferrex.android.core.library.ServerCacheScope
import com.ferrex.android.navigation.RouteRestoreBinding
import kotlinx.serialization.*
import kotlinx.serialization.json.*
import java.util.UUID

internal val homeJson = Json { ignoreUnknownKeys = true; encodeDefaults = true; explicitNulls = false }
internal val homeStrictJson = Json { encodeDefaults = true; explicitNulls = false }
internal fun homeUuid(value: String) { require(UUID.fromString(value).toString() == value) }
internal fun homeBytes(value: String, max: Int) { require(value.toByteArray(Charsets.UTF_8).size <= max) }
internal fun homeKey(value: String) { require(value.matches(Regex("[a-zA-Z0-9_-]{1,128}"))) }

@Serializable internal data class HomeScope(val origin: String, val server: String, val account: String) {
    fun validate() {
        homeBytes(origin, 2048); require(origin == ServerCacheScope.canonicalizeServerUrl(origin))
        homeUuid(server); homeUuid(account)
    }
}
internal data class HomeBinding(val route: RouteRestoreBinding, val policyRevision: Long, val corpusRevision: Long) {
    val scope get() = HomeScope(route.identity.serverUrl, route.identity.serverId, route.identity.accountId)
}
/** [answered] hears each answer's status, so a refusal reaches the connection lifecycle with this credential (D6). */
internal class HomeCredentials(val bearer: String, val answered: (Int) -> Unit = {}, val stillCurrent: () -> Boolean)
@Serializable internal data class HomeServiceVersion(val version: Int,
    @Serializable(with = HomeRowSourcesSerializer::class) val row_sources: HomeRowSources? = null,
    val channel_resume_version: Int? = null)
@Serializable internal data class HomeCapabilities(val schema_version: Int, val server_id: String, val home: HomeServiceVersion? = null)
@Serializable internal data class HomeAuthority(val policy_revision: Long, val corpus_revision: Long)
@Serializable internal data class HomeTaste(val supported: Boolean, val enabled: Boolean)
@Serializable internal enum class HomeCatalogStatus { @SerialName("ready") Ready, @SerialName("unconfigured") Unconfigured }
@Serializable internal enum class HomeRowKind { @SerialName("continue_watching") ContinueWatching, @SerialName("collection") Collection, @SerialName("channels") Channels }
@Serializable internal enum class HomeRowState { @SerialName("ready") Ready, @SerialName("empty") Empty, @SerialName("hidden") Hidden, @SerialName("unavailable") Unavailable }
@Serializable internal enum class HomeEnrollment { @SerialName("pending") Pending, @SerialName("skipped") Skipped, @SerialName("configured") Configured }
@Serializable internal enum class HomeSuggestionAction { @SerialName("save_choices") SaveChoices, @SerialName("skip") Skip }
@Serializable internal enum class HomeMediaType { @SerialName("movie") Movie, @SerialName("series") Series, @SerialName("season") Season, @SerialName("episode") Episode }
@Serializable internal enum class HomeWatchState { @SerialName("unwatched") Unwatched, @SerialName("in_progress") InProgress, @SerialName("completed") Completed }
@Serializable internal enum class HomePlaybackHint { @SerialName("play") Play, @SerialName("resume") Resume, @SerialName("next_episode") NextEpisode }
@Serializable internal data class HomeRatings(val audience: Float? = null, val critic: Float? = null)
@Serializable internal data class HomeWatch(val state: HomeWatchState, val progress: Float? = null, val position_seconds: Double? = null, val duration_seconds: Double? = null, val last_watched_epoch_seconds: Long? = null)
@Serializable internal data class HomePlayback(val target_media_id: String, val target_media_type: HomeMediaType, val hint: HomePlaybackHint)
/** Display projection only: no library ID, navigation payload, or complete-membership claim. */
@Serializable internal data class HomeItem(
    val id: String, val media_id: CollectionMediaId, val media_type: HomeMediaType, val title: String,
    val subtitle: String? = null, val poster_iid: String? = null, val backdrop_iid: String? = null,
    val release_date: String? = null, val release_year: Int? = null, val runtime_minutes: Long? = null,
    val ratings: HomeRatings = HomeRatings(), val watch: HomeWatch? = null,
    val playback: HomePlayback? = null, val reason: String? = null,
)
@Serializable(with = HomeSourceSerializer::class)
internal sealed interface HomeSource {
    @Serializable data class Operational(val kind: String = "operational") : HomeSource
    @Serializable data class Channels(val version: Int, val channel_ids: List<String>, val kind: String = "channels") : HomeSource
    @Serializable data class Catalog(val definition_revision: String, val kind: String = "catalog") : HomeSource
    @Serializable data class Collection(
        val collection_id: String, val definition_revision: Long, val evaluated_at: String,
        val rule_hash: String? = null, val window_limit: Int? = null,
        val membership_fingerprint: String? = null, val kind: String = "collection",
    ) : HomeSource { init { require(definition_revision >= 0) } }
    @Serializable data class Unsupported(val kind: String) : HomeSource
}
internal object HomeSourceSerializer : JsonContentPolymorphicSerializer<HomeSource>(HomeSource::class) {
    override fun selectDeserializer(element: JsonElement): DeserializationStrategy<HomeSource> = when (element.jsonObject["kind"]?.jsonPrimitive?.content) {
        "operational" -> HomeSource.Operational.serializer()
        "channels" -> HomeSource.Channels.serializer()
        "catalog" -> HomeSource.Catalog.serializer()
        "collection" -> HomeSource.Collection.serializer()
        else -> HomeSource.Unsupported.serializer()
    }
}
@Serializable internal data class HomeSuggestions(val version: Long, val enrollment: HomeEnrollment? = null, val recommended_row_keys: List<String> = emptyList())
internal object HomeSuggestionsSerializer : JsonTransformingSerializer<HomeSuggestions>(HomeSuggestions.serializer()) {
    override fun transformDeserialize(element: JsonElement): JsonElement = if (element.jsonObject.getValue("version").jsonPrimitive.long == 1L) element
        else buildJsonObject { put("version", element.jsonObject.getValue("version")) }
}
@Serializable internal data class HomeRowSources(val version: Long, val max_rows: Int = 0, val max_attached_collections: Int = 0,
    val channels: HomeChannelsCapability? = null)
internal object HomeRowSourcesSerializer : JsonTransformingSerializer<HomeRowSources>(HomeRowSources.serializer()) {
    override fun transformDeserialize(element: JsonElement): JsonElement {
        val body = element.jsonObject
        if (body.getValue("version").jsonPrimitive.long != 1L)
            return buildJsonObject { put("version", body.getValue("version")) }
        val raw = body["channels"]
        val capability = runCatching { homeStrictJson.decodeFromJsonElement<HomeChannelsCapability>(raw ?: JsonNull) }.getOrNull()
        // An additive, unknown descriptor must not make the legacy Home projection unreadable.
        return if (capability?.supported == true && homeStrictJson.encodeToJsonElement(capability) == raw) element
            else JsonObject(body - "channels")
    }
}
@Serializable internal data class HomeRow(
    val row_key: String, val kind: HomeRowKind, val title: String, val position: Int,
    val pinned: Boolean, val hidden: Boolean, val state: HomeRowState, val items: List<HomeItem>,
    val can_copy: Boolean, val reason: String? = null, val collection_id: String? = null,
    val definition_revision: String? = null, val evaluated_at: String? = null,
    val unavailable_reason: String? = null, val source: HomeSource? = null,
) { fun preference() = HomePreference(row_key, hidden, pinned, position) }
@Serializable internal data class HomeResponse(
    val schema_version: Int, val server_id: String, val authority: HomeAuthority,
    val catalog_status: HomeCatalogStatus, val catalog_revision: String, val layout_revision: Long,
    val taste: HomeTaste, val rows: List<HomeRow>,
    @Serializable(with = HomeSuggestionsSerializer::class) val suggestions: HomeSuggestions? = null,
    @Serializable(with = HomeRowSourcesSerializer::class) val row_sources: HomeRowSources? = null,
    val channels_config_v1: HomeChannelsConfigState? = null,
    val continue_channel_ids: List<String> = emptyList(),
)
@Serializable internal data class HomePreference(val row_key: String, val hidden: Boolean, val pinned: Boolean, val position: Int)
internal fun homePreferences(rows: List<HomePreference>, sourceAware: Boolean = rows.any { it.row_key == "channels" }) {
    require(rows.size <= if (sourceAware && rows.any { it.row_key == "channels" }) 34 else 33)
    require(sourceAware || rows.none { it.row_key == "channels" })
    require(rows.map { it.row_key }.distinct().size == rows.size)
    require(rows.map { it.position }.sorted() == rows.indices.toList()); rows.forEach { homeKey(it.row_key) }
}
@Serializable internal data class HomeLayoutRequest(val schema_version: Int = 1, val mutation_id: String, val expected_revision: Long, val expected_catalog_revision: String, val rows: List<HomePreference>, val suggestion_action: HomeSuggestionAction? = null)
@Serializable internal data class HomeCopyRequest(val schema_version: Int = 1, val request_id: String, val expected_catalog_revision: String, val title: String)
@Serializable internal data class HomeAttachRequest(val schema_version: Int = 1, val mutation_id: String, val expected_revision: Long, val expected_catalog_revision: String, val collection_id: String, val rows: List<HomePreference>)
@Serializable internal data class HomeDetachRequest(val schema_version: Int = 1, val mutation_id: String, val expected_revision: Long, val expected_catalog_revision: String, val collection_id: String)
@Serializable internal data class HomeReceipt(val mutation_id: String, val revision: Long, val catalog_revision: String)
@Serializable internal data class HomeLayoutResponse(val schema_version: Int, val layout_revision: Long, val catalog_revision: String, val rows: List<HomePreference>, val receipt: HomeReceipt, val replayed: Boolean, val suggestion_enrollment: HomeEnrollment? = null,
    val channels_config_v1: HomeChannelsConfigState? = null)
@Serializable internal enum class HomeCopyOutcome { @SerialName("created") Created, @SerialName("replayed") Replayed, @SerialName("unavailable") Unavailable }
@Serializable internal data class HomeCopyResponse(val schema_version: Int, val request_id: String, val outcome: HomeCopyOutcome, val collection_id: String? = null, val collection_revision: Long? = null)
@Serializable internal data class HomeSourceResponse(val schema_version: Int, val collection_id: String, val source_present: Boolean, val layout: HomeLayoutResponse)
internal sealed interface HomeMutationResult {
    data class Layout(val value: HomeLayoutResponse) : HomeMutationResult
    data class Copy(val value: HomeCopyResponse) : HomeMutationResult
    data class Source(val value: HomeSourceResponse) : HomeMutationResult
}
@Serializable internal enum class HomeCommandKind { Layout, Copy, Attach, Detach }
/** Exact request bytes survive recovery; parsed request types validate, never reserialize a replay. */
@Serializable internal data class HomeCommand(val kind: HomeCommandKind, val operation: String, val endpoint: String, val body: String) {
    val method get() = if (kind == HomeCommandKind.Layout) "PUT" else "POST"
    fun validate() {
        homeUuid(operation); homeBytes(body, 32768); HomeJsonBounds.check(body)
        fun common(version: Int, id: String, catalog: String, sourceAware: Boolean = false) {
            require(version in (if (sourceAware) 1..2 else 1..1) && id == operation); homeBytes(catalog, 256); require(catalog.isNotBlank())
        }
        when (kind) {
            HomeCommandKind.Layout -> {
                require(endpoint == "/api/v1/home/layout")
                if (schemaVersion == 2) homeStrictJson.decodeFromString<HomeLayoutRequestV2>(body).let {
                    common(it.schema_version, it.mutation_id, it.expected_catalog_revision, sourceAware = true)
                    homePreferences(it.rows, sourceAware = true); require(it.expected_revision >= 0); it.channels.validate()
                    if (it.channels is HomeChannelsChange.Set) require(it.rows.any { row -> row.row_key == "channels" })
                    if (it.channels is HomeChannelsChange.Remove) require(it.rows.none { row -> row.row_key == "channels" })
                } else homeStrictJson.decodeFromString<HomeLayoutRequest>(body).let {
                    common(it.schema_version, it.mutation_id, it.expected_catalog_revision)
                    homePreferences(it.rows, sourceAware = false); require(it.expected_revision >= 0)
                }
            }
            HomeCommandKind.Copy -> homeStrictJson.decodeFromString<HomeCopyRequest>(body).let {
                common(it.schema_version, it.request_id, it.expected_catalog_revision); homeBytes(it.title, 1024); require(it.title.isNotBlank())
                require(endpoint.startsWith("/api/v1/home/rows/") && endpoint.endsWith(":copy"))
                homeKey(endpoint.removePrefix("/api/v1/home/rows/").removeSuffix(":copy"))
            }
            HomeCommandKind.Attach -> homeStrictJson.decodeFromString<HomeAttachRequest>(body).let {
                common(it.schema_version, it.mutation_id, it.expected_catalog_revision, sourceAware = true); require(endpoint == "/api/v1/home/rows:attach")
                homeUuid(it.collection_id); homePreferences(it.rows, sourceAware = it.schema_version == 2); require(it.expected_revision >= 0)
                require(it.rows.any { row -> row.row_key == collectionKey(it.collection_id) })
            }
            HomeCommandKind.Detach -> homeStrictJson.decodeFromString<HomeDetachRequest>(body).let {
                common(it.schema_version, it.mutation_id, it.expected_catalog_revision, sourceAware = true); require(endpoint == "/api/v1/home/rows:detach")
                homeUuid(it.collection_id); require(it.expected_revision >= 0)
            }
        }
    }
    companion object {
        fun collectionKey(id: String): String { homeUuid(id); return "collection_" + id.replace("-", "") }
        fun layout(request: HomeLayoutRequest) = HomeCommand(HomeCommandKind.Layout, request.mutation_id, "/api/v1/home/layout", homeStrictJson.encodeToString(request))
        fun layout(request: HomeLayoutRequestV2) = HomeCommand(HomeCommandKind.Layout, request.mutation_id, "/api/v1/home/layout", homeStrictJson.encodeToString(request))
        fun copy(key: String, request: HomeCopyRequest): HomeCommand { homeKey(key); return HomeCommand(HomeCommandKind.Copy, request.request_id, "/api/v1/home/rows/$key:copy", homeStrictJson.encodeToString(request)) }
        fun attach(request: HomeAttachRequest) = HomeCommand(HomeCommandKind.Attach, request.mutation_id, "/api/v1/home/rows:attach", homeStrictJson.encodeToString(request))
        fun detach(request: HomeDetachRequest) = HomeCommand(HomeCommandKind.Detach, request.mutation_id, "/api/v1/home/rows:detach", homeStrictJson.encodeToString(request))
    }
}
