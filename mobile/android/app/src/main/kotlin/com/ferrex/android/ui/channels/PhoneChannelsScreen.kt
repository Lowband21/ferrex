package com.ferrex.android.ui.channels

import com.ferrex.android.ui.components.FerrexFeedback
import com.ferrex.android.ui.components.FeedbackKind
import com.ferrex.android.core.broadcast.BroadcastTransport
import com.ferrex.android.ui.broadcast.BroadcastScreen
import com.ferrex.android.ui.broadcast.BroadcastTab
import com.ferrex.android.ui.broadcast.PlayRecorded
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.activity.compose.BackHandler
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.lazy.grid.*
import androidx.compose.foundation.lazy.LazyListState
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.runtime.saveable.rememberSaveableStateHolder
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.ui.unit.dp
import coil.ImageLoader
import com.ferrex.android.core.appearance.pageGround
import com.ferrex.android.core.channels.*
import com.ferrex.android.core.image.ImageRequestKey
import com.ferrex.android.core.image.ImageResolution
import com.ferrex.android.core.library.*
import com.ferrex.android.ui.artwork.ChannelCover
import com.ferrex.android.ui.components.FerrexAsyncImage
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import kotlinx.coroutines.isActive
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.LifecycleEventObserver
import androidx.lifecycle.compose.LocalLifecycleOwner

