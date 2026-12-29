package com.ferrex.android.ui.channels

import com.ferrex.android.ui.components.FeedbackKind
import com.ferrex.android.ui.components.FerrexFeedbackHost
import com.ferrex.android.ui.components.FerrexFeedback
import com.ferrex.android.ui.components.FerrexFieldGuidance
import androidx.activity.compose.BackHandler
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.LazyListScope
import androidx.compose.foundation.lazy.LazyListState
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.foundation.lazy.itemsIndexed
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.material3.*
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.unit.dp
import com.ferrex.android.ui.components.PhonePageColumn
import com.ferrex.android.core.channels.*
import com.ferrex.android.core.collections.CollectionMediaId
import com.ferrex.android.ui.components.FerrexDialogSystemBars

/** All sources reach this same review, including an existing server-authored programme.
 * Only the live preview held by the form can be saved. */
@Composable
internal fun ChannelPreviewReview(model: ChannelAuthoringReadModel, seriesTitle: (CollectionMediaId) -> String?,
    labels: (CollectionMediaId) -> String?, artwork: PhoneChannelArtwork, onReturn: () -> Unit,
    refresh: () -> Unit, save: () -> Unit, recovery: @Composable () -> Unit, previewing: Boolean,
    episodes: PhoneEpisodeActions? = null) {
    val personal = model as? ChannelAuthoringReadModel.Personal
    val current = model.form.navigation.episodeEditor
    if (current != null && episodes != null) {
        val series = personal?.episodes?.find { it.editable && it.canonical_series_key == current.key && personal.preview?.preview_id == current.preview }
        PhoneEpisodeEditor(current, series, episodes)
        return
    }
    val forecast = personal?.preview?.forecast
    val finite = (model as? ChannelAuthoringReadModel.Finite)?.preview
    val warnings = finite?.warnings ?: (forecast?.notices.orEmpty() + personal?.preview?.warnings.orEmpty()).map { it.message }
    if (warnings.isNotEmpty()) FerrexFeedback("Check the lineup", warnings.distinct().joinToString("\n\n"), FeedbackKind.WarningToast)
    val rows = forecast?.turns?.sumOf { it.items.size } ?: finite?.entries?.size ?: 0
    val updating = model.form.editingChannelId != null
    val sending = model.form.saveOperationId != null
    val list = rememberLazyListState()
    BackHandler { if (!sending) onReturn() }
    ChannelActionList(list, actions = {
        HorizontalDivider(color = ChannelPhoneColors.Raised)
        Column(Modifier.padding(vertical = 12.dp), verticalArrangement = Arrangement.spacedBy(6.dp)) {
            FerrexFieldGuidance(when {
                model.canSave || sending -> null
                previewing -> "Checking the play order…"
                personal?.sources?.any { it.startingPointState == ChannelStartingPointState.RequiresChoice } == true ->
                    "Choose a starting point for each source before saving."
                model.issues.isNotEmpty() -> "Check the settings before saving."
                else -> "Refresh the preview before saving."
            })
            ChannelAuthoringActions(if (updating) "Save changes" else "Create channel",
                model.canSave, onReturn, save, cancelLabel = "Back to edit", cancelEnabled = !sending)
        }
    }) {
        item("title") {
            Column(Modifier.fillMaxWidth().channelReadingStop(), verticalArrangement = Arrangement.spacedBy(8.dp)) {
                Text(if (personal != null) "Personal channel · Preview" else "Saved lineup · Preview", color = ChannelPhoneColors.Accent)
                ChannelHeading(model.form.draft.title())
                Text(when {
                    personal != null && updating -> "The current turn stays fixed. Future turns can change with your viewing."
                    personal != null -> "A preview of the next turns. What you watch can change this order."
                    updating -> "This updates the saved lineup. Resume keeps your current session."
                    else -> "These titles will play in order and stop at the end."
                }, color = ChannelPhoneColors.Muted)
                recovery()
            }
        }
        if (personal != null && episodes != null) {
            val edits = (personal.form.draft as ChannelAuthoringDraft.Personal).episodeEdits
            val choices = personal.episodes.filter { it.editable && it.title != null }
            if (choices.isNotEmpty() || edits.isNotEmpty()) item("episode-choices") {
                Column(verticalArrangement = Arrangement.spacedBy(6.dp)) {
                    Text("Included episodes", style = MaterialTheme.typography.titleMedium)
                    Text("Choose seasons or ranges for series with independent watch history.", color = ChannelPhoneColors.Muted)
                    if (edits.isNotEmpty()) ChannelTextButton({ episodes.preview(null, null) }, enabled = !previewing && !sending) {
                        Text("Undo all episode changes")
                    }
                }
            }
            itemsIndexed(choices) { _, series ->
                Column(verticalArrangement = Arrangement.spacedBy(6.dp)) {
                    Text(requireNotNull(series.title), style = MaterialTheme.typography.titleMedium)
                    Text(series.selection.label(), color = ChannelPhoneColors.Muted)
                    val edited = series.canonical_series_key in edits
                    val preview = personal.preview?.preview_id
                    ChannelTextButton({
                        if (preview != null) episodes.navigate { EditingEpisodes(preview, series.canonical_series_key, series.selection) }
                    }, enabled = !sending && preview != null && (edited || edits.size < 50)) { Text("Choose episodes") }
                    if (edited) ChannelTextButton({ episodes.preview(series, null) }, enabled = !sending) { Text("Undo change") }
                }
            }
        }
        if (finite != null) {
            item("summary") {
                val duration = finite.entries.mapNotNull { it.duration_ms }.takeIf { it.size == rows && rows > 0 }
                    ?.fold(0L) { sum, ms -> (sum + ms).coerceAtLeast(sum) }
                val count = if (rows == 1) "1 title" else "$rows titles"
                Column(Modifier.fillMaxWidth().channelReadingStop(), verticalArrangement = Arrangement.spacedBy(6.dp)) {
                    Text(listOfNotNull(count, duration?.let { "${it / 60_000} min" }).joinToString(" · "), style = MaterialTheme.typography.titleMedium)
                    if ((model.form.draft as? ChannelAuthoringDraft.Finite)?.replacing != null)
                        Text("Saving replaces the original source with this selection. Your current run keeps its order.",
                            color = ChannelPhoneColors.Accent)
                    if (finite.authoring_provenance != null || finite.request.source is FiniteSource.Proposal)
                        Text("This lineup comes from saved programming. Required titles stay in the lineup.", color = ChannelPhoneColors.Muted)
                }
            }
            itemsIndexed(finite.entries) { index, item ->
                PreviewTitle(index + 1, labels(item.media_id) ?: item.title, item.duration_ms, item.resume_position_ms, item.locked)
            }
        }
        if (personal != null && forecast != null) {
            itemsIndexed(forecast.turns) { index, turn ->
                val source = personal.sources.find { it.source.source_id == turn.source_id }
                Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                    Row(Modifier.fillMaxWidth().channelReadingStop(), verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(12.dp)) {
                        if (source != null) PhoneChannelSourceArtwork(source.source.source, source.collectionArtwork, source.posterId,
                            source.title, Modifier.width(38.dp).aspectRatio(2f / 3f), artwork)
                        Column(Modifier.weight(1f)) {
                            Text(listOfNotNull("Turn ${index + 1}", source?.title).joinToString(" · "), style = MaterialTheme.typography.titleMedium)
                            Text(turn.progress_policy.phoneLabel(), style = MaterialTheme.typography.bodySmall, color = ChannelPhoneColors.Muted)
                        }
                    }
                    turn.items.forEachIndexed { number, item ->
                        val ep = item.canonical_media_key as? CanonicalMediaKey.Episode
                        val episode = ep?.let { "S${it.season_number.toString().padStart(2, '0')} E${it.episode_number.toString().padStart(2, '0')}" }
                        PreviewTitle(number + 1, listOfNotNull(seriesTitle(item.media_id), episode, item.title).joinToString(" · "),
                            item.duration_ms, item.resume_position_ms, false)
                    }
                    if (turn.partial) Text(channelPartialTurnLabel(forecast.has_more && index == forecast.turns.lastIndex), color = ChannelPhoneColors.Muted)
                }
            }
            if (forecast.has_more) item("more") { Text("More turns will appear as you watch.", color = ChannelPhoneColors.Muted) }
        }
        if (previewing) item("checking") { LinearProgressIndicator(Modifier.fillMaxWidth()) }
        else if (rows == 0) item("empty") {
            Text(when {
                finite == null && forecast == null -> "Refresh the preview to check these settings."
                personal != null && personal.sources.isEmpty() -> "No sources left. Your current turn and progress are kept."
                personal != null -> "No upcoming turns yet. This channel can wait for new episodes."
                else -> "No playable titles. Change your selections to build a lineup."
            }, color = ChannelPhoneColors.Muted)
        }
        item("refresh") { ChannelTextButton(refresh, enabled = model.canPreview && !previewing) { Text("Refresh preview") } }
    }
}

