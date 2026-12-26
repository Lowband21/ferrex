package com.ferrex.android.core.playback

import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableLongStateOf
import androidx.compose.runtime.setValue
import kotlinx.serialization.SerialName
import kotlinx.serialization.Serializable
import java.io.IOException

private const val SAVE_AFTER_MS = 15_000
private const val PREPARE_AHEAD_MS = 25_000

@Serializable
internal class SavedStoryEdit(
    val id: String,
    val name: String,
    @SerialName("duration_ms") val duration: Long,
    val links: Int,
    @SerialName("position_ms") val position: Long,
    val revision: Long,
) {
    val canResume get() = position in 1 until duration
    fun valid() = validStoryId(id) && validEditName(name) &&
        duration in 0..STORY_EDIT_LIMIT_MS && links in 0..128 &&
        (duration >= 500 || duration == 0L && links > 0) && position in 0..duration && revision in 0 until Long.MAX_VALUE
}

@Serializable
internal class StoryWindow(
    @SerialName("start_ms") val start: Long,
    @SerialName("total_ms") val total: Long,
    @SerialName("next_ms") val next: Long?,
    val reel: StoryReel,
) {
    val end get() = start + reel.duration

    fun valid(edit: SavedStoryEdit, at: Long): Boolean {
        if (!edit.valid() || at !in 0 until edit.duration || !reel.valid(0) || reel.next != null ||
            total != edit.duration || start !in 0..at || at - start >= 500
        ) return false
        return end > at && end <= total && next == end.takeIf { it < total }
    }
}

/** One row per occurrence on the edit clock. A scene can appear more than
 * once. These rows never expose a file ID, its source time or its digest. */
internal class StorySceneStart(
    val ordinal: Int, val offset: Long, val season: Int? = null, val episode: Int? = null,
)

/** One edit clock and exactly one outstanding operation. Window preparation
 * produces no progress. Only an observed position or genuine decoder EOF
 * can advance the separate bookmark. The parent playhead is never read. */
internal class StoryEditPlayback(
    private val connection: StoryConnection,
    val edit: SavedStoryEdit,
    initial: StoryWindow,
    private val captions: String? = null,
    private val audio: String? = null,
) {
    var window = initial
        private set
    var position by mutableLongStateOf(initial.start)
        private set
    private var revision = edit.revision
    private var saved = initial.start
    private var ahead: StoryWindow? = null
    val prepared get() = ahead
    var preparing = false
        private set

    fun observe(elapsed: Long) {
        // MP4 frame rounding can put the decoder just past the cut.
        // Only a positive EOF transition completes this page.
        if (elapsed <= 0) return
        position = maxOf(position, window.start + minOf(elapsed, window.reel.duration - 1))
    }

    private fun saveDue(paused: Boolean) =
        position > saved && (paused || position - saved >= SAVE_AFTER_MS)

    private fun prepareDue() = ahead == null && window.next != null && window.end - position <= PREPARE_AHEAD_MS

    fun due(paused: Boolean) = saveDue(paused) || !paused && prepareDue()

    private suspend fun checkpoint(at: Long) {
        if (at == saved) return
        revision = connection.checkpoint(edit, revision, window, at)
        saved = at
    }

    private suspend fun next(at: Long): StoryWindow {
        val page = connection.window(edit, revision, at, captions, audio)
        // A resume can include a small lead-in. A handoff must be exact.
        if (page.start != at || page.reel.id == window.reel.id) throw IOException("Story edit changed")
        return page
    }

    suspend fun maintain(paused: Boolean) {
        if (saveDue(paused)) checkpoint(position)
        else if (!paused && prepareDue()) {
            preparing = true
            try { ahead = next(requireNotNull(window.next)) }
            finally { preparing = false }
        }
    }

    /** Called only after any outstanding maintenance is settled. */
    suspend fun finish(completed: Boolean): StoryWindow? {
        checkpoint(if (completed) window.end else position)
        val at = window.next
        if (!completed || at == null) return null
        window = ahead ?: next(at)
        ahead = null
        position = window.start
        return window
    }
}
