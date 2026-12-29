package com.ferrex.android.ui.channels

import com.ferrex.android.ui.components.FeedbackKind
import com.ferrex.android.ui.components.FerrexFieldGuidance
import com.ferrex.android.ui.components.FerrexFeedback
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.LazyListState
import androidx.compose.foundation.lazy.itemsIndexed
import kotlin.math.roundToInt
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Modifier
import androidx.compose.ui.Alignment
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.semantics.clearAndSetSemantics
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.stateDescription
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
import com.ferrex.android.ui.theme.ModernBrowseTheme
import com.ferrex.android.ui.artwork.ChannelCover

/** Register the active source action with the TV shell across form changes. */
internal val LocalChannelSourceAction = staticCompositionLocalOf<Modifier> { Modifier }

@Composable
internal fun PhoneChannelSourceArtwork(source: PersonalSource, collectionArtwork: CollectionArtwork?, posterId: String?,
    title: String?, modifier: Modifier, mediaArtwork: PhoneChannelArtwork) {
    if (source is PersonalSource.Collection) EntityArtwork(ArtworkEntity("collection", source.collection_id), title ?: "Collection",
        modifier, fallback = collectionArtwork?.presentationOrLegacy()) { ChannelCover(title ?: "Collection", modifier) }
    else if (posterId == null) ChannelCover(title ?: "Series", modifier)
    else mediaArtwork(ImageRequestKey(posterId, BrowseImageCategory.Poster), title, modifier)
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
internal fun PhoneChannelAuthoring(model: ChannelAuthoringReadModel, editable: Boolean, list: LazyListState,
    libraries: List<LibraryInfo>, labels: (CollectionMediaId) -> String?, seriesTitle: (CollectionMediaId) -> String?, sourceLabel: (PersonalSource) -> String?,
    onEdit: (ChannelFormEdit) -> Unit, onPick: () -> Unit, onSource: (String) -> Unit,
    onBack: () -> Unit, onCancel: () -> Unit, onSave: () -> Unit, onPreview: () -> Unit, artwork: PhoneChannelArtwork,
    recovery: @Composable () -> Unit, modifier: Modifier = Modifier, maxEntries: Int = 50, maxSources: Int = 50,
    onReview: (Boolean) -> Unit = {}, previewing: Boolean = false, episodes: PhoneEpisodeActions? = null,
    libraryOf: (CollectionMediaId) -> String? = { null }) {
    val form = model.form
    val missing = form.outOfScopePicks(libraryOf)
    if (model.issues.any { it.code == "channel_definition_changed" }) {
        FerrexFeedback("The saved channel changed", "Your draft is here for comparison. Discard it to edit the latest version.", FeedbackKind.WarningToast)
    }
    val selection = (form.draft as? ChannelAuthoringDraft.Finite)?.request?.let {
        (listOf(it.library_id) + it.additional_library_ids).filter(String::isNotBlank)
    }.orEmpty()
    val personal = model as? ChannelAuthoringReadModel.Personal
    val turnLengthControls = personal != null && (personal.choices.turnLengths.any { it != ChannelTurnLengthKind.OneItem } ||
        form.turnLengthInput?.kind?.let { it != ChannelTurnLengthKind.OneItem } == true)
    var confirmSource by remember(form.key) { mutableStateOf<ChannelFormEdit?>(null) }
    var confirmDiscard by remember(form.key.generation) { mutableStateOf(false) }
    Box(modifier.fillMaxSize().imePadding(), contentAlignment = Alignment.TopCenter) {
        if (form.navigation.reviewing) {
            ChannelPreviewReview(model, seriesTitle, labels, artwork, { onReview(false) }, onPreview, onSave, recovery, previewing, episodes)
            return@Box
        }
        ChannelActionList(list, actions = {
            HorizontalDivider(color = ChannelPhoneColors.Raised)
            Column(Modifier.padding(vertical = 12.dp), verticalArrangement = Arrangement.spacedBy(6.dp)) {
                val issue = model.issues.firstOrNull()
                val preview = when (model) {
                    is ChannelAuthoringReadModel.Personal -> model.preview?.forecast?.turns?.sumOf { it.items.size }
                    is ChannelAuthoringReadModel.Finite -> model.preview?.entries?.size
                }
                Text(when {
                    missing.size == 1 -> "One title needs a library you haven’t selected."
                    missing.isNotEmpty() -> "${missing.size} titles need libraries you haven’t selected."
                    issue != null -> issue.hint()
                    previewing -> "Checking the play order…"
                    personal?.sources?.any { it.startingPointState == ChannelStartingPointState.RequiresChoice } == true -> "Open the marked source to choose where to start."
                    preview != null -> "${if (preview == 1) "1 title" else "$preview titles"} in this preview"
                    else -> "Check the play order before saving."
                }, color = ChannelPhoneColors.Muted, style = MaterialTheme.typography.bodySmall)
                ChannelAuthoringActions("Review lineup", model.canPreview && missing.isEmpty(), { confirmDiscard = true }, {
                    if (!previewing && (preview == null || !model.canSave)) onPreview()
                    onReview(true)
                }, cancelLabel = "Discard", cancelEnabled = editable)
            }
        }) {
            item("heading") {
                Column(verticalArrangement = Arrangement.spacedBy(10.dp)) {
                    val kind = when (form.draft) {
                        is ChannelAuthoringDraft.Personal -> "Personal channel"
                        is ChannelAuthoringDraft.Collection -> "Collection lineup"
                        is ChannelAuthoringDraft.Finite -> "Build a lineup"
                    }
                    ChannelHeading(if (form.editingChannelId == null) kind else "Edit channel", "Keep draft & go back", onBack)
                    ChannelInput(form.draft.title(), { onEdit(ChannelFormEdit.Title(it)) }, Modifier.fillMaxWidth(), enabled = editable,
                        label = "Channel name", placeholder = if (personal == null) "Friday movie night" else "Weeknight mix",
                        maxLines = 3, isError = model.issues.any { it.code == "channel_title_too_long" })
                    FerrexFieldGuidance("Choose a shorter name.".takeIf { model.issues.any { it.code == "channel_title_too_long" } })
                    recovery()
                }
            }
            when (model) {
                is ChannelAuthoringReadModel.Personal -> {
                    val draft = (form.draft as ChannelAuthoringDraft.Personal).request.draft
                    item("sources-heading") {
                        Column(verticalArrangement = Arrangement.spacedBy(4.dp)) {
                            Row(verticalAlignment = Alignment.CenterVertically) {
                                Text("Sources · ${draft.sources.size}", style = MaterialTheme.typography.titleLarge, modifier = Modifier.weight(1f))
                                ChannelButton("Add source", enabled = editable && draft.sources.size < maxSources, primary = draft.sources.isEmpty(), onClick = onPick)
                            }
                            Text(when {
                                draft.sources.size >= maxSources -> "This channel has reached its limit of $maxSources sources."
                                draft.sources.isEmpty() && form.editingChannelId != null -> "Saving without sources keeps your progress and current turn."
                                form.sourceDefaults != null -> "Reruns have their own progress. Choose where to start each source. It will repeat when caught up."
                                else -> "Each series or collection takes a turn. Choose a source to change its progress or repeats."
                            }, color = ChannelPhoneColors.Muted, style = MaterialTheme.typography.bodyMedium)
                        }
                    }
                    itemsIndexed(model.sources, key = { _, row -> row.source.source_id }) { index, row ->
                        val source = row.source
                        val title = row.title ?: sourceLabel(source.source) ?: if (source.source is PersonalSource.Collection) "Collection" else "Series"
                        Column(verticalArrangement = Arrangement.spacedBy(6.dp)) {
                            Row(Modifier.fillMaxWidth().channelFocus().clickable(enabled = editable, onClickLabel = "Edit $title") { onSource(source.source_id) },
                                verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(12.dp)) {
                                PhoneChannelSourceArtwork(source.source, row.collectionArtwork, row.posterId, title, Modifier.width(52.dp).aspectRatio(2f / 3f), artwork)
                                Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(4.dp)) {
                                    Text("${index + 1} · $title", style = MaterialTheme.typography.titleMedium)
                                    val kind = if (source.source is PersonalSource.Collection) "Collection" else "Series"
                                    Text("$kind · ${source.progress_policy.phoneLabel()}", color = ChannelPhoneColors.Muted, style = MaterialTheme.typography.bodySmall)
                                    if (source.caught_up == CaughtUp.Repeat) Text("Repeat when caught up", color = ChannelPhoneColors.Muted)
                                    if (source.source is PersonalSource.Collection) Text(source.collection_processing.phoneLabel(), color = ChannelPhoneColors.Muted, style = MaterialTheme.typography.bodySmall)
                                    if (row.startingPointState == ChannelStartingPointState.RequiresChoice)
                                        Text("Choose a starting point.", color = MaterialTheme.colorScheme.error)
                                }
                                Text("›", style = MaterialTheme.typography.titleLarge, color = ChannelPhoneColors.Accent)
                            }
                            if (draft.sources.size > 1) ReorderTitle(title, index, draft.sources.size, editable) { to ->
                                val ids = draft.sources.map { it.source_id }.toMutableList()
                                ids.add(to, ids.removeAt(index))
                                onEdit(ChannelFormEdit.SourceOrderIds(ids))
                            }
                            HorizontalDivider(color = ChannelPhoneColors.Raised)
                        }
                    }
                    item("order") {
                        Column(verticalArrangement = Arrangement.spacedBy(12.dp)) {
                            Text("Schedule", style = MaterialTheme.typography.titleLarge)
                            FlowRow(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                                model.choices.sourceOrders.forEach { order ->
                                    ChannelFilterChip(order == draft.source_order, { onEdit(ChannelFormEdit.SourceOrderEdit(order)) },
                                        enabled = editable, label = { Text(order.phoneLabel()) })
                                }
                            }
                            Text(if (draft.source_order == SourceOrder.ShuffledRounds) "Play every source once, then shuffle for another round."
                                else "Play from top to bottom, then start the next round.", color = ChannelPhoneColors.Muted, style = MaterialTheme.typography.bodyMedium)
                            if (turnLengthControls) PhoneChannelTurnLengthControls(model, editable, onEdit)
                            else Text("One episode or movie per turn.", color = ChannelPhoneColors.Muted)
                        }
                    }
                }
                is ChannelAuthoringReadModel.Finite -> {
                    val draft = form.draft
                    val manual = (draft as? ChannelAuthoringDraft.Finite)?.request?.source as? FiniteSource.Manual
                    val inputs = form.lineup
                    if (draft is ChannelAuthoringDraft.Finite && draft.replacing != null) {
                        item("restore-source") {
                            Column(verticalArrangement = Arrangement.spacedBy(6.dp)) {
                                Text("New selection", style = MaterialTheme.typography.titleMedium)
                                Text("Save after review to replace the original source. Your current run keeps its order.",
                                    color = ChannelPhoneColors.Muted)
                                ChannelButton("Restore original source", editable, modifier = LocalChannelSourceAction.current) { confirmSource = ChannelFormEdit.RestoreSource }
                            }
                        }
                    }
                    if (draft is ChannelAuthoringDraft.Finite && inputs != null) {
                        item("method") {
                            FlowRow(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                                ChannelFilterChip(manual != null, { onEdit(ChannelFormEdit.LineupMethod(false)) },
                                    label = { Text("Pick titles") }, enabled = editable)
                                ChannelFilterChip(manual == null, { onEdit(ChannelFormEdit.LineupMethod(true)) },
                                    label = { Text("Use filters") }, enabled = editable)
                            }
                        }
                        item("libraries") {
                            Column(verticalArrangement = Arrangement.spacedBy(6.dp)) {
                                Text("Libraries", style = MaterialTheme.typography.titleMedium)
                                Text(if (libraries.isEmpty()) "No movie or TV libraries are available." else if (manual == null) "Choose where to look for matches." else "Pick one or more libraries to browse.", color = ChannelPhoneColors.Muted)
                                FlowRow(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                                    libraries.forEach { library ->
                                        val selected = library.id in selection
                                        ChannelFilterChip(selected, onClick = {
                                            val ids = selection.toMutableList()
                                            if (selected) ids.remove(library.id) else ids.add(library.id)
                                            onEdit(ChannelFormEdit.Libraries(ids.firstOrNull().orEmpty(), ids.drop(1)))
                                        }, enabled = editable && (selected || selection.size < 50), label = {
                                            Text(if (library.id in missing.values) "${library.name} · Needed" else library.name)
                                        })
                                    }
                                }
                                val restored = (selection + missing.values).distinct()
                                if (selection.size >= 50 && libraries.size > 50) {
                                    Text("Choose up to 50 libraries.", color = ChannelPhoneColors.Muted)
                                }
                                if (missing.isNotEmpty() && restored.size <= 50 &&
                                    missing.values.all { it in form.key.binding.route.permittedLibraries }) {
                                    ChannelButton(if (missing.values.distinct().size == 1) "Include missing library" else "Include missing libraries", editable) {
                                        onEdit(ChannelFormEdit.Libraries(restored.first(), restored.drop(1)))
                                    }
                                }
                            }
                        }
                    }
                    if (manual != null) {
                        item("media-title") {
                            Row(verticalAlignment = Alignment.CenterVertically) {
                                Text("Titles · ${manual.media_ids.size}", style = MaterialTheme.typography.titleLarge, modifier = Modifier.weight(1f))
                                ChannelButton("Add titles", enabled = editable && libraries.any { it.id in selection } && manual.media_ids.size < 50,
                                    primary = manual.media_ids.isEmpty(), onClick = onPick)
                            }
                            Text("A series adds available unwatched episodes. To rewatch an episode or include a special, pick it individually.", color = ChannelPhoneColors.Muted)
                        }
                        itemsIndexed(manual.media_ids, key = { index, media -> "$index:${media.kind}:${media.id}" }) { index, media ->
                            Column {
                                val title = labels(media) ?: inputs?.origins?.get(media)?.label?.takeIf(String::isNotBlank)
                                    ?: media.kind.replaceFirstChar { it.uppercase() }
                                Text("${index + 1} · $title", style = MaterialTheme.typography.titleMedium)
                                missing[media]?.let { id ->
                                    val name = libraries.find { it.id == id }?.name ?: "this title’s library"
                                    Text("Select $name to include this title.", color = ChannelPhoneColors.Muted)
                                }
                                FlowRow(horizontalArrangement = Arrangement.spacedBy(4.dp)) {
                                    if (manual.media_ids.size > 1) ReorderTitle(title, index, manual.media_ids.size, editable) { to ->
                                        val ids = manual.media_ids.toMutableList()
                                        ids.add(to, ids.removeAt(index))
                                        onEdit(ChannelFormEdit.ManualMedia(ids))
                                    }
                                    ChannelTextButton({ onEdit(ChannelFormEdit.ManualMedia(manual.media_ids.filterIndexed { i, _ -> i != index })) }, enabled = editable,
                                        modifier = Modifier.semantics { contentDescription = "Remove $title at position ${index + 1}" }) { Text("Remove") }
                                }
                                HorizontalDivider(color = ChannelPhoneColors.Raised)
                            }
                        }
                    } else item("source") {
                        Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                            when (val source = model.source) {
                                is FiniteSource.Collection -> {
                                    val name = sourceLabel(PersonalSource.Collection(source.collection_id))
                                    Text(name ?: if (source.collection_id.isBlank()) "Select a collection" else "Selected collection", style = MaterialTheme.typography.titleMedium)
                                    ChannelButton(if (source.collection_id.isBlank()) "Choose collection" else "Change collection", editable, onClick = onPick)
                                }
                                is FiniteSource.Filter -> if (inputs != null) {
                                    LineupFilters(inputs, editable, onEdit)
                                } else {
                                    Text("Advanced filters", style = MaterialTheme.typography.titleMedium)
                                    Text("This lineup uses saved rules. Review runs them again and keeps the original filters and order.",
                                        color = ChannelPhoneColors.Muted)
                                }
                                is FiniteSource.Proposal -> {
                                    Text("Saved programming", style = MaterialTheme.typography.titleMedium)
                                    if (draft is ChannelAuthoringDraft.Finite) {
                                        Text(titleLimitLabel(draft.request.policy.max_entries), color = ChannelPhoneColors.Accent)
                                    }
                                    Text("You can rename this lineup. Review runs the saved selection again. Required titles stay in the lineup.",
                                        color = ChannelPhoneColors.Muted)
                                }
                                else -> Text("Choose the source for your lineup.")
                            }
                            if (form.editingChannelId != null && inputs == null &&
                                (model.source is FiniteSource.Proposal || model.source is FiniteSource.Filter)) {
                                ChannelButton("Replace source…", editable, modifier = LocalChannelSourceAction.current) { confirmSource = ChannelFormEdit.ReplaceSource }
                            }
                        }
                    }
                    val policy = when (draft) {
                        is ChannelAuthoringDraft.Finite -> draft.request.policy
                        is ChannelAuthoringDraft.Collection -> draft.request.policy
                        else -> null
                    }
                    if (policy != null && maxEntries > 1 && model.source !is FiniteSource.Proposal) item("limit") {
                        LineupLimit(policy.max_entries, maxEntries, manual?.media_ids?.size ?: 0, editable) { next ->
                            onEdit(ChannelFormEdit.FinitePolicy(policy.copy(max_entries = next)))
                        }
                    }
                }
            }
        }
    }
    confirmSource?.let { change ->
        val restore = change == ChannelFormEdit.RestoreSource
        AlertDialog(
            onDismissRequest = { confirmSource = null },
            title = { Text(if (restore) "Restore the original source?" else "Replace the saved source?") },
            text = {
                Text(if (restore) "Discard the new picks and filters and keep your edited channel name."
                     else "Start with new picks or filters. Required titles from the old selection won’t carry over. You can restore the original source until you save.")
            },
            confirmButton = {
                ChannelTextButton({
                    confirmSource = null
                    onEdit(change)
                }, enabled = editable) { Text(if (restore) "Restore source" else "Replace source") }
            },
            dismissButton = { ChannelKeepButton("Keep editing") { confirmSource = null } }
        )
    }
    if (confirmDiscard) AlertDialog(onDismissRequest = { confirmDiscard = false }, title = { Text("Discard these changes?") },
        confirmButton = { ChannelTextButton({ confirmDiscard = false; onCancel() }, enabled = editable) { Text("Discard") } },
        dismissButton = { ChannelKeepButton("Keep editing") { confirmDiscard = false } })
}