@OptIn(ExperimentalMaterial3Api::class, ExperimentalLayoutApi::class)
@Composable
internal fun UpdatedLineupSheet(choice: UpdatedChannelLineup, dismiss: () -> Unit, start: () -> Unit) {
    val preview = choice.definition.preview
    ModalBottomSheet(onDismissRequest = dismiss, containerColor = ChannelPhoneColors.Canvas,
        sheetState = rememberModalBottomSheetState(skipPartiallyExpanded = true)) {
        FerrexDialogSystemBars()
        FerrexFeedbackHost {
            if (preview.warnings.isNotEmpty()) FerrexFeedback("Check the lineup", preview.warnings.distinct().joinToString("\n\n"), FeedbackKind.WarningToast)
            Column(Modifier.fillMaxWidth().padding(horizontal = 20.dp).padding(bottom = 12.dp),
                verticalArrangement = Arrangement.spacedBy(12.dp)) {
                Text("Updated lineup", style = MaterialTheme.typography.titleLarge)
                PhonePageColumn(Modifier.weight(1f, fill = false), verticalArrangement = Arrangement.spacedBy(12.dp)) {
                    item {
                        Text(choice.explanation, style = MaterialTheme.typography.bodyMedium)
                    }
                    itemsIndexed(preview.entries) { index, item ->
                        PreviewTitle(index + 1, item.title, item.duration_ms, item.resume_position_ms, item.locked)
                    }
                }
                FlowRow(horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                    ChannelTextButton(dismiss) { Text("Cancel") }
                    ChannelButton("Start updated lineup", primary = true, onClick = start)
                }
            }
        }
    }
}

