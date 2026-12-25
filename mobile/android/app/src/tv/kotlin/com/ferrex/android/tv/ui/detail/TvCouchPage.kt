package com.ferrex.android.tv.ui.detail

import androidx.compose.runtime.Stable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.input.key.Key
import androidx.compose.ui.layout.LayoutCoordinates
import androidx.compose.ui.layout.onPlaced
import androidx.compose.ui.Modifier
import com.ferrex.android.core.playback.elapsedNow
import com.ferrex.presentation.core.CouchDirection
import com.ferrex.presentation.core.CouchEffect
import com.ferrex.presentation.core.CouchEvent
import com.ferrex.presentation.core.CouchFocus
import com.ferrex.presentation.core.CouchReveal
import com.ferrex.presentation.core.CouchRow
import com.ferrex.presentation.core.CouchRowFact
import com.ferrex.presentation.core.CouchSpan
import com.ferrex.presentation.core.CouchView
import com.ferrex.presentation.core.SectionKind
import com.ferrex.presentation.ffi.CouchDetailHandle
import com.ferrex.presentation.ffi.couchScrollTo

/**
 * One visit's rows and focus, held by the shared ten-foot controller (I2). Rust decides where the
 * remote goes and what stays on screen; this page scrolls there and gives that control focus. Compose's
 * own focus search is never asked, so no row can be skipped and none can trap the remote.
 */
@Stable
internal class TvCouchPage {
    private val handle = CouchDetailHandle()
    private var rows: List<CouchRowFact> = emptyList()
    private val requesters = HashMap<CouchFocus, FocusRequester>()
    /** Each row's stretch of the page, as last placed. */
    private val placed = HashMap<CouchRow, CouchSpan>()
    /** A focus stored by the navigation controller, applied once the page has rows. */
    private var stored: CouchFocus? = null

    var view by mutableStateOf(CouchView(null, CouchReveal.Top))
        private set
    /** The page holds the remote, or takes it back when a dialog closes; false while the sidebar has it. */
    var holdsRemote by mutableStateOf(true)
    /** Bumps when a row moves, so what must stay on screen is looked at again. */
    var placement by mutableStateOf(0)
        private set
    /** The page's scrolling content, which rows are placed in. */
    var content: LayoutCoordinates? = null

    fun show(next: List<CouchRowFact>) {
        if (next == rows) return
        rows = next
        step(CouchEvent.Show(next))
        stored?.takeIf { focus -> next.any { it.row == focus.row } }?.let { stored = null; step(CouchEvent.Focus(it)) }
    }

    fun move(direction: CouchDirection): List<CouchEffect> {
        stored = null
        return step(CouchEvent.Move(direction))
    }

    /** Focus arrived without the remote's directions: from the sidebar, a pointer or a screen reader. */
    fun focused(focus: CouchFocus): List<CouchEffect> {
        holdsRemote = true
        return if (view.focus == focus) emptyList() else step(CouchEvent.Focus(focus))
    }

    private fun step(event: CouchEvent): List<CouchEffect> {
        val step = handle.step(event, elapsedNow())
        step.view?.let { view = it }
        return step.effects
    }

    fun requester(focus: CouchFocus): FocusRequester = requesters.getOrPut(focus) { FocusRequester() }

    fun place(row: CouchRow, span: CouchSpan) {
        if (placed.put(row, span) != span) placement++
    }

    /** Where the page scrolls for the focus it has, or null until its rows are placed. */
    fun scrollTarget(viewport: Int, margin: Int): Int? {
        val focus = view.focus?.row?.let(placed::get) ?: return null
        val rows = when (val reveal = view.reveal) {
            CouchReveal.Top -> CouchSpan(0.0, 0.0)
            is CouchReveal.Rows -> CouchSpan((placed[reveal.first] ?: return null).top, (placed[reveal.last] ?: return null).bottom)
        }
        return if (viewport == 0) null else couchScrollTo(rows, focus, viewport.toDouble(), margin.toDouble()).toInt()
    }

    /** The focus as the navigation controller stores it with the frame. */
    fun focusKey(): String? = (stored ?: view.focus)?.let { "${it.row.key}|${it.index}" }

    fun restore(key: String) {
        val row = key.substringBefore('|').couchRow ?: return
        val index = key.substringAfter('|', "").toUIntOrNull() ?: return
        val focus = CouchFocus(row, index)
        if (rows.isEmpty()) stored = focus else step(CouchEvent.Focus(focus))
    }
}

/** Places [row] in [couch]'s page: what is drawn here must be on screen while it has focus. */
internal fun Modifier.couchRow(row: CouchRow, couch: TvCouchPage): Modifier = onPlaced { placed ->
    val top = couch.content?.takeIf { it.isAttached }?.localPositionOf(placed, Offset.Zero)?.y ?: return@onPlaced
    couch.place(row, CouchSpan(top.toDouble(), top.toDouble() + placed.size.height))
}

internal fun section(kind: SectionKind): CouchRow = CouchRow.Section(kind)

internal val CouchRowFact.row: CouchRow
    get() = when (this) {
        is CouchRowFact.Bar -> CouchRow.Bar
        is CouchRowFact.Notices -> CouchRow.Notices
        is CouchRowFact.Section -> CouchRow.Section(kind)
        is CouchRowFact.About -> CouchRow.About
    }

/** A stable name for a row, stored in the navigation frame and used as its test tag. */
internal val CouchRow.key: String
    get() = when (this) {
        CouchRow.Bar -> "bar"
        CouchRow.Notices -> "notices"
        CouchRow.About -> "about"
        is CouchRow.Section -> kind.name.lowercase()
    }

private val String.couchRow: CouchRow?
    get() = when (this) {
        "bar" -> CouchRow.Bar
        "notices" -> CouchRow.Notices
        "about" -> CouchRow.About
        else -> SectionKind.entries.firstOrNull { it.name.lowercase() == this }?.let { CouchRow.Section(it) }
    }

internal val Key.couchDirection: CouchDirection?
    get() = when (this) {
        Key.DirectionUp -> CouchDirection.UP
        Key.DirectionDown -> CouchDirection.DOWN
        Key.DirectionLeft -> CouchDirection.LEFT
        Key.DirectionRight -> CouchDirection.RIGHT
        else -> null
    }