private fun titleLimitLabel(value: Int) = if (value == 1) "Up to 1 title" else "Up to $value titles"

/** Keep slider steps for keyboard and accessibility adjustment. The buttons
 * also let someone pick exactly one more episode on a narrow touch screen. */
@Composable
private fun LineupLimit(value: Int, maximum: Int, picks: Int, enabled: Boolean, change: (Int) -> Unit) {
    Text(titleLimitLabel(value), style = MaterialTheme.typography.titleMedium)
    Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
        FilledTonalIconButton({ change(value - 1) }, modifier = Modifier.channelFocus(), enabled = enabled && value > 1) {
            Text("−", Modifier.clearAndSetSemantics { contentDescription = "Decrease lineup limit" },
                style = MaterialTheme.typography.titleLarge)
        }
        Slider(value = value.toFloat(), onValueChange = {
            val next = it.roundToInt().coerceIn(1, maximum)
            if (next != value) change(next)
        }, modifier = Modifier.weight(1f).channelFocus().semantics {
            contentDescription = "Lineup limit"
            stateDescription = titleLimitLabel(value)
        }, valueRange = 1f..maximum.toFloat(), steps = maximum - 2, enabled = enabled,
            colors = SliderDefaults.colors(thumbColor = ModernBrowseTheme.Progress, activeTrackColor = ModernBrowseTheme.Progress,
                activeTickColor = Color.Transparent, inactiveTickColor = Color.Transparent))
        FilledTonalIconButton({ change(value + 1) }, modifier = Modifier.channelFocus(), enabled = enabled && value < maximum) {
            Text("+", Modifier.clearAndSetSemantics { contentDescription = "Increase lineup limit" },
                style = MaterialTheme.typography.titleLarge)
        }
    }
    if (picks > value) {
        Text("You picked $picks titles. Raise the limit to give each pick room, or check which ones fit in the preview.",
            color = ChannelPhoneColors.Accent, style = MaterialTheme.typography.bodyMedium)
    } else {
        Text("The lineup stops after the last available title.", color = ChannelPhoneColors.Muted, style = MaterialTheme.typography.bodySmall)
    }
}

