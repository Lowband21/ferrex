@file:OptIn(androidx.compose.foundation.layout.ExperimentalLayoutApi::class)

package com.ferrex.android.ui.broadcast

import androidx.compose.foundation.background
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.LazyListState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.Search
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.drawWithContent
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.focus.onFocusChanged
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.input.key.*
import androidx.compose.ui.platform.LocalSoftwareKeyboardController
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.buildAnnotatedString
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.text.withStyle
import androidx.compose.ui.unit.dp
import com.ferrex.android.core.broadcast.*
import com.ferrex.android.core.broadcast.Recording
import com.ferrex.android.ui.artwork.ChannelCover
import com.ferrex.android.ui.channels.channelFocus
import kotlinx.coroutines.*

@Composable
private fun ChannelFilters(b: Browser) {
    val q = b.query
    FilterChip(
        q.favourites,
        { b.refresh(q.copy(favourites = !q.favourites, offset = 0)) },
        { Text("Favourites") },
        modifier = Modifier.channelFocus(),
    )
    FilterChip(
        q.hidden,
        { b.refresh(q.copy(hidden = !q.hidden, offset = 0)) },
        { Text("Show hidden") },
        modifier = Modifier.channelFocus(),
    )
}

@Composable
internal fun GuideTools(b: Browser, tv: Boolean) {
    val q = b.query
    val keyboard = LocalSoftwareKeyboardController.current
    val field = remember { FocusRequester() }
    var editing by remember { mutableStateOf(false) }
    val search: () -> Unit = {
        keyboard?.hide()
        editing = false
        b.refresh(q.copy(query = b.term.trim(), start = null, offset = 0))
    }
    BoxWithConstraints(Modifier.fillMaxWidth()) {
        val wide = maxWidth >= (if (tv) 840.dp else 720.dp)
        val compact = !wide && !tv
        val showField = !compact || editing || q.query.isNotEmpty()
        Column(verticalArrangement = Arrangement.spacedBy(if (compact) 2.dp else 6.dp)) {
            if (showField) {
                if (compact && editing) LaunchedEffect(field) { field.requestFocus() }
                Row(
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(10.dp),
                ) {
                    OutlinedTextField(
                        b.term,
                        { if (it.length <= 160) b.term = it },
                        Modifier.weight(1f).focusRequester(field),
                        label = { Text("Channel or programme") },
                        singleLine = true,
                        keyboardOptions = KeyboardOptions(imeAction = ImeAction.Search),
                        keyboardActions = KeyboardActions(onSearch = { search() }),
                    )
                    Button(search, modifier = Modifier.channelFocus()) { Text("Search") }
                    if (wide) ChannelFilters(b)
                }
            }
            if (!wide || q.query.isNotEmpty()) {
                FlowRow(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                    if (!showField) {
                        IconButton({ editing = true }) { Icon(Icons.Default.Search, "Search") }
                    }
                    if (!wide) ChannelFilters(b)
                    if ((compact && showField) || q.query.isNotEmpty())
                        TextButton(
                            {
                                keyboard?.hide()
                                b.term = ""
                                editing = false
                                if (q.query.isNotEmpty())
                                    b.refresh(q.copy(query = "", start = null, offset = 0))
                            },
                            modifier = Modifier.channelFocus(),
                        ) {
                            Text(if (q.query.isEmpty()) "Cancel" else "Clear search")
                        }
                }
            }
            b.guide?.takeIf { it.sources.isNotEmpty() }?.let { g -> GuideRange(b, g, compact) }
        }
    }
}

