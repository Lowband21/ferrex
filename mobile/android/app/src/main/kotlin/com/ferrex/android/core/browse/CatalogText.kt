package com.ferrex.android.core.browse

import org.json.JSONArray

/** Metadata is bounded and names no server paths. The immutable input stores
 * these labels only. Media3 requests the file when the track is selected. */
internal class CatalogText(
    val id: String,
    val format: String,
    val language: String?,
    val title: String?,
    val preferred: Boolean,
    val forced: Boolean,
    val sdh: Boolean,
    val commentary: Boolean,
) {
    companion object {
        val token = Regex("[a-f0-9]{64}")

        fun decode(bytes: ByteArray): List<CatalogText> {
            require(bytes.size <= 64 * 1024)
            val array = JSONArray(bytes.decodeToString(throwOnInvalidSequence = true))
            require(array.length() <= 24)
            val seen = mutableSetOf<String>()
            return List(array.length()) { index ->
                val track = array.getJSONObject(index)
                val id = track.getString("id")
                require(token.matches(id) && seen.add(id))
                val format = track.getString("format")
                require(format in setOf("srt", "vtt", "ass", "ssa"))
                fun label(field: String, limit: Int): String? {
                    if (track.isNull(field)) return null
                    val value = track.getString(field)
                    require(value.length <= limit && value.none { it.isISOControl() })
                    return value.trim().takeIf { it.isNotEmpty() }
                }
                CatalogText(id, format, label("language", 32), label("title", 120),
                    track.optBoolean("default"), track.optBoolean("forced"),
                    track.optBoolean("hearing_impaired"), track.optBoolean("commentary"))
            }
        }
    }
}
