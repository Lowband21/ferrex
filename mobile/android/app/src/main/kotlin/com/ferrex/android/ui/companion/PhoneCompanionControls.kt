package com.ferrex.android.ui.companion

import androidx.compose.foundation.background
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.graphics.StrokeCap
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.testTagsAsResourceId
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import com.ferrex.android.core.companion.*
import com.ferrex.android.ui.theme.ModernBrowseTheme as T
import com.ferrex.android.ui.theme.ModernBrowseTypography

/** Foundation places this in Scaffold.bottomBar and consumes its measured content padding. */
@Composable fun PhoneCompanionStrip(
    presentation: PhoneCompanionPresentation,
    onOpenDestination: () -> Unit,
    onOpenNowPlaying: () -> Unit,
    onCommand: (CompanionDisplayedCommand) -> Unit,
    modifier: Modifier = Modifier,
) {
    if (presentation.destinationStatus == DestinationStatus.None) return
    val notice = if (presentation.operationStatus in pendingStatuses || presentation.status == "Last observed")
        presentation.operationStatus?.phoneStatus() ?: "Last observed" else null
    CompanionTheme {
        BoxWithConstraints(modifier.fillMaxWidth().background(T.Drawer).testTag("phone-companion-strip")) {
            val shortWindow = constraints.hasBoundedHeight && maxHeight < 480.dp
            Column {
                HorizontalDivider(color = T.Teal.copy(alpha = .25f))
                Row(Modifier.fillMaxWidth().heightIn(min = if (shortWindow) 56.dp else 76.dp).padding(horizontal = 8.dp), verticalAlignment = Alignment.CenterVertically) {
                    CompanionIconButton(presentation.deviceIcon(), "Choose destination: ${presentation.destination}", onClick = onOpenDestination)
                    Column(Modifier.weight(1f).clickable(role = Role.Button, onClick = onOpenNowPlaying)
                        .semantics {
                            contentDescription = listOfNotNull("Now Playing on ${presentation.destination}: ${presentation.identity()}", presentation.status, notice)
                                .distinct().joinToString(". ")
                        }
                        .padding(vertical = if (shortWindow) 4.dp else 10.dp)) {
                        if (shortWindow) {
                            Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically) {
                                Text(presentation.destination, modifier = Modifier.weight(1f), color = T.Teal,
                                    fontSize = 12.sp, lineHeight = 16.sp, maxLines = 1, overflow = TextOverflow.Ellipsis)
                                notice?.let { Text(it, modifier = Modifier.padding(start = 8.dp), color = T.Muted, fontSize = 11.sp, lineHeight = 16.sp) }
                            }
                        } else {
                            Text(presentation.destination, color = T.Teal, fontSize = 12.sp, lineHeight = 16.sp, maxLines = 1, overflow = TextOverflow.Ellipsis)
                        }
                        Text(presentation.identity(), fontSize = 14.sp, lineHeight = 20.sp,
                            maxLines = if (shortWindow) 1 else 2, overflow = TextOverflow.Ellipsis)
                        if (!shortWindow && notice != null) Text(notice, color = T.Muted, fontSize = 11.sp, lineHeight = 16.sp)
                    }
                    PlaybackButton(presentation, onCommand)
                }
                // The root already handles horizontal/top safe drawing. The strip reserves gesture space.
                Spacer(Modifier.windowInsetsBottomHeight(WindowInsets.navigationBars))
            }
        }
    }
}

