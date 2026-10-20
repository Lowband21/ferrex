package com.ferrex.android.ui.channels

import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.LazyListState
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Modifier
import androidx.compose.ui.Alignment
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.unit.dp
import com.ferrex.android.core.channels.*
import com.ferrex.android.core.collections.CollectionMediaId
import com.ferrex.android.core.collections.CollectionArtwork
import com.ferrex.android.core.collections.presentationOrLegacy
import com.ferrex.android.core.artwork.ArtworkEntity
import com.ferrex.android.core.image.BrowseImageCategory
import com.ferrex.android.core.image.ImageRequestKey
import com.ferrex.android.core.library.LibraryInfo
import com.ferrex.android.ui.artwork.EntityArtwork

@Composable
internal fun PhoneChannelSourceArtwork(source: PersonalSource, collectionArtwork: CollectionArtwork?, posterId: String?,
    title: String?, modifier: Modifier, mediaArtwork: PhoneChannelArtwork) {
    if (source is PersonalSource.Collection) EntityArtwork(ArtworkEntity("collection", source.collection_id), title ?: "Collection",
        modifier, fallback = collectionArtwork?.presentationOrLegacy())
    else mediaArtwork(posterId?.let { ImageRequestKey(it, BrowseImageCategory.Poster) }, title, modifier)
}

