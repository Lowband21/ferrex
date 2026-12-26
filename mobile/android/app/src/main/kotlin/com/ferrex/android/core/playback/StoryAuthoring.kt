package com.ferrex.android.core.playback

import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import kotlinx.serialization.SerialName
import kotlinx.serialization.Serializable
import java.io.IOException

/** Local marks use source zero. Additional bindings belong only to scenes
 * copied from a saved cut. Neither operation grants played coverage. */
internal class StoryDraft {
    var name by mutableStateOf("Story edit")
    var scenes by mutableStateOf<List<StoryScene>>(emptyList())
        private set
    var start by mutableStateOf<Long?>(null)
        private set
    var additional by mutableStateOf<List<StoryBinding>>(emptyList())
        private set

    fun mark(at: Long): Boolean {
        if (at !in 0..604_799_500 || start != null || scenes.size == 512) return false
        start = at
        return true
    }

    fun append(end: Long): Boolean {
        val begin = start ?: (end - 12_000).coerceAtLeast(0)
        if (end !in 500..604_800_000 || end - begin < 500 || scenes.size == 512) return false
        scenes = scenes + StoryScene(0, begin, end)
        start = null
        return true
    }

    fun undo() {
        if (start != null) start = null else {
            scenes = scenes.dropLast(1)
            // Source indices are allocated in first-use order.
            additional = additional.take(scenes.maxOfOrNull { it.source } ?: 0)
        }
    }

    /** Stage the entire ordered addition before changing the draft. A
     * stale revision at the end must not commit even the first scene. */
    fun appendCut(current: StoryBinding, cut: DraftBody): Boolean {
        val order = cut.instructions.order
        if (start != null || !current.valid() || !cut.isCut() || scenes.size + order.size > 512) return false
        val bindings = (listOf(current) + additional).toMutableList()
        val parts = mutableListOf<StoryScene>()
        for (index in order) {
            val scene = cut.instructions.scenes[index]
            val local = cut.sources[scene.source]
            var source = bindings.indexOfFirst { it.file.equals(local.file, ignoreCase = true) }
            if (source < 0) {
                if (bindings.size == 64) return false
                source = bindings.size
                bindings.add(local)
            } else if (bindings[source].revision != local.revision) return false
            parts.add(scene.copy(source = source))
        }
        additional = bindings.drop(1)
        scenes = scenes + parts
        return true
    }

    fun instructions(callback: Boolean): StoryInstructions? {
        if (start != null || scenes.none { it.source == 0 }) return null
        val order = scenes.indices.toList()
        if (!callback) return if (scenes.sumOf { it.length } <= STORY_EDIT_LIMIT_MS)
            StoryInstructions(scenes, order) else null
        val earlier = scenes.dropLast(1)
        if (earlier.size !in 1..12 || earlier.sumOf { it.length } > 90_000 ||
            scenes.last().source != 0 || earlier.any { it.source == 0 && it.end > scenes.last().start }
        ) return null
        val link = StoryLink(scenes.lastIndex, replay = order.dropLast(1))
        return StoryInstructions(scenes, links = listOf(link))
    }
}

@Serializable
internal data class StoryBinding(@SerialName("file_id") val file: String, val revision: String) {
    fun valid() = validStoryId(file) && revision.isNotBlank() && revision.length <= 512
    override fun toString() = "StoryBinding"
}

