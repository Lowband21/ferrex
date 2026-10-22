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
    val acceptsPlay: Boolean = false,
    val stageRoute: ((com.ferrex.android.core.playback.PlaybackRouteContract) -> Boolean)? = null,
    val playFailureMessage: (CompanionStartTarget?, (() -> Boolean)?) -> String = { _, _ -> "Playback destination changed. Check devices before trying again." },
)
private fun remoteFailure(reason: com.ferrex.android.core.remote.FailedReason): String = when(reason) {
    com.ferrex.android.core.remote.FailedReason.DeviceOffline -> "This device is offline."
    com.ferrex.android.core.remote.FailedReason.NotAccepting -> "Open Ferrex on this device to play here."
    com.ferrex.android.core.remote.FailedReason.NotCapable -> "This device cannot play this item."
    com.ferrex.android.core.remote.FailedReason.SessionGone -> "This session has ended."
    com.ferrex.android.core.remote.FailedReason.ItemMismatch -> "The item changed."
    com.ferrex.android.core.remote.FailedReason.Timeout -> "Playback could not finish in time."
    com.ferrex.android.core.remote.FailedReason.Superseded -> "Playback changed."
    is com.ferrex.android.core.remote.FailedReason.LoadFailed -> reason.value.detail
}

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
    val nativeLoaded=root?.host?.activeRoute!=null
    LaunchedEffect(root?.host?.launchId) { if(root?.host?.activeRoute!=null) nowPlaying=false }
    LaunchedEffect(intent?.id,intent?.status,nativeLoaded) {
        if(!nativeLoaded && (intent?.status==com.ferrex.android.core.remote.Status.Done || intent?.status is com.ferrex.android.core.remote.Status.Failed)) nowPlaying=true
    }
    var dismissedFailure by remember(runtime) { mutableStateOf<com.ferrex.android.core.remote.Id?>(null) }
    val device=roster?.devices?.firstOrNull { it.key==(selected ?: you) }
    val session=roster?.devices?.mapNotNull { it.state.session }?.filter { it.id==followed && it.role==com.ferrex.android.core.remote.Role.Leader }?.maxByOrNull { it.owner_rev.value }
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
    return PhoneCompanionRootBinding(nowPlaying,chooser || confirm!=null,{
        if(nativeLoaded) {
            you?.let { runtime?.select(it) }
            runtime?.state?.value?.session?.let { runtime.follow(it.id) }
            chooser=true
        } else nowPlaying=true
    },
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
                    androidx.compose.material3.TextButton(onClick={ runtime?.seekBy(s,-10_000_000) }) { androidx.compose.material3.Text("Back 10 seconds") }
                }
                device?.let { d ->
                    androidx.compose.material3.TextButton(onClick={runtime?.intents?.submit(com.ferrex.android.core.remote.Intent.Volume(com.ferrex.android.core.remote.VolumeIntent(d.key,(d.state.volume_ppm.toLong()-100_000).coerceAtLeast(0).toUInt())))}) { androidx.compose.material3.Text("Volume −") }
                    androidx.compose.material3.TextButton(onClick={runtime?.intents?.submit(com.ferrex.android.core.remote.Intent.Volume(com.ferrex.android.core.remote.VolumeIntent(d.key,(d.state.volume_ppm.toLong()+100_000).coerceAtMost(1_000_000).toUInt())))}) { androidx.compose.material3.Text("Volume +") }
                }
                androidx.compose.material3.TextButton(onClick={ chooser=true }) { androidx.compose.material3.Text("Devices / Move playback") }
                intent?.let { request -> androidx.compose.material3.Text(when(val status=request.status) {
                    com.ferrex.android.core.remote.Status.Accepted -> "Working…"
                    com.ferrex.android.core.remote.Status.Done -> "Done"
                    is com.ferrex.android.core.remote.Status.Confirm -> "Replace current playback?"
                    is com.ferrex.android.core.remote.Status.Failed -> remoteFailure(status.value.reason)
                }) }
            }
        },
        sheets={
            if(chooser) androidx.compose.material3.AlertDialog(onDismissRequest={chooser=false},title={androidx.compose.material3.Text("Devices")},
                text={ androidx.compose.foundation.layout.Column { roster?.devices.orEmpty().forEach { d ->
                    androidx.compose.material3.TextButton(onClick={runtime?.select(d.key); chooser=false}) {
                        androidx.compose.material3.Text(d.state.name+if(d.presence!=com.ferrex.android.core.remote.Presence.Online) " · ${d.presence}" else if(!d.state.accepts_remote_start) " · Open Ferrex to play here" else "")
                    }
                    session?.let { s -> if(runtime?.roster?.eligible(d,s.item.kind)==true) androidx.compose.material3.TextButton(onClick={ runtime.move(s.id,d.key); runtime.select(d.key); if(!nativeLoaded) nowPlaying=true; chooser=false }) { androidx.compose.material3.Text("Move here") } }
                } } },confirmButton={ androidx.compose.material3.TextButton(onClick={chooser=false}) { androidx.compose.material3.Text("Close") } })
            val failed=intent?.takeIf { nativeLoaded && it.id!=dismissedFailure && it.status is com.ferrex.android.core.remote.Status.Failed }
            if(failed!=null) androidx.compose.material3.AlertDialog(onDismissRequest={dismissedFailure=failed.id},title={androidx.compose.material3.Text("Playback request failed")},
                text={androidx.compose.material3.Text(remoteFailure((failed.status as com.ferrex.android.core.remote.Status.Failed).value.reason))},
                confirmButton={androidx.compose.material3.TextButton(onClick={dismissedFailure=failed.id}) { androidx.compose.material3.Text("Close") }})
            if(confirm!=null) androidx.compose.material3.AlertDialog(onDismissRequest={},title={androidx.compose.material3.Text("Replace current playback?")},text={androidx.compose.material3.Text("This device is playing another session.")},
                dismissButton={androidx.compose.material3.TextButton(onClick={runtime?.intents?.cancel()}) { androidx.compose.material3.Text("Cancel") }},
                confirmButton={androidx.compose.material3.TextButton(onClick={runtime?.intents?.confirm()}) { androidx.compose.material3.Text("Replace") }})
        },canStagePlay=::canPlay,stagePlayFromEntry={ target,_,current -> current() && play(target) },
        acceptsPlay=runtime!=null && device!=null && runtime.roster.eligible(device!!,com.ferrex.android.core.remote.Kind.Video),
        stageRoute={ route ->
            val item=com.ferrex.android.core.remote.Item(com.ferrex.android.core.remote.Id(route.logicalMediaId),com.ferrex.android.core.remote.Kind.Video)
            val from=if(route.startOver) com.ferrex.android.core.remote.From.Start else com.ferrex.android.core.remote.From.At(com.ferrex.android.core.remote.At((route.initialStartPositionMs*1000).toULong()))
            (originCurrent() && runtime!=null && device!=null && runtime.roster.eligible(device!!,item.kind) && runtime.play(item,from)).also { if(it) nowPlaying=true }
        })
}
