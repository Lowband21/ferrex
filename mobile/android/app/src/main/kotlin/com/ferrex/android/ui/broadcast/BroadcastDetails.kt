@file:OptIn(androidx.compose.foundation.layout.ExperimentalLayoutApi::class)

package com.ferrex.android.ui.broadcast

import androidx.compose.foundation.layout.*
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.dp
import com.ferrex.android.core.broadcast.*
import com.ferrex.android.core.broadcast.Recording
import com.ferrex.android.ui.artwork.ChannelCover
import com.ferrex.android.ui.channels.channelFocus
import com.ferrex.android.ui.theme.ModernBrowseTheme
import kotlinx.coroutines.*
import kotlinx.serialization.json.*

private val Recording.padded: Boolean
    get() = start < programme.start || end > programme.end

private fun Recording.bookingTime() =
    clock(start) + " – " + endTime(start, end, false) + if (padded) " (with padding)" else ""

internal fun airingChoiceLabel(keep: String, skip: String): String {
    val title = keep.trim()
    return if (title.length in 1..16 && !title.equals(skip.trim(), ignoreCase = true))
        "Record " + title + " instead"
    else "Compare airings"
}

@Composable
internal fun broadcastPlayColors() =
    ButtonDefaults.buttonColors(
        containerColor = ModernBrowseTheme.PlayAction,
        contentColor = ModernBrowseTheme.Canvas,
    )

@Composable
private fun Description(p: Airing, station: String, moment: String) {
    val summary: @Composable () -> Unit = {
        Column(verticalArrangement = Arrangement.spacedBy(6.dp)) {
            Text(
                moment,
                style = MaterialTheme.typography.labelLarge,
                color = MaterialTheme.colorScheme.primary,
            )
            Text(p.title, style = MaterialTheme.typography.headlineSmall)
            Text(
                listOfNotNull(
                        if (p.genre == "other") "Programme" else status(p.genre),
                        if (p.season != null && p.episode != null) "S" + p.season + " E" + p.episode
                        else null,
                        p.subtitle?.takeUnless { it == p.title },
                        p.new?.let { if (it) "New" else "Repeat" },
                    )
                    .joinToString("  ·  "),
                style = MaterialTheme.typography.titleMedium,
            )
            Text(
                station +
                    "  ·  " +
                    clock(p.start) +
                    " – " +
                    endTime(p.start, p.end, p.end_inferred),
                style = MaterialTheme.typography.bodyMedium,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
            )
        }
    }
    BoxWithConstraints(Modifier.fillMaxWidth()) {
        val width = maxWidth
        if (width >= 600.dp)
            Row(
                Modifier.fillMaxWidth(),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(22.dp),
            ) {
                BroadcastArt(p, Modifier.width(minOf(width * .34f, 310.dp)).aspectRatio(16f / 9f))
                Box(Modifier.weight(1f)) { summary() }
            }
        else
            Column(verticalArrangement = Arrangement.spacedBy(14.dp)) {
                BroadcastArt(
                    p,
                    Modifier.fillMaxWidth().heightIn(max = 196.dp).aspectRatio(16f / 9f),
                )
                summary()
            }
    }
}

@Composable
private fun Synopsis(p: Airing) {
    p.description?.takeIf { it.isNotBlank() }?.let { Text(it, Modifier.widthIn(max = 820.dp)) }
    if (p.categories.isNotEmpty())
        Text(
            p.categories.take(4).joinToString("   ·   "),
            style = MaterialTheme.typography.bodyMedium,
            color = MaterialTheme.colorScheme.onSurfaceVariant,
        )
}

