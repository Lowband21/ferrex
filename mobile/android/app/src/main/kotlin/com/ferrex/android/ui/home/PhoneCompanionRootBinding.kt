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
    val stagePlayFromEntry: (CompanionStartTarget, String?, () -> Boolean) -> Boolean = { _, _, _ -> false },
    val playFailureMessage: (CompanionStartTarget?, (() -> Boolean)?) -> String = { _, _ -> "Playback destination changed. Check devices before trying again." },
)
private enum class CompanionSheetKind { Destination, Queue, Audio, Subtitle, Play }
private data class CompanionSheetVisit(val kind: CompanionSheetKind, val id: String, val fence: CompanionReadFence,
    val operationId: String? = null)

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
    val emptySeparateStart = remember { mutableStateOf<PhoneSeparateStartChoice?>(null) }
    val separateStart by actions?.separateStartChoice?.collectAsState() ?: emptySeparateStart
    val emptyDraft = remember { mutableStateOf(PhoneTransferDraft()) }
    val transferDraft by actions?.transferDraft?.collectAsState() ?: emptyDraft
    val emptyPreparing = remember { mutableStateOf(false) }
    val preparing by actions?.transferPreparing?.collectAsState() ?: emptyPreparing
    val emptyProblem = remember { mutableStateOf<String?>(null) }
    val problem by actions?.transferProblem?.collectAsState() ?: emptyProblem
    val scope = rememberCoroutineScope()
    var now by remember(root) { mutableStateOf(root?.monotonicNow() ?: 0L) }
    LaunchedEffect(root) { if (root != null) while (isActive) { now = root.monotonicNow(); delay(1000) } }
    var nowPlayingVisit by remember(root, origin, observed.authority) { mutableStateOf<String?>(null) }
    val renderedNowPlaying = nowPlayingVisit
    var sheet by remember(root, origin, observed.authority) { mutableStateOf<CompanionSheetVisit?>(null) }
    val authority = observed.authority
    fun authorizationCurrent() = root != null && authority != null && root.companion.state.value.authority == authority &&
        root.companionClient.value?.isCurrent() == true
    fun current() = authorizationCurrent() && originCurrent()
    fun open(kind: CompanionSheetKind) {
        if (!current()) return
        val fence = gateway?.controller?.readFence() ?: return
        val operationId = if (kind == CompanionSheetKind.Play && actions?.playChoice?.value == null)
            gateway.controller.state.value.operation?.takeIf { it.operation.command is CompanionCommand.PlayItem }?.operation?.id else null
        sheet = CompanionSheetVisit(kind, UUID.randomUUID().toString(), fence, operationId)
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
    val playResult = observed.retainedPlayResult(renderedSheet?.operationId)
    val resultReceiverChanged = playResult != null && observed.selection?.target?.key?.let {
        it != playResult.operation.selection.target.key
    } == true
    LaunchedEffect(renderedSheet?.id, renderedSheet?.operationId, observed.selection?.target?.key, playResult?.status) {
        val retained = playResult ?: return@LaunchedEffect
        if (current() && renderedSheet?.kind == CompanionSheetKind.Play && resultReceiverChanged &&
            retained.status in pendingStatuses) actions?.checkStatus(retained.operation.id)
    }
    fun startSeparately(pending: CompanionPendingOperation?) {
        if (current() && pending != null && actions?.stageBlockedSeparateStart(pending) == true) open(CompanionSheetKind.Destination)
    }
    val readProblem = gatewayState.playbackReadProblem.takeIf { gatewayState.playbackReadFence == gateway?.controller?.readFence() }
    val presentation = PhoneCompanionPresentation.from(observed, now).let {
        // A pending request keeps its original Check status action. A separate failed
        // device read must not replace that operation's recovery identity.
        if (it.failure == null && readProblem != null) {
            if (it.operationStatus in pendingStatuses) it.copy(problem = readProblem.phoneMessage())
            else it.copy(problem = readProblem.phoneMessage(), failure = readProblem)
        } else it
    }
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
    val stagePlayFromEntry: (CompanionStartTarget, String?, () -> Boolean) -> Boolean = { target, title, entryCurrent ->
        val original = displayedDestination
        if (original == null || !authorizationCurrent() || !entryCurrent()) false else {
            val staged = if (gateway?.captureDisplayedQueuePlaybackResume(target, original) != null)
                actions?.stageDisplayedQueuePlaybackResume(target, original, title) == true
            else actions?.stageDisplayedPlay(target, original, title) == true
            // An unsettled original Play has its existing result/check-status sheet. Do
            // not turn a local admission failure into another operation or a fake blocker.
            val originalId = if (staged) null else gateway?.displayedPlayAvailability(target, original)?.blockingOperationId
            if (!staged && originCurrent() && originalId != null && gateway?.controller?.state?.value?.retainedPlayResult(originalId) != null) {
                sheet = CompanionSheetVisit(CompanionSheetKind.Play, UUID.randomUUID().toString(), original.readFence, originalId)
                true
            } else staged
        }
    }
    val stagePlay: ((CompanionStartTarget, String?) -> Boolean)? = displayedDestination?.let {
        { target, title -> stagePlayFromEntry(target, title, originCurrent) }
    }
    val playFailureMessage: (CompanionStartTarget?, (() -> Boolean)?) -> String = { target, entryCurrent ->
        val failure = when {
            !authorizationCurrent() -> companionProblem("binding_changed")
            !(entryCurrent ?: originCurrent)() -> companionProblem("playback_changed")
            target == null -> companionProblem("playback_not_supported")
            displayedDestination == null -> companionProblem("receiver_read_pending")
            else -> gateway?.displayedPlayAvailability(target, displayedDestination)?.problem
                ?: companionProblem("playback_changed")
        }
        com.ferrex.android.core.diagnostics.DiagnosticLog.info("CompanionStart",
            "entry rejected reason=${failure.reasonCode} displayed=${displayedDestination != null} origin=${originCurrent()}")
        failure.phoneMessage()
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
            { open(CompanionSheetKind.Queue) },
            { open(CompanionSheetKind.Audio) }, { open(CompanionSheetKind.Subtitle) }, ::check,
            modifier = Modifier.padding(padding), onStartSeparately = { startSeparately(observed.operation) })
    }
    val sheets: @Composable () -> Unit = {
        when (renderedSheet?.kind) {
            CompanionSheetKind.Destination -> PhoneDestinationChooser(observed, now, gatewayState.refreshing,
                onChoose = { key -> if (destinationSheetCurrent()) scope.launch {
                    actions?.choosePlaybackDevice(key)
                    if (destinationSheetCurrent() && actions?.transferChoice?.value == null && !preparing &&
                        gateway?.controller?.state?.value?.destination?.key == key) sheet = null
                } },
                onViewControls = { key -> if (destinationSheetCurrent() && actions?.chooseDestination(key) == true) sheet = null },
                choice = transfer, preparing = preparing, problem = problem ?: presentation.problem,
                separateStart = separateStart, onSeparateStart = { choice -> if (destinationSheetCurrent()) scope.launch { if (actions?.confirmSeparateStart(choice) == true && choice.blockedPlay != null) open(CompanionSheetKind.Play) } },
                onCancelChoice = { if (destinationSheetCurrent()) actions?.closeChoices() },
                onConfirmReplace = { choice -> if (destinationSheetCurrent()) actions?.confirmTransfer(choice, true) },
                onCheckStatus = ::check,
                onRefresh = { if (destinationSheetCurrent()) scope.launch { gateway?.refresh() } }, onDismiss = ::dismissSheet)
            CompanionSheetKind.Queue -> PhoneQueueSheet(presentation,
                { displayed -> if (sheetCurrent()) command(displayed) }, ::check, ::dismissSheet, { open(CompanionSheetKind.Destination) })
            CompanionSheetKind.Audio, CompanionSheetKind.Subtitle -> PhoneTrackChooser(presentation,
                renderedSheet.kind == CompanionSheetKind.Subtitle, { displayed -> if (sheetCurrent()) command(displayed) }, ::check, ::dismissSheet, { open(CompanionSheetKind.Destination) })
            CompanionSheetKind.Play -> PhonePlayChoiceSheet(play, playResult,
                actions?.placementAvailable(Placement.Now) == true, actions?.placementAvailable(Placement.Next) == true,
                onPlace = { choice, placement ->
                    val channel = choice.target is CompanionStartTarget.FiniteChannel || choice.target is CompanionStartTarget.PersonalChannel
                    if (sheetCurrent() && (!channel || placement == Placement.Now)) {
                        val sent = actions?.choosePlacement(choice, placement)
                        if (sent != null && !sent.isCompletedExceptionally && sheet == renderedSheet) {
                            val issued = gateway?.controller?.state?.value?.operation?.operation
                            if (issued?.command is CompanionCommand.PlayItem && issued.command.target == choice.target)
                                sheet = renderedSheet.copy(operationId = issued.id)
                        }
                    }
                },
                onCheckStatus = ::check, onDismiss = ::dismissSheet, onChooseDevice = { open(CompanionSheetKind.Destination) },
                onStartSeparately = ::startSeparately, receiverChanged = resultReceiverChanged)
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
    }, ::close, strip, content, sheets, canStagePlay, stagePlayFromEntry, playFailureMessage)
}
