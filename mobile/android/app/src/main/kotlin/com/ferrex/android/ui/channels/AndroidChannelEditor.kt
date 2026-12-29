package com.ferrex.android.ui.channels

import com.ferrex.android.ui.components.FeedbackKind
import com.ferrex.android.ui.components.FerrexFeedback
import androidx.activity.compose.BackHandler
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.LazyListState
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.material3.*
import androidx.compose.runtime.*
import com.ferrex.android.core.channels.*
import com.ferrex.android.core.collections.CollectionMediaId
import com.ferrex.android.core.library.*
import kotlinx.coroutines.delay

/** Shared by the touch and remote layouts. A missing reference never borrows
 * a name or poster from another account, library or grant. */
internal class ChannelLibrary(
    private val feature: ChannelFeatureAdapter, private val binding: ChannelBinding?, libraryState: LibraryRepositoryState?,
) {
    val scopedLibrary = libraryState?.takeIf { cache ->
        val s = cache.scope
        binding != null && s != null && s.canonicalServerUrl == binding.origin && s.userId == binding.route.identity.accountId &&
            s.authorizationKey == binding.route.grantKey && s.authorizationEpoch == binding.route.epoch
    }
    val libraries = scopedLibrary?.libraries.orEmpty().filter { it.id in binding?.route?.permittedLibraries.orEmpty() && it.kind != LibraryKind.Unknown }
    private fun reference(media: CollectionMediaId): CachedMediaReference? {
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
    fun mediaLibrary(media: CollectionMediaId): String? = reference(media)?.libraryId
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
}

/** Keep the Save observer attached to the guide even as the editor itself
 * disappears. Only a live visit to the same form may open the result. */
@Composable
internal fun OpenSavedChannel(feature: ChannelFeatureAdapter, model: ChannelFeatureReadModel, active: () -> Boolean = { true }) {
    val binding = model.fence?.binding
    val admitted by rememberUpdatedState(active)
    val form = model.authoring?.form
    var lastEditorGeneration by remember(binding) { mutableStateOf<Long?>(null) }
    SideEffect { form?.let { lastEditorGeneration = it.key.generation } }
    LaunchedEffect(feature, binding) {
        feature.savedEvents.collect { event ->
            val current = feature.currentFence()
            if (admitted() && event.editorWasVisible && event.formGeneration == lastEditorGeneration && current?.binding == event.binding && event.binding == binding)
                feature.open(current, event.definition.id)
        }
    }
}

@Composable
internal fun AndroidChannelEditor(
    feature: ChannelFeatureAdapter, model: ChannelFeatureReadModel, library: ChannelLibrary,
    authorList: LazyListState, artwork: PhoneChannelArtwork, onLibraryRequested: (String) -> Unit,
    status: @Composable () -> Unit, active: () -> Boolean = { true },
) {
    val fence = model.fence ?: return
    val binding = fence.binding
    val state = feature.controller.admittedState()
    val current = model.authoring ?: return
    val form = current.form
    if (state.binding != binding || state.scene != fence.scene || form.key.binding != binding) return
    val libraries = library.libraries
    val scopedLibrary = library.scopedLibrary
    val navigation = form.navigation
    val sourceEditor = navigation.sourceEditor
    val picker = navigation.picker
    val picked = navigation.pickedSource?.takeIf { it.key.binding == binding }
    val sourcePicker by feature.sourcePicker.collectAsState()
    val pickedCurrent = picked != null && sourcePicker.key == picked.key &&
        sourcePicker.page?.items?.find { it.key == picked.option.key } == picked.option
    val newSettings = navigation.newSettings
    val originalSettings = navigation.originalSettings
    val navigate: ((ChannelAuthoringNavigation) -> ChannelAuthoringNavigation) -> Unit = { change ->
        feature.editNavigation(form.key, change)
    }
    var notice by remember(binding, form.key.generation) { mutableStateOf<String?>(null) }
    val settingsList = key(binding, form.key.generation, sourceEditor, picked?.option?.key) {
        rememberLazyListState(navigation.settingsViewport.index, navigation.settingsViewport.offset)
    }
    // Query edits must not replace the LazyColumn/TextField owner while IME input is active.
    val pickerList = key(binding, form.key.generation) {
        rememberLazyListState(navigation.pickerViewport.index, navigation.pickerViewport.offset)
    }
    LaunchedEffect(feature, binding, form.key.generation, sourceEditor, picked, settingsList) {
        if (sourceEditor == null && picked == null) return@LaunchedEffect
        snapshotFlow { ChannelAuthoringViewport(settingsList.firstVisibleItemIndex, settingsList.firstVisibleItemScrollOffset) }.collect { viewport ->
            feature.editNavigation(form.key) {
                if (it.sourceEditor == sourceEditor && it.pickedSource == picked) it.copy(settingsViewport = viewport) else it
            }
        }
    }
    LaunchedEffect(feature, binding, form.key.generation, picker, navigation.pickerState, pickerList) {
        if (picker == null) return@LaunchedEffect
        snapshotFlow { ChannelAuthoringViewport(pickerList.firstVisibleItemIndex, pickerList.firstVisibleItemScrollOffset) }.collect { viewport ->
            feature.editNavigation(form.key) {
                if (it.picker == picker && it.pickerState == navigation.pickerState) it.copy(pickerViewport = viewport) else it
            }
        }
    }
    val editable = active() && state.recoveryRestored && state.pending == null && !state.sending && form.saveOperationId == null
    val previewing = state.status == ChannelFeatureStatus.Loading && state.scene.surface == ChannelSurface.Authoring &&
        form.stagedFormRevision == form.key.revision && form.stagedScene == state.scene
    val configuring = picker != null || picked != null || sourceEditor != null || navigation.reviewing
    LaunchedEffect(form.key, current.canPreview, configuring) {
        val active = current
        if (active.canPreview && !active.canSave && !configuring && !previewing) { delay(350); feature.previewCurrent(active.form.key) }
    }
    val expiry = when (current) {
        is ChannelAuthoringReadModel.Personal -> current.preview?.expires_at
        is ChannelAuthoringReadModel.Finite -> current.preview?.expiresAtMillis
    }
    var expired by remember(expiry) { mutableStateOf(false) }
    LaunchedEffect(expiry) {
        if (expiry != null) {
            delay((expiry - System.currentTimeMillis()).coerceAtLeast(1))
            expired = true
        }
    }
    val authoring = if (!expired && active()) current else when (current) {
        is ChannelAuthoringReadModel.Personal -> current.copy(canSave = false)
        is ChannelAuthoringReadModel.Finite -> current.copy(canSave = false)
    }
    LaunchedEffect(form.key.generation, picker, sourceEditor, picked, binding) {
        if (form.draft !is ChannelAuthoringDraft.Finite && picker == null && sourceEditor == null && picked == null && state.capabilities?.collectionSupported == true)
            feature.loadSources(fence, ChannelSourceQuery(ChannelSourceCatalogKind.Collections, limit = 250))
    }
    fun back() {
        when {
            picked != null -> navigate { it.copy(pickedSource = null, newSettings = null, picker = "personal") }
            sourceEditor != null -> navigate { it.copy(sourceEditor = null, originalSettings = null) }
            picker != null -> navigate { it.copy(picker = null) }
            navigation.episodeEditor != null -> navigate { it.copy(episodeEditor = null) }
            navigation.reviewing -> navigate { it.copy(reviewing = false) }
            else -> feature.hideEditor(form.key)
        }
    }
    BackHandler(enabled = active()) { back() }
    notice?.let { FerrexFeedback("Channel settings", it, onDismiss = { notice = null }) }
    if (picked != null && !pickedCurrent) FerrexFeedback("Source changed", "Go back to select it again.", FeedbackKind.WarningToast)
    val recovery = status
    val personal = authoring as? ChannelAuthoringReadModel.Personal
    val row = personal?.sources?.find { it.source.source_id == sourceEditor }
    val pending = picked
    val settings = row?.source?.let { ChannelSourceSettings(it.collection_processing, it.progress_policy, it.independent_start, it.caught_up) } ?: newSettings
    when {
        personal != null && settings != null && (row != null || pending != null) -> {
            val source = row?.source?.source ?: pending!!.option.reference
            PhoneChannelSourceEditor(row?.title ?: pending?.option?.title ?: library.sourceLabel(source) ?: "Source",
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
        picker != null -> PhoneChannelPicker(feature, authoring, fence, libraries, picker, navigation.pickerState,
            onPickerState = { change -> navigate { it.copy(pickerState = change(it.pickerState)) } },
            list = pickerList, onBack = { navigate { it.copy(picker = null) } },
            onSource = { selected ->
                val settings = personal?.choices?.newSource(authoring.form.sourceDefaults)
                if (settings != null) navigate { it.copy(pickedSource = selected, newSettings = settings, picker = null) }
                else notice = "This server doesn’t offer compatible source settings."
            }, onLibrary = onLibraryRequested, artwork = artwork, cache = scopedLibrary)
        else -> PhoneChannelAuthoring(authoring, editable, authorList, libraries, library::mediaLabel, library::episodeSeriesTitle, library::sourceLabel,
            onEdit = { feature.edit(authoring.form.key, it) }, onPick = { navigate { it.copy(picker = when (authoring.form.draft) { is ChannelAuthoringDraft.Personal -> "personal"; is ChannelAuthoringDraft.Collection -> "collection"; else -> "manual" }) } },
            onSource = { id ->
                personal?.sources?.find { it.source.source_id == id }?.source?.let { selected ->
                    navigate { it.copy(sourceEditor = id, originalSettings = ChannelSourceSettings(selected.collection_processing, selected.progress_policy, selected.independent_start, selected.caught_up)) }
                }
            }, onBack = ::back, onCancel = { feature.hideEditor(authoring.form.key, discard = true) },
            onSave = {
                notice = if (active() && feature.saveCurrent(authoring.form.key)) null else "Refresh the preview before saving."
            }, onPreview = { notice = null; feature.previewCurrent(authoring.form.key) }, artwork = artwork, recovery = recovery,
            maxEntries = state.capabilities?.max_entries ?: 50, maxSources = state.capabilities?.personal_channels?.max_sources ?: 50,
            onReview = { reviewing -> navigate { it.copy(reviewing = reviewing) } }, previewing = previewing,
            libraryOf = library::mediaLibrary,
            episodes = PhoneEpisodeActions(
                navigate = { change -> navigate { it.copy(episodeEditor = change(it.episodeEditor)) } },
                preview = { row, choice ->
                    val accepted = feature.chooseEpisodes(authoring.form.key, personal?.preview?.preview_id, row, choice)
                    notice = if (accepted) null else "Check the preview before choosing episodes again."
                },
            ))
    }
}
