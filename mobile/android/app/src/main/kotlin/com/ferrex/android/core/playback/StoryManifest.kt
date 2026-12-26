package com.ferrex.android.core.playback

import kotlinx.serialization.SerialName
import kotlinx.serialization.Serializable
import kotlinx.serialization.encodeToString
import kotlinx.serialization.json.Json
import kotlinx.serialization.json.JsonArray
import kotlinx.serialization.json.JsonElement
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.decodeFromJsonElement
import kotlinx.serialization.json.encodeToJsonElement
import java.io.InputStream

internal const val STORY_DOCUMENT_BYTES = 256 * 1024
internal const val STORY_EDIT_LIMIT_MS = 12 * 60 * 60 * 1_000L
private val portableJson = Json { classDiscriminator = "kind"; encodeDefaults = true }

internal fun validEditName(value: String) = value.isNotBlank() && value.encodeToByteArray().size <= 120 &&
    value.none { it.isISOControl() }

@Serializable
internal sealed class StoryWork {
    @Serializable @SerialName("movie")
    data class Movie(@SerialName("tmdb_id") val id: Long) : StoryWork()
    @Serializable @SerialName("episode")
    data class Episode(
        @SerialName("series_tmdb_id") val series: Long, val season: Int, val episode: Int,
    ) : StoryWork()
    @Serializable @SerialName("unknown")
    data object Unknown : StoryWork()

    fun valid() = when (this) {
        is Movie -> id > 0
        is Episode -> series > 0 && season in 0..65535 && episode in 0..65535
        Unknown -> true
    }
}

@Serializable
internal data class StoryEdition(
    val work: StoryWork, val sha256: String, @SerialName("duration_ms") val duration: Long,
) {
    fun valid() = work.valid() && duration in 500..604_800_000 && sha256.length == 64 &&
        sha256.all { it in '0'..'9' || it in 'a'..'f' }
}

@Serializable
internal data class StoryScene(
    val source: Int, @SerialName("start_ms") val start: Long, @SerialName("end_ms") val end: Long,
) {
    val length get() = end - start
}

@Serializable
internal data class StoryLink(val trigger: Int, val requires: List<Int> = emptyList(), val replay: List<Int>)

@Serializable
internal data class StoryInstructions(
    val scenes: List<StoryScene>, val order: List<Int> = emptyList(), val links: List<StoryLink> = emptyList(),
)

/** These are the only portable fields. Neither a server-local binding,
 * edit name, progress nor subtitle text can be serialized into the file. */
@Serializable
internal class StoryManifest(val version: Int, val editions: List<StoryEdition>, val instructions: StoryInstructions) {
    fun duration(): Long {
        require(version == 1 && editions.size in 1..64 && editions.all { it.valid() })
        val (scenes, order, links) = instructions
        require(scenes.size in 1..512 && order.size <= 512 && links.size <= 128)
        require(order.isNotEmpty() || links.isNotEmpty())
        val used = mutableSetOf<Int>()
        for (scene in scenes) {
            require(scene.source in editions.indices && scene.start >= 0 && scene.end > scene.start &&
                scene.end <= editions[scene.source].duration && scene.length >= 500)
            used.add(scene.source)
        }
        require(used.size == editions.size)
        fun length(indices: List<Int>): Long = indices.sumOf {
            require(it in scenes.indices)
            scenes[it].length
        }
        for (link in links) {
            require(link.trigger in scenes.indices && link.requires.size <= 64 &&
                link.requires.all { it in scenes.indices && it != link.trigger } && link.replay.size in 1..12 &&
                link.trigger !in link.replay && length(link.replay) <= 90_000)
        }
        return length(order).also { require(it <= STORY_EDIT_LIMIT_MS) }
    }

    val comparable get() = editions.size == 1 && editions[0].work != StoryWork.Unknown &&
        instructions.scenes.size <= 256

    fun portable(): ByteArray {
        duration()
        return portableJson.encodeToString(this).encodeToByteArray().also { require(it.size <= STORY_DOCUMENT_BYTES) }
    }

    companion object {
        /** Read at most one byte past the cap, even for an unseekable provider
         * with no size metadata. The caller owns the stream. */
        fun read(input: InputStream): StoryManifest {
            val bytes = ByteArray(STORY_DOCUMENT_BYTES + 1)
            var size = 0
            while (size < bytes.size) {
                val n = input.read(bytes, size, bytes.size - size)
                if (n < 0) break
                require(n > 0)
                size += n
            }
            require(size in 1..STORY_DOCUMENT_BYTES)
            return decode(bytes.copyOf(size))
        }

        fun decode(bytes: ByteArray): StoryManifest {
            require(bytes.size in 1..STORY_DOCUMENT_BYTES)
            val text = bytes.decodeToString(throwOnInvalidSequence = true)
            val fields = countFields(text)
            val tree = portableJson.parseToJsonElement(text)
            // Any duplicate key collapsed by the JSON reader changes this count.
            require(fields == tree.fields())
            val result = portableJson.decodeFromJsonElement<StoryManifest>(tree)
            result.portable()
            // Numeric strings must not be coerced into IDs, indices or times.
            require(tree.sameShape(portableJson.encodeToJsonElement(result)))
            return result
        }
    }
}

// Reject deep input before constructing a JSON tree. The schema has at most
// six nested objects/arrays. Only separators outside strings count as keys.
private fun countFields(text: String): Int {
    var inside = false
    var escape = false
    var fields = 0
    var depth = 0
    for (ch in text) {
        if (inside) {
            if (escape) escape = false
            else if (ch == '\\') escape = true
            else if (ch == '"') inside = false
        } else when (ch) {
            '"' -> inside = true
            '{', '[' -> require(++depth <= 8)
            '}', ']' -> require(--depth >= 0)
            ':' -> fields++
        }
    }
    require(depth == 0 && !inside)
    return fields
}

private fun JsonElement.fields(): Int = when (this) {
    is JsonObject -> size + values.sumOf { it.fields() }
    is JsonArray -> sumOf { it.fields() }
    else -> 0
}

private fun JsonElement.sameShape(expected: JsonElement?): Boolean = when (this) {
    is JsonObject -> expected is JsonObject && all { (key, value) -> value.sameShape(expected[key]) }
    is JsonArray -> expected is JsonArray && size == expected.size && indices.all { this[it].sameShape(expected[it]) }
    else -> this == expected
}
