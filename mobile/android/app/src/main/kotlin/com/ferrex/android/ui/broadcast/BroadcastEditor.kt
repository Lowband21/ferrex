@file:OptIn(androidx.compose.foundation.layout.ExperimentalLayoutApi::class)

package com.ferrex.android.ui.broadcast

import android.app.DatePickerDialog
import android.app.TimePickerDialog
import androidx.compose.foundation.layout.*
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.dp
import com.ferrex.android.core.broadcast.*
import com.ferrex.android.ui.channels.channelFocus
import java.time.Instant
import java.time.LocalDate
import java.time.LocalTime
import java.time.format.DateTimeFormatter
import kotlinx.coroutines.*
import kotlinx.serialization.json.*

@Composable
private fun Adjust(
    label: String,
    value: Int,
    min: Int,
    max: Int,
    step: Int = 1,
    update: (Int) -> Unit,
) {
    Row(
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        OutlinedButton(
            { update((value - step).coerceAtLeast(min)) },
            enabled = value > min,
            modifier =
                Modifier.channelFocus().semantics { contentDescription = "Decrease " + label },
        ) {
            Text("−")
        }
        Text(label, Modifier.weight(1f, fill = false))
        OutlinedButton(
            { update((value + step).coerceAtMost(max)) },
            enabled = value < max,
            modifier =
                Modifier.channelFocus().semantics { contentDescription = "Increase " + label },
        ) {
            Text("+")
        }
    }
}

private enum class Pick {
    DATE,
    START,
    END,
}

@Composable
private fun PickTimes(b: Browser, d: RecordingDraft) {
    val context = LocalContext.current
    val local = d.localStart
    val end = local.plusMinutes(d.minutes.toLong())
    var choice by remember(d.request) { mutableStateOf<Pick?>(null) }
    val day = DateTimeFormatter.ofPattern("EEE d MMM")
    val time = DateTimeFormatter.ofPattern("HH:mm")
    val nextDay = if (end.toLocalDate() != local.toLocalDate()) " · Ends " + end.format(day) else ""
    FlowRow(horizontalArrangement = Arrangement.spacedBy(12.dp)) {
        OutlinedButton({ choice = Pick.DATE }) { Text(local.format(day)) }
        Text(
            d.minutes.toString() + " min · " + d.zone + nextDay,
            modifier = Modifier.align(Alignment.CenterVertically),
            style = MaterialTheme.typography.bodyMedium,
            color = MaterialTheme.colorScheme.onSurfaceVariant,
        )
    }
    FlowRow(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
        OutlinedButton({ choice = Pick.START }) { Text("Start " + local.format(time)) }
        OutlinedButton({ choice = Pick.END }) { Text("End " + end.format(time)) }
    }
    val field = choice ?: return
    DisposableEffect(context, field, d.request) {
        val initial = if (field == Pick.END) end else local
        val picker =
            if (field == Pick.DATE)
                DatePickerDialog(
                        context,
                        { _, year, month, day ->
                            b.draft = d.startOn(LocalDate.of(year, month + 1, day))
                        },
                        local.year,
                        local.monthValue - 1,
                        local.dayOfMonth,
                    )
                    .apply {
                        val now = b.guide?.now ?: Instant.now().epochSecond
                        datePicker.minDate = now * 1_000L
                        datePicker.maxDate = (now + 365L * 86_400L) * 1_000L
                    }
            else
                TimePickerDialog(
                    context,
                    { _, hour, minute ->
                        val value = LocalTime.of(hour, minute)
                        val selected =
                            if (field == Pick.END) d.endingAt(value)
                            else d.startAt(value).takeIf { it.localStart.toLocalTime() == value }
                        if (selected != null) {
                            b.draft = selected
                            b.error = null
                        } else {
                            b.error = "That time is unavailable. The timer is unchanged."
                        }
                    },
                    initial.hour,
                    initial.minute,
                    android.text.format.DateFormat.is24HourFormat(context),
                )
        picker.setOnDismissListener { choice = null }
        picker.show()
        onDispose {
            picker.setOnDismissListener(null)
            picker.dismiss()
        }
    }
}