@Composable
private fun GuideRange(b: Browser, g: BroadcastGuide, compact: Boolean) {
    val q = b.query
    val search = q.query.isNotBlank()
    val anchor = g.anchor(q.start != null)
    val range =
        when {
            search -> "Listings  ·  " + clock(g.start, "d MMM") + " – " + clock(g.end - 1, "d MMM")
            q.start == null -> clock(g.now)
            else ->
                clock(anchor) +
                    " – " +
                    clock(
                        anchor + GuideQuery.WINDOW,
                        if (localDay(anchor) != localDay(anchor + GuideQuery.WINDOW)) "EEE HH:mm"
                        else "HH:mm",
                    )
        }
    // Surface shortages here. Source diagnostics and channel preferences
    // live on the station, out of the way of everyday viewing.
    val pressure =
        g.sources.filter { it.streams != null && it.in_use >= it.streams && it.problem == null }
    FlowRow(horizontalArrangement = Arrangement.spacedBy(6.dp)) {
        if (compact && !search)
            Row(
                Modifier.fillMaxWidth(),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                Text(range, Modifier.weight(1f), style = MaterialTheme.typography.titleMedium)
                FilterChip(
                    q.start == null,
                    { b.refresh(q.copy(start = null)) },
                    { Text("Now") },
                    modifier = Modifier.channelFocus(),
                )
            }
        else
            Text(
                range,
                Modifier.align(Alignment.CenterVertically).padding(end = 10.dp),
                style = MaterialTheme.typography.titleMedium,
            )
        if (!search) {
            if (!compact)
                FilterChip(
                    q.start == null,
                    { b.refresh(q.copy(start = null)) },
                    { Text("Now") },
                    modifier = Modifier.channelFocus(),
                )
            for ((label, seconds) in
                listOf(
                    "−1 day" to -86400,
                    "Earlier" to -7200,
                    "Later" to 7200,
                    "+1 day" to 86400,
                )) {
                val start = g.copy(start = anchor).shifted(seconds)
                if (start >= g.now - 86300 && start + GuideQuery.WINDOW <= g.now + 21 * 86400)
                    OutlinedButton(
                        { b.refresh(q.copy(start = start)) },
                        modifier = Modifier.channelFocus(),
                        contentPadding =
                            if (compact) PaddingValues(horizontal = 8.dp)
                            else ButtonDefaults.ContentPadding,
                    ) {
                        Text(label)
                    }
            }
        }
        for (s in pressure) Text(
            s.name +
                when (s.streams) {
                    0 -> if (g.initializing) "  ·  Loading…" else "  ·  Unavailable"
                    else -> "  ·  All streams in use"
                },
            Modifier.align(Alignment.CenterVertically),
            style = MaterialTheme.typography.bodyMedium,
            color = MaterialTheme.colorScheme.onSurfaceVariant,
        )
    }
    g.sources.forEach { source ->
        source.problem?.let {
            Text(source.name + "  ·  " + it, color = MaterialTheme.colorScheme.error)
        }
    }
}

@Composable
internal fun Pager(b: Browser, g: BroadcastGuide) {
    val q = b.query
    Row(
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(12.dp),
    ) {
        if (q.offset > 0)
            OutlinedButton(
                { b.refresh(q.copy(offset = (q.offset - GuideQuery.PAGE).coerceAtLeast(0))) },
                modifier = Modifier.channelFocus(),
            ) {
                Text("Previous")
            }
        if (g.total > 0)
            Text((q.offset + 1).toString() + "–" + (q.offset + g.channels.size) + " of " + g.total)
        if (q.offset + g.channels.size < g.total)
            OutlinedButton(
                { b.refresh(q.copy(offset = q.offset + GuideQuery.PAGE)) },
                modifier = Modifier.channelFocus(),
            ) {
                Text("Next")
            }
    }
}

private val rail = 264.dp

// A guide refresh rebuilds the rows and their requesters. Keep the time
// separately, so a long show or gap never resets vertical travel to Now.
internal class GuideCursor {
    var focus by mutableStateOf<Pair<String, Int>?>(null)
    private var time: Long? = null

    fun enter(cell: GuideSlot, initial: Long): Long {
        val previous = time ?: initial
        return (if (cell.contains(previous)) previous else cell.start).also { time = it }
    }
}

