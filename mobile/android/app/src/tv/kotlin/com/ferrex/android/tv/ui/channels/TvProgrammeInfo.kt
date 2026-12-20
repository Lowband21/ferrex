package com.ferrex.android.tv.ui.channels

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
            items(preview.warnings.distinct()) { TvCompactText(it, TvCompactTextRole.Metadata, maxLines = 3) }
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
    var confirming by remember { mutableStateOf(false) }
    val list = rememberLazyListState()
    val session = (p.board as? ChannelBoardReadModel.Finite)?.session
    val current = base == session && p.board?.board?.canEdit == true && manager.active()
    val selectedIndex = selected?.let(edit.ids::indexOf) ?: -1
    val active = edit.rows.getOrNull(selectedIndex)
    LaunchedEffect(selectedIndex, selected) {
        if (selectedIndex >= 0) list.animateScrollToItem(selectedIndex)
    }
    androidx.activity.compose.BackHandler(enabled = manager.active() && (confirming || selected != null)) {
        if (confirming) confirming = false else selected = null
    }
    Column(Modifier.fillMaxSize(), verticalArrangement = Arrangement.spacedBy(8.dp)) {
        TvCompactText("Edit upcoming", TvCompactTextRole.Heading)
        if (!current) TvCompactText("The lineup changed. Return to the programme to review the current order.")
        else if (confirming) TvCompactText("Apply this order with ${edit.rows.size} upcoming titles? ${edit.removed.size} removed.")
        else TvCompactText(if (active == null) "Select a title to move it or remove it. Required titles stay in the lineup."
            else active.title, maxLines = 2)
        val cancel = TvButtonAction("cancel", "Cancel", TvActionRole.Back, onSelect = panels::back)
        val actions = when {
            !current -> listOf(cancel)
            confirming -> listOf(
                TvButtonAction("back", "Keep editing", TvActionRole.Back) { confirming = false },
                TvButtonAction("save", "Apply order", TvActionRole.Primary) { panels.act(manager.apply(edit)) },
            )
            active != null -> listOf(
                TvButtonAction("done", "Done", TvActionRole.Back) { selected = null },
                TvButtonAction("up", "Earlier", TvActionRole.Cache, selectedIndex > 0) { edit = edit.move(selectedIndex, -1) },
                TvButtonAction("down", "Later", TvActionRole.Cache, selectedIndex + 1 < edit.rows.size) { edit = edit.move(selectedIndex, 1) },
                TvButtonAction("remove", if (active.locked) "Required" else "Remove", TvActionRole.Destructive, !active.locked) {
                    edit = edit.remove(selectedIndex)
                    selected = null
                },
            )
            else -> listOf(cancel,
                TvButtonAction("undo", "Undo", TvActionRole.Cache, edit.canUndo) { edit = edit.undo() },
                TvButtonAction("review", "Review order", TvActionRole.Primary, edit.changed) { confirming = true },
            )
        }
        key(confirming, selected, current) {
            TvButtonRow(actions, focusRestorer = if (confirming) null else focus, surfaceKey = if (active == null)
                "channel-order" else "channel-edit-occurrence", autoFocus = true, compact = true)
        }
        LazyColumn(Modifier.weight(1f).tvCompactFocusViewport(), state = list, contentPadding = PaddingValues(TvCompactGeometry.focusViewportInset),
            verticalArrangement = Arrangement.spacedBy(8.dp)) {
            if (edit.rows.isEmpty()) item { TvCompactText("No more titles. You can undo changes before applying the order.") }
            itemsIndexed(edit.rows, key = { _, row -> row.occurrence_id }) { index, row ->
                val label = "${index + 1}    ${row.title}" + if (row.locked) "    ·    Required" else ""
                TvCompactButton(label, { selected = row.occurrence_id }, Modifier.fillMaxWidth(),
                    enabled = current && !confirming, selected = selected == row.occurrence_id) {
                    TvCompactText(label, TvCompactTextRole.Control, maxLines = 2)
                }
            }
        }
    }
}
