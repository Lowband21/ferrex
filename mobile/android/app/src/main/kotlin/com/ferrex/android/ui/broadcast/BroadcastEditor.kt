@file:OptIn(androidx.compose.foundation.layout.ExperimentalLayoutApi::class)

package com.ferrex.android.ui.broadcast

import android.app.DatePickerDialog
import android.app.TimePickerDialog
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.*
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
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
    minuteSteps: List<Int>? = null,
    update: (Int) -> Unit,
) {
    val amounts = minuteSteps ?: listOf(step)
    @Composable
    fun Control(amount: Int) {
        val less = amount < 0
        val n = kotlin.math.abs(amount)
        val sign = if (less) "−" else "+"
        val by =
            if (minuteSteps == null) ""
            else if (n == 1) " by one minute" else " by " + n + " minutes"
        val change = if (less) "Decrease " else "Increase "
        OutlinedButton(
            { update((value + amount).coerceIn(min, max)) },
            enabled = if (less) value > min else value < max,
            modifier =
                Modifier.channelFocus().semantics { contentDescription = change + label + by },
        ) {
            Text(if (minuteSteps == null) sign else sign + n)
        }
    }
    Row(
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        for (amount in amounts.asReversed()) Control(-amount)
        Text(label, Modifier.weight(1f, fill = false))
        for (amount in amounts) Control(amount)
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
        OutlinedButton({ choice = Pick.START }) {
            Text("Start " + clock(d.start, "HH:mm", local.zone))
        }
        OutlinedButton({ choice = Pick.END }) {
            Text("End " + clock(end.toEpochSecond(), "HH:mm", local.zone))
        }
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
internal fun EditorHeading(b: Browser, d: RecordingDraft) {
    val o = d.options
    val channel = b.guide?.channels?.find { it.id == d.channel }
    val programme =
        channel?.programmes?.find { it.id == d.programme }
            ?: if (d.kind == "now") channel?.nowAt(b.guide?.now ?: 0)
            else b.schedule?.recordings?.find { d.rule != null && it.rule == d.rule }?.programme
    val target = b.schedule?.destinations?.find { it.id == o.destination }
    val whenText =
        when {
            d.rule != null -> "Recording rule"
            d.kind == "series" -> "Series  ·  " + if (d.newOnly) "New episodes" else "All episodes"
            d.kind == "timer" ->
                when (d.weekdays) {
                    emptySet<Int>() -> "Once"
                    (1..5).toSet() -> "Mon – Fri"
                    (1..7).toSet() -> "Daily"
                    else -> "Weekly"
                }
            d.kind == "now" ->
                (d.expectedAiring ?: programme?.airTime())?.let {
                    "Now until " + endTime(it.start, it.end, it.end_inferred)
                } ?: "Now for one hour"
            programme != null ->
                clock(programme.start) +
                    " – " +
                    endTime(programme.start, programme.end, programme.end_inferred)
            else -> "One programme"
        }

    val terms =
        listOfNotNull(
            if (o.destination == null) "Recordings"
            else "Keep in " + (target?.name ?: "unavailable library"),
            o.keep_latest?.takeIf { o.destination == null }?.let { "Latest " + it },
            o.keep_days?.takeIf { o.destination == null }?.let { it.toString() + " days" },
            (o.before / 60).takeIf { it > 0 }?.let { it.toString() + " min early" },
            (o.after / 60).takeIf { it > 0 }?.let { it.toString() + " min late" },
            o.priority.takeIf { it != 0 }?.let { "Priority " + it },
            "Repeats allowed".takeIf { o.allow_repeats },
        )

    val summary: @Composable () -> Unit = {
        Column(verticalArrangement = Arrangement.spacedBy(7.dp)) {
            Text(
                listOfNotNull(channel?.name, whenText).joinToString("  ·  "),
                color = MaterialTheme.colorScheme.primary,
                style = MaterialTheme.typography.titleMedium,
            )
            if (d.rule != null || d.kind != "timer")
                Text(d.title, style = MaterialTheme.typography.headlineMedium)
            if (programme != null && d.kind == "programme" && programme.label != programme.title)
                Text(
                    programme.label.removePrefix(programme.title + " · "),
                    style = MaterialTheme.typography.titleMedium,
                )
            Text(
                terms.joinToString("  ·  "),
                style = MaterialTheme.typography.bodyLarge,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
            )
        }
    }
    if (programme == null || d.kind == "timer") summary()
    else
        BoxWithConstraints(Modifier.fillMaxWidth()) {
            val artWidth = minOf(maxWidth * .34f, 348.dp)
            if (maxWidth >= 600.dp)
                Row(
                    Modifier.fillMaxWidth(),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(24.dp),
                ) {
                    BroadcastArt(programme, Modifier.width(artWidth).aspectRatio(16f / 9f))
                    Box(Modifier.weight(1f)) { summary() }
                }
            else
                Column(Modifier.fillMaxWidth(), verticalArrangement = Arrangement.spacedBy(14.dp)) {
                    BroadcastArt(
                        programme,
                        Modifier.fillMaxWidth().heightIn(max = 190.dp).aspectRatio(16f / 9f),
                    )
                    summary()
                }
        }
}

@Composable
internal fun SaveRow(b: Browser, d: RecordingDraft, primary: FocusRequester) {
    val now = b.guide?.now ?: Instant.now().epochSecond
    val problem =
        when {
            d.title.isBlank() -> "Enter a recording title."
            d.kind == "timer" &&
                d.rule == null &&
                d.start + d.minutes * 60L <= now &&
                d.weekdays.isEmpty() -> "Choose an end time that hasn’t passed."
            else -> null
        }
    FlowRow(
        Modifier.fillMaxWidth()
            .background(MaterialTheme.colorScheme.background)
            .padding(vertical = 4.dp),
        horizontalArrangement = Arrangement.spacedBy(10.dp),
    ) {
        Button(
            { b.send(d.command()) },
            enabled = !b.busy && problem == null,
            modifier = Modifier.focusRequester(primary).channelFocus(),
        ) {
            Text(
                when {
                    d.rule != null -> "Save changes"
                    d.kind == "series" -> "Record series"
                    d.kind == "now" -> "Record now"
                    else -> "Schedule recording"
                }
            )
        }
        TextButton({ b.expanded = !b.expanded }, modifier = Modifier.channelFocus()) {
            Text(if (b.expanded) "Fewer options" else "More options")
        }
        if (problem != null)
            Text(
                problem,
                Modifier.align(Alignment.CenterVertically),
                color = MaterialTheme.colorScheme.error,
            )
    }
}

@Composable
internal fun Editor(b: Browser, d: RecordingDraft, television: Boolean) {
    val o = d.options
    fun options(next: RecordingOptions) {
        b.draft = d.copy(options = next)
    }
    Column(verticalArrangement = Arrangement.spacedBy(12.dp)) {
        if (d.rule == null || d.kind == "series")
            when (d.kind) {
                "series" -> {
                    FilterChip(
                        d.newOnly,
                        { b.draft = d.copy(newOnly = !d.newOnly) },
                        { Text("New episodes only") },
                        modifier = Modifier.channelFocus(),
                    )
                    Text(
                        if (d.newOnly)
                            "Skips repeats and episodes without a reliable new-episode marker."
                        else
                            "New and repeat airings qualify. Episodes already recorded are skipped unless repeats are allowed."
                    )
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
                        val end = d.start + d.minutes * 60L
                        Text(
                            clock(d.start) +
                                " – " +
                                endTime(d.start, end, false) +
                                "   ·   " +
                                d.zone
                        )
                        FlowRow(horizontalArrangement = Arrangement.spacedBy(18.dp)) {
                            Adjust("Day  " + clock(d.start, "EEE d MMM"), 0, -1, 1) {
                                b.draft =
                                    d.startOn(d.localStart.toLocalDate().plusDays(it.toLong()))
                            }
                            Adjust("Start hour  " + clock(d.start, "HH"), 0, -1, 1) {
                                b.draft = d.copy(start = d.start + it * 3600L)
                            }
                            Adjust(
                                "Start minute  " + clock(d.start, "mm"),
                                0,
                                -5,
                                5,
                                minuteSteps = listOf(1, 5),
                            ) {
                                b.draft = d.copy(start = d.start + it * 60L)
                            }
                        }
                        FlowRow(horizontalArrangement = Arrangement.spacedBy(18.dp)) {
                            Adjust(
                                "Length " + d.minutes + " min",
                                d.minutes,
                                1,
                                1440,
                                minuteSteps = listOf(15),
                            ) {
                                b.draft = d.copy(minutes = it)
                            }
                            Adjust(
                                "End  " + clock(end, "HH:mm"),
                                d.minutes,
                                1,
                                1440,
                                minuteSteps = listOf(1),
                            ) {
                                b.draft = d.copy(minutes = it)
                            }
                        }
                    }
                    val zone = d.localStart.zone
                    otherOccurrence(d.start, zone)?.let { other ->
                        TextButton({ b.draft = d.copy(start = other) }, Modifier.channelFocus()) {
                            Text(
                                "Clocks change · Start at " +
                                    clock(other, "HH:mm", zone) +
                                    " instead"
                            )
                        }
                    }
                    otherOccurrence(d.start + d.minutes * 60L, zone)?.let { other ->
                        d.endingAtSecond(other)?.let { changed ->
                            TextButton({ b.draft = changed }, Modifier.channelFocus()) {
                                Text(
                                    "Clocks change · End at " +
                                        clock(other, "HH:mm", zone) +
                                        " instead"
                                )
                            }
                        }
                    }
                    Text("Repeat weekly", style = MaterialTheme.typography.titleMedium)
                    FlowRow(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                        val weekdays = (1..5).toSet()
                        for ((label, days) in
                            listOf(
                                "Once" to emptySet(),
                                "Weekdays" to weekdays,
                                "Every day" to (1..7).toSet(),
                            )) {
                            FilterChip(
                                d.weekdays == days,
                                { b.draft = d.repeatOn(days) },
                                { Text(label) },
                                modifier = Modifier.channelFocus(),
                            )
                        }
                    }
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
                "now" -> Text("Recording starts live. Earlier buffered video won’t be saved.")
            }
        if (!b.expanded) {
            Text(
                if (o.destination == null)
                    "Server retention applies. Use More options to adjust timing, priority and where to keep this recording."
                else
                    "This edition will be permanent. If it can’t be added, it stays protected in Recordings.",
                style = MaterialTheme.typography.bodyMedium,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
            )
            return@Column
        }
        HorizontalDivider()
        Text("Timing and priority", style = MaterialTheme.typography.titleLarge)
        FlowRow(horizontalArrangement = Arrangement.spacedBy(20.dp)) {
            if (d.kind != "now" || o.before > 0)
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
        Text(
            "Extra time can overlap another booking. Higher priority wins if both need the last tuner."
        )
        Text(
            if (o.destination == null || d.rule != null) "Retention" else "Repeat recordings",
            style = MaterialTheme.typography.titleLarge,
        )
        if (d.rule != null)
            Text(
                "Changes to age and count also apply to earlier unprotected recordings from this rule."
            )
        FlowRow(horizontalArrangement = Arrangement.spacedBy(20.dp)) {
            if (o.destination == null || d.rule != null)
                Adjust(
                    "Keep latest · " + (o.keep_latest?.toString() ?: "default"),
                    o.keep_latest ?: 0,
                    0,
                    65535,
                ) {
                    options(o.copy(keep_latest = it.takeIf { n -> n > 0 }))
                }
            if (o.destination == null || d.rule != null)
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
        Text("Save to", style = MaterialTheme.typography.titleLarge)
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
