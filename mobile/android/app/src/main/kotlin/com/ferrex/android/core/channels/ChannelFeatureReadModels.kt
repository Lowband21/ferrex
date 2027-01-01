package com.ferrex.android.core.channels

import com.ferrex.android.core.companion.CompanionStartTarget
import com.ferrex.android.core.collections.ChannelProgress
import com.ferrex.android.core.collections.CollectionArtwork

internal enum class ChannelProgramKind { Finite, Personal }
internal data class ChannelFeatureFence(val binding: ChannelBinding, val scene: ChannelScene)
internal data class ChannelHomeReadKey(val binding: ChannelBinding, val generation: Long, val channelIds: List<String>)
internal data class ChannelHomeReadState(val key: ChannelHomeReadKey? = null, val loading: Boolean = false,
    val supported: Boolean? = null, val fresh: Boolean = false, val summaries: HomeChannelSummariesV1? = null, val failure: ChannelFailure? = null)
internal data class ChannelHomeItemPresentation(val mediaId: com.ferrex.android.core.collections.CollectionMediaId, val title: String,
    val seriesTitle: String?, val episodeLabel: String?, val posterId: String?, val occurrenceId: String?, val turnId: String?, val sourceId: String?,
    val wideArt: com.ferrex.android.core.image.ImageRequestKey? = null)
internal data class ChannelHomeCardPresentation(val channelId: String, val kind: HomeChannelKindV1, val title: String,
    val definitionRevision: Long, val sessionId: String, val sessionRevision: Long, val acknowledgedState: HomeChannelServerStateV1,
    val followRole: String?, val sourceCount: Int, val futureEmpty: Boolean, val current: ChannelHomeItemPresentation?,
    val nextPreview: ChannelHomeItemPresentation?, val previewRevision: String?, val previewStale: Boolean) {
    val hasProgrammeOrSources: Boolean get() = current != null || sourceCount > 0

    /** A committed occurrence survives a stale forecast. A speculative one does not. */
    fun disclosedNext(stale: Boolean) = nextPreview?.takeIf { item ->
        (item.occurrenceId != null && (kind == HomeChannelKindV1.Finite || item.turnId != null)) ||
            (!stale && !previewStale)
    }
    fun featured(stale: Boolean) = current ?: disclosedNext(stale)
}
/** Read identity/facts only. No Play capability, native-playing flag, ticket or current session seed. */
internal data class ChannelHomePresentation(val key: ChannelHomeReadKey?, val loading: Boolean, val supported: Boolean?,
    val stale: Boolean, val cards: List<ChannelHomeCardPresentation>, val unavailableChannelIds: List<String>,
    val acknowledgedMode: ChannelMode?, val failure: ChannelFailure?)
internal data class ChannelFollowingReadKey(val binding: ChannelBinding, val generation: Long)
internal data class ChannelFollowingReadState(val key: ChannelFollowingReadKey? = null, val members: List<FollowingMember> = emptyList(),
    val loading: Boolean = false, val fresh: Boolean = false, val failure: ChannelFailure? = null)
internal enum class ChannelFollowMembership { Unknown, Following, NotFollowing }
internal data class ChannelFollowOperationKey(val binding: ChannelBinding, val operationId: String)
internal data class ChannelFollowReadModel(val target: ChannelFollowTarget, val readKey: ChannelFollowingReadKey?,
    val membership: ChannelFollowMembership, val available: Boolean, val canFollow: Boolean,
    val recovery: ChannelFollowOperationKey? = null, val canRetryRecovery: Boolean = false, val failure: ChannelFailure? = null,
    val followingChannel: String? = null)
