package com.ferrex.android.ui.home

import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.padding
import androidx.compose.runtime.*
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
)
private enum class CompanionSheetKind { Destination, Queue, Audio, Subtitle, Transfer, Play }
private data class CompanionSheetVisit(val kind: CompanionSheetKind, val id: String, val fence: CompanionReadFence)

/** Presentation lifetime only; all transport, choices and dispatched intent stay on the service graph. */
@Composable
internal fun rememberPhoneCompanionRoot(root: AndroidConnectedPlaybackRoot?, origin: Any,
    originCurrent: () -> Boolean): PhoneCompanionRootBinding {
    val gateway = root?.companionGateway
    val actions = root?.companionActions
    val empty = remember { mutableStateOf(CompanionState()) }
    val observed by gateway?.controller?.state?.collectAsState() ?: empty
    val emptyGateway = remember { mutableStateOf(CompanionGatewayState()) }
    val gatewayState by gateway?.state?.collectAsState() ?: emptyGateway
    val emptyPlay = remember { mutableStateOf<PhonePlayChoice?>(null) }
    val play by actions?.playChoice?.collectAsState() ?: emptyPlay
    val emptyTransfer = remember { mutableStateOf<PhoneTransferChoice?>(null) }
    val transfer by actions?.transferChoice?.collectAsState() ?: emptyTransfer
    val emptyDraft = remember { mutableStateOf(PhoneTransferDraft()) }
    val transferDraft by actions?.transferDraft?.collectAsState() ?: emptyDraft
    val emptyPreparing = remember { mutableStateOf(false) }
    val preparing by actions?.transferPreparing?.collectAsState() ?: emptyPreparing
    val emptyProblem = remember { mutableStateOf<String?>(null) }
    val problem by actions?.transferProblem?.collectAsState() ?: emptyProblem
    val scope = rememberCoroutineScope()
    var checkingHistory by remember(root, origin, observed.authority) { mutableStateOf(false) }
    var historyProblem by remember(root, origin, observed.authority) { mutableStateOf<String?>(null) }
    var now by remember(root) { mutableStateOf(root?.monotonicNow() ?: 0L) }
    LaunchedEffect(root) { if (root != null) while (isActive) { now = root.monotonicNow(); delay(1000) } }
    var nowPlayingVisit by remember(root, origin, observed.authority) { mutableStateOf<String?>(null) }
    val renderedNowPlaying = nowPlayingVisit
    var sheet by remember(root, origin, observed.authority) { mutableStateOf<CompanionSheetVisit?>(null) }
    val authority = observed.authority
    fun current() = root != null && authority != null && root.companion.state.value.authority == authority &&
        root.companionClient.value?.isCurrent() == true && originCurrent()
    fun open(kind: CompanionSheetKind) {
        if (!current()) return
        val fence = gateway?.controller?.readFence() ?: return
        sheet = CompanionSheetVisit(kind, UUID.randomUUID().toString(), fence)
        if (kind == CompanionSheetKind.Destination) scope.launch { if (current()) gateway.refresh() }
    }
    val renderedSheet = sheet
    fun sheetCurrent() = current() && renderedSheet != null && sheet == renderedSheet &&
        gateway?.controller?.readFence() == renderedSheet.fence
    // Choosing a device is scoped to this account and sheet visit. The old
    // destination's incarnation can change while the directory remains open.
    fun destinationSheetCurrent() = current() && renderedSheet?.kind == CompanionSheetKind.Destination && sheet == renderedSheet
    fun dismissSheet() {
        if (sheet != renderedSheet) return
        sheet = null
        if (current() && actions != null && actions.playChoice.value === play && actions.transferChoice.value === transfer &&
            actions.transferDraft.value == transferDraft) actions.closeChoices()
    }
    fun close() {
        if (!current() || sheet != renderedSheet || nowPlayingVisit != renderedNowPlaying) return
        sheet = null; nowPlayingVisit = null
        if (actions != null && actions.playChoice.value === play && actions.transferChoice.value === transfer &&
            actions.transferDraft.value == transferDraft) actions.closeChoices()
    }
    fun command(displayed: CompanionDisplayedCommand) { if (current()) actions?.request(displayed) }
    fun check(id: String?) {
        if (!current()) return
        if (id != null) actions?.checkStatus(id) else scope.launch { gateway?.refresh() }
    }
    LaunchedEffect(play) { if (play != null && current()) open(CompanionSheetKind.Play) }
    val presentation = PhoneCompanionPresentation.from(observed, now)
    val openNow: (() -> Unit)? = if (root == null) null else ({ if (current()) nowPlayingVisit = UUID.randomUUID().toString() })
    val displayedDestination = CompanionActionFence.capture(observed)
    val displayedWaitingReturn = observed.observation?.let {
        it.status == CompanionPlaybackStatus.Idle && it.sessionId == null && it.continuation != null && it.oneOffs.isEmpty()
    } == true
    val playbackDestination = PhonePlaybackDestination.capture(observed, root?.localPlaybackSelected ?: true)
    val playbackDestinationCurrent = {
        (root == null || authority != null && root.companionClient.value?.isCurrent() == true) && playbackDestination.isCurrent(
            root?.companion?.state?.value ?: observed, root?.localPlaybackSelected ?: true)
    }
    val stagePlay: ((CompanionStartTarget, String?) -> Boolean)? = displayedDestination?.let { original ->
        { target, title ->
            current() && if (gateway?.captureDisplayedQueuePlaybackResume(target, original) != null)
                actions?.stageDisplayedQueuePlaybackResume(target, original, title) == true
            else actions?.stageDisplayedPlay(target, original, title) == true
        }
    }
    val displayedChannelPlay: (ChannelFeatureFence, ChannelBoardReadModel, () -> Boolean) -> ChannelDisplayedRemotePlay? = {
        shownFence, shownBoard, boardCurrent ->
        displayedDestination?.takeIf { root != null }?.let { original ->
            phoneChannelRemotePlay(shownFence, shownBoard, original, { root!!.channelFeature.snapshot() },
                { current() && playbackDestinationCurrent() && !playbackDestination.local && boardCurrent() },
                { target, frame ->
                    if (displayedWaitingReturn) gateway?.captureDisplayedQueueReturn(target, frame)?.let { originalQueue ->
                        gateway.displayedPlayAvailability(target, frame, null, originalQueue).now
                    } == true else actions?.canStageDisplayedPlay(target, frame) == true
                },
                { target, frame, title ->
                    if (displayedWaitingReturn) actions?.stageDisplayedQueueReturnResume(target, frame, title) == true
                    else actions?.stageDisplayedPlay(target, frame, title) == true
                })
        }
    }
    val strip: (@Composable () -> Unit)? = if (root == null || observed.destination == null) null else ({
        PhoneCompanionStrip(presentation, { open(CompanionSheetKind.Destination) }, { openNow?.invoke() }, ::command)
    })
    val content: @Composable (PaddingValues) -> Unit = { padding ->
        PhoneNowPlaying(presentation, ::command, { open(CompanionSheetKind.Destination) },
            { open(CompanionSheetKind.Queue) }, { open(CompanionSheetKind.Transfer) },
            { open(CompanionSheetKind.Audio) }, { open(CompanionSheetKind.Subtitle) }, ::check,
            modifier = Modifier.padding(padding))
    }
    val sheets: @Composable () -> Unit = {
        when (renderedSheet?.kind) {
            CompanionSheetKind.Destination -> PhoneDestinationChooser(observed, now, gatewayState.refreshing,
                onChoose = { key -> if (destinationSheetCurrent() && actions?.chooseDestination(key) == true) sheet = null },
                onRefresh = { if (destinationSheetCurrent()) scope.launch { gateway?.refresh() } }, onDismiss = ::dismissSheet)
            CompanionSheetKind.Queue -> PhoneQueueSheet(presentation,
                { displayed -> if (sheetCurrent()) command(displayed) }, ::check, ::dismissSheet)
            CompanionSheetKind.Audio, CompanionSheetKind.Subtitle -> PhoneTrackChooser(presentation,
                renderedSheet.kind == CompanionSheetKind.Subtitle, { displayed -> if (sheetCurrent()) command(displayed) }, ::check, ::dismissSheet)
            CompanionSheetKind.Play -> PhonePlayChoiceSheet(play, observed.operation,
                actions?.placementAvailable(Placement.Now) == true, actions?.placementAvailable(Placement.Next) == true,
                onPlace = { choice, placement ->
                    val channel = choice.target is CompanionStartTarget.FiniteChannel || choice.target is CompanionStartTarget.PersonalChannel
                    if (sheetCurrent() && (!channel || placement == Placement.Now)) actions?.choosePlacement(choice, placement)
                },
                onCheckStatus = ::check, onDismiss = ::dismissSheet)
            CompanionSheetKind.Transfer -> PhoneTransferSheet(observed, transferDraft, transfer, preparing, problem, now,
                onDraftChange = { draft -> if (sheetCurrent()) actions?.setTransferDraft(draft) },
                onPrepare = { from, to -> if (sheetCurrent()) scope.launch { actions?.stageTransfer(from, to) } },
                onConfirm = { choice, replace -> if (sheetCurrent()) actions?.confirmTransfer(choice, replace) },
                onCheckStatus = ::check, onDismiss = ::dismissSheet,
                onNewTransfer = { result ->
                    // Completion may have followed the destination and retired this sheet's old choice fence.
                    if (current() && sheet == renderedSheet && actions?.beginNewTransfer(result) == true)
                        open(CompanionSheetKind.Transfer)
                },
                history = gatewayState.transferHistory, checkingHistory = checkingHistory, historyProblem = historyProblem,
                onCheckHistory = {
                    if (sheetCurrent() && !checkingHistory) scope.launch {
                        checkingHistory = true; historyProblem = null
                        try {
                            if (actions?.checkHistory() != true && sheetCurrent()) historyProblem = "Transfer history unavailable. Check again."
                        } finally { checkingHistory = false }
                    }
                })
            null -> Unit
        }
    }
    val canStagePlay: (CompanionStartTarget) -> Boolean = { target ->
        displayedDestination != null && current() && playbackDestinationCurrent() &&
            if (displayedWaitingReturn) gateway?.captureDisplayedQueueReturn(target, displayedDestination)?.let { original ->
                gateway.displayedPlayAvailability(target, displayedDestination, null, original).now
            } == true else actions?.canStageDisplayedPlay(target, displayedDestination) == true
    }
    return PhoneCompanionRootBinding(nowPlayingVisit != null, sheet != null, openNow, stagePlay,
        playbackDestination, playbackDestinationCurrent, displayedChannelPlay, {
        if (current() && nowPlayingVisit == renderedNowPlaying) nowPlayingVisit = null
    }, ::close, strip, content, sheets, canStagePlay)
}