/** Retained navigation leaf. No network, playback owner, session or navigation stack is created. */
@Composable fun PhoneNowPlaying(
    presentation: PhoneCompanionPresentation,
    onCommand: (CompanionDisplayedCommand) -> Unit,
    onChooseDestination: () -> Unit,
    onOpenQueue: () -> Unit,
    onAudioTracks: () -> Unit,
    onSubtitleTracks: () -> Unit,
    onCheckStatus: (String?) -> Unit,
    modifier: Modifier = Modifier,
    artwork: (@Composable (Modifier) -> Unit)? = null,
    onStartSeparately: () -> Unit = onChooseDestination,
) {
    CompanionTheme {
        Box(modifier.fillMaxSize().background(T.Canvas), contentAlignment = Alignment.TopCenter) {
            Column(Modifier.widthIn(max = 640.dp).fillMaxWidth().fillMaxHeight().verticalScroll(rememberScrollState())
                .padding(horizontal = 20.dp, vertical = 12.dp).testTag("phone-now-playing"), verticalArrangement = Arrangement.spacedBy(16.dp)) {
                TextButton(onChooseDestination, modifier = Modifier.fillMaxWidth(), contentPadding = PaddingValues(vertical = 8.dp)) {
                    CompanionIcon(presentation.deviceIcon(), tint = T.Teal)
                    Spacer(Modifier.width(10.dp))
                    Text(presentation.destination, modifier = Modifier.weight(1f), color = T.Teal, maxLines = 2)
                    CompanionIcon("down", tint = T.Teal)
                }
                if (artwork != null && (presentation.sessionId != null || presentation.title != null)) {
                    val artModifier = Modifier.fillMaxWidth().aspectRatio(16f / 9f).clip(RoundedCornerShape(6.dp))
                    artwork(artModifier)
                }
                Column(verticalArrangement = Arrangement.spacedBy(5.dp)) {
                    Text(presentation.identity(), fontSize = 22.sp, fontWeight = FontWeight.SemiBold)
                    Text(presentation.status, color = T.Muted, fontSize = 13.sp)
                    if (presentation.status == "Last observed") presentation.observationAgeMillis?.let {
                        Text("${(it / 1000).coerceAtLeast(0)}s ago", color = T.Muted, fontSize = 12.sp)
                    }
                }
                if (presentation.sessionId != null) ObservedSeek(presentation, onCommand)
                Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.Center) {
                    PlaybackButton(presentation, onCommand, large = true)
                    if (CompanionCapability.Stop in presentation.supportedControls) {
                        Spacer(Modifier.width(16.dp))
                        CompanionIconButton("stop", "Stop playback", CompanionCapability.Stop in presentation.controls) {
                            presentation.dispatch(CompanionCommand.Stop, onCommand)
                        }
                    }
                    val nextCapability = when (presentation.next) {
                        CompanionNext.Episode -> CompanionCapability.NextEpisode
                        CompanionNext.Item -> CompanionCapability.NextItem
                        CompanionNext.Turn -> CompanionCapability.NextTurn
                        null -> null
                    }
                    if (nextCapability != null && nextCapability in presentation.supportedControls) {
                        Spacer(Modifier.width(16.dp))
                        CompanionIconButton("next", presentation.nextLabel ?: "Next", nextCapability in presentation.controls) {
                            presentation.next?.let { presentation.dispatch(CompanionCommand.Next(it), onCommand) }
                        }
                    }
                }
                ObservedVolume(presentation, onCommand)
                if (CompanionCapability.AudioTrack in presentation.supportedControls) CompanionLeafRow("Audio",
                    presentation.audioTracks.firstOrNull { it.selected }?.label ?: "No selected track", onAudioTracks)
                if (CompanionCapability.SubtitleTrack in presentation.supportedControls) CompanionLeafRow("Subtitles",
                    presentation.subtitleTracks.firstOrNull { it.selected }?.label ?: "Off", onSubtitleTracks)
                if (presentation.oneOffs.isNotEmpty() || presentation.continuation != null || presentation.queueBoundaryPending ||
                    CompanionCapability.PlayNext in presentation.supportedControls)
                    CompanionLeafRow("Up next", presentation.continuation?.phoneLabel() ?: "${presentation.oneOffs.size} queued", onOpenQueue)
                CompanionOperationNotice(presentation.operationStatus, presentation.operationId, onCheckStatus, presentation.failure, onChooseDestination, onStartSeparately)
                presentation.problem?.takeIf { it != presentation.failure?.phoneMessage() }?.let { Text(it, color = T.Muted, fontSize = 14.sp) }
                Spacer(Modifier.height(8.dp))
            }
        }
    }
}

