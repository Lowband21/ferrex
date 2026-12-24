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
    val localDevices: (@Composable (current: () -> Boolean) -> Unit)?,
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
    val partyOpen by runtime?.party?.panel?.collectAsState() ?: remember { mutableStateOf(false) }
    val roster by runtime?.roster?.roster?.collectAsState() ?: remember { mutableStateOf<RosterSnapshot?>(null) }
    val you by runtime?.you?.collectAsState() ?: remember { mutableStateOf<DeviceKey?>(null) }
    val followed by runtime?.followed?.collectAsState() ?: remember { mutableStateOf<SessionId?>(null) }
    val intent by runtime?.intents?.view?.collectAsState() ?: remember { mutableStateOf<IntentView?>(null) }
    var request by remember(runtime,origin) { mutableStateOf<Pair<Item,From>?>(null) }
    var nowPlaying by remember(runtime,origin) { mutableStateOf(false) }
    var queueOpen by remember(runtime, origin) { mutableStateOf(false) }
    var queueOffset by remember(runtime, origin) { mutableIntStateOf(0) }
    var dismissedFailure by remember(runtime) { mutableStateOf<Uuid?>(null) }
    LaunchedEffect(root?.host?.launchId) { if(root?.host?.activeRoute!=null) nowPlaying=false }
    val leader=roster?.followedLeader(followed)
    val session=leader?.state?.session
    var queuePaged by remember(runtime,origin,session?.id,session?.channel?.channelId) { mutableStateOf(false) }
    val remotePlaying=session!=null && leader.key!=you
    fun stage(item: Item,from: From=From.Start): Boolean {
        if(!originCurrent() || runtime==null) return false
        request=item to from; return true
    }
    fun target(value: CompanionStartTarget): Item? = when(value) {
        is CompanionStartTarget.Movie -> Item(value.mediaId,Kind.VIDEO)
        is CompanionStartTarget.Episode -> Item(value.mediaId,Kind.VIDEO)
        else -> null
    }
    fun stageTarget(value: CompanionStartTarget)=target(value)?.let { stage(it) } ?: false
    val pending = intent?.takeIf { it.pendingTransfer }
    val targetKey = when (val value = pending?.intent) {
        is Intent.Play -> value.to
        is Intent.Move -> value.to
        else -> null
    }
    val destination = roster?.devices?.firstOrNull { it.key == targetKey }
    val destinationName = destination?.shownName ?: "the other device"
    val notice = when {
        pending == null -> null
        pending.status is Status.Confirm -> "Replace playback on $destinationName?"
        pending.intent is Intent.Move -> "Moving to $destinationName…"
        else -> "Preparing on $destinationName…"
    }
    fun cancelPending() {
        if (pending != null && runtime?.intents?.view?.value?.id == pending.id) runtime.cancel()
    }
    var position by remember(session?.id, session?.item) { mutableStateOf<Long?>(null) }
    LaunchedEffect(runtime, session, remotePlaying) {
        if (runtime == null || session == null || !remotePlaying) return@LaunchedEffect
        while (isActive) {
            position = runtime.positionUs(session)
            delay(250)
        }
    }
    val channelState = root?.channels?.state?.collectAsState()?.value
    var refreshedChannelQueue by remember(root, session?.id, session?.ownerRev, session?.item, session?.channel) {
        mutableStateOf<com.ferrex.android.core.playback.PlaybackQueueSnapshot?>(null)
    }
    LaunchedEffect(root, queueOpen, nowPlaying, session?.queue?.isNotEmpty(), session?.id, session?.ownerRev, session?.item, session?.channel, session?.rendering) {
        val current = session?.takeIf { !it.controlOnly && it.channel != null } ?: return@LaunchedEffect
        if (root == null || (!queueOpen && !(nowPlaying && current.queue.isNotEmpty()))) return@LaunchedEffect
        refreshedChannelQueue = null
        while (isActive) {
            val snapshot = root.refreshFollowedQueue(current)
            kotlinx.coroutines.currentCoroutineContext().ensureActive()
            refreshedChannelQueue = snapshot
            if (!queuePaged) queueOffset=com.ferrex.android.core.playback.followedQueueWindowOffset(snapshot)
            if (!queueOpen) break
            // Repeated occurrences share media IDs and do not add an occurrence to
            // the link protocol. Refresh the open read-only lineup from its owner.
            delay(2_000)
        }
    }
    val baseQueueSnapshot = remember(session, root, channelState, refreshedChannelQueue) { session?.takeUnless { it.controlOnly }?.let {
        if (it.channel != null) refreshedChannelQueue ?: com.ferrex.android.core.playback.unknownFollowedChannelQueue(it)
        else root?.followedQueue(it, null)
    } }
    // Only the open queue renders progress. Avoid rebuilding a whole queue window on every scrubber tick.
    val queueSnapshot = if (!queueOpen) baseQueueSnapshot else baseQueueSnapshot?.let { snapshot -> snapshot.copy(items = snapshot.items.map { item ->
        if (item.mediaId != null && item.key == snapshot.facts.currentKey) item.copy(positionMs=(position ?: 0).coerceAtLeast(0).toULong()/1000uL) else item
    }) }
    LaunchedEffect(session?.id, session?.channel?.channelId) {
        queuePaged=false
        queueOffset=queueSnapshot?.let {com.ferrex.android.core.playback.followedQueueWindowOffset(it)} ?: 0
    }
    val followedQueue = remember(queueSnapshot, queueOffset) { queueSnapshot?.let {
        val lastPage=com.ferrex.presentation.ffi.queueWindowOffset(it.items.lastIndex.coerceAtLeast(0).toUInt()).toInt()
        val offset=queueOffset.coerceIn(0,lastPage)
        com.ferrex.presentation.ffi.queueWindow(it.facts,offset.toUInt(),it.items.drop(offset).take(256))
    } }
    val display=session?.takeUnless { it.controlOnly }?.item?.let { root?.remoteMediaDisplay(it) }
    val playingUi=if(remotePlaying) session?.let { current ->
        RemotePlayingUi(if (current.controlOnly) "Catalog playback" else display?.title ?: "Video",listOfNotNull(current.channel?.let {"Channel · ${it.title}"},display?.subtitle).joinToString(" · ").takeIf {it.isNotEmpty()},leader.shownName,deviceIcon(leader.platform),
            current.rendering,position,current.durationUs?.toLongUs(),leader.state.volumePpm.toFloat()/1_000_000,!current.controlOnly && current.queue.isNotEmpty(),current.controlOnly)
    } else null
    val ui = RemotePlayerUi(playingUi, transfer = notice, connected = roster != null,
        targetIcon = destination?.let { deviceIcon(it.platform) } ?: "desktop")
    fun choose(device: RemoteDeviceUi) {
        if (runtime == null || !originCurrent() || runtime.intents.view.value?.pendingTransfer == true) return
        val latest = runtime.roster.roster.value ?: return
        if (remotePlaying && session != null) {
            val owner = latest.followedLeader(runtime.followed.value) ?: return
            val current = owner.state.session ?: return
            if (owner.key == leader?.key && current.id == session.id && current.item == session.item &&
                current.ownerRev == session.ownerRev && latest.canMoveTo(session, device.key)) {
                runtime.move(session.id, device.key)
            }
        } else {
            latest.devices.firstOrNull { it.key == device.key && it.presence == Presence.ONLINE }
                ?.state?.session?.let { runtime.follow(it.id) }
        }
    }
    val actions=RemotePlayerActions(
        toggle={session?.let { runtime?.control(it.id,if(it.rendering==Rendering.PLAYING) Action.Pause else Action.Play) }},
        seekTo={us -> session?.let { runtime?.control(it.id,Action.Seek(it.item.id,us.coerceAtLeast(0).toULong())) }},
        skip={delta -> session?.let { runtime?.seekBy(it,delta) }},
        next = {
            val owner = runtime?.roster?.roster?.value?.followedLeader(runtime.followed.value)
            val live = owner?.state?.session
            if (runtime != null && session != null && originCurrent() && leader?.key == owner?.key &&
                live?.id == session.id && live.ownerRev == session.ownerRev && live.item == session.item &&
                live.channel == session.channel && !live.controlOnly && live.queue.isNotEmpty() &&
                (live.channel == null || followedQueue?.canNext == true)) {
                runtime.control(session.id, Action.Next(session.item.id))
            }
        },
        volume={level -> leader?.let { runtime?.volume(it.key,(level*1_000_000).toUInt()) }},
        chooseDevice=::choose,cancel=::cancelPending)
    val strip: (@Composable ()->Unit)? = if(playingUi!=null || pending!=null) { { PhoneRemoteBar(ui,{nowPlaying=true},actions) } } else null
    return PhoneCompanionRootBinding(nowPlaying, partyOpen || request != null || intent?.status is Status.Confirm, {
        request = null
        nowPlaying = true
    }, { value,_ -> stageTarget(value) },PhonePlaybackDestination.capture(CompanionState(),true),
        originCurrent,{ _,_,_ -> null },{nowPlaying=false},{nowPlaying=false;request=null},strip,
        localDevices = root?.let { connected -> { current ->
            LocalPlaybackDevices(connected, roster, you, notice, pending?.let { ::cancelPending }, current)
        } },
        content = {
            val devices = roster?.playbackDevices(you, if (remotePlaying) DeviceAction.Move else DeviceAction.Show, session) {
                root?.remoteMediaDisplay(it)?.title
            }.orEmpty()
            PhoneRemoteNowPlayingPanel(ui.copy(devices = devices), actions, onCollapse = { nowPlaying = false },
                watchParty = runtime?.party?.takeUnless { session?.controlOnly == true }, queue = followedQueue, onOpenQueue = { queuePaged = false; queueOpen = true })
        },
        sheets={
            root?.let { WatchPartyHost(it.remote.party, it.host.activeRoute != null, tv = false) }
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

            request?.let { play ->
                val targets = roster?.playbackDevices(you, DeviceAction.Play, kind = play.first.kind) {
                    root?.remoteMediaDisplay(it)?.title
                }.orEmpty()
                PhoneRemoteDestinationChooser(targets, onChoose = { device ->
                    if (originCurrent() && request == play && runtime?.roster?.roster?.value?.devices?.any {
                            it.key == device.key && it.eligibleFor(play.first.kind)
                        } == true) runtime.play(device.key, play.first, play.second)
                    request = null
                }, onDismiss = { request = null })
            }
            val failed=intent?.takeIf { it.id!=dismissedFailure && it.status is Status.Failed && (it.status as Status.Failed).reason!=FailedReason.Superseded }
            if(failed!=null) AlertDialog(onDismissRequest={dismissedFailure=failed.id},title={Text("Playback request failed")},
                text={Text(remoteFailure((failed.status as Status.Failed).reason))},confirmButton={TextButton(onClick={dismissedFailure=failed.id}) {Text("Close")}})
            val confirmation = pending?.status as? Status.Confirm
            if (pending != null && confirmation != null && runtime != null) {
                val replacing = destination?.takeIf { it.presence == Presence.ONLINE }?.state?.session
                    ?.takeIf { it.id == confirmation.replacing }
                val title = replacing?.takeUnless { it.controlOnly }?.let { root.remoteMediaDisplay(it.item)?.title ?: "another video" }
                PlaybackReplacementDialog(destinationName, title, pending.intent is Intent.Move, ::cancelPending) {
                    val current = runtime.roster.roster.value?.devices
                        ?.firstOrNull { it.key == targetKey && it.presence == Presence.ONLINE }?.state?.session
                    if (runtime.intents.view.value == pending && replacing != null && current?.id == replacing.id &&
                        current.item == replacing.item && current.ownerRev == replacing.ownerRev) {
                        runtime.confirm()
                    }
                }
            }
        },canStagePlay={originCurrent() && runtime!=null && target(it)!=null},
        stagePlayFromEntry={value,_,current -> current() && stageTarget(value)},acceptsPlay=runtime!=null,
        stageRoute={route -> stage(Item(route.logicalMediaId,Kind.VIDEO),if(route.startOver) From.Start else From.At((route.initialStartPositionMs*1000).toULong()))})
}

