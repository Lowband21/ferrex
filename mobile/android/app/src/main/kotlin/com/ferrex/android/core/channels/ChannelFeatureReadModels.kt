package com.ferrex.android.core.channels

internal enum class ChannelProgramKind { Finite, Personal }
internal data class ChannelFeatureFence(val binding: ChannelBinding, val scene: ChannelScene)
internal data class ChannelDirectoryItem(val id: String, val revision: Long, val title: String, val kind: ChannelProgramKind,
    val savedItemCount: Int?, val sourceCount: Int?, val activeMode: Boolean)
internal data class ChannelDirectoryReadModel(val items: List<ChannelDirectoryItem>, val loading: Boolean,
    val failure: ChannelFailure?, val canCreateFinite: Boolean, val canCreatePersonal: Boolean)
internal enum class ChannelLocalPlayAction { Start, Resume, Switch, RetryCurrent, RetryRefusedLaunch }
internal data class ChannelLocalPlayPlan(val action: ChannelLocalPlayAction?, val reason: String? = null)
/** Actual service ownership is injected. A server ticket in a read response does not establish it. */
internal data class ChannelRuntimeReadState(val localDestinationSelected: Boolean, val ownedContext: ChannelPlaybackContext? = null,
    val capturedSwitchAvailable: Boolean = false, val refusedLaunchContext: ChannelPlaybackContext? = null)
internal sealed interface ChannelBoardReadModel {
    val board: ChannelBoardPresentation
    val localPlay: ChannelLocalPlayPlan
    val canNextTurn: Boolean
    data class Finite(val definition: FiniteChannelDefinition, val session: FiniteChannelSession?, override val board: ChannelBoardPresentation,
        override val localPlay: ChannelLocalPlayPlan, override val canNextTurn: Boolean) : ChannelBoardReadModel
    data class Personal(val definition: PersonalChannelDefinition, val session: PersonalChannelSession?, override val board: ChannelBoardPresentation,
        override val localPlay: ChannelLocalPlayPlan, override val canNextTurn: Boolean) : ChannelBoardReadModel
}
internal enum class ChannelStartingPointState { NotApplicable, Unresolved, RequiresChoice, Selected, Retained }
internal data class ChannelAuthoringSourceRow(val source: ChannelSourceEntry, val title: String?, val posterId: String?,
    val startingPointState: ChannelStartingPointState, val initialization: List<CursorInitialization>)
internal data class ChannelAuthoringChoices(val sourceOrders: List<SourceOrder>, val turnLengthKinds: List<String>,
    val processing: List<CollectionProcessing>, val progress: List<ProgressPolicy>, val startingPoints: List<IndependentStart>, val caughtUp: List<CaughtUp>,
    val maxTurnItems: Int = 0) {
    val turnLengths get() = ChannelTurnLengthKind.entries.filter { it.wireKind in turnLengthKinds }
}
internal sealed interface ChannelAuthoringReadModel {
    val form: ChannelAuthoringForm
    val issues: List<ChannelFormIssue>
    val canPreview: Boolean
    val canSave: Boolean
    data class Finite(override val form: ChannelAuthoringForm, override val issues: List<ChannelFormIssue>, val source: FiniteSource?,
        val preview: FiniteChannelPreview?, override val canPreview: Boolean, override val canSave: Boolean) : ChannelAuthoringReadModel
    data class Personal(override val form: ChannelAuthoringForm, override val issues: List<ChannelFormIssue>, val sources: List<ChannelAuthoringSourceRow>,
        val choices: ChannelAuthoringChoices, val preview: PersonalChannelPreview?, override val canPreview: Boolean, override val canSave: Boolean) : ChannelAuthoringReadModel
}
internal data class ChannelFeatureReadModel(val fence: ChannelFeatureFence?, val directory: ChannelDirectoryReadModel?,
    val board: ChannelBoardReadModel?, val authoring: ChannelAuthoringReadModel?, val recovery: ChannelPendingRecord?,
    val failure: ChannelFailure?, val forecastFailure: ChannelFailure?)

private fun ChannelFeatureState.actionsReady() = binding != null && recoveryRestored && pending == null && !sending &&
    failure == null && status == ChannelFeatureStatus.Ready
