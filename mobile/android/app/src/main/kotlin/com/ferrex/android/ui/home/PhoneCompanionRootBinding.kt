package com.ferrex.android.ui.home

import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.material3.*
import androidx.compose.runtime.*
import com.ferrex.android.core.companion.CompanionStartTarget
import com.ferrex.android.core.companion.CompanionState
import com.ferrex.android.core.channels.*
import com.ferrex.android.core.di.AndroidConnectedPlaybackRoot
import com.ferrex.android.core.playback.PlaybackRouteContract
import com.ferrex.android.core.remote.*
import com.ferrex.remote.core.Action
import com.ferrex.remote.core.DeviceKey
import com.ferrex.remote.core.FailedReason
import com.ferrex.remote.core.From
import com.ferrex.remote.core.Intent
import com.ferrex.remote.core.Item
import com.ferrex.remote.core.Kind
import com.ferrex.remote.core.Presence
import com.ferrex.remote.core.Rendering
import com.ferrex.remote.core.SessionId
import com.ferrex.remote.core.Status
import com.ferrex.remote.core.Uuid
import com.ferrex.android.ui.companion.*
import kotlinx.coroutines.ensureActive
import kotlinx.coroutines.delay
import kotlinx.coroutines.isActive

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
    val stageRoute: ((PlaybackRouteContract) -> Boolean)? = null,
    val playFailureMessage: (CompanionStartTarget?, (() -> Boolean)?) -> String = { _, _ -> "Playback could not start. Try Play again." },
)
private fun remoteFailure(reason: FailedReason): String = when(reason) {
    FailedReason.DeviceOffline -> "This device is offline."
    FailedReason.NotAccepting -> "Open Ferrex on this device to play here."
    FailedReason.NotCapable -> "This device cannot play this item."
    FailedReason.SessionGone -> "This session has ended."
    FailedReason.ItemMismatch -> "The item changed."
    FailedReason.Timeout -> "Playback could not finish in time."
    FailedReason.Superseded -> "Playback request cancelled."
    is FailedReason.LoadFailed -> reason.detail
}

