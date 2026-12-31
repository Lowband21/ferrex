@file:OptIn(androidx.compose.foundation.layout.ExperimentalLayoutApi::class)

package com.ferrex.android.ui.broadcast

import androidx.compose.foundation.background
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.LazyListScope
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import com.ferrex.android.core.broadcast.*
import com.ferrex.android.core.broadcast.Recording
import com.ferrex.android.ui.channels.channelFocus

private fun ListFilter.accepts(job: Recording): Boolean =
    when (this) {
        ListFilter.Attention ->
            !job.shared &&
                (includes(job.status) ||
                    (job.problem != null && job.status != "deleted" && job.status != "cancelled"))
        ListFilter.Saved -> job.playable
        else -> includes(job.status)
    }

private fun Recording.badge() =
    when {
        shared -> "Shared"
        permanent -> "In library"
        protected -> "Protected"
        else -> null
    }

internal fun durationClock(ms: Long): String {
    val s = ms.coerceAtLeast(0) / 1000
    return if (s >= 3600) "%d:%02d:%02d".format(s / 3600, s / 60 % 60, s % 60)
    else "%d:%02d".format(s / 60, s % 60)
}

internal fun WatchEdition?.action(job: Recording) =
    when {
        job.media == null -> "Watch from beginning"
        this?.resume == true -> "Resume at " + durationClock(position_ms)
        this?.watched == true -> "Watch again"
        else -> "Play recording"
    }

internal fun Browser.playJob(job: Recording, play: PlayRecorded) {
    if (!job.playable) return
    if (job.media != null) watch(job.media, play)
    else open(Tune(recording = job.id), job.programme.title)
}

private fun genreLabel(kind: String) =
    when (kind) {
        "film" -> "Films"
        "sport" -> "Sports"
        else -> status(kind)
    }

@Composable
private fun ProgrammeTile(
    b: Browser,
    entry: WatchCard,
    play: PlayRecorded,
    restore: Modifier,
    compact: Boolean,
) {
    val job = entry.lead
    val progress = entry.progress
    val c = MaterialTheme.colorScheme
    Card(
        modifier = Modifier.fillMaxWidth(),
        shape = RoundedCornerShape(12.dp),
        colors =
            CardDefaults.cardColors(
                containerColor = c.surfaceContainer,
                contentColor = c.onSurface,
            ),
    ) {
        Card(
            onClick = { b.inspect(job) },
            modifier = Modifier.fillMaxWidth().channelFocus(),
            shape = RoundedCornerShape(12.dp),
            colors =
                CardDefaults.cardColors(
                    containerColor = c.surfaceContainer,
                    contentColor = c.onSurface,
                ),
        ) {
            if (compact && job.media == null) {
                Row(
                    Modifier.fillMaxWidth().padding(start = 14.dp, end = 14.dp, top = 12.dp),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(12.dp),
                ) {
                    BroadcastArt(job.programme, Modifier.width(82.dp).aspectRatio(16f / 9f))
                    Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(3.dp)) {
                        Text(
                            status(job.status),
                            style = MaterialTheme.typography.labelLarge,
                            color = c.primary,
                        )
                        Text(
                            if (job.status == "recording")
                                "Until " + endTime(job.start, job.end, false)
                            else "Saving this recording",
                            style = MaterialTheme.typography.bodyMedium,
                            color = c.onSurfaceVariant,
                        )
                    }
                }
            } else
                Box(Modifier.fillMaxWidth()) {
                    BroadcastArt(job.programme, Modifier.fillMaxWidth().aspectRatio(16f / 9f))
                    if (job.status != "completed" || progress?.watched == true || entry.count > 1) {
                        val tag =
                            when {
                                job.status == "recording" ->
                                    "Recording now · Until " + endTime(job.start, job.end, false)
                                job.status != "completed" -> status(job.status)
                                entry.count > 1 -> entry.count.toString() + " episodes"
                                else -> "Watched"
                            }
                        Text(
                            tag,
                            Modifier.align(Alignment.TopStart)
                                .padding(10.dp)
                                .background(
                                    c.background.copy(alpha = .9f),
                                    MaterialTheme.shapes.small,
                                )
                                .padding(horizontal = 9.dp, vertical = 4.dp),
                            style = MaterialTheme.typography.labelLarge,
                        )
                    }
                    if (progress?.resume == true && job.duration_ms > 0)
                        LinearProgressIndicator(
                            progress = {
                                (progress.position_ms.toFloat() / job.duration_ms).coerceIn(0f, 1f)
                            },
                            modifier = Modifier.fillMaxWidth().align(Alignment.BottomCenter),
                            trackColor = c.background.copy(alpha = .54f),
                        )
                }
            Column(
                Modifier.padding(horizontal = 14.dp, vertical = 10.dp),
                verticalArrangement = Arrangement.spacedBy(4.dp),
            ) {
                Text(
                    job.programme.label,
                    maxLines = 2,
                    overflow = TextOverflow.Ellipsis,
                    style = MaterialTheme.typography.titleMedium,
                )
                Text(
                    listOfNotNull(job.station, clock(job.start, "d MMM  HH:mm"), job.badge())
                        .joinToString("  ·  "),
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                    style = MaterialTheme.typography.bodyMedium,
                    color = c.onSurfaceVariant,
                )
            }
        }
        FlowRow(
            Modifier.fillMaxWidth().padding(start = 10.dp, end = 10.dp, bottom = 10.dp),
            horizontalArrangement = Arrangement.spacedBy(6.dp),
        ) {
            Button(
                {
                    b.shelfSelection = job.id
                    b.playJob(job, play)
                },
                enabled = !b.busy,
                modifier =
                    restore.channelFocus().semantics {
                        contentDescription = progress.action(job) + " · " + job.programme.label
                    },
                colors = broadcastPlayColors(),
                contentPadding = PaddingValues(horizontal = 14.dp, vertical = 8.dp),
            ) {
                Text(progress.action(job))
            }
            val label = if (entry.count > 1) "Episodes" else "Details"
            TextButton(
                { b.inspect(job) },
                modifier =
                    Modifier.channelFocus().semantics {
                        contentDescription = label + " · " + job.programme.label
                    },
            ) {
                Text(label)
            }
        }
    }
}

