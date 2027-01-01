package com.ferrex.android.ui.home

import com.ferrex.android.ui.components.FerrexFeedback
import com.ferrex.android.ui.components.FeedbackKind
import com.ferrex.android.ui.components.FerrexStatusAction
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
import com.ferrex.remote.core.GroupAction
import com.ferrex.remote.core.playbackGroupControl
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
    val devicesConnection=remember(root) { root?.let(::DeviceConnection) }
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
    val me = you
    val snapshot = roster
    val party = runtime?.party?.state?.collectAsState()?.value
    val choices = remember(snapshot, me) {
        if (snapshot == null || me == null) emptyList() else snapshot.playbacks(me)
    }
    if (devicesConnection != null) ObservePlaybackSelection(devicesConnection, me, snapshot, choices)
    val leader = if (me != null && snapshot != null) {
        devicesConnection?.resolve(me, snapshot, false, choices, party?.current, following = followed)
    } else null
    val group = leader?.routing?.group
    val clock = group?.transport
    val session = leader?.state?.session?.takeIf { group == null }
    val selection = choices.firstOrNull { leader != null && leader.key in it.devices }
    LaunchedEffect(selection?.id) { queueOpen = false; queueOffset = 0 }
    val canSelect = party?.routing == null && party?.joining != true && party?.reconnecting != true &&
        intent?.pendingTransfer != true
    fun current() = leader != null && originCurrent() && canSelect && devicesConnection?.current(leader) == true
    val picker: (@Composable (Boolean) -> Unit)? = if (me != null && snapshot != null &&
        devicesConnection != null && choices.size > 1) { { compact ->
            PlaybackPicker(devicesConnection, me, snapshot, choices, leader, canSelect,
                compact = compact, current = originCurrent) { queueOpen = false }
        } } else null
    var queuePaged by remember(runtime,origin,session?.id,session?.channel?.channelId) { mutableStateOf(false) }
    val remotePlaying = me != null && leader != null && selection != null && me !in selection.devices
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
    var position by remember(selection?.id, session?.item, group?.occurrence) { mutableStateOf<Long?>(null) }
    LaunchedEffect(runtime, session, clock, remotePlaying) {
        if (runtime == null || !remotePlaying) return@LaunchedEffect
        val timeline = clock?.timeline ?: session?.timeline ?: return@LaunchedEffect
        while (isActive) {
            position = runtime.positionUs(timeline)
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
    val display = session?.takeUnless { it.controlOnly }?.item?.let { root?.remoteMediaDisplay(it) }
    val groupPlaying = group?.playing == true
    val groupToggle = if (groupPlaying) GroupAction.Pause else GroupAction.Play
    val groupDuration = clock?.durationUs?.toLongUs()
    val playingUi = if (remotePlaying && leader != null) {
        val device = selection?.name ?: leader.shownName
        val available = canSelect && leader.presence == Presence.ONLINE
        if (group != null) RemotePlayingUi(
            group.title ?: "Playback group", if (group.screens > 1u) "${group.screens} screens" else null,
            device, deviceIcon(leader.platform), if (groupPlaying) Rendering.PLAYING else Rendering.PAUSED,
            position, groupDuration, null, false, canControl = available &&
                playbackGroupControl(leader, groupToggle) != null)
        else session?.let { current ->
            RemotePlayingUi(if (current.controlOnly) "Now playing" else display?.title ?: "Video",
                if (current.controlOnly) null else listOfNotNull(current.channel?.let { "Channel · ${it.title}" }, display?.subtitle)
                    .joinToString(" · ").takeIf { it.isNotEmpty() }, device, deviceIcon(leader.platform),
                current.rendering, position, current.durationUs?.toLongUs(), leader.state.volumePpm.toFloat() / 1_000_000,
                !current.controlOnly && current.queue.isNotEmpty(), current.controlOnly,
                canControl = available && current.rendering != Rendering.LOADING)
        }
    } else null
    val ui = RemotePlayerUi(playingUi, transfer = notice,
        targetIcon = destination?.let { deviceIcon(it.platform) } ?: "desktop")
    fun seek(us: Long) {
        if (!current() || playingUi?.canControl != true) return
        if (leader != null && group != null && groupDuration != null) {
            runtime?.party?.controlGroup(leader, GroupAction.Seek(us.coerceIn(0L, groupDuration).toULong()))
        } else if (session != null) {
            runtime?.control(session.id, Action.Seek(session.item.id, us.coerceAtLeast(0L).toULong()))
        }
    }
    val actions=RemotePlayerActions(
        toggle = {
            if (current() && playingUi?.canControl == true) {
                if (group != null && leader != null) runtime?.party?.controlGroup(leader, groupToggle)
                else if (session != null) runtime?.control(session.id,
                    if (session.rendering == Rendering.PLAYING) Action.Pause else Action.Play)
            }
        },
        seekTo = ::seek,
        skip = { delta ->
            if (group != null && clock != null) runtime?.positionUs(clock.timeline)?.let { seek(it + delta) }
            else if (session != null && current()) runtime?.seekBy(session, delta)
        },
        next = {
            val owner = runtime?.roster?.roster?.value?.followedLeader(session?.id)
            val live = owner?.state?.session
            if (runtime != null && session != null && current() && leader?.key == owner?.key &&
                live?.id == session.id && live.ownerRev == session.ownerRev && live.item == session.item &&
                live.channel == session.channel && !live.controlOnly && live.queue.isNotEmpty() &&
                (live.channel == null || followedQueue?.canNext == true)) {
                runtime.control(session.id, Action.Next(session.item.id))
            }
        },
        volume={level -> if (current() && group == null) leader?.let { runtime?.volume(it.key,(level*1_000_000).toUInt()) }},
        cancel=::cancelPending)
    if (playingUi == null && pending != null && notice != null && pending.status !is Status.Confirm && !nowPlaying) {
        FerrexFeedback(notice, kind = FeedbackKind.Toast, subject = pending.id, actions = listOf(
            FerrexStatusAction("Open Now Playing") { nowPlaying = true },
            FerrexStatusAction("Cancel", onClick = ::cancelPending),
        ))
    }
    val strip: (@Composable ()->Unit)? = if(playingUi!=null) { { PhoneRemoteBar(ui,{nowPlaying=true},actions,picker) } } else null
    return PhoneCompanionRootBinding(nowPlaying, partyOpen || request != null || intent?.status is Status.Confirm, {
        request = null
        nowPlaying = true
    }, { value,_ -> stageTarget(value) },PhonePlaybackDestination.capture(CompanionState(),true),
        originCurrent,{ _,_,_ -> null },{nowPlaying=false},{nowPlaying=false;request=null},strip,
        localDevices = devicesConnection?.let { connected -> { current ->
            PlaybackDevices(connected, local = true, originCurrent = current)
        } },
        content = {
            PhoneRemoteNowPlayingPanel(ui, actions, sourcePicker = picker, onCollapse = { nowPlaying = false },
                deviceList = {
                    if (devicesConnection != null) {
                        PlaybackDevices(devicesConnection, local = false, showHeading = playingUi != null,
                            originCurrent = originCurrent, embedded = true)
                    } else {
                        Text("Devices are unavailable. Check your connection.")
                    }
                }, queue = followedQueue, onOpenQueue = { queuePaged = false; queueOpen = true })
        },
        sheets={
            root?.let { WatchPartyHost(it.remote.party, it.host.activeRoute != null, tv = false, connected = devicesConnection) }
            if (queueOpen) followedQueue?.let { queue ->
                com.ferrex.android.ui.player.PlaybackQueueSheet(queue, false,
                    onDismiss = { queueOpen=false }, onPage = { queuePaged=true;queueOffset=it },
                    onJump = { key ->
                        val index = queueSnapshot?.items?.indexOfFirst { it.key==key } ?: -1
                        if (index>=0 && session?.channel==null && leader!=null && current()) {
                            val item = (listOfNotNull(session?.item)+session?.queue.orEmpty()).getOrNull(index)
                            if (item!=null && runtime?.play(leader.key,item)==true) queueOpen=false
                        }
                    }, artwork=root?.host?.queueBinding?.artwork())
            }

            request?.let { play ->
                val targets = roster?.playDestinations(you, play.first.kind) {
                    root?.remoteMediaDisplay(it)?.title
                }.orEmpty()
                PhoneRemoteDestinationChooser(targets, onChoose = { device ->
                    if (originCurrent() && request == play && runtime?.roster?.roster?.value?.devices?.any {
                            it.key == device.key && it.eligibleFor(play.first.kind)
                        } == true && runtime.play(device.key, play.first, play.second)) devicesConnection?.choosePlayback(null)
                    request = null
                }, onDismiss = { request = null })
            }
            val failed=intent?.takeIf { it.id!=dismissedFailure && it.status is Status.Failed && (it.status as Status.Failed).reason!=FailedReason.Superseded }
            if(failed!=null) AlertDialog(onDismissRequest={dismissedFailure=failed.id},title={Text("Playback request failed")},
                text={Text(remoteFailure((failed.status as Status.Failed).reason))},confirmButton={TextButton(onClick={dismissedFailure=failed.id}) {Text("Close")}})
            val confirmation = pending?.status as? Status.Confirm
            if (pending != null && confirmation != null && runtime != null) {
                val expected = remember(pending.id, confirmation.replacing) {
                    destination?.state?.session?.takeIf { it.id == confirmation.replacing }
                }
                val replacing = destination?.takeIf { it.presence == Presence.ONLINE }?.state?.session
                    ?.takeIf { !it.controlOnly && it.id == expected?.id &&
                        it.ownerRev == expected.ownerRev && it.item == expected.item }
                val title = replacing?.let { root.remoteMediaDisplay(it.item)?.title ?: "another video" }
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