@Composable
private fun LineupFilters(inputs: ChannelLineupInputs, editable: Boolean, onEdit: (ChannelFormEdit) -> Unit) {
    Text("Match all filters", style = MaterialTheme.typography.titleMedium)
    Text("Leave any field blank to include all matches. The lineup is fixed when you save it.", color = ChannelPhoneColors.Muted)
    ChannelInput(inputs.genre, { onEdit(ChannelFormEdit.Match(ChannelFilterField.Genre, it)) },
        Modifier.fillMaxWidth(), enabled = editable, label = "Genre contains",
        placeholder = "Comedy", singleLine = true)
    ChannelInput(inputs.title, { onEdit(ChannelFormEdit.Match(ChannelFilterField.Title, it)) },
        Modifier.fillMaxWidth(), enabled = editable, label = "Title contains",
        placeholder = "Night", singleLine = true)
    ChannelInput(inputs.minutes, { onEdit(ChannelFormEdit.Match(ChannelFilterField.Minutes, it)) },
        Modifier.fillMaxWidth(), enabled = editable, label = "Maximum minutes",
        isError = !inputs.validMinutes, keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Number),
        placeholder = "90", singleLine = true)
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun ReorderTitle(title: String, index: Int, size: Int, enabled: Boolean, move: (Int) -> Unit) {
    val item = "$title at position ${index + 1} of $size"
    FlowRow {
        ChannelTextButton({ move(index - 1) }, enabled = enabled && index > 0, modifier = Modifier.semantics { contentDescription = "Move up, $item" }) { Text("Move up") }
        ChannelTextButton({ move(index + 1) }, enabled = enabled && index < size - 1, modifier = Modifier.semantics { contentDescription = "Move down, $item" }) { Text("Move down") }
    }
}

