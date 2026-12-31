@file:OptIn(androidx.compose.foundation.layout.ExperimentalLayoutApi::class)

package com.ferrex.android.ui.broadcast

import androidx.compose.foundation.layout.*
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.Search
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.platform.LocalSoftwareKeyboardController
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import com.ferrex.android.core.broadcast.*
import com.ferrex.android.core.broadcast.Recording
import com.ferrex.android.ui.channels.channelFocus
import kotlinx.coroutines.*
import kotlinx.serialization.json.*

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
        b.refresh(q.copy(query = b.term.trim(), offset = 0))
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
                                if (q.query.isNotEmpty()) b.refresh(q.copy(query = "", offset = 0))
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
    val range =
        if (q.start == null && q.query.isEmpty()) clock(g.now)
        else
            clock(g.start) +
                " – " +
                clock(
                    g.end,
                    if (localDay(g.start) != localDay(g.end)) "EEE d MMM  HH:mm" else "HH:mm",
                )
    val sources =
        g.sources.joinToString("     ·     ") { source ->
            source.name +
                "  " +
                when (val limit = source.streams) {
                    null -> source.in_use.toString() + " in use"
                    0 -> if (g.initializing && source.problem == null) "Loading…" else "Unavailable"
                    else -> source.in_use.toString() + "/" + limit + " in use"
                }
        }
    val capacity: @Composable () -> Unit = {
        Text(
            sources,
            style = MaterialTheme.typography.bodyMedium,
            color = MaterialTheme.colorScheme.onSurfaceVariant,
        )
    }
    if (compact)
        FlowRow(horizontalArrangement = Arrangement.spacedBy(12.dp)) {
            Text(range, style = MaterialTheme.typography.titleMedium)
            Box(Modifier.align(Alignment.CenterVertically)) { capacity() }
        }
    FlowRow(horizontalArrangement = Arrangement.spacedBy(6.dp)) {
        if (!compact)
            Text(
                range,
                Modifier.padding(vertical = 12.dp, horizontal = 4.dp),
                style = MaterialTheme.typography.titleMedium,
            )
        FilterChip(
            q.start == null,
            { b.refresh(q.copy(start = null, offset = 0)) },
            { Text("Now") },
            modifier = Modifier.channelFocus(),
        )
        for ((label, seconds) in
            listOf(
                "−1 day" to -86400,
                "Earlier" to -14400,
                "Later" to 14400,
                "+1 day" to 86400,
            )) {
            val start = g.shifted(seconds)
            if (start >= g.now - 86300 && start + 14400 <= g.now + 21 * 86400)
                OutlinedButton(
                    { b.refresh(q.copy(start = start, offset = 0)) },
                    modifier = Modifier.channelFocus(),
                    contentPadding =
                        if (compact) PaddingValues(horizontal = 8.dp)
                        else ButtonDefaults.ContentPadding,
                ) {
                    Text(label)
                }
        }
    }
    if (!compact) capacity()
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