@Composable
internal fun Editor(b: Browser, d: RecordingDraft, television: Boolean) {
    val o = d.options
    fun options(next: RecordingOptions) {
        b.draft = d.copy(options = next)
    }
    Column(verticalArrangement = Arrangement.spacedBy(12.dp)) {
        Text(d.title, style = MaterialTheme.typography.headlineSmall)
        Text(status(d.kind), color = MaterialTheme.colorScheme.primary)
        if (d.rule == null || d.kind == "series")
            when (d.kind) {
                "series" -> {
                    FilterChip(
                        d.newOnly,
                        { b.draft = d.copy(newOnly = !d.newOnly) },
                        { Text("New episodes only") },
                        modifier = Modifier.channelFocus(),
                    )
                    Text("When selected, unmarked airings are skipped.")
                }
                "timer" -> {
                    OutlinedTextField(
                        d.title,
                        { b.draft = d.copy(title = it.take(256)) },
                        singleLine = true,
                        label = { Text("Recording title") },
                        modifier = Modifier.fillMaxWidth(),
                    )
                    if (!television) PickTimes(b, d)
                    else {
                        Text(
                            clock(d.start) +
                                " – " +
                                clock(d.start + d.minutes * 60L) +
                                "   ·   " +
                                d.zone
                        )
                        FlowRow(horizontalArrangement = Arrangement.spacedBy(18.dp)) {
                            Adjust("Day", 0, -1, 1) {
                                b.draft =
                                    d.startOn(d.localStart.toLocalDate().plusDays(it.toLong()))
                            }
                            Adjust("Start hour", 0, -1, 1) {
                                b.draft = d.copy(start = d.start + it * 3600L)
                            }
                            Adjust("Start minute", 0, -1, 1) {
                                b.draft = d.copy(start = d.start + it * 60L)
                            }
                            Adjust("Length " + d.minutes + " min", d.minutes, 1, 1440, 15) {
                                b.draft = d.copy(minutes = it)
                            }
                            Adjust("End minute", d.minutes, 1, 1440) {
                                b.draft = d.copy(minutes = it)
                            }
                        }
                        Text("Length changes in 15-minute steps. Use End minute for finer control.")
                    }
                    Text(
                        "Select days to group repeats as episodes. Leave every day clear to record once."
                    )
                    FlowRow(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                        listOf("Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun").forEachIndexed {
                            i,
                            name ->
                            val day = i + 1
                            val selected = day in d.weekdays
                            FilterChip(
                                selected,
                                {
                                    b.draft =
                                        d.repeatOn(
                                            if (selected) d.weekdays - day else d.weekdays + day
                                        )
                                },
                                { Text(name) },
                                modifier = Modifier.channelFocus(),
                            )
                        }
                    }
                }
                "now" ->
                    Text(
                        "Record to the end of this programme, or one hour without guide information."
                    )
            }
        Text("Timing and priority", style = MaterialTheme.typography.titleLarge)
        FlowRow(horizontalArrangement = Arrangement.spacedBy(20.dp)) {
            Adjust("Start " + o.before / 60 + " min early", o.before, 0, 21600, 60) {
                options(o.copy(before = it))
            }
            Adjust("End " + o.after / 60 + " min late", o.after, 0, 21600, 60) {
                options(o.copy(after = it))
            }
            Adjust("Priority " + o.priority, o.priority, -100, 100) {
                options(o.copy(priority = it))
            }
        }
        Text("Higher priority wins if two recordings need the last tuner.")
        Text("Retention", style = MaterialTheme.typography.titleLarge)
        if (d.rule != null)
            Text(
                "Changes to age and count also apply to earlier unprotected recordings from this rule."
            )
        FlowRow(horizontalArrangement = Arrangement.spacedBy(20.dp)) {
            Adjust(
                "Keep latest · " + (o.keep_latest?.toString() ?: "default"),
                o.keep_latest ?: 0,
                0,
                65535,
            ) {
                options(o.copy(keep_latest = it.takeIf { n -> n > 0 }))
            }
            Adjust(
                "Keep days · " + (o.keep_days?.toString() ?: "default"),
                o.keep_days ?: 0,
                0,
                65535,
            ) {
                options(o.copy(keep_days = it.takeIf { n -> n > 0 }))
            }
            FilterChip(
                o.allow_repeats,
                { options(o.copy(allow_repeats = !o.allow_repeats)) },
                { Text("Allow repeats") },
                modifier = Modifier.channelFocus(),
            )
        }
        FlowRow(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            FilterChip(
                o.destination == null,
                { options(o.copy(destination = null)) },
                { Text("Recordings") },
                modifier = Modifier.channelFocus(),
            )
            b.schedule
                ?.destinations
                ?.filter { it.series == d.episode && d.source in it.sources }
                ?.forEach { target ->
                    FilterChip(
                        o.destination == target.id,
                        { options(o.copy(destination = target.id)) },
                        { Text("Keep in " + target.name) },
                        modifier = Modifier.channelFocus(),
                    )
                }
        }
        Text(
            if (o.destination == null)
                "People with access to the recording library can watch the finished programme. Server storage and retention limits apply."
            else
                "People with access to the chosen library can watch this permanent edition. If it can’t be added, it stays protected in Recordings.",
            style = MaterialTheme.typography.bodyMedium,
            color = MaterialTheme.colorScheme.onSurfaceVariant,
        )
        FlowRow(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            Button(
                { b.send(d.command()) },
                enabled = !b.busy && d.title.isNotBlank(),
                modifier = Modifier.channelFocus(),
            ) {
                Text(if (d.rule == null) "Schedule recording" else "Save changes")
            }
            if (d.rule != null)
                OutlinedButton(
                    {
                        b.confirmation =
                            "Cancel future recordings from this rule?" to cancelRule(d.rule)
                    },
                    modifier = Modifier.channelFocus(),
                ) {
                    Text("Cancel rule")
                }
        }
    }
}