private fun ChannelFormIssue.hint() = when (code) {
    "channel_title_required" -> "Name this channel to continue."
    "channel_title_too_long" -> "Choose a shorter name."
    "channel_source_required" -> "Add a source to see the next turns."
    "channel_library_unavailable" -> "Choose a library for your lineup."
    "channel_filter_runtime_invalid" -> "Enter whole minutes greater than zero."
    "channel_media_required" -> "Pick at least one title."
    "channel_collection_required" -> "Choose a collection to continue."
    "channel_definition_changed" -> "The saved channel has changed."
    "channel_turn_count_required", "channel_turn_count_limit", "channel_turn_count_invalid" -> "Check the number of episodes per turn."
    "channel_turn_duration_invalid", "channel_turn_duration_required" -> "Check the minutes and seconds per turn."
    "channel_capability_unavailable" -> "Refresh Channels to check available settings."
    else -> "Check your schedule and source settings."
}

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
        if (LocalChannelBackInShell.current) {
            ChannelChoices("Turn length", offered, input.kind, editable, ::label) {
                onEdit(ChannelFormEdit.TurnLengthKindEdit(it))
            }
        } else {
            Text("Turn length", style = MaterialTheme.typography.titleMedium)
            Box {
                ChannelButton(label(input.kind) + "  ⌄", editable && offered.isNotEmpty(), modifier = Modifier.fillMaxWidth()) { expanded = true }
                DropdownMenu(expanded && editable, { expanded = false }) {
                    offered.forEach { kind -> DropdownMenuItem(text = { Text(label(kind)) }, onClick = { expanded = false; onEdit(ChannelFormEdit.TurnLengthKindEdit(kind)) }) }
                }
            }
        }
        if (available) when (input.kind) {
            ChannelTurnLengthKind.OneItem -> Unit
            ChannelTurnLengthKind.EpisodeCount -> {
                ChannelInput(input.episodes, { onEdit(ChannelFormEdit.TurnEpisodeCountInput(it)) }, Modifier.fillMaxWidth(),
                    enabled = editable, label = "Episodes per turn", singleLine = true,
                    keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Number), isError = issues.any { it.field == "episodes" })
                Text("Up to ${model.choices.maxTurnItems} episodes. A movie fills a turn.", color = ChannelPhoneColors.Muted, style = MaterialTheme.typography.bodySmall)
            }
            ChannelTurnLengthKind.ApproximateTime -> {
                Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(12.dp)) {
                    ChannelInput(input.minutes, { onEdit(ChannelFormEdit.TurnMinutesInput(it)) }, Modifier.weight(1f),
                        enabled = editable, label = "Minutes", singleLine = true,
                        keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Number), isError = issues.any { it.field == "duration" })
                    ChannelInput(input.seconds, { onEdit(ChannelFormEdit.TurnSecondsInput(it)) }, Modifier.weight(1f),
                        enabled = editable, label = "Seconds", singleLine = true,
                        keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Decimal), isError = issues.any { it.field == "duration" })
                }
                Text("Uses whole episodes or movies.", color = ChannelPhoneColors.Muted, style = MaterialTheme.typography.bodySmall)
            }
        }
        FerrexFieldGuidance(issues.firstOrNull()?.let { issue ->
            when (issue.code) {
                "channel_turn_unavailable" -> "This turn length is unavailable."
                "channel_turn_count_required" -> "Enter an episode count."
                "channel_turn_count_limit" -> "Choose 1–${model.choices.maxTurnItems} episodes."
                "channel_turn_count_invalid" -> "Enter a positive whole number."
                "channel_turn_duration_required" -> "Enter a duration."
                "channel_turn_duration_invalid" -> "Enter a positive duration with seconds below 60."
                else -> "Review this turn length."
            }
        })
    }
}

