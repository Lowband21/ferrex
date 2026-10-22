package com.ferrex.android.ui.home

import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.padding
import androidx.compose.runtime.*
import androidx.compose.ui.unit.dp
import androidx.compose.ui.Modifier
import com.ferrex.android.core.companion.*
import com.ferrex.android.core.channels.*
import com.ferrex.android.core.di.AndroidConnectedPlaybackRoot
import com.ferrex.android.ui.companion.*
import kotlinx.coroutines.delay
import kotlinx.coroutines.isActive
import kotlinx.coroutines.launch
import java.util.UUID

internal class PhoneCompanionRootBinding(
    val nowPlaying: Boolean,
    val modalVisible: Boolean,
    val openNowPlaying: (() -> Unit)?,
    val stagePlay: ((CompanionStartTarget, String?) -> Boolean)?,
    val playbackDestination: PhonePlaybackDestination,
    val playbackDestinationCurrent: () -> Boolean,
    val displayedChannelPlay: (ChannelFeatureFence, ChannelBoardReadModel, () -> Boolean) -> ChannelDisplayedRemotePlay?,
    val back: () -> Unit,
    val close: () -> Unit,
    val strip: (@Composable () -> Unit)?,
    val content: @Composable (PaddingValues) -> Unit,
    val sheets: @Composable () -> Unit,
    val canStagePlay: (CompanionStartTarget) -> Boolean = { false },
    val stagePlayFromEntry: (CompanionStartTarget, String?, () -> Boolean) -> Boolean = { _, _, _ -> false },
    val playFailureMessage: (CompanionStartTarget?, (() -> Boolean)?) -> String = { _, _ -> "Playback destination changed. Check devices before trying again." },
)
/** Chooser, Details Play and controls depend only on the pushed roster and one intent sender. */
@Composable
internal fun rememberPhoneCompanionRoot(root: AndroidConnectedPlaybackRoot?,origin: Any,
    originCurrent: () -> Boolean): PhoneCompanionRootBinding {
    val runtime=root?.remote
    val emptyRoster=remember { mutableStateOf<com.ferrex.android.core.remote.RosterPayload?>(null) }
    val roster by runtime?.roster?.roster?.collectAsState() ?: emptyRoster
    val emptyKey=remember { mutableStateOf<com.ferrex.android.core.remote.DeviceKey?>(null) }
    val selected by runtime?.selected?.collectAsState() ?: emptyKey
    val you by runtime?.you?.collectAsState() ?: emptyKey
    val emptyId=remember { mutableStateOf<com.ferrex.android.core.remote.Id?>(null) }
    val followed by runtime?.followed?.collectAsState() ?: emptyId
    val emptyIntent=remember { mutableStateOf<com.ferrex.android.core.remote.IntentView?>(null) }
    val intent by runtime?.intents?.view?.collectAsState() ?: emptyIntent
    var chooser by remember(runtime,origin) { mutableStateOf(false) }
    var nowPlaying by remember(runtime,origin) { mutableStateOf(false) }
    val device=roster?.devices?.firstOrNull { it.key==(selected ?: you) }
    val session=roster?.devices?.mapNotNull { it.state.session }?.firstOrNull { it.id==followed }
    val local=selected==null || selected==you
    val destination=PhonePlaybackDestination.capture(CompanionState(),local)
    fun target(target: CompanionStartTarget): com.ferrex.android.core.remote.Item? = when(target) {
        is CompanionStartTarget.Movie -> com.ferrex.android.core.remote.Item(com.ferrex.android.core.remote.Id(target.mediaId),com.ferrex.android.core.remote.Kind.Video)
        is CompanionStartTarget.Episode -> com.ferrex.android.core.remote.Item(com.ferrex.android.core.remote.Id(target.mediaId),com.ferrex.android.core.remote.Kind.Video)
        else -> null
    }
    fun canPlay(target: CompanionStartTarget)=originCurrent() && runtime!=null && device!=null && target(target)!=null && runtime.roster.eligible(device!!,com.ferrex.android.core.remote.Kind.Video)
    fun play(target: CompanionStartTarget): Boolean {
        if(!canPlay(target)) return false
        return runtime!!.play(target(target) ?: return false).also { if(it) nowPlaying=true }
    }
    val confirm=intent?.takeIf { it.status is com.ferrex.android.core.remote.Status.Confirm }
    val strip: @Composable ()->Unit = {
        androidx.compose.material3.TextButton(onClick={ chooser=true }) { androidx.compose.material3.Text(device?.state?.name ?: "Devices") }
    }
    return PhoneCompanionRootBinding(nowPlaying,chooser || confirm!=null,{ nowPlaying=true },
        { target,_ -> play(target) },destination,
        { originCurrent() && runtime?.selected?.value==selected },
        { _,_,_ -> null },{ nowPlaying=false },{ nowPlaying=false; chooser=false },strip,
        content={ padding ->
            androidx.compose.foundation.layout.Column(Modifier.padding(padding).padding(20.dp)) {
                androidx.compose.material3.Text("Now Playing",style=androidx.compose.material3.MaterialTheme.typography.headlineMedium)
                androidx.compose.material3.Text(device?.state?.name ?: "Select a device")
                androidx.compose.material3.Text(session?.rendering?.name ?: "Nothing playing")
                session?.let { s ->
                    androidx.compose.material3.TextButton(onClick={ runtime?.control(s.id,if(s.rendering==com.ferrex.android.core.remote.Rendering.Playing) com.ferrex.android.core.remote.Action.Pause else com.ferrex.android.core.remote.Action.Play) }) { androidx.compose.material3.Text(if(s.rendering==com.ferrex.android.core.remote.Rendering.Playing) "Pause" else "Play") }
                    if(s.queue.isNotEmpty()) androidx.compose.material3.TextButton(onClick={runtime?.control(s.id,com.ferrex.android.core.remote.Action.Next(com.ferrex.android.core.remote.Next(s.item.id)))}) { androidx.compose.material3.Text("Next") }
                    androidx.compose.material3.TextButton(onClick={ runtime?.control(s.id,com.ferrex.android.core.remote.Action.Seek(com.ferrex.android.core.remote.Seek(s.item.id,(s.timeline.position_us.toLong()-10_000_000).coerceAtLeast(0).toULong()))) }) { androidx.compose.material3.Text("Back 10 seconds") }
                }
                androidx.compose.material3.TextButton(onClick={ chooser=true }) { androidx.compose.material3.Text("Devices / Move playback") }
                intent?.let { request -> androidx.compose.material3.Text(when(val status=request.status) {
                    com.ferrex.android.core.remote.Status.Accepted -> "Working…"
                    com.ferrex.android.core.remote.Status.Done -> "Done"
                    is com.ferrex.android.core.remote.Status.Confirm -> "Replace current playback?"
                    is com.ferrex.android.core.remote.Status.Failed -> when(val reason=status.value.reason) {
                        is com.ferrex.android.core.remote.FailedReason.LoadFailed -> reason.value.detail
                        else -> reason.toString()
                    }
                }) }
            }
        },
        sheets={
            if(chooser) androidx.compose.material3.AlertDialog(onDismissRequest={chooser=false},title={androidx.compose.material3.Text("Devices")},
                text={ androidx.compose.foundation.layout.Column { roster?.devices.orEmpty().forEach { d ->
                    androidx.compose.material3.TextButton(onClick={runtime?.select(d.key); chooser=false}) {
                        androidx.compose.material3.Text(d.state.name+if(d.presence!=com.ferrex.android.core.remote.Presence.Online) " · ${d.presence}" else if(!d.state.accepts_remote_start) " · Open Ferrex to play here" else "")
                    }
                    session?.let { s -> if(runtime?.roster?.eligible(d,s.item.kind)==true) androidx.compose.material3.TextButton(onClick={ runtime.move(s.id,d.key); runtime.select(d.key); nowPlaying=true; chooser=false }) { androidx.compose.material3.Text("Move here") } }
                } } },confirmButton={ androidx.compose.material3.TextButton(onClick={chooser=false}) { androidx.compose.material3.Text("Close") } })
            if(confirm!=null) androidx.compose.material3.AlertDialog(onDismissRequest={},title={androidx.compose.material3.Text("Replace current playback?")},text={androidx.compose.material3.Text("This device is playing another session.")},
                dismissButton={androidx.compose.material3.TextButton(onClick={runtime?.intents?.cancel()}) { androidx.compose.material3.Text("Cancel") }},
                confirmButton={androidx.compose.material3.TextButton(onClick={runtime?.intents?.confirm()}) { androidx.compose.material3.Text("Replace") }})
        },canStagePlay=::canPlay,stagePlayFromEntry={ target,_,current -> current() && play(target) })
}