@Composable
internal fun PhoneChannelAuthoring(model: ChannelAuthoringReadModel, editable: Boolean, list: LazyListState,
    libraries: List<LibraryInfo>, labels: (CollectionMediaId) -> String?, seriesTitle: (CollectionMediaId) -> String?, sourceLabel: (PersonalSource) -> String?,
    onEdit: (ChannelFormEdit) -> Unit, onPick: () -> Unit, onSource: (String) -> Unit,
    onBack: () -> Unit, onCancel: () -> Unit, onSave: () -> Unit, onPreview: () -> Unit, artwork: PhoneChannelArtwork,
    recovery: @Composable () -> Unit, modifier: Modifier = Modifier) {
    val form = model.form
    val turnLengthControls = model is ChannelAuthoringReadModel.Personal &&
        (model.choices.turnLengths.any { it != ChannelTurnLengthKind.OneItem } || form.turnLengthInput?.kind?.let { it != ChannelTurnLengthKind.OneItem } == true)
    Box(modifier.fillMaxSize().imePadding(), contentAlignment = Alignment.TopCenter) {
    LazyColumn(Modifier.widthIn(max = 760.dp).fillMaxSize(), state = list, contentPadding = PaddingValues(20.dp), verticalArrangement = Arrangement.spacedBy(20.dp)) {
        item("heading") {
            Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                ChannelHeading("Sources and forecast", form.draft.title().ifBlank { "Channels" }, onBack)
                OutlinedTextField(form.draft.title(), { onEdit(ChannelFormEdit.Title(it)) }, Modifier.fillMaxWidth(), enabled = editable,
                    label = { Text("Channel name") }, singleLine = false, maxLines = 3,
                    isError = model.issues.any { it.field == "title" })
                model.issues.firstOrNull { it.field == "title" }?.let { Text(if (it.code == "channel_title_required") "Name this channel." else "Title is too long.", color = MaterialTheme.colorScheme.error) }
                recovery()
                if (model.issues.any { it.code == "channel_definition_changed" }) Text("Saved channel changed. Your draft is kept.", color = MaterialTheme.colorScheme.error)
            }
        }
        when (model) {
            is ChannelAuthoringReadModel.Personal -> {
                val draft = (form.draft as ChannelAuthoringDraft.Personal).request.draft
                item("order") {
                    var expanded by remember { mutableStateOf(false) }
                    Text("Source order", style = MaterialTheme.typography.titleMedium)
                    Box {
                        ChannelButton(draft.source_order.phoneLabel() + "  ⌄", editable, modifier = Modifier.fillMaxWidth()) { expanded = true }
                        DropdownMenu(expanded, { expanded = false }) {
                            model.choices.sourceOrders.forEach { order -> DropdownMenuItem(text = { Text(order.phoneLabel()) }, onClick = { expanded = false; onEdit(ChannelFormEdit.SourceOrderEdit(order)) }) }
                        }
                    }
                    Spacer(Modifier.height(12.dp))
                    if (turnLengthControls) PhoneChannelTurnLengthControls(model, editable, onEdit)
                    else Text(when (val turn = draft.turn_length) { TurnLength.OneItem -> "One item per turn"; is TurnLength.EpisodeCount -> "${turn.episodes} episodes per turn"; is TurnLength.ApproximateTime -> "About ${turn.target_ms / 60_000} minutes per turn" }, color = ChannelPhoneColors.Muted)
                }
                item("sources-heading") {
                    Row(verticalAlignment = Alignment.CenterVertically) {
                        Text("Sources", style = MaterialTheme.typography.titleMedium, modifier = Modifier.weight(1f))
                        TextButton(onPick, enabled = editable) { Text("+ Add") }
                    }
                }
                items(model.sources, key = { it.source.source_id }) { row ->
                    val source = row.source
                    val title = row.title ?: sourceLabel(source.source) ?: if (source.source is PersonalSource.Collection) "Collection" else "Series"
                    Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                        Row(Modifier.fillMaxWidth().clickable(enabled = editable) { onSource(source.source_id) }, verticalAlignment = Alignment.CenterVertically,
                            horizontalArrangement = Arrangement.spacedBy(16.dp)) {
                            PhoneChannelSourceArtwork(source.source, row.collectionArtwork, row.posterId, title, Modifier.width(56.dp).aspectRatio(2f / 3f), artwork)
                            Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(4.dp)) {
                                Text(title, style = MaterialTheme.typography.titleMedium)
                                Text((if (source.source is PersonalSource.Collection) "Collection" else "Series") + " · " + source.progress_policy.phoneLabel(), color = ChannelPhoneColors.Muted, style = MaterialTheme.typography.bodySmall)
                                if (source.source is PersonalSource.Collection) Text(source.collection_processing.phoneLabel(), color = ChannelPhoneColors.Muted, style = MaterialTheme.typography.bodySmall)
                                if (row.startingPointState in setOf(ChannelStartingPointState.RequiresChoice, ChannelStartingPointState.Unresolved)) Text("Choose a starting point.", color = MaterialTheme.colorScheme.error)
                            }
                            Text("›", color = ChannelPhoneColors.Accent)
                        }
                        Row {
                            val index = draft.sources.indexOfFirst { it.source_id == source.source_id }
                            TextButton(onClick = {
                                val ids = draft.sources.map { it.source_id }.toMutableList()
                                val id = ids.removeAt(index); ids.add(index - 1, id); onEdit(ChannelFormEdit.SourceOrderIds(ids))
                            }, enabled = editable && index > 0) { Text("Move up") }
                            TextButton(onClick = {
                                val ids = draft.sources.map { it.source_id }.toMutableList()
                                val id = ids.removeAt(index); ids.add(index + 1, id); onEdit(ChannelFormEdit.SourceOrderIds(ids))
                            }, enabled = editable && index >= 0 && index < draft.sources.lastIndex) { Text("Move down") }
                        }
                        HorizontalDivider(color = ChannelPhoneColors.Raised)
                    }
                }
                if (model.sources.isEmpty()) item("sources-empty") { Text("Add a collection or series.", color = ChannelPhoneColors.Muted) }
                item("forecast") {
                    Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                        Row(verticalAlignment = Alignment.CenterVertically) {
                            Text("Forecast", style = MaterialTheme.typography.titleMedium, modifier = Modifier.weight(1f))
                            TextButton(onPreview, enabled = model.canPreview) { Text("Refresh") }
                        }
                        model.preview?.forecast?.turns.orEmpty().forEach { turn ->
                            turn.items.forEach { item ->
                                val ep = item.canonical_media_key as? CanonicalMediaKey.Episode
                                Text(listOfNotNull(seriesTitle(item.media_id), ep?.let { "S${it.season_number.toString().padStart(2, '0')} E${it.episode_number.toString().padStart(2, '0')}" }, item.title).joinToString(" · "))
                            }
                        }
                        if (model.preview == null) Text("Forecast unavailable.", color = ChannelPhoneColors.Muted)
                        else if (model.preview.forecast.turns.isEmpty()) Text("No upcoming turns.", color = ChannelPhoneColors.Muted)
                        if (form.editingChannelId != null) Text("The current turn stays fixed.", color = ChannelPhoneColors.Muted, style = MaterialTheme.typography.bodySmall)
                    }
                }
            }
            is ChannelAuthoringReadModel.Finite -> {
                val draft = form.draft
                if (draft is ChannelAuthoringDraft.Finite && draft.request.source is FiniteSource.Manual) {
                    item("libraries") {
                        Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                            Text("Libraries", style = MaterialTheme.typography.titleMedium)
                            libraries.forEach { library ->
                                val selected = library.id == draft.request.library_id || library.id in draft.request.additional_library_ids
                                Row(Modifier.fillMaxWidth().clickable(enabled = editable) {
                                    val ids = (listOf(draft.request.library_id).filter { it.isNotBlank() } + draft.request.additional_library_ids).toMutableList()
                                    if (selected) ids.remove(library.id) else ids.add(library.id)
                                    onEdit(ChannelFormEdit.Libraries(ids.firstOrNull().orEmpty(), ids.drop(1)))
                                }, verticalAlignment = Alignment.CenterVertically) {
                                    Checkbox(selected, null, enabled = editable); Text(library.name, Modifier.weight(1f))
                                }
                            }
                        }
                    }
                    item("media-title") {
                        Row(verticalAlignment = Alignment.CenterVertically) {
                            Text("Titles", style = MaterialTheme.typography.titleMedium, modifier = Modifier.weight(1f))
                            TextButton(onPick, enabled = editable && draft.request.library_id.isNotBlank()) { Text("+ Add") }
                        }
                    }
                    items(draft.request.source.media_ids, key = { "${it.kind}:${it.id}" }) { media ->
                        Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically) {
                            Text(labels(media) ?: media.kind.replaceFirstChar { it.uppercase() }, Modifier.weight(1f))
                            TextButton({ onEdit(ChannelFormEdit.ManualMedia(draft.request.source.media_ids.filterNot { it == media })) }, enabled = editable) { Text("Remove") }
                        }
                    }
                } else item("source") {
                    Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                        Text(when (model.source) { is FiniteSource.Collection -> "Collection source"; is FiniteSource.Filter -> "Saved filters"; is FiniteSource.Proposal -> "Saved programming"; else -> "Source" }, style = MaterialTheme.typography.titleMedium)
                        if (draft is ChannelAuthoringDraft.Collection) TextButton(onPick, enabled = editable) { Text("Choose collection") }
                    }
                }
                item("lineup") {
                    Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                        Row(verticalAlignment = Alignment.CenterVertically) {
                            Text("Lineup", style = MaterialTheme.typography.titleMedium, modifier = Modifier.weight(1f))
                            TextButton(onPreview, enabled = model.canPreview) { Text("Refresh") }
                        }
                        model.preview?.entries.orEmpty().forEach { Text(it.title) }
                        if (model.preview == null) Text("Preview unavailable.", color = ChannelPhoneColors.Muted)
                    }
                }
            }
        }
        item("save") {
            Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                model.issues.filter { it.field != "title" && it.code != "channel_definition_changed" &&
                    (!turnLengthControls || it.field !in setOf("turn_length", "episodes", "duration")) &&
                    !(turnLengthControls && it.code == "channel_policy_unavailable" && model.issues.any { issue -> issue.field in setOf("turn_length", "episodes", "duration") })
                }.take(1).forEach {
                    Text(when (it.code) { "channel_source_required" -> "Add a source."; "channel_library_unavailable" -> "Choose a library."; "channel_media_required" -> "Add a title."; else -> "Choose supported settings." }, color = MaterialTheme.colorScheme.error)
                }
                ChannelAuthoringActions(if (form.editingChannelId == null) "Save channel" else "Save changes", model.canSave, onCancel, onSave)
            }
        }
    }
}
}

