package com.ferrex.android.ui.companion

import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.*
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.platform.LocalConfiguration
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.selected
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import com.ferrex.android.core.companion.*
import com.ferrex.android.core.companion.wire.TransferState
import com.ferrex.android.ui.theme.ModernBrowseTheme as T
import java.time.Instant
import java.time.ZoneId
import java.time.format.DateTimeFormatter
import java.time.format.FormatStyle
import java.util.Locale

@Composable fun PhoneDestinationChooser(state: CompanionState, now: Long, refreshing: Boolean,
    onChoose: (ReceiverKey) -> Unit, onRefresh: () -> Unit, onDismiss: () -> Unit) {
    CompanionSheet("Play destination", onDismiss) {
        val targets = state.targets.filter { it.eligibleUntilMillis > now }
        if (targets.isEmpty()) Text(if (state.liveConnected == false) "Device connection unavailable. Check devices to reconnect." else "No running devices available", color = T.Muted)
        targets.forEach { target -> DestinationRow(target, target.key == state.destination?.key,
            target.labelFor(state), onClick = { onChoose(target.key) }) }
        TextButton(onRefresh, enabled = !refreshing) { Text(if (refreshing) "Checking devices" else "Check devices") }
        if (state.destinationStatus == DestinationStatus.Unavailable) Text("${state.destination?.label ?: "Destination"} is unavailable", color = T.Muted, fontSize = 13.sp)
    }
}

@Composable fun PhoneTrackChooser(presentation: PhoneCompanionPresentation, subtitles: Boolean,
    onCommand: (CompanionDisplayedCommand) -> Unit, onCheckStatus: (String?) -> Unit, onDismiss: () -> Unit) {
    CompanionSheet(if (subtitles) "Subtitles" else "Audio", onDismiss) {
        val capability = if (subtitles) CompanionCapability.SubtitleTrack else CompanionCapability.AudioTrack
        val tracks = if (subtitles) presentation.subtitleTracks else presentation.audioTracks
        val enabled = capability in presentation.controls
        if (capability !in presentation.supportedControls) Text("Tracks unavailable", color = T.Muted)
        else {
            if (subtitles) TrackRow("Off", tracks.none { it.selected }, enabled) { presentation.dispatch(CompanionCommand.SubtitleTrack(null), onCommand) }
            tracks.forEach { track -> TrackRow(track.label, track.selected, enabled) {
                presentation.dispatch(if (subtitles) CompanionCommand.SubtitleTrack(track.id) else CompanionCommand.AudioTrack(track.id), onCommand)
            } }
            if (tracks.isEmpty() && !subtitles) Text("No audio tracks reported", color = T.Muted)
        }
        if (presentation.status == "Last observed") Text("Last observed", color = T.Muted, fontSize = 12.sp)
        CompanionOperationNotice(presentation.operationStatus, presentation.operationId, onCheckStatus)
    }
}

@Composable fun PhoneQueueSheet(presentation: PhoneCompanionPresentation, onCommand: (CompanionDisplayedCommand) -> Unit,
    onCheckStatus: (String?) -> Unit, onDismiss: () -> Unit) {
    CompanionSheet("Up next", onDismiss) {
        if (presentation.oneOffs.isEmpty()) Text("No one-offs queued", color = T.Muted)
        presentation.oneOffs.forEachIndexed { index, entry ->
            Column(Modifier.fillMaxWidth().testTag("companion-queue-${entry.id}")) {
                Text(entry.title, fontSize = 16.sp)
                if (!entry.available) Text("Unavailable", color = T.Muted, fontSize = 12.sp)
                Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.End) {
                    if (CompanionCapability.MoveOneOff in presentation.supportedControls) {
                        CompanionIconButton("up", "Move ${entry.title} earlier", index > 0 && CompanionCapability.MoveOneOff in presentation.controls) {
                            presentation.dispatch(CompanionCommand.MoveOneOff(entry.id, presentation.oneOffs[index - 1].id), onCommand)
                        }
                        CompanionIconButton("down", "Move ${entry.title} later", index < presentation.oneOffs.lastIndex && CompanionCapability.MoveOneOff in presentation.controls) {
                            presentation.dispatch(CompanionCommand.MoveOneOff(entry.id, presentation.oneOffs.getOrNull(index + 2)?.id), onCommand)
                        }
                    }
                    if (CompanionCapability.RemoveOneOff in presentation.supportedControls) CompanionIconButton("close", "Remove ${entry.title}",
                        CompanionCapability.RemoveOneOff in presentation.controls) { presentation.dispatch(CompanionCommand.RemoveOneOff(entry.id), onCommand) }
                }
                HorizontalDivider(color = T.Muted.copy(alpha = .15f))
            }
        }
        presentation.continuation?.let { Text(it.phoneLabel(), color = T.Teal, fontSize = 15.sp) }
        if (presentation.queueBoundaryPending) Text("Waiting for destination", color = T.Muted)
        CompanionOperationNotice(presentation.operationStatus, presentation.operationId, onCheckStatus)
    }
}

