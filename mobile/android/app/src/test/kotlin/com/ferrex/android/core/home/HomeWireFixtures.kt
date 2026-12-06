package com.ferrex.android.core.home

import kotlinx.serialization.json.JsonElement
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.add
import kotlinx.serialization.json.buildJsonObject
import kotlinx.serialization.json.put
import kotlinx.serialization.json.putJsonArray
import kotlinx.serialization.json.putJsonObject
import okhttp3.mockwebserver.MockResponse
import java.time.Instant

/*
 * Home's read bodies as the tests render them. Production no longer has a Kotlin form of these answers: client-core
 * decodes them (HomeClientCore.kt), so the tests serve these renderings to the production transport.
 */

/** The legacy read and the source-aware read with channel resume cards, as client-core chooses them. */
internal val LEGACY_READ = HomeReadChoice("/api/v1/home?include_hidden=true&limit=20", 1, null, 20)
internal val SOURCE_READ = HomeReadChoice("/api/v1/home?include_hidden=true&limit=20&sources_version=2&channel_resume_version=1", 2, 1, 20)

/** A native-capabilities answer's Home part, as the server renders it. */
internal data class HomeServiceVersion(val version: Int, val row_sources: HomeRowSources? = null, val channel_resume_version: Int? = null)
internal data class HomeCapabilitiesWire(val schema_version: Int, val server_id: String, val home: HomeServiceVersion? = null)

internal fun homeResponse(capabilities: HomeCapabilitiesWire): MockResponse = envelope(buildJsonObject {
    put("schema_version", capabilities.schema_version); put("server_id", capabilities.server_id)
    capabilities.home?.let { home ->
        putJsonObject("home") {
            put("version", home.version)
            home.row_sources?.let { put("row_sources", rowSources(it)) }
            home.channel_resume_version?.let { put("channel_resume_version", it) }
        }
    }
})

internal fun homeResponse(home: HomeResponse): MockResponse = envelope(homeWire(home))

private fun envelope(data: JsonElement) = MockResponse().setBody("{\"status\":\"success\",\"data\":$data}")

/** [home] as the server renders it: options it leaves out are absent. */
internal fun homeWire(home: HomeResponse): JsonObject = buildJsonObject {
    put("schema_version", home.schema_version); put("server_id", home.server_id)
    putJsonObject("authority") { put("policy_revision", home.authority.policy_revision); put("corpus_revision", home.authority.corpus_revision) }
    put("catalog_status", home.catalog_status.name.lowercase()); put("catalog_revision", home.catalog_revision)
    put("layout_revision", home.layout_revision)
    putJsonObject("taste") { put("supported", home.taste.supported); put("enabled", home.taste.enabled) }
    putJsonArray("rows") { home.rows.forEach { add(rowWire(it)) } }
    home.suggestions?.let { suggestions ->
        putJsonObject("suggestions") {
            put("version", suggestions.version)
            suggestions.enrollment?.let { put("enrollment", it.name.lowercase()) }
            if (suggestions.version == 1L) putJsonArray("recommended_row_keys") { suggestions.recommended_row_keys.forEach { add(it) } }
        }
    }
    home.row_sources?.let { put("row_sources", rowSources(it)) }
    home.channels_config_v1?.let { put("channels_config_v1", homeStrictJson.encodeToJsonElement(HomeChannelsConfigStateSerializer, it)) }
    if (home.continue_channel_ids.isNotEmpty()) putJsonArray("continue_channel_ids") { home.continue_channel_ids.forEach { add(it) } }
}

private fun rowSources(sources: HomeRowSources) = buildJsonObject {
    put("version", sources.version); put("max_rows", sources.max_rows); put("max_attached_collections", sources.max_attached_collections)
    if (sources.channels_supported) putJsonObject("channels") {
        put("version", 1); put("read_version", 2); put("layout_version", 2); put("summary_window_limit", 20)
    }
}

private fun snake(name: String) = name.replace(Regex("([a-z])([A-Z])"), "$1_$2").lowercase()

private fun rowWire(row: HomeRow) = buildJsonObject {
    put("row_key", row.row_key); put("kind", snake(row.kind.name)); put("title", row.title)
    row.reason?.let { put("reason", it) }; row.collection_id?.let { put("collection_id", it) }
    row.definition_revision?.let { put("definition_revision", it) }
    put("position", row.position); put("pinned", row.pinned); put("hidden", row.hidden); put("state", snake(row.state.name))
    putJsonArray("items") { row.items.forEach { add(itemWire(it)) } }
    row.evaluated_at_ms?.let { put("evaluated_at", Instant.ofEpochMilli(it).toString()) }
    put("can_copy", row.can_copy)
    row.unavailable_reason?.let { put("unavailable_reason", it) }
    when (val source = row.source) {
        null -> {}
        HomeSource.Operational -> putJsonObject("source") { put("kind", "operational") }
        is HomeSource.Channels -> putJsonObject("source") {
            put("kind", "channels"); put("version", source.version); putJsonArray("channel_ids") { source.channel_ids.forEach { add(it) } }
        }
        is HomeSource.Catalog -> putJsonObject("source") { put("kind", "catalog"); put("definition_revision", source.definition_revision) }
        is HomeSource.Collection -> putJsonObject("source") {
            put("kind", "collection"); put("collection_id", source.collection_id); put("definition_revision", source.definition_revision)
            put("evaluated_at", Instant.ofEpochMilli(source.evaluated_at_ms).toString())
            source.rule_hash?.let { put("rule_hash", it) }; source.window_limit?.let { put("window_limit", it) }
            source.membership_fingerprint?.let { put("membership_fingerprint", it) }
        }
        HomeSource.Unsupported -> putJsonObject("source") { put("kind", "zz_future") }
    }
}

private fun itemWire(item: HomeItem) = buildJsonObject {
    put("id", item.id)
    putJsonObject("media_id") { put(item.media_id.kind.replaceFirstChar { it.uppercase() }, item.media_id.id) }
    put("media_type", snake(item.media_type.name)); put("title", item.title)
    item.subtitle?.let { put("subtitle", it) }; item.poster_iid?.let { put("poster_iid", it) }
    item.backdrop_iid?.let { put("backdrop_iid", it) }; item.release_date?.let { put("release_date", it) }
    item.release_year?.let { put("release_year", it) }; item.runtime_minutes?.let { put("runtime_minutes", it) }
    if (item.ratings.audience != null || item.ratings.critic != null) putJsonObject("ratings") {
        item.ratings.audience?.let { put("audience", it) }; item.ratings.critic?.let { put("critic", it) }
    }
    item.watch?.let { watch ->
        putJsonObject("watch") {
            put("state", snake(watch.state.name)); watch.progress?.let { put("progress", it) }
            watch.position_seconds?.let { put("position_seconds", it) }; watch.duration_seconds?.let { put("duration_seconds", it) }
            watch.last_watched_epoch_seconds?.let { put("last_watched_epoch_seconds", it) }
        }
    }
    item.playback?.let { playback ->
        putJsonObject("playback") {
            put("target_media_id", playback.target_media_id); put("target_media_type", snake(playback.target_media_type.name))
            put("hint", snake(playback.hint.name))
        }
    }
    item.reason?.let { put("reason", it) }
}