/** Held candidate for the pending Sources proposal; advertised inputs use the existing form callback. */
@Composable
internal fun PhoneChannelTurnLengthControls(model: ChannelAuthoringReadModel.Personal, editable: Boolean, onEdit: (ChannelFormEdit) -> Unit) {
    val draft = (model.form.draft as ChannelAuthoringDraft.Personal).request.draft
    val input = model.form.turnLengthInput ?: channelTurnLengthInput(draft.turn_length)
    val offered = model.choices.turnLengths
    val available = input.kind in offered
    val issues = model.issues.filter { it.field in setOf("turn_length", "episodes", "duration") }
    var expanded by remember(model.form.key.binding, model.form.key.generation) { mutableStateOf(false) }
    fun label(kind: ChannelTurnLengthKind) = when (kind) {
        ChannelTurnLengthKind.OneItem -> "One item"
        ChannelTurnLengthKind.EpisodeCount -> "Episode count"
        ChannelTurnLengthKind.ApproximateTime -> "Approximate time"
    }
    Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
        Text("Turn length", style = MaterialTheme.typography.titleMedium)
        Box {
            ChannelButton(label(input.kind) + "  ⌄", editable && offered.isNotEmpty(), modifier = Modifier.fillMaxWidth()) { expanded = true }
            DropdownMenu(expanded && editable, { expanded = false }) {
                offered.forEach { kind -> DropdownMenuItem(text = { Text(label(kind)) }, onClick = { expanded = false; onEdit(ChannelFormEdit.TurnLengthKindEdit(kind)) }) }
            }
        }
        if (available) when (input.kind) {
            ChannelTurnLengthKind.OneItem -> Unit
            ChannelTurnLengthKind.EpisodeCount -> {
                OutlinedTextField(input.episodes, { onEdit(ChannelFormEdit.TurnEpisodeCountInput(it)) }, Modifier.fillMaxWidth(),
                    enabled = editable, label = { Text("Episodes per turn") }, singleLine = true,
                    keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Number), isError = issues.any { it.field == "episodes" })
                Text("Up to ${model.choices.maxTurnItems} episodes. A movie fills a turn.", color = ChannelPhoneColors.Muted, style = MaterialTheme.typography.bodySmall)
            }
            ChannelTurnLengthKind.ApproximateTime -> {
                Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(12.dp)) {
                    OutlinedTextField(input.minutes, { onEdit(ChannelFormEdit.TurnMinutesInput(it)) }, Modifier.weight(1f),
                        enabled = editable, label = { Text("Minutes") }, singleLine = true,
                        keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Number), isError = issues.any { it.field == "duration" })
                    OutlinedTextField(input.seconds, { onEdit(ChannelFormEdit.TurnSecondsInput(it)) }, Modifier.weight(1f),
                        enabled = editable, label = { Text("Seconds") }, singleLine = true,
                        keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Decimal), isError = issues.any { it.field == "duration" })
                }
                Text("Uses whole episodes or movies.", color = ChannelPhoneColors.Muted, style = MaterialTheme.typography.bodySmall)
            }
        }
        issues.firstOrNull()?.let { issue ->
            Text(when (issue.code) {
                "channel_turn_unavailable" -> "This turn length is unavailable."
                "channel_turn_count_required" -> "Enter an episode count."
                "channel_turn_count_limit" -> "Choose 1–${model.choices.maxTurnItems} episodes."
                "channel_turn_count_invalid" -> "Enter a positive whole number."
                "channel_turn_duration_required" -> "Enter a duration."
                "channel_turn_duration_invalid" -> "Enter a positive duration with seconds below 60."
                else -> "Review this turn length."
            }, color = MaterialTheme.colorScheme.error, style = MaterialTheme.typography.bodySmall)
        }
    }
}