internal fun channelFollowReadModel(state: ChannelFeatureState, following: ChannelFollowingReadState, target: ChannelFollowTarget,
    canRetryRecovery: Boolean = false): ChannelFollowReadModel {
    val binding = state.binding
    val validTarget = runCatching { target.validate() }.isSuccess
    val current = validTarget && binding != null && following.key?.binding == binding && following.fresh && !following.loading && following.failure == null
    val member = if (current) following.members.firstOrNull { it.canonical_series_key == target.canonicalSeriesKey } else null
    val membership = when {
        !current -> ChannelFollowMembership.Unknown
        member != null -> ChannelFollowMembership.Following
        else -> ChannelFollowMembership.NotFollowing
    }
    val available = validTarget && state.capabilities?.personalSupported == true && state.capabilities.personal_channels?.follow == true
    val pending = state.pending?.mutation?.takeIf { it.kind == ChannelMutationKind.Follow && it.followTarget?.canonicalSeriesKey == target.canonicalSeriesKey }
    return ChannelFollowReadModel(target, following.key?.takeIf { it.binding == binding }, membership, available,
        available && current && membership == ChannelFollowMembership.NotFollowing && state.recoveryRestored && state.pending == null && !state.sending,
        binding?.let { scope -> pending?.let { ChannelFollowOperationKey(scope, it.operationId) } }, canRetryRecovery,
        following.failure?.takeIf { following.key?.binding == binding && !following.loading }
            ?: state.failure?.takeIf { pending != null && pending.operationId == it.operationId },
        followingChannel = member?.channel_id?.takeIf { available && state.recoveryRestored && state.pending == null && !state.sending })
}
internal data class ChannelDirectoryItem(val id: String, val revision: Long, val title: String, val kind: ChannelProgramKind,
    val savedItemCount: Int?, val sourceCount: Int?, val activeMode: Boolean, val archived: Boolean = false,
    val unavailable: Boolean = false, val activeElsewhere: Boolean = false, val place: ChannelGuidePlace? = null,
    val access: ChannelAccess? = null)
internal data class ChannelDirectoryReadModel(val items: List<ChannelDirectoryItem>, val loading: Boolean,
    val failure: ChannelFailure?, val canCreateFinite: Boolean, val canCreatePersonal: Boolean,
    val archived: List<ChannelDirectoryItem> = emptyList())
internal enum class ChannelLocalPlayAction { Together, Start, Resume, CheckOtherDevice, TakeOver, Switch, RetryCurrent, RetryRefusedLaunch }
internal data class ChannelLocalPlayPlan(val action: ChannelLocalPlayAction?, val reason: String? = null,
    val move: ChannelMoveOffer? = null)
/** Actual service ownership is injected. A server ticket in a read response does not establish it. */
internal data class ChannelRuntimeReadState(val localDestinationSelected: Boolean, val ownedContext: ChannelPlaybackContext? = null,
    val capturedSwitchAvailable: Boolean = false, val refusedLaunchContext: ChannelPlaybackContext? = null)
/** Start installs the saved definition. Resume stays on the exact run shown on the board. */
internal data class UpdatedChannelLineup(
    val fence: ChannelFeatureFence,
    val mode: ChannelMode,
    val definition: FiniteChannelDefinition,
    val session: FiniteChannelSession,
) {
    val canResume get() = session.has_started && session.status == FiniteSessionStatus.Paused
    val explanation get() = if (canResume)
        "Starting this order replaces your current lineup and saved place. Cancel to keep watching the current one."
    else "Start with the first title in this saved order."
}

internal fun ChannelFeatureState.updatedLineup(): UpdatedChannelLineup? {
    val owner = binding ?: return null
    val saved = (selected as? ChannelDocument.Finite) ?: return null
    if (saved.access?.channel_progress == ChannelProgress.Shared) return null
    val run = (session as? ChannelSessionDocument.Finite)?.session ?: return null
    val selection = mode ?: return null
    if (!actionsReady() || status != ChannelFeatureStatus.Ready || capabilities?.finiteSupported != true ||
        scene.surface != ChannelSurface.TurnBoard || scene.channelId != saved.id || run.channel_id != saved.id ||
        saved.archived || saved.unavailable || saved.revision <= run.lineup.definition_revision ||
        selection.active_channel_id != null || run.ticket != null || saved.definition.preview.entries.isEmpty() ||
        (run.status != FiniteSessionStatus.Paused && run.status != FiniteSessionStatus.Exhausted)) return null
    return UpdatedChannelLineup(ChannelFeatureFence(owner, scene), selection, saved.definition, run)
}

