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
import com.ferrex.android.ui.library.LibraryCursor
import com.ferrex.android.ui.library.LibraryCursorRail
import kotlinx.coroutines.flow.first

/** Exactly one focus node outside the virtual grid. Jumping can dispose the
 * entire old row. Resolve the new Details node only after it is attached. */
@Composable
internal fun <T> TvLibraryCursor(
    cursor: LibraryCursor, grid: LazyGridState, height: Dp, requester: FocusRequester,
    registry: TvComposedGridFocus, index: TvGridIndex<T>, current: () -> Boolean,
    columns: Int, focusedItem: () -> Int?,
) {
    // A D-pad scroll can settle in one frame. Observe the resulting viewport,
    // including wheel and accessibility scrolls. Moving focus inside that
    // window must neither open the picker nor extend its timeout.
    LaunchedEffect(cursor, grid, columns, registry) {
        var initial = true
        snapshotFlow { grid.firstVisibleItemIndex to grid.firstVisibleItemScrollOffset }
            .collect { (first, _) ->
                val focused = focusedItem()?.takeIf { item ->
                    grid.layoutInfo.visibleItemsInfo.any { it.index == item }
                }
                val stop = if (focused != null) cursor.groups.stopAt(focused)
                    else cursor.groups.leading(first, 0, !grid.canScrollForward)
                cursor.follow(stop, moving = !initial)
                initial = false
            }
    }

    // Entering and leaving the rail is reversible even halfway through a
    // long group. Only a deliberate step changes the return destination.
    var destination by remember(cursor) { mutableIntStateOf(0) }
    var pending by remember(cursor, index) { mutableStateOf<Int?>(null) }

    fun jump(stop: Int) {
        if (!current() || pending != null) return
        val target = stop.coerceIn(0, cursor.groups.lastStop)
        if (cursor.remote && target == cursor.stop) return
        cursor.choose(target)
        destination = cursor.groups.memberAt(target)
        grid.requestScrollToItem(destination)
    }

    fun returnToGrid() {
        if (current() && cursor.remote) pending = destination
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
            if (it.isFocused) {
                destination = focusedItem() ?: grid.firstVisibleItemIndex
                cursor.choose(cursor.groups.stopAt(destination))
            } else cursor.close()
        }
        .onPreviewKeyEvent { event ->
            if (!current()) false else when (event.key) {
                Key.DirectionUp, Key.DirectionDown -> {
                    if (event.type == KeyEventType.KeyDown) {
                        jump(cursor.adjacent(columns, forward = event.key == Key.DirectionDown))
                    }
                    true
                }
                Key.DirectionLeft, Key.DirectionCenter, Key.Enter, Key.NumPadEnter, Key.Escape -> {
                    if (event.type == KeyEventType.KeyUp) returnToGrid()
                    true
                }
                Key.DirectionRight -> true
                else -> false
            }
        }.focusable()
    LibraryCursorRail(cursor, Modifier.fillMaxWidth().height(height), track, tvColumns = columns, jump = ::jump)
}
