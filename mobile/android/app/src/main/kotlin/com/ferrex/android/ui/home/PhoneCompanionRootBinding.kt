package com.ferrex.android.ui.home

import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.WindowInsetsSides
import androidx.compose.foundation.layout.navigationBars
import androidx.compose.foundation.layout.only
import androidx.compose.foundation.layout.windowInsetsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.runtime.*
import androidx.compose.ui.unit.dp
import androidx.compose.ui.Modifier
import com.ferrex.android.core.companion.*
import com.ferrex.android.core.channels.*
import com.ferrex.android.core.di.AndroidConnectedPlaybackRoot
import com.ferrex.android.core.remote.followedLeader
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
    val targetDevice=roster?.devices?.firstOrNull { it.key==(selected ?: you) }
    val leader=roster?.followedLeader(followed)
    val session=leader?.state?.session
    val local=selected==null || selected==you
    val destination=PhonePlaybackDestination.capture(CompanionState(),local)
    fun target(target: CompanionStartTarget): com.ferrex.android.core.remote.Item? = when(target) {
        is CompanionStartTarget.Movie -> com.ferrex.android.core.remote.Item(com.ferrex.android.core.remote.Id(target.mediaId),com.ferrex.android.core.remote.Kind.Video)
        is CompanionStartTarget.Episode -> com.ferrex.android.core.remote.Item(com.ferrex.android.core.remote.Id(target.mediaId),com.ferrex.android.core.remote.Kind.Video)
        else -> null
    }
    fun canPlay(target: CompanionStartTarget)=originCurrent() && runtime!=null && targetDevice!=null && target(target)!=null && runtime.roster.eligible(targetDevice!!,com.ferrex.android.core.remote.Kind.Video)
    fun play(target: CompanionStartTarget): Boolean {
        if(!canPlay(target)) return false
        return runtime!!.play(target(target) ?: return false).also { if(it) nowPlaying=true }
    }
    val confirm=intent?.takeIf { it.status is com.ferrex.android.core.remote.Status.Confirm }
    val strip: @Composable ()->Unit = {
        Box(Modifier.windowInsetsPadding(WindowInsets.navigationBars.only(WindowInsetsSides.Bottom))) {
            androidx.compose.material3.TextButton(onClick={ chooser=true }) { androidx.compose.material3.Text("Devices") }
        }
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
            var position by remember(session?.id) { mutableStateOf<Long?>(null) }
            LaunchedEffect(runtime,session) { while(isActive) { position=session?.let { runtime?.positionUs(it)?.div(1_000_000) };delay(250) } }
            val display=session?.item?.let { root?.remoteMediaDisplay(it) }
            val notice=intent?.let { request -> when(val status=request.status) {
                com.ferrex.android.core.remote.Status.Accepted -> "Working…"
                com.ferrex.android.core.remote.Status.Done -> "Done"
                is com.ferrex.android.core.remote.Status.Confirm -> "Replace current playback?"
                is com.ferrex.android.core.remote.Status.Failed -> remoteFailure(status.value.reason)
            } }
            PhoneRemoteNowPlaying(display?.title ?: if(session==null) "Nothing playing" else "Video",display?.subtitle,
                leader?.state?.name ?: "No followed playback",session?.let { it.rendering==com.ferrex.android.core.remote.Rendering.Playing },
                position,leader?.state?.volume_ppm?.toFloat()?.div(1_000_000),session?.queue?.isNotEmpty()==true,notice,
                onToggle={session?.let { runtime?.control(it.id,if(it.rendering==com.ferrex.android.core.remote.Rendering.Playing) com.ferrex.android.core.remote.Action.Pause else com.ferrex.android.core.remote.Action.Play) }},
                onBack={session?.let {runtime?.seekBy(it,-10_000_000)}},
                onNext={session?.let {runtime?.control(it.id,com.ferrex.android.core.remote.Action.Next(com.ferrex.android.core.remote.Next(it.item.id)))}},
                onVolume={level ->leader?.let {runtime?.volume(it.key,(level*1_000_000).toUInt()) }},
                onDevices={chooser=true},modifier=Modifier.padding(padding))
        },
        sheets={
            if(chooser) PhoneRemoteDestinationChooser(roster?.devices.orEmpty(),selected,session!=null,
                eligible={ d -> session?.let { runtime?.roster?.eligible(d,it.item.kind) }==true },
                onChoose={runtime?.select(it);chooser=false},
                onMove={ target -> session?.let { runtime?.move(it.id,target);runtime?.select(target);if(!nativeLoaded) nowPlaying=true };chooser=false },
                onFollow={ sessionId -> runtime?.follow(sessionId);nowPlaying=true;chooser=false },
                onDismiss={chooser=false})
            val failed=intent?.takeIf { nativeLoaded && it.id!=dismissedFailure && it.status is com.ferrex.android.core.remote.Status.Failed }
            if(failed!=null) androidx.compose.material3.AlertDialog(onDismissRequest={dismissedFailure=failed.id},title={androidx.compose.material3.Text("Playback request failed")},
                text={androidx.compose.material3.Text(remoteFailure((failed.status as com.ferrex.android.core.remote.Status.Failed).value.reason))},
                confirmButton={androidx.compose.material3.TextButton(onClick={dismissedFailure=failed.id}) { androidx.compose.material3.Text("Close") }})
            if(confirm!=null) androidx.compose.material3.AlertDialog(onDismissRequest={},title={androidx.compose.material3.Text("Replace current playback?")},text={androidx.compose.material3.Text("This device is playing another session.")},
                dismissButton={androidx.compose.material3.TextButton(onClick={runtime?.cancel()}) { androidx.compose.material3.Text("Cancel") }},
                confirmButton={androidx.compose.material3.TextButton(onClick={runtime?.confirm()}) { androidx.compose.material3.Text("Replace") }})
        },canStagePlay=::canPlay,stagePlayFromEntry={ target,_,current -> current() && play(target) },
        acceptsPlay=runtime!=null && targetDevice!=null && runtime.roster.eligible(targetDevice!!,com.ferrex.android.core.remote.Kind.Video),
        stageRoute={ route ->
            val item=com.ferrex.android.core.remote.Item(com.ferrex.android.core.remote.Id(route.logicalMediaId),com.ferrex.android.core.remote.Kind.Video)
            val from=if(route.startOver) com.ferrex.android.core.remote.From.Start else com.ferrex.android.core.remote.From.At(com.ferrex.android.core.remote.At((route.initialStartPositionMs*1000).toULong()))
            (originCurrent() && runtime!=null && targetDevice!=null && runtime.roster.eligible(targetDevice!!,item.kind) && runtime.play(item,from)).also { if(it) nowPlaying=true }
        })
}