@Composable fun PhonePlayChoiceSheet(choice: PhonePlayChoice?, operation: CompanionPendingOperation?,
    nowAvailable: Boolean, nextAvailable: Boolean, onPlace: (PhonePlayChoice, Placement) -> Unit,
    onCheckStatus: (String?) -> Unit, onDismiss: () -> Unit) {
    CompanionSheet("Play on ${choice?.destination ?: operation?.operation?.selection?.target?.label ?: "destination"}", onDismiss) {
        choice?.title?.let { Text(it, fontSize = 20.sp) }
        choice?.currentTitle?.takeIf { it.isNotBlank() }?.let { Text("Now playing · $it", color = T.Muted) }
        val pending = operation?.takeIf { it.operation.command is CompanionCommand.PlayItem && it.status in pendingStatuses }
        if (choice != null || pending != null) Button({ choice?.let { onPlace(it, Placement.Now) } }, enabled = pending == null && choice != null && nowAvailable,
            modifier = Modifier.fillMaxWidth(), colors = ButtonDefaults.buttonColors(containerColor = T.PlayAction)) { Text("Play now") }
        if (choice?.target is CompanionStartTarget.Movie || choice?.target is CompanionStartTarget.Episode ||
            (pending?.operation?.command as? CompanionCommand.PlayItem)?.placement == Placement.Next)
            OutlinedButton({ choice?.let { onPlace(it, Placement.Next) } }, enabled = pending == null && choice != null && nextAvailable,
                modifier = Modifier.fillMaxWidth()) { Text("Play next") }
        CompanionOperationNotice(operation?.status, operation?.operation?.id, onCheckStatus)
        TextButton(onDismiss, modifier = Modifier.fillMaxWidth()) { Text(if (choice != null && pending == null) "Cancel" else "Close") }
    }
}