@Composable private fun ObservedSeek(p: PhoneCompanionPresentation, onCommand: (CompanionDisplayedCommand) -> Unit) {
    val position = p.observedPositionMillis
    val duration = p.durationMillis
    var dragging by remember(p.actionFence) { mutableStateOf<Float?>(null) }
    val enabled = CompanionCapability.Seek in p.controls && position != null && duration != null && duration > 0
    LaunchedEffect(enabled) { if (!enabled) dragging = null }
    Column {
        if (CompanionCapability.Seek in p.supportedControls && position != null && duration != null && duration > 0) CompanionSlider(
            value = dragging ?: (position.toDouble() / duration).toFloat().coerceIn(0f, 1f),
            onValueChange = { dragging = it }, enabled = enabled,
            onValueChangeFinished = {
                val candidate = dragging
                dragging = null
                if (enabled && candidate != null) p.dispatch(CompanionCommand.Seek((candidate.toDouble() * duration).toLong().coerceIn(0, duration)), onCommand)
            }, modifier = Modifier.semantics { contentDescription = "Seek on ${p.destination}" })
        Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.SpaceBetween) {
            Text(position.phoneTime(), color = T.Muted, fontSize = 12.sp)
            Text(duration.phoneTime(), color = T.Muted, fontSize = 12.sp)
        }
        dragging?.let { if (duration != null) Text("Seek to ${(it.toDouble() * duration).toLong().phoneTime()}", color = T.Teal, fontSize = 12.sp) }
    }
}