internal fun channelFeatureReadModel(state: ChannelFeatureState, form: ChannelAuthoringForm?, sourceNames: List<ChannelSourceOption>,
    runtime: ChannelRuntimeReadState, resolver: ChannelMediaIdentityResolver, now: Long): ChannelFeatureReadModel {
    val binding = state.binding ?: return ChannelFeatureReadModel(null, null, null, null, null, null, null)
    val capabilities = state.capabilities
    val ready = state.actionsReady()
    val directory = ChannelDirectoryReadModel(state.definitions.filterNot { when (it) {
        is ChannelDocument.Finite -> it.definition.archived; is ChannelDocument.Personal -> it.definition.archived
    } }.map { when (it) {
        is ChannelDocument.Finite -> ChannelDirectoryItem(it.id, it.revision, it.title, ChannelProgramKind.Finite, it.definition.preview.entries.size, null, state.mode?.active_channel_id == it.id)
        is ChannelDocument.Personal -> ChannelDirectoryItem(it.id, it.revision, it.title, ChannelProgramKind.Personal, null, it.definition.sources.size, state.mode?.active_channel_id == it.id)
    } }, state.status == ChannelFeatureStatus.Loading, state.failure, ready && capabilities?.finiteSupported == true, ready && capabilities?.personalSupported == true)
    val board = state.board(resolver)?.let { presentation ->
        val play = if (runtime.localDestinationSelected) localPlayPlan(state, runtime) else ChannelLocalPlayPlan(null, "channel_selected_destination_requires_companion")
        val owned = runtime.ownedContext?.takeIf { it.binding == binding }
        val owns = when (owned) {
            is ChannelPlaybackContext.Finite -> owned.ticket.channel_id == presentation.channelId && (state.session as? ChannelSessionDocument.Finite)?.session?.ticket == owned.ticket
            is ChannelPlaybackContext.Personal -> owned.ticket.ticket.channel_id == presentation.channelId && (state.session as? ChannelSessionDocument.Personal)?.session?.ticket == owned.ticket
            null -> false
        }
        when (val definition = state.selected) {
            is ChannelDocument.Finite -> ChannelBoardReadModel.Finite(definition.definition, (state.session as? ChannelSessionDocument.Finite)?.session, presentation, play, ready && runtime.localDestinationSelected && owns)
            is ChannelDocument.Personal -> ChannelBoardReadModel.Personal(definition.definition, (state.session as? ChannelSessionDocument.Personal)?.session, presentation, play, ready && runtime.localDestinationSelected && owns)
            null -> null
        }
    }
    val admittedForm = form?.takeIf { it.visible && it.key.binding == binding }
    val authoring = admittedForm?.let {
        val issues = channelAuthoringIssues(state, it)
        val canPreview = issues.isEmpty() && state.recoveryRestored && state.pending == null && !state.sending && it.saveOperationId == null
        val previewMatches = it.stagedFormRevision == it.key.revision && it.stagedScene == state.scene && it.stagedDraftRevision == state.draftRevision && state.draft == it.draft
        val fresh = previewMatches && (state.preview?.expiresAt ?: 0) > now
        when (val draft = it.draft) {
            is ChannelAuthoringDraft.Personal -> {
                val preview = (state.preview as? ChannelAuthoringPreview.Personal)?.value?.takeIf { previewMatches }
                val capability = capabilities?.personal_channels?.takeIf { capabilities.personalSupported }
                val sources = draft.request.draft.sources.map { source ->
                    val name = sourceNames.firstOrNull { option -> option.reference == source.source }
                    val initialization = preview?.initialization.orEmpty().filter { entry -> entry.source_id == source.source_id }
                    val start = when {
                        source.progress_policy == ProgressPolicy.Ordinary -> ChannelStartingPointState.NotApplicable
                        initialization.any { entry -> entry.disposition == InitializationDisposition.RequiresChoice } -> ChannelStartingPointState.RequiresChoice
                        initialization.isNotEmpty() && initialization.all { entry -> entry.disposition == InitializationDisposition.RetainExisting } -> ChannelStartingPointState.Retained
                        source.independent_start != null -> ChannelStartingPointState.Selected
                        else -> ChannelStartingPointState.Unresolved
                    }
                    ChannelAuthoringSourceRow(source, name?.title, name?.posterId, start, initialization)
                }
                ChannelAuthoringReadModel.Personal(it, issues, sources, ChannelAuthoringChoices(capability?.source_orders.orEmpty(), capability?.turn_lengths.orEmpty(),
                    capability?.collection_processing.orEmpty(), capability?.progress_policies.orEmpty(), capability?.independent_start.orEmpty(), capability?.caught_up.orEmpty(), capability?.max_turn_items ?: 0),
                    preview, canPreview, canPreview && ready && fresh && preview != null && preview.initialization.none { entry -> entry.disposition == InitializationDisposition.RequiresChoice })
            }
            is ChannelAuthoringDraft.Finite -> ChannelAuthoringReadModel.Finite(it, issues, draft.request.source,
                (state.preview as? ChannelAuthoringPreview.Finite)?.value?.takeIf { previewMatches }, canPreview, canPreview && ready && fresh && state.preview is ChannelAuthoringPreview.Finite)
            is ChannelAuthoringDraft.Collection -> ChannelAuthoringReadModel.Finite(it, issues, FiniteSource.Collection(draft.request.collection_id),
                (state.preview as? ChannelAuthoringPreview.Finite)?.value?.takeIf { previewMatches }, canPreview, canPreview && ready && fresh && state.preview is ChannelAuthoringPreview.Finite)
        }
    }
    return ChannelFeatureReadModel(ChannelFeatureFence(binding, state.scene), directory, board, authoring, state.pending, state.failure, state.forecastFailure)
}