/** Play stays local. A picker carries only the item for this explicit Play-on press. */
@Composable
internal fun rememberPhoneCompanionRoot(root: AndroidConnectedPlaybackRoot?,origin: Any,
    originCurrent: () -> Boolean): PhoneCompanionRootBinding {
    val runtime=root?.remote
    val roster by runtime?.roster?.roster?.collectAsState() ?: remember { mutableStateOf<RosterSnapshot?>(null) }
    val you by runtime?.you?.collectAsState() ?: remember { mutableStateOf<DeviceKey?>(null) }
    val followed by runtime?.followed?.collectAsState() ?: remember { mutableStateOf<SessionId?>(null) }
    val intent by runtime?.intents?.view?.collectAsState() ?: remember { mutableStateOf<IntentView?>(null) }
    var chooser by remember(runtime,origin) { mutableStateOf(false) }
    var request by remember(runtime,origin) { mutableStateOf<Pair<Item,From>?>(null) }
    var nowPlaying by remember(runtime,origin) { mutableStateOf(false) }
    var queueOpen by remember(runtime, origin) { mutableStateOf(false) }
    var queueOffset by remember(runtime, origin) { mutableIntStateOf(0) }
    var dismissedFailure by remember(runtime) { mutableStateOf<Uuid?>(null) }
    val nativeLoaded=root?.host?.activeRoute!=null
    LaunchedEffect(root?.host?.launchId) { if(root?.host?.activeRoute!=null) nowPlaying=false }
    val leader=roster?.followedLeader(followed)
    val session=leader?.state?.session
    var queuePaged by remember(runtime,origin,session?.id,session?.channel?.channelId) { mutableStateOf(false) }
    val remotePlaying=session!=null && leader.key!=you
    fun stage(item: Item,from: From=From.Start): Boolean {
        if(!originCurrent() || runtime==null) return false
        request=item to from; chooser=true; return true
    }
    fun target(value: CompanionStartTarget): Item? = when(value) {
        is CompanionStartTarget.Movie -> Item(value.mediaId,Kind.VIDEO)
        is CompanionStartTarget.Episode -> Item(value.mediaId,Kind.VIDEO)
        else -> null
    }
    fun stageTarget(value: CompanionStartTarget)=target(value)?.let { stage(it) } ?: false
    val pending=intent?.takeIf { it.status==Status.Accepted || it.status is Status.Confirm }
    val targetKey=when(val value=pending?.intent) { is Intent.Play -> value.to; is Intent.Move -> value.to; else -> null }
    val destination=roster?.devices?.firstOrNull { it.key==targetKey }
    val notice=intent?.let { operation -> when(val status=operation.status) {
        Status.Accepted -> if(targetKey==null) "Updating playback…" else if(destination?.state?.session?.rendering in listOf(Rendering.PAUSED,Rendering.PLAYING)) "Syncing…" else "Preparing on ${destination?.shownName ?: "device"}…"
        Status.Done -> null
        is Status.Confirm -> "Replace playback on ${destination?.shownName ?: "device"}?"
        is Status.Failed -> remoteFailure(status.reason)
    } }
    val devices=roster?.devices.orEmpty().sortedForChooser(you).map { device ->
        val renderingHere=request==null && session!=null && device.state.session?.let { it.id==session.id }==true
        val media=device.state.session?.item?.let { root?.remoteMediaDisplay(it) }
        val status=when {
            device.presence==Presence.RECONNECTING -> "Reconnecting…"
            device.presence==Presence.OFFLINE -> offlineStatus(device.lastSeenUnixMs)
            !device.state.acceptsRemoteStart -> "Open Ferrex on this device to play here"
            !device.caps.video -> "This device cannot play video"
            device.state.session!=null -> "Playing ${media?.let { listOfNotNull(it.title,it.subtitle).joinToString(" · ") } ?: "video"}"
            else -> "Ready"
        }
        RemoteDeviceUi(device.key,device.shownName,deviceIcon(device.platform),"${platformLabel(device.platform)} · $status",renderingHere,false,
            if(request!=null || session!=null) runtime?.roster?.eligible(device,request?.first?.kind ?: session?.item?.kind ?: Kind.VIDEO)==true else device.state.session!=null && device.presence!=Presence.OFFLINE,
            self=device.key==you,offline=device.presence==Presence.OFFLINE,
            primaryAction=if(request==null && session==null) if(device.state.session!=null) "Show playback" else "Ready" else null)
    }
    var position by remember(session?.id) { mutableStateOf<Long?>(null) }
    LaunchedEffect(runtime,session) { while(isActive) { position=session?.let { runtime?.positionUs(it) };delay(250) } }
    val channelState = root?.channels?.state?.collectAsState()?.value
    var refreshedChannelQueue by remember(root, session?.id, session?.ownerRev, session?.item, session?.channel) {
        mutableStateOf<com.ferrex.android.core.playback.PlaybackQueueSnapshot?>(null)
    }
    LaunchedEffect(root, queueOpen, session?.id, session?.ownerRev, session?.item, session?.channel, session?.rendering) {
        val current = session?.takeIf { it.channel != null } ?: return@LaunchedEffect
        if (!queueOpen || root == null) return@LaunchedEffect
        refreshedChannelQueue = null
        while (isActive) {
            val snapshot = root.refreshFollowedQueue(current)
            kotlinx.coroutines.currentCoroutineContext().ensureActive()
            refreshedChannelQueue = snapshot
            if (!queuePaged) queueOffset=com.ferrex.android.core.playback.followedQueueWindowOffset(snapshot)
            // Repeated occurrences share media IDs and do not add an occurrence to
            // the link protocol. Refresh the open read-only lineup from its owner.
            delay(2_000)
        }
    }
    val baseQueueSnapshot = remember(session, root, channelState, refreshedChannelQueue) { session?.let {
        if (it.channel != null) refreshedChannelQueue ?: com.ferrex.android.core.playback.unknownFollowedChannelQueue(it)
        else root?.followedQueue(it, null)
    } }
    val queueSnapshot = baseQueueSnapshot?.let { snapshot -> snapshot.copy(items = snapshot.items.map { item ->
        if (item.key == snapshot.facts.currentKey) item.copy(positionMs=(position ?: 0).coerceAtLeast(0).toULong()/1000uL) else item
    }) }
    LaunchedEffect(session?.id, session?.channel?.channelId) {
        queuePaged=false
        queueOffset=queueSnapshot?.let {com.ferrex.android.core.playback.followedQueueWindowOffset(it)} ?: 0
    }
    val followedQueue = queueSnapshot?.let {
        val lastPage=com.ferrex.presentation.ffi.queueWindowOffset(it.items.lastIndex.coerceAtLeast(0).toUInt()).toInt()
        val offset=queueOffset.coerceIn(0,lastPage)
        com.ferrex.presentation.ffi.queueWindow(it.facts,offset.toUInt(),it.items.drop(offset).take(256))
    }
    val display=session?.item?.let { root?.remoteMediaDisplay(it) }
    val playingUi=if(remotePlaying) session?.let { current ->
        RemotePlayingUi(display?.title ?: "Video",listOfNotNull(current.channel?.let {"Channel · ${it.title}"},display?.subtitle).joinToString(" · ").takeIf {it.isNotEmpty()},leader.shownName,deviceIcon(leader.platform),
            current.rendering==Rendering.PLAYING,position,current.durationUs?.toLong(),leader.state.volumePpm.toFloat()/1_000_000,current.queue.isNotEmpty())
    } else null
    val ui=RemotePlayerUi(playingUi,if(pending!=null) notice else null,"desktop",devices,notice,pending!=null)
    fun choose(device: RemoteDeviceUi) {
        val play=request
        if(play!=null && originCurrent()) runtime?.play(device.key,play.first,play.second)
        else if(session!=null) runtime?.move(session.id,device.key)
        else roster?.devices?.firstOrNull {it.key==device.key}?.state?.session?.let {runtime?.follow(it.id);nowPlaying=true}
        request=null;chooser=false
    }
    val actions=RemotePlayerActions(
        toggle={session?.let { runtime?.control(it.id,if(it.rendering==Rendering.PLAYING) Action.Pause else Action.Play) }},
        seekTo={us -> session?.let { runtime?.control(it.id,Action.Seek(it.item.id,us.coerceAtLeast(0).toULong())) }},
        skip={delta -> session?.let { runtime?.seekBy(it,delta) }},
        next={session?.let {runtime?.control(it.id,Action.Next(it.item.id))}},
        volume={level -> leader?.let { runtime?.volume(it.key,(level*1_000_000).toUInt()) }},
        chooseDevice=::choose,openTargets={request=null;chooser=true},cancel={runtime?.cancel()})
    val strip: (@Composable ()->Unit)? = if(playingUi!=null || pending!=null) { { PhoneRemoteBar(ui,{nowPlaying=true},actions) } } else null
    return PhoneCompanionRootBinding(nowPlaying,chooser || intent?.status is Status.Confirm,{
        request=null
        if(nativeLoaded) { runtime?.state?.value?.session?.let { runtime.follow(it.id) };chooser=true }
        else { nowPlaying=true }
    }, { value,_ -> stageTarget(value) },PhonePlaybackDestination.capture(CompanionState(),true),
        originCurrent,{ _,_,_ -> null },{nowPlaying=false},{nowPlaying=false;chooser=false;request=null},strip,
        content={PhoneRemoteNowPlayingPanel(ui,actions,onCollapse={nowPlaying=false},queue=followedQueue,onOpenQueue={queuePaged=false;queueOpen=true})},
        sheets={
            if (queueOpen) followedQueue?.let { queue ->
                com.ferrex.android.ui.player.PlaybackQueueSheet(queue, false,
                    onDismiss = { queueOpen=false }, onPage = { queuePaged=true;queueOffset=it },
                    onJump = { key ->
                        val index = queueSnapshot?.items?.indexOfFirst { it.key==key } ?: -1
                        if (index>=0 && session?.channel==null && leader!=null) {
                            val item = (listOfNotNull(session?.item)+session?.queue.orEmpty()).getOrNull(index)
                            if (item!=null && runtime?.play(leader.key,item)==true) queueOpen=false
                        }
                    }, artwork=root?.host?.queueBinding?.artwork())
            }

            if(chooser) PhoneRemoteDestinationChooser(devices,moving=request==null && session!=null,
                onChoose=::choose,onDismiss={chooser=false;request=null})
            val failed=intent?.takeIf { it.id!=dismissedFailure && it.status is Status.Failed && (it.status as Status.Failed).reason!=FailedReason.Superseded }
            if(failed!=null) AlertDialog(onDismissRequest={dismissedFailure=failed.id},title={Text("Playback request failed")},
                text={Text(remoteFailure((failed.status as Status.Failed).reason))},confirmButton={TextButton(onClick={dismissedFailure=failed.id}) {Text("Close")}})
            if(intent?.status is Status.Confirm) AlertDialog(onDismissRequest={runtime?.cancel()},title={Text("Replace current playback?")},
                text={Text("${destination?.shownName ?: "This device"} is playing ${destination?.state?.session?.item?.let { root?.remoteMediaDisplay(it)?.title } ?: "another session"}.")},
                dismissButton={TextButton(onClick={runtime?.cancel()}) {Text("Cancel")}},confirmButton={TextButton(onClick={runtime?.confirm()}) {Text("Replace")}})
        },canStagePlay={originCurrent() && runtime!=null && target(it)!=null},
        stagePlayFromEntry={value,_,current -> current() && stageTarget(value)},acceptsPlay=runtime!=null,
        stageRoute={route -> stage(Item(route.logicalMediaId,Kind.VIDEO),if(route.startOver) From.Start else From.At((route.initialStartPositionMs*1000).toULong()))})
}

private fun offlineStatus(lastSeen: ULong?): String {
    val days=lastSeen?.let { ((System.currentTimeMillis()-it.toLong()).coerceAtLeast(0)/86_400_000L) }
    return if(days!=null && days>0) "Offline · last seen $days d ago" else "Offline"
}