internal class GuideNavigation(
    g: BroadcastGuide,
    val anchor: Long,
    private val state: LazyListState,
    private val scope: CoroutineScope,
    private val cursor: GuideCursor,
    private val later: (String, Long) -> Unit,
) {
    private val hasNext = anchor + 2 * GuideQuery.WINDOW <= g.now + 21 * 86400L
    private val rows = g.channels.map { ch -> ch.slots(anchor) }
    private val ids = g.channels.map { it.id }
    private val requests = rows.map { row -> row.map { FocusRequester() } }
    private val initial = if (g.now in anchor until anchor + GuideQuery.WINDOW) g.now else anchor

    fun selection(): Pair<Int, GuideSlot> {
        val selected = cursor.focus
        val row = ids.indexOf(selected?.first).coerceAtLeast(0)
        val cells = rows[row]
        val slot = selected?.let { cells.getOrNull(it.second) }
        return row to (slot ?: cells.first { it.contains(initial) })
    }

    fun slots(row: Int) = rows[row]

    fun target(row: Int, index: Int): Modifier =
        Modifier.focusRequester(requests[row][index])
            .onFocusChanged {
                val target = ids[row] to index
                if (it.isFocused) {
                    cursor.enter(rows[row][index], initial)
                    cursor.focus = target
                } else if (cursor.focus == target) cursor.focus = null
            }
            .onPreviewKeyEvent { event ->
                if (event.key == Key.DirectionRight && index == rows[row].lastIndex && hasNext) {
                    if (event.type == KeyEventType.KeyDown && event.nativeKeyEvent.repeatCount == 0)
                        later(ids[row], anchor + GuideQuery.WINDOW)
                    return@onPreviewKeyEvent true
                }
                val next =
                    when (event.key) {
                        Key.DirectionUp -> row - 1
                        Key.DirectionDown -> row + 1
                        else -> return@onPreviewKeyEvent false
                    }
                if (event.type != KeyEventType.KeyDown || next !in rows.indices)
                    return@onPreviewKeyEvent false
                val time = cursor.enter(rows[row][index], initial)
                val slot = rows[next].indexOfFirst { it.contains(time) }
                if (slot < 0) return@onPreviewKeyEvent false
                val origin =
                    state.layoutInfo.visibleItemsInfo.firstOrNull { it.key == ids[row] }
                        ?: return@onPreviewKeyEvent false
                scope.launch {
                    if (state.layoutInfo.visibleItemsInfo.none { it.key == ids[next] }) {
                        state.scrollToItem(origin.index + next - row, -origin.offset)
                        withFrameNanos {}
                    }
                    // A provider refresh can remove the far end of the page.
                    runCatching { requests[next][slot].requestFocus() }
                }
                true
            }
}