private fun localPlayPlan(state: ChannelFeatureState, runtime: ChannelRuntimeReadState): ChannelLocalPlayPlan {
    val binding = state.binding ?: return ChannelLocalPlayPlan(null, "channel_authority_changed")
    if (!state.actionsReady()) return ChannelLocalPlayPlan(null, "channel_recovery_required")
    val document = state.selected ?: return ChannelLocalPlayPlan(null, "channel_target_unavailable")
    val mode = state.mode ?: return ChannelLocalPlayPlan(null, "channel_mode_unavailable")
    if (mode.active_channel_id != null && mode.device_id != binding.deviceId) return ChannelLocalPlayPlan(null, "channel_playback_owned_by_another_device")
    // Only a real launchRejected callback can supply this context; a GET cannot create retry.
    val refused = runtime.refusedLaunchContext
    val refusedTicket = when (refused) {
        is ChannelPlaybackContext.Finite -> refused.ticket
        is ChannelPlaybackContext.Personal -> refused.ticket.ticket
        null -> null
    }
    if (refused != null && refusedTicket != null && refusedTicket.channel_id == document.id) {
        val ticketCurrent = when (refused) {
            is ChannelPlaybackContext.Finite -> document is ChannelDocument.Finite && (state.session as? ChannelSessionDocument.Finite)?.session?.ticket == refused.ticket
            is ChannelPlaybackContext.Personal -> document is ChannelDocument.Personal && (state.session as? ChannelSessionDocument.Personal)?.session?.ticket == refused.ticket
        }
        return if (refused.binding == binding && mode.active_channel_id == document.id && mode.generation == refusedTicket.server_generation && ticketCurrent)
            ChannelLocalPlayPlan(ChannelLocalPlayAction.RetryRefusedLaunch)
        else ChannelLocalPlayPlan(null, "channel_launch_retry_stale")
    }
    if (mode.active_channel_id != null && mode.active_channel_id != document.id) {
        val active = state.definitions.find { it.id == mode.active_channel_id }
        if (active == null || (active is ChannelDocument.Personal) != (document is ChannelDocument.Personal))
            return ChannelLocalPlayPlan(null, "channel_cross_kind_switch_unavailable")
        val owned = runtime.ownedContext
        if (owned != null) {
            val outgoing = when (owned) {
                is ChannelPlaybackContext.Finite -> owned.ticket.channel_id
                is ChannelPlaybackContext.Personal -> owned.ticket.ticket.channel_id
            }
            if (owned.binding != binding || outgoing != mode.active_channel_id || !runtime.capturedSwitchAvailable)
                return ChannelLocalPlayPlan(null, "channel_switch_capture_unavailable")
        }
        return ChannelLocalPlayPlan(ChannelLocalPlayAction.Switch)
    }
    return when (document) {
        is ChannelDocument.Finite -> (state.session as? ChannelSessionDocument.Finite)?.session?.let {
            ChannelLocalPlayPlan(if (it.status == FiniteSessionStatus.Exhausted || !it.has_started) ChannelLocalPlayAction.Start else ChannelLocalPlayAction.Resume)
        } ?: ChannelLocalPlayPlan(null, "channel_session_unavailable")
        is ChannelDocument.Personal -> (state.session as? ChannelSessionDocument.Personal)?.session?.let {
            ChannelLocalPlayPlan(when {
                it.status == PersonalSessionStatus.NeedsAttention && it.ticket != null -> ChannelLocalPlayAction.RetryCurrent
                it.current_turn != null -> ChannelLocalPlayAction.Resume
                else -> ChannelLocalPlayAction.Start
            })
        } ?: ChannelLocalPlayPlan(null, "channel_session_unavailable")
    }
}
