package com.ferrex.android.core.channels

import com.ferrex.android.core.api.ApiResult
import kotlinx.coroutines.*
import kotlinx.coroutines.flow.*
import kotlinx.serialization.decodeFromString

internal interface ChannelRuntimeFeaturePort {
    val changes: Flow<*>
    fun readState(): ChannelRuntimeReadState
    /** Foundation verifies the expected actual service context, then calls binding.skipCurrent(). */
    suspend fun nextTurn(expected: ChannelPlaybackContext): ApiResult<Unit>
    /** Runtime captures/quiesces the actual old player and submits one typed Switch to this controller. */
    suspend fun switchChannel(expected: ChannelPlaybackContext, target: ChannelSwitchTarget): ApiResult<Unit>
    /** Calls binding.retryRefusedLaunch(expected) from the real launchRejected diagnostic. */
    fun retryRefusedLaunch(expected: ChannelPlaybackContext): Boolean
}
internal sealed interface ChannelSwitchTarget {
    data class Finite(val channelId: String) : ChannelSwitchTarget
    data class Personal(val channelId: String) : ChannelSwitchTarget
}
internal data class ChannelPickerKey(val binding: ChannelBinding, val generation: Long)
internal data class ChannelSourcePickerState(val key: ChannelPickerKey? = null, val loading: Boolean = false,
    val page: ChannelSourcePage? = null, val failure: ChannelFailure? = null)
internal data class ChannelSavedEvent(val binding: ChannelBinding, val formGeneration: Long, val operationId: String,
    val definition: ChannelDocument, val editorWasVisible: Boolean)

/** Neutral phone feature adapter, also supplying typed shared reads to TV.
 * Inject runtimeBinding.controller; never instantiate another ChannelController here.
 * Foundation retains this view state on its native main scope and fans out the real ACK callback.
 */