@Composable
internal fun TimeScale(g: BroadcastGuide, nav: GuideNavigation, tv: Boolean) {
    val c = MaterialTheme.colorScheme
    val anchor = nav.anchor
    Column(Modifier.fillMaxWidth().background(c.background)) {
        if (tv) {
            val (row, cell) = nav.selection()
            val show = cell.programmes.singleOrNull()
            val start = clock(show?.start ?: cell.start, "HH:mm")
            val end =
                show?.let { endTime(it.start, it.end, it.end_inferred) } ?: clock(cell.end, "HH:mm")
            val title =
                show?.label
                    ?: if (cell.programmes.isEmpty()) "No listings"
                    else
                        cell.programmes.joinToString("  ·  ", limit = 3, truncated = "…") {
                            it.title
                        }
            Row(
                verticalAlignment = Alignment.CenterVertically,
                modifier = Modifier.padding(vertical = 4.dp),
            ) {
                Text(
                    g.channels[row].label,
                    Modifier.width(rail).padding(end = 10.dp),
                    style = MaterialTheme.typography.titleMedium,
                    color = c.onSurfaceVariant,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                )
                Text(
                    buildAnnotatedString {
                        withStyle(SpanStyle(color = c.primary)) {
                            append(start + " – " + end + "    ")
                        }
                        append(title)
                    },
                    style = MaterialTheme.typography.titleLarge,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                    color = c.onSurface,
                )
            }
        }
        Row(
            Modifier.fillMaxWidth().padding(vertical = 4.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            Text(
                if (g.total == 1) "1 channel" else g.total.toString() + " channels",
                Modifier.width(rail),
                style = MaterialTheme.typography.labelLarge,
                color = c.onSurfaceVariant,
            )
            val x = (g.now - anchor).toFloat() / GuideQuery.WINDOW
            Row(
                Modifier.weight(1f).drawWithContent {
                    drawContent()
                    if (x >= 0f && x < 1f) {
                        val tip = Offset(size.width * x, size.height - 4.dp.toPx())
                        drawCircle(c.primary, 3.dp.toPx(), tip)
                    }
                }
            ) {
                repeat(4) { n ->
                    Column(Modifier.weight(1f)) {
                        Text(
                            clock(anchor + n * 1800L, "HH:mm"),
                            Modifier.padding(start = 4.dp, bottom = 6.dp),
                            style = MaterialTheme.typography.labelLarge,
                            color = c.onSurfaceVariant,
                        )
                        HorizontalDivider(
                            Modifier.fillMaxWidth().padding(end = 4.dp),
                            color = c.outlineVariant,
                        )
                    }
                }
            }
        }
    }
}

@Composable
internal fun GuideRow(
    b: Browser,
    g: BroadcastGuide,
    row: Int,
    nav: GuideNavigation?,
    tv: Boolean,
    restore: FocusRequester,
) {
    val ch = g.channels[row]
    val search = b.query.query.isNotEmpty()
    val fixed = b.query.start != null
    val compactNow = !search && !fixed
    val cells = nav?.slots(row)
    val shows =
        if (compactNow) listOfNotNull(ch.nowAt(g.now), ch.nextAfter(g.now))
        else ch.programmes.filter { it.end > g.start }.take(3)
    val more =
        if (cells == null)
            ch.programmes.count { it.end > if (compactNow) g.now else g.start } - shows.size
        else 0
    val picked = b.guideSelection?.takeIf { it.channel == ch.id }
    val slot = cells?.firstOrNull { cell ->
        picked?.time?.let(cell::contains) == true || cell.programmes.any { it.id == picked?.airing }
    }
    val target = picked?.airing?.takeIf { id -> cells == null && shows.any { it.id == id } }
    fun restoreAt(id: String?) =
        if (tv && slot == null && picked != null && target == id) Modifier.focusRequester(restore)
        else Modifier
    val station: @Composable (Modifier) -> Unit = { modifier ->
        Row(
            modifier,
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(6.dp),
        ) {
            TextButton(
                { b.details(ch) },
                Modifier.weight(1f).then(restoreAt(null)).channelFocus(),
                shape = RoundedCornerShape(8.dp),
                contentPadding = PaddingValues(vertical = 4.dp),
            ) {
                Row(
                    Modifier.fillMaxWidth(),
                    horizontalArrangement = Arrangement.spacedBy(10.dp),
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    ChannelCover(ch.name, Modifier.size(42.dp))
                    Column {
                        Text(
                            ch.name,
                            style = MaterialTheme.typography.titleMedium,
                            color = MaterialTheme.colorScheme.onSurface,
                            maxLines = if (nav == null) 2 else 1,
                            overflow = TextOverflow.Ellipsis,
                        )
                        val note =
                            listOfNotNull(
                                    "★".takeIf { ch.favourite },
                                    ch.number.takeIf { it.isNotBlank() }?.let { "CH " + it },
                                    when {
                                        ch.hidden -> "Hidden"
                                        more > 0 -> "+" + more + " more"
                                        g.sources.size > 1 ->
                                            g.sources.find { it.id == ch.source }?.name
                                        else -> ch.group
                                    },
                                )
                                .joinToString("  ·  ")
                        Text(
                            note.ifEmpty { "Channel schedule" },
                            style = MaterialTheme.typography.labelMedium,
                            color =
                                if (ch.favourite) MaterialTheme.colorScheme.primary
                                else MaterialTheme.colorScheme.onSurfaceVariant,
                            maxLines = 1,
                            overflow = TextOverflow.Ellipsis,
                        )
                    }
                }
            }
            OutlinedButton(
                { b.open(Tune(channel = ch.id), ch.name) },
                enabled = !b.busy,
                modifier =
                    Modifier.channelFocus().semantics {
                        contentDescription = "Watch " + ch.name + " live"
                    },
                contentPadding = PaddingValues(horizontal = 12.dp, vertical = 8.dp),
            ) {
                Text("Watch")
            }
        }
    }
    val canRecord = !b.readOnly && g.sources.find { it.id == ch.source }?.can_record == true
    if (nav != null && cells != null) {
        val c = MaterialTheme.colorScheme
        val x = (g.now - nav.anchor).toFloat() / GuideQuery.WINDOW
        Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically) {
            station(Modifier.width(rail).padding(end = 10.dp))
            Row(
                Modifier.weight(1f).heightIn(min = 76.dp).drawWithContent {
                    drawContent()
                    if (x >= 0f && x < 1f) {
                        // Break the playhead at the copy, keeping every title legible.
                        val at = size.width * x
                        drawLine(c.primary, Offset(at, 0f), Offset(at, 7.dp.toPx()), 2.dp.toPx())
                        drawLine(
                            c.primary,
                            Offset(at, size.height - 7.dp.toPx()),
                            Offset(at, size.height),
                            2.dp.toPx(),
                        )
                    }
                }
            ) {
                cells.forEachIndexed { index, cell ->
                    val show = cell.programmes.singleOrNull()
                    val modifier =
                        Modifier.weight(cell.span.toFloat())
                            .padding(end = 4.dp)
                            .then(nav.target(row, index))
                            .then(
                                if (tv && slot === cell) Modifier.focusRequester(restore)
                                else Modifier
                            )
                    val width = cell.span
                    if (show != null)
                        AiringCard(
                            show,
                            b.planned[show.id],
                            g.now,
                            modifier,
                            wide = true,
                            span = width,
                        ) {
                            b.details(ch, show)
                        }
                    else {
                        val multiple = cell.programmes.isNotEmpty()
                        val offerTimer = canRecord && !multiple && cell.end > g.now && width >= 1200
                        Card(
                            onClick = {
                                if (offerTimer) b.timerAt(ch, cell.start) else b.details(ch)
                            },
                            shape = RoundedCornerShape(8.dp),
                            modifier = modifier.channelFocus(),
                            colors =
                                CardDefaults.cardColors(
                                    containerColor =
                                        if (multiple) c.surfaceContainerHigh
                                        else c.surfaceVariant.copy(alpha = .35f),
                                    contentColor = c.onSurfaceVariant,
                                ),
                        ) {
                            Column(
                                Modifier.fillMaxWidth()
                                    .heightIn(min = 76.dp)
                                    .padding(if (width < 675) 3.dp else 10.dp),
                                verticalArrangement = Arrangement.Center,
                            ) {
                                Text(
                                    when {
                                        multiple ->
                                            cell.programmes.size.toString() +
                                                if (width < 990) " shows" else " programmes"
                                        width < 1200 -> "Gap"
                                        offerTimer && cells.size == 1 -> "No listings  ·  Set timer"
                                        offerTimer -> "Gap  ·  Set timer"
                                        else -> "No listings"
                                    },
                                    maxLines = 1,
                                    overflow = TextOverflow.Ellipsis,
                                    style = MaterialTheme.typography.labelLarge,
                                )
                                if (width > 1200 && (multiple || cells.size > 1))
                                    Text(
                                        clock(cell.start, "HH:mm") +
                                            " – " +
                                            clock(cell.end, "HH:mm"),
                                        style = MaterialTheme.typography.labelMedium,
                                        maxLines = 1,
                                        overflow = TextOverflow.Ellipsis,
                                    )
                            }
                        }
                    }
                }
            }
        }
    } else {
        Column(verticalArrangement = Arrangement.spacedBy(4.dp)) {
            station(Modifier.fillMaxWidth())
            if (shows.isEmpty() || (compactNow && ch.nowAt(g.now) == null)) {
                val timer = canRecord && (compactNow || g.end > g.now)
                OutlinedButton(
                    {
                        if (timer) b.timerAt(ch, if (compactNow) g.now else g.start)
                        else b.details(ch)
                    },
                    modifier = Modifier.fillMaxWidth().channelFocus(),
                ) {
                    Text(
                        (if (compactNow) "No listing now" else "No listings") +
                            if (timer) "  ·  Set timer" else "  ·  Channel schedule"
                    )
                }
            }
            shows.forEach { p ->
                AiringCard(
                    p,
                    b.planned[p.id],
                    g.now,
                    Modifier.fillMaxWidth().then(restoreAt(p.id)),
                    next = compactNow && p.start > g.now,
                ) {
                    b.details(ch, p)
                }
            }
        }
    }
}