@Composable
private fun StorageNote(r: BroadcastSchedule, showTrash: Boolean) {
    val disk = r.storage
    val c = MaterialTheme.colorScheme
    Column(Modifier.padding(vertical = 8.dp), verticalArrangement = Arrangement.spacedBy(6.dp)) {
        if (disk.problem != null) Text(disk.problem, color = c.error)
        Text(
            bytes(disk.used) +
                " of " +
                bytes(disk.quota) +
                " used  ·  " +
                bytes(disk.available) +
                " available",
            style = MaterialTheme.typography.bodyMedium,
            color = c.onSurfaceVariant,
        )
        if (disk.quota > 0)
            LinearProgressIndicator(
                progress = { (disk.used.toFloat() / disk.quota).coerceIn(0f, 1f) },
                modifier = Modifier.widthIn(max = 420.dp).fillMaxWidth(),
                color = if (disk.problem == null) c.primary else c.error,
            )
        if (showTrash)
            Text(
                "Trash is kept for " + disk.trash_hours + " hours.",
                style = MaterialTheme.typography.bodyMedium,
                color = c.onSurfaceVariant,
            )
    }
}

internal fun LazyListScope.recordings(
    b: Browser,
    r: BroadcastSchedule,
    columns: Int,
    card: FocusRequester,
    play: PlayRecorded,
) {
    val watch = b.filter == ListFilter.Saved
    val all = r.watchCards()
    val genres =
        if (watch)
            r.recordings.filter { it.playable }.map { it.programme.genre }.distinct().sorted()
        else emptyList()
    val category = b.category?.takeIf { genres.size > 1 && it in genres }
    val cards = if (category == null) all else r.watchCards(category)
    val selected = if (watch) emptyList() else r.recordings.filter { b.filter.accepts(it) }
    val counts =
        ListFilter.entries.associateWith { f ->
            if (f == ListFilter.Saved) all.size else r.recordings.count { f.accepts(it) }
        }
    item("views") {
        Column(verticalArrangement = Arrangement.spacedBy(6.dp)) {
            FlowRow(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                ListFilter.entries.forEach { f ->
                    val n = counts.getValue(f)
                    if (
                        n == 0 &&
                            f != b.filter &&
                            f in listOf(ListFilter.Attention, ListFilter.Trash)
                    )
                        return@forEach
                    FilterChip(
                        b.filter == f,
                        {
                            b.filter = f
                            b.category = null
                        },
                        {
                            Row(
                                verticalAlignment = Alignment.CenterVertically,
                                horizontalArrangement = Arrangement.spacedBy(6.dp),
                            ) {
                                Text(f.title)
                                if (n != 0)
                                    Text(
                                        n.toString(),
                                        style = MaterialTheme.typography.labelSmall,
                                        color =
                                            if (f == ListFilter.Attention)
                                                MaterialTheme.colorScheme.error
                                            else MaterialTheme.colorScheme.primary,
                                    )
                            }
                        },
                        modifier = Modifier.channelFocus(),
                    )
                }
            }
            if (genres.size > 1) {
                if (columns == 1) {
                    var menu by remember { mutableStateOf(false) }
                    Box {
                        TextButton({ menu = true }, modifier = Modifier.channelFocus()) {
                            Text((category?.let(::genreLabel) ?: "All programmes") + "  ▾")
                        }
                        DropdownMenu(menu, { menu = false }) {
                            listOf<String?>(null).plus(genres).forEach { kind ->
                                DropdownMenuItem(
                                    text = { Text(kind?.let(::genreLabel) ?: "All programmes") },
                                    onClick = {
                                        b.category = kind
                                        menu = false
                                    },
                                )
                            }
                        }
                    }
                } else
                    FlowRow(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                        FilterChip(
                            category == null,
                            { b.category = null },
                            { Text("All programmes") },
                            modifier = Modifier.channelFocus(),
                        )
                        for (genre in genres) FilterChip(
                            category == genre,
                            { b.category = genre },
                            { Text(genreLabel(genre)) },
                            modifier = Modifier.channelFocus(),
                        )
                    }
            }
            if (!watch || r.storage.problem != null) StorageNote(r, b.filter == ListFilter.Trash)
        }
    }
    if (if (watch) cards.isEmpty() else selected.isEmpty())
        item("empty") {
            Column(
                Modifier.padding(vertical = 16.dp),
                verticalArrangement = Arrangement.spacedBy(12.dp),
            ) {
                Text(
                    when (b.filter) {
                        ListFilter.All -> "No recordings yet."
                        ListFilter.Saved ->
                            "Your recordings will appear here as soon as they start."
                        ListFilter.Upcoming -> "Nothing scheduled yet."
                        ListFilter.Attention -> "No recording needs attention."
                        ListFilter.Trash -> "Trash is empty."
                    },
                    style = MaterialTheme.typography.titleMedium,
                )
                if (b.guide?.channels?.isNotEmpty() == true && b.filter != ListFilter.Trash)
                    Button({ b.select(BroadcastTab.Guide) }, modifier = Modifier.channelFocus()) {
                        Text("Browse Live TV")
                    }
            }
        }
    if (watch) {
        items(cards.chunked(columns), key = { it.first().lead.id }) { chunk ->
            Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(16.dp)) {
                for (entry in chunk) Box(Modifier.weight(1f)) {
                    val focus =
                        if (b.shelfSelection == entry.lead.id) Modifier.focusRequester(card)
                        else Modifier
                    ProgrammeTile(b, entry, play, focus, compact = columns == 1)
                }
                repeat(columns - chunk.size) { Spacer(Modifier.weight(1f)) }
            }
        }
        if (r.storage.problem == null) item("storage") { StorageNote(r, false) }
    } else
        items(selected, key = { it.id }) { job ->
            val focus = if (b.shelfSelection == job.id) Modifier.focusRequester(card) else Modifier
            Card(
                onClick = { b.inspect(job) },
                modifier = Modifier.fillMaxWidth().then(focus).channelFocus(),
            ) {
                Row(
                    Modifier.padding(12.dp),
                    horizontalArrangement = Arrangement.spacedBy(16.dp),
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    if (columns > 1)
                        BroadcastArt(job.programme, Modifier.width(138.dp).aspectRatio(16f / 9f))
                    Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(5.dp)) {
                        Text(
                            listOfNotNull(
                                    status(job.status),
                                    job.badge(),
                                    job.station,
                                    clock(job.start),
                                )
                                .joinToString("   ·   "),
                            color = MaterialTheme.colorScheme.primary,
                            style = MaterialTheme.typography.labelLarge,
                        )
                        Text(job.programme.label, style = MaterialTheme.typography.titleMedium)
                        job.problem?.let { Text(it, color = MaterialTheme.colorScheme.error) }
                        job.recover_until?.let { Text("Recoverable until " + clock(it)) }
                    }
                }
            }
        }
}
