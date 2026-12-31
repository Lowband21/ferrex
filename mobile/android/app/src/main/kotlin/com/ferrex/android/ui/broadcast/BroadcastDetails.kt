@file:OptIn(androidx.compose.foundation.layout.ExperimentalLayoutApi::class)

package com.ferrex.android.ui.broadcast

import androidx.compose.foundation.layout.*
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Modifier
import androidx.compose.ui.unit.dp
import com.ferrex.android.core.broadcast.*
import com.ferrex.android.core.broadcast.Recording
import com.ferrex.android.ui.channels.channelFocus
import kotlinx.coroutines.*
import kotlinx.serialization.json.*

@Composable
private fun Description(p: Airing) {
    Text(p.label, style = MaterialTheme.typography.headlineSmall)
    Text(
        (listOf(clock(p.start) + " – " + clock(p.end, "HH:mm")) + p.categories.take(3))
            .joinToString("   ·   ")
    )
    p.description?.let { Text(it) }
}

@Composable
internal fun StationPage(b: Browser, ch: Station, p: Airing?) {
    val g = b.guide ?: return
    val source = g.sources.find { it.id == ch.source }
    Column(verticalArrangement = Arrangement.spacedBy(10.dp)) {
        Text(ch.label, style = MaterialTheme.typography.titleLarge)
        if (p != null) Description(p)
        FlowRow(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            Button(
                { b.open(Tune(channel = ch.id), ch.name) },
                enabled = !b.busy,
                modifier = Modifier.channelFocus(),
            ) {
                Text("Watch live")
            }
            if (source?.can_record == true) {
                if (p != null) {
                    val job = b.planned[p.id]
                    if (job != null) {
                        OutlinedButton(
                            { b.recording = job.id },
                            modifier = Modifier.channelFocus(),
                        ) {
                            Text(
                                if (job.status == "upcoming") "Scheduled · Options"
                                else status(job.status) + " · Options"
                            )
                        }
                        if (job.status == "recording")
                            OutlinedButton(
                                { b.open(Tune(recording = job.id), job.programme.title) },
                                enabled = !b.busy,
                                modifier = Modifier.channelFocus(),
                            ) {
                                Text("Watch from beginning")
                            }
                    } else if (p.end > g.now)
                        OutlinedButton(
                            { b.plan(ch, p, "programme") },
                            modifier = Modifier.channelFocus(),
                        ) {
                            Text("Record programme")
                        }
                    if (p.genre != "film")
                        OutlinedButton(
                            { b.plan(ch, p, "series") },
                            modifier = Modifier.channelFocus(),
                        ) {
                            Text("Record series")
                        }
                }
                OutlinedButton({ b.plan(ch, null, "now") }, modifier = Modifier.channelFocus()) {
                    Text("Record now")
                }
                OutlinedButton({ b.plan(ch, null, "timer") }, modifier = Modifier.channelFocus()) {
                    Text("Set timer")
                }
            }
        }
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
internal fun RecordingPage(b: Browser, job: Recording, play: PlayRecorded) {
    val r = b.schedule ?: return
    Column(verticalArrangement = Arrangement.spacedBy(12.dp)) {
        Text(
            status(job.status) + "   ·   " + job.station + "   ·   " + bytes(job.bytes),
            color = MaterialTheme.colorScheme.primary,
        )
        Description(job.programme)
        job.problem?.let { Text(it, color = MaterialTheme.colorScheme.error) }
        if (job.status == "conflict") {
            r.rules
                .firstOrNull { it.id == job.rule }
                ?.let { rule ->
                    Text(
                        "Priority " +
                            rule.options.priority +
                            "  ·  Reserved " +
                            clock(job.start) +
                            " – " +
                            clock(job.end, "HH:mm")
                    )
                }
            for (other in r.recordings.filter { it.id in job.overlaps }) {
                val note =
                    other.programme.title +
                        "  ·  " +
                        other.station +
                        "  ·  " +
                        clock(other.start) +
                        " – " +
                        clock(other.end, "HH:mm")
                if (other.status == "recording") Text("Recording now  ·  " + note)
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
                "Check the episode before booking. To record another copy, choose Allow repeats.",
                style = MaterialTheme.typography.bodySmall,
            )
        }
        val media = job.media
        if (job.recover_until != null) {
            Text("Recoverable until " + clock(job.recover_until))
            Button(
                { b.send(job.action("restore")) },
                enabled = !b.busy,
                modifier = Modifier.channelFocus(),
            ) {
                Text("Restore")
            }
            return@Column
        }
        FlowRow(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            if (media != null)
                Button(
                    { b.watch(media, play) },
                    enabled = !b.busy,
                    modifier = Modifier.channelFocus(),
                ) {
                    Text("Play recording")
                }
            if (job.shared) return@FlowRow
            if (job.status == "recording") {
                Button(
                    { b.open(Tune(recording = job.id), job.programme.title) },
                    enabled = !b.busy,
                    modifier = Modifier.channelFocus(),
                ) {
                    Text("Watch from beginning")
                }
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
            r.rules
                .find { it.id == job.rule }
                ?.let { rule ->
                    OutlinedButton({ b.edit(rule) }, modifier = Modifier.channelFocus()) {
                        Text(
                            if (job.status == "conflict") "Change priority or padding"
                            else "Recording options"
                        )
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
        if (job.shared) Text("Shared recording. Only the person who scheduled it can make changes.")
        else if (job.permanent) Text("This edition is permanently in your library.")
        else if (media != null) {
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