@Composable
internal fun StationPage(b: Browser, ch: Station, p: Airing?, primary: FocusRequester) {
    val g = b.guide ?: return
    val source = g.sources.find { it.id == ch.source }
    val canRecord = source?.can_record == true && !b.readOnly
    val on = p == null || g.now in p.start until p.end
    val job = p?.let { b.planned[it.id] }
    val current = ch.nowAt(g.now)
    val capture = if (p == null) b.schedule?.recordingOn(ch.id, current?.id) else null
    val same = capture != null && (current == null || current.id == capture.programme.id)
    val recording = job?.status == "recording"
    val booked =
        job != null && b.schedule?.rules?.any { it.id == job.rule && it.kind == "series" } == true
    val main =
        when {
            recording -> "start"
            on -> "watch"
            job != null -> "options"
            p.end <= g.now -> "search"
            canRecord -> "programme"
            else -> "station"
        }
    val focus =
        when (b.returnAction) {
            "programme" -> if (job == null) "programme" else "options"
            "series" -> if (booked) "options" else "series"
            "timer" -> if (canRecord) "timer" else main
            "now" -> if (same && !b.readOnly) "active" else if (canRecord) "now" else main
            else -> main
        }
    @Composable
    fun action(key: String, label: String, choose: () -> Unit) {
        val m = (if (key == focus) Modifier.focusRequester(primary) else Modifier).channelFocus()
        if (key == main) {
            val palette =
                if (key == "watch" || key == "start") broadcastPlayColors()
                else ButtonDefaults.buttonColors()
            Button(choose, enabled = !b.busy, modifier = m, colors = palette) { Text(label) }
        } else OutlinedButton(choose, enabled = !b.busy, modifier = m) { Text(label) }
    }
    Column(verticalArrangement = Arrangement.spacedBy(14.dp)) {
        if (p == null) {
            Row(
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(14.dp),
            ) {
                ChannelCover(ch.name, Modifier.size(72.dp))
                Column(verticalArrangement = Arrangement.spacedBy(4.dp)) {
                    Text(ch.label, style = MaterialTheme.typography.headlineSmall)
                    if (source != null) {
                        Text(
                            source.name + "  ·  " + source.usage(g.initializing),
                            color = MaterialTheme.colorScheme.onSurfaceVariant,
                        )
                    }
                }
            }
            if (current != null && !same) {
                Text("Now  ·  " + current.label, style = MaterialTheme.typography.titleMedium)
            }
            if (capture != null) {
                Text(
                    "Recording now  ·  " + capture.programme.label,
                    style = MaterialTheme.typography.titleMedium,
                    color = MaterialTheme.colorScheme.primary,
                )
            }
        } else {
            val moment =
                when {
                    on && p.end_inferred -> "On now"
                    on -> "On now  ·  " + ((p.end - g.now + 59) / 60) + " min left"
                    p.end <= g.now -> "Ended"
                    p.start - g.now < 3600 -> "In " + ((p.start - g.now + 59) / 60) + " min"
                    else -> "Upcoming"
                }
            Description(p, ch.label, moment)
            if (p.end_inferred)
                Text(
                    "The guide has no end time. Ferrex uses the next listing as an estimate. Use a timer to choose a different end.",
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
            job?.problem?.let { Text(it, color = MaterialTheme.colorScheme.error) }
        }
        FlowRow(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            if (job != null && recording)
                action("start", "Watch from beginning") {
                    b.open(Tune(recording = job.id), job.programme.title)
                }
            if (on) action("watch", "Watch live") { b.open(Tune(channel = ch.id), ch.name) }
            if (p == null) {
                if (capture != null) {
                    action("beginning", "Watch from beginning") {
                        b.open(Tune(recording = capture.id), capture.programme.title)
                    }
                    if (!b.readOnly) action("active", "Recording options") { b.inspect(capture) }
                }
                if (canRecord) {
                    if (!same) action("now", "Record now") { b.plan(ch, null, "now") }
                    action("timer", "Set timer") { b.plan(ch, null, "timer") }
                }
            } else {
                if (job != null) {
                    action(
                        "options",
                        when (job.status) {
                            "conflict" -> "Resolve conflict"
                            "upcoming" -> "Scheduled · Options"
                            "finalizing" -> "Finishing recording"
                            else -> "Recording options"
                        },
                    ) {
                        b.inspect(job)
                    }
                    if (recording && !b.readOnly)
                        action("stop", "Stop recording") {
                            b.confirmation =
                                "Stop now and keep the captured portion?" to job.action("cancel")
                        }
                } else if (p.end <= g.now)
                    action("search", "Find another showing") { b.showings(p.title) }
                else if (canRecord)
                    action("programme", "Record programme") { b.plan(ch, p, "programme") }
                if (canRecord && p.genre != "film" && !booked)
                    action("series", "Record series") { b.plan(ch, p, "series") }
                action("station", "Channel schedule") { b.details(ch) }
            }
        }
        if (
            p == null &&
                source?.streams != null &&
                source.streams > 0 &&
                source.in_use >= source.streams
        ) {
            Text(
                if (capture != null)
                    "Watch from the start without using another tuner or provider connection."
                else
                    "All streams are in use. If this channel won’t open, close a stream or try again later.",
                color = MaterialTheme.colorScheme.onSurfaceVariant,
            )
        }
        if (p != null) {
            Synopsis(p)
            return@Column
        }
        if (b.readOnly) return@Column
        FlowRow(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            FilterChip(
                ch.favourite,
                { b.send(ch.preference(favourite = !ch.favourite)) },
                { Text("Favourite") },
                modifier = Modifier.channelFocus(),
            )
            OutlinedButton(
                { b.send(ch.preference(hidden = !ch.hidden)) },
                modifier = Modifier.channelFocus(),
            ) {
                Text(if (ch.hidden) "Show channel" else "Hide channel")
            }
            if (ch.order != 1)
                OutlinedButton(
                    { b.send(ch.preference(order = 1)) },
                    modifier = Modifier.channelFocus(),
                ) {
                    Text("Move to top")
                }
            ch.order?.let { pin ->
                if (pin > 2)
                    OutlinedButton(
                        { b.send(ch.preference(order = pin - 1)) },
                        modifier = Modifier.channelFocus(),
                    ) {
                        Text("Move up")
                    }
                OutlinedButton(
                    { b.send(ch.preference(order = null)) },
                    modifier = Modifier.channelFocus(),
                ) {
                    Text("Pinned $pin · Reset order")
                }
            }
        }
    }
}

@Composable
internal fun RecordingPage(
    b: Browser,
    job: Recording,
    play: PlayRecorded,
    primary: FocusRequester,
) {
    val r = b.schedule ?: return
    Column(verticalArrangement = Arrangement.spacedBy(12.dp)) {
        val progress = r.progress(job.id)
        val rule = r.rules.find { it.id == job.rule }
        val focus = Modifier.focusRequester(primary).channelFocus()
        Description(
            job.programme,
            job.station,
            listOfNotNull(
                    status(job.status),
                    durationClock(job.duration_ms).takeIf { job.duration_ms > 0 },
                    bytes(job.bytes).takeIf { job.bytes > 0 },
                )
                .joinToString("   ·   "),
        )
        if (progress?.resume == true && job.duration_ms > 0)
            LinearProgressIndicator(
                progress = { (progress.position_ms.toFloat() / job.duration_ms).coerceIn(0f, 1f) },
                modifier = Modifier.widthIn(max = 620.dp).fillMaxWidth(),
            )
        job.problem?.let { Text(it, color = MaterialTheme.colorScheme.error) }
        if (job.status == "conflict") {
            val pairs = if (b.readOnly) emptyList() else r.alternatives(job)
            rule?.let { rule ->
                val slot = if (job.padded) job.bookingTime() else "No padding"
                Text("Priority " + rule.options.priority + "  ·  " + slot)
            }
            fun booking(item: Recording) =
                item.programme.label + "  ·  " + item.station + "  ·  " + item.bookingTime()
            pairs.forEachIndexed { index, (choice, other) ->
                val skip = booking(other)
                Card(Modifier.fillMaxWidth()) {
                    Column(
                        Modifier.padding(16.dp),
                        verticalArrangement = Arrangement.spacedBy(8.dp),
                    ) {
                        Column(verticalArrangement = Arrangement.spacedBy(4.dp)) {
                            Text(
                                "Would skip",
                                style = MaterialTheme.typography.labelLarge,
                                color = MaterialTheme.colorScheme.onSurfaceVariant,
                            )
                            Text(
                                other.programme.label,
                                style = MaterialTheme.typography.titleMedium,
                            )
                            Text(
                                other.station + "  ·  " + other.bookingTime(),
                                style = MaterialTheme.typography.bodyMedium,
                                color = MaterialTheme.colorScheme.onSurfaceVariant,
                            )
                        }
                        FlowRow(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                            Button(
                                {
                                    b.confirmation =
                                        ("Record " +
                                            booking(job) +
                                            "?\n\nSkip only this airing of " +
                                            skip +
                                            ". Both recording rules stay the same.") to
                                            choice.command()
                                },
                                modifier =
                                    (if (index == 0) focus else Modifier.channelFocus()).semantics {
                                        contentDescription =
                                            "Record " + booking(job) + " instead of " + skip
                                    },
                                enabled = !b.busy,
                            ) {
                                Text(airingChoiceLabel(job.programme.title, other.programme.title))
                            }
                            r.rules
                                .find { it.id == other.rule }
                                ?.let { otherRule ->
                                    OutlinedButton(
                                        { b.edit(otherRule) },
                                        modifier = Modifier.channelFocus(),
                                        enabled = !b.busy,
                                    ) {
                                        Text(
                                            "Edit other rule  ·  Priority " +
                                                otherRule.options.priority
                                        )
                                    }
                                }
                        }
                    }
                }
            }
            if (!b.readOnly && rule != null) {
                if (pairs.isEmpty())
                    Button({ b.edit(rule) }, modifier = focus, enabled = !b.busy) {
                        Text("Change priority or padding")
                    }
                else
                    OutlinedButton(
                        { b.edit(rule) },
                        modifier = Modifier.channelFocus(),
                        enabled = !b.busy,
                    ) {
                        Text("Change priority or padding")
                    }
            }
            for (other in r.recordings.filter { it.id in job.overlaps }) {
                if (pairs.any { it.second.id == other.id }) continue
                val note = booking(other)
                if (other.status == "recording") Text("Recording now  ·  " + note)
                else if (other.status == "upcoming" && b.readOnly)
                    Text("Also scheduled  ·  " + note)
                else if (other.status == "upcoming")
                    r.rules
                        .firstOrNull { it.id == other.rule }
                        ?.let { rule ->
                            OutlinedButton({ b.edit(rule) }, modifier = Modifier.channelFocus()) {
                                Text(
                                    "Also scheduled  ·  Priority " +
                                        rule.options.priority +
                                        "  ·  Edit rule\n" +
                                        note
                                )
                            }
                        }
            }
        }
        if (
            !job.shared &&
                !b.readOnly &&
                job.status in listOf("conflict", "failed", "partial") &&
                b.guide?.sources?.isNotEmpty() == true
        ) {
            OutlinedButton(
                { b.showings(job.programme.title) },
                enabled = !b.busy,
                modifier = Modifier.channelFocus(),
            ) {
                Text("Search guide for this title")
            }
            Text(
                "To book a second airing, turn on Allow repeats under More options.",
                style = MaterialTheme.typography.bodySmall,
            )
        }
        val media = job.media
        if (job.recover_until != null) {
            Text("Recoverable until " + clock(job.recover_until))
            if (b.readOnly) return@Column
            Button(
                { b.send(job.action("restore")) },
                enabled = !b.busy,
                modifier = focus,
            ) {
                Text("Restore")
            }
            return@Column
        }
        FlowRow(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            if (job.playable)
                Button(
                    { b.playJob(job, play) },
                    colors = broadcastPlayColors(),
                    enabled = !b.busy,
                    modifier = focus,
                ) {
                    Text(progress.action(job))
                }
            if (media != null && job.playable && progress?.resume == true) {
                OutlinedButton(
                    { b.watch(media, play, fromStart = true) },
                    enabled = !b.busy,
                    modifier = Modifier.channelFocus(),
                ) {
                    Text("Start over")
                }
            }
            if (job.shared || b.readOnly) return@FlowRow
            if (job.status == "recording") {
                OutlinedButton(
                    {
                        b.confirmation =
                            "Stop now and keep the captured portion?" to job.action("cancel")
                    },
                    modifier = Modifier.channelFocus(),
                ) {
                    Text("Stop recording")
                }
            }
            if (job.status in listOf("upcoming", "conflict"))
                OutlinedButton(
                    { b.confirmation = "Skip this airing?" to job.action("cancel") },
                    modifier = Modifier.channelFocus(),
                ) {
                    Text("Cancel this airing")
                }
            if (
                job.status in listOf("failed", "cancelled", "conflict") &&
                    (job.bytes > 0L || job.end > r.now)
            )
                OutlinedButton(
                    { b.send(job.action("retry")) },
                    modifier = Modifier.channelFocus(),
                ) {
                    Text("Retry")
                }
            rule
                ?.takeUnless { job.status == "conflict" }
                ?.let {
                    OutlinedButton(
                        { b.edit(rule) },
                        modifier = if (!job.playable) focus else Modifier.channelFocus(),
                    ) {
                        Text("Recording options")
                    }
                }
            if (!job.permanent) {
                FilterChip(
                    job.protected,
                    { b.send(job.action("protect")) },
                    { Text(if (job.protected) "Protected" else "Protect") },
                    modifier = Modifier.channelFocus(),
                )
                if (job.status in listOf("failed", "partial", "completed", "cancelled")) {
                    OutlinedButton(
                        {
                            b.confirmation =
                                "Move to trash for " + r.storage.trash_hours + " hours?" to
                                    job.action("delete")
                        },
                        modifier = Modifier.channelFocus(),
                    ) {
                        Text("Move to trash")
                    }
                }
            }
        }
        Synopsis(job.programme)
        val group = r.shelf.firstOrNull { g -> g.editions.any { it.id == job.id } }
        if (group != null && group.editions.size > 1) {
            Text("Other episodes", style = MaterialTheme.typography.titleLarge)
            val byId = r.recordings.associateBy { it.id }
            for (mark in group.editions) {
                if (mark.id == job.id) continue
                val other = byId[mark.id] ?: continue
                OutlinedButton({ b.inspect(other) }, modifier = Modifier.channelFocus()) {
                    Text(
                        other.programme.label +
                            "  ·  " +
                            when {
                                mark.watched -> "Watched"
                                mark.resume -> "Resume at " + durationClock(mark.position_ms)
                                else -> clock(other.start)
                            }
                    )
                }
            }
        }
        if (job.shared) Text("Shared recording. Only the person who scheduled it can make changes.")
        else if (job.permanent) Text("This edition is permanently in your library.")
        else if (media != null && !b.readOnly) {
            Text("Add to Library", style = MaterialTheme.typography.titleLarge)
            Text(
                "Protect keeps this item in Recordings. Filing it permanently keeps its history in the chosen library."
            )
            val choices =
                r.destinations.filter {
                    it.series == (media.series != null) && job.source in it.sources
                }
            if (choices.isEmpty())
                Text(
                    "No eligible library. Check the library type, who can watch it and whether you can add recordings."
                )
            choices.forEach { target ->
                OutlinedButton(
                    {
                        b.confirmation =
                            "Permanently keep this recording in " + target.name + "?" to
                                job.action("retain", target.id)
                    },
                    modifier = Modifier.channelFocus(),
                ) {
                    Text(target.name)
                }
            }
        }
    }
}