@Composable
internal fun PhoneChannelSourceEditor(title: String, kind: String, choices: ChannelAuthoringChoices, settings: ChannelSourceSettings,
    retained: Boolean, editable: Boolean, canSave: Boolean, list: LazyListState,
    onChange: (ChannelSourceSettings) -> Unit, onBack: () -> Unit, onCancel: () -> Unit,
    onRemove: (() -> Unit)?, saveLabel: String, onSave: () -> Unit, recovery: @Composable () -> Unit = {}, modifier: Modifier = Modifier) {
    var removing by remember { mutableStateOf(false) }
    if (removing && onRemove != null) AlertDialog(onDismissRequest = { removing = false },
        title = { Text("Remove $title?") },
        text = { Text("This source will leave the rotation when you save the channel.") },
        dismissButton = { ChannelKeepButton("Keep source") { removing = false } },
        confirmButton = { ChannelTextButton({ removing = false; onRemove() }, enabled = editable) { Text("Remove") } })
    Box(modifier.fillMaxSize().imePadding(), contentAlignment = Alignment.TopCenter) {
        ChannelActionList(list, actions = {
            HorizontalDivider(color = ChannelPhoneColors.Raised)
            Column(Modifier.padding(vertical = 12.dp), verticalArrangement = Arrangement.spacedBy(6.dp)) {
                if (!canSave && editable && settings.progress == ProgressPolicy.Independent && settings.startingPoint == null)
                    Text("Choose where to start.", color = ChannelPhoneColors.Muted, style = MaterialTheme.typography.bodySmall)
                ChannelAuthoringActions(saveLabel, canSave, onCancel, onSave, cancelEnabled = editable)
            }
        }) {
            item("heading") {
                Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                    ChannelHeading(title, if (onRemove == null) "Choose source" else "Channel settings", onBack)
                    Text(kind, color = ChannelPhoneColors.Muted)
                }
            }
            item("progress") {
                Column(verticalArrangement = Arrangement.spacedBy(12.dp)) {
                    ChannelChoices("Watch history", choices.progress, settings.progress, editable, { it.phoneLabel() }) { progress ->
                        onChange(settings.copy(progress = progress, startingPoint = if (progress == ProgressPolicy.Ordinary) null else settings.startingPoint,
                            caughtUp = if (progress == ProgressPolicy.Ordinary) CaughtUp.Wait else settings.caughtUp))
                    }
                    Text(if (settings.progress == ProgressPolicy.Independent) "Only the channel remembers where you stop. Everyone’s library history stays unchanged."
                        else "Library history updates for everyone who watches. With shared progress, the group keeps one saved place.", color = ChannelPhoneColors.Muted)
                }
            }
            if (settings.progress == ProgressPolicy.Independent) item("starting") {
                if (retained) {
                    Text("Keep the existing saved place", style = MaterialTheme.typography.titleMedium)
                } else ChannelChoices("Individual starting point", choices.startingPoints, settings.startingPoint, editable, { it.phoneLabel() }) { onChange(settings.copy(startingPoint = it)) }
            }
            if (kind == "Collection source") item("processing") {
                if (choices.processing.size == 1) {
                    Text("Move to the next series", style = MaterialTheme.typography.titleMedium)
                    Text(choices.processing.single().phoneLabel(), color = ChannelPhoneColors.Muted)
                } else ChannelChoices("Move to the next series", choices.processing, settings.processing, editable, { it.phoneLabel() }) { onChange(settings.copy(processing = it)) }
            }
            item("caught-up") {
                if (settings.progress == ProgressPolicy.Ordinary) Text(if (CaughtUp.Repeat in choices.caughtUp && ProgressPolicy.Independent in choices.progress)
                    "Wait for new episodes when caught up. Choose Independent for reruns." else "Wait for new episodes when caught up.", color = ChannelPhoneColors.Muted)
                else if (choices.caughtUp.size == 1) Text(choices.caughtUp.single().phoneLabel(), color = ChannelPhoneColors.Muted)
                else ChannelChoices("When caught up", choices.caughtUp, settings.caughtUp, editable && settings.progress == ProgressPolicy.Independent, { it.phoneLabel() }) { onChange(settings.copy(caughtUp = it)) }
            }
            item("save") {
                Column(verticalArrangement = Arrangement.spacedBy(12.dp)) {
                    recovery()
                    Text("Review and save the channel to apply these settings to upcoming turns.", color = ChannelPhoneColors.Muted)
                    if (onRemove != null) ChannelTextButton({ removing = true }, enabled = editable) { Text("Remove source", color = MaterialTheme.colorScheme.error) }
                }
            }
        }
    }
}
