package com.ferrex.android.tv.ui

import android.os.Bundle
import androidx.compose.foundation.ScrollState
import androidx.compose.foundation.lazy.LazyListState
import com.ferrex.android.tv.ui.detail.TvCouchPage
import com.ferrex.presentation.core.ViewportAnchor

/**
 * The visual half of each detail frame (I6), keyed by the navigation controller's FrameId: the rows
 * and focus and the main scroll that the frame's focus key and anchor map onto, and its rails' list
 * states. The anchor and focus key are Rust's (they cross when the frame is left, at a state save
 * and in a Restore); only the rails' positions are host state, stored beside the stack.
 */
internal class TvDetailVisitRetention {
    private val couches = LinkedHashMap<ULong, TvCouchPage>()
    private val scroll = LinkedHashMap<ULong, ScrollState>()
    private val rails = LinkedHashMap<ULong, MutableMap<String, LazyListState>>()

    fun couch(frame: ULong): TvCouchPage = couches.getOrPut(frame) { TvCouchPage() }.also { trim(couches) }
    fun scroll(frame: ULong): ScrollState = scroll.getOrPut(frame) { ScrollState(0) }.also { trim(scroll) }
    fun rails(frame: ULong): MutableMap<String, LazyListState> = rails.getOrPut(frame) { mutableMapOf() }.also { trim(rails) }

    /** The frame's viewport as the user leaves it: the main scroll offset. */
    fun anchor(frame: ULong): ViewportAnchor? = scroll[frame]?.let { ViewportAnchor(null, 0u, it.value.coerceAtLeast(0).toUInt()) }

    /** The frame's focused control as the user leaves it, as "row|index". */
    fun focusKey(frame: ULong): String? = couches[frame]?.focusKey()

    /** A returning frame's anchor and focus key (NavEffect.Restore), mapped onto its native state. */
    fun restore(frame: ULong, anchor: ViewportAnchor?, focusKey: String?) {
        anchor?.offset?.toInt()?.takeIf { it >= 0 && scroll[frame]?.value != it }?.let { scroll[frame] = ScrollState(it) }
        // A live frame already has its focus; a key from a stored stack waits for the page's rows.
        if (focusKey != null && focusKey != couches[frame]?.focusKey()) couch(frame).restore(focusKey)
    }

    /** The rails of [frames] (the stored stack's), stored beside it. */
    fun saveRails(frames: Collection<ULong>): Bundle = Bundle().apply {
        rails.entries.filter { it.key in frames }.takeLast(MAX_SAVED).forEach { (frame, states) ->
            putBundle(frame.toString(), Bundle().apply {
                states.entries.take(MAX_SAVED).forEach { (rail, state) ->
                    putIntArray(rail, intArrayOf(state.firstVisibleItemIndex, state.firstVisibleItemScrollOffset))
                }
            })
        }
    }

    /** Stored rails back for [frames] only: the frames of the stack admitted with them. */
    fun restoreRails(saved: Bundle, frames: Set<ULong>) {
        saved.keySet().forEach { key ->
            val frame = key.toULongOrNull()?.takeIf { it in frames } ?: return@forEach
            val states = saved.getBundle(key) ?: return@forEach
            rails[frame] = states.keySet().mapNotNull { rail ->
                states.getIntArray(rail)?.takeIf { it.size == 2 }?.let { rail to LazyListState(it[0].coerceAtLeast(0), it[1].coerceAtLeast(0)) }
            }.toMap(mutableMapOf())
        }
        trim(rails)
    }

    private fun <V> trim(map: LinkedHashMap<ULong, V>) {
        while (map.size > MAX_FRAMES) map.remove(map.keys.first())
    }

    private companion object {
        /** The live stack's bound (MAX_FRAMES in Rust). */
        const val MAX_FRAMES = 64
        const val MAX_SAVED = 24
    }
}

internal fun com.ferrex.android.core.detail.DetailLoadResult.tvWithRoute(route: com.ferrex.android.core.browse.MediaRouteArgs): com.ferrex.android.core.detail.DetailLoadResult = when (this) {
    is com.ferrex.android.core.detail.DetailLoadResult.Movie -> copy(route = route)
    is com.ferrex.android.core.detail.DetailLoadResult.Series -> copy(route = route)
    is com.ferrex.android.core.detail.DetailLoadResult.Season -> copy(route = route)
    is com.ferrex.android.core.detail.DetailLoadResult.Episode -> copy(route = route)
    is com.ferrex.android.core.detail.DetailLoadResult.Missing -> copy(route = route)
}
