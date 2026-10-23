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
import androidx.compose.ui.semantics.testTagsAsResourceId
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import com.ferrex.android.core.companion.*
import com.ferrex.android.ui.theme.ModernBrowseTheme as T
import com.ferrex.android.ui.components.FerrexDialogSystemBars

@Composable fun PhoneDestinationChooser(state: CompanionState, now: Long, refreshing: Boolean,
    onChoose: (ReceiverKey) -> Unit, onRefresh: () -> Unit, onDismiss: () -> Unit,
    onViewControls: (ReceiverKey) -> Unit = onChoose, choice: PhoneTransferChoice? = null,
    preparing: Boolean = false, problem: String? = null,
    separateStart: PhoneSeparateStartChoice? = null, onSeparateStart: (PhoneSeparateStartChoice) -> Unit = {},
    onCancelChoice: () -> Unit = onDismiss,
    onConfirmReplace: (PhoneTransferChoice) -> Unit = {}, onCheckStatus: (String?) -> Unit = {}) {
    CompanionSheet("Devices", onDismiss) {
        val moving = state.observation?.sessionId != null
        Text(if (moving) "Move playback to" else "Play next on", color = T.Muted)
        val targets = state.targets.filter { it.eligibleUntilMillis > now }
        if (targets.isEmpty()) Text(if (state.liveConnected == false)
            "Device connection unavailable. Playback may continue on the source. Reconnect to move it."
            else "No running devices available", color = T.Muted)
        val pending = state.operation?.takeIf { it.operation.command is CompanionCommand.Transfer && it.status in pendingStatuses }
        if (separateStart != null) {
            Text("${separateStart.source} may still be playing", fontSize = 20.sp)
            Text("Starting separately creates another playback session. It will not stop or move playback on ${separateStart.source}.", color = T.Muted)
            separateStart.title?.let { Text(it) }
            Button({ onSeparateStart(separateStart) }, enabled = !preparing, modifier = Modifier.fillMaxWidth()) {
                Text(if (separateStart.blockedPlay != null) "Start separately" else if (separateStart.target != null) "Continue with separate playback" else "Choose for next Play")
            }
            TextButton(onCancelChoice) { Text("Cancel") }
        } else if (choice != null) {
            Text("Replace playback on ${choice.to.selection.target.label}?", fontSize = 20.sp)
            choice.to.observation.title.takeIf(String::isNotBlank)?.let { Text(it, color = T.Muted) }
            Button({ onConfirmReplace(choice) }, enabled = !preparing && pending == null, modifier = Modifier.fillMaxWidth(),
                colors = ButtonDefaults.buttonColors(containerColor = T.PlayAction)) { Text("Replace and move") }
            TextButton(onCancelChoice) { Text("Cancel") }
        } else targets.forEach { target ->
            Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically) {
                Box(Modifier.weight(1f)) { DestinationRow(target, target.key == state.destination?.key,
                    target.labelFor(state), enabled = !preparing && pending == null, onClick = { onChoose(target.key) }) }
                if (moving && target.key != state.destination?.key) TextButton({ onViewControls(target.key) }, enabled = !preparing && pending == null) {
                    Text("View controls")
                }
            }
        }
        if (preparing) Text("Checking devices…", color = T.Muted)
        pending?.let {
            val transfer = it.operation.command as CompanionCommand.Transfer
            Text("Moving to ${transfer.destination.target.label}", color = T.Teal)
            CompanionOperationNotice(it.status, it.operation.id, onCheckStatus, it.failure)
        }
        problem?.let { Text(it, color = T.Muted) }
        TextButton(onRefresh, enabled = !refreshing && !preparing) { Text(if (refreshing) "Checking devices" else "Check devices") }
    }
}

@Composable fun PhoneTrackChooser(presentation: PhoneCompanionPresentation, subtitles: Boolean,
    onCommand: (CompanionDisplayedCommand) -> Unit, onCheckStatus: (String?) -> Unit, onDismiss: () -> Unit,
    onChooseDevice: () -> Unit = { onCheckStatus(null) }) {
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
        CompanionOperationNotice(presentation.operationStatus, presentation.operationId, onCheckStatus, presentation.failure, onChooseDevice)
    }
}

@Composable fun PhoneQueueSheet(presentation: PhoneCompanionPresentation, onCommand: (CompanionDisplayedCommand) -> Unit,
    onCheckStatus: (String?) -> Unit, onDismiss: () -> Unit, onChooseDevice: () -> Unit = { onCheckStatus(null) }) {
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
        CompanionOperationNotice(presentation.operationStatus, presentation.operationId, onCheckStatus, presentation.failure, onChooseDevice)
    }
}

