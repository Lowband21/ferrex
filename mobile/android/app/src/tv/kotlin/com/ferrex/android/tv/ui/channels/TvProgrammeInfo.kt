package com.ferrex.android.tv.ui.channels

import com.ferrex.android.ui.components.FeedbackKind
import com.ferrex.android.ui.components.FerrexFeedback
import androidx.compose.foundation.gestures.animateScrollBy
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.*
import androidx.compose.runtime.*
import androidx.compose.ui.Modifier
import androidx.compose.ui.unit.dp
import com.ferrex.android.core.channels.*
import com.ferrex.android.tv.ui.*
import com.ferrex.android.tv.ui.foundation.*
import com.ferrex.android.ui.channels.*
import com.ferrex.android.ui.theme.ModernBrowseTheme
import kotlinx.coroutines.launch

@Composable
internal fun TvProgrammeInfo(
    board: ChannelBoardReadModel, section: ProgrammeSection, options: StandardDesktopChannelsCapabilityV1?,
    reads: ChannelProgrammeReads, fence: ChannelFeatureFence, library: ChannelLibrary, focus: TvFocusRestorer,
    close: () -> Unit,
) {
    val list = rememberLazyListState()
    val scope = rememberCoroutineScope()
    val earlier by remember { derivedStateOf { list.canScrollBackward } }
    val later by remember { derivedStateOf { list.canScrollForward } }
    fun scroll(direction: Int) {
        val info = list.layoutInfo
        val amount = (info.viewportEndOffset - info.viewportStartOffset).coerceAtLeast(60) * .75f
        scope.launch { list.animateScrollBy(amount * direction) }
    }
    Column(Modifier.fillMaxSize()) {
        TvButtonRow(buildList {
            add(TvButtonAction("back", "Programme", TvActionRole.Back, onSelect = close))
            if (earlier || later) {
                add(TvButtonAction("previous", "Page up", TvActionRole.Cache, earlier) { scroll(-1) })
                add(TvButtonAction("next", "Page down", TvActionRole.Cache, later) { scroll(1) })
            }
        }, focusRestorer = focus, surfaceKey = "channel-records", autoFocus = true, compact = true)
        Box(Modifier.fillMaxWidth().weight(1f)) {
            PhoneChannelTheme {
                PhoneProgrammeSection(section, board, fence, reads, options, library::sourceLabel, library::episodeSeriesTitle,
                    back = close, edit = null, list = list)
            }
        }
    }
}

@Composable
internal fun TvUpdatedLineup(choice: UpdatedChannelLineup, p: TvChannelPresentation, panels: TvChannelPanels) {
    val current = (p.board as? ChannelBoardReadModel.Finite)?.updated == choice
    val preview = choice.definition.preview
    if (current && preview.warnings.isNotEmpty()) {
        FerrexFeedback("Check the updated lineup", preview.warnings.distinct().joinToString("\n\n"), FeedbackKind.WarningToast)
    }
    val list = rememberLazyListState()
    val scope = rememberCoroutineScope()
    val earlier by remember { derivedStateOf { list.canScrollBackward } }
    val later by remember { derivedStateOf { list.canScrollForward } }
    fun scroll(direction: Int) {
        val info = list.layoutInfo
        val amount = (info.viewportEndOffset - info.viewportStartOffset).coerceAtLeast(60) * .75f
        scope.launch { list.animateScrollBy(amount * direction) }
    }
    Column(Modifier.fillMaxSize(), verticalArrangement = Arrangement.spacedBy(12.dp)) {
        TvCompactText("Updated lineup", TvCompactTextRole.Heading)
        TvCompactText(if (current) choice.explanation else "This lineup changed. Return to the programme and review it again.", maxLines = 3)
        TvButtonRow(buildList {
            add(TvButtonAction("cancel", "Cancel", TvActionRole.Back, onSelect = panels::back))
            if (current) {
                if (earlier || later) {
                    add(TvButtonAction("previous", "Page up", TvActionRole.Cache, earlier) { scroll(-1) })
                    add(TvButtonAction("next", "Page down", TvActionRole.Cache, later) { scroll(1) })
                }
                add(TvButtonAction("start", "Start updated lineup", TvActionRole.Primary) { panels.act(p.actions.startUpdated(choice)) })
            }
        }, focusRestorer = null, surfaceKey = "channel-updated", autoFocus = true, compact = true)
        if (current) LazyColumn(Modifier.fillMaxWidth().weight(1f), state = list, verticalArrangement = Arrangement.spacedBy(12.dp)) {
            itemsIndexed(preview.entries) { index, item ->
                Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(12.dp)) {
                    TvCompactText((index + 1).toString().padStart(2, '0'), TvCompactTextRole.Control)
                    Column(Modifier.weight(1f)) {
                        TvCompactText(item.title, TvCompactTextRole.Section, maxLines = 3)
                        if (item.resume_position_ms >= 1000)
                            TvCompactText("Resume at ${channelTime(item.resume_position_ms)}", TvCompactTextRole.Metadata)
                    }
                    if (item.locked) TvCompactText("Required", TvCompactTextRole.Control)
                }
            }
        }
    }
}

