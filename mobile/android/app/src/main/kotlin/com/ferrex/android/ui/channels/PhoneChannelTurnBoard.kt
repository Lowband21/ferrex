package com.ferrex.android.ui.channels

import com.ferrex.android.ui.components.FerrexFeedback
import com.ferrex.android.ui.components.FeedbackKind
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.LazyListState
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.lazy.itemsIndexed
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.PlayArrow
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import com.ferrex.android.ui.components.PhonePageColumn
import com.ferrex.android.core.artwork.ArtworkEntity
import com.ferrex.android.core.channels.*
import com.ferrex.android.core.image.BrowseImageCategory
import com.ferrex.android.core.image.ImageRequestKey
import com.ferrex.android.ui.artwork.EditArtworkButton
import com.ferrex.android.ui.artwork.EntityArtwork
import com.ferrex.android.ui.theme.ModernBrowseTheme

internal typealias PhoneChannelArtwork = @Composable (ImageRequestKey?, String?, Modifier) -> Unit

@OptIn(ExperimentalLayoutApi::class)
@Composable
internal fun PhoneChannelTurnBoard(model: ChannelBoardReadModel, list: LazyListState, onBack: () -> Unit,
    onManage: () -> Unit, onPlay: () -> Unit, onNext: () -> Unit, onForecast: () -> Unit,
    artwork: PhoneChannelArtwork, recovery: @Composable () -> Unit, modifier: Modifier = Modifier,
    currentFence: ChannelFeatureFence? = null,
    onApplyUpcoming: ((FiniteChannelSession, List<String>) -> Boolean)? = null,
    displayedRemotePlay: ChannelDisplayedRemotePlay? = null,
    onDetails: ((ChannelItemPresentation) -> Unit)? = null,
    onRelease: (() -> Unit)? = null,
    onUpdated: ((UpdatedChannelLineup) -> Unit)? = null,
    onPlayAlone: (() -> Unit)? = null,
    reads: ChannelProgrammeReads? = null, options: StandardDesktopChannelsCapabilityV1? = null,
    sourceLabel: (PersonalSource) -> String? = { null },
    seriesTitle: (com.ferrex.android.core.collections.CollectionMediaId) -> String? = { null },
    onVisibilityChanged: () -> Unit = {},
    onVisibleProgramme: (Set<String>) -> Unit = {}) {
    val board = model.board
    if (board.notices.isNotEmpty()) FerrexFeedback("Channel", board.notices.map { it.message }.distinct().joinToString("\n\n"),
        FeedbackKind.WarningToast, subject = board.channelId)
    val personal = model as? ChannelBoardReadModel.Personal
    val finite = (model as? ChannelBoardReadModel.Finite)?.session
    val revision = when (model) {
        is ChannelBoardReadModel.Personal -> model.definition.revision
        is ChannelBoardReadModel.Finite -> model.definition.revision
    }
    var section by remember(currentFence, revision) { mutableStateOf<ProgrammeSection?>(null) }
    val tab = section
    if (tab != null && currentFence != null && reads != null) {
        key(currentFence, revision, tab) {
            PhoneProgrammeSection(tab, model, currentFence, reads, options, sourceLabel, seriesTitle, { section = null }, onManage.takeIf { board.sourceEditable })
        }
        return
    }
    val shared = model.playChoices.shared
    val current = board.current?.items?.firstOrNull()
    val remainder = board.current?.items.orEmpty().drop(1)
    val forecastDetails = onDetails?.takeUnless { board.forecastStale }
    var editing by remember(currentFence) { mutableStateOf<FiniteChannelSession?>(null) }
    val publishVisible by rememberUpdatedState(onVisibleProgramme)
    LaunchedEffect(list, currentFence) {
        snapshotFlow { list.layoutInfo.visibleItemsInfo.mapNotNull { it.key as? String }.toSet() }
            .collect { publishVisible(it) }
    }
    DisposableEffect(currentFence) {
        val release = onVisibleProgramme
        onDispose { release(emptySet()) }
    }
    Box(modifier.fillMaxSize(), contentAlignment = Alignment.TopCenter) {
        BoxWithConstraints(Modifier.widthIn(max = 1040.dp).fillMaxSize()) {
            val expanded = maxWidth >= 760.dp * LocalDensity.current.fontScale.coerceAtLeast(1f)
            // Keep the rest of this turn ahead of every forecast, even on wide screens.
            val next = board.future.firstOrNull()?.takeIf { expanded && remainder.isEmpty() }
            PhonePageColumn(Modifier.fillMaxSize(), state = list, contentPadding = PaddingValues(20.dp),
                verticalArrangement = Arrangement.spacedBy(18.dp)) {
                item("heading") {
                    Column {
                        TextButton(onBack, contentPadding = PaddingValues(horizontal = 4.dp)) { Text("‹ Channels") }
                        Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(16.dp)) {
                            val entity = ArtworkEntity("channel", board.channelId)
                            EntityArtwork(entity, board.title, Modifier.width(88.dp).aspectRatio(1.5f))
                            Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(4.dp)) {
                                Text(if (personal != null) "Personal channel" else "Saved lineup",
                                    style = MaterialTheme.typography.labelLarge, color = ChannelPhoneColors.Accent)
                                ChannelHeading(board.title)
                            }
                        }
                        FlowRow(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                            if (board.sourceEditable) TextButton(onManage, enabled = board.canEdit) {
                                Text(if (personal != null) "Edit sources & schedule" else "Edit saved lineup")
                            }
                            if (reads != null && currentFence != null) {
                                if (personal != null) TextButton({ section = ProgrammeSection.Schedule }) { Text("Schedule") }
                                if (options?.recent_activity_version == 1) TextButton({ section = ProgrammeSection.Activity }) { Text("Recent activity") }
                            }
                            if (board.access?.is_owner == false) {
                                Text("${board.access.visibility.replaceFirstChar { it.uppercase() }} · View only",
                                    style = MaterialTheme.typography.bodyMedium)
                            } else {
                                com.ferrex.android.ui.sharing.VisibilityButton(
                                    com.ferrex.android.core.collections.SharingTarget(
                                        com.ferrex.android.core.collections.SharingKind.Channel, board.channelId),
                                    board.title, board.canEdit, board.access?.visibility, onVisibilityChanged)
                                if (board.canEdit) EditArtworkButton(ArtworkEntity("channel", board.channelId), board.title)
                            }
                        }
                        recovery()
                    }
                }
                item("current") {
                    Row(horizontalArrangement = Arrangement.spacedBy(20.dp), verticalAlignment = Alignment.Top) {
                        Surface(modifier = Modifier.weight(1f), color = ChannelPhoneColors.Surface, shape = RoundedCornerShape(12.dp)) {
                            Column(Modifier.padding(16.dp), verticalArrangement = Arrangement.spacedBy(14.dp)) {
                                Text(when {
                                    shared -> "Shared progress"
                                    finite != null && current != null -> "Title ${finite.cursor + 1} of ${finite.lineup.entries.size}"
                                    current == null -> "Channel status"
                                    personal?.session?.replayingItem == true -> "Replay"
                                    remainder.isNotEmpty() -> "Current turn · ${remainder.size + 1} titles left"
                                    else -> "Current programme"
                                }, style = MaterialTheme.typography.labelLarge, color = ChannelPhoneColors.Accent)
                                if (shared) board.access?.shared_bookmark?.let { place ->
                                    Text(place.title, style = MaterialTheme.typography.titleLarge)
                                    ChannelProgress(place.position_ms, null)
                                }
                                else if (current != null) ChannelTurnItem(current, artwork, current = true, onDetails = onDetails)
                                else Text(when {
                                    finite?.status == FiniteSessionStatus.Exhausted -> "Lineup finished."
                                    personal?.definition?.sources?.isEmpty() == true -> "Add a series or collection to start watching."
                                    personal?.session?.status == PersonalSessionStatus.Waiting -> "You’re caught up. Check back for new episodes."
                                    personal?.session?.status == PersonalSessionStatus.NeedsAttention -> "This channel needs attention."
                                    finite == null && personal?.session == null -> "Checking your saved place…"
                                    finite != null -> "This lineup is empty."
                                    else -> "Ready to start. See what’s coming up below."
                                }, style = MaterialTheme.typography.titleMedium)
                                PlaybackActions(model, currentFence, displayedRemotePlay, onPlay, onNext, onUpdated, onPlayAlone)
                                if (!shared && onRelease != null) TextButton(onRelease) { Text("Exit channel and keep my place") }
                            }
                        }
                        if (next != null) Column(Modifier.weight(1f).padding(vertical = 12.dp), verticalArrangement = Arrangement.spacedBy(12.dp)) {
                            Text("Up next", style = MaterialTheme.typography.labelLarge, color = ChannelPhoneColors.Accent)
                            next.items.forEach { ChannelTurnItem(it, artwork, prominent = true, onDetails = forecastDetails) }
                            if (next.partial) Text(channelPartialTurnLabel(board.hasMore && board.future.size == 1), color = ChannelPhoneColors.Muted)
                        }
                    }
                }
                if (remainder.isNotEmpty()) item("remainder-title") { Text(if (personal?.session?.replayNext != null) "Next title" else "Then in this turn", style = MaterialTheme.typography.titleMedium) }
                items(remainder, key = { "current:${it.key}" }) { ChannelTurnItem(it, artwork, onDetails = onDetails) }
                if (!shared) item("future-title") {
                    Column(verticalArrangement = Arrangement.spacedBy(6.dp)) {
                        FlowRow(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                            Text(if (next == null) "Up next" else "Later", style = MaterialTheme.typography.titleLarge, modifier = Modifier.align(Alignment.CenterVertically).weight(1f))
                            TextButton(onForecast) { Text("Refresh") }
                            if (finite != null && finite.upcoming.isNotEmpty() && finite.status != FiniteSessionStatus.Exhausted && onApplyUpcoming != null)
                                TextButton({ editing = finite }, enabled = board.canEdit) { Text("Edit upcoming") }
                        }
                        if (personal != null) Text(when {
                            board.forecastStale -> "This preview may have changed. Refresh to check."
                            personal.definition.source_order == SourceOrder.ShuffledRounds -> "Preview · sources shuffle each round."
                            else -> "Preview · sources take turns in order."
                        }, color = ChannelPhoneColors.Muted, style = MaterialTheme.typography.bodySmall)
                    }
                }
                itemsIndexed(if (next != null) board.future.drop(1) else board.future, key = { _, turn -> "future:${turn.key}" }) { index, turn ->
                    Column(verticalArrangement = Arrangement.spacedBy(12.dp)) {
                        if (personal != null) Text("Turn ${index + if (next == null) 1 else 2} · ${turn.policy.phoneLabel()}",
                            style = MaterialTheme.typography.labelMedium, color = ChannelPhoneColors.Accent)
                        turn.items.forEach { ChannelTurnItem(it, artwork, onDetails = forecastDetails) }
                        if (turn.partial) Text(channelPartialTurnLabel(board.hasMore && turn == board.future.lastOrNull()), color = ChannelPhoneColors.Muted)
                        HorizontalDivider(color = ChannelPhoneColors.Raised)
                    }
                }
                if (board.hasMore) item("more") { Text("More turns will appear as you watch.", color = ChannelPhoneColors.Muted) }
                else if (!shared && !board.forecastStale && board.future.size <= (if (next != null) 1 else 0)) item("future-empty") {
                    Text(if (personal != null) "No more turns in this preview." else "Playback stops at the end of this lineup.", color = ChannelPhoneColors.Muted)
                }
            }
        }
    }
    editing?.let { base ->
        if (onApplyUpcoming != null) UpcomingSheet(base, finite, board.canEdit, { editing = null }, onApplyUpcoming)
    }
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun PlaybackActions(model: ChannelBoardReadModel, fence: ChannelFeatureFence?, displayedRemotePlay: ChannelDisplayedRemotePlay?,
    onPlay: () -> Unit, onNext: () -> Unit, onUpdated: ((UpdatedChannelLineup) -> Unit)?, onPlayAlone: (() -> Unit)?) {
    val choices = model.playChoices
    val shared = choices.shared
    val individual = choices.individual
    val finite = model as? ChannelBoardReadModel.Finite
    val update = finite?.updated?.takeIf { onUpdated != null && !shared }
    var reviewing by remember(update) { mutableStateOf(false) }
    if (reviewing && update != null && onUpdated != null)
        UpdatedLineupSheet(update, dismiss = { reviewing = false }, start = { reviewing = false; onUpdated(update) })
    val selectedRemote = model.localPlay.reason == "channel_selected_destination_requires_companion"
    val remote = displayedRemotePlay?.takeIf { it.matches(fence, model) }
    val action = model.localPlay.action
    val otherDevice = choices.elsewhere
    var confirm by remember(fence, model, otherDevice) { mutableStateOf(false) }
    var confirmNext by remember(fence, model) { mutableStateOf(false) }
    val consequence = model.advanceConfirmation
    val reviewFirst = update != null && !update.canResume
    val label = if (reviewFirst) "Review updated lineup" else if (selectedRemote) "Play channel"
        else choices.playLabel(model)
    FlowRow(horizontalArrangement = Arrangement.spacedBy(12.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
        Button(onClick = {
            if (reviewFirst) reviewing = true
            else if (selectedRemote) remote?.stage(fence, model)
            else if (choices.confirmPrimary) confirm = true
            else onPlay()
        }, enabled = if (selectedRemote) remote?.eligibleIdleTarget == true else action != null,
            colors = ButtonDefaults.buttonColors(containerColor = ModernBrowseTheme.PlayAction, contentColor = ChannelPhoneColors.Canvas),
            shape = RoundedCornerShape(8.dp), modifier = Modifier.heightIn(min = 48.dp)) {
            Icon(Icons.Default.PlayArrow, contentDescription = null)
            Spacer(Modifier.width(6.dp))
            Text(label, fontWeight = FontWeight.SemiBold)
        }
        if (update?.canResume == true) ChannelButton("Review updated lineup") { reviewing = true }
        if (individual && !selectedRemote && !reviewFirst && action != null && onPlayAlone != null) {
            ChannelButton(choices.separate) {
                if (otherDevice) confirm = true else onPlayAlone()
            }
        }
        if (!shared && !selectedRemote && !otherDevice && model.canNextTurn) {
            ChannelButton(model.advanceLabel) {
                if (consequence == null) onNext() else confirmNext = true
            }
        }
    }
    val reason = when {
        selectedRemote && remote?.eligibleIdleTarget != true -> "Use the selected player’s controls."
        shared || individual -> choices.explanation
        otherDevice -> "Selected on another device."
        model.localPlay.reason in setOf("channel_cross_kind_switch_unavailable", "channel_switch_capture_unavailable") -> "Exit the current channel before switching."
        model.localPlay.reason == "channel_target_unavailable" -> "This channel is unavailable. Refresh the guide."
        finite?.hasNewerOrder == true && update == null && !selectedRemote && action != null ->
            "This is your current order. Exit the selected channel to start the updated lineup."
        else -> null
    }
    if (reason != null) Text(reason, color = ChannelPhoneColors.Muted, style = MaterialTheme.typography.bodySmall)
    if (confirmNext && consequence != null) AlertDialog(
        onDismissRequest = { confirmNext = false },
        title = { Text(model.advanceLabel + "?") }, text = { Text(consequence) },
        confirmButton = { TextButton({ confirmNext = false; onNext() }) { Text(model.advanceLabel) } },
        dismissButton = { TextButton({ confirmNext = false }) { Text("Cancel") } })
    if (confirm) AlertDialog(onDismissRequest = { confirm = false }, title = { Text("Move playback here?") },
        text = { Text("Playback will stop on the other device and resume here from the last saved position.") },
        confirmButton = { TextButton({ confirm = false; if (individual && onPlayAlone != null) onPlayAlone() else onPlay() }) { Text("Move here") } },
        dismissButton = { TextButton({ confirm = false }) { Text("Cancel") } })
}

@Composable
internal fun ChannelTurnItem(item: ChannelItemPresentation, artwork: PhoneChannelArtwork, current: Boolean = false,
    prominent: Boolean = false, onDetails: ((ChannelItemPresentation) -> Unit)? = null) {
    if (item.unavailable) {
        Text("This title is no longer available.", style = MaterialTheme.typography.titleMedium, color = ChannelPhoneColors.Muted)
        return
    }
    val click = if (onDetails != null) Modifier.clickable(onClickLabel = "View details for ${item.title}") { onDetails(item) } else Modifier
    Row(Modifier.fillMaxWidth().then(click).padding(vertical = 4.dp), horizontalArrangement = Arrangement.spacedBy(14.dp),
        verticalAlignment = Alignment.CenterVertically) {
        artwork(item.posterId?.let { ImageRequestKey(it, BrowseImageCategory.Poster) }, item.seriesTitle ?: item.title,
            Modifier.width(if (current || prominent) 82.dp else 56.dp).aspectRatio(2f / 3f))
        Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(5.dp)) {
            Text(item.seriesTitle ?: item.title, style = if (current) MaterialTheme.typography.titleLarge else MaterialTheme.typography.titleMedium)
            if (item.seriesTitle != null) Text(listOfNotNull(item.episodeLabel, item.title).joinToString(" · "), style = MaterialTheme.typography.bodyMedium)
            else item.episodeLabel?.let { Text(it, style = MaterialTheme.typography.bodyMedium) }
            if (item.required) Text("Required", style = MaterialTheme.typography.labelMedium, color = ChannelPhoneColors.Accent)
            if (current || prominent) Text(item.progressPolicy.phoneLabel(), color = ChannelPhoneColors.Muted, style = MaterialTheme.typography.bodySmall)
            ChannelProgress(item.positionMs, item.durationMs)
        }
        if (onDetails != null) Text("›", color = ChannelPhoneColors.Accent, style = MaterialTheme.typography.titleLarge)
    }
}