/** Draft endpoint picks never call normal destination selection. Original pending transfer stays visible. */
@Composable fun PhoneTransferSheet(state: CompanionState, draft: PhoneTransferDraft, choice: PhoneTransferChoice?,
    preparing: Boolean, problem: String?, now: Long, onDraftChange: (PhoneTransferDraft) -> Unit,
    onPrepare: (ReceiverKey, ReceiverKey) -> Unit, onConfirm: (PhoneTransferChoice, Boolean) -> Unit,
    onCheckStatus: (String?) -> Unit, onDismiss: () -> Unit,
    history: List<CompanionTransferHistory> = emptyList(), checkingHistory: Boolean = false,
    historyProblem: String? = null, onCheckHistory: () -> Unit = {}, onNewTransfer: (PhoneTransferResult) -> Unit = {}) {
    val locale = LocalConfiguration.current.locales[0] ?: Locale.getDefault()
    CompanionSheet("Transfer playback", onDismiss) {
        val operation = state.operation?.takeIf { it.operation.command is CompanionCommand.Transfer }
        val transfer = operation?.operation?.command as? CompanionCommand.Transfer
        val pending = operation?.status in pendingStatuses
        val result = PhoneTransferResult.from(state, draft)
        // These are retained service facts, not a new transfer or permission to replay one.
        if (history.isNotEmpty()) {
            Text("Recent transfers", color = T.Muted, fontSize = 13.sp)
            history.filterNot { pending && it.operationId == operation?.operation?.id }.takeLast(10).reversed().forEach { item ->
                Column(verticalArrangement = Arrangement.spacedBy(4.dp)) {
                    // The retained receipt has no historical device labels or media title.
                    val acceptedTime = transferAcceptanceTime(item.receipt?.acceptedAt, locale)
                    Text(acceptedTime?.let { "Accepted $it" } ?: "Acceptance time unavailable", fontSize = 15.sp)
                    Text(when (item.receipt?.state) {
                        TransferState.DestinationStarted -> "Destination started"
                        TransferState.DestinationStartUnknown -> "Destination start unconfirmed"
                        TransferState.SourcePauseUnknown -> "Source pause unconfirmed"
                        TransferState.DestinationStartAuthorized -> "Waiting for destination"
                        TransferState.SourcePausedObserved -> "Source paused"
                        TransferState.SourcePauseAuthorized -> "Waiting for source"
                        TransferState.Accepted -> "Transfer accepted"
                        TransferState.Cancelled -> "Transfer cancelled"
                        TransferState.Superseded -> "Transfer no longer current"
                        TransferState.Expired -> "Transfer expired"
                        null -> "Status unknown"
                    }, color = T.Teal)
                    if (item.retiredFacts?.authorityRetired == true) Text("Previous device session", color = T.Muted, fontSize = 13.sp)
                    if (item.problem != null) Text("Latest status unavailable. Check history again.", color = T.Muted, fontSize = 13.sp)
                }
            }
        }
        TextButton(onCheckHistory, enabled = !checkingHistory) { Text(if (checkingHistory) "Checking history" else "Check history") }
        historyProblem?.let { Text(it, color = T.Muted, fontSize = 13.sp) }
        if (history.isNotEmpty()) HorizontalDivider(color = T.Muted.copy(alpha = .15f))
        // Live directory entries are candidates; preparing the pair reads each
        // endpoint's actual transfer capabilities, playback and queue.
        val eligible = state.targets.filter { it.eligibleUntilMillis > now &&
            (state.selection?.liveConnectionId != null || CompanionCapability.Transfer in it.capabilities) }
        if (pending && transfer != null) {
            Text("From ${transfer.source?.target?.label ?: operation.operation.selection.target.label}", color = T.Teal)
            Text("To ${transfer.destination.target.label}", color = T.Teal)
            val source = transfer.sourceObservation ?: operation.operation.expectedObservation
            source?.let { Text(listOfNotNull(it.subtitle, it.title).joinToString(" · "), fontSize = 20.sp); Text(it.positionMillis.phoneTime(), color = T.Muted) }
            Button({}, enabled = false, modifier = Modifier.fillMaxWidth()) { Text("Transfer to ${transfer.destination.target.label}") }
            CompanionOperationNotice(operation.status, operation.operation.id, onCheckStatus)
        } else if (result != null) {
            Text("Playback moved to ${result.destination}", color = T.Teal, fontSize = 20.sp)
            result.title?.let { Text(it, fontSize = 20.sp) }
            Text("From ${result.source}", color = T.Muted)
            Button({ onNewTransfer(result) }, modifier = Modifier.fillMaxWidth()) {
                Text("New transfer")
            }
        } else if (choice != null) {
            Text("From ${choice.from.selection.target.label}", color = T.Teal)
            Text("To ${choice.to.selection.target.label}", color = T.Teal)
            Text(listOfNotNull(choice.from.observation.subtitle, choice.from.observation.title).joinToString(" · "), fontSize = 20.sp)
            Text(choice.from.observation.positionMillis.phoneTime(), color = T.Muted)
            choice.from.observation.continuation?.let { Text(it.phoneLabel(), color = T.Muted) }
            if (choice.from.observation.oneOffs.isNotEmpty()) Text("${choice.from.observation.oneOffs.size} one-offs", color = T.Muted)
            if (choice.replacesPlayback) Text("Replace playback on ${choice.to.selection.target.label}?", fontSize = 16.sp)
            val command = capturedTransferCommand(choice.from, choice.to, choice.replacesPlayback)
            val fresh = choice.fence.authority == state.authority && choice.fence.generation == state.generation &&
                CompanionController.canRequest(state, command, now)
            Button({ onConfirm(choice, choice.replacesPlayback) }, enabled = fresh,
                modifier = Modifier.fillMaxWidth(), colors = ButtonDefaults.buttonColors(containerColor = T.PlayAction)) {
                Text(if (choice.replacesPlayback) "Replace and transfer" else "Transfer to ${choice.to.selection.target.label}")
            }
            TextButton({ onDraftChange(draft) }) { Text("Change destinations") }
        } else {
            Text("From", color = T.Muted, fontSize = 12.sp)
            eligible.forEach { target -> DestinationRow(target, target.key == draft.from, target.labelFor(state),
                enabled = !preparing && target.key != draft.to) { onDraftChange(draft.copy(from = target.key)) } }
            Text("To", color = T.Muted, fontSize = 12.sp)
            eligible.forEach { target -> DestinationRow(target, target.key == draft.to, target.labelFor(state),
                enabled = !preparing && target.key != draft.from) { onDraftChange(draft.copy(to = target.key)) } }
            if (eligible.size < 2) Text("Two running destinations are needed", color = T.Muted)
            val from = draft.from; val to = draft.to
            Button({ if (from != null && to != null) onPrepare(from, to) }, enabled = !preparing && from != null && to != null && from != to &&
                eligible.any { it.key == from } && eligible.any { it.key == to }, modifier = Modifier.fillMaxWidth()) {
                Text(if (preparing) "Checking destinations" else "Review transfer")
            }
            problem?.let { Text(it, color = T.Muted) }
            if (draft.afterOperationId != operation?.operation?.id)
                CompanionOperationNotice(operation?.status, operation?.operation?.id, onCheckStatus)
        }
    }
}