/** Remote edits keep focus on the occurrence that moved. Save is the only
 * action that sends an order, and a newer session invalidates the whole edit. */
@Composable
internal fun TvUpcoming(base: FiniteChannelSession, p: TvChannelPresentation, panels: TvChannelPanels,
    manager: TvChannelManagement, focus: TvFocusRestorer) {
    var edit by remember(base) { mutableStateOf(UpcomingEdit(base)) }
    var selected by remember(base) { mutableStateOf<String?>(null) }
    var confirming by remember(base) { mutableStateOf(false) }
    var discarding by remember(base) { mutableStateOf(false) }
    val list = rememberLazyListState()
    val session = (p.board as? ChannelBoardReadModel.Finite)?.session
    val current = base == session && p.board?.board?.canEdit == true && manager.active()
    val shown = edit
    val selectedIndex = selected?.let(shown.ids::indexOf) ?: -1
    val active = shown.rows.getOrNull(selectedIndex)
    fun modify(next: UpcomingEdit) {
        if (current && !confirming && !discarding && shown === edit && active?.occurrence_id == selected) {
            edit = next
            if (selected !in next.ids) selected = null
        }
    }
    LaunchedEffect(selectedIndex, selected) {
        if (selectedIndex >= 0) list.animateScrollToItem(selectedIndex)
    }
    fun close() {
        if (current && edit.changed) discarding = true else panels.back()
    }
    androidx.activity.compose.BackHandler(enabled = manager.active()) {
        when {
            !current -> panels.back()
            discarding -> discarding = false
            confirming -> confirming = false
            selected != null -> selected = null
            else -> close()
        }
    }
    if (discarding && current) {
        Column(Modifier.fillMaxSize(), verticalArrangement = Arrangement.spacedBy(12.dp)) {
            TvCompactText("Discard changes to this run?", TvCompactTextRole.Heading)
            TvButtonRow(listOf(
                TvButtonAction("keep", "Keep editing", TvActionRole.Back) { discarding = false },
                TvButtonAction("discard", "Discard changes", TvActionRole.Destructive, onSelect = panels::back),
            ), surfaceKey = "channel-order-discard", autoFocus = true, compact = true)
        }
        return
    }
    if (confirming && current) {
        TvUpcomingReview(edit, back = { confirming = false }, apply = {
            if (confirming && shown === edit && shown.canReview) panels.act(manager.apply(shown))
        })
        return
    }
    Column(Modifier.fillMaxSize(), verticalArrangement = Arrangement.spacedBy(8.dp)) {
        TvCompactText("Edit upcoming", TvCompactTextRole.Heading)
        if (!current) TvCompactText("The lineup changed. Return to the programme to review the current order.")
        else TvCompactText(if (active == null) "Select a title to move it or remove it. Required titles stay in the lineup."
            else "${selectedIndex + 1} of ${shown.rows.size}    ·    ${active.title}", maxLines = 2)
        val cancel = TvButtonAction("cancel", if (current && edit.changed) "Discard…" else "Cancel",
            TvActionRole.Back, onSelect = ::close)
        val actions = when {
            !current -> listOf(cancel)
            active != null -> buildList {
                add(TvButtonAction("done", "Done", TvActionRole.Back) { selected = null })
                add(TvButtonAction("up", "Earlier", TvActionRole.Cache, selectedIndex > 0) { modify(shown.move(selectedIndex, -1)) })
                add(TvButtonAction("down", "Later", TvActionRole.Cache, selectedIndex < shown.rows.lastIndex) { modify(shown.move(selectedIndex, 1)) })
                if (shown.rows.size >= 4) {
                    add(TvButtonAction("first", "Move to start", TvActionRole.Cache, selectedIndex > 0) {
                        modify(shown.move(selectedIndex, -selectedIndex))
                    })
                    add(TvButtonAction("last", "Move to end", TvActionRole.Cache, selectedIndex < shown.rows.lastIndex) {
                        modify(shown.move(selectedIndex, shown.rows.lastIndex - selectedIndex))
                    })
                }
                if (!active.locked) add(TvButtonAction("remove", "Remove", TvActionRole.Destructive) {
                    modify(shown.remove(selectedIndex))
                })
            }
            else -> listOf(cancel,
                TvButtonAction("undo", "Undo", TvActionRole.Cache, shown.canUndo) { modify(shown.undo()) },
                TvButtonAction("review", "Review order", TvActionRole.Primary, shown.canReview) { if (shown === edit && shown.canReview && selected == null) confirming = true },
            )
        }
        key(selected, current) {
            TvButtonRow(actions, focusRestorer = focus, surfaceKey = if (active == null)
                "channel-order" else "channel-edit-occurrence", autoFocus = true, compact = true)
        }
        LazyColumn(Modifier.weight(1f).tvCompactFocusViewport(), state = list, contentPadding = PaddingValues(TvCompactGeometry.focusViewportInset),
            verticalArrangement = Arrangement.spacedBy(8.dp)) {
            if (!current) return@LazyColumn
            if (edit.rows.isEmpty()) item {
                TvCompactText(if (base.has_started) "Playback will stop after this programme."
                    else "Undo a removal to keep at least one title.")
            }
            itemsIndexed(edit.rows, key = { _, row -> row.occurrence_id }) { index, row ->
                val position = index + 1
                val original = base.upcoming.indexOf(row) + 1
                val context = listOfNotNull(
                    if (row.locked) "Required" else null,
                    if (position != original) "Previously $original" else null,
                    row.duration_ms?.let(::channelTime),
                ).joinToString(" · ")
                val label = "$position. ${row.title}" + if (context.isEmpty()) "" else ". $context"
                TvCompactButton(label, {
                    if (shown === edit && !confirming && !discarding) selected = row.occurrence_id
                }, Modifier.fillMaxWidth(), selected = selected == row.occurrence_id,
                    containerColor = ModernBrowseTheme.DetailsAction) {
                    TvCompactText(position.toString().padStart(2, '0'), TvCompactTextRole.Control,
                        Modifier.width(40.dp), color = ModernBrowseTheme.Teal)
                    TvCompactText(row.title, TvCompactTextRole.WideTitle, Modifier.weight(1f), maxLines = 2)
                    if (context.isNotEmpty()) TvCompactText(context, TvCompactTextRole.Control,
                        Modifier.padding(start = 12.dp), color = if (row.locked) ModernBrowseTheme.Teal else ModernBrowseTheme.Muted)
                }
            }
        }
    }
}