/** Shell, authority, image readiness and retained playback dispatch remain Foundation-owned. */
@OptIn(ExperimentalLayoutApi::class)
@Composable
internal fun PhoneChannelsScreen(feature: ChannelFeatureAdapter, libraryState: LibraryRepositoryState?,
    imageResolutions: Map<ImageRequestKey, ImageResolution>, imageLoader: ImageLoader?,
    onPlay: (ChannelFeatureFence) -> Unit, onNextTurn: (ChannelFeatureFence) -> Unit,
    onImageDemand: (ChannelBinding, Set<ImageRequestKey>) -> Unit, onLibraryRequested: (String) -> Unit,
    modifier: Modifier = Modifier,
    displayedRemotePlay: (ChannelFeatureFence, ChannelBoardReadModel) -> ChannelDisplayedRemotePlay? = { _, _ -> null },
    onRetryRecovery: ((ChannelFeatureFence, ChannelPendingRecord, ChannelSourceAction?, () -> Boolean) -> Boolean)? = null,
    onBackFromBoard: ((ChannelFeatureFence) -> Boolean)? = null,
    onUpdated: ((UpdatedChannelLineup) -> Boolean)? = null,
    onPlayOption: ((ChannelFeatureFence, ChannelPlayChoice) -> Unit)? = null,
    broadcast: BroadcastTransport? = null,
    playRecording: PlayRecorded = { _, _, _ -> false },
    onDetails: (suspend (ChannelFeatureFence, ChannelItemPresentation) -> Boolean)? = null) {
    var observedModel by remember(feature) { mutableStateOf(feature.snapshot()) }
    val model = observedModel
    LaunchedEffect(feature) { feature.changes.collect { observedModel = feature.snapshot() } }
    val binding = model.fence?.binding
    var live by rememberSaveable(binding) { mutableStateOf<BroadcastTab?>(null) }
    ChannelDirectoryRefresh(feature, binding)
    val visibleArtwork = remember(binding) { mutableStateMapOf<ImageRequestKey, Int>() }
    val visibleImageKeys = visibleArtwork.keys.toSet()
    LaunchedEffect(binding, visibleImageKeys) { binding?.let { onImageDemand(it, visibleImageKeys) } }
    val form = model.authoring?.form
    val authorList = rememberChannelAuthoringListState(feature, model)
    OpenSavedChannel(feature, model)
    var notice by remember(binding, form?.key?.generation) { mutableStateOf<String?>(null) }
    val boardStates = rememberSaveableStateHolder()
    val directoryList = key(binding) { rememberLazyGridState() }
    val filters = remember(binding) { GuideFilters() }
    val detailsScope = rememberCoroutineScope()
    var detailJob by remember(model.fence) { mutableStateOf<kotlinx.coroutines.Job?>(null) }
    var openingDetails by remember(model.fence) { mutableStateOf(false) }
    val fence = model.fence
    val state = feature.controller.admittedState()
    var choosingFollow by remember(fence) { mutableStateOf(false) }
    val canFollow = state.capabilities?.personalSupported == true && state.capabilities.personal_channels?.follow == true
    var options by remember(feature, binding, state.capabilities) { mutableStateOf<StandardDesktopChannelsCapabilityV1?>(null) }
    LaunchedEffect(feature, binding, state.capabilities, fence?.scene?.surface) {
        if (binding != null && state.binding == binding && options == null)
            options = feature.controller.programmeOptions(binding)
    }
    val visit = remember(feature, binding) { Any() }
    var activeVisit by remember(feature, binding) { mutableStateOf<Any?>(visit) }
    DisposableEffect(visit) { onDispose { activeVisit = null } }
    val displayedRecovery = model.recovery
    val displayedSource = feature.controller.sourceRecovery()?.takeIf { it.record == displayedRecovery }
    fun recoveryCurrent(): Boolean = activeVisit === visit && feature.snapshot().let {
        it.fence == fence && it.recovery == displayedRecovery
    } && feature.controller.sourceRecovery()?.record == displayedSource?.record
    fun retryRecovery() {
        val originalFence = fence ?: return
        val original = displayedRecovery ?: return
        if (!recoveryCurrent()) return
        if (onRetryRecovery != null) onRetryRecovery(originalFence, original, displayedSource, ::recoveryCurrent)
        else if (original.source == null) feature.retryRecovery(originalFence)
    }
    val editable = state.recoveryRestored && state.pending == null && !state.sending && form?.saveOperationId == null
    val library = ChannelLibrary(feature, binding, libraryState)
    val libraries = library.libraries
    val visibleBoard = model.authoring == null && model.board is ChannelBoardReadModel.Personal && fence != null
    DisposableEffect(feature, binding, visibleBoard, fence?.scene?.channelId) {
        if (visibleBoard) feature.controller.setForecastVisible(true)
        onDispose { if (visibleBoard && feature.currentFence()?.binding == binding) feature.controller.setForecastVisible(false) }
    }
    DisposableEffect(feature, binding) {
        onDispose {
            binding?.let { onImageDemand(it, emptySet()) }
            // Composition disposal is not navigation: reflow, recreation and parent
            // slot changes must not hide a retained draft or replace its return scene.
        }
    }
    fun dispatch(action: (ChannelFeatureFence) -> Unit) {
        if (fence != null && activeVisit === visit && feature.snapshot().samePlaybackAs(model)) action(fence)
        else notice = "Playback changed. Check this channel again."
    }
    val visitingBoard = fence?.scene?.surface == ChannelSurface.TurnBoard
    fun back() {
        if (visitingBoard && onBackFromBoard?.invoke(fence) != true) feature.controller.showDirectory()
    }
    BackHandler(enabled = form == null && visitingBoard) { back() }
    PhoneChannelTheme {
        val artwork: PhoneChannelArtwork = { key, title, artModifier ->
            DisposableEffect(binding, key) {
                if (key != null) visibleArtwork[key] = (visibleArtwork[key] ?: 0) + 1
                onDispose { if (key != null) { val remaining = (visibleArtwork[key] ?: 1) - 1; if (remaining <= 0) visibleArtwork.remove(key) else visibleArtwork[key] = remaining } }
            }
            if (imageLoader != null && key != null) FerrexAsyncImage(imageResolutions[key], imageLoader, title,
                artModifier.clip(RoundedCornerShape(4.dp)), category = key.category)
            else ChannelCover(title.orEmpty(), artModifier)
        }
        ChannelStateNotice(model, state.sending, { fence?.let(feature::reload) }, ::retryRecovery) {
            feature.controller.discardAndReload()
        }
        notice?.let { FerrexFeedback("Channels", it, onDismiss = { notice = null }) }
        if (openingDetails) FerrexFeedback("Opening details…", kind = FeedbackKind.Progress)
        if (model.forecastFailure != null && model.authoring == null) {
            FerrexFeedback("Upcoming turns unavailable.", kind = FeedbackKind.WarningToast)
        }
        val recovery: @Composable () -> Unit = {
            if (state.status == ChannelFeatureStatus.Unsupported) Text("Channels aren’t available on this server.", color = ChannelPhoneColors.Muted)
        }
        Surface(modifier.fillMaxSize(), color = pageGround(), contentColor = MaterialTheme.colorScheme.onBackground) {
            val tab = live
            when {
                tab != null && broadcast != null && binding != null && model.authoring == null && !visitingBoard ->
                    BroadcastScreen(broadcast, binding, tab, television = false, play = playRecording, leave = { live = null })
                model.authoring != null -> AndroidChannelEditor(feature, model, library, authorList, artwork, onLibraryRequested, recovery)
                model.board != null -> boardStates.SaveableStateProvider("${binding.hashCode()}:${model.board!!.board.channelId}") {
                    PhoneChannelTurnBoard(model.board!!, rememberLazyListState(), ::back, {
                        val retained = feature.retainedForm()
                        if (retained != null && retained.editingChannelId != model.board.board.channelId)
                            notice = "Finish or discard the draft in Channels before editing another channel."
                        else fence?.let(feature::editSelected)
                    },
                        { dispatch(onPlay) }, { dispatch(onNextTurn) }, { if (model.board is ChannelBoardReadModel.Personal) feature.controller.refreshForecast() else fence?.let(feature::reload) }, artwork, recovery,
                        currentFence = fence, reads = feature.controller.programmeReads, options = options,
                        onPlayOption = onPlayOption?.let { start -> { choice -> dispatch { start(it, choice) } } },
                        onVisibilityChanged = { fence?.let(feature::reload) },
                        onUpdated = onUpdated?.let { start -> { choice ->
                            if (!start(choice)) notice = "Couldn’t start this order. Check the selected player and refresh the guide."
                        } },
                        sourceLabel = library::sourceLabel, seriesTitle = library::episodeSeriesTitle,
                        onRelease = state.mode?.takeIf { fence != null && feature.canRelease(fence, it) }?.let { mode ->
                            { if (fence == null || !feature.release(fence, mode)) notice = "The selection changed. Refresh to check its status." }
                        },
                        onApplyUpcoming = { base, ids -> fence?.let { feature.applyUpcoming(it, base.lineup.id, ids, base) } == true },
                        onDetails = if (onDetails == null || fence == null) null else ({ item ->
                            detailJob?.cancel()
                            notice = null
                            openingDetails = true
                            detailJob = detailsScope.launch {
                                val opened = onDetails(fence, item)
                                if (isActive && feature.currentFence() == fence) {
                                    openingDetails = false
                                    if (!opened) notice = "Programme details are unavailable. Refresh the guide and try again."
                                }
                            }
                        }),
                        displayedRemotePlay = fence?.let { displayedRemotePlay(it, model.board!!) },
                        onVisibleProgramme = { keys -> fence?.let { feature.showProgrammeViewport(it, keys) } })
                }
                visitingBoard -> Column(Modifier.fillMaxSize().padding(20.dp), verticalArrangement = Arrangement.spacedBy(14.dp)) {
                    TextButton(::back) { Text("‹ Channels") }
                    recovery()
                    if (state.status == ChannelFeatureStatus.Loading) {
                        ChannelHeading("Checking this channel…")
                        LinearProgressIndicator(Modifier.fillMaxWidth())
                    } else if (model.failure == null && model.recovery == null && state.status != ChannelFeatureStatus.Unsupported) {
                        Text("This channel is unavailable.")
                        ChannelButton("Reload", onClick = { fence?.let(feature::reload) })
                    }
                }
                choosingFollow && canFollow && fence != null -> FollowSeriesPicker(feature, fence, library, artwork,
                    active = { activeVisit === visit }, onBack = { choosingFollow = false })
                else -> {
                    val directory = model.directory
                    key(binding) {
                        val retained = feature.retainedForm()
                        PhoneChannelDirectory(directory, directoryList, state.capabilities?.collectionSupported == true, retained, editable,
                            onNewPersonal = {
                                val draft = newPersonalDraft(feature.controller.admittedState().capabilities)
                                if (fence == null || draft == null || !feature.beginNew(fence, draft))
                                    notice = "Check the available schedule options and try again."
                            }, onNewReruns = options.reruns(state.capabilities)?.let {
                                { if (fence == null || !feature.beginReruns(fence, options)) notice = "This starting point is no longer available." }
                            }, onNewFinite = { fence?.let { feature.beginNew(it, emptyFiniteManualDraft(libraries.singleOrNull()?.id.orEmpty(), FiniteChannelPolicy(state.capabilities?.max_entries ?: 50))) } },
                            onNewCollection = { fence?.let { feature.beginNew(it, emptyFiniteCollectionDraft("", FiniteChannelPolicy(state.capabilities?.max_entries ?: 50))) } },
                            onContinue = { if (retained != null) fence?.let { feature.resumeAuthoring(it, retained.key) } },
                            onDiscard = { retained?.let { feature.hideEditor(it.key, discard = true) } },
                            broadcast = if (broadcast != null && binding != null) ({ selected -> live = selected }) else null,
                            filters = filters, following = if (canFollow) ({ choosingFollow = true }) else null,
                            onArchive = { item ->
                                notice = if (fence?.let { feature.setArchived(it, item) } == true) null
                                    else "The channel changed. Check the latest guide before trying again."
                            },
                            onOpen = { id -> notice = null; fence?.let { feature.open(it, id) } }, recovery = recovery)
                    }
                }
            }
        }
    }
}