private val IntentView.pendingTransfer: Boolean
    get() = (intent is Intent.Play || intent is Intent.Move) && (status == Status.Accepted || status is Status.Confirm)

/** Opening the sheet never changes the followed session. Only an explicit move does that. */
@Composable
private fun LocalPlaybackDevices(root: AndroidConnectedPlaybackRoot, roster: RosterSnapshot?, you: DeviceKey?,
    notice: String?, onCancel: (() -> Unit)?, current: () -> Boolean) {
    val runtime = root.remote
    WatchPartyEntry(runtime.party, current)
    val party by runtime.party.state.collectAsState()
    if (party.current != null) return
    val local by runtime.state.collectAsState()
    val source = roster?.localMoveSource(you, local?.session, root.host.activeRoute?.logicalMediaId)
    val targets = if (roster == null || source == null) emptyList()
        else roster.playbackDevices(you, DeviceAction.Move, source) { root.remoteMediaDisplay(it)?.title }
    var problem by remember(source?.id, notice) { mutableStateOf<String?>(null) }
    PlaybackDestinations(targets, DeviceAction.Move, notice = notice ?: problem, onCancel = onCancel,
        unavailable = when {
            roster == null -> "Devices are unavailable. Check your connection."
            source == null && notice == null -> "Waiting for playback on this phone…"
            else -> null
        },
        onChoose = choose@{ device ->
            if (source == null || !current() || runtime.intents.view.value?.pendingTransfer == true) return@choose
            val latest = runtime.roster.roster.value
            val active = latest?.localMoveSource(runtime.you.value, runtime.state.value?.session, root.host.activeRoute?.logicalMediaId)
            if (active?.id != source.id || active.item != source.item || active.ownerRev != source.ownerRev ||
                latest?.canMoveTo(source, device.key) != true) {
                problem = "Playback or device availability changed. Choose a device again."
            } else if (!runtime.move(source.id, device.key)) {
                problem = "Couldn't start the move. Try again."
            }
        })
}
