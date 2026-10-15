package com.ferrex.android.core.home

import kotlinx.serialization.*
import kotlinx.serialization.json.*
import kotlinx.serialization.descriptors.SerialDescriptor
import kotlinx.serialization.encoding.Decoder
import kotlinx.serialization.encoding.Encoder
import java.util.UUID

@Serializable internal data class HomeChannelsCapability(val version: Long, val read_version: Long,
    val layout_version: Long, val summary_window_limit: Int) {
    val supported get() = version == 1L && read_version == 2L && layout_version == 2L && summary_window_limit == 20
}

/** A deliberate complete replacement is distinct from preserving unavailable saved references. */
@Serializable(with = HomeChannelsChangeSerializer::class)
internal sealed interface HomeChannelsChange {
    @Serializable data class Keep(val kind: String = "keep") : HomeChannelsChange
    @Serializable data class Set(val channel_ids: List<String>, val kind: String = "set") : HomeChannelsChange
    @Serializable data class Remove(val kind: String = "remove") : HomeChannelsChange
    fun validate() = when (this) {
        is Keep -> require(kind == "keep")
        is Set -> { require(kind == "set"); homeChannelIds(channel_ids) }
        is Remove -> require(kind == "remove")
    }
}
internal object HomeChannelsChangeSerializer : JsonContentPolymorphicSerializer<HomeChannelsChange>(HomeChannelsChange::class) {
    override fun selectDeserializer(element: JsonElement): DeserializationStrategy<HomeChannelsChange> =
        when (element.jsonObject["kind"]?.jsonPrimitive?.content) {
            "keep" -> HomeChannelsChange.Keep.serializer()
            "set" -> HomeChannelsChange.Set.serializer()
            "remove" -> HomeChannelsChange.Remove.serializer()
            else -> throw SerializationException("Unsupported Home Channels change")
        }
}
internal fun homeChannelIds(ids: List<String>) {
    require(ids.distinct().size == ids.size)
    ids.forEach { homeUuid(it); require(UUID.fromString(it) != UUID(0, 0)) }
}

@Serializable internal data class HomeChannelsConfigV1(val version: Long, val channel_ids: List<String>) {
    fun validate() { require(version == 1L); homeChannelIds(channel_ids) }
}
/** Opaque saved references, never permission to resolve channel labels, artwork or playback. */
@Serializable(with = HomeChannelsConfigStateSerializer::class)
internal sealed interface HomeChannelsConfigState {
    data object NotConfigured : HomeChannelsConfigState
    data class Configured(val config: HomeChannelsConfigV1) : HomeChannelsConfigState
    data object Unsupported : HomeChannelsConfigState
}
internal object HomeChannelsConfigStateSerializer : KSerializer<HomeChannelsConfigState> {
    override val descriptor: SerialDescriptor = JsonElement.serializer().descriptor
    override fun deserialize(decoder: Decoder): HomeChannelsConfigState {
        val raw = (decoder as JsonDecoder).decodeJsonElement()
        return runCatching {
            val value = raw.jsonObject
            require(value.getValue("state").jsonPrimitive.isString)
            when (value.getValue("state").jsonPrimitive.content) {
                "not_configured" -> {
                    require(value.keys == setOf("state")); HomeChannelsConfigState.NotConfigured
                }
                "configured" -> {
                    require(value.keys == setOf("state", "config"))
                    val config = homeStrictJson.decodeFromJsonElement<HomeChannelsConfigV1>(value.getValue("config"))
                    config.validate(); HomeChannelsConfigState.Configured(config)
                }
                else -> HomeChannelsConfigState.Unsupported
            }
        }.getOrDefault(HomeChannelsConfigState.Unsupported)
    }
    override fun serialize(encoder: Encoder, value: HomeChannelsConfigState) {
        val body = buildJsonObject {
            when (value) {
                HomeChannelsConfigState.NotConfigured -> put("state", "not_configured")
                is HomeChannelsConfigState.Configured -> {
                    put("state", "configured"); put("config", homeStrictJson.encodeToJsonElement(value.config))
                }
                HomeChannelsConfigState.Unsupported -> put("state", "unsupported")
            }
        }
        (encoder as JsonEncoder).encodeJsonElement(body)
    }
}
internal val HomeResponse.channelsManagement: HomeChannelsConfigState? get() {
    if (!channelsSupported) return null
    val row = rows.singleOrNull { it.row_key == "channels" }
    return when (val projection = channels_config_v1) {
        HomeChannelsConfigState.NotConfigured -> projection.takeIf { row == null }
        is HomeChannelsConfigState.Configured -> projection.takeIf {
            row != null && runCatching { projection.config.validate() }.isSuccess &&
                (row.source as? HomeSource.Channels)?.channel_ids?.let { authorized ->
                    projection.config.channel_ids.filter(authorized::contains) == authorized
                } == true
        }
        else -> null
    }
}
internal fun HomeChannelsConfigState.copyForDraft(): HomeChannelsConfigState = when (this) {
    is HomeChannelsConfigState.Configured -> copy(config = config.copy(channel_ids = config.channel_ids.toList()))
    else -> this
}

/** Separate from v1 so old pending bodies and their hashes remain byte-identical. */
@Serializable internal data class HomeLayoutRequestV2(val schema_version: Int = 2, val mutation_id: String,
    val expected_revision: Long, val expected_catalog_revision: String, val rows: List<HomePreference>,
    val suggestion_action: HomeSuggestionAction? = null, val channels: HomeChannelsChange)

internal val HomeResponse.channelsSupported get() = schema_version == 2 && row_sources?.version == 1L &&
    row_sources.channels?.supported == true
internal val HomeCommand.schemaVersion: Int get() = homeStrictJson.parseToJsonElement(body).jsonObject
    .getValue("schema_version").jsonPrimitive.int

internal fun HomeCommand.layoutDraft(staleBase: Boolean): HomeLayoutDraft =
    if (schemaVersion == 2) homeStrictJson.decodeFromString<HomeLayoutRequestV2>(body).let {
        HomeLayoutDraft(operation, it.rows, it.expected_revision, it.expected_catalog_revision,
            it.suggestion_action, staleBase, it.channels)
    } else homeStrictJson.decodeFromString<HomeLayoutRequest>(body).let {
        HomeLayoutDraft(operation, it.rows, it.expected_revision, it.expected_catalog_revision, it.suggestion_action, staleBase)
    }