internal class ChannelFeatureAdapter(
    val controller: ChannelController,
    private val sources: ChannelSourceReader,
    private val runtime: ChannelRuntimeFeaturePort,
    private val identityResolver: ChannelMediaIdentityResolver,
    private val scope: CoroutineScope,
    private val now: () -> Long = System::currentTimeMillis,
) {
    private val lock = Any()
    private val form = MutableStateFlow<ChannelAuthoringForm?>(null)
    private val visibleProgramme = MutableStateFlow<ChannelProgrammeViewport?>(null)
    val programmeViewport: StateFlow<ChannelProgrammeViewport?> = visibleProgramme.asStateFlow()
    fun showProgrammeViewport(fence: ChannelFeatureFence, visibleKeys: Set<String>) = synchronized(lock) {
        val state = controller.admittedState()
        if (visibleKeys.isEmpty()) {
            if (visibleProgramme.value?.fence == fence) visibleProgramme.value = null
        } else if (state.binding == fence.binding && state.scene == fence.scene &&
            state.scene.surface == ChannelSurface.TurnBoard && form.value?.visible != true) {
            visibleProgramme.value = ChannelProgrammeViewport(fence, visibleKeys.toSet())
        }
    }

    private val picker = MutableStateFlow(ChannelSourcePickerState())
    val sourcePicker: StateFlow<ChannelSourcePickerState> = picker.asStateFlow()
    private val manualPicker = MutableStateFlow(ChannelManualPickerState())
    val manualMediaPicker: StateFlow<ChannelManualPickerState> = manualPicker.asStateFlow()
    private val saved = MutableSharedFlow<ChannelSavedEvent>(extraBufferCapacity = 4)
    val savedEvents: SharedFlow<ChannelSavedEvent> = saved.asSharedFlow()
    val changes: Flow<Unit> = merge(controller.state.map { Unit }, controller.followingChanges, controller.homeChanges, form.map { Unit }, picker.map { Unit }, manualPicker.map { Unit }, runtime.changes.map { Unit })
    fun loadHomeSummaries(binding: ChannelBinding, channelIds: List<String>, refresh: Boolean = false): Boolean = controller.loadHomeSummaries(binding, channelIds, refresh)
    fun hideHomeSummaries(expected: ChannelHomeReadKey): Boolean = controller.hideHomeSummaries(expected)
    fun homeSummaryRead(): ChannelHomeReadState = controller.admittedHomeSummaries()
    fun homeSummarySnapshot(): ChannelHomePresentation = channelHomePresentation(homeSummaryRead(), identityResolver)
    fun homeSummaryFrame(): Pair<ChannelHomeReadState, ChannelHomePresentation> {
        val read = homeSummaryRead()
        return read to channelHomePresentation(read, identityResolver)
    }
    fun loadFollowing(binding: ChannelBinding, refresh: Boolean = false): Boolean = controller.loadFollowing(binding, refresh)
    fun followControl(target: ChannelFollowTarget): ChannelFollowReadModel = controller.followControl(target)
    fun follow(expected: ChannelFollowingReadKey, target: ChannelFollowTarget,
        onSubmitted: (ChannelFollowOperationKey) -> Unit = {}): Boolean {
        val key = controller.submitFollow(expected, target) ?: return false
        onSubmitted(key)
        return true
    }
    /** Follow and Open have different effects. Never turn an old Open into
     * a write when membership changes or the picker has moved on. */
    fun chooseFollowing(fence: ChannelFeatureFence, picked: ChannelAuthoringSourceSelection,
        read: ChannelFollowingReadKey, existing: String?): Boolean = synchronized(lock) {
        if (!accepts(fence) || fence.scene.surface != ChannelSurface.Directory || retainedForm() != null) return false
        val page = picker.value.takeIf { it.key == picked.key }?.page ?: return false
        val series = picked.option
        val target = series.followTarget ?: return false
        if (page.binding != fence.binding || page.query.kind != ChannelSourceCatalogKind.Series ||
            series.libraryId == null || series.libraryId != page.query.libraryId || series.libraryId !in fence.binding.route.permittedLibraries ||
            page.items.singleOrNull { it.key == series.key } != series) return false
        val live = controller.admittedFollowing()
        if (live.key != read || read.binding != fence.binding || !live.fresh || live.loading || live.failure != null) return false
        val match = live.members.firstOrNull { it.canonical_series_key == target.canonicalSeriesKey }
        if (existing != match?.channel_id) return false
        if (existing != null) open(fence, existing) else follow(read, target)
    }

    fun retryFollow(expected: ChannelFollowOperationKey): Boolean = controller.retryFollow(expected)
    private var formGeneration = 0L
    private var pickerGeneration = 0L
    private var sourceJob: Job? = null
    private var manualJob: Job? = null
    private val names = linkedMapOf<String, ChannelSourceOption>()
    private data class SaveCapture(val binding: ChannelBinding, val generation: Long, val revision: Long,
        val previewId: String, val kind: ChannelMutationKind, val channelId: String?, val definitionRevision: Long?, var operationId: String? = null)
    private var saveCapture: SaveCapture? = null
    init {
        scope.launch {
            controller.state.collect {
                synchronized(lock) {
                    val state = controller.admittedState(); val active = form.value
                    if (active != null && active.key.binding != state.binding) form.value = null
                    if (saveCapture?.binding != state.binding) saveCapture = null
                    if (picker.value.key?.binding != state.binding) { sourceJob?.cancel(); picker.value = ChannelSourcePickerState(); names.clear() }
                    if (manualPicker.value.key?.let { it.binding != state.binding || it.formGeneration != active?.key?.generation } == true) resetManualPicker()
                    val capture = saveCapture; val failure = state.failure
                    if (capture != null && capture.operationId != null && state.pending == null && failure != null && failure.operationId == capture.operationId &&
                        failure.delivery in setOf(ChannelDelivery.Rejected, ChannelDelivery.NotDispatched)) {
                        saveCapture = null; form.value = form.value?.copy(saveOperationId = null)
                    }
                }
            }
        }
    }
    /** Admission checks must not project the programme or resolve artwork on the input thread. */
    fun currentFence(): ChannelFeatureFence? = controller.admittedState().let { state ->
        state.binding?.let { ChannelFeatureFence(it, state.scene) }
    }
    fun snapshot(): ChannelFeatureReadModel = synchronized(lock) {
        val state = controller.admittedState()
        val options = names.values.takeIf { picker.value.key?.binding == state.binding }.orEmpty()
        channelFeatureReadModel(state, form.value, options.toList(), runtime.readState(), identityResolver, now(),
            if (state.scene.surface == ChannelSurface.Directory) controller.guideSessions(state) else emptyMap())
    }
    /** A hidden local draft is available for explicit continuation, never automatic Save/replay. */
    fun retainedForm(): ChannelAuthoringForm? = synchronized(lock) {
        form.value?.takeIf { !it.visible && it.key.binding == controller.admittedState().binding }
    }
    fun resumeAuthoring(fence: ChannelFeatureFence, expected: ChannelFormKey): Boolean = synchronized(lock) {
        val active = form.value ?: return false; val state = controller.admittedState()
        if (!accepts(fence) || active.key != expected || active.visible || state.binding != expected.binding ||
            !state.recoveryRestored || state.pending != null || state.sending || saveCapture != null) return false
        active.editingChannelId?.let { id ->
            if (state.definitions.none { it.id == id }) return false
            if (state.selected?.id != id) controller.open(id)
        }
        form.value = active.copy(visible = true, stagedScene = null, stagedDraftRevision = null, stagedFormRevision = null); true
    }
    private fun resetManualPicker() { manualJob?.cancel(); manualPicker.value = ChannelManualPickerState() }
    private fun accepts(fence: ChannelFeatureFence) = controller.admittedState().let { it.binding == fence.binding && it.scene == fence.scene }
    fun open(fence: ChannelFeatureFence, id: String): Boolean = synchronized(lock) {
        if (!accepts(fence)) return false
        form.value = form.value?.copy(visible = false); controller.open(id); true
    }
    /** Release a restored local selection at its saved cursor. A live engine must exit through its player. */
    fun canRelease(fence: ChannelFeatureFence, mode: ChannelMode): Boolean = synchronized(lock) {
        val state = controller.admittedState()
        val runtimeState = runtime.readState()
        accepts(fence) && state.mode == mode && mode.device_id == fence.binding.deviceId &&
            state.scene.surface == ChannelSurface.TurnBoard && state.selected?.id == mode.active_channel_id &&
            state.session?.channelId == mode.active_channel_id && state.status == ChannelFeatureStatus.Ready &&
            form.value?.visible != true && runtimeState.ownedContext == null && runtimeState.localDestinationSelected
    }

    fun release(fence: ChannelFeatureFence, mode: ChannelMode): Boolean = synchronized(lock) {
        if (!canRelease(fence, mode)) return false
        controller.releaseSelection(fence, mode)
    }

    fun setArchived(fence: ChannelFeatureFence, item: ChannelDirectoryItem): Boolean = synchronized(lock) {
        if (item.access?.is_owner == false) return false
        if (!accepts(fence) || form.value?.visible == true || saveCapture != null ||
            form.value?.editingChannelId == item.id) return false
        controller.archiveFromDirectory(fence, item)
    }
    fun beginNew(fence: ChannelFeatureFence, draft: ChannelAuthoringDraft): Boolean = synchronized(lock) {
        val state = controller.admittedState()
        if (!accepts(fence) || !state.recoveryRestored || state.pending != null || state.sending || saveCapture != null) return false
        // Incomplete/invalid inputs stay editable locally; they cannot enter preview/save admission.
        formGeneration++; resetManualPicker(); form.value = ChannelAuthoringForm(ChannelFormKey(fence.binding, formGeneration, 0), null, draft); true
    }
    fun beginReruns(fence: ChannelFeatureFence, options: StandardDesktopChannelsCapabilityV1?): Boolean = synchronized(lock) {
        val state = controller.admittedState()
        if (state.scene.surface != ChannelSurface.Directory || !accepts(fence) || form.value != null) return false
        val preset = options.reruns(state.capabilities) ?: return false
        val draft = newPersonalDraft(state.capabilities, preset) ?: return false
        if (!beginNew(fence, draft)) return false
        form.value = form.value?.copy(sourceDefaults = preset.source_defaults)
        true
    }
    fun editSelected(fence: ChannelFeatureFence): Boolean = synchronized(lock) {
        val state = controller.admittedState(); val selected = state.selected ?: return false
        if (selected.access?.is_owner == false || !accepts(fence) || !state.recoveryRestored || state.pending != null || state.sending || saveCapture != null) return false
        val existing = form.value
        if (existing?.key?.binding == fence.binding && existing.editingChannelId == selected.id) {
            form.value = existing.copy(visible = true, stagedScene = null, stagedDraftRevision = null, stagedFormRevision = null); return true
        }
        formGeneration++; resetManualPicker(); form.value = ChannelAuthoringForm(ChannelFormKey(fence.binding, formGeneration, 0), selected.id, channelDraftForDefinition(selected), expectedDefinitionRevision = selected.revision); true
    }
    /** Apply native edits to the latest revision of the same form; do not drop rapid text edits. */
    fun edit(expected: ChannelFormKey, edit: ChannelFormEdit): Boolean = synchronized(lock) {
        val active = form.value ?: return false; val state = controller.admittedState()
        if (active.key.binding != expected.binding || active.key.generation != expected.generation || state.binding != expected.binding ||
            !active.visible || state.pending != null || state.sending || saveCapture != null) return false
        val changed = applyChannelAuthoringFormEdit(active, edit) ?: return false
        if (edit == ChannelFormEdit.ReplaceSource || edit == ChannelFormEdit.RestoreSource) {
            // Invalidate old picker answers and any delayed confirmation from the other source.
            if (active.key != expected) return false
            formGeneration++
            resetManualPicker()
            form.value = changed.copy(key = ChannelFormKey(expected.binding, formGeneration, 0))
            return true
        }
        form.value = changed.copy(key = active.key.copy(revision = Math.addExact(active.key.revision, 1)), stagedFormRevision = null); true
    }
    /** Reflow/recreation may replace the Compose screen, never this form's nested destination.
     * This changes local view state only; command/preview and draft revision stay untouched.
     */
    fun editNavigation(expected: ChannelFormKey, change: (ChannelAuthoringNavigation) -> ChannelAuthoringNavigation): Boolean = synchronized(lock) {
        val active = form.value ?: return false
        if (!active.visible || active.key.binding != expected.binding || active.key.generation != expected.generation ||
            controller.admittedState().binding != expected.binding) return false
        var next = change(active.navigation)
        if (next.sourceEditor != active.navigation.sourceEditor || next.pickedSource != active.navigation.pickedSource)
            next = next.copy(settingsViewport = ChannelAuthoringViewport())
        if (!next.reviewing) next = next.copy(episodeEditor = null)
        if (next.reviewing && (next.picker != null || next.sourceEditor != null || next.pickedSource != null)) return false
        if (next.picker != null && next.picker !in setOf("personal", "collection", "manual")) return false
        if (next.sourceEditor != null && (active.draft as? ChannelAuthoringDraft.Personal)?.request?.draft?.sources
                ?.none { it.source_id == next.sourceEditor } != false) return false
        val selected = next.pickedSource
        if (selected != null && selected != active.navigation.pickedSource &&
            (selected.key != picker.value.key || selected.key.binding != expected.binding ||
                picker.value.page?.items?.find { it.key == selected.option.key } != selected.option)) return false
        form.value = active.copy(navigation = next)
        true
    }
    fun hideEditor(expected: ChannelFormKey, discard: Boolean = false): Boolean = synchronized(lock) {
        val active = form.value ?: return false
        if (active.key.binding != expected.binding || active.key.generation != expected.generation || controller.admittedState().binding != expected.binding) return false
        form.value = if (discard) null else active.copy(visible = false)
        if (active.editingChannelId == null) controller.showDirectory() else controller.open(active.editingChannelId)
        true
    }
    /** Attach an edit only to the exact series revision displayed in the
     * current review. A stale picker cannot change another draft. */
    fun chooseEpisodes(expected: ChannelFormKey, previewID: String?, row: QualifiedEpisodes?, selection: IncludedEpisodes?): Boolean = synchronized(lock) {
        val active = form.value ?: return false
        val draft = active.draft as? ChannelAuthoringDraft.Personal ?: return false
        val state = controller.admittedState()
        if (expected != active.key || !active.visible || state.binding != expected.binding ||
            state.pending != null || state.sending || saveCapture != null || active.saveOperationId != null) return false
        val edits = draft.episodeEdits.toMutableMap()
        if (row == null) {
            if (edits.isEmpty() || selection != null) return false
            edits.clear()
        } else {
            val preview = state.preview as? ChannelAuthoringPreview.Personal ?: return false
            if (preview.id != previewID || active.stagedScene != state.scene || active.stagedFormRevision != expected.revision ||
                active.stagedDraftRevision != state.draftRevision || state.draft != draft || !row.editable || row !in preview.episodes ||
                row.series_id == null || row.title == null) return false
            if (selection == null) {
                if (edits.remove(row.canonical_series_key) == null) return false
            } else {
                edits[row.canonical_series_key] = EpisodeEdit(row.series_id, row.selection_revision, selection)
                if (runCatching { edits.validate() }.isFailure) return false
            }
        }
        val updated = active.copy(key = active.key.copy(revision = Math.addExact(expected.revision, 1)),
            draft = draft.copy(episodeEdits = edits), stagedFormRevision = null, navigation = active.navigation.copy(episodeEditor = null))
        form.value = updated
        previewCurrent(updated.key)
    }

    fun previewCurrent(expected: ChannelFormKey): Boolean = synchronized(lock) {
        val active = form.value ?: return false; val state = controller.admittedState()
        if (active.key != expected || !active.visible || state.binding != expected.binding || state.pending != null || state.sending || saveCapture != null ||
            channelAuthoringIssues(state, active).isNotEmpty()) return false
        var staged = active
        val matches = active.stagedScene == state.scene && active.stagedDraftRevision == state.draftRevision && state.draft == active.draft
        if (!matches) {
            val sameEditor = state.scene.surface == ChannelSurface.Authoring && state.scene.channelId == active.editingChannelId && active.stagedScene == state.scene
            val accepted = if (sameEditor) controller.updateDraft(state.draftRevision, active.draft) else controller.beginAuthoring(active.draft, active.editingChannelId)
            if (!accepted) return false
            val updated = controller.admittedState()
            staged = active.copy(stagedScene = updated.scene, stagedDraftRevision = updated.draftRevision, stagedFormRevision = active.key.revision)
            form.value = staged
        } else if (active.stagedFormRevision != active.key.revision) {
            staged = active.copy(stagedFormRevision = active.key.revision); form.value = staged
        }
        controller.preview()
    }
    /** Direct Save once the live preview is valid. Viewing/typing/preview never calls this. */
    fun saveCurrent(expected: ChannelFormKey): Boolean = synchronized(lock) {
        val active = form.value ?: return false
        if (active.key != expected || !active.visible || saveCapture != null) return false
        val state = controller.admittedState(); val model = snapshot().authoring ?: return false
        if (!model.canSave || active.navigation.episodeEditor != null || state.binding != expected.binding) return false
        val personal = active.draft is ChannelAuthoringDraft.Personal
        val kind = if (active.editingChannelId == null) {
            if (personal) ChannelMutationKind.SavePersonal else ChannelMutationKind.SaveFinite
        } else if (personal) ChannelMutationKind.UpdatePersonal else ChannelMutationKind.UpdateFinite
        val capture = SaveCapture(expected.binding, expected.generation, expected.revision, state.preview!!.id, kind, active.editingChannelId, active.expectedDefinitionRevision)
        saveCapture = capture // Captured before admission, including the synchronous ACK case.
        if (!controller.save()) { saveCapture = null; return false }
        val after = controller.admittedState()
        after.pending?.mutation?.takeIf { matches(capture, it) }?.let { mutation ->
            capture.operationId = mutation.operationId
            form.value?.takeIf { it.key == expected }?.let { form.value = it.copy(saveOperationId = mutation.operationId) }
        }
        // A definitive synchronous rejection can complete before save() returns; preserve editable input.
        if (saveCapture === capture && after.pending == null && after.failure?.operationId != null &&
            after.failure.delivery in setOf(ChannelDelivery.Rejected, ChannelDelivery.NotDispatched)) {
            saveCapture = null; form.value = form.value?.copy(saveOperationId = null)
        }
        true
    }
    private fun matches(capture: SaveCapture, mutation: ChannelMutation): Boolean = runCatching {
        require(mutation.kind == capture.kind && mutation.channelId == capture.channelId &&
            (capture.operationId == null || mutation.operationId == capture.operationId))
        val previewId = if (mutation.kind in setOf(ChannelMutationKind.SaveFinite, ChannelMutationKind.SavePersonal))
            channelRequestJson.decodeFromString<ChannelSaveRequest>(mutation.body).preview_id
        else channelRequestJson.decodeFromString<ChannelUpdateRequest>(mutation.body).let {
            require(it.expected_revision == capture.definitionRevision); it.preview_id
        }
        require(previewId == capture.previewId)
    }.isSuccess
    /** Foundation calls this from the ONE runtime binding's actual onAcknowledged callback. */
    fun onAcknowledged(binding: ChannelBinding, mutation: ChannelMutation, value: ChannelMutationValue) = synchronized(lock) {
        val capture = saveCapture ?: return@synchronized
        val definition = (value as? ChannelMutationValue.Definition)?.value ?: return@synchronized
        if (binding != capture.binding || controller.admittedState().binding != binding || !matches(capture, mutation)) return@synchronized
        if ((definition is ChannelDocument.Personal) != (capture.kind in setOf(ChannelMutationKind.SavePersonal, ChannelMutationKind.UpdatePersonal)) ||
            (capture.channelId != null && definition.id != capture.channelId)) return@synchronized
        // The real ACK settles the capture even after explicit discard; editor completion is separate.
        saveCapture = null
        val active = form.value?.takeIf { it.key.binding == binding && it.key.generation == capture.generation && it.key.revision == capture.revision }
            ?: return@synchronized
        form.value = null
        saved.tryEmit(ChannelSavedEvent(binding, capture.generation, mutation.operationId, definition, active.visible))
    }
    fun loadSources(fence: ChannelFeatureFence, query: ChannelSourceQuery, refresh: Boolean = false): Boolean = synchronized(lock) {
        if (!accepts(fence) || runCatching { query.validate(fence.binding) }.isFailure) return false
        sourceJob?.cancel(); pickerGeneration++; val key = ChannelPickerKey(fence.binding, pickerGeneration)
        picker.value = ChannelSourcePickerState(key, loading = true)
        sourceJob = scope.launch {
            val result = try { sources.read(fence.binding, query, refresh) }
            catch (cancelled: CancellationException) { throw cancelled }
            catch (_: Exception) { ChannelResult.Failure(ChannelFailure("channel_source_catalog_unavailable", null, ChannelDelivery.ReadOnly)) }
            synchronized(lock) {
                if (picker.value.key != key || controller.admittedState().binding != fence.binding) return@launch
                when (result) {
                    is ChannelResult.Failure -> picker.value = ChannelSourcePickerState(key, failure = result.error)
                    is ChannelResult.Success -> {
                        if (result.value.binding != fence.binding || result.value.query != query) {
                            picker.value = ChannelSourcePickerState(key, failure = ChannelFailure("channel_source_response_invalid", null, ChannelDelivery.ReadOnly)); return@launch
                        }
                        result.value.items.forEach { names[it.key] = it }
                        picker.value = ChannelSourcePickerState(key, page = result.value)
                    }
                }
            }
        }; true
    }
    fun cancelSourceRead(expected: ChannelPickerKey): Boolean = synchronized(lock) {
        if (picker.value.key != expected || !picker.value.loading) return false
        sourceJob?.cancel(); sourceJob = null; pickerGeneration++
        picker.value = ChannelSourcePickerState(); true
    }
    fun addPickedSource(formKey: ChannelFormKey, pickerKey: ChannelPickerKey, optionKey: String, settings: ChannelSourceSettings): Boolean = synchronized(lock) {
        if (picker.value.key != pickerKey || pickerKey.binding != formKey.binding) return false
        val option = picker.value.page?.takeIf { it.binding == formKey.binding }?.items?.find { it.key == optionKey } ?: return false
        val active = form.value ?: return false
        when (val draft = active.draft) {
            is ChannelAuthoringDraft.Personal -> edit(formKey, ChannelFormEdit.AddSource(option.reference, settings))
            is ChannelAuthoringDraft.Collection -> (option.reference as? PersonalSource.Collection)?.let { edit(formKey, ChannelFormEdit.Collection(it.collection_id)) } ?: false
            is ChannelAuthoringDraft.Finite -> {
                val manual = draft.request.source as? FiniteSource.Manual ?: return false
                val media = (option.reference as? PersonalSource.Series)?.media_id ?: return false
                if (option.libraryId != draft.request.library_id && option.libraryId !in draft.request.additional_library_ids) return false
                if (media in manual.media_ids) return false
                val origin = ChannelPickOrigin(option.libraryId ?: return false, option.title)
                edit(formKey, ChannelFormEdit.ManualMedia(manual.media_ids + media, media to origin))
            }
        }
    }
    /** Finite manual media have their own typed picker; Movies/Episodes cannot become personal sources. */
    fun loadManualMedia(fence: ChannelFeatureFence, query: ChannelManualMediaQuery, refresh: Boolean = false): Boolean = synchronized(lock) {
        val active = form.value ?: return false
        val draft = (active.draft as? ChannelAuthoringDraft.Finite)?.request ?: return false
        if (!accepts(fence) || !active.visible || active.key.binding != fence.binding || draft.source !is FiniteSource.Manual ||
            (query.libraryId != draft.library_id && query.libraryId !in draft.additional_library_ids) || runCatching { query.validate(fence.binding) }.isFailure) return false
        manualJob?.cancel(); pickerGeneration++
        val key = ChannelManualPickerKey(fence.binding, active.key.generation, pickerGeneration)
        manualPicker.value = ChannelManualPickerState(key, loading = true)
        manualJob = scope.launch {
            val result = try { sources.readManualMedia(fence.binding, query, refresh) }
            catch (cancelled: CancellationException) { throw cancelled }
            catch (_: Exception) { ChannelResult.Failure(ChannelFailure("channel_manual_source_catalog_unavailable", null, ChannelDelivery.ReadOnly)) }
            synchronized(lock) {
                if (manualPicker.value.key != key || controller.admittedState().binding != key.binding || form.value?.key?.generation != key.formGeneration) return@launch
                when (result) {
                    is ChannelResult.Failure -> manualPicker.value = ChannelManualPickerState(key, failure = result.error)
                    is ChannelResult.Success -> {
                        val page = result.value
                        val valid = runCatching {
                            require(page.binding == key.binding && page.query == query && page.coverage == ChannelSourceCoverage.CachedOnly)
                            require(page.items.size <= query.limit && page.matchingCount >= 0 && page.items.size <= (page.matchingCount.toLong() - query.offset).coerceAtLeast(0))
                            val end = query.offset.toLong() + page.items.size
                            require(page.nextOffset == end.toInt().takeIf { end < page.matchingCount })
                            require(page.items.map { it.key }.distinct().size == page.items.size); page.items.forEach { it.validate(query) }
                        }.isSuccess
                        manualPicker.value = if (valid) ChannelManualPickerState(key, page = page) else ChannelManualPickerState(key,
                            failure = ChannelFailure("channel_source_response_invalid", null, ChannelDelivery.ReadOnly))
                    }
                }
            }
        }; true
    }
    fun addPickedManualMedia(formKey: ChannelFormKey, pickerKey: ChannelManualPickerKey, optionKey: String): Boolean = synchronized(lock) {
        if (manualPicker.value.key != pickerKey || pickerKey.binding != formKey.binding || pickerKey.formGeneration != formKey.generation) return false
        val option = manualPicker.value.page?.items?.find { it.key == optionKey } ?: return false
        val draft = (form.value?.draft as? ChannelAuthoringDraft.Finite)?.request ?: return false
        val manual = draft.source as? FiniteSource.Manual ?: return false
        if (option.libraryId != draft.library_id && option.libraryId !in draft.additional_library_ids) return false
        if (manual.media_ids.size >= 50 || option.mediaId in manual.media_ids) return false
        val episode = option.seasonNumber?.let { season ->
            "S${season.toString().padStart(2, '0')} E${option.episodeNumber.toString().padStart(2, '0')}"
        }
        val label = listOfNotNull(option.seriesTitle, episode, option.title).joinToString(" · ")
        val origin = ChannelPickOrigin(option.libraryId, label)
        edit(formKey, ChannelFormEdit.ManualMedia(manual.media_ids + option.mediaId, option.mediaId to origin))
    }
    /** Success reports local admission, never HTTP acknowledgement or observed native playback. */
    suspend fun playLocal(fence: ChannelFeatureFence, shown: ChannelFeatureReadModel? = null,
        admission: ChannelAdmission = ChannelAdmission.Local): ApiResult<Unit> {
        val plan = synchronized(lock) {
            if (!accepts(fence)) null else {
                val owned = runtime.readState()
                val state = controller.admittedState()
                val model = channelFeatureReadModel(state, form.value, names.values.toList(), owned, identityResolver, now())
                model.board?.takeIf { it.localPlay.action != null && (shown == null || model.samePlaybackAs(shown)) }
                    ?.let { Triple(it, owned, model.playbackMode) }
            }
        } ?: return ApiResult.HttpError(409, "Current channel action is unavailable")
        val model = plan.first; val outgoing = plan.second.ownedContext
        val choice = if (admission == ChannelAdmission.ConfirmedMove) {
            val confirmed = shown?.board?.localPlay?.move
                ?: return ApiResult.HttpError(409, "The move needs confirmation.")
            ChannelPlayChoice.Move(confirmed)
        } else ChannelPlayChoice.Play
        if (model.playChoices.admission(admission == ChannelAdmission.AcquireIdle, choice) != admission)
            return ApiResult.HttpError(409, "Playback changed. Check this channel again.")
        if (model.localPlay.action == ChannelLocalPlayAction.RetryRefusedLaunch) {
            val refused = plan.second.refusedLaunchContext ?: return ApiResult.HttpError(409, "Channel retry is no longer current")
            return if (runtime.retryRefusedLaunch(refused)) ApiResult.Success(Unit)
                else ApiResult.HttpError(409, "Channel retry is no longer current")
        }
        if (model.localPlay.action == ChannelLocalPlayAction.Switch && outgoing != null) {
            val target = when (model) {
                is ChannelBoardReadModel.Finite -> ChannelSwitchTarget.Finite(model.definition.id)
                is ChannelBoardReadModel.Personal -> ChannelSwitchTarget.Personal(model.definition.id)
            }
            return runtime.switchChannel(outgoing, target)
        }
        val accepted = synchronized(lock) {
            if (!accepts(fence)) false
            else if (model.localPlay.action == ChannelLocalPlayAction.CheckOtherDevice || model.localPlay.action == ChannelLocalPlayAction.TakeOver)
                controller.claimSelection(fence, plan.third, admission)
            else when (model) {
                is ChannelBoardReadModel.Finite -> when (model.localPlay.action) {
                    ChannelLocalPlayAction.Start -> controller.finite(fence.binding, model.definition.id, FiniteCommand.Start(model.definition.id))
                    ChannelLocalPlayAction.Resume -> controller.finite(fence.binding, model.definition.id, FiniteCommand.Resume(model.definition.id))
                    ChannelLocalPlayAction.Switch -> controller.finite(fence.binding, model.definition.id, FiniteCommand.Switch(model.definition.id))
                    else -> false
                }
                is ChannelBoardReadModel.Personal -> when (model.localPlay.action) {
                    ChannelLocalPlayAction.Start -> controller.personal(fence.binding, model.definition.id, PersonalCommand.Start(model.definition.id))
                    ChannelLocalPlayAction.Resume -> controller.personal(fence.binding, model.definition.id, PersonalCommand.Resume(model.definition.id))
                    ChannelLocalPlayAction.Switch -> controller.personal(fence.binding, model.definition.id, PersonalCommand.Switch(model.definition.id))
                    ChannelLocalPlayAction.RetryCurrent -> model.session?.ticket?.let { controller.personal(fence.binding, model.definition.id, PersonalCommand.RetryCurrent(it)) } ?: false
                    ChannelLocalPlayAction.Together, ChannelLocalPlayAction.CheckOtherDevice, ChannelLocalPlayAction.TakeOver,
                    ChannelLocalPlayAction.RetryRefusedLaunch, null -> false
                }
            }
        }
        return if (accepted) ApiResult.Success(Unit) else ApiResult.HttpError(409, "Channel action was not admitted")
    }
    fun playUpdated(choice: UpdatedChannelLineup): ApiResult<Unit> = synchronized(lock) {
        if (accepts(choice.fence) && (snapshot().board as? ChannelBoardReadModel.Finite)?.updated == choice &&
            controller.startUpdated(choice)) ApiResult.Success(Unit)
        else ApiResult.HttpError(409, "Lineup changed. Review it again.")
    }

    suspend fun nextTurn(fence: ChannelFeatureFence, shown: ChannelFeatureReadModel? = null): ApiResult<Unit> {
        val model = synchronized(lock) {
            if (!accepts(fence)) null else snapshot().takeIf { shown == null || it.samePlaybackAs(shown) }?.board
        } ?: return ApiResult.HttpError(409, "Current channel is unavailable")
        if (!model.canNextTurn) return ApiResult.HttpError(409, "Current channel action is unavailable")
        val owned = runtime.readState().ownedContext
        if (owned != null) {
            val matches = owned.binding == fence.binding && when (model) {
                is ChannelBoardReadModel.Finite -> owned is ChannelPlaybackContext.Finite && model.session?.ticket == owned.ticket
                is ChannelBoardReadModel.Personal -> owned is ChannelPlaybackContext.Personal && model.session?.ticket == owned.ticket
            }
            if (!matches) return ApiResult.HttpError(409, "Active playback changed")
            return runtime.nextTurn(owned)
        }
        val accepted = when (model) {
            is ChannelBoardReadModel.Finite -> model.session?.ticket?.let { controller.finite(fence.binding, model.definition.id, FiniteCommand.Advance(it, FiniteAdvanceReason.UserSkip)) } ?: false
            is ChannelBoardReadModel.Personal -> model.session?.ticket?.let { controller.personal(fence.binding, model.definition.id,
                if (model.advanceOne) PersonalCommand.NextItem(it) else PersonalCommand.SkipTurn(it)) }
                ?: controller.personal(fence.binding, model.definition.id, PersonalCommand.Resume(model.definition.id))
        }
        return if (accepted) ApiResult.Success(Unit) else ApiResult.HttpError(409, "Channel action was not sent. Reload and try again.")
    }
    fun applyUpcoming(fence: ChannelFeatureFence, lineupId: String, occurrenceIds: List<String>, reviewed: FiniteChannelSession? = null): Boolean = synchronized(lock) {
        if (!accepts(fence)) return false
        val session = (controller.admittedState().session as? ChannelSessionDocument.Finite)?.session ?: return false
        if (session.lineup.id != lineupId || (reviewed != null && session != reviewed)) return false
        controller.applyUpcoming(fence, session, occurrenceIds)
    }

    fun directoryReadVisit() = ChannelDirectoryReadVisit { expected ->
        // Resolve the live scene: a paused composition can still hold an older frame.
        currentFence()?.takeIf { it.binding == expected }?.let(::refreshDirectory)
    }
    /** Freshness is a read through the existing owner; it must not replace an editor or board. */
    fun refreshDirectory(fence: ChannelFeatureFence): Boolean = synchronized(lock) {
        if (!accepts(fence) || fence.scene.surface != ChannelSurface.Directory || form.value?.visible == true) return false
        controller.reload(directoryVisit = true)
        true
    }
    fun reload(fence: ChannelFeatureFence): Boolean = synchronized(lock) { if (!accepts(fence)) false else { controller.reload(); true } }
    fun retryRecovery(fence: ChannelFeatureFence): Boolean = synchronized(lock) { accepts(fence) && controller.retryPending() }
}

/** Main-scope lifetime of one composed caller; each foreground visit admits one fresh read. */
internal class ChannelDirectoryReadVisit(private val refresh: (ChannelBinding) -> Unit) {
    private var active = true
    private var foreground = false
    private var binding: ChannelBinding? = null
    private var requested: ChannelBinding? = null

    fun bind(next: ChannelBinding?) {
        if (!active) return
        if (binding != next) { binding = next; requested = null }
        refreshIfNeeded()
    }

    fun setForeground(next: Boolean) {
        if (!active || foreground == next) return
        foreground = next
        if (next) requested = null
        refreshIfNeeded()
    }

    fun close() { active = false; binding = null; requested = null }

    private fun refreshIfNeeded() {
        val current = binding ?: return
        if (!active || !foreground || requested == current) return
        // Consume before dispatch: synchronous publications and read failure cannot loop.
        requested = current
        refresh(current)
    }
}