@Composable
private fun PreviewTitle(number: Int, title: String, duration: Long?, start: Long, locked: Boolean) {
    Column(Modifier.fillMaxWidth().channelReadingStop(), verticalArrangement = Arrangement.spacedBy(12.dp)) {
        Row(horizontalArrangement = Arrangement.spacedBy(12.dp)) {
            Text(number.toString().padStart(2, '0'), color = ChannelPhoneColors.Accent, style = MaterialTheme.typography.labelLarge)
            Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(4.dp)) {
                Text(title, style = MaterialTheme.typography.bodyLarge)
                val detail = listOfNotNull(duration?.let { "${it / 60_000 + if (it % 60_000 > 0) 1 else 0} min" },
                    if (start >= 1000) "Resume at ${channelTime(start)}" else null, if (locked) "Required" else null)
                if (detail.isNotEmpty()) Text(detail.joinToString(" · "), color = ChannelPhoneColors.Muted, style = MaterialTheme.typography.bodySmall)
            }
        }
        HorizontalDivider(color = ChannelPhoneColors.Raised)
    }
}

/** Keep actions in reach on tall screens, and in the scroll path when the
 * keyboard, larger text or a small landscape window leaves little height. */
@Composable
internal fun ChannelActionList(list: LazyListState, actions: @Composable () -> Unit, content: LazyListScope.() -> Unit) {
    // Inset rows inside the scrolling viewport so D-pad scrolling can
    // paint the end of a row and the full focus ring on the TV canvas.
    val inset = channelListInset()
    BoxWithConstraints(Modifier.widthIn(max = 760.dp).fillMaxSize()) {
        val inline = maxHeight < 420.dp || maxHeight < 330.dp * LocalDensity.current.fontScale
        Column(Modifier.fillMaxSize()) {
            PhonePageColumn(Modifier.weight(1f).fillMaxWidth(), state = list, contentPadding = PaddingValues(horizontal = inset, vertical = 16.dp),
                verticalArrangement = Arrangement.spacedBy(18.dp)) {
                content()
                if (inline) item("actions") { Column { actions() } }
            }
            if (!inline) Column(Modifier.padding(horizontal = inset)) { actions() }
        }
    }
}