@Composable fun PhonePlayChoiceSheet(choice: PhonePlayChoice?, operation: CompanionPendingOperation?,
    nowAvailable: Boolean, nextAvailable: Boolean, onPlace: (PhonePlayChoice, Placement) -> Unit,
    onCheckStatus: (String?) -> Unit, onDismiss: () -> Unit, onChooseDevice: () -> Unit = { onCheckStatus(null) },
    onStartSeparately: (CompanionPendingOperation) -> Unit = {}, receiverChanged: Boolean = false) {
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
        val failure = operation?.failure?.takeUnless {
            operation.status == CompanionOperationStatus.Superseded && it.kind == CompanionProblemKind.Unclassified
        }?.let { if (receiverChanged && it.recovery == CompanionRecoveryAction.StartSeparately)
            it.copy(recovery = CompanionRecoveryAction.ChooseDevice) else it }
        CompanionOperationNotice(operation?.status, operation?.operation?.id, onCheckStatus, failure, onChooseDevice,
            { operation?.let(onStartSeparately) }, operation?.playResultStatus(receiverChanged), operation?.playResultExplanation(receiverChanged))
        if (choice == null && operation == null) Text("No playback result is available. Close this sheet and choose Play again.", color = T.Muted)
        TextButton(onDismiss, modifier = Modifier.fillMaxWidth()) { Text(if (choice != null && pending == null) "Cancel" else "Close") }
    }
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

@OptIn(ExperimentalMaterial3Api::class, androidx.compose.ui.ExperimentalComposeUiApi::class)
@Composable private fun CompanionSheet(title: String, onDismiss: () -> Unit, content: @Composable ColumnScope.() -> Unit) {
    CompanionTheme {
        ModalBottomSheet(onDismissRequest = onDismiss, sheetState = rememberModalBottomSheetState(skipPartiallyExpanded = true),
            containerColor = T.Drawer, contentColor = T.Text) {
            FerrexDialogSystemBars()
            // Constrain the content, not the sheet's anchor viewport: the latter makes
            // Material's expanded anchor end above the bottom of the actual window.
            Column(Modifier.semantics { testTagsAsResourceId = com.ferrex.android.BuildConfig.DEBUG }.fillMaxWidth().heightIn(max = (LocalConfiguration.current.screenHeightDp * .92f).dp)
                .verticalScroll(rememberScrollState()).padding(horizontal = 20.dp, vertical = 8.dp),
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

/** Shares the existing destination sheet, with selection independent of followed playback. */
@Composable internal fun PhoneRemoteDestinationChooser(devices: List<com.ferrex.android.core.remote.Device>,
    selected: com.ferrex.android.core.remote.DeviceKey?,moving: Boolean,
    eligible: (com.ferrex.android.core.remote.Device) -> Boolean,
    onChoose: (com.ferrex.android.core.remote.DeviceKey) -> Unit,
    onMove: (com.ferrex.android.core.remote.DeviceKey) -> Unit,
    onFollow: (com.ferrex.android.core.remote.Id) -> Unit,onDismiss: () -> Unit) {
    CompanionSheet("Devices",onDismiss) {
        Text(if(moving) "Move playback to" else "Play next on",color=T.Muted)
        if(devices.isEmpty()) Text("No running devices available",color=T.Muted)
        devices.forEach { device ->
            Column(Modifier.fillMaxWidth().padding(vertical=6.dp)) {
                TextButton({onChoose(device.key)},modifier=Modifier.fillMaxWidth().testTag("remote-choose:${device.key.client_device_id.value}")) {
                    Text(device.state.name+if(device.key==selected) " · Selected" else "")
                }
                if(device.presence!=com.ferrex.android.core.remote.Presence.Online) Text("Offline",color=T.Muted)
                else if(!device.state.accepts_remote_start) Text("Open Ferrex to play here",color=T.Muted)
                device.state.session?.takeIf { it.role==com.ferrex.android.core.remote.Role.Leader }?.let { session ->
                    TextButton({onFollow(session.id)},modifier=Modifier.fillMaxWidth().testTag("remote-follow:${session.id.value}")) { Text("Show playback") }
                }
                if(moving && eligible(device)) OutlinedButton({onMove(device.key)},modifier=Modifier.fillMaxWidth().testTag("remote-move:${device.key.client_device_id.value}")) { Text("Move here") }
            }
        }
        TextButton(onDismiss) { Text("Close") }
    }
}