@Composable
internal fun AiringCard(
    p: Airing,
    scheduled: Recording?,
    now: Long,
    modifier: Modifier,
    wide: Boolean = false,
    span: Long = GuideQuery.WINDOW,
    next: Boolean = false,
    select: () -> Unit,
) {
    val on = now in p.start until p.end
    val colors = MaterialTheme.colorScheme
    val narrow = wide && span < 1320
    val tint = if (on) colors.primaryContainer else colors.surfaceContainer
    val state =
        when (scheduled?.status) {
            null -> null
            "upcoming" -> "Scheduled"
            else -> status(scheduled.status)
        }
    val at =
        clock(
            p.start,
            if (!wide && localDay(p.start) != localDay(now)) "EEE d MMM HH:mm" else "HH:mm",
        )
    val time =
        if (narrow) at
        else
            at +
                " – " +
                (if (wide) (if (p.end_inferred) "≈" else "") + clock(p.end, "HH:mm")
                else endTime(p.start, p.end, p.end_inferred))
    val tag =
        when {
            on -> "NOW"
            next -> "NEXT"
            p.new == true -> "NEW"
            else -> null
        }
    Card(
        onClick = select,
        modifier = modifier.channelFocus(),
        shape = RoundedCornerShape(if (wide) 8.dp else 10.dp),
        colors = CardDefaults.cardColors(containerColor = tint, contentColor = colors.onSurface),
    ) {
        Column(
            Modifier.fillMaxWidth()
                .then(if (wide) Modifier.heightIn(min = 76.dp) else Modifier)
                .drawWithContent {
                    drawContent()
                    if (on && !wide && !p.end_inferred) {
                        val fraction =
                            ((now - p.start).toFloat() / (p.end - p.start)).coerceIn(0f, 1f)
                        val y = size.height - 1.5.dp.toPx()
                        drawLine(
                            colors.primary.copy(alpha = .18f),
                            Offset(0f, y),
                            Offset(size.width, y),
                            3.dp.toPx(),
                        )
                        drawLine(
                            colors.primary,
                            Offset(0f, y),
                            Offset(size.width * fraction, y),
                            3.dp.toPx(),
                        )
                    }
                }
                .padding(
                    horizontal = if (narrow) 6.dp else 12.dp,
                    vertical = if (wide) 10.dp else 8.dp,
                ),
            verticalArrangement = Arrangement.spacedBy(3.dp, Alignment.CenterVertically),
        ) {
            Text(
                listOfNotNull(state, tag?.takeUnless { narrow || state != null }, time)
                    .joinToString("   "),
                style = MaterialTheme.typography.labelLarge,
                maxLines = if (wide) 1 else 2,
                overflow = TextOverflow.Ellipsis,
                color =
                    when {
                        scheduled?.status == "conflict" -> colors.error
                        on || p.new == true || state != null -> colors.primary
                        else -> colors.onSurfaceVariant
                    },
            )
            Text(
                p.label,
                style = MaterialTheme.typography.titleMedium,
                fontWeight = FontWeight.SemiBold,
                maxLines = if (wide) 1 else 2,
                overflow = TextOverflow.Ellipsis,
            )
        }
    }
}
