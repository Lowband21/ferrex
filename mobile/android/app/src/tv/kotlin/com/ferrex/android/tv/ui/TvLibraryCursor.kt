package com.ferrex.android.tv.ui

import androidx.activity.compose.BackHandler
import androidx.compose.foundation.focusable
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.lazy.grid.LazyGridState
import androidx.compose.runtime.*
import androidx.compose.ui.Modifier
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.focus.onFocusChanged
import androidx.compose.ui.input.key.*
import androidx.compose.ui.unit.Dp
import com.ferrex.android.ui.library.FollowLibraryScroll
import com.ferrex.android.ui.library.LibraryCursor
import com.ferrex.android.ui.library.LibraryCursorRail
import kotlinx.coroutines.flow.first

/** Exactly one focus node outside the virtual grid. Jumping can dispose the
 * entire old row. Resolve the new Details node only after it is attached. */
@Composable
internal fun <T> TvLibraryCursor(
    cursor: LibraryCursor, grid: LazyGridState, height: Dp, requester: FocusRequester,
    registry: TvComposedGridFocus, index: TvGridIndex<T>, current: () -> Boolean,
) {
    FollowLibraryScroll(cursor, grid, headerCount = 0, tv = true)
    var pending by remember(cursor, index) { mutableStateOf<Int?>(null) }

    fun jump(stop: Int) {
        if (!current() || pending != null) return
        val target = stop.coerceIn(0, cursor.groups.lastStop)
        cursor.choose(target)
        grid.requestScrollToItem(cursor.groups.memberAt(target))
    }

    fun returnToGrid() {
        if (current() && cursor.remote) pending = cursor.groups.memberAt(cursor.stop)
    }

    // Replacing the grid or losing focus cancels a wait for a lazy cell.
    LaunchedEffect(index, registry, pending, cursor.remote) {
        val position = pending ?: return@LaunchedEffect
        try {
            val target = index.items.getOrNull(position)?.second?.renderKey ?: return@LaunchedEffect
            awaitTvGridFocus(
                targetIndex = position,
                isCurrent = { current() && cursor.remote },
                isVisible = { i -> grid.layoutInfo.visibleItemsInfo.any { it.index == i } },
                scrollTo = { grid.scrollToItem(it) },
                awaitRequester = { snapshotFlow { registry.nodes[target] }.first { it != null }!! },
                awaitFrame = { withFrameNanos { } },
                requestFocus = { node -> runCatching { node.requestFocus() } },
            )
        } finally { pending = null }
    }

    BackHandler(enabled = cursor.remote) { returnToGrid() }
    val track = Modifier.focusRequester(requester)
        .onFocusChanged {
            cursor.remote = it.isFocused
            if (it.isFocused) cursor.choose(cursor.stop) else cursor.close()
        }
        .onPreviewKeyEvent { event ->
            if (!current()) false else when (event.key) {
                Key.DirectionUp, Key.DirectionDown -> {
                    if (event.type == KeyEventType.KeyDown) {
                        val step = if (cursor.groups.last == 0) grid.layoutInfo.visibleItemsInfo.size.coerceAtLeast(1) else 1
                        jump(cursor.stop + if (event.key == Key.DirectionUp) -step else step)
                    }
                    true
                }
                Key.DirectionLeft, Key.DirectionCenter, Key.Enter, Key.NumPadEnter -> {
                    if (event.type == KeyEventType.KeyUp) returnToGrid()
                    true
                }
                Key.DirectionRight -> true
                else -> false
            }
        }.focusable()
    LibraryCursorRail(cursor, Modifier.fillMaxWidth().height(height), track, tv = true, jump = ::jump)
}