/** Only SkipTurn preserves an unfinished normal turn. A replay has
 * suspended the schedule already, so only NextItem can advance it. */
internal fun PersonalChannelSession.advanceOne(capabilities: ChannelCapabilities?): Boolean =
    capabilities?.item_navigation_version == 1 && ticket != null &&
        replayingItem

internal sealed interface ChannelBoardReadModel {
    val board: ChannelBoardPresentation
    val localPlay: ChannelLocalPlayPlan
    val canNextTurn: Boolean
    val endsRun: Boolean get() = this is Finite && session?.let {
        it.has_started && it.cursor == it.lineup.entries.lastIndex && it.ticket != null
    } == true
    val advanceConfirmation: String? get() = when {
        endsRun -> "Skipping ends this lineup without marking the title as watched."
        this is Finite && session?.status == FiniteSessionStatus.NeedsAttention ->
            "Skip this title without marking it as watched and play the next available title."
        this is Personal && session?.status == PersonalSessionStatus.NeedsAttention ->
            if (advanceOne) "Skip this title and continue the replay." else "Leave this unfinished turn for later and play the next available turn."
        else -> null
    }
    val advanceLabel: String get() = when {
        endsRun -> "Skip last title"
        this is Finite && session?.status == FiniteSessionStatus.NeedsAttention -> "Skip title"
        this is Finite -> "Next title"
        this is Personal && session?.status == PersonalSessionStatus.Waiting -> "Check for episodes"
        this is Personal && advanceOne -> "Next title"
        else -> "Next turn"
    }
    data class Finite(val definition: FiniteChannelDefinition, val session: FiniteChannelSession?, override val board: ChannelBoardPresentation,
        override val localPlay: ChannelLocalPlayPlan, override val canNextTurn: Boolean,
        val updated: UpdatedChannelLineup? = null) : ChannelBoardReadModel {
        val hasNewerOrder get() = session?.let { definition.revision > it.lineup.definition_revision } == true
    }
    data class Personal(val definition: PersonalChannelDefinition, val session: PersonalChannelSession?, override val board: ChannelBoardPresentation,
        override val localPlay: ChannelLocalPlayPlan, override val canNextTurn: Boolean,
        val advanceOne: Boolean = false) : ChannelBoardReadModel
}
internal data class ChannelRemotePlayKey(val fence: ChannelFeatureFence, val channelId: String, val definitionRevision: Long)
/** Root captures its exact displayed CompanionActionFence in stageDisplayed. No local session authority. */
internal class ChannelDisplayedRemotePlay private constructor(val key: ChannelRemotePlayKey, val eligibleIdleTarget: Boolean,
    private val stageDisplayed: () -> Boolean) {
    fun matches(fence: ChannelFeatureFence?, board: ChannelBoardReadModel): Boolean {
        val definition = when (board) { is ChannelBoardReadModel.Finite -> board.definition.id to board.definition.revision
            is ChannelBoardReadModel.Personal -> board.definition.id to board.definition.revision }
        return fence == key.fence && key.channelId == board.board.channelId && definition == (key.channelId to key.definitionRevision) &&
            board.localPlay.reason == "channel_selected_destination_requires_companion"
    }
    fun stage(fence: ChannelFeatureFence?, board: ChannelBoardReadModel): Boolean =
        eligibleIdleTarget && matches(fence, board) && stageDisplayed()
    companion object {
        /** Frame is the exact owner type/object. Root binds stageDisplayedPlay(target, frame, title). */
        fun <Frame : Any> capture(fence: ChannelFeatureFence, board: ChannelBoardReadModel, displayedFrame: Frame, eligibleIdleTarget: Boolean,
            stageDisplayedPlay: (CompanionStartTarget, Frame, String) -> Boolean): ChannelDisplayedRemotePlay? {
            val (id, revision) = when (board) { is ChannelBoardReadModel.Finite -> board.definition.id to board.definition.revision
                is ChannelBoardReadModel.Personal -> board.definition.id to board.definition.revision }
            if (revision < 0 || id != board.board.channelId || fence.scene.surface != ChannelSurface.TurnBoard || fence.scene.channelId != id ||
                runCatching { fence.binding.validate(); channelUuid(id) }.isFailure || board.localPlay.reason != "channel_selected_destination_requires_companion") return null
            val target = when (board) { is ChannelBoardReadModel.Finite -> CompanionStartTarget.FiniteChannel(id)
                is ChannelBoardReadModel.Personal -> CompanionStartTarget.PersonalChannel(id) }
            val title = board.board.title
            return ChannelDisplayedRemotePlay(ChannelRemotePlayKey(fence, id, revision), eligibleIdleTarget) {
                stageDisplayedPlay(target, displayedFrame, title)
            }
        }
    }
}
internal enum class ChannelStartingPointState { NotApplicable, Unresolved, RequiresChoice, Selected, Retained }
internal data class ChannelAuthoringSourceRow(val source: ChannelSourceEntry, val title: String?, val posterId: String?,
    val startingPointState: ChannelStartingPointState, val initialization: List<CursorInitialization>,
    val collectionArtwork: CollectionArtwork? = null)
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
        val choices: ChannelAuthoringChoices, val preview: PersonalChannelPreview?, override val canPreview: Boolean, override val canSave: Boolean,
        val episodes: List<QualifiedEpisodes> = emptyList()) : ChannelAuthoringReadModel
}
internal data class ChannelFeatureReadModel(val fence: ChannelFeatureFence?, val directory: ChannelDirectoryReadModel?,
    val board: ChannelBoardReadModel?, val authoring: ChannelAuthoringReadModel?, val recovery: ChannelPendingRecord?,
    val failure: ChannelFailure?, val forecastFailure: ChannelFailure?, val ownedPlayback: Boolean = false,
    val playbackMode: ChannelMode? = null) {
    /** A visit can outlast several deliveries. Metadata and forecast refreshes
     * may repaint the board without changing the action the viewer saw. */
    fun samePlaybackAs(shown: ChannelFeatureReadModel): Boolean {
        val now = board ?: return false
        val before = shown.board ?: return false
        if (fence == null || fence != shown.fence || playbackMode != shown.playbackMode ||
            ownedPlayback != shown.ownedPlayback || now.localPlay != before.localPlay ||
            now.canNextTurn != before.canNextTurn) return false
        return when (now) {
            is ChannelBoardReadModel.Finite -> before is ChannelBoardReadModel.Finite &&
                now.definition == before.definition && now.session == before.session && now.updated == before.updated
            is ChannelBoardReadModel.Personal -> before is ChannelBoardReadModel.Personal &&
                now.definition == before.definition && now.session == before.session && now.advanceOne == before.advanceOne
        }
    }
}

