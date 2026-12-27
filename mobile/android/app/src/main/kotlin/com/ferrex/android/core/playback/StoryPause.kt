package com.ferrex.android.core.playback

import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import kotlinx.coroutines.Job

/** Bound to a single parked frame. Keeping the token with the action lets us
 * reject a delayed click after a seek, language change, or new source. */
internal class StoryPause(
    val source: StorySource,
    val at: Long,
    val intent: Long,
    val language: String?,
    val audio: String?,
    val includeEarlier: Boolean,
) {
    var context by mutableStateOf<StoryContext?>(null)
    var suggestion by mutableStateOf<StoryShortcut?>(null)
    var failed by mutableStateOf(false)
    var dismissed by mutableStateOf(false)
    var lineRevealed by mutableStateOf(false)
    val canRead get() = !lineRevealed && suggestion == StoryShortcut.Callback && context?.pausePhrase != null
    val visiblePhrase get() = if (lineRevealed) context?.pausePhrase else null
    var read: Job? = null
}

internal enum class StoryConfirmation { Earlier, Movie }
internal enum class StoryShortcut { Explore, Follow, Recent, Callback, Recap, Earlier, Movie }

/** A requested details entry belongs to the *first* paused preparation only. */
internal class StoryEntry(val at: Long, val intent: Long)
