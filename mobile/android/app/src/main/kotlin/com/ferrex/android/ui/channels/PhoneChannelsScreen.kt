package com.ferrex.android.ui.channels

import androidx.activity.compose.BackHandler
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.lazy.grid.*
import androidx.compose.foundation.lazy.LazyListState
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.runtime.saveable.rememberSaveableStateHolder
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.ui.unit.dp
import coil.ImageLoader
import com.ferrex.android.core.channels.*
import com.ferrex.android.core.collections.CollectionMediaId
import com.ferrex.android.core.image.ImageRequestKey
import com.ferrex.android.core.image.ImageResolution
import com.ferrex.android.core.library.*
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
    onDetails: (suspend (ChannelFeatureFence, ChannelItemPresentation) -> Boolean)? = null) {
    var observedModel by remember(feature) { mutableStateOf(feature.snapshot()) }
    val model = observedModel
    LaunchedEffect(feature) { feature.changes.collect { observedModel = feature.snapshot() } }
    val binding = model.fence?.binding
    ChannelDirectoryRefresh(feature, binding)
    val visibleArtwork = remember(binding) { mutableStateMapOf<ImageRequestKey, Int>() }
    val visibleImageKeys = visibleArtwork.keys.toSet()
    LaunchedEffect(binding, visibleImageKeys) { binding?.let { onImageDemand(it, visibleImageKeys) } }
    val form = model.authoring?.form
    var lastEditorGeneration by remember(binding) { mutableStateOf<Long?>(null) }
    SideEffect { form?.let { lastEditorGeneration = it.key.generation } }
    LaunchedEffect(feature, binding) {
        feature.savedEvents.collect { event ->
            val current = feature.currentFence()
            if (event.editorWasVisible && event.formGeneration == lastEditorGeneration && current?.binding == event.binding && event.binding == binding)
                feature.open(current, event.definition.id)
        }
    }
    val navigation = form?.navigation ?: ChannelAuthoringNavigation()
    val sourceEditor = navigation.sourceEditor
    val picker = navigation.picker
    val picked = navigation.pickedSource?.takeIf { it.key.binding == binding }
    val sourcePicker by feature.sourcePicker.collectAsState()
    val pickedCurrent = picked != null && sourcePicker.key == picked.key &&
        sourcePicker.page?.items?.find { it.key == picked.option.key } == picked.option
    val newSettings = navigation.newSettings
    val originalSettings = navigation.originalSettings
    val navigate: ((ChannelAuthoringNavigation) -> ChannelAuthoringNavigation) -> Unit = { change ->
        form?.let { feature.editNavigation(it.key, change) }
    }
    var notice by remember(binding, form?.key?.generation) { mutableStateOf<String?>(null) }
    val boardStates = rememberSaveableStateHolder()
    val directoryList = key(binding) { rememberLazyGridState() }
    val filters = remember(binding) { GuideFilters() }
    val detailsScope = rememberCoroutineScope()
    var detailJob by remember(model.fence) { mutableStateOf<kotlinx.coroutines.Job?>(null) }
    var openingDetails by remember(model.fence) { mutableStateOf(false) }
    val authorList = rememberChannelAuthoringListState(feature, model)
    val settingsList = key(binding, form?.key?.generation, sourceEditor, picked?.option?.key) {
        rememberLazyListState(navigation.settingsViewport.index, navigation.settingsViewport.offset)
    }
    // Query edits must not replace the LazyColumn/TextField owner while IME input is active.
    val pickerList = key(binding, form?.key?.generation) {
        rememberLazyListState(navigation.pickerViewport.index, navigation.pickerViewport.offset)
    }
    LaunchedEffect(feature, binding, form?.key?.generation, sourceEditor, picked, settingsList) {
        if (form == null || (sourceEditor == null && picked == null)) return@LaunchedEffect
        snapshotFlow { ChannelAuthoringViewport(settingsList.firstVisibleItemIndex, settingsList.firstVisibleItemScrollOffset) }.collect { viewport ->
            feature.editNavigation(form.key) {
                if (it.sourceEditor == sourceEditor && it.pickedSource == picked) it.copy(settingsViewport = viewport) else it
            }
        }
    }
    LaunchedEffect(feature, binding, form?.key?.generation, picker, navigation.pickerState, pickerList) {
        if (form == null || picker == null) return@LaunchedEffect
        snapshotFlow { ChannelAuthoringViewport(pickerList.firstVisibleItemIndex, pickerList.firstVisibleItemScrollOffset) }.collect { viewport ->
            feature.editNavigation(form.key) {
                if (it.picker == picker && it.pickerState == navigation.pickerState) it.copy(pickerViewport = viewport) else it
            }
        }
    }
    val fence = model.fence
    val state = feature.controller.admittedState()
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
    val scopedLibrary = libraryState?.takeIf { cache ->
        val s = cache.scope
        binding != null && s != null && s.canonicalServerUrl == binding.origin && s.userId == binding.route.identity.accountId &&
            s.authorizationKey == binding.route.grantKey && s.authorizationEpoch == binding.route.epoch
    }
    val libraries = scopedLibrary?.libraries.orEmpty().filter { it.id in binding?.route?.permittedLibraries.orEmpty() && it.kind != LibraryKind.Unknown }
    fun reference(media: CollectionMediaId): CachedMediaReference? {
        val cache = scopedLibrary ?: return null
        val movies = cache.movieLibraries.map { it.accessor } + listOfNotNull(cache.movieAccessor)
        val series = cache.seriesLibraries.map { it.accessor } + listOfNotNull(cache.seriesAccessor)
        val found = when (media.kind) {
            "movie" -> movies.firstNotNullOfOrNull { it.findMovie(media.id) }
            "series" -> series.firstNotNullOfOrNull { it.findSeries(media.id) }
            "episode" -> series.firstNotNullOfOrNull { it.findEpisode(media.id) }
            else -> null
        }
        return found?.takeIf { it.libraryId in binding?.route?.permittedLibraries.orEmpty() }
    }
    fun mediaLabel(media: CollectionMediaId): String? {
        val ref = reference(media) ?: return null
        if (ref !is CachedMediaReference.Episode) return ref.title
        val series = reference(CollectionMediaId("series", ref.seriesId))?.title
        return listOfNotNull(series, "S${ref.seasonNumber.toString().padStart(2, '0')} E${ref.episodeNumber.toString().padStart(2, '0')}", ref.title).joinToString(" · ")
    }
    fun sourceLabel(source: PersonalSource): String? = when (source) {
        is PersonalSource.Series -> reference(source.media_id)?.title
        is PersonalSource.Collection -> feature.sourcePicker.value.page?.takeIf { it.binding == binding }?.items?.find { it.reference == source }?.title
    }
    fun episodeSeriesTitle(media: CollectionMediaId): String? = (reference(media) as? CachedMediaReference.Episode)?.let { reference(CollectionMediaId("series", it.seriesId))?.title }
    val previewing = state.status == ChannelFeatureStatus.Loading && state.scene.surface == ChannelSurface.Authoring &&
        form != null && form.stagedFormRevision == form.key.revision && form.stagedScene == state.scene
    val configuring = picker != null || picked != null || sourceEditor != null || navigation.reviewing
    LaunchedEffect(form?.key, model.authoring?.canPreview, configuring) {
        val active = model.authoring ?: return@LaunchedEffect
        if (active.canPreview && !active.canSave && !configuring && !previewing) { delay(350); feature.previewCurrent(active.form.key) }
    }
    val expiry = when (val authoring = model.authoring) { is ChannelAuthoringReadModel.Personal -> authoring.preview?.expires_at; is ChannelAuthoringReadModel.Finite -> authoring.preview?.expires_at; null -> null }
    LaunchedEffect(expiry) { if (expiry != null) { delay((expiry - System.currentTimeMillis()).coerceAtLeast(1)); observedModel = feature.snapshot() } }
    LaunchedEffect(form?.key?.generation, picker, sourceEditor, picked, binding) {
        if (form != null && form.draft !is ChannelAuthoringDraft.Finite && picker == null && sourceEditor == null && picked == null && fence != null && state.capabilities?.collectionSupported == true)
            feature.loadSources(fence, ChannelSourceQuery(ChannelSourceCatalogKind.Collections, limit = 250))
    }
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
    fun back() {
        when {
            picked != null -> navigate { it.copy(pickedSource = null, newSettings = null, picker = "personal") }
            sourceEditor != null -> navigate { it.copy(sourceEditor = null, originalSettings = null) }
            picker != null -> navigate { it.copy(picker = null) }
            navigation.episodeEditor != null -> navigate { it.copy(episodeEditor = null) }
            navigation.reviewing -> navigate { it.copy(reviewing = false) }
            form != null -> feature.hideEditor(form.key)
            model.board != null -> if (fence == null || onBackFromBoard?.invoke(fence) != true) feature.controller.showDirectory()
        }
    }
    BackHandler(enabled = picked != null || sourceEditor != null || picker != null || form != null || model.board != null) { back() }
    PhoneChannelTheme {
        val artwork: PhoneChannelArtwork = { key, title, artModifier ->
            DisposableEffect(binding, key) {
                if (key != null) visibleArtwork[key] = (visibleArtwork[key] ?: 0) + 1
                onDispose { if (key != null) { val remaining = (visibleArtwork[key] ?: 1) - 1; if (remaining <= 0) visibleArtwork.remove(key) else visibleArtwork[key] = remaining } }
            }
            if (imageLoader != null && key != null) FerrexAsyncImage(imageResolutions[key], imageLoader, title,
                artModifier.clip(RoundedCornerShape(4.dp)), category = key.category)
            else Box(artModifier.background(ChannelPhoneColors.Raised, RoundedCornerShape(4.dp)), contentAlignment = Alignment.Center) {
                Text(title?.firstOrNull()?.uppercase() ?: "—", style = MaterialTheme.typography.headlineSmall, color = ChannelPhoneColors.Muted)
            }
        }
        val recovery: @Composable () -> Unit = {
            Column {
                ChannelStateNotice(model, state.sending, { fence?.let(feature::reload) }, ::retryRecovery, { feature.controller.discardAndReload() })
                if (state.status == ChannelFeatureStatus.Unsupported) Text("Channels aren’t available on this server.", color = ChannelPhoneColors.Muted)
                notice?.let { Text(it, color = MaterialTheme.colorScheme.error) }
                if (openingDetails) LinearProgressIndicator(Modifier.fillMaxWidth())
                if (picked != null && !pickedCurrent) Text("Source changed. Go back to select it again.", color = MaterialTheme.colorScheme.error)
                if (model.forecastFailure != null && model.authoring == null) Text("Upcoming turns unavailable.", color = ChannelPhoneColors.Muted)
            }
        }
        Surface(modifier.fillMaxSize(), color = ChannelPhoneColors.Canvas) {
            val authoring = model.authoring
            val personal = authoring as? ChannelAuthoringReadModel.Personal
            val row = personal?.sources?.find { it.source.source_id == sourceEditor }
            val pending = picked
            val settings = row?.source?.let { ChannelSourceSettings(it.collection_processing, it.progress_policy, it.independent_start, it.caught_up) } ?: newSettings
            when {
                personal != null && settings != null && (row != null || pending != null) -> {
                    val source = row?.source?.source ?: pending!!.option.reference
                    PhoneChannelSourceEditor(row?.title ?: pending?.option?.title ?: sourceLabel(source) ?: "Source",
                        if (source is PersonalSource.Collection) "Collection source" else "Series source", personal.choices, settings,
                        row?.startingPointState == ChannelStartingPointState.Retained, editable,
                        editable && (row != null || pickedCurrent) && (settings.progress == ProgressPolicy.Ordinary || settings.startingPoint != null ||
                            row?.startingPointState in setOf(ChannelStartingPointState.Retained, ChannelStartingPointState.Unresolved)), settingsList,
                        onChange = { changed -> if (row == null) navigate { it.copy(newSettings = changed) } else feature.edit(personal.form.key, ChannelFormEdit.SourceSettings(row.source.source_id, changed)) },
                        onBack = ::back, onCancel = {
                            if (row != null) originalSettings?.let { feature.edit(personal.form.key, ChannelFormEdit.SourceSettings(row.source.source_id, it)) }
                            back()
                        }, onRemove = row?.let { removed -> { feature.edit(personal.form.key, ChannelFormEdit.RemoveSource(removed.source.source_id)); navigate { it.copy(sourceEditor = null, originalSettings = null) } } },
                        saveLabel = if (row == null) "Add source" else "Done", onSave = {
                            if (row != null) back()
                            else if (pending != null && feature.addPickedSource(personal.form.key, pending.key, pending.option.key, settings)) {
                                navigate { it.copy(pickedSource = null, newSettings = null, picker = null) }
                            } else notice = "Source changed."
                        }, recovery = recovery)
                }
                authoring != null && picker != null && fence != null -> PhoneChannelPicker(feature, authoring, fence, libraries, picker, navigation.pickerState,
                    onPickerState = { change -> navigate { it.copy(pickerState = change(it.pickerState)) } },
                    list = pickerList, onBack = { navigate { it.copy(picker = null) } },
                    onSource = { selected ->
                        val settings = personal?.choices?.newSource(authoring.form.sourceDefaults)
                        if (settings != null) navigate { it.copy(pickedSource = selected, newSettings = settings, picker = null) }
                        else notice = "This server doesn’t offer compatible source settings."
                    }, onLibrary = onLibraryRequested, artwork = artwork, cache = scopedLibrary)
                authoring != null -> PhoneChannelAuthoring(authoring, editable, authorList, libraries, ::mediaLabel, ::episodeSeriesTitle, ::sourceLabel,
                    onEdit = { feature.edit(authoring.form.key, it) }, onPick = { navigate { it.copy(picker = when (authoring.form.draft) { is ChannelAuthoringDraft.Personal -> "personal"; is ChannelAuthoringDraft.Collection -> "collection"; else -> "manual" }) } },
                    onSource = { id ->
                        personal?.sources?.find { it.source.source_id == id }?.source?.let { selected ->
                            navigate { it.copy(sourceEditor = id, originalSettings = ChannelSourceSettings(selected.collection_processing, selected.progress_policy, selected.independent_start, selected.caught_up)) }
                        }
                    }, onBack = ::back, onCancel = { feature.hideEditor(authoring.form.key, discard = true) },
                    onSave = {
                        notice = if (feature.saveCurrent(authoring.form.key)) null else "Refresh the preview before saving."
                    }, onPreview = { notice = null; feature.previewCurrent(authoring.form.key) }, artwork = artwork, recovery = recovery,
                    maxEntries = state.capabilities?.max_entries ?: 50, maxSources = state.capabilities?.personal_channels?.max_sources ?: 50,
                    onReview = { reviewing -> navigate { it.copy(reviewing = reviewing) } }, previewing = previewing,
                    episodes = PhoneEpisodeActions(
                        navigate = { change -> navigate { it.copy(episodeEditor = change(it.episodeEditor)) } },
                        preview = { row, choice ->
                            val accepted = feature.chooseEpisodes(authoring.form.key, personal?.preview?.preview_id, row, choice)
                            notice = if (accepted) null else "Check the preview before choosing episodes again."
                        },
                    ))
                model.board != null -> boardStates.SaveableStateProvider("${binding.hashCode()}:${model.board!!.board.channelId}") {
                    PhoneChannelTurnBoard(model.board!!, rememberLazyListState(), ::back, {
                        val retained = feature.retainedForm()
                        if (retained != null && retained.editingChannelId != model.board.board.channelId)
                            notice = "Finish or discard the draft in Channels before editing another channel."
                        else fence?.let(feature::editSelected)
                    },
                        {
                            if (fence != null && feature.snapshot().let { it.fence == fence && it.board?.localPlay == model.board.localPlay }) onPlay(fence)
                            else notice = "Playback changed. Check this channel again."
                        }, { fence?.let(onNextTurn) }, { if (model.board is ChannelBoardReadModel.Personal) feature.controller.refreshForecast() else fence?.let(feature::reload) }, artwork, recovery,
                        currentFence = fence, reads = feature.controller.programmeReads, options = options,
                        sourceLabel = ::sourceLabel, seriesTitle = ::episodeSeriesTitle,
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
                            filters = filters, following = state.capabilities?.personal_channels?.follow == true,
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
