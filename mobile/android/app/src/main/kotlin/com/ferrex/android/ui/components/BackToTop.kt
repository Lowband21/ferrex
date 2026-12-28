package com.ferrex.android.ui.components

import androidx.compose.foundation.ScrollState
import androidx.compose.foundation.lazy.LazyListState
import androidx.compose.foundation.lazy.grid.LazyGridState
import androidx.compose.runtime.*
import androidx.compose.ui.unit.IntSize
import com.ferrex.android.ui.theme.FerrexDesignTokens
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.Flow
import kotlinx.coroutines.flow.collectLatest
import kotlinx.coroutines.flow.distinctUntilChanged
import kotlinx.coroutines.flow.map

internal enum class PageDepth { NearTop, Between, Deep }

internal fun pageDepth(offset: Float, height: Int): PageDepth = when {
    height <= 0 || !offset.isFinite() || offset <= height * .5f -> PageDepth.NearTop
    offset >= height -> PageDepth.Deep
    else -> PageDepth.Between
}

internal fun ScrollState.depths() = snapshotFlow { pageDepth(value.toFloat(), viewportSize) }

// A restored lazy page can open without ever measuring the preceding rows.
// In that case estimate their pitch, counting grid rows rather than cells.
internal fun lazyPageDepth(
    firstRow: Int, top: Int, firstHeight: Int, lastRow: Int, lastTop: Int, height: Int,
): PageDepth {
    val pitch = if (lastRow > firstRow) (lastTop - top).toFloat() / (lastRow - firstRow) else firstHeight.toFloat()
    return pageDepth(firstRow * pitch - top, height)
}

// Remember one row while the page origin is measured. Once a tall hero
// leaves the screen, short rows below it must not make the page look shallow.
internal class PageStart {
    private var window = IntSize.Zero
    private var row = -1
    private var start = 0

    fun depth(
        firstRow: Int, top: Int, firstHeight: Int, lastRow: Int, lastTop: Int,
        size: IntSize, offsetOf: (Int) -> Int?,
    ): PageDepth {
        if (size != window) {
            window = size
            row = -1
        }
        if (firstRow == 0) {
            row = lastRow
            start = lastTop - top
            return pageDepth(-top.toFloat(), size.height)
        }
        if (row >= 0) {
            if (firstRow > row) return PageDepth.Deep
            offsetOf(row)?.let { return pageDepth((start - it).toFloat(), size.height) }
        }
        return lazyPageDepth(firstRow, top, firstHeight, lastRow, lastTop, size.height)
    }
}

internal fun LazyListState.depths(): Flow<PageDepth> {
    val start = PageStart()
    return snapshotFlow { layoutInfo }.map { info ->
        val items = info.visibleItemsInfo
        val first = items.firstOrNull() ?: return@map PageDepth.NearTop
        val last = items.last()
        start.depth(first.index, first.offset, first.size, last.index, last.offset, info.viewportSize) { row ->
            items.firstOrNull { it.index == row }?.offset
        }
    }
}

internal fun LazyGridState.depths(): Flow<PageDepth> {
    val start = PageStart()
    return snapshotFlow { layoutInfo }.map { info ->
        val items = info.visibleItemsInfo
        val first = items.firstOrNull { it.row >= 0 } ?: return@map PageDepth.NearTop
        val last = items.last { it.row >= 0 }
        start.depth(first.row, first.offset.y, first.size.height, last.row, last.offset.y, info.viewportSize) { row ->
            items.firstOrNull { it.row == row }?.offset?.y
        }
    }
}

/** Only a sustained crossing reveals the action. A brief reversal cancels
 * pending work, while an already visible action stays until half a page. */
@Composable
internal fun rememberBackToTopVisible(owner: Any, depths: () -> Flow<PageDepth>): State<Boolean> {
    val shown = remember(owner) { mutableStateOf(false) }
    val dwell = FerrexDesignTokens.Motion.FocusMillis
    LaunchedEffect(owner, dwell) {
        depths().distinctUntilChanged().collectLatest {
            when (it) {
                PageDepth.NearTop -> shown.value = false
                PageDepth.Between -> Unit
                PageDepth.Deep -> if (!shown.value) {
                    delay(dwell.toLong())
                    shown.value = true
                }
            }
        }
    }
    return shown
}