private fun ChannelFeatureState.actionsReady() = binding != null && recoveryRestored && pending == null && !sending &&
    capabilities != null && status !in setOf(ChannelFeatureStatus.Detached, ChannelFeatureStatus.Unsupported)
internal fun channelFeatureReadModel(state: ChannelFeatureState, form: ChannelAuthoringForm?, sourceNames: List<ChannelSourceOption>,
    runtime: ChannelRuntimeReadState, resolver: ChannelMediaIdentityResolver, now: Long,
    guide: Map<String, ChannelSessionDocument> = emptyMap()): ChannelFeatureReadModel {
    val binding = state.binding ?: return ChannelFeatureReadModel(null, null, null, null, null, null, null)
    val capabilities = state.capabilities
    val ready = state.actionsReady()
    val (archived, available) = state.definitions.map { document ->
        document.guideItem(state.mode, binding.deviceId, guide[document.id]) { media, series ->
            resolver.resolve(binding, media, series)
        }
    }.partition { it.archived }
    val directory = ChannelDirectoryReadModel(available, state.status == ChannelFeatureStatus.Loading, state.failure,
        ready && capabilities?.finiteSupported == true, ready && capabilities?.personalSupported == true, archived)
    val owned = runtime.ownedContext?.takeIf { it.binding == binding }
    val board = state.board(resolver)?.let { presentation ->
        val checking = state.status == ChannelFeatureStatus.Loading || state.failure?.let {
            it.code == "channel_session_revision_changed" && it.delivery == ChannelDelivery.ReadOnly
        } == true
        val play = when {
            checking -> ChannelLocalPlayPlan(null, "channel_waiting_for_current_session")
            runtime.localDestinationSelected -> localPlayPlan(state, runtime)
            else -> ChannelLocalPlayPlan(null, "channel_selected_destination_requires_companion")
        }
        val owns = when (owned) {
            is ChannelPlaybackContext.Finite -> owned.ticket.channel_id == presentation.channelId && (state.session as? ChannelSessionDocument.Finite)?.session?.ticket == owned.ticket
            is ChannelPlaybackContext.Personal -> owned.ticket.ticket.channel_id == presentation.channelId && (state.session as? ChannelSessionDocument.Personal)?.session?.ticket == owned.ticket
            null -> false
        }
        val canAdvance = presentation.access?.channel_progress != ChannelProgress.Shared &&
            ready && !checking && runtime.localDestinationSelected && (runtime.ownedContext == null || owns) &&
            state.mode?.active_channel_id == presentation.channelId && state.mode.device_id == binding.deviceId
        when (val definition = state.selected) {
            is ChannelDocument.Finite -> {
                val session = (state.session as? ChannelSessionDocument.Finite)?.session
                val update = if (runtime.localDestinationSelected && runtime.ownedContext == null && runtime.refusedLaunchContext == null)
                    state.updatedLineup() else null
                ChannelBoardReadModel.Finite(definition.definition, session, presentation, play,
                    canAdvance && (owns || session?.ticket != null), update)
            }
            is ChannelDocument.Personal -> {
                val session = (state.session as? ChannelSessionDocument.Personal)?.session
                ChannelBoardReadModel.Personal(definition.definition, session, presentation, play,
                    canAdvance && (owns || session?.ticket != null || session?.status == PersonalSessionStatus.Waiting) &&
                        (session?.replayingItem != true || capabilities?.item_navigation_version == 1),
                    session?.advanceOne(capabilities) == true)
            }
            null -> null
        }
    }
    val admittedForm = form?.takeIf { it.visible && it.key.binding == binding }
    val authoring = admittedForm?.let {
        val issues = channelAuthoringIssues(state, it)
        val canPreview = issues.isEmpty() && state.recoveryRestored && state.pending == null && !state.sending && it.saveOperationId == null &&
            (it.editingChannelId == null || state.selected?.id == it.editingChannelId)
        val previewMatches = it.stagedFormRevision == it.key.revision && it.stagedScene == state.scene && it.stagedDraftRevision == state.draftRevision && state.draft == it.draft
        val fresh = previewMatches && (state.preview?.expiresAtMillis ?: 0) > now
        when (val draft = it.draft) {
            is ChannelAuthoringDraft.Personal -> {
                val preview = (state.preview as? ChannelAuthoringPreview.Personal)?.value?.takeIf { previewMatches }
                val capability = capabilities?.personal_channels?.takeIf { capabilities.personalSupported }
                val sources = draft.request.draft.sources.map { source ->
                    val name = sourceNames.firstOrNull { option -> option.reference == source.source }
                    val identity = (source.source as? PersonalSource.Series)?.let { resolver.resolve(binding, it.media_id, null) }
                    val initialization = preview?.initialization.orEmpty().filter { entry -> entry.source_id == source.source_id }
                    val start = when {
                        source.progress_policy == ProgressPolicy.Ordinary -> ChannelStartingPointState.NotApplicable
                        initialization.any { entry -> entry.disposition == InitializationDisposition.RequiresChoice } -> ChannelStartingPointState.RequiresChoice
                        initialization.isNotEmpty() && initialization.all { entry -> entry.disposition == InitializationDisposition.RetainExisting } -> ChannelStartingPointState.Retained
                        source.independent_start != null -> ChannelStartingPointState.Selected
                        else -> ChannelStartingPointState.Unresolved
                    }
                    ChannelAuthoringSourceRow(source, identity?.seriesTitle ?: name?.title,
                        identity?.posterId ?: name?.posterId, start, initialization, name?.collectionArtwork)
                }
                ChannelAuthoringReadModel.Personal(it, issues, sources, ChannelAuthoringChoices(capability?.source_orders.orEmpty(), capability?.turn_lengths.orEmpty(),
                    capability?.collection_processing.orEmpty(), capability?.progress_policies.orEmpty(), capability?.independent_start.orEmpty(), capability?.caught_up.orEmpty(), capability?.max_turn_items ?: 0),
                    preview, canPreview, canPreview && ready && fresh && preview != null && preview.initialization.none { entry -> entry.disposition == InitializationDisposition.RequiresChoice },
                    (state.preview as? ChannelAuthoringPreview.Personal)?.episodes.orEmpty().takeIf { previewMatches }.orEmpty())
            }
            is ChannelAuthoringDraft.Finite -> ChannelAuthoringReadModel.Finite(it, issues, draft.request.source,
                (state.preview as? ChannelAuthoringPreview.Finite)?.value?.takeIf { previewMatches }, canPreview, canPreview && ready && fresh && state.preview is ChannelAuthoringPreview.Finite)
            is ChannelAuthoringDraft.Collection -> ChannelAuthoringReadModel.Finite(it, issues, FiniteSource.Collection(draft.request.collection_id),
                (state.preview as? ChannelAuthoringPreview.Finite)?.value?.takeIf { previewMatches }, canPreview, canPreview && ready && fresh && state.preview is ChannelAuthoringPreview.Finite)
        }
    }
    return ChannelFeatureReadModel(ChannelFeatureFence(binding, state.scene), directory, board, authoring, state.pending, state.failure, state.forecastFailure, board?.canNextTurn == true && owned != null,
        playbackMode = state.mode.takeIf { board != null })
}