@Composable
internal fun PhoneChannelSourceEditor(title: String, kind: String, choices: ChannelAuthoringChoices, settings: ChannelSourceSettings,
    retained: Boolean, editable: Boolean, canSave: Boolean, list: LazyListState,
    onChange: (ChannelSourceSettings) -> Unit, onBack: () -> Unit, onCancel: () -> Unit,
    onRemove: (() -> Unit)?, saveLabel: String, onSave: () -> Unit, recovery: @Composable () -> Unit = {}, modifier: Modifier = Modifier) {
    Box(modifier.fillMaxSize().imePadding(), contentAlignment = Alignment.TopCenter) {
    LazyColumn(Modifier.widthIn(max = 760.dp).fillMaxSize(), state = list, contentPadding = PaddingValues(20.dp), verticalArrangement = Arrangement.spacedBy(24.dp)) {
        item("heading") {
            Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                ChannelHeading(title, "Sources and forecast", onBack)
                Text(kind, color = ChannelPhoneColors.Muted)
            }
        }
        item("progress") {
            Column(verticalArrangement = Arrangement.spacedBy(12.dp)) {
                ChannelChoices("Progress", choices.progress, settings.progress, editable, { it.phoneLabel() }) { progress ->
                    onChange(settings.copy(progress = progress, startingPoint = if (progress == ProgressPolicy.Ordinary) null else settings.startingPoint,
                        caughtUp = if (progress == ProgressPolicy.Ordinary) CaughtUp.Wait else settings.caughtUp))
                }
                if (settings.progress == ProgressPolicy.Independent) Text("Resume elsewhere stays unchanged.", color = ChannelPhoneColors.Muted)
            }
        }
        if (settings.progress == ProgressPolicy.Independent) item("starting") {
            if (retained) {
                Text("Existing channel progress", style = MaterialTheme.typography.titleMedium)
            } else ChannelChoices("Where should it begin?", choices.startingPoints, settings.startingPoint, editable, { it.phoneLabel() }) { onChange(settings.copy(startingPoint = it)) }
        }
        if (kind == "Collection source") item("processing") {
            if (choices.processing.size == 1) {
                Text("Move to the next series", style = MaterialTheme.typography.titleMedium)
                Text(choices.processing.single().phoneLabel(), color = ChannelPhoneColors.Muted)
            } else ChannelChoices("Move to the next series", choices.processing, settings.processing, editable, { it.phoneLabel() }) { onChange(settings.copy(processing = it)) }
        }
        item("caught-up") {
            if (choices.caughtUp.size == 1) Text(choices.caughtUp.single().phoneLabel(), color = ChannelPhoneColors.Muted)
            else ChannelChoices("When caught up", choices.caughtUp, settings.caughtUp, editable && settings.progress == ProgressPolicy.Independent, { it.phoneLabel() }) { onChange(settings.copy(caughtUp = it)) }
        }
        item("save") {
            Column(verticalArrangement = Arrangement.spacedBy(12.dp)) {
                recovery()
                Text("Changes affect upcoming turns.", color = ChannelPhoneColors.Muted)
                ChannelAuthoringActions(saveLabel, canSave, onCancel, onSave)
                if (onRemove != null) TextButton(onRemove, enabled = editable) { Text("Remove source", color = MaterialTheme.colorScheme.error) }
            }
        }
    }
}
}
