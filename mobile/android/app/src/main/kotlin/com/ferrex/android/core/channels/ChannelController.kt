package com.ferrex.android.core.channels

import kotlinx.coroutines.*
import kotlinx.coroutines.flow.*
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import kotlinx.serialization.decodeFromString
import kotlinx.serialization.json.*
import java.util.UUID

/** Retained feature owner. UI detachment cancels reads/polling, never an admitted mutation. */
internal class ChannelController(
    private val transport: ChannelTransport,
    private val pendingStore: ChannelPendingStore,
    private val scope: CoroutineScope,
    private val authorityCurrent: (ChannelBinding) -> Boolean,
    private val effects: ChannelEffects,
    private val playbackCurrent: (ChannelPlaybackContext) -> Boolean = { false },
    private val now: () -> Long = System::currentTimeMillis,
    private val beforeCommandPublication: (ChannelBinding, ChannelMutation, ChannelCommandResponse) -> Unit = { _, _, _ -> },
) : ChannelRuntimeSourcePort {
    private val lock = Any()
    internal data class Settlement(val operationId: String, val result: ChannelResult<Unit>)
    private val mutableSettlement = MutableStateFlow<Settlement?>(null)
    val settlement: StateFlow<Settlement?> = mutableSettlement.asStateFlow()
    private val mutableAwaitsServer = MutableStateFlow(false)
    /** What a channel plays next waits for a server that is away. */
    val awaitsServer: StateFlow<Boolean> = mutableAwaitsServer.asStateFlow()
    private val returned = MutableSharedFlow<Unit>(extraBufferCapacity = 1)
    private val mutableState = MutableStateFlow(ChannelFeatureState())
    val state: StateFlow<ChannelFeatureState> = mutableState.asStateFlow()
    private val sourceWrites = Mutex()
    private val mutableSourceOutcomes = MutableSharedFlow<ChannelSourceOutcome>(extraBufferCapacity = 4)
    override val sourceOutcomes: Flow<ChannelSourceOutcome> = mutableSourceOutcomes.asSharedFlow()
    private var liveSource: ChannelSourceAction? = null
    private var sceneSerial = 0L
    private var readSerial = 0L
    private var readJob: Job? = null
    private var directoryDeferred = false
    private val mutableFollowing = MutableStateFlow(ChannelFollowingReadState())
    val followingChanges: Flow<Unit> = mutableFollowing.map { Unit }
    private var followingSerial = 0L
    private var followingJob: Job? = null
    private var followingFlight: ChannelFollowingReadKey? = null
    private var followingDirty = false
    private val mutableHome = MutableStateFlow(ChannelHomeReadState())
    val homeChanges: Flow<Unit> = mutableHome.map { Unit }
    private var homeSerial = 0L
    private var homeJob: Job? = null
    private var homeFlight: ChannelHomeReadKey? = null
    private var homeDirty = false
    private var homeVisible = false
    private var standardKnown = false
    private var standardCapability: StandardDesktopChannelsCapabilityV1? = null
    private var pollJob: Job? = null
    private var mutationJob: Job? = null
    private var pendingOrigin: Submission? = null
    private var journal: JournalAdmission? = null
    private class JournalAdmission(val key: ChannelJournalScope) {
        var restored = false
        var restoreFailed = false
        var restoreJob: Job? = null
        var pending: ChannelPendingRecord? = null
        var settled: SettledOutcome? = null
    }
    private sealed interface SettledOutcome {
        data class Accepted(val binding: ChannelBinding, val submission: Submission, val value: ChannelMutationValue) : SettledOutcome
        data class Rejected(val error: ChannelFailure) : SettledOutcome
        data class SourceCanonical(val binding: ChannelBinding, val original: ChannelSourceAction) : SettledOutcome
    }
    private var retainedMode: ChannelMode? = null
    private val retainedSessions = mutableMapOf<String, ChannelSessionDocument>()
    // Player lineups can outlive a board and its polling job. Keep an
    // independently expiring forecast for presentation, never for a command.
    private data class Preview(val forecast: ChannelForecast, val received: Long)
    private val queuePreviews = mutableMapOf<String, Preview>()

    private fun retainSession(document: ChannelSessionDocument) {
        retainedSessions[document.channelId] = document
        retainPreview(document.channelId, (document as? ChannelSessionDocument.Personal)?.session?.future)
    }

    private fun retainPreview(id: String, value: ChannelForecast?) {
        val binding = mutableState.value.binding
        val session = (retainedSessions[id] as? ChannelSessionDocument.Personal)?.session
        if (binding == null || session == null || value == null || value.stale ||
            !validForecast(binding, value, session.definition_revision)) {
            queuePreviews.remove(id)
        } else {
            queuePreviews[id] = Preview(value, now())
        }
    }

    /** Use the board's later refresh if available. A timeout, failed
     * refresh or changed definition must not revive the nested preview. */
    fun queueSession(id: String): ChannelSessionDocument? = synchronized(lock) {
        val state = admittedState()
        if (state.binding == null) return@synchronized null
        val document = retainedSessions[id]
        if (document !is ChannelSessionDocument.Personal) return@synchronized document
        val session = document.session
        val definition = state.definitions.firstOrNull { it.id == id }
        val preview = queuePreviews[id]?.takeIf {
            (definition == null || definition.revision == it.forecast.definition_revision) &&
                now() - it.received in 0L until it.forecast.refresh_after_ms
        }?.forecast
        if (preview === session.future) return@synchronized document
        document.copy(session = session.copy(future = preview
            ?: session.future.copy(stale = true, turns = emptyList(), has_more = false)))
    }

    suspend fun refreshRuntime(channelId: String): ChannelResult<Unit> {
        val binding = admittedState().binding ?: return channelLocalFailure("channel_authority_changed")
        val capabilities = when (val result = transport.capabilities(binding)) { is ChannelResult.Success -> result.value; is ChannelResult.Failure -> return result }
        val negotiation = capabilities.negotiation()
        val mode = when (val result = transport.mode(binding, negotiation)) { is ChannelResult.Success -> result.value; is ChannelResult.Failure -> return result }
        val definition = when (val result = transport.definition(binding, channelId, negotiation)) { is ChannelResult.Success -> result.value; is ChannelResult.Failure -> return result }
        val session = when (val result = transport.session(binding, channelId, negotiation)) { is ChannelResult.Success -> result.value; is ChannelResult.Failure -> return result }
        if (!validMode(mode.mode) || !validDefinition(definition) || !validSession(session) || definition.id != channelId || session.channelId != channelId)
            return ChannelResult.Failure(ChannelFailure("channel_response_invalid", null, ChannelDelivery.ReadOnly))
        return synchronized(lock) {
            if (!current(binding)) return@synchronized channelLocalFailure("channel_authority_changed")
            if ((retainedMode?.revision ?: -1) <= mode.mode.revision) retainedMode = mode.mode
            mode.sessions.forEach { if ((retainedSessions[it.channelId]?.revision ?: -1) <= it.revision) retainSession(it) }
            if ((retainedSessions[channelId]?.revision ?: -1) <= session.revision) retainSession(session)
            change { it.copy(capabilities = capabilities, mode = retainedMode,
                definitions = it.definitions.filterNot { d -> d.id == channelId } + definition,
                selected = if (it.scene.channelId == channelId) definition else it.selected,
                session = if (it.scene.channelId == channelId) retainedSessions[channelId] else it.session) }
            ChannelResult.Success(Unit)
        }
    }
    /** Only project sessions supplied for this grant's live directory. Never borrow another account's cursor. */
    fun guideSessions(state: ChannelFeatureState): Map<String, ChannelSessionDocument> = synchronized(lock) {
        if (state !== admittedState() || state.binding == null) emptyMap() else retainedSessions.toMap()
    }
    fun retainedSession(channelId: String): ChannelSessionDocument? = synchronized(lock) { retainedSessions[channelId] }
    fun retainedDefinition(channelId: String): ChannelDocument? = synchronized(lock) { mutableState.value.definitions.find { it.id == channelId } }

    private val delivered = linkedSetOf<String>()
    private val cancelledRemote = linkedSetOf<String>()
    fun cancelRemoteCommand(commandId: String) = synchronized(lock) {
        // The binding retains at most64 live/cached operations and forgets only unreachable terminal work.
        // Never evict cancellation independently of that owner: a metadata callback can outlive HTTP.
        cancelledRemote += commandId
    }
    fun forgetRemoteCommand(commandId: String) = synchronized(lock) { cancelledRemote.remove(commandId) }
    fun remotePlaybackAllowed(commandId: String): Boolean = synchronized(lock) { commandId !in cancelledRemote }

    private data class Fence(val binding: ChannelBinding, val scene: ChannelScene, val read: Long)
    private data class Submission(val record: ChannelPendingRecord, val scene: ChannelScene, val admission: JournalAdmission,
        val runtime: ChannelPlaybackContext? = null, val livePlaybackIntent: Boolean = true, val startPaused: () -> Boolean = { false }, val remoteOrigin: Boolean = false,
        val sourceContinuation: SourceContinuation? = null, val nativeContinuationCurrent: () -> Boolean = { true })
    private data class SourceContinuation(val original: ChannelSourceAction, val current: () -> Boolean)

    override fun sourceRecovery(): ChannelSourceAction? = synchronized(lock) {
        val s = admittedState(); val record = s.pending ?: return null
        if (!s.recoveryRestored || record.scope != s.binding?.let(ChannelJournalScope::from) || record.source == null || !validSourceAdmission(record)) return null
        ChannelSourceAction(record) // Cold/read recovery never recreates the live capture or first decision.
    }
    override suspend fun captureSource(context: ChannelPlaybackContext, sample: ChannelSourceSample, purpose: ChannelSourcePurpose,
        operationId: String): ChannelResult<ChannelSourceAction> = sourceWrites.withLock {
        val pair = synchronized(lock) {
            val s = admittedState(); val binding = context.binding; val admission = journal
            val cap = s.capabilities; val mode = retainedMode
            if (admission == null || !s.recoveryRestored || !current(binding) || s.sending || mutationJob?.isActive == true ||
                cap?.finiteSupported != true || mode == null || !playbackCurrent(context) || runCatching { channelUuid(operationId) }.isFailure)
                return@withLock channelLocalFailure("channel_source_capture_unavailable")
            val existing = admission.pending
            if (existing == null && purpose == ChannelSourcePurpose.SkipTurn &&
                (context !is ChannelPlaybackContext.Personal || context.modeRevision != mode.revision ||
                    context.sessionRevision != retainedSessions[context.ticket.ticket.channel_id]?.revision))
                return@withLock channelLocalFailure("channel_source_context_cas_mismatch")
            val mutation = sourceMutation(context, sample, purpose, cap, mode, existing?.mutation?.operationId ?: UUID.randomUUID().toString())
                ?: return@withLock channelLocalFailure("channel_source_sample_stale")
            if (existing != null) {
                val sameCommand = when (mutation.kind) {
                    ChannelMutationKind.FiniteCommand -> existing.mutation.kind == mutation.kind &&
                        channelRequestJson.decodeFromString<FiniteCommandRequest>(existing.mutation.body).command == channelRequestJson.decodeFromString<FiniteCommandRequest>(mutation.body).command
                    ChannelMutationKind.PersonalCommand -> existing.mutation.kind == mutation.kind &&
                        channelRequestJson.decodeFromString<PersonalCommandRequest>(existing.mutation.body).command == channelRequestJson.decodeFromString<PersonalCommandRequest>(mutation.body).command
                    else -> false
                }
                val existingSource = existing.source
                if (existingSource == null || existingSource.purpose != purpose || existingSource.operationId != operationId || !sameCommand || liveSource?.context != context)
                    return@withLock channelLocalFailure("channel_source_original_pending")
                admission to existing
            } else {
                val record = ChannelPendingRecord(ChannelJournalScope.from(binding), binding.policyRevision, binding.corpusRevision, mutation,
                    source = ChannelSourceAdmission(purpose, operationId))
                if (!validSourceAdmission(record)) return@withLock channelLocalFailure("channel_source_sample_invalid")
                readJob?.cancel(); readSerial++
                admission.pending = record; admission.settled = null; liveSource = ChannelSourceAction(record, context)
                publishJournal(admission)
                admission to record
            }
        }
        if (!forceSourceRecord(pair.first, pair.second)) return@withLock sourceStorageFailure(pair.second)
        synchronized(lock) {
            if (journal !== pair.first || !current(context.binding)) return@withLock channelLocalFailure("channel_source_authority_changed")
            change { it.copy(failure = null) }; publishJournal(pair.first)
            ChannelResult.Success(requireNotNull(liveSource))
        }
    }
    private fun sourceMutation(context: ChannelPlaybackContext, sample: ChannelSourceSample, purpose: ChannelSourcePurpose,
        cap: ChannelCapabilities, mode: ChannelMode, commandId: String): ChannelMutation? {
        val ticket = when (context) { is ChannelPlaybackContext.Finite -> context.ticket; is ChannelPlaybackContext.Personal -> context.ticket.ticket }
        if (mode.active_channel_id != ticket.channel_id || mode.device_id != context.binding.deviceId || mode.generation != ticket.server_generation) return null
        return when (context) {
            is ChannelPlaybackContext.Finite -> {
                val observation = (sample as? ChannelSourceSample.Finite)?.observation ?: return null
                val session = (retainedSessions[ticket.channel_id] as? ChannelSessionDocument.Finite)?.session ?: return null
                if (session.ticket != context.ticket || observation.ticket != context.ticket) return null
                val command = when (purpose) {
                    ChannelSourcePurpose.Eof -> FiniteCommand.Advance(context.ticket, FiniteAdvanceReason.Eof, observation)
                    ChannelSourcePurpose.Checkpoint -> FiniteCommand.Checkpoint(observation)
                    ChannelSourcePurpose.SkipTurn -> return null // Finite Next stays the genuine Checkpoint plus Services UserSkip.
                }
                val definition = mutableState.value.selected?.takeIf { it.id == ticket.channel_id }?.revision ?: session.lineup.definition_revision
                ChannelMutation.finite(ticket.channel_id, FiniteCommandRequest(commandId, mode.revision, session.revision, definition, context.binding.deviceId, command), cap.negotiation())
            }
            is ChannelPlaybackContext.Personal -> {
                if (!cap.personalSupported) return null
                val observation = (sample as? ChannelSourceSample.Personal)?.observation ?: return null
                val session = (retainedSessions[ticket.channel_id] as? ChannelSessionDocument.Personal)?.session ?: return null
                if (session.ticket != context.ticket || observation.ticket != context.ticket) return null
                val command = when (purpose) {
                    ChannelSourcePurpose.Eof -> PersonalCommand.CompleteItem(context.ticket, observation)
                    ChannelSourcePurpose.Checkpoint -> PersonalCommand.Checkpoint(observation)
                    ChannelSourcePurpose.SkipTurn -> PersonalCommand.SkipTurn(context.ticket, observation)
                }
                val definition = mutableState.value.selected?.takeIf { it.id == ticket.channel_id }?.revision ?: session.definition_revision
                ChannelMutation.personal(ticket.channel_id, PersonalCommandRequest(commandId, mode.revision, session.revision, definition, context.binding.deviceId, command), cap.negotiation())
            }
        }
    }
    private fun sourceEntry(original: ChannelSourceAction): Pair<JournalAdmission, ChannelPendingRecord>? {
        val s = admittedState(); val admission = journal ?: return null; val record = admission.pending ?: return null
        val source = record.source ?: return null
        if (!s.recoveryRestored || s.binding?.let(ChannelJournalScope::from) != record.scope || original.key != ChannelSourceOperationKey(record.scope, record.mutation.operationId) ||
            original.mutation.body != record.mutation.body || original.mutation.kind != record.mutation.kind || original.mutation.channelId != record.mutation.channelId ||
            original.mutation.negotiation != record.mutation.negotiation || !validSourceAdmission(original.record) ||
            original.source.operationId != source.operationId || original.source.purpose != source.purpose || !validSourceAdmission(record)) return null
        return admission to record
    }
    private suspend fun forceSourceRecord(admission: JournalAdmission, record: ChannelPendingRecord): Boolean {
        return try { withContext(NonCancellable) { pendingStore.write(record) }; true }
        catch (cancelled: CancellationException) { throw cancelled }
        catch (_: Exception) { persistenceFailure(admission); false }
    }
    private fun sourceStorageFailure(record: ChannelPendingRecord) = ChannelResult.Failure(ChannelFailure("channel_recovery_store_unavailable", null,
        if (record.hadUncertainDelivery) ChannelDelivery.Uncertain else ChannelDelivery.NotDispatched, record.mutation.operationId))
    override suspend fun forceSourceDispatched(original: ChannelSourceAction): ChannelResult<Unit> = sourceWrites.withLock {
        val pair = synchronized(lock) {
            val (admission, previous) = sourceEntry(original) ?: return@withLock channelLocalFailure("channel_source_original_unavailable")
            val source = previous.source!!
            if (source.phase !in setOf(ChannelSourcePhase.Captured, ChannelSourcePhase.External) ||
                (source.phase == ChannelSourcePhase.Captured && liveSource !== original) || sBindingChanged(original, previous))
                return@withLock channelLocalFailure("channel_source_dispatch_unavailable")
            val record = previous.copy(hadUncertainDelivery = true, source = source.copy(phase = ChannelSourcePhase.External))
            admission.pending = record; publishJournal(admission)
            admission to record
        }
        if (!forceSourceRecord(pair.first, pair.second)) return@withLock sourceStorageFailure(pair.second)
        synchronized(lock) {
            if (sourceEntry(original)?.first !== pair.first || sBindingChanged(original, pair.second)) channelLocalFailure("channel_source_authority_changed")
            else ChannelResult.Success(Unit)
        }
    }
    private fun sBindingChanged(original: ChannelSourceAction, record: ChannelPendingRecord): Boolean {
        val binding = admittedState().binding ?: return true
        return record.policyRevision != binding.policyRevision || record.corpusRevision != binding.corpusRevision ||
            (original.context != null && original.context.binding != binding)
    }
    override suspend fun delegateSourceEof(original: ChannelSourceAction, firstDecisionJson: String,
        claimNormalOwner: (String) -> Boolean, stillSourceCurrent: () -> Boolean): ChannelResult<Unit> = sourceWrites.withLock {
        val triple = synchronized(lock) {
            val (admission, previous) = sourceEntry(original) ?: return@withLock channelLocalFailure("channel_source_original_unavailable")
            val source = previous.source!!; val binding = admittedState().binding ?: return@withLock channelLocalFailure("channel_source_authority_changed")
            if (liveSource !== original || source.purpose !in setOf(ChannelSourcePurpose.Eof, ChannelSourcePurpose.Checkpoint) || source.phase != ChannelSourcePhase.External || sBindingChanged(original, previous) ||
                !validNormalSourceDecision(source, firstDecisionJson) || !runCatching(stillSourceCurrent).getOrDefault(false) ||
                !runCatching { claimNormalOwner(original.identifiedObservationJson) }.getOrDefault(false))
                return@withLock channelLocalFailure("channel_source_first_decision_unavailable")
            val record = previous.copy(source = source.copy(phase = ChannelSourcePhase.NormalDelegated, normalDecisionJson = firstDecisionJson))
            admission.pending = record; publishJournal(admission)
            Triple(admission, record, binding)
        }
        if (!forceSourceRecord(triple.first, triple.second)) return@withLock sourceStorageFailure(triple.second)
        synchronized(lock) {
            if (journal !== triple.first || !current(triple.third)) return@withLock channelLocalFailure("channel_source_authority_changed")
            val submission = Submission(triple.second, mutableState.value.scene, triple.first, livePlaybackIntent = false,
                sourceContinuation = SourceContinuation(original, stillSourceCurrent))
            pendingOrigin = submission; change { it.copy(sending = true, failure = null) }
            launchMutation(triple.third, submission)
            ChannelResult.Success(Unit) // Local admission only; original SDK ACK supplies the normal outcome.
        }
    }
    override suspend fun acceptCanonicalSource(original: ChannelSourceAction, factJson: String,
        validateActualReceipt: (ChannelSourceAction, String) -> Boolean): ChannelResult<Unit> = sourceWrites.withLock {
        val pair = synchronized(lock) {
            val (admission, previous) = sourceEntry(original) ?: return@withLock channelLocalFailure("channel_source_original_unavailable")
            val source = previous.source!!; val binding = admittedState().binding ?: return@withLock channelLocalFailure("channel_source_authority_changed")
            if (source.phase == ChannelSourcePhase.Captured || mutableState.value.sending || mutationJob?.isActive == true || !validSourceFact(source, factJson) ||
                !runCatching { validateActualReceipt(original, factJson) }.getOrDefault(false)) return@withLock channelLocalFailure("channel_source_receipt_unconfirmed")
            val record = if (source.phase == ChannelSourcePhase.Canonical) previous else previous.copy(source = source.copy(phase = ChannelSourcePhase.Canonical, canonicalFactJson = factJson))
            admission.pending = record; admission.settled = SettledOutcome.SourceCanonical(binding, original); publishJournal(admission, sending = true)
            admission to record
        }
        clearSettlement(pair.first, pair.second, requireNotNull(pair.first.settled))
        if (pair.first.pending == null) ChannelResult.Success(Unit) else sourceStorageFailure(pair.second)
    }

    fun admittedState(): ChannelFeatureState = synchronized(lock) {
        mutableState.value.takeIf { it.binding?.let(::current) == true } ?: ChannelFeatureState()
    }
    fun admittedHomeSummaries(): ChannelHomeReadState = synchronized(lock) {
        mutableHome.value.takeIf { it.key?.binding?.let(::current) == true } ?: ChannelHomeReadState()
    }
    /** Explicit Home IDs from its existing owner. These reads never select/create/start a channel. */
    fun loadHomeSummaries(binding: ChannelBinding, channelIds: List<String>, refresh: Boolean = false): Boolean = synchronized(lock) {
        val request = HomeChannelSummariesRequestV1(channel_ids = channelIds.toList())
        if (!current(binding) || !validHomeSummaryRequest(request)) return false
        val old = mutableHome.value
        val same = old.key?.binding == binding && old.key.channelIds == request.channel_ids
        if (same && homeVisible && homeFlight != null) {
            if (refresh) { homeDirty = true; mutableHome.value = old.copy(fresh = false) }
            return true
        }
        if (same && homeVisible && old.fresh && !refresh) return true
        // The shelf is measured after Resume on a cold Home. If all pending
        // identities remain visible, extend the target without cancelling the
        // first read. The flight keeps its original key until its reply arrives.
        if (!refresh && homeVisible && homeFlight != null && old.key?.binding == binding &&
            request.channel_ids.containsAll(old.key.channelIds)) {
            homeSerial = Math.addExact(homeSerial, 1)
            mutableHome.value = old.copy(key = ChannelHomeReadKey(binding, homeSerial, request.channel_ids))
            return true
        }
        // A viewport shift does not change the owner or the Home snapshot.
        // Keep successful cards in the intersection and retry unavailable IDs.
        val reusable = old.summaries?.takeIf { homeVisible && !refresh && old.fresh && old.key?.binding == binding }
        val retained = reusable?.cards.orEmpty().filter { it.channel_id in request.channel_ids }
        val cached = reusable?.takeIf { retained.isNotEmpty() }?.copy(cards = retained, unavailable_channel_ids = emptyList())
        val known = retained.mapTo(hashSetOf()) { it.channel_id }
        val missing = request.copy(channel_ids = request.channel_ids.filterNot(known::contains))
        homeJob?.cancel(); homeVisible = true; homeDirty = false; homeSerial = Math.addExact(homeSerial, 1)
        val first = ChannelHomeReadKey(binding, homeSerial, request.channel_ids)
        if (cached != null && missing.channel_ids.isEmpty()) {
            homeFlight = null; homeJob = null
            mutableHome.value = ChannelHomeReadState(first, supported = true, fresh = true, summaries = cached)
            return true
        }
        homeFlight = first
        mutableHome.value = ChannelHomeReadState(first, loading = true, summaries = cached ?: old.summaries.takeIf { same },
            supported = cached?.let { true }, fresh = cached != null)
        homeJob = scope.launch {
            var key = first; var refreshDescriptor = refresh
            var partial = cached
            var pending = missing
            fun remaining(target: ChannelHomeReadKey): HomeChannelSummariesRequestV1 {
                val done = partial?.let { it.cards.map { card -> card.channel_id } + it.unavailable_channel_ids }.orEmpty()
                return request.copy(channel_ids = target.channelIds.filterNot(done::contains))
            }
            while (true) {
                val primary = state.first { it.binding != binding || it.capabilities != null ||
                    (it.status == ChannelFeatureStatus.Failed && it.failure?.delivery == ChannelDelivery.ReadOnly) }.capabilities
                if (!synchronized(lock) { matchesHome(key) }) return@launch
                val result: ChannelResult<HomeChannelSummariesV1?> = if (primary?.personalSupported != true || !primary.collectionSupported) ChannelResult.Success(null)
                else try {
                    val descriptor = synchronized(lock) { if (standardKnown && !refreshDescriptor) true to standardCapability else false to null }
                    val descriptorResult = if (descriptor.first) ChannelResult.Success(descriptor.second) else transport.standardDesktopCapabilities(binding)
                    when (descriptorResult) {
                        is ChannelResult.Failure -> descriptorResult
                        is ChannelResult.Success -> {
                            synchronized(lock) {
                                if (!matchesHome(key)) return@launch
                                standardKnown = true; standardCapability = descriptorResult.value
                                pending = remaining(requireNotNull(mutableHome.value.key))
                            }
                            if (descriptorResult.value?.version != 1 || descriptorResult.value.home_summaries_version != 1) ChannelResult.Success(null)
                            else transport.homeSummaries(binding, pending, primary.negotiation())
                        }
                    }
                } catch (cancelled: CancellationException) { throw cancelled }
                catch (_: Exception) { ChannelResult.Failure(ChannelFailure("channel_home_read_unavailable", null, ChannelDelivery.ReadOnly)) }
                val next = synchronized(lock) {
                    if (!matchesHome(key)) return@launch
                    val reply = (result as? ChannelResult.Success)?.value
                    val target = requireNotNull(mutableHome.value.key)
                    val retained = partial
                    val valid = reply?.takeIf { validHomeSummaries(pending, it) }
                    // Never combine cards across a mode switch or a refresh.
                    if (homeDirty || (retained != null && valid != null && retained.mode != valid.mode)) {
                        partial = null
                        homeDirty = false; homeSerial = Math.addExact(homeSerial, 1)
                        target.copy(generation = homeSerial).also {
                            homeFlight = it; mutableHome.value = mutableHome.value.copy(key = it, fresh = false, loading = true, failure = null)
                        }
                    } else if (valid != null) {
                        partial = if (retained == null) valid else valid.copy(
                            cards = retained.cards + valid.cards,
                            unavailable_channel_ids = retained.unavailable_channel_ids + valid.unavailable_channel_ids)
                        val more = remaining(target).channel_ids.isNotEmpty()
                        homeFlight = target.takeIf { more }
                        mutableHome.value = ChannelHomeReadState(target, loading = more, supported = true, fresh = true, summaries = partial)
                        homeFlight
                    } else {
                        homeFlight = null
                        val oldState = mutableHome.value
                        mutableHome.value = when (result) {
                            is ChannelResult.Success -> when {
                                result.value == null -> ChannelHomeReadState(target, supported = false, fresh = true)
                                else -> oldState.copy(loading = false, fresh = false, failure = ChannelFailure("channel_home_response_invalid", null, ChannelDelivery.ReadOnly))
                            }
                            is ChannelResult.Failure -> oldState.copy(loading = false, fresh = false, failure = result.error,
                                summaries = oldState.summaries.takeUnless { result.error.httpStatus in setOf(401, 403) })
                        }
                        null
                    }
                } ?: return@launch
                key = next; refreshDescriptor = false
            }
        }
        true
    }
    private fun matchesHome(key: ChannelHomeReadKey) = homeVisible && current(key.binding) && homeFlight == key &&
        mutableHome.value.key?.let { it.binding == key.binding && it.channelIds.containsAll(key.channelIds) } == true
    fun hideHomeSummaries(expected: ChannelHomeReadKey): Boolean = synchronized(lock) {
        if (!current(expected.binding) || mutableHome.value.key != expected) return false
        homeVisible = false; homeJob?.cancel(); homeFlight = null; homeDirty = false
        mutableHome.value = mutableHome.value.copy(loading = false, fresh = false); true
    }
    fun admittedFollowing(): ChannelFollowingReadState = synchronized(lock) {
        mutableFollowing.value.takeIf { it.key?.binding?.let(::current) == true } ?: ChannelFollowingReadState()
    }
    /** Detail/foreground reads share this owner without changing the channel scene or journal. */
    fun loadFollowing(binding: ChannelBinding, refresh: Boolean = false): Boolean = synchronized(lock) {
        val s = admittedState()
        if (!current(binding) || s.capabilities?.personalSupported != true || s.capabilities.personal_channels?.follow != true) return false
        readFollowing(binding, refresh); true
    }
    fun followControl(target: ChannelFollowTarget): ChannelFollowReadModel = synchronized(lock) {
        val s = admittedState()
        val pending = s.pending?.mutation?.takeIf { it.kind == ChannelMutationKind.Follow && it.followTarget?.canonicalSeriesKey == target.canonicalSeriesKey }
        val canRetry = s.binding?.let { binding ->
            pending != null && s.recoveryRestored && !s.sending && mutationJob?.isActive != true && s.pending!!.scope == ChannelJournalScope.from(binding) &&
                (journal?.settled != null || (s.pending.policyRevision == binding.policyRevision && s.pending.corpusRevision == binding.corpusRevision &&
                    s.capabilities?.personalSupported == true && s.capabilities.personal_channels?.follow == true))
        } == true
        channelFollowReadModel(s, admittedFollowing(), target, canRetry)
    }
    fun submitFollow(expected: ChannelFollowingReadKey, target: ChannelFollowTarget): ChannelFollowOperationKey? = synchronized(lock) {
        val s = admittedState(); val model = followControl(target)
        if (!current(expected.binding) || model.readKey != expected || !model.canFollow) return null
        val command = ChannelMutation.follow(target, s.capabilities!!.negotiation())
        if (!submit(expected.binding, command)) return null
        ChannelFollowOperationKey(expected.binding, command.operationId)
    }
    fun retryFollow(expected: ChannelFollowOperationKey): Boolean = synchronized(lock) {
        val s = admittedState(); val pending = s.pending?.mutation ?: return false
        if (!current(expected.binding) || pending.kind != ChannelMutationKind.Follow || pending.operationId != expected.operationId) return false
        retryPending()
    }
    private fun readFollowing(binding: ChannelBinding, refresh: Boolean) {
        val previous = mutableFollowing.value
        if (!refresh && previous.key?.binding == binding && previous.fresh) return
        if (followingFlight?.binding == binding) {
            if (refresh) { followingDirty = true; mutableFollowing.value = previous.copy(fresh = false) }
            return
        }
        val negotiation = mutableState.value.capabilities?.takeIf { it.personalSupported }?.negotiation() ?: return
        followingSerial = Math.addExact(followingSerial, 1)
        val first = ChannelFollowingReadKey(binding, followingSerial)
        followingFlight = first; followingDirty = false
        mutableFollowing.value = ChannelFollowingReadState(first, previous.members.takeIf { previous.key?.binding == binding }.orEmpty(), loading = true)
        followingJob = scope.launch {
            var key = first
            while (true) {
                val result = try { transport.following(binding, negotiation) }
                catch (cancelled: CancellationException) {
                    synchronized(lock) {
                        if (followingFlight == key) { followingFlight = null; followingDirty = false; mutableFollowing.value = mutableFollowing.value.copy(loading = false, fresh = false) }
                    }
                    throw cancelled
                }
                catch (_: Exception) { ChannelResult.Failure(ChannelFailure("channel_following_read_unavailable", null, ChannelDelivery.ReadOnly)) }
                val next = synchronized(lock) {
                    if (followingFlight != key || !current(binding)) return@launch
                    if (followingDirty) {
                        // A request begun before ACK/invalidation cannot assert membership afterwards.
                        followingDirty = false; followingSerial = Math.addExact(followingSerial, 1)
                        ChannelFollowingReadKey(binding, followingSerial).also {
                            followingFlight = it; mutableFollowing.value = mutableFollowing.value.copy(key = it, fresh = false, loading = true, failure = null)
                        }
                    } else {
                        followingFlight = null
                        mutableFollowing.value = when (result) {
                            is ChannelResult.Success -> if (validFollowingResponse(result.value)) ChannelFollowingReadState(key, result.value.members.toList(), fresh = true)
                                else mutableFollowing.value.copy(loading = false, fresh = false, failure = ChannelFailure("channel_following_response_invalid", null, ChannelDelivery.ReadOnly))
                            is ChannelResult.Failure -> mutableFollowing.value.copy(loading = false, fresh = false, failure = result.error)
                        }
                        null
                    }
                } ?: return@launch
                key = next
            }
        }
    }
    /** Fence an already issued first Services Prepared against actual facts. Never creates/executes a load.
     * Runtime must still own its original fresh permit and actual native allocation in its ONE journal.
     */
    suspend fun admitPrepared(issued: ChannelPreparedPlayback): ChannelResult<ChannelPreparedPlayback> {
        if (runCatching { issued.validate() }.isFailure) return channelLocalFailure("channel_prepared_invalid")
        val context = issued.context; val binding = context.binding
        val negotiation = synchronized(lock) {
            val s = admittedState(); val cap = s.capabilities
            if (!current(binding) || !s.recoveryRestored || s.pending != null || s.sending || mutationJob?.isActive == true || s.failure != null ||
                cap?.finiteSupported != true || (context is ChannelPlaybackContext.Personal && !cap.personalSupported)) null else cap.negotiation()
        } ?: return channelLocalFailure("channel_prepared_admission_unavailable")
        val result = try { transport.mode(binding, negotiation) }
        catch (cancelled: CancellationException) { throw cancelled }
        catch (_: Exception) { return ChannelResult.Failure(ChannelFailure("channel_prepared_read_unavailable", null, ChannelDelivery.ReadOnly)) }
        if (result is ChannelResult.Failure) return result
        val facts = (result as ChannelResult.Success).value
        val session = facts.sessions.singleOrNull { it.channelId == issued.channelId }
            ?: return ChannelResult.Failure(ChannelFailure("channel_prepared_session_unavailable", null, ChannelDelivery.ReadOnly))
        return synchronized(lock) {
            val s = admittedState()
            if (!current(binding) || !s.recoveryRestored || s.pending != null || s.sending || mutationJob?.isActive == true || s.failure != null ||
                s.capabilities?.negotiation() != negotiation || (retainedMode?.revision ?: -1) > context.modeRevision ||
                (retainedSessions[issued.channelId]?.revision ?: -1) > context.sessionRevision || !validPreparedFacts(issued, facts, session))
                return@synchronized ChannelResult.Failure(ChannelFailure("channel_prepared_stale", null, ChannelDelivery.ReadOnly))
            retainedMode = facts.mode; retainSession(session)
            change { it.copy(mode = facts.mode, session = if (it.scene.channelId == issued.channelId) session else it.session, status = readyStatus(it.copy(mode = facts.mode))) }
            ChannelResult.Success(issued) // Preserve the exact initial seed/hint, with no effects callback.
        }
    }
    fun preparedCurrent(issued: ChannelPreparedPlayback): Boolean = synchronized(lock) {
        val s = admittedState(); val mode = retainedMode ?: return false; val session = retainedSessions[issued.channelId] ?: return false
        current(issued.context.binding) && s.recoveryRestored && s.pending == null && !s.sending && mutationJob?.isActive != true && s.failure == null && s.capabilities?.finiteSupported == true &&
            (issued.context !is ChannelPlaybackContext.Personal || s.capabilities.personalSupported) &&
            validPreparedFacts(issued, ChannelModeResponse(mode, listOf(session)), session)
    }
    /** Read-only fence for a delayed local metadata preparation after an acknowledged directive. */
    fun isIssuedPlaybackCurrent(context: ChannelPlaybackContext): Boolean = synchronized(lock) {
        val ticket = when (context) {
            is ChannelPlaybackContext.Finite -> context.ticket
            is ChannelPlaybackContext.Personal -> context.ticket.ticket
        }
        val mode = retainedMode ?: return false
        val session = retainedSessions[ticket.channel_id] ?: return false
        current(context.binding) && mode.revision >= context.modeRevision &&
            mode.active_channel_id == ticket.channel_id && mode.device_id == context.binding.deviceId &&
            mode.generation == ticket.server_generation && session.revision >= context.sessionRevision &&
            when (context) {
                is ChannelPlaybackContext.Finite -> (session as? ChannelSessionDocument.Finite)?.session?.ticket == context.ticket
                is ChannelPlaybackContext.Personal -> (session as? ChannelSessionDocument.Personal)?.session?.ticket == context.ticket
            }
    }
    private fun current(binding: ChannelBinding) = mutableState.value.binding == binding && authorityCurrent(binding)
    private fun accepts(fence: Fence) = current(fence.binding) && mutableState.value.scene == fence.scene && readSerial == fence.read
    private fun change(transform: (ChannelFeatureState) -> ChannelFeatureState) { mutableState.value = transform(mutableState.value) }
    private fun fail(code: String, delivery: ChannelDelivery = ChannelDelivery.NotDispatched) {
        change { it.copy(failure = ChannelFailure(code, null, delivery), status = if (it.pending != null) ChannelFeatureStatus.RecoveryRequired else ChannelFeatureStatus.Failed) }
    }
    private fun readyStatus(state: ChannelFeatureState): ChannelFeatureStatus = when {
        !state.recoveryRestored -> if (journal?.restoreFailed == true) ChannelFeatureStatus.RecoveryRequired else ChannelFeatureStatus.Loading
        state.pending != null -> ChannelFeatureStatus.RecoveryRequired
        state.failure != null -> ChannelFeatureStatus.Failed
        state.capabilities?.finiteSupported == false -> ChannelFeatureStatus.Unsupported
        retainedMode == null -> ChannelFeatureStatus.Loading
        state.scene.surface == ChannelSurface.TurnBoard && (state.selected?.id != state.scene.channelId || state.session?.channelId != state.scene.channelId) -> ChannelFeatureStatus.Loading
        else -> ChannelFeatureStatus.Ready
    }
    private fun publishJournal(admission: JournalAdmission, sending: Boolean? = null) {
        val binding = mutableState.value.binding ?: return
        if (journal !== admission || !current(binding)) return
        change { old ->
            val next = old.copy(pending = admission.pending, recoveryRestored = admission.restored, sending = sending ?: old.sending)
            next.copy(status = readyStatus(next))
        }
    }
    /** Recovery belongs to the journal scope; scene cancellation cannot cancel or hide it. */
    private fun restoreJournal(binding: ChannelBinding) {
        val admission = journal ?: return
        if (admission.key != ChannelJournalScope.from(binding) || admission.restored || admission.restoreJob?.isActive == true) return
        admission.restoreFailed = false
        admission.restoreJob = scope.launch {
            val pending = try { pendingStore.read(admission.key) }
            catch (cancelled: CancellationException) { throw cancelled }
            catch (_: Exception) {
                synchronized(lock) {
                    admission.restoreFailed = true
                    if (journal === admission) {
                        publishJournal(admission)
                        mutableState.value.binding?.takeIf(::current)?.let {
                            change { state -> state.copy(failure = ChannelFailure("channel_recovery_store_unavailable", null, ChannelDelivery.NotDispatched), status = ChannelFeatureStatus.RecoveryRequired) }
                        }
                    }
                }; return@launch
            }
            synchronized(lock) {
                // No mutation is admitted until this completes. Preserve any known same-scope outcome.
                if (admission.pending == null) admission.pending = pending
                else if (pending?.mutation?.operationId == admission.pending?.mutation?.operationId && pending?.hadUncertainDelivery == true) {
                    admission.pending = admission.pending!!.copy(hadUncertainDelivery = true)
                }
                admission.restored = true; admission.restoreFailed = false
                if (journal === admission) {
                    if (mutableState.value.failure?.code == "channel_recovery_store_unavailable") change { it.copy(failure = null) }
                    publishJournal(admission)
                }
            }
            if (pending != null) {
                // Restart recovery reads current state before any same-ID retry.
                yield()
                retryPending()
            }
        }
    }
    fun bind(next: ChannelBinding?, deferDirectory: Boolean = false) = synchronized(lock) {
        val admitted = next?.takeIf { runCatching { it.validate(); authorityCurrent(it) }.getOrDefault(false) }
        if (admitted == mutableState.value.binding) return@synchronized
        readJob?.cancel(); pollJob?.cancel(); followingJob?.cancel(); followingFlight = null; followingDirty = false
        homeJob?.cancel(); homeFlight = null; homeDirty = false; homeVisible = false
        mutableHome.value = ChannelHomeReadState(); standardKnown = false; standardCapability = null
        mutableFollowing.value = ChannelFollowingReadState(); sceneSerial++; readSerial++
        retainedMode = null; retainedSessions.clear(); queuePreviews.clear(); delivered.clear(); pendingOrigin = null; liveSource = null
        val key = admitted?.let(ChannelJournalScope::from)
        if (journal?.key != key) { journal?.restoreJob?.cancel(); journal = key?.let(::JournalAdmission) }
        mutableState.value = ChannelFeatureState(binding = admitted, scene = ChannelScene(sceneSerial, ChannelSurface.Directory),
            pending = journal?.pending, recoveryRestored = journal?.restored == true,
            status = if (admitted == null) ChannelFeatureStatus.Detached else ChannelFeatureStatus.Loading)
        if (admitted != null) {
            restoreJournal(admitted); reload(capabilitiesOnly = deferDirectory && journal?.pending == null)
            if (journal?.restored == true && journal?.pending != null) scope.launch { yield(); retryPending() }
        }
    }
    /** Restored TV destinations can become visible without a navigation action. */
    fun ensureDirectory(binding: ChannelBinding) = synchronized(lock) {
        if (directoryDeferred && current(binding) && mutableState.value.scene.surface == ChannelSurface.Directory) reload()
    }
    fun showDirectory() = synchronized(lock) {
        val s = admittedState(); if (s.binding == null) return@synchronized
        sceneSerial++; change { it.copy(scene = ChannelScene(sceneSerial, ChannelSurface.Directory), selected = null, session = null, forecast = null, forecastFailure = null) }
        pollJob?.cancel(); reload()
    }
    fun open(channelId: String) = synchronized(lock) {
        if (runCatching { channelUuid(channelId) }.isFailure || admittedState().binding == null) return@synchronized
        sceneSerial++; pollJob?.cancel()
        change { it.copy(scene = ChannelScene(sceneSerial, ChannelSurface.TurnBoard, channelId), selected = it.definitions.find { d -> d.id == channelId },
            session = retainedSessions[channelId], forecast = null, forecastFailure = null, preview = null, status = ChannelFeatureStatus.Loading, failure = null) }
        reload()
    }
    fun reload(readJournal: Boolean = false, directoryVisit: Boolean = false, capabilitiesOnly: Boolean = false) = synchronized(lock) {
        val s = admittedState(); val binding = s.binding ?: return@synchronized
        // The compatibility flag may request a failed restore retry; an admitted scope is not rescanned.
        if (readJournal || !s.recoveryRestored) restoreJournal(binding)
        directoryDeferred = capabilitiesOnly
        readJob?.cancel(); readSerial++; val fence = Fence(binding, s.scene, readSerial)
        readJob = scope.launch {
            if (!synchronized(lock) { accepts(fence) }) return@launch
            if (directoryVisit && fence.scene.surface == ChannelSurface.Directory) {
                transport.beginDirectoryReadVisit()
                // Socket cleanup may finish after this visit was cancelled or superseded.
                if (!synchronized(lock) { accepts(fence) }) return@launch
            }
            val capabilities = synchronized(lock) { if (accepts(fence)) mutableState.value.capabilities else null }
                ?: when (val result = transport.capabilities(binding)) {
                    is ChannelResult.Failure -> { readFailure(fence, result.error); return@launch }
                    is ChannelResult.Success -> result.value
                }
            synchronized(lock) {
                if (!accepts(fence)) return@launch
                change { it.copy(capabilities = capabilities) }
                if (!capabilities.finiteSupported) { change { it.copy(status = ChannelFeatureStatus.Unsupported) }; return@launch }
                // A cold Home needs negotiation, not every channel and session.
                // Directory and board visits still perform their own authorized reads.
                if (capabilitiesOnly && mutableState.value.pending == null) return@launch
            }
            val negotiation = capabilities.negotiation()
            val mode = when (val result = transport.mode(binding, negotiation)) {
                is ChannelResult.Failure -> { readFailure(fence, result.error); return@launch }
                is ChannelResult.Success -> result.value
            }
            val board = fence.scene.surface == ChannelSurface.TurnBoard && fence.scene.channelId != null
            val definitions = if (board) null else when (val result = transport.list(binding, negotiation)) {
                is ChannelResult.Failure -> { readFailure(fence, result.error); return@launch }
                is ChannelResult.Success -> result.value
            }
            synchronized(lock) {
                if (!accepts(fence)) return@launch
                if (!validMode(mode.mode) || mode.sessions.any { !validSession(it) } || definitions.orEmpty().any { !validDefinition(it) }) {
                    fail("channel_response_invalid", ChannelDelivery.ReadOnly); return@launch
                }
                if (retainedMode == null || mode.mode.revision >= retainedMode!!.revision) {
                    retainedMode = mode.mode
                    mode.sessions.forEach { session -> if ((retainedSessions[session.channelId]?.revision ?: -1) <= session.revision) retainSession(session) }
                }
                change { it.copy(definitions = definitions ?: it.definitions, mode = retainedMode) }
            }
            val id = fence.scene.channelId
            if (id != null && fence.scene.surface == ChannelSurface.TurnBoard) {
                val definition = when (val result = transport.definition(binding, id, negotiation)) {
                    is ChannelResult.Failure -> { readFailure(fence, result.error); return@launch }
                    is ChannelResult.Success -> result.value
                }
                val session = when (val result = transport.session(binding, id, negotiation)) {
                    is ChannelResult.Failure -> { readFailure(fence, result.error); return@launch }
                    is ChannelResult.Success -> result.value
                }
                synchronized(lock) {
                    if (!accepts(fence)) return@launch
                    if (definition.id != id || session.channelId != id || !validDefinition(definition) || !validSession(session) ||
                        (definition is ChannelDocument.Personal) != (session is ChannelSessionDocument.Personal)) {
                        fail("channel_response_invalid", ChannelDelivery.ReadOnly); return@launch
                    }
                    val retained = retainedSessions[id]
                    if (retained != null && retained.revision > session.revision) {
                        // The mode or a checkpoint is newer than this board. A Home play
                        // waits for Loading to end, so finish the read without replacing it.
                        if (mutableState.value.pending == null && !mutableState.value.sending)
                            fail("channel_session_revision_changed", ChannelDelivery.ReadOnly)
                        return@launch
                    }
                    retainSession(session)
                    val future = (session as? ChannelSessionDocument.Personal)?.session?.future
                    change { it.copy(selected = definition, session = session,
                        definitions = it.definitions.filterNot { previous -> previous.id == id } + definition,
                        forecast = future?.takeIf { f -> validForecast(binding, f, definition.revision) },
                        forecastFailure = null, failure = null).let { next -> next.copy(status = readyStatus(next)) } }
                }
            } else synchronized(lock) { if (accepts(fence)) change { it.copy(failure = null).let { next -> next.copy(status = readyStatus(next)) } } }
        }
    }
    private fun readFailure(fence: Fence, error: ChannelFailure) = synchronized(lock) {
        if (!accepts(fence)) return@synchronized
        change { it.copy(failure = error, forecast = it.forecast?.copy(stale = true),
            status = if (it.pending != null) ChannelFeatureStatus.RecoveryRequired else ChannelFeatureStatus.Failed) }
    }
    private val optionReads = Mutex()
    val programmeReads = ChannelProgrammeReads(transport, ::admittedState, ::programmeOptions)

    /** Share the negotiated extension with Home. A failed optional read must
     * never suppress the base guide or a preview without selection changes. */
    suspend fun programmeOptions(binding: ChannelBinding): StandardDesktopChannelsCapabilityV1? = optionReads.withLock {
        synchronized(lock) {
            val primary = mutableState.value.capabilities
            if (!current(binding) || primary?.personalSupported != true || !primary.collectionSupported) return null
            if (standardKnown) return standardCapability?.takeIf { it.version == 1 }
        }
        val result = try { transport.standardDesktopCapabilities(binding) }
        catch (cancelled: CancellationException) { throw cancelled }
        catch (_: Exception) { return null }
        synchronized(lock) {
            if (!current(binding) || result !is ChannelResult.Success) return null
            if (!standardKnown) {
                standardKnown = true
                standardCapability = result.value?.takeIf { it.version == 1 }
            }
            standardCapability?.takeIf { it.version == 1 }
        }
    }

    fun beginAuthoring(draft: ChannelAuthoringDraft, editingChannelId: String? = null): Boolean = synchronized(lock) {
        val s = admittedState(); if (s.binding == null || !s.recoveryRestored || s.capabilities == null || s.pending != null || s.sending || mutationJob?.isActive == true) return false
        if (!validDraft(draft, s.capabilities)) { fail("channel_capability_unavailable"); return false }
        if (editingChannelId != null && (runCatching { channelUuid(editingChannelId) }.isFailure ||
                s.selected?.id != editingChannelId || s.selected.access?.is_owner == false)) return false
        if (draft is ChannelAuthoringDraft.Personal && draft.request.channel_id != editingChannelId) return false
        readJob?.cancel(); pollJob?.cancel(); readSerial++; sceneSerial++
        change { it.copy(scene = ChannelScene(sceneSerial, ChannelSurface.Authoring, editingChannelId), draft = draft,
            draftRevision = it.draftRevision + 1, preview = null, failure = null, status = ChannelFeatureStatus.Ready) }; true
    }
    fun editSelected(): Boolean = synchronized(lock) {
        val selected = admittedState().selected ?: return false
        val draft = when (selected) {
            is ChannelDocument.Finite -> {
                val request = selected.definition.preview.request
                (request.source as? FiniteSource.Collection)?.let { ChannelAuthoringDraft.Collection(CollectionPreviewRequest(request.title, it.collection_id, request.policy)) }
                    ?: ChannelAuthoringDraft.Finite(request)
            }
            is ChannelDocument.Personal -> selected.definition.let { ChannelAuthoringDraft.Personal(PersonalPreviewRequest(it.id, it.revision,
                PersonalChannelDraft(it.title, it.source_order, it.turn_length, it.sources))) }
        }
        beginAuthoring(draft, selected.id)
    }
    fun updateDraft(expectedRevision: Long, draft: ChannelAuthoringDraft): Boolean = synchronized(lock) {
        val s = admittedState(); val capability = s.capabilities ?: return false
        if (s.scene.surface != ChannelSurface.Authoring || s.pending != null || s.sending || s.draftRevision != expectedRevision || !validDraft(draft, capability)) return false
        if (draft is ChannelAuthoringDraft.Personal && draft.request.channel_id != s.scene.channelId) return false
        readJob?.cancel(); readSerial++
        change { it.copy(draft = draft, draftRevision = it.draftRevision + 1, preview = null, failure = null) }; true
    }
    fun preview(): Boolean = synchronized(lock) {
        val s = admittedState(); val binding = s.binding ?: return false; val draft = s.draft ?: return false
        val capabilities = s.capabilities ?: return false
        if (s.scene.surface != ChannelSurface.Authoring || s.pending != null || s.sending || !validDraft(draft, capabilities)) return false
        readJob?.cancel(); readSerial++; val fence = Fence(binding, s.scene, readSerial); val revision = s.draftRevision
        change { it.copy(preview = null, status = ChannelFeatureStatus.Loading, failure = null) }
        readJob = scope.launch {
            val result: ChannelResult<ChannelAuthoringPreview> = when (draft) {
                is ChannelAuthoringDraft.Finite -> transport.finitePreview(binding, draft.request).mapPreview { ChannelAuthoringPreview.Finite(it) }
                is ChannelAuthoringDraft.Collection -> transport.collectionPreview(binding, draft.request).mapPreview { ChannelAuthoringPreview.Finite(it) }
                is ChannelAuthoringDraft.Personal -> {
                    val independent = draft.request.draft.sources.any { it.progress_policy == ProgressPolicy.Independent }
                    val selection = (independent || draft.episodeEdits.isNotEmpty()) && programmeOptions(binding)?.independent_selection_version == 1
                    if (!synchronized(lock) { accepts(fence) }) return@launch
                    transport.reviewPersonal(binding, draft, capabilities.negotiation(), selection)
                }
            }
            synchronized(lock) {
                if (!accepts(fence) || mutableState.value.draftRevision != revision) return@launch
                when (result) {
                    is ChannelResult.Failure -> readFailure(fence, result.error)
                    is ChannelResult.Success -> {
                        if (!validPreview(binding, draft, result.value)) { fail("channel_response_invalid", ChannelDelivery.ReadOnly); return@launch }
                        val saved = (s.selected as? ChannelDocument.Finite)?.takeIf { s.scene.channelId == it.id }?.definition
                        if (result.value is ChannelAuthoringPreview.Finite && !result.value.value.matchesSavedSource(saved, draft)) {
                            fail("channel_programme_changed", ChannelDelivery.ReadOnly)
                            return@launch
                        }
                        change { it.copy(preview = result.value, status = ChannelFeatureStatus.Ready) }
                    }
                }
            }
        }; true
    }
    fun save(): Boolean = synchronized(lock) {
        val s = admittedState(); val binding = s.binding ?: return false; val preview = s.preview ?: return false
        val capabilities = s.capabilities ?: return false
        if (s.scene.surface != ChannelSurface.Authoring || preview.expiresAtMillis <= now() || s.pending != null || s.sending) return false
        if (preview is ChannelAuthoringPreview.Personal && preview.value.initialization.any { it.disposition == InitializationDisposition.RequiresChoice }) return false
        val id = s.scene.channelId
        val expectedRevision = if (id == null) null else s.selected?.takeIf { it.id == id }?.revision ?: return false
        val mutation = if (id == null) ChannelMutation.save(preview.id, preview is ChannelAuthoringPreview.Personal, capabilities.negotiation())
            else ChannelMutation.update(id, preview.id, expectedRevision!!, preview is ChannelAuthoringPreview.Personal, capabilities.negotiation())
        submit(binding, mutation)
    }
    fun finite(binding: ChannelBinding, channelId: String, command: FiniteCommand, runtime: ChannelPlaybackContext.Finite? = null, commandId: String = UUID.randomUUID().toString(), startPaused: () -> Boolean = { false }, remoteOrigin: Boolean = false, nativeContinuationCurrent: () -> Boolean = { true }): Boolean = synchronized(lock) {
        val s = admittedState(); val capabilities = s.capabilities ?: return false; val mode = retainedMode ?: return false
        if (!current(binding) || !capabilities.finiteSupported) return false
        val session = (retainedSessions[channelId] as? ChannelSessionDocument.Finite)?.session
        val checked = if (command is FiniteCommand.Switch) (retainedSessions[mode.active_channel_id] as? ChannelSessionDocument.Finite)?.session else session
        if (!finiteCommandCurrent(channelId, command, checked) || (runtime != null && (!playbackCurrent(runtime) || ChannelJournalScope.from(runtime.binding) != ChannelJournalScope.from(binding) || runtime.ticket != checked?.ticket))) return false
        val definition = s.selected?.takeIf { it.id == channelId }?.revision ?: session?.lineup?.definition_revision
        val request = FiniteCommandRequest(commandId, mode.revision, checked?.revision, definition, binding.deviceId, command)
        submit(binding, ChannelMutation.finite(channelId, request, capabilities.negotiation()), runtime, startPaused, remoteOrigin, nativeContinuationCurrent)
    }
    fun personal(binding: ChannelBinding, channelId: String, command: PersonalCommand, runtime: ChannelPlaybackContext.Personal? = null, commandId: String = UUID.randomUUID().toString(), startPaused: () -> Boolean = { false }, remoteOrigin: Boolean = false, nativeContinuationCurrent: () -> Boolean = { true }): Boolean = synchronized(lock) {
        val s = admittedState(); val capabilities = s.capabilities ?: return false; val mode = retainedMode ?: return false
        if (!current(binding) || !capabilities.personalSupported) return false
        val session = (retainedSessions[channelId] as? ChannelSessionDocument.Personal)?.session
        val checked = if (command is PersonalCommand.Switch) (retainedSessions[mode.active_channel_id] as? ChannelSessionDocument.Personal)?.session else session
        val pausedNavigation = runtime != null && ((command is PersonalCommand.NextItem && command.observation == null) ||
            (command is PersonalCommand.PreviousItem && command.observation == null)) &&
            personalPausedTicketMatches(channelId, runtime.ticket, checked) && mode.active_channel_id == channelId &&
            mode.device_id == binding.deviceId && runtime.ticket.ticket.server_generation < Long.MAX_VALUE &&
            mode.generation == runtime.ticket.ticket.server_generation + 1
        if (!personalCommandCurrent(channelId, command, checked) || (runtime != null && (!playbackCurrent(runtime) ||
            ChannelJournalScope.from(runtime.binding) != ChannelJournalScope.from(binding) ||
            (runtime.ticket != checked?.ticket && !pausedNavigation)))) return false
        val definition = s.selected?.takeIf { it.id == channelId }?.revision ?: session?.definition_revision
        val request = PersonalCommandRequest(commandId, mode.revision, checked?.revision, definition, binding.deviceId, command)
        submit(binding, ChannelMutation.personal(channelId, request, capabilities.negotiation()), runtime, startPaused, remoteOrigin, nativeContinuationCurrent)
    }
    fun startUpdated(choice: UpdatedChannelLineup): Boolean = synchronized(lock) {
        val id = choice.definition.id
        if (admittedState().updatedLineup() != choice || retainedMode != choice.mode ||
            (retainedSessions[id] as? ChannelSessionDocument.Finite)?.session != choice.session) return false
        finite(choice.fence.binding, id, FiniteCommand.Start(id))
    }

    /** Keep the session revision the user reviewed. A checkpoint can arrive without changing the lineup ID. */
    fun applyUpcoming(fence: ChannelFeatureFence, expected: FiniteChannelSession, order: List<String>): Boolean = synchronized(lock) {
        val state = admittedState()
        if (state.binding != fence.binding || state.scene != fence.scene || state.scene.surface != ChannelSurface.TurnBoard ||
            state.scene.channelId != expected.channel_id || state.status != ChannelFeatureStatus.Ready ||
            (retainedSessions[expected.channel_id] as? ChannelSessionDocument.Finite)?.session != expected ||
            (state.session as? ChannelSessionDocument.Finite)?.session != expected || !expected.acceptsUpcoming(order)) return false
        finite(fence.binding, expected.channel_id, FiniteCommand.ApplyUpcoming(expected.channel_id, order))
    }

    /** Check the displayed selection under the command lock. A delayed decision
     * must never borrow the revision of a different device or named screen. */
    fun claimSelection(fence: ChannelFeatureFence, expected: ChannelMode?, admission: ChannelAdmission): Boolean = synchronized(lock) {
        val state = admittedState()
        val id = fence.scene.channelId ?: return false
        val mode = retainedMode ?: return false
        if (state.binding != fence.binding || state.scene != fence.scene || state.selected?.id != id ||
            mode != expected || state.mode != mode || mode.active_channel_id == null ||
            state.session != retainedSessions[id]) return false
        val local = mode.device_id == fence.binding.deviceId
        when (admission) {
            ChannelAdmission.Local -> if (!local || mode.active_channel_id == id) return false
            ChannelAdmission.AcquireIdle -> if (local) return false
            ChannelAdmission.ConfirmedMove -> {
                val offer = state.moveOffer ?: return false
                if (local || offer.scene != fence.scene || offer.mode != mode) return false
            }
        }
        when (state.selected) {
            is ChannelDocument.Finite -> finite(fence.binding, id,
                if (admission == ChannelAdmission.AcquireIdle) FiniteCommand.AcquireIdle(id) else FiniteCommand.TakeOver(id))
            is ChannelDocument.Personal -> personal(fence.binding, id,
                if (admission == ChannelAdmission.AcquireIdle) PersonalCommand.AcquireIdle(id) else PersonalCommand.TakeOver(id))
            null -> false
        }
    }

    fun offerMove(fence: ChannelFeatureFence, mode: ChannelMode, screen: String?) = synchronized(lock) {
        val state = admittedState()
        if (state.binding != fence.binding || state.scene != fence.scene || state.mode != mode ||
            mode.active_channel_id == null || mode.device_id == fence.binding.deviceId ||
            state.pending != null || state.sending) return@synchronized
        val name = screen?.takeIf { it.isNotBlank() } ?: "the other device"
        val title = state.definitions.firstOrNull { it.id == mode.active_channel_id && !it.unavailable }?.title
        val source = (title ?: "Playback") + " on " + name
        change { it.copy(moveOffer = ChannelMoveOffer(fence.scene, mode, source)) }
    }

    /** A local source handoff can fail before there is a command to recover.
     * Leave server errors and in-flight commands under their own recovery UI. */
    fun playbackDispatchFailed(fence: ChannelFeatureFence) = synchronized(lock) {
        val state = admittedState()
        if (state.binding == fence.binding && state.scene == fence.scene && state.scene.surface == ChannelSurface.TurnBoard &&
            state.status == ChannelFeatureStatus.Ready && state.failure == null && state.pending == null && !state.sending)
            fail("channel_dispatch_failed")
    }

    fun releaseSelection(fence: ChannelFeatureFence, mode: ChannelMode): Boolean = synchronized(lock) {
        val state = admittedState()
        val id = mode.active_channel_id ?: return false
        if (state.binding != fence.binding || state.scene != fence.scene || state.scene.channelId != id ||
            retainedMode != mode || mode.device_id != fence.binding.deviceId || state.session != retainedSessions[id]) return false
        when (state.session) {
            is ChannelSessionDocument.Personal -> personal(fence.binding, id, PersonalCommand.Exit())
            is ChannelSessionDocument.Finite -> finite(fence.binding, id, FiniteCommand.Exit())
            null -> false
        }
    }

    fun archiveFromDirectory(fence: ChannelFeatureFence, item: ChannelDirectoryItem): Boolean = synchronized(lock) {
        val state = admittedState()
        if (state.binding != fence.binding || state.scene != fence.scene || state.scene.surface != ChannelSurface.Directory ||
            state.status != ChannelFeatureStatus.Ready || retainedMode == null) return false
        val document = state.definitions.singleOrNull { it.id == item.id } ?: return false
        if (document.revision != item.revision || document.archived != item.archived || item.activeMode ||
            document.unavailable || retainedMode?.active_channel_id == item.id) return false
        archive(state, document, !item.archived)
    }

    fun archiveSelected(archived: Boolean): Boolean = synchronized(lock) {
        val s = admittedState()
        archive(s, s.selected ?: return false, archived)
    }

    private fun archive(s: ChannelFeatureState, document: ChannelDocument, archived: Boolean): Boolean {
        val binding = s.binding ?: return false
        val capabilities = s.capabilities ?: return false
        if (document.access?.is_owner == false || retainedMode?.active_channel_id == document.id) return false
        val target = if (document is ChannelDocument.Personal) ChannelArchiveTarget.Personal else ChannelArchiveTarget.Finite
        if (target == ChannelArchiveTarget.Personal && !capabilities.personalSupported) return false
        return submit(binding, ChannelMutation.archive(document.id, ChannelArchiveRequest(document.revision, archived), capabilities.negotiation(), target))
    }
    private fun submit(binding: ChannelBinding, mutation: ChannelMutation, runtime: ChannelPlaybackContext? = null, startPaused: () -> Boolean = { false }, remoteOrigin: Boolean = false, nativeContinuationCurrent: () -> Boolean = { true }): Boolean {
        val s = mutableState.value
        if (!current(binding) || !s.recoveryRestored || s.pending != null || s.sending || mutationJob?.isActive == true) return false
        try { mutation.validate(binding.deviceId) } catch (_: Exception) { fail("channel_request_invalid"); return false }
        readJob?.cancel(); readSerial++
        val record = ChannelPendingRecord(ChannelJournalScope.from(binding), binding.policyRevision, binding.corpusRevision, mutation)
        val admission = journal ?: return false
        admission.pending = record; admission.settled = null
        change { it.copy(pending = record, sending = true, failure = null) }
        val submission = Submission(record, s.scene, admission, runtime, startPaused = startPaused, remoteOrigin = remoteOrigin, nativeContinuationCurrent = nativeContinuationCurrent); pendingOrigin = submission
        launchMutation(binding, submission); return true
    }
    fun retryPending(): Boolean = synchronized(lock) {
        val s = admittedState(); val binding = s.binding ?: return false; val pending = s.pending ?: return false
        val admission = journal ?: return false
        if (!s.recoveryRestored || s.sending || mutationJob?.isActive == true || pending.scope != ChannelJournalScope.from(binding)) return false
        if (pending.source?.phase == ChannelSourcePhase.Canonical && admission.settled == null && validSourceAdmission(pending))
            admission.settled = SettledOutcome.SourceCanonical(binding, ChannelSourceAction(pending))
        admission.settled?.let { settled ->
            // A known acknowledgement/rejection needs local journal cleanup, never another network effect.
            change { it.copy(sending = true) }
            mutationJob = scope.launch { clearSettlement(admission, pending, settled) }; return true
        }
        if (pending.source?.phase in setOf(ChannelSourcePhase.Captured, ChannelSourcePhase.External)) return false
        if (!pending.mutation.canRetryIdentically) return false
        if (pending.mutation.kind == ChannelMutationKind.Follow && (s.capabilities?.personalSupported != true || s.capabilities.personal_channels?.follow != true)) return false
        change { it.copy(sending = true, failure = null) }
        val origin = pendingOrigin?.takeIf { it.record.mutation.operationId == pending.mutation.operationId && it.admission === admission }
        val replay = origin?.copy(record = pending) ?: Submission(pending, s.scene, admission, livePlaybackIntent = false)
        val original = if (pending.source != null) replay.copy(runtime = null, livePlaybackIntent = false, sourceContinuation = null) else replay
        mutationJob = scope.launch {
            val reconciled = if (pending.hadUncertainDelivery || pending.policyRevision != binding.policyRevision || pending.corpusRevision != binding.corpusRevision)
                reconcileRecord(binding, admission, pending) else false
            if (!reconciled && current(binding)) launchMutation(binding, original)
        }
        true
    }
    /** The server is back after an outage. What it did not answer is asked again, before anyone has to do it by hand. */
    fun restored() {
        returned.tryEmit(Unit)
        synchronized(lock) {
            val s = admittedState(); val binding = s.binding ?: return
            val home = mutableHome.value
            if (homeVisible && home.key?.binding == binding && home.failure?.isAbsence == true)
                loadHomeSummaries(binding, home.key.channelIds, refresh = true)
            val following = mutableFollowing.value
            if (following.key?.binding == binding && following.failure?.isAbsence == true) readFollowing(binding, refresh = true)
            val failure = s.failure?.takeIf { it.isAbsence }; val pending = s.pending?.mutation
            when {
                // Whoever wanted to start something may be gone by now, and is asked once more.
                failure != null && pending != null -> if (!pending.starts || pending.ends) retryPending()
                failure != null -> reload()
                s.failure == null && s.forecastFailure?.isAbsence == true -> refreshForecast()
            }
        }
    }
    /**
     * A short native end still permits in-place retry. Only if the viewer
     * leaves instead, preserve the last frame and the failed delivery before
     * releasing its ticket. NeedsAttention cannot take another observation.
     * Wait for each existing journal entry and its own acknowledgement. A
     * lost receipt or a replacement owner must stop the sequence.
     */
    suspend fun exitInterrupted(context: ChannelPlaybackContext.Personal, last: PersonalObservation?): ChannelResult<Unit> {
        val ticket = context.ticket
        val channel = ticket.ticket.channel_id
        val binding = context.binding
        val commands = listOfNotNull(last?.let { PersonalCommand.Checkpoint(it) }, PersonalCommand.LoadFailed(ticket), PersonalCommand.Exit())
        for (command in commands) {
            val id = UUID.randomUUID().toString()
            val job = synchronized(lock) {
                val session = (retainedSessions[channel] as? ChannelSessionDocument.Personal)?.session
                val mode = retainedMode
                val required = if (command is PersonalCommand.Exit) PersonalSessionStatus.NeedsAttention else PersonalSessionStatus.Playing
                if (mutableState.value.binding != binding || mode?.active_channel_id != channel || mode.device_id != binding.deviceId ||
                    mode.generation != ticket.ticket.server_generation || session?.ticket != ticket || session.status != required ||
                    !personal(binding, channel, command, commandId = id)) return channelLocalFailure("channel_exit_superseded")
                mutationJob
            }
            job?.join()
            val receipt = settlement.value?.takeIf { it.operationId == id } ?: return channelLocalFailure("channel_exit_superseded")
            if (receipt.result is ChannelResult.Failure) return receipt.result
        }
        return ChannelResult.Success(Unit)
    }

    /**
     * Explicit Exit supersedes a failed observation after factual server readback. With [patient], a server that is away
     * is asked again until it is back, unless something newer is wanted by then.
     */
    suspend fun prepareExit(channelId: String, patient: Boolean = false, stillCurrent: () -> Boolean = { true }): ChannelResult<Unit> {
        val (binding, admission, asked) = synchronized(lock) {
            val binding = mutableState.value.binding ?: return channelLocalFailure("channel_authority_changed")
            val admission = journal ?: return channelLocalFailure("channel_authority_changed")
            Triple(binding, admission, admission.pending)
        }
        val pauses = (if (patient) ABSENCE_PAUSES else emptyList()).iterator()
        var pending: ChannelPendingRecord?
        while (true) {
            state.first { !it.sending }; yield()
            val finishing = synchronized(lock) {
                if (journal !== admission || mutableState.value.binding != binding || !current(binding)) return channelLocalFailure("channel_authority_changed")
                val latest = admission.pending
                if (latest != null && (latest.mutation.operationId != asked?.mutation?.operationId || latest.mutation.body != asked?.mutation?.body)) return channelLocalFailure("channel_exit_superseded")
                mutationJob
            }
            finishing?.join()
            pending = synchronized(lock) {
                if (journal !== admission || mutableState.value.binding != binding || !current(binding)) return channelLocalFailure("channel_authority_changed")
                if (mutableState.value.sending || mutationJob?.isActive == true || admission.pending?.mutation?.operationId?.let { it != asked?.mutation?.operationId } == true) return channelLocalFailure("channel_exit_superseded")
                admission.pending
            }
            val failed = refreshRuntime(channelId) as? ChannelResult.Failure ?: break
            if (!failed.error.isAbsence || !pauses.hasNext() || !stillCurrent()) return failed
            withTimeoutOrNull(pauses.next()) { returned.first() }
        }
        synchronized(lock) {
            if (journal !== admission || mutableState.value.binding != binding || !current(binding)) return channelLocalFailure("channel_authority_changed")
            if (mutableState.value.sending || mutationJob?.isActive == true || admission.pending !== pending) return channelLocalFailure("channel_exit_superseded")
            if (!stillCurrent()) return channelLocalFailure("channel_exit_superseded")
            if (pending == null) return ChannelResult.Success(Unit)
            // Reserve only this exact record during its durable removal. A later command cannot enter the gap.
            publishJournal(admission, sending = true)
        }
        val original = requireNotNull(pending)
        try { pendingStore.clear(original.scope, original.mutation.operationId) }
        catch (cancelled: CancellationException) { throw cancelled }
        catch (_: Exception) { persistenceFailure(admission); return channelLocalFailure("channel_recovery_store_unavailable") }
        return synchronized(lock) {
            if (journal !== admission || mutableState.value.binding != binding || !current(binding) || admission.pending !== original)
                return@synchronized channelLocalFailure("channel_authority_changed")
            admission.pending = null; admission.settled = null; pendingOrigin = null
            publishJournal(admission, sending = false); change { it.copy(failure = null) }
            ChannelResult.Success(Unit)
        }
    }

    /** Explicit recovery releases only this journal record, then reloads server state. */
    fun discardAndReload(): Boolean = synchronized(lock) {
        val binding = mutableState.value.binding ?: return false
        val admission = journal ?: return false
        val pending = admission.pending ?: return false
        if (mutableState.value.sending || mutationJob?.isActive == true) return false
        mutationJob = scope.launch {
            try { pendingStore.clear(pending.scope, pending.mutation.operationId) }
            catch (cancelled: CancellationException) { throw cancelled }
            catch (_: Exception) { persistenceFailure(admission); return@launch }
            synchronized(lock) {
                if (journal === admission && admission.pending?.mutation?.operationId == pending.mutation.operationId && current(binding)) {
                    admission.pending = null; admission.settled = null; pendingOrigin = null
                    publishJournal(admission, sending = false); change { it.copy(failure = null) }; reload()
                }
            }
        }
        true
    }

    /** Factual readback may retire a disposable checkpoint; durable commands require exact receipts. */
    private suspend fun reconcileRecord(binding: ChannelBinding, admission: JournalAdmission, pending: ChannelPendingRecord): Boolean {
        val mutation = pending.mutation
        // Aggregate revisions cannot settle a durable command's unknown outcome.
        // Retry its exact original ID/body so the server reconciles its receipt. Only
        // disposable checkpoint observations retain their existing readback behavior.
        if (!mutation.checkpoint) return false
        val expected = mutation.expectedModeRevision ?: return false
        val mode = (transport.mode(binding, mutation.negotiation) as? ChannelResult.Success)?.value ?: return false
        val session = mutation.channelId?.let { id ->
            (transport.session(binding, id, mutation.negotiation) as? ChannelResult.Success)?.value
        }
        val changed = mode.mode.revision > expected || session != null && session.revision > (mutation.expectedSessionRevision ?: Long.MAX_VALUE) ||
            pending.policyRevision != binding.policyRevision || pending.corpusRevision != binding.corpusRevision
        if (!changed && !mutation.checkpoint) return false
        try { pendingStore.clear(pending.scope, mutation.operationId) }
        catch (cancelled: CancellationException) { throw cancelled }
        catch (_: Exception) { persistenceFailure(admission); return true }
        synchronized(lock) {
            if (journal !== admission || admission.pending?.mutation?.operationId != mutation.operationId || !current(binding)) return true
            if ((retainedMode?.revision ?: -1) <= mode.mode.revision) retainedMode = mode.mode
            mode.sessions.forEach { if ((retainedSessions[it.channelId]?.revision ?: -1) <= it.revision) retainSession(it) }
            session?.let { if ((retainedSessions[it.channelId]?.revision ?: -1) <= it.revision) retainSession(it) }
            admission.pending = null; admission.settled = null; pendingOrigin = null
            change { state -> state.copy(mode = retainedMode, pending = null, sending = false, recoveryRestored = admission.restored,
                session = retainedSessions[state.scene.channelId] ?: state.session,
                failure = null).let { it.copy(status = readyStatus(it)) } }
            val exited = mutation.commandKind == "exit" && mode.mode.active_channel_id == null
            mutableSettlement.value = Settlement(mutation.operationId, if (exited) ChannelResult.Success(Unit)
                else ChannelResult.Failure(ChannelFailure("channel_reconciled", null, ChannelDelivery.Rejected, mutation.operationId,
                    message = "The server state was reloaded. Resume, skip, or exit the channel.")))
        }
        return true
    }

    private fun persistenceFailure(admission: JournalAdmission) = synchronized(lock) {
        publishJournal(admission, sending = false)
        if (journal === admission && mutableState.value.binding?.let(::current) == true) {
            val delivery = when {
                admission.pending?.hadUncertainDelivery == true || admission.settled is SettledOutcome.Accepted -> ChannelDelivery.Uncertain
                admission.settled is SettledOutcome.SourceCanonical -> ChannelDelivery.Uncertain
                admission.settled is SettledOutcome.Rejected -> (admission.settled as SettledOutcome.Rejected).error.delivery
                else -> ChannelDelivery.NotDispatched
            }
            val failure = ChannelFailure("channel_recovery_store_unavailable", null, delivery, admission.pending?.mutation?.operationId)
            change { it.copy(failure = failure, status = ChannelFeatureStatus.RecoveryRequired) }
            admission.pending?.mutation?.operationId?.let { mutableSettlement.value = Settlement(it, ChannelResult.Failure(failure)) }
        }
    }
    private suspend fun clearSettlement(admission: JournalAdmission, pending: ChannelPendingRecord, settled: SettledOutcome) {
        // A canonical external receipt must be forced before the Runtime owner may continue its native transaction.
        if (settled is SettledOutcome.SourceCanonical && !forceSourceRecord(admission, pending)) return
        try { if (!pending.mutation.checkpoint || pending.source != null) pendingStore.clear(pending.scope, pending.mutation.operationId) }
        catch (cancelled: CancellationException) { throw cancelled }
        catch (_: Exception) { persistenceFailure(admission); return }
        synchronized(lock) {
            if (admission.pending?.mutation?.operationId != pending.mutation.operationId || admission.settled !== settled) return
            admission.pending = null; admission.settled = null
            if (journal !== admission || mutableState.value.binding?.let(::current) != true) return
            // Publish an accepted command's journal, mode and session together. Main.immediate
            // observers can run before the next line, even while this lock is held.
            if (settled !is SettledOutcome.Accepted) publishJournal(admission, sending = false)
            when (settled) {
                is SettledOutcome.Rejected -> {
                    change { it.copy(failure = settled.error, status = ChannelFeatureStatus.Failed) }
                    mutableSettlement.value = Settlement(pending.mutation.operationId, ChannelResult.Failure(settled.error))
                }
                is SettledOutcome.Accepted -> {
                    try { applyAcknowledgement(settled) }
                    catch (_: Exception) {
                        com.ferrex.android.core.diagnostics.DiagnosticLog.warn("ChannelController",
                            "Accepted channel command publication failed locally; server acknowledgement remains settled")
                    } finally {
                        if (mutableState.value.pending?.mutation?.operationId == pending.mutation.operationId)
                            publishJournal(admission, sending = false)
                        // Native/UI callbacks cannot turn a known ACK into a lost operation
                        // or strand callers after the original journal has been cleared.
                        mutableSettlement.value = Settlement(pending.mutation.operationId, ChannelResult.Success(Unit))
                    }
                }
                is SettledOutcome.SourceCanonical -> {
                    pendingOrigin = null; change { it.copy(failure = null) }; reload()
                    mutableSourceOutcomes.tryEmit(ChannelSourceOutcome.CanonicalCommitted(settled.original, requireNotNull(pending.source?.canonicalFactJson)))
                    liveSource = null
                }
            }
        }
    }
    private fun launchMutation(binding: ChannelBinding, submission: Submission) {
        mutationJob = scope.launch {
            val original = submission.record; val mutation = original.mutation; val admission = submission.admission
            try {
                // Durable crash conservatism does not turn a fresh definitive rejection into uncertainty.
                if (!mutation.checkpoint) pendingStore.write(original.copy(hadUncertainDelivery = true))
            } catch (cancelled: CancellationException) { throw cancelled }
            catch (_: Exception) { persistenceFailure(admission); return@launch }
            var hadUncertainty = original.hadUncertainDelivery || admission.pending?.hadUncertainDelivery == true
            suspend fun send(): ChannelResult<ChannelMutationValue> {
                val received = try { transport.mutate(binding, mutation) }
                    catch (cancelled: CancellationException) { throw cancelled }
                    catch (_: Exception) { ChannelResult.Failure(ChannelFailure("channel_transport_unavailable", null, ChannelDelivery.Uncertain, mutation.operationId)) }
                val result = if (received is ChannelResult.Success && !validAcknowledgement(binding, mutation, received.value))
                    ChannelResult.Failure(ChannelFailure("channel_response_invalid", null, ChannelDelivery.Uncertain, mutation.operationId)) else received
                if (result is ChannelResult.Failure) {
                    hadUncertainty = hadUncertainty || result.error.delivery == ChannelDelivery.Uncertain
                    com.ferrex.android.core.diagnostics.DiagnosticLog.warn("ChannelController",
                        "Command failed kind=${mutation.commandKind} expected=${mutation.expectedModeRevision} " +
                            "code=${result.error.code} status=${result.error.httpStatus} delivery=${result.error.delivery}")
                }
                return result
            }
            // What plays here goes on with the answer, or has ended. Anything else tells soon that it did not work.
            val holds = submission.runtime != null && mutation.critical && mutation.commandKind != "exit"
            val patience = if (holds || mutation.commandKind == "exit") launch { delay(ABSENCE_MS); mutableAwaitsServer.value = false } else null
            // Some connections need longer than this to find out that nobody is there.
            val slow = if (holds) launch { delay(SLOW_MS); mutableAwaitsServer.value = true } else null
            val result = try {
                var answer = send()
                slow?.cancel()
                val answers = ANSWER_PAUSES.iterator()
                val absences = ABSENCE_PAUSES.iterator()
                while (mutation.critical) {
                    val failure = (answer as? ChannelResult.Failure)?.error ?: break
                    if (failure.httpStatus in setOf(401, 403) || !current(binding)) break
                    val pauses = if (failure.isAbsence && patience != null) absences else answers
                    if (patience?.isActive == false || !pauses.hasNext()) break
                    mutableAwaitsServer.value = holds && failure.isAbsence
                    withTimeoutOrNull(pauses.next()) { returned.first() }
                    answer = send() // identical command ID and bytes, even after a lost ACK
                }
                answer
            } finally { patience?.cancel(); slow?.cancel(); mutableAwaitsServer.value = false }
            if (result is ChannelResult.Failure) {
                val failure = result.error.let { if (hadUncertainty) it.copy(delivery = ChannelDelivery.Uncertain) else it }
                if (failure.code == "channel_playback_owned_by_another_device") mutation.channelId?.let { refreshRuntime(it) }
                if (mutation.checkpoint) {
                    synchronized(lock) {
                        if (admission.pending?.mutation?.operationId == mutation.operationId) {
                            admission.pending = null; admission.settled = null; pendingOrigin = null
                            publishJournal(admission, sending = false)
                            if (current(binding)) { change { it.copy(failure = null) }; reload() }
                        }
                        mutableSettlement.value = Settlement(mutation.operationId, ChannelResult.Failure(failure))
                    }
                    return@launch
                }
                val learned = synchronized(lock) {
                    val uncertain = hadUncertainty || admission.pending?.hadUncertainDelivery == true || failure.delivery == ChannelDelivery.Uncertain
                    // What plays here stands still already, and the server has to hear of that once it is back.
                    val kept = mutation.commandKind == "pause" && failure.isAbsence
                    original.copy(hadUncertainDelivery = uncertain).also {
                        admission.pending = it
                        admission.settled = if (!uncertain && !kept && failure.delivery in setOf(ChannelDelivery.NotDispatched, ChannelDelivery.Rejected)) SettledOutcome.Rejected(failure) else null
                        publishJournal(admission)
                        if (current(binding)) change { state -> state.copy(failure = failure) }
                    }
                }
                val settled = synchronized(lock) { admission.settled }
                if (settled != null) clearSettlement(admission, learned, settled)
                else {
                    try { pendingStore.write(learned) }
                    catch (cancelled: CancellationException) { throw cancelled }
                    catch (_: Exception) { persistenceFailure(admission); return@launch }
                    synchronized(lock) {
                        publishJournal(admission, sending = false)
                        if (current(binding)) change { it.copy(failure = failure, status = ChannelFeatureStatus.RecoveryRequired) }
                    }
                    mutableSettlement.value = Settlement(mutation.operationId, ChannelResult.Failure(failure))
                }; return@launch
            }
            val value = (result as ChannelResult.Success).value
            val settled = SettledOutcome.Accepted(binding, submission, value)
            synchronized(lock) { admission.settled = settled; publishJournal(admission) }
            clearSettlement(admission, admission.pending ?: original, settled)
        }
    }
    private fun applyAcknowledgement(accepted: SettledOutcome.Accepted) {
        val binding = accepted.binding; val submission = accepted.submission; val value = accepted.value; val mutation = submission.record.mutation
        val currentBinding = mutableState.value.binding?.takeIf { ChannelJournalScope.from(it) == ChannelJournalScope.from(binding) && current(it) } ?: return
        // Capture native/input identity before this receipt publishes its own new mode/generation.
        val nativeContinuationCurrent = runCatching(submission.nativeContinuationCurrent).getOrDefault(false)
        val startPaused = runCatching(submission.startPaused).getOrDefault(false)
        // Our acknowledged next generation invalidates the outgoing native source. Decide
        // whether that source still owns this continuation before publishing the new mode:
        // Main.immediate collectors can retire it synchronously during that publication.
        val runtimePlaybackCurrent = submission.runtime?.let { runCatching { playbackCurrent(it) }.getOrDefault(false) }
        readSerial++; pendingOrigin = null
        fun settled(state: ChannelFeatureState) = state.copy(pending = null, sending = false,
            recoveryRestored = submission.admission.restored, failure = null, status = ChannelFeatureStatus.Ready)
        val command = (value as? ChannelMutationValue.Command)?.value
        val publishCommand = command != null && (retainedMode?.revision ?: -1) <= command.mode.revision
        if (!publishCommand) change(::settled)
        var sourceContinuation: ChannelPlaybackContext? = null
        when (value) {
            is ChannelMutationValue.Follow -> {
                // The receipt can predate a later source removal/archive. Never insert its source/definition.
                readFollowing(binding, refresh = true)
            }
            is ChannelMutationValue.Definition -> if (mutableState.value.scene == submission.scene && value.value.revision >=
                maxOf(mutableState.value.selected?.takeIf { it.id == value.value.id }?.revision ?: -1,
                    mutableState.value.definitions.find { it.id == value.value.id }?.revision ?: -1)) {
                change { it.copy(definitions = it.definitions.filterNot { d -> d.id == value.value.id } + value.value, selected = value.value, preview = null) }
            }
            is ChannelMutationValue.Command -> {
                val response = value.value
                if (publishCommand) {
                    // One exact live resume may pin its outgoing prepared source across this
                    // publication; the hook cannot mint a directive or bypass receipt admission.
                    runCatching { beforeCommandPublication(currentBinding, mutation, response) }
                    retainedMode = response.mode; response.session?.let { retainSession(it) }
                    change { previous ->
                        val state = settled(previous).copy(mode = response.mode)
                        val updated = response.session?.takeIf { state.scene == submission.scene && it.channelId == state.scene.channelId }
                            ?: return@change state
                        val next = (updated as? ChannelSessionDocument.Personal)?.session?.future
                        state.copy(session = updated, forecastFailure = null,
                            forecast = next?.takeIf { validForecast(binding, it, state.selected?.revision ?: -1) })
                    }
                    val directive = response.directive
                    if (directive != null) com.ferrex.android.core.diagnostics.DiagnosticLog.debug("ChannelController",
                        "Launch accepted kind=${mutation.commandKind} expected=${mutation.expectedModeRevision} " +
                            "revision=${response.mode.revision} generation=${response.mode.generation} replay=${response.receipt?.replayed == true}")
                    val originCurrent = if (submission.sourceContinuation != null) response.receipt?.replayed != true &&
                        runCatching(submission.sourceContinuation.current).getOrDefault(false)
                        else if (submission.runtime == null) submission.livePlaybackIntent && (submission.remoteOrigin || mutableState.value.scene == submission.scene)
                        else runtimePlaybackCurrent == true
                    if (directive != null && response.receipt?.directive_current != false && originCurrent && nativeContinuationCurrent &&
                        (!submission.remoteOrigin || remotePlaybackAllowed(mutation.operationId)) && directive.identity !in delivered) {
                        delivered += directive.identity; if (delivered.size > 256) delivered.remove(delivered.first())
                        val sessionRevision = response.session!!.revision
                        val context = when (directive) {
                            is ChannelDirective.Finite -> ChannelPlaybackContext.Finite(currentBinding, response.mode.revision, sessionRevision, directive.ticket)
                            is ChannelDirective.Personal -> ChannelPlaybackContext.Personal(currentBinding, response.mode.revision, sessionRevision, directive.ticket)
                        }
                        if (submission.sourceContinuation != null) sourceContinuation = context else runCatching {
                            effects.onPlaybackWithState(context, startPaused, submission.remoteOrigin, mutation.operationId)
                        }.onFailure {
                            com.ferrex.android.core.diagnostics.DiagnosticLog.warn("ChannelController", "Accepted channel native effect failed locally")
                        }
                    }
                }
            }
            is ChannelMutationValue.Archive, is ChannelMutationValue.LegacyArchive -> if (mutableState.value.scene == submission.scene) reload()
        }
        runCatching { effects.onAcknowledged(binding, mutation, value) }.onFailure {
            com.ferrex.android.core.diagnostics.DiagnosticLog.warn("ChannelController", "Accepted channel acknowledgement callback failed locally")
        }
        if (accepted.submission.record.source?.phase == ChannelSourcePhase.NormalDelegated && value is ChannelMutationValue.Command) {
            val original = submission.sourceContinuation?.original ?: ChannelSourceAction(submission.record)
            mutableSourceOutcomes.tryEmit(ChannelSourceOutcome.NormalAcknowledged(original, value.value, sourceContinuation))
            liveSource = null
        }
        if (mutableFollowing.value.key?.binding == binding && value !is ChannelMutationValue.Follow &&
            ((value is ChannelMutationValue.Definition && value.value is ChannelDocument.Personal &&
                (value.value.definition.follow_role == "normal_personal" || mutableFollowing.value.members.any { it.channel_id == value.value.id })) ||
                ((value is ChannelMutationValue.Archive || value is ChannelMutationValue.LegacyArchive) &&
                    (mutation.archiveTarget == ChannelArchiveTarget.Personal) &&
                    (mutableFollowing.value.members.any { it.channel_id == mutation.channelId } || mutableState.value.definitions.any {
                        it.id == mutation.channelId && it is ChannelDocument.Personal && it.definition.follow_role == "normal_personal"
                    })))) readFollowing(binding, refresh = true)
        if (value is ChannelMutationValue.Follow) reload() // Read current definition/future facts; never install the receipt snapshot.
        else if (current(binding) && mutableState.value.selected is ChannelDocument.Personal) refreshForecast(automatic = true)
    }
    fun refreshForecast() = refreshForecast(automatic = false)
    private fun refreshForecast(automatic: Boolean) = synchronized(lock) {
        val s = admittedState(); val binding = s.binding ?: return@synchronized
        val definition = (s.selected as? ChannelDocument.Personal)?.definition ?: return@synchronized
        val capabilities = s.capabilities ?: return@synchronized
        if (s.scene.surface != ChannelSurface.TurnBoard || s.sending) return@synchronized
        readJob?.cancel(); readSerial++; val fence = Fence(binding, s.scene, readSerial)
        readJob = scope.launch {
            when (val result = transport.forecast(binding, definition.id, capabilities.negotiation(), capabilities.personal_channels!!.max_forecast_items)) {
                is ChannelResult.Failure -> forecastFailure(fence, result.error, automatic)
                is ChannelResult.Success -> synchronized(lock) {
                    if (!accepts(fence)) return@launch
                    if (!validForecast(binding, result.value, definition.revision)) {
                        forecastFailure(fence, ChannelFailure("channel_response_invalid", null, ChannelDelivery.ReadOnly), automatic); return@launch
                    }
                    retainPreview(definition.id, result.value)
                    change { it.copy(forecast = result.value, forecastFailure = null) }
                }
            }
        }
    }
    private fun forecastFailure(fence: Fence, error: ChannelFailure, automatic: Boolean) = synchronized(lock) {
        if (!accepts(fence)) return@synchronized
        fence.scene.channelId?.let(queuePreviews::remove)
        // The board also reads the session's embedded forecast. Invalidate that fallback
        // without replacing an explicit Refresh failure or disturbing the current turn.
        val needsAction = error.httpStatus in setOf(401, 403, 404) || error.code in setOf(
            "channel_authentication_required", "channel_access_denied", "channel_target_unavailable",
            "watch_state_initialization_required", "channel_definition_changed")
        change { state ->
            val preview = state.forecast ?: (state.session as? ChannelSessionDocument.Personal)?.session?.future
            state.copy(forecast = preview?.copy(stale = true),
                forecastFailure = if (!automatic || needsAction) error else state.forecastFailure)
        }
    }
    fun setForecastVisible(visible: Boolean) = synchronized(lock) {
        pollJob?.cancel(); pollJob = null
        val s = admittedState(); if (!visible || s.binding == null || s.scene.surface != ChannelSurface.TurnBoard || s.selected !is ChannelDocument.Personal) return@synchronized
        val binding = s.binding; val scene = s.scene
        pollJob = scope.launch {
            while (isActive) {
                val interval = synchronized(lock) { mutableState.value.capabilities?.personal_channels?.refresh_after_ms ?: 30_000 }
                delay(interval.coerceIn(1_000, 60_000))
                synchronized(lock) {
                    if (!current(binding) || mutableState.value.scene != scene) return@launch
                    // A tick must never cancel a slow board load or an explicit Refresh.
                    if (readJob?.isActive != true) refreshForecast(automatic = true)
                }
            }
        }
    }

    private companion object {
        /** The server answered without a decision. */
        val ANSWER_PAUSES = listOf(1_000L, 2_000L, 4_000L)
        /** It did not answer. A restart takes about a minute, rarely two. */
        const val ABSENCE_MS = 120_000L
        val ABSENCE_PAUSES = ANSWER_PAUSES + List(23) { 5_000L }
        /** A server that is there answers faster than this. */
        const val SLOW_MS = 3_000L
    }
}
private inline fun <T, R> ChannelResult<T>.mapPreview(block: (T) -> R): ChannelResult<R> = when (this) {
    is ChannelResult.Success -> ChannelResult.Success(block(value)); is ChannelResult.Failure -> this
}