@Composable
internal fun GuideRow(
    b: Browser,
    g: BroadcastGuide,
    ch: Station,
    tv: Boolean,
    restore: FocusRequester,
) {
    BoxWithConstraints(Modifier.fillMaxWidth()) {
        val width = maxWidth
        val wide = width >= 780.dp
        val count =
            when {
                wide && width >= 1100.dp -> 4
                wide && width >= 870.dp -> 3
                width < 300.dp -> 1
                else -> 2
            }
        val available =
            ch.programmes.filter { it.end > if (b.query.start == null) g.now else g.start }
        val shows = available.take(count)
        val picked = b.guideSelection?.takeIf { it.first == ch.id }
        val restoreAiring = picked?.second?.takeIf { id -> shows.any { it.id == id } }
        val channelFocus =
            if (tv && picked != null && restoreAiring == null) Modifier.focusRequester(restore)
            else Modifier
        val source = g.sources.firstOrNull { it.id == ch.source }
        val secondary =
            when {
                ch.hidden -> "Hidden"
                g.sources.size > 1 -> source?.name
                available.size > shows.size ->
                    "Schedule  ·  +" + (available.size - shows.size) + " more"
                else -> ch.group ?: "Schedule"
            }
        val station: @Composable (Modifier) -> Unit = { modifier ->
            TextButton(
                { b.details(ch) },
                modifier.then(channelFocus).channelFocus(),
                contentPadding = PaddingValues(horizontal = 8.dp, vertical = 6.dp),
            ) {
                Column(Modifier.fillMaxWidth()) {
                    Text(
                        ch.label,
                        style = MaterialTheme.typography.titleMedium,
                        fontWeight = FontWeight.SemiBold,
                        maxLines = 2,
                        overflow = TextOverflow.Ellipsis,
                    )
                    secondary?.let {
                        Text(
                            it,
                            style = MaterialTheme.typography.labelMedium,
                            color = MaterialTheme.colorScheme.onSurfaceVariant,
                            maxLines = 1,
                            overflow = TextOverflow.Ellipsis,
                        )
                    }
                }
            }
        }
        val watch: @Composable () -> Unit = {
            OutlinedButton(
                { b.open(Tune(channel = ch.id), ch.name) },
                enabled = !b.busy,
                modifier = Modifier.channelFocus(),
                contentPadding = PaddingValues(horizontal = 14.dp, vertical = 8.dp),
            ) {
                Text("Watch")
            }
        }
        val programmes: @Composable (Modifier) -> Unit = { modifier ->
            if (shows.isEmpty())
                OutlinedButton({ b.details(ch) }, modifier = modifier.channelFocus()) {
                    Text("No guide information  ·  Set timer")
                }
            else
                Row(
                    modifier.height(IntrinsicSize.Min),
                    horizontalArrangement = Arrangement.spacedBy(8.dp),
                ) {
                    shows.forEach { p ->
                        val target =
                            if (tv && restoreAiring == p.id) Modifier.focusRequester(restore)
                            else Modifier
                        AiringCard(
                            p,
                            b.planned[p.id],
                            g.now,
                            Modifier.weight(1f).fillMaxHeight().then(target),
                        ) {
                            b.details(ch, p)
                        }
                    }
                }
        }
        if (wide) {
            Row(
                Modifier.fillMaxWidth(),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(10.dp),
            ) {
                station(Modifier.width(if (tv) 176.dp else 154.dp))
                watch()
                programmes(Modifier.weight(1f))
            }
        } else {
            Column(verticalArrangement = Arrangement.spacedBy(4.dp)) {
                Row(
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(8.dp),
                ) {
                    station(Modifier.weight(1f))
                    watch()
                }
                programmes(Modifier.fillMaxWidth())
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
    select: () -> Unit,
) {
    val on = p.start <= now && now < p.end
    Card(
        onClick = select,
        modifier = modifier.channelFocus(),
        colors =
            CardDefaults.cardColors(
                containerColor =
                    if (on) MaterialTheme.colorScheme.primaryContainer
                    else MaterialTheme.colorScheme.surfaceContainer,
                contentColor = MaterialTheme.colorScheme.onSurface,
            ),
    ) {
        Column(Modifier.padding(12.dp), verticalArrangement = Arrangement.spacedBy(4.dp)) {
            Text(
                (if (on) "NOW  " else if (p.new == true) "NEW  " else "") +
                    clock(
                        p.start,
                        if (localDay(p.start) != localDay(now)) "EEE HH:mm" else "HH:mm",
                    ) +
                    " – " +
                    clock(p.end, "HH:mm"),
                style = MaterialTheme.typography.labelLarge,
                color =
                    if (on || p.new == true) MaterialTheme.colorScheme.primary
                    else MaterialTheme.colorScheme.onSurfaceVariant,
            )
            if (scheduled != null)
                Text(
                    if (scheduled.status == "upcoming") "Scheduled" else status(scheduled.status),
                    style = MaterialTheme.typography.labelLarge,
                    fontWeight = FontWeight.Bold,
                    color =
                        if (scheduled.status == "conflict") MaterialTheme.colorScheme.error
                        else LocalContentColor.current,
                )
            Text(
                p.label,
                style = MaterialTheme.typography.titleMedium,
                maxLines = 2,
                minLines = 2,
                overflow = TextOverflow.Ellipsis,
            )
            if (on)
                LinearProgressIndicator(
                    progress = { ((now - p.start).toFloat() / (p.end - p.start)).coerceIn(0f, 1f) },
                    modifier = Modifier.fillMaxWidth(),
                )
        }
    }
}