/** Entry and foreground own freshness; scene/data publications are not new visits. */
@Composable
private fun ChannelDirectoryRefresh(feature: ChannelFeatureAdapter, binding: ChannelBinding?) {
    val lifecycle = LocalLifecycleOwner.current.lifecycle
    val visit = remember(feature, lifecycle) { feature.directoryReadVisit() }
    DisposableEffect(visit, lifecycle) {
        val observer = LifecycleEventObserver { _, event ->
            when (event) {
                Lifecycle.Event.ON_RESUME -> visit.setForeground(true)
                Lifecycle.Event.ON_PAUSE, Lifecycle.Event.ON_STOP -> visit.setForeground(false)
                Lifecycle.Event.ON_DESTROY -> visit.close()
                else -> Unit
            }
        }
        lifecycle.addObserver(observer)
        visit.setForeground(lifecycle.currentState.isAtLeast(Lifecycle.State.RESUMED))
        onDispose { visit.close(); lifecycle.removeObserver(observer) }
    }
    // Late authority admission can arrive after ON_RESUME. Equal binding publications are coalesced.
    SideEffect { visit.bind(binding) }
}

/** Hiding a draft does not replace its scroll identity; discard/new form/authority does. */
@Composable
internal fun rememberChannelAuthoringListState(feature: ChannelFeatureAdapter, model: ChannelFeatureReadModel): LazyListState {
    val owner = model.authoring?.form?.key ?: feature.retainedForm()?.key
    return key(model.fence?.binding, owner?.generation) { rememberLazyListState() }
}
