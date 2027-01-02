package com.ferrex.android.ui.channels

import com.ferrex.android.ui.components.FeedbackKind
import com.ferrex.android.ui.components.FerrexFeedback
import com.ferrex.android.ui.components.FerrexStatusAction
import androidx.activity.compose.BackHandler
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.lazy.itemsIndexed
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.unit.dp
import com.ferrex.android.ui.components.PhonePageColumn
import com.ferrex.android.core.channels.*
import com.ferrex.android.core.collections.CollectionMediaId
import java.text.DateFormat
import java.util.Date

internal enum class ProgrammeSection { Schedule, Activity }

private data class PageRequest(val cursor: String? = null, val attempt: Long = 0)

internal fun TurnLength.description(): String = when (this) {
    TurnLength.OneItem -> "One episode or movie"
    is TurnLength.EpisodeCount -> if (episodes == 1) "One episode per turn" else "$episodes episodes per turn"
    is TurnLength.ApproximateTime -> {
        val fraction = (target_ms % 1000).takeIf { it != 0L }?.let { "." + it.toString().padStart(3, '0') }.orEmpty()
        "About ${channelTime(target_ms)}$fraction per turn"
    }
}

@Composable
internal fun PhoneProgrammeSection(
    section: ProgrammeSection, model: ChannelBoardReadModel, fence: ChannelFeatureFence, reads: ChannelProgrammeReads,
    options: StandardDesktopChannelsCapabilityV1?, sourceLabel: (PersonalSource) -> String?,
    seriesTitle: (CollectionMediaId) -> String?, back: () -> Unit, edit: (() -> Unit)?,
    list: androidx.compose.foundation.lazy.LazyListState = rememberLazyListState(),
) {
    val history = section == ProgrammeSection.Activity
    val schedule = (model as? ChannelBoardReadModel.Personal)?.definition
    val revision = when (model) {
        is ChannelBoardReadModel.Personal -> model.definition.revision
        is ChannelBoardReadModel.Finite -> model.definition.revision
    }
    val hasChoices = options?.independent_selection_version == 1 &&
        schedule?.sources?.any { it.progress_policy == ProgressPolicy.Independent } == true
    val available = if (history) options?.recent_activity_version == 1 else hasChoices
    BackHandler(onBack = back)
    var request by remember { mutableStateOf(PageRequest()) }
    var activity by remember { mutableStateOf(emptyList<ChannelActivityEvent>()) }
    var episodes by remember { mutableStateOf(emptyList<QualifiedEpisodes>()) }
    var busy by remember { mutableStateOf(available) }
    var failed by remember { mutableStateOf(false) }
    var next by remember { mutableStateOf<String?>(null) }
    var seen by remember { mutableStateOf(emptySet<String>()) }
    LaunchedEffect(request, available) {
        if (!available) return@LaunchedEffect
        busy = true
        failed = false
        val cursor = request.cursor
        if (cursor == null) {
            activity = emptyList()
            episodes = emptyList()
            seen = emptySet()
            list.scrollToItem(0)
        }
        val result = if (history) reads.activity(fence, revision, cursor) else reads.episodes(fence, revision, cursor)
        when (val page = (result as? ChannelResult.Success)?.value) {
            is ChannelActivityPage -> {
                val keys = activity.mapTo(hashSetOf()) { it.event_id }
                failed = page.items.any { !keys.add(it.event_id) }
                if (!failed) { activity = activity + page.items; next = page.next_cursor }
            }
            is SavedEpisodePage -> {
                val keys = episodes.mapTo(hashSetOf()) { it.canonical_series_key }
                failed = page.items.any { !keys.add(it.canonical_series_key) }
                if (!failed) { episodes = episodes + page.items; next = page.next_cursor }
            }
            else -> failed = true
        }
        if (!failed && cursor != null) seen = seen + cursor
        if (next in seen) { next = null; failed = true }
        busy = false
    }
    if (available && failed) FerrexFeedback(
        if (history) "Couldn’t load activity" else "Couldn’t load saved choices",
        if (history) "" else "Check the latest schedule.",
        kind = FeedbackKind.WarningToast, subject = request.attempt,
        action = FerrexStatusAction("Try again", rereads = true) { request = PageRequest(attempt = request.attempt + 1) },
    )
    Box(Modifier.fillMaxSize(), contentAlignment = Alignment.TopCenter) {
        PhonePageColumn(Modifier.widthIn(max = 760.dp).fillMaxSize(), state = list, contentPadding = PaddingValues(horizontal = channelListInset(), vertical = 20.dp),
            verticalArrangement = Arrangement.spacedBy(16.dp)) {
            item("heading") {
                ChannelHeading(if (history) "Recent activity" else "Schedule", "Programme", back)
                Text(model.board.title, color = ChannelPhoneColors.Accent, style = MaterialTheme.typography.titleMedium)
                if (history) Text("Played and skipped titles, most recent first.", color = ChannelPhoneColors.Muted)
            }
            if (history) {
                items(activity, key = { it.event_id }) { event ->
                    val title = event.item
                    val series = title?.let { seriesTitle(it.media_id) }
                    val date = DateFormat.getDateTimeInstance(DateFormat.MEDIUM, DateFormat.SHORT).format(Date(event.recorded_at_ms))
                    val action = if (event.kind == ChannelActivityKind.Played) "Played" else "Skipped"
                    Column(verticalArrangement = Arrangement.spacedBy(6.dp)) {
                        Text("$action   ·   $date", color = ChannelPhoneColors.Muted, style = MaterialTheme.typography.labelLarge)
                        Text(title?.let { listOfNotNull(series, it.title).joinToString(" · ") } ?: "Title unavailable",
                            style = MaterialTheme.typography.titleMedium)
                    }
                }
            } else if (schedule != null) {
                item("settings") {
                    Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                        Text("${schedule.source_order.phoneLabel()}   ·   ${schedule.turn_length.description()}")
                        Text("Each source gets a turn. Changes apply after the current turn.", color = ChannelPhoneColors.Muted)
                        if (schedule.follow_role == "normal_personal" && schedule.sources.any {
                            it.progress_policy == ProgressPolicy.Ordinary && it.source is PersonalSource.Series
                        }) Text("To stop following a series, edit the sources. Remove each copy that uses library history and save.", color = ChannelPhoneColors.Muted)
                        if (edit != null) ChannelButton("Edit sources & schedule", model.board.canEdit, onClick = edit)
                    }
                }
                itemsIndexed(schedule.sources, key = { _, source -> source.source_id }) { index, source ->
                    val collection = source.source is PersonalSource.Collection
                    val fallback = if (collection) "Saved collection" else "Series"
                    Column(verticalArrangement = Arrangement.spacedBy(6.dp)) {
                        Text("${index + 1}    ${sourceLabel(source.source) ?: fallback}", style = MaterialTheme.typography.titleMedium)
                        Text("${source.progress_policy.phoneLabel()}   ·   ${source.caught_up.phoneLabel()}", color = ChannelPhoneColors.Muted)
                        if (collection) Text("Move on   ·   ${source.collection_processing.phoneLabel()}", color = ChannelPhoneColors.Muted)
                    }
                }
                if (hasChoices) item("choices") {
                    HorizontalDivider()
                    Text("Included episodes", style = MaterialTheme.typography.titleLarge)
                    Text("Select seasons and episodes when you preview changes.", color = ChannelPhoneColors.Muted)
                }
                items(episodes) { row ->
                    Column(verticalArrangement = Arrangement.spacedBy(6.dp)) {
                        Text(row.title ?: "Series unavailable", style = MaterialTheme.typography.titleMedium)
                        if (row.title != null) Text(row.selection.label(), color = ChannelPhoneColors.Muted)
                    }
                }
            }
            if (available) item("status") {
                when {
                    busy -> LinearProgressIndicator(Modifier.fillMaxWidth())
                    failed -> ChannelButton("Try again") { request = PageRequest(attempt = request.attempt + 1) }
                    next != null -> ChannelButton(if (history) "Earlier activity" else "More series") {
                        request = PageRequest(next, request.attempt + 1)
                    }
                    else -> {
                        if (history && activity.isEmpty()) Text("Nothing played or skipped yet.")
                        if (!history && episodes.isEmpty()) Text("No episode limits saved.")
                        TextButton({ request = PageRequest(attempt = request.attempt + 1) }) { Text("Refresh") }
                    }
                }
            }
        }
    }
}
