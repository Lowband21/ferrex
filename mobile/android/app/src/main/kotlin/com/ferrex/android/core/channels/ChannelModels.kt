package com.ferrex.android.core.channels

import com.ferrex.android.core.collections.CollectionMediaId
import kotlinx.serialization.*
import kotlinx.serialization.descriptors.buildClassSerialDescriptor
import kotlinx.serialization.encoding.*
import kotlinx.serialization.json.*
import java.util.UUID

internal val channelJson = Json { classDiscriminator = "kind"; ignoreUnknownKeys = true; encodeDefaults = true; explicitNulls = false }
internal val channelRequestJson = Json { classDiscriminator = "kind"; encodeDefaults = true; explicitNulls = false }
internal fun channelUuid(value: String) { require(UUID.fromString(value).toString() == value && value != "00000000-0000-0000-0000-000000000000") }

internal const val CHANNEL_HOME_SUMMARIES_MAX = 20
@Serializable internal enum class ChannelPresetV1 { @SerialName("following") Following, @SerialName("favorite_reruns") FavoriteReruns }
@Serializable internal data class ChannelPresetSourceDefaultsV1(val progress_policy: ProgressPolicy, val independent_start: IndependentStart? = null,
    val caught_up: CaughtUp, val collection_processing: CollectionProcessing)
@Serializable internal data class ChannelPresetDescriptorV1(val preset: ChannelPresetV1, val source_order: SourceOrder,
    val turn_length: TurnLength, val source_defaults: ChannelPresetSourceDefaultsV1)
/** Descriptors are facts only; reading them never creates/enrolls a preset. */
@Serializable internal data class StandardDesktopChannelsCapabilityV1(val version: Int, val presets: List<ChannelPresetDescriptorV1>,
    val home_summaries_version: Int? = null, val independent_selection_version: Int? = null, val recent_activity_version: Int? = null)
@Serializable internal data class HomeChannelSummariesRequestV1(val version: Int = 1, val channel_ids: List<String>)
@Serializable internal enum class HomeChannelKindV1 { @SerialName("finite") Finite, @SerialName("personal") Personal }
@Serializable internal sealed class HomeChannelServerStateV1 {
    @Serializable @SerialName("finite") data class Finite(val value: FiniteSessionStatus) : HomeChannelServerStateV1()
    @Serializable @SerialName("personal") data class Personal(val value: PersonalSessionStatus) : HomeChannelServerStateV1()
}
internal object HomeChannelServerStateSerializer : JsonTransformingSerializer<HomeChannelServerStateV1>(HomeChannelServerStateV1.serializer()) {
    override fun transformDeserialize(element: JsonElement): JsonElement {
        val node = element.jsonObject; require(node.size == 1)
        val (kind, value) = node.entries.single(); require(kind in setOf("finite", "personal"))
        return buildJsonObject { put("kind", kind); put("value", value) }
    }
    override fun transformSerialize(element: JsonElement): JsonElement = element.jsonObject.let { node ->
        buildJsonObject { put(node.getValue("kind").jsonPrimitive.content, node.getValue("value")) }
    }
}
@Serializable internal data class ChannelSummaryItemV1(val media_id: CollectionMediaId, val canonical_media_key: CanonicalMediaKey? = null,
    val title: String, val occurrence_id: String? = null, val turn_id: String? = null, val source_id: String? = null)
/** No ticket, viewing binding, Prepared, permit, position or native-playing claim. */
@Serializable internal data class HomeChannelSummaryV1(val channel_id: String, val kind: HomeChannelKindV1, val title: String,
    val definition_revision: Long, val session_id: String, val session_revision: Long,
    @Serializable(with = HomeChannelServerStateSerializer::class) val server_state: HomeChannelServerStateV1,
    val follow_role: String? = null, val source_count: Int, val future_empty: Boolean,
    val current: ChannelSummaryItemV1? = null, val next_preview: ChannelSummaryItemV1? = null,
    val preview_revision: String? = null, val preview_stale: Boolean)