/** Keep long reviews scrollable even though the rows are no longer editable.
 * Up and Down work from any action without moving focus onto Apply. */
@Composable
internal fun TvUpcomingReview(edit: UpcomingEdit, back: () -> Unit, apply: () -> Unit) {
    val list = rememberLazyListState()
    val scope = rememberCoroutineScope()
    val earlier by remember { derivedStateOf { list.canScrollBackward } }
    val later by remember { derivedStateOf { list.canScrollForward } }
    fun scroll(direction: Int): Boolean {
        if ((direction < 0 && !earlier) || (direction > 0 && !later)) return false
        val info = list.layoutInfo
        val amount = (info.viewportEndOffset - info.viewportStartOffset).coerceAtLeast(60) * .75f
        scope.launch { list.animateScrollBy(amount * direction) }
        return true
    }
    Column(Modifier.fillMaxSize(), verticalArrangement = Arrangement.spacedBy(8.dp)) {
        TvCompactText("Review order", TvCompactTextRole.Heading)
        TvCompactText(when {
            edit.rows.isEmpty() -> "Playback will stop after this programme. Your saved lineup stays the same."
            else -> "${edit.rows.size} in this run  ·  ${edit.removed.size} removed  ·  Your saved lineup stays the same."
        })
        TvButtonRow(buildList {
            add(TvButtonAction("back", "Keep editing", TvActionRole.Back, onSelect = back))
            if (earlier || later) {
                add(TvButtonAction("previous", "Page up", TvActionRole.Cache, earlier) { scroll(-1) })
                add(TvButtonAction("next", "Page down", TvActionRole.Cache, later) { scroll(1) })
            }
            add(TvButtonAction("save", "Apply order", TvActionRole.Primary, edit.canReview, onSelect = apply))
        }, surfaceKey = "channel-review-order", autoFocus = true, compact = true,
            onMoveDown = { scroll(1) }, onMoveUp = { scroll(-1) })
        LazyColumn(Modifier.weight(1f).fillMaxWidth(), state = list, verticalArrangement = Arrangement.spacedBy(12.dp)) {
            itemsIndexed(edit.rows, key = { _, row -> row.occurrence_id }) { index, row ->
                val original = edit.base.upcoming.indexOf(row)
                val label = buildString {
                    append("${index + 1}    ${row.title}")
                    if (row.locked) append("    ·    Required")
                    if (original != index) append("    ·    Previously ${original + 1}")
                }
                TvCompactText(label, TvCompactTextRole.Control)
            }
            if (edit.removed.isNotEmpty()) {
                item { TvCompactText("Removed from this run", TvCompactTextRole.Heading) }
                items(edit.removed, key = { it.occurrence_id }) { row ->
                    TvCompactText("Previously ${edit.base.upcoming.indexOf(row) + 1}    ${row.title}")
                }
            }
        }
    }
}
