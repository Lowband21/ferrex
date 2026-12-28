package com.ferrex.android.tv.ui

import androidx.compose.foundation.ScrollState
import androidx.compose.foundation.lazy.LazyListState
import androidx.compose.foundation.lazy.grid.LazyGridState
import androidx.compose.runtime.*
import androidx.compose.ui.Modifier
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.focus.onFocusChanged
import com.ferrex.android.tv.ui.foundation.LocalTvFocusAllowed
import com.ferrex.android.ui.components.PageDepth
import com.ferrex.android.ui.components.depths
import com.ferrex.android.ui.components.rememberBackToTopVisible
import kotlinx.coroutines.flow.Flow
import kotlinx.coroutines.launch

/** The sidebar belongs to the visit. In a split view prefer the last focused
 * pane, falling back to the other pane if only that one has scrolled. */
internal class TvPageActions {
    class Pane(val visible: State<Boolean>, val jump: () -> Unit)
    val panes = mutableStateListOf<Pane>()
    var lastPane by mutableStateOf<Pane?>(null)

    // Read the visibility in the sidebar. The page modifier only needs to
    // register the pane once, even if its content doesn't recompose on scroll.
    val backToTop get() = (lastPane?.takeIf { it.visible.value }
        ?: panes.lastOrNull { it.visible.value })?.jump
}

internal val LocalTvPageActions = compositionLocalOf<TvPageActions?> { null }

@Composable
internal fun Modifier.tvPageTop(list: LazyListState) =
    tvPageTop(list, list::depths) { list.scrollToItem(0) }

@Composable
internal fun Modifier.tvPageTop(grid: LazyGridState, beforeScroll: () -> Unit = {}) =
    tvPageTop(grid, grid::depths) { beforeScroll(); grid.scrollToItem(0) }

@Composable
internal fun Modifier.tvPageTop(scroll: ScrollState, target: FocusRequester? = null) =
    tvPageTop(scroll, scroll::depths, target) { scroll.scrollTo(0) }

@Composable
internal fun Modifier.tvPageTop(
    owner: Any, depths: () -> Flow<PageDepth>, target: FocusRequester? = null, scroll: suspend () -> Unit,
): Modifier {
    val actions = LocalTvPageActions.current ?: return this
    if (!LocalTvFocusAllowed.current) return this
    // Scope the jump to this visit and pane, not the lifetime of the shell.
    // Opening a modal or replacing the page cancels a pending focus request.
    return key(actions, owner) {
        val currentScroll by rememberUpdatedState(scroll)
        val first = remember { FocusRequester() }
        val landing by rememberUpdatedState(target ?: first)
        val jobs = rememberCoroutineScope()
        val visible = rememberBackToTopVisible(owner, depths)
        val pane = remember {
            TvPageActions.Pane(visible) {
                jobs.launch {
                    currentScroll()
                    // Lazy viewports attach their first row on the next layout.
                    withFrameNanos { }
                    landing.requestFocus()
                }
            }
        }
        DisposableEffect(actions, pane) {
            actions.panes.add(pane)
            onDispose {
                actions.panes.remove(pane)
                if (actions.lastPane === pane) actions.lastPane = null
            }
        }
        focusRequester(first).onFocusChanged {
            if (it.hasFocus) actions.lastPane = pane
        }
    }
}