private fun localPlayPlan(state: ChannelFeatureState, runtime: ChannelRuntimeReadState): ChannelLocalPlayPlan {
    val binding = state.binding ?: return ChannelLocalPlayPlan(null, "channel_authority_changed")
    if (!state.actionsReady()) return ChannelLocalPlayPlan(null, "channel_recovery_required")
    val document = state.selected ?: return ChannelLocalPlayPlan(null, "channel_target_unavailable")
    if (document.archived || document.unavailable) return ChannelLocalPlayPlan(null, "channel_target_unavailable")
    // This request enters Sync Play. A saved individual run on this or
    // another device cannot change the action or authorize a native command.
    if (document.access?.channel_progress == ChannelProgress.Shared)
        return ChannelLocalPlayPlan(ChannelLocalPlayAction.Together)
    val mode = state.mode ?: return ChannelLocalPlayPlan(null, "channel_mode_unavailable")
    if (mode.active_channel_id != null && mode.device_id != binding.deviceId) {
        val move = state.moveOffer?.takeIf { it.scene == state.scene && it.mode == mode }
        return ChannelLocalPlayPlan(ChannelLocalPlayAction.CheckOtherDevice, move = move)
    }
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
        if (active == null) return ChannelLocalPlayPlan(null, "channel_cross_kind_switch_unavailable")
        if ((active is ChannelDocument.Personal) != (document is ChannelDocument.Personal)) {
            // A cold client has no owned native sample to checkpoint. The target's typed
            // TakeOver atomically releases the saved source; a live local owner still needs capture.
            return if (runtime.ownedContext == null) ChannelLocalPlayPlan(ChannelLocalPlayAction.TakeOver)
                else ChannelLocalPlayPlan(null, "channel_cross_kind_switch_unavailable")
        }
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