@Serializable
internal class DraftBody(val sources: List<StoryBinding>, val instructions: StoryInstructions) {
    fun isCut(expectedDuration: Long? = null): Boolean {
        val (scenes, order, links) = instructions
        if (sources.size !in 1..64 || sources.any { !it.valid() } || scenes.size !in 1..512 ||
            sources.distinctBy { it.file.lowercase() }.size != sources.size ||
            scenes.distinctBy { it.source }.size != sources.size ||
            order.size !in 1..512 || links.isNotEmpty() || order.any { it !in scenes.indices } ||
            scenes.any { it.source !in sources.indices || it.start !in 0..604_799_500 ||
                it.end !in (it.start + 500)..604_800_000 }
        ) return false
        val duration = order.sumOf { scenes[it].length }
        return duration <= STORY_EDIT_LIMIT_MS && (expectedDuration == null || expectedDuration == duration)
    }
}
@Serializable internal class InspectBody(val manifest: StoryManifest, val files: List<String>)
@Serializable internal class SaveBody(val name: String, val manifest: StoryManifest, val sources: List<StoryBinding>)
@Serializable internal class CompareBody(val manifest: StoryManifest, val source: Int, val target: StoryBinding)
@Serializable internal class StoryMatch(val status: String, val binding: StoryBinding? = null)
@Serializable internal class StoryMatches(val sources: List<StoryMatch>)
@Serializable internal class Adjustment(val scene: Int, val status: String, val candidate: StoryInterval? = null)

/** Only messages authored here are safe for display. */
internal class StoryDocumentProblem(val notice: String) : IOException()

/** Single-use token. Bytes are present only for an already validated export. */
internal class StoryDocument(val bytes: ByteArray? = null) {
    var returned = false
}

/** Missing, ambiguous or partial matches are never silently substituted.
 * A proposed time change must be reviewed for each scene before saving. */
internal class StoryReview(
    val manifest: StoryManifest,
    val bindings: List<StoryBinding>,
    val original: StoryManifest? = null,
) {
    var name by mutableStateOf(if (original == null) "Imported edit" else "Adapted edit")
    var index by mutableIntStateOf(0)
        private set
    val needsComparison get() = bindings.isEmpty()
    val reviewed get() = !needsComparison && (original == null || index == manifest.instructions.scenes.lastIndex)
    fun step(forward: Boolean) {
        val next = index + if (forward) 1 else -1
        if (original != null && next in manifest.instructions.scenes.indices) index = next
    }

    companion object {
        fun inspect(manifest: StoryManifest, current: StoryBinding, response: StoryMatches): StoryReview {
            manifest.duration()
            require(response.sources.size == manifest.editions.size)
            if (response.sources.singleOrNull()?.status == "other_cut" && manifest.comparable) {
                return StoryReview(manifest, emptyList())
            }
            val bindings = response.sources.map {
                when (it.status) {
                    "exact" -> requireNotNull(it.binding).also { binding -> require(binding.valid()) }
                    "ambiguous" -> throw StoryDocumentProblem("Several files match. No scenes were imported.")
                    "other_cut" -> throw StoryDocumentProblem("A different cut cannot be substituted for this file.")
                    else -> throw StoryDocumentProblem("One or more source files are unavailable.")
                }
            }
            require(bindings.distinctBy { it.file }.size == bindings.size)
            if (current !in bindings) throw StoryDocumentProblem("This edit does not include the open video.")
            return StoryReview(manifest, bindings)
        }
    }
}

@Serializable
internal class StoryProposal(val suggestions: List<Adjustment>, val revised: StoryManifest? = null) {
    fun review(original: StoryManifest, target: StoryBinding): StoryReview {
        val next = revised ?: throw StoryDocumentProblem("Could not match every scene by picture and sound.")
        original.duration()
        next.duration()
        require(original.comparable && next.comparable && original.editions != next.editions &&
            original.editions.single().work == next.editions.single().work)
        val before = original.instructions
        val after = next.instructions
        require(after.order == before.order && after.links == before.links &&
            after.scenes.size == before.scenes.size && suggestions.size == after.scenes.size)
        for ((index, suggestion) in suggestions.withIndex()) {
            val adjusted = after.scenes[index]
            val range = requireNotNull(suggestion.candidate)
            require(suggestion.scene == index && suggestion.status == "matched" &&
                adjusted.source == before.scenes[index].source &&
                adjusted.start == range.start && adjusted.end == range.end)
        }
        return StoryReview(next, listOf(target), original)
    }
}