@Serializable internal data class HomeChannelSummariesV1(val version: Int, val mode: ChannelMode, val cards: List<HomeChannelSummaryV1>,
    val unavailable_channel_ids: List<String>)

@Serializable internal data class ChannelCapabilities(
    val schema_version: Int, val max_entries: Int, val clock_policy: String,
    val repeat: List<String>, val proposal_authoring: Boolean,
    val multiple_active_devices: Boolean, val takeover_supported: Boolean,
    @Serializable(with = CollectionCapabilitySerializer::class) val collection_source: CollectionChannelCapability? = null,
    @Serializable(with = PersonalCapabilitySerializer::class) val personal_channels: PersonalChannelCapability? = null,
    val item_navigation_version: Int? = null, val retained_resume_version: Int? = null,
) {
    val finiteSupported get() = schema_version == 1 && clock_policy == "selected_channel_only_v1" && max_entries in 1..50
    val collectionSupported get() = finiteSupported && collection_source?.let { it.version == 1 && it.complete_source && it.adoption == "inactive_start_ack_v1" } == true
    val personalSupported get() = finiteSupported && personal_channels?.let {
        it.version == 1 && it.definition_schema_version == 2 && it.session_schema_version == 2 &&
            it.progress_policies.containsAll(listOf(ProgressPolicy.Ordinary, ProgressPolicy.Independent)) &&
            it.independent_start.containsAll(listOf(IndependentStart.FromOrdinary, IndependentStart.Beginning)) &&
            it.max_sources in 1..50 && it.max_turn_items in 1..50 && it.max_forecast_items in 1..50
    } == true
    fun negotiation() = ChannelNegotiation(personalSupported, collectionSupported)
}
@Serializable internal data class CollectionChannelCapability(
    val version: Int, val complete_source: Boolean = false, val max_logical_members: Int = 0,
    val max_expanded_members: Int = 0, val max_libraries: Int = 0, val resolution_timeout_seconds: Int = 0,
    val adoption: String = "",
)
@Serializable internal data class PersonalChannelCapability(
    val version: Int, val definition_schema_version: Int = 0, val session_schema_version: Int = 0,
    val source_orders: List<SourceOrder> = emptyList(), val turn_lengths: List<String> = emptyList(),
    val collection_processing: List<CollectionProcessing> = emptyList(), val progress_policies: List<ProgressPolicy> = emptyList(),
    val independent_start: List<IndependentStart> = emptyList(), val caught_up: List<CaughtUp> = emptyList(),
    val follow: Boolean = false, val identified_ordinary_viewings: Boolean = false,
    val manual_watch_commands: Boolean = false, val bulk_watch_commands: Boolean = false, val undo: Boolean = false,
    val max_sources: Int = 0, val max_turn_items: Int = 0, val max_forecast_items: Int = 0, val refresh_after_ms: Long = 30_000,
)
internal object CollectionCapabilitySerializer : JsonTransformingSerializer<CollectionChannelCapability>(CollectionChannelCapability.serializer()) {
    override fun transformDeserialize(element: JsonElement) = if (element.jsonObject["version"]?.jsonPrimitive?.intOrNull == 1) element
        else buildJsonObject { put("version", element.jsonObject.getValue("version")) }
}
internal object PersonalCapabilitySerializer : JsonTransformingSerializer<PersonalChannelCapability>(PersonalChannelCapability.serializer()) {
    override fun transformDeserialize(element: JsonElement) = if (element.jsonObject["version"]?.jsonPrimitive?.intOrNull == 1) element
        else buildJsonObject { put("version", element.jsonObject.getValue("version")) }
}
internal data class ChannelNegotiation(val personal: Boolean, val collection: Boolean) {
    val query: String get() = listOfNotNull("personal_channels_version=1".takeIf { personal }, "collection_source_version=1".takeIf { collection }).joinToString("&")
}
@Serializable internal enum class ProgressPolicy { @SerialName("ordinary") Ordinary, @SerialName("independent") Independent }
@Serializable internal enum class SourceOrder { @SerialName("ordered") Ordered, @SerialName("shuffled_rounds") ShuffledRounds }
@Serializable internal enum class CollectionProcessing { @SerialName("after_episode") AfterEpisode, @SerialName("after_turn") AfterTurn, @SerialName("after_series") AfterSeries }
@Serializable internal enum class IndependentStart { @SerialName("from_ordinary") FromOrdinary, @SerialName("beginning") Beginning }
@Serializable internal enum class CaughtUp { @SerialName("wait") Wait, @SerialName("repeat") Repeat }
@Serializable internal sealed class TurnLength {
    @Serializable @SerialName("one_item") data object OneItem : TurnLength()
    @Serializable @SerialName("episode_count") data class EpisodeCount(val episodes: Int) : TurnLength()
    @Serializable @SerialName("approximate_time") data class ApproximateTime(val target_ms: Long) : TurnLength()
    val wireKind get() = when (this) { OneItem -> "one_item"; is EpisodeCount -> "episode_count"; is ApproximateTime -> "approximate_time" }
}
@Serializable internal sealed class PersonalSource {
    @Serializable @SerialName("collection") data class Collection(val collection_id: String) : PersonalSource()
    @Serializable @SerialName("series") data class Series(val media_id: CollectionMediaId) : PersonalSource()
}
@Serializable internal data class ChannelSourceEntry(
    val source_id: String, val source: PersonalSource, val collection_processing: CollectionProcessing,
    val progress_policy: ProgressPolicy, val independent_start: IndependentStart? = null, val caught_up: CaughtUp,
)
@Serializable internal data class PersonalChannelDraft(val title: String, val source_order: SourceOrder, val turn_length: TurnLength, val sources: List<ChannelSourceEntry>)
@Serializable internal data class PersonalPreviewRequest(val channel_id: String? = null, val expected_definition_revision: Long? = null, val draft: PersonalChannelDraft)
@Serializable internal data class CanonicalSeriesKey(val provider: String, val series_id: Long)
@Serializable internal sealed class CanonicalMediaKey {
    @Serializable @SerialName("movie") data class Movie(val provider: String, val movie_id: Long) : CanonicalMediaKey()
    @Serializable @SerialName("episode") data class Episode(val provider: String, val series_id: Long, val season_number: Int, val episode_number: Int) : CanonicalMediaKey()
    fun validate() = when (this) {
        is Movie -> require(provider == "tmdb" && movie_id > 0)
        is Episode -> require(provider == "tmdb" && series_id > 0 && season_number in 0..65535 && episode_number in 0..65535)
    }
}
@Serializable internal data class CollectionSourceEvidence(
    val version: Int, val server_id: String, val owner_id: String, val collection_id: String,
    val definition_revision: Long, val kind: String, val rule_hash: String? = null, val published_revision: Long? = null,
    val policy_revision: Long, val corpus_revision: Long, val libraries: List<String>, val logical_count: Int,
    val logical_hash: String, val expanded_count: Int, val expansion_hash: String, val programming_hash: String,
    val expansion_version: Int, val complete: Boolean, val evaluated_at: Long,
)
@Serializable internal data class SourceEvidence(
    val source_id: String, val source_revision: Long, val programming_hash: String, val policy_revision: Long,
    val corpus_revision: Long, val collection_evidence: CollectionSourceEvidence? = null,
    val canonical_series_key: CanonicalSeriesKey? = null, val complete: Boolean, val evaluated_at: Long,
)
@Serializable internal enum class SourceReadiness { @SerialName("ready") Ready, @SerialName("waiting") Waiting, @SerialName("unavailable") Unavailable, @SerialName("needs_starting_point") NeedsStartingPoint }
@Serializable internal data class SourceNotice(val source_id: String, val state: SourceReadiness, val code: String, val message: String)
@Serializable internal enum class InitializationDisposition { @SerialName("requires_choice") RequiresChoice, @SerialName("initialize") Initialize, @SerialName("retain_existing") RetainExisting }
@Serializable internal data class CursorInitialization(
    val source_id: String, val canonical_series_key: CanonicalSeriesKey? = null, val canonical_media_key: CanonicalMediaKey? = null,
    val disposition: InitializationDisposition, val selected_start: IndependentStart? = null, val cursor_id: String? = null, val cursor_revision: Long? = null,
)
@Serializable internal data class PersonalChannelPreview(
    val schema_version: Int, val preview_id: String, val expires_at: Long, val content_hash: String,
    val channel_id: String? = null, val expected_definition_revision: Long? = null, val draft: PersonalChannelDraft,
    val source_evidence: List<SourceEvidence>, val initialization: List<CursorInitialization>, val forecast: ChannelForecast,
    val warnings: List<SourceNotice>,
)
@Serializable internal data class ChannelBookmark(val title: String, val position_ms: Long)
@Serializable internal data class ChannelAccess(
    val visibility: String,
    val is_owner: Boolean,
    val channel_progress: com.ferrex.android.core.collections.ChannelProgress? = null,
    val shared_bookmark: ChannelBookmark? = null,
)
@Serializable internal data class PersonalChannelDefinition(
    val id: String, val schema_version: Int, val revision: Long, val title: String, val archived: Boolean,
    val source_order: SourceOrder, val turn_length: TurnLength, val sources: List<ChannelSourceEntry>, val follow_role: String? = null,
    val access: ChannelAccess? = null,
)
/** Local immutable selection. Canonical identity comes from the authorized loaded Series, not a title. */
@Serializable internal data class ChannelFollowTarget(val mediaId: CollectionMediaId, val canonicalSeriesKey: CanonicalSeriesKey) {
    fun validate() {
        require(mediaId.kind == "series"); channelUuid(mediaId.id)
        require(canonicalSeriesKey.provider == "tmdb" && canonicalSeriesKey.series_id > 0)
    }
}
@Serializable internal data class FollowChannelRequest(val command_id: String, val media_id: CollectionMediaId)
@Serializable internal data class FollowChannelResponse(val channel: PersonalChannelDefinition, val source_id: String,
    val canonical_series_key: CanonicalSeriesKey, val already_member: Boolean)
