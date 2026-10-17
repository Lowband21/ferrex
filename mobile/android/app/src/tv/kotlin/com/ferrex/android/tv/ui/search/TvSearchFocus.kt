package com.ferrex.android.tv.ui.search

import androidx.compose.runtime.Composable
import androidx.compose.runtime.saveable.listSaver
import androidx.compose.runtime.saveable.rememberSaveable
import com.ferrex.android.core.collections.CollectionAuthority
import com.ferrex.android.core.tvfocus.TvSearchFocusPolicy
import com.ferrex.android.tv.ui.foundation.TvFocusRestorer

/** Save small semantic focus identities only; a new session/grant starts a fresh search visit. */
@Composable
internal fun rememberTvSearchFocus(authority: CollectionAuthority?): TvFocusRestorer {
    val screen = TvSearchFocusPolicy.SCREEN_SEARCH
    val authorityKey = authority.toString()
    val saver = listSaver<TvFocusRestorer, String>(save = { focus ->
        val known = listOf(TvSearchFocusPolicy.SURFACE_FIELD, TvSearchFocusPolicy.SURFACE_RESULTS,
            TvSearchFocusPolicy.SURFACE_ACTIONS, TvSearchFocusPolicy.SURFACE_RESULTS_RECOVERY,
            "search-tabs", "search-load-more", "search-page-recovery", "search-rerun")
            .mapNotNull { focus.state.rememberedTarget(screen, it) }
        listOf(authorityKey) + (known + listOfNotNull(focus.state.lastTarget(screen))).flatMap { listOf(it.surface, it.item) }
    }, restore = { saved ->
        if (saved.firstOrNull() != authorityKey) null else TvFocusRestorer(screen).apply {
            saved.drop(1).chunked(2).filter { it.size == 2 && it.all(String::isNotBlank) }.forEach { record(it[0], it[1]) }
        }
    })
    return rememberSaveable(authority, saver = saver) { TvFocusRestorer(screen) }
}
