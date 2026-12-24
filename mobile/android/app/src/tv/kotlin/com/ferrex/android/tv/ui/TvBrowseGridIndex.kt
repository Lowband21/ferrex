package com.ferrex.android.tv.ui

import com.ferrex.android.core.browse.BrowseViewMode
import com.ferrex.android.core.browse.LibraryMediaCard
import com.ferrex.android.core.mediaart.MediaRailIdentityResolver
import com.ferrex.android.core.tvfocus.TvGridFocusPolicy

/** Membership-only index; no metadata projection or offscreen FocusRequester allocation. */
internal class TvBrowseGridIndex(cards: List<LibraryMediaCard>) :
    TvGridIndex<LibraryMediaCard>(cards, { it.stableKey })

internal open class TvGridIndex<T>(cards: List<T>, key: (T) -> String) {
    val items = cards.zip(MediaRailIdentityResolver.assign(TvGridFocusPolicy.SURFACE_CARDS, cards.map(key)))
    private val indexByKey = items.mapIndexed { index, pair -> pair.second.renderKey to index }.toMap()

    fun indexForAction(key: String?): Int? = indexByKey[key?.removeSuffix(":play")]

    /** Keep an exact duplicate/action when admitted; an unavailable Play falls to its own Details. */
    fun focusTarget(remembered: String?, mode: BrowseViewMode, canPlay: (T) -> Boolean): String? {
        val rememberedIndex = indexForAction(remembered)
        val (card, identity) = items.getOrNull(rememberedIndex ?: 0) ?: return null
        val play = mode == BrowseViewMode.Wide && (rememberedIndex == null || remembered?.endsWith(":play") == true) && canPlay(card)
        return identity.renderKey + if (play) ":play" else ""
    }
}