@Composable private fun ObservedVolume(p: PhoneCompanionPresentation, onCommand: (CompanionDisplayedCommand) -> Unit) {
    if (CompanionCapability.Volume !in p.supportedControls && CompanionCapability.Mute !in p.supportedControls) return
    var dragging by remember(p.actionFence) { mutableStateOf<Float?>(null) }
    val enabled = CompanionCapability.Volume in p.controls && p.volume != null
    LaunchedEffect(enabled) { if (!enabled) dragging = null }
    Column {
        Text("Player volume", color = T.Muted, fontSize = 12.sp)
        Row(verticalAlignment = Alignment.CenterVertically) {
            if (CompanionCapability.Mute in p.supportedControls) CompanionIconButton(if (p.muted == true) "muted" else "volume",
                if (p.muted == null) "Player mute unavailable" else if (p.muted) "Unmute player" else "Mute player", CompanionCapability.Mute in p.controls && p.muted != null) {
                p.muted?.let { p.dispatch(CompanionCommand.Mute(!it), onCommand) }
            }
            if (CompanionCapability.Volume in p.supportedControls && p.volume != null) CompanionSlider(value = dragging ?: p.volume,
                onValueChange = { dragging = it }, enabled = enabled, modifier = Modifier.weight(1f).semantics { contentDescription = "Player volume on ${p.destination}" },
                onValueChangeFinished = { val candidate = dragging; dragging = null; if (enabled && candidate != null) p.dispatch(CompanionCommand.Volume(candidate), onCommand) })
            Text(p.volume?.let { "${(it * 100).toInt()}%" } ?: "—", color = T.Muted, fontSize = 12.sp)
        }
    }
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable internal fun CompanionSlider(value: Float, onValueChange: (Float) -> Unit, enabled: Boolean,
    onValueChangeFinished: () -> Unit, modifier: Modifier = Modifier) {
    val active = if (enabled) T.Teal else T.Muted.copy(alpha = .4f)
    val inactive = T.Muted.copy(alpha = if (enabled) .22f else .12f)
    Slider(value, onValueChange, modifier.heightIn(min = 48.dp), enabled = enabled,
        onValueChangeFinished = onValueChangeFinished,
        thumb = { Box(Modifier.size(14.dp).background(active, CircleShape)) },
        track = { slider ->
            Canvas(Modifier.fillMaxWidth().height(4.dp)) {
                val start = Offset(0f, size.height / 2)
                drawLine(inactive, start, Offset(size.width, start.y), size.height, StrokeCap.Round)
                if (slider.value > 0) drawLine(active, start,
                    Offset(size.width * slider.value.coerceIn(0f, 1f), start.y), size.height, StrokeCap.Round)
            }
        })
}

@Composable private fun PlaybackButton(p: PhoneCompanionPresentation, onCommand: (CompanionDisplayedCommand) -> Unit, large: Boolean = false) {
    val pause = p.playbackStatus == CompanionPlaybackStatus.Playing
    val capability = if (pause) CompanionCapability.Pause else CompanionCapability.Play
    if (capability !in p.supportedControls) return
    CompanionIconButton(if (pause) "pause" else "play", if (pause) "Pause on ${p.destination}" else "Play on ${p.destination}",
        capability in p.controls, Modifier.size(if (large) 64.dp else 48.dp)) {
        p.dispatch(if (pause) CompanionCommand.Pause else CompanionCommand.Play, onCommand)
    }
}

@Composable internal fun CompanionLeafRow(title: String, subtitle: String?, onClick: () -> Unit) {
    Row(Modifier.fillMaxWidth().heightIn(min = 52.dp).clickable(role = Role.Button, onClick = onClick)
        .padding(vertical = 10.dp), verticalAlignment = Alignment.CenterVertically) {
        Column(Modifier.weight(1f)) { Text(title, fontSize = 15.sp); subtitle?.let { Text(it, color = T.Muted, fontSize = 12.sp) } }
        CompanionIcon("down", tint = T.Muted)
    }
    HorizontalDivider(color = T.Muted.copy(alpha = .12f))
}

@Composable internal fun CompanionIconButton(icon: String, label: String, enabled: Boolean = true,
    modifier: Modifier = Modifier.size(48.dp), onClick: () -> Unit) {
    IconButton(onClick, modifier.semantics { contentDescription = label }, enabled = enabled) {
        CompanionIcon(icon, tint = if (enabled) T.Text else T.Muted.copy(alpha = .4f))
    }
}

@Composable internal fun CompanionOperationNotice(status: CompanionOperationStatus?, operationId: String?, onCheck: (String?) -> Unit,
    failure: CompanionProblem? = null, onChooseDevice: () -> Unit = { onCheck(null) },
    onStartSeparately: () -> Unit = onChooseDevice, statusText: String? = null, explanation: String? = null) {
    if (status == null && failure == null) return
    Column(Modifier.fillMaxWidth().background(T.Drawer, RoundedCornerShape(5.dp)).padding(12.dp)) {
        (statusText ?: status?.phoneStatus())?.let { Text(it, color = T.Muted, fontSize = 14.sp) }
        explanation?.let { Text(it, color = T.Text, fontSize = 14.sp) }
        if (failure != null) {
            if (explanation == null || failure.kind != CompanionProblemKind.Unconfirmed) Text(failure.phoneMessage(), color = T.Text, fontSize = 14.sp)
            TextButton(onClick = { when (failure.recovery) {
                CompanionRecoveryAction.CheckOriginal -> onCheck(operationId)
                CompanionRecoveryAction.ChooseDevice -> onChooseDevice()
                CompanionRecoveryAction.StartSeparately -> onStartSeparately()
                else -> onCheck(null)
            } }) { Text(when (failure.recovery) {
                CompanionRecoveryAction.CheckOriginal -> "Check status"
                CompanionRecoveryAction.ChooseDevice -> "Choose device"
                CompanionRecoveryAction.StartSeparately -> "Start separately…"
                CompanionRecoveryAction.Reconnect, CompanionRecoveryAction.SignIn -> "Reconnect"
                CompanionRecoveryAction.Refresh -> "Refresh playback"
            }) }
        } else if (status != null && status in pendingStatuses) TextButton(onClick = { onCheck(operationId) }) { Text("Check status") }
    }
}

internal val pendingStatuses = setOf(CompanionOperationStatus.Sending, CompanionOperationStatus.Accepted, CompanionOperationStatus.Unknown)
internal fun PhoneCompanionPresentation.identity() = listOfNotNull(subtitle?.takeIf { it.isNotBlank() }, title).joinToString(" · ").ifBlank { "Now Playing" }
private fun PhoneCompanionPresentation.deviceIcon() = when (platform) {
    CompanionPlatform.AndroidPhone -> "phone"; CompanionPlatform.AndroidTv -> "tv"; CompanionPlatform.Iced -> "desktop"; null -> "media"
}

@Composable internal fun CompanionTheme(content: @Composable () -> Unit) {
    ModernBrowseTypography {
        MaterialTheme(colorScheme = darkColorScheme(primary = T.Teal, onPrimary = T.Canvas, secondary = T.PlayAction,
            background = T.Canvas, onBackground = T.Text, surface = T.Drawer, onSurface = T.Text, onSurfaceVariant = T.Muted), content = content)
    }
}

internal fun PhoneCompanionPresentation.dispatch(command: CompanionCommand, onCommand: (CompanionDisplayedCommand) -> Unit) {
    actionFence?.let { onCommand(CompanionDisplayedCommand(command, it)) }
}

/** Current remote protocol presentation over the existing native control surface. */
@OptIn(androidx.compose.ui.ExperimentalComposeUiApi::class)
@Composable internal fun PhoneRemoteNowPlaying(title: String, subtitle: String?, destination: String,
    playing: Boolean?, positionSeconds: Long?, volume: Float?, hasNext: Boolean, notice: String?,
    onToggle: () -> Unit,onBack: () -> Unit,onNext: () -> Unit,onVolume: (Float) -> Unit,onDevices: () -> Unit,
    modifier: Modifier=Modifier) {
    CompanionTheme {
        Column(modifier.semantics { testTagsAsResourceId = com.ferrex.android.BuildConfig.DEBUG }.testTag("remote-now-playing").fillMaxSize().verticalScroll(rememberScrollState()).padding(24.dp),verticalArrangement=Arrangement.spacedBy(16.dp)) {
            Text("Now Playing",style=MaterialTheme.typography.headlineMedium)
            Text(destination,color=T.Muted)
            Text(title,style=MaterialTheme.typography.headlineSmall,maxLines=3,overflow=TextOverflow.Ellipsis)
            subtitle?.let { Text(it,color=T.Muted) }
            positionSeconds?.let { Text("${it/60}:${(it%60).toString().padStart(2,'0')}",color=T.Muted) }
            Row(horizontalArrangement=Arrangement.spacedBy(12.dp)) {
                OutlinedButton(onBack,enabled=playing!=null,modifier=Modifier.testTag("remote-back")) { Text("Back 10s") }
                Button(onToggle,enabled=playing!=null,modifier=Modifier.testTag("remote-toggle")) { Text(if(playing==true) "Pause" else "Play") }
                if(hasNext) OutlinedButton(onNext) { Text("Next") }
            }
            volume?.let { actual ->
                var dragged by remember(destination) { mutableStateOf<Float?>(null) }
                Text("Volume",color=T.Muted)
                Slider(modifier=Modifier.testTag("remote-volume"),value=dragged ?: actual,onValueChange={dragged=it},onValueChangeFinished={dragged?.let(onVolume);dragged=null})
            }
            OutlinedButton(onDevices,modifier=Modifier.fillMaxWidth().testTag("remote-devices")) { Text("Devices / Move playback") }
            notice?.let { Text(it,color=T.Muted) }
        }
    }
}