@Serializable internal data class FollowingMember(val canonical_series_key: CanonicalSeriesKey, val channel_id: String, val source_id: String)
@Serializable internal data class FollowingResponse(val members: List<FollowingMember>)
internal fun validFollowResponse(response: FollowChannelResponse, target: ChannelFollowTarget): Boolean = runCatching {
    target.validate(); channelUuid(response.source_id)
    require(response.canonical_series_key == target.canonicalSeriesKey)
    require(validDefinition(ChannelDocument.Personal(response.channel)) && !response.channel.archived && response.channel.follow_role == "normal_personal")
    val source = response.channel.sources.single { it.source_id == response.source_id }
    require(source.progress_policy == ProgressPolicy.Ordinary && source.source is PersonalSource.Series)
    channelUuid(source.source.media_id.id)
    // already_member may retain an authorized alias and the user's existing settings/source identity.
}.isSuccess
internal fun validFollowingResponse(response: FollowingResponse): Boolean = runCatching {
    require(response.members.size <= 50 && response.members.map { it.channel_id }.distinct().size <= 1)
    require(response.members.map { it.source_id }.distinct().size == response.members.size)
    response.members.forEach {
        channelUuid(it.channel_id); channelUuid(it.source_id)
        require(it.canonical_series_key.provider == "tmdb" && it.canonical_series_key.series_id > 0)
    }
    // Distinct ordinary source IDs may deliberately refer to the same canonical series.
}.isSuccess
@Serializable internal sealed class FiniteSource {
    @Serializable @SerialName("manual") data class Manual(val media_ids: List<CollectionMediaId>) : FiniteSource()
    // Keep the entire rule, including any fields the channel editor cannot change.
    @Serializable @SerialName("filter") data class Filter(val rule: JsonObject) : FiniteSource()
    @Serializable @SerialName("proposal") data class Proposal(val proposal_id: String) : FiniteSource()
    @Serializable @SerialName("collection") data class Collection(val collection_id: String) : FiniteSource()
}
@Serializable internal data class FiniteChannelPolicy(val max_entries: Int = 50, val repeat: String = "stop")
@Serializable internal data class FinitePreviewRequest(val title: String, val library_id: String, val additional_library_ids: List<String> = emptyList(), val source: FiniteSource, val policy: FiniteChannelPolicy = FiniteChannelPolicy())
@Serializable internal data class CollectionPreviewRequest(val title: String, val collection_id: String, val policy: FiniteChannelPolicy = FiniteChannelPolicy())
@Serializable internal data class FiniteEntry(
    val occurrence_id: String, val media_id: CollectionMediaId, val title: String, val duration_ms: Long? = null,
    val resume_position_ms: Long, val source_media_id: CollectionMediaId, val locked: Boolean = false,
)
@Serializable internal data class FiniteChannelPreview(
    val preview_id: String, val schema_version: Int, val expires_at: Long, val content_hash: String,
    val request: FinitePreviewRequest, val entries: List<FiniteEntry>, val warnings: List<String>,
    val authoring_provenance: JsonElement? = null, val collection_source: CollectionSourceEvidence? = null,
)
@Serializable internal data class FiniteChannelDefinition(val id: String, val schema_version: Int, val revision: Long, val preview: FiniteChannelPreview, val archived: Boolean, val collection_source_state: String? = null, val access: ChannelAccess? = null)
@Serializable internal sealed class ChannelDocument {
    @Serializable @SerialName("finite") data class Finite(val definition: FiniteChannelDefinition) : ChannelDocument()
    @Serializable @SerialName("personal") data class Personal(val definition: PersonalChannelDefinition) : ChannelDocument()
    val access get() = when (this) { is Finite -> definition.access; is Personal -> definition.access }
    val id get() = when (this) { is Finite -> definition.id; is Personal -> definition.id }
    val revision get() = when (this) { is Finite -> definition.revision; is Personal -> definition.revision }
    val title get() = when (this) { is Finite -> definition.preview.request.title; is Personal -> definition.title }
}
@Serializable internal data class FinitePlaybackTicket(
    val directive_id: String, val channel_id: String, val session_id: String, val occurrence_id: String,
    val server_generation: Long, val lease_epoch: Long? = null, val media_id: CollectionMediaId, val resume_position_ms: Long,
) {
    fun validate() {
        listOf(directive_id, channel_id, session_id, occurrence_id).forEach(::channelUuid)
        require(server_generation >= 0 && resume_position_ms >= 0 && (lease_epoch == null || lease_epoch >= 0))
        require(media_id.kind in setOf("movie", "episode"))
    }
}
@Serializable internal data class ChannelViewingBinding(
    val version: Int, val turn_id: String, val source_id: String, val viewing_id: String,
    val canonical_media_key: CanonicalMediaKey, val progress_policy: ProgressPolicy,
    val cursor_id: String? = null, val cursor_cycle: Long? = null,
) {
    fun validate() {
        require(version == 1); listOf(turn_id, source_id, viewing_id).forEach(::channelUuid); canonical_media_key.validate()
        if (progress_policy == ProgressPolicy.Independent) { channelUuid(requireNotNull(cursor_id)); require(requireNotNull(cursor_cycle) >= 0) }
        else require(cursor_id == null && cursor_cycle == null)
    }
}
/** Required wrapper. Only its wire encoding flattens the finite fields, matching Rust serde. */
@Serializable(with = PersonalTicketSerializer::class)
internal data class PersonalPlaybackTicket(val ticket: FinitePlaybackTicket, val viewing_binding: ChannelViewingBinding) {
    fun validate() { ticket.validate(); viewing_binding.validate() }
}
internal object PersonalTicketSerializer : KSerializer<PersonalPlaybackTicket> {
    override val descriptor = buildClassSerialDescriptor("PersonalPlaybackTicket")
    override fun serialize(encoder: Encoder, value: PersonalPlaybackTicket) {
        val jsonEncoder = encoder as JsonEncoder
        jsonEncoder.encodeJsonElement(JsonObject(jsonEncoder.json.encodeToJsonElement(value.ticket).jsonObject +
            ("viewing_binding" to jsonEncoder.json.encodeToJsonElement(value.viewing_binding))))
    }
    override fun deserialize(decoder: Decoder): PersonalPlaybackTicket {
        val jsonDecoder = decoder as JsonDecoder; val obj = jsonDecoder.decodeJsonElement().jsonObject
        val binding = obj["viewing_binding"] ?: throw SerializationException("Personal ticket requires viewing_binding")
        return PersonalPlaybackTicket(jsonDecoder.json.decodeFromJsonElement(JsonObject(obj - "viewing_binding")),
            jsonDecoder.json.decodeFromJsonElement(binding)).also { it.validate() }
    }
}
@Serializable internal data class FiniteObservation(val ticket: FinitePlaybackTicket, val local_engine_generation: Long, val event_sequence: Long, val position_ms: Long, val duration_ms: Long? = null)
@Serializable internal data class PersonalObservation(val ticket: PersonalPlaybackTicket, val local_engine_generation: Long, val event_sequence: Long, val position_ms: Long, val duration_ms: Long? = null)
@Serializable internal data class ChannelLineup(val id: String, val definition_revision: Long, val content_hash: String, val entries: List<FiniteEntry>)
@Serializable internal enum class FiniteSessionStatus { @SerialName("paused") Paused, @SerialName("playing") Playing, @SerialName("exhausted") Exhausted, @SerialName("needs_attention") NeedsAttention }
@Serializable internal data class FiniteChannelSession(
    val id: String, val channel_id: String, val revision: Long, val lineup: ChannelLineup, val cursor: Int,
    val has_started: Boolean = false, val position_ms: Long, val duration_ms: Long? = null,
    val status: FiniteSessionStatus, val ticket: FinitePlaybackTicket? = null, val last_engine_generation: Long? = null, val last_event_sequence: Long? = null,
)
@Serializable internal data class ChannelItemNotice(val code: String, val message: String)
@Serializable internal data class CommittedTurnItem(
    val occurrence_id: String, val viewing_id: String, val media_id: CollectionMediaId, val canonical_media_key: CanonicalMediaKey,
    val canonical_series_key: CanonicalSeriesKey? = null, val title: String, val duration_ms: Long? = null,
    val initial_position_ms: Long, val progress_policy: ProgressPolicy, val cursor_id: String? = null, val cursor_cycle: Long? = null, val notice: ChannelItemNotice? = null,
)
@Serializable internal data class CommittedTurn(
    val turn_id: String, val source_id: String, val round_id_at_commit: String, val definition_revision: Long,
    val source_revision: Long, val committed_at: Long, val progress_policy: ProgressPolicy, val turn_length: TurnLength,
    val collection_processing: CollectionProcessing, val caught_up: CaughtUp, val content_hash: String, val items: List<CommittedTurnItem>,
)
@Serializable internal data class ForecastItem(val media_id: CollectionMediaId, val canonical_media_key: CanonicalMediaKey, val title: String, val duration_ms: Long? = null, val resume_position_ms: Long)
@Serializable internal data class ForecastTurn(val preview_turn_key: String, val source_id: String, val progress_policy: ProgressPolicy, val items: List<ForecastItem>, val partial: Boolean)
@Serializable internal data class ChannelForecast(
    val forecast_revision: String, val definition_revision: Long, val scheduler_revision: Long, val watch_revision: Long,
    val policy_revision: Long, val corpus_revision: Long, val evaluated_at: Long, val refresh_after_ms: Long,
    val stale: Boolean, val turns: List<ForecastTurn>, val notices: List<SourceNotice>, val has_more: Boolean,
)
@Serializable internal data class ChannelRound(val round_id: String, val number: Long, val source_ids: List<String>, val next_index: Int, val visited_source_ids: List<String>)
@Serializable internal data class PersonalSourceState(val source_id: String, val traversal_revision: Long, val state: SourceReadiness, val suspended_turn_id: String? = null)
@Serializable internal enum class PersonalSessionStatus { @SerialName("paused") Paused, @SerialName("playing") Playing, @SerialName("waiting") Waiting, @SerialName("needs_attention") NeedsAttention }
@Serializable internal data class PersonalChannelSession(
    val id: String, val channel_id: String, val schema_version: Int, val revision: Long, val definition_revision: Long,
    val scheduler_revision: Long, val status: PersonalSessionStatus, val round: ChannelRound, val current_turn: CommittedTurn? = null,
    val item_index: Int, val position_ms: Long, val duration_ms: Long? = null, val ticket: PersonalPlaybackTicket? = null,
    val source_states: List<PersonalSourceState>, val future: ChannelForecast,
    val previous_item: CommittedTurnItem? = null, val next_item: CommittedTurnItem? = null,
    val item_replay: Boolean = false,
)
@Serializable internal sealed class ChannelSessionDocument {
    @Serializable @SerialName("finite") data class Finite(val session: FiniteChannelSession) : ChannelSessionDocument()
    @Serializable @SerialName("personal") data class Personal(val session: PersonalChannelSession) : ChannelSessionDocument()
    val channelId get() = when (this) { is Finite -> session.channel_id; is Personal -> session.channel_id }
    val revision get() = when (this) { is Finite -> session.revision; is Personal -> session.revision }
}
@Serializable internal data class ChannelMode(val revision: Long, val active_channel_id: String? = null, val device_id: String? = null, val generation: Long)
@Serializable internal data class ChannelModeResponse(val mode: ChannelMode, val sessions: List<ChannelSessionDocument>)
@Serializable internal sealed class ChannelDirective {
    @Serializable @SerialName("finite") data class Finite(val ticket: FinitePlaybackTicket) : ChannelDirective()
    @Serializable @SerialName("personal") data class Personal(val ticket: PersonalPlaybackTicket) : ChannelDirective()
    val identity get() = when (this) { is Finite -> ticket.directive_id; is Personal -> ticket.ticket.directive_id }
    val channelId get() = when (this) { is Finite -> ticket.channel_id; is Personal -> ticket.ticket.channel_id }
}
@Serializable internal data class ChannelCommandReceipt(val command_id: String, val mode_revision: Long, val session_revision: Long? = null, val replayed: Boolean, val directive_current: Boolean)
@Serializable internal data class ChannelCommandResponse(val mode: ChannelMode, val session: ChannelSessionDocument? = null, val directive: ChannelDirective? = null, val receipt: ChannelCommandReceipt? = null)
@Serializable internal data class ChannelSaveRequest(val preview_id: String, val command_id: String)
@Serializable internal data class ChannelUpdateRequest(val preview_id: String, val command_id: String, val expected_revision: Long)
@Serializable internal data class ChannelArchiveRequest(val expected_revision: Long, val archived: Boolean)
@Serializable internal data class ChannelArchiveReceipt(val channel_id: String, val revision: Long, val archived: Boolean)