private fun transferAcceptanceTime(acceptedAt: String?, locale: Locale): String? = acceptedAt?.let { value ->
    runCatching {
        DateTimeFormatter.ofLocalizedDateTime(FormatStyle.MEDIUM, FormatStyle.LONG)
            .withLocale(locale).withZone(ZoneId.systemDefault()).format(Instant.parse(value))
    }.getOrNull()
}

@Composable private fun DestinationRow(target: CompanionTarget, selected: Boolean, label: String, enabled: Boolean = true, onClick: () -> Unit) {
    Row(Modifier.fillMaxWidth().heightIn(min = 64.dp).clickable(enabled = enabled, role = Role.RadioButton, onClick = onClick)
        .semantics { this.selected = selected }.padding(vertical = 12.dp), verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(12.dp)) {
        CompanionIcon(when (target.platform) { CompanionPlatform.AndroidPhone -> "phone"; CompanionPlatform.AndroidTv -> "tv"; CompanionPlatform.Iced -> "desktop" },
            tint = if (enabled) T.Teal else T.Muted.copy(alpha = .4f))
        Text(label, color = if (enabled) T.Text else T.Muted.copy(alpha = .4f), modifier = Modifier.weight(1f))
        if (selected) CompanionIcon("check", tint = T.Teal)
    }
    HorizontalDivider(color = T.Muted.copy(alpha = .12f))
}
private fun CompanionTarget.labelFor(state: CompanionState) = if (key.deviceSessionId == state.authority?.controllerDeviceSessionId) "This phone" else label

@Composable private fun TrackRow(label: String, selected: Boolean, enabled: Boolean, onClick: () -> Unit) {
    Row(Modifier.fillMaxWidth().heightIn(min = 56.dp).clickable(enabled = enabled, role = Role.RadioButton, onClick = onClick)
        .semantics { this.selected = selected }.padding(vertical = 10.dp), verticalAlignment = Alignment.CenterVertically) {
        Text(label, Modifier.weight(1f), color = if (enabled) T.Text else T.Muted)
        if (selected) CompanionIcon("check", tint = T.Teal)
    }
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable private fun CompanionSheet(title: String, onDismiss: () -> Unit, content: @Composable ColumnScope.() -> Unit) {
    CompanionTheme {
        ModalBottomSheet(onDismissRequest = onDismiss, sheetState = rememberModalBottomSheetState(skipPartiallyExpanded = true),
            modifier = Modifier.heightIn(max = (LocalConfiguration.current.screenHeightDp * .92f).dp), containerColor = T.Drawer, contentColor = T.Text) {
            Column(Modifier.fillMaxWidth().verticalScroll(rememberScrollState()).padding(horizontal = 20.dp, vertical = 8.dp),
                verticalArrangement = Arrangement.spacedBy(12.dp)) {
                Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically) {
                    Text(title, Modifier.weight(1f), fontSize = 21.sp)
                    CompanionIconButton("close", "Close $title", onClick = onDismiss)
                }
                content()
                Spacer(Modifier.height(16.dp))
            }
        }
    }
}
