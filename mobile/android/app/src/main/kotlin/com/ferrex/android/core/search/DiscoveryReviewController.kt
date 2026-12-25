package com.ferrex.android.core.search

import com.ferrex.android.core.api.ApiResult
import com.ferrex.android.core.contentaccess.ContentAccessAuthority
import com.ferrex.android.core.contentaccess.ContentAccessSnapshot
import kotlinx.coroutines.*
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import java.util.UUID

/** One retained, fenced Discover/refine lifecycle. Reads and reattachment never start inference. */
internal class DiscoveryReviewController(
    private val jobs: CoroutineScope,
    private val transport: MediaSearchTransport,
    private val store: DiscoveryReviewStore,
    private val current: (PhoneSearchBinding) -> Boolean,
    private val grant: (PhoneSearchBinding) -> ContentAccessSnapshot? = { ContentAccessAuthority.snapshot(it.scope) },
    private val io: CoroutineDispatcher = Dispatchers.IO,
    private val pollMillis: Long = 500,
) {
    private var binding: PhoneSearchBinding? = null
    private var generation = 0L
    private var job: Job? = null
    private var closed = false
    private val writes = Mutex()
    private val mutable = MutableStateFlow(DiscoveryReviewState())
    val state = mutable.asStateFlow()
    private fun valid(b: PhoneSearchBinding, token: Long) = !closed && binding == b && generation == token && current(b) && grant(b) != null
    private fun scope(b: PhoneSearchBinding): DiscoveryReviewScope? = grant(b)?.let { DiscoveryReviewScope(b.scope.canonicalServerUrl, it.serverId, it.accountId) }

    fun bind(b: PhoneSearchBinding) {
        // A durable review belongs to this authority, independently of the ordinary Search query.
        // Read it once per binding; typing must neither forget it nor restart its readback.
        if (binding == b) return
        cancelConsideredRead(); consideredTotal = null
        generation++; job?.cancel(); binding = b
        val token = generation
        mutable.value = DiscoveryReviewState(canPause = store is PausableDraftStore)
        job = jobs.launch {
            val namespace = scope(b) ?: return@launch
            val restored = try { withContext(io) { store.read(namespace) } } catch (_: Exception) {
                if (valid(b, token)) mutable.value = state.value.copy(phase = DiscoveryReviewPhase.Blocked, message = "This draft could not be read. Try again or set it aside.")
                return@launch
            }
            if (!valid(b, token)) return@launch
            val paused = withContext(io) { runCatching { (store as? PausableDraftStore)?.paused(namespace) }.getOrNull().orEmpty() }
            if (!valid(b, token)) return@launch
            mutable.value = state.value.copy(paused = paused)
            if (restored == null) {
                mutable.value = state.value.copy(phase = DiscoveryReviewPhase.Ready)
                return@launch
            }
            if (!restored.authority.matches(grant(b)!!)) {
                // No old cards or executable commands enter a replacement access epoch.
                if (restored.pending == null) mutable.value = state.value.copy(phase = DiscoveryReviewPhase.Ready,
                    message = "Library access changed. Start a new draft to review available titles.")
                else {
                    mutable.value = state.value.copy(phase = DiscoveryReviewPhase.Blocked, busy = true,
                        record = restored.copy(current = null, retainedChoices = emptyList(), selected = emptyList(), kept = emptyList(),
                            excluded = emptyList(), history = emptyList(), draft = null, saveTitle = null, savePinned = emptyList(), additions = emptyList(), consideredView = null),
                        message = "Library access changed. Check the original draft or set it aside.")
                    reconcile(b, token, retry = false)
                }
                return@launch
            }
            mutable.value = state.value.copy(record = restored.copy(current = null), phase = DiscoveryReviewPhase.Restoring, busy = true, additionsVerified = restored.additions.isEmpty())
            if (restored.pending != null) {
                val previous = restored.current?.let { stored ->
                    val read = transport.readDiscoveryOperation(b.scope, stored.requestId)
                    if (read is ApiResult.Success && admission(read.data, restored.copy(pending = null), stored.requestId, b) == null &&
                        read.data.record.status == "succeeded") read.data else null
                }
                if (!valid(b, token)) return@launch
                mutable.value = state.value.copy(record = restored.copy(current = previous), phase = DiscoveryReviewPhase.Running)
                reconcile(b, token, retry = false)
            } else if (restored.current != null) {
                when (val read = transport.readDiscoveryOperation(b.scope, restored.current.requestId)) {
                    is ApiResult.Success -> {
                        if (!valid(b, token)) return@launch
                        val error = admission(read.data, restored, restored.current.requestId, b)
                        if (error == null && read.data.record.status == "succeeded") {
                            val admittedOperation = restored.copy(current = read.data)
                            mutable.value = state.value.copy(record = admittedOperation)
                            val admitted = restoreAdded(b, token, admittedOperation) ?: return@launch
                            mutable.value = state.value.copy(record = admitted, phase = DiscoveryReviewPhase.Ready, busy = false, additionsVerified = true)
                            fetchConsidered()
                        } else mutable.value = state.value.copy(record = null, phase = DiscoveryReviewPhase.Blocked, busy = false,
                            message = error ?: "This saved draft is no longer available.")
                    }
                    else -> if (valid(b, token)) mutable.value = state.value.copy(record = null, phase = DiscoveryReviewPhase.Blocked, busy = false,
                        message = "Reconnect to restore your draft.")
                }
            } else mutable.value = state.value.copy(record = restored, phase = DiscoveryReviewPhase.Ready, busy = false)
        }
    }

    fun start(query: String, filters: SearchMediaFilters, onRecorded: () -> Unit = {}) {
        val b = binding?.takeIf(current) ?: return
        if (state.value.busy || state.value.pending || !state.value.additionsVerified || state.value.phase !in setOf(
                DiscoveryReviewPhase.Ready, DiscoveryReviewPhase.Failed, DiscoveryReviewPhase.Retired)) return
        if (query.trim().length < 2) return
        if (query.trim().toByteArray(Charsets.UTF_8).size > 2048) {
            mutable.value = state.value.copy(message = "Try a shorter collection description."); return
        }
        val access = grant(b) ?: return
        val command = try { DiscoveryPreparedCommand.discover(DiscoveryRequest(prompt = query.trim(), pipeline = DiscoveryPipelineOptions(),
            libraryIds = filters.libraryIds, filters = filters.toDiscoveryFilters())) } catch (error: IllegalArgumentException) {
            mutable.value = state.value.copy(message = error.message ?: "These filters can’t be used to build a collection."); return
        }
        val fresh = DiscoveryReviewRecord(origin = b.scope.canonicalServerUrl,
            authority = DiscoveryAuthority(access.accountId, access.serverId, access.policyRevision, access.corpusRevision),
            query = query.trim(), filters = filters, pending = command)
        val record = state.value.record?.takeIf { it.authority == fresh.authority && it.origin == fresh.origin &&
            it.query == fresh.query && it.filters == fresh.filters && it.current != null }?.copy(
                pending = command, cancelRequested = false, submissionRejected = false) ?: fresh
        begin(record, onRecorded)
    }

    private fun begin(record: DiscoveryReviewRecord, onRecorded: () -> Unit = {}) {
        val b = binding?.takeIf(current) ?: return
        if (state.value.busy || state.value.pending) return
        cancelConsideredRead()
        generation++; job?.cancel(); val token = generation
        val starting = record.pending?.kind == DiscoveryCommandKind.Discover
        mutable.value = state.value.copy(busy = true,
            message = if (starting) "Checking builder availability…" else null)
        job = jobs.launch {
            // A disabled or unreachable builder must not create an ambiguous
            // pending operation. Reattachment and cancellation bypass this
            // read so an old command can always be checked by its original ID.
            if (starting) {
                val support = transport.checkBuilder(b.scope)
                if (!valid(b, token)) return@launch
                val problem = when {
                    !record.authority.matches(grant(b) ?: return@launch) ->
                        "Library access changed. Reopen Collections to try again."
                    support is ApiResult.Success && support.data -> null
                    support is ApiResult.Success || support is ApiResult.HttpError && support.code == 404 ->
                        "This server doesn’t currently offer collection drafts. Your idea hasn’t been sent."
                    support is ApiResult.HttpError && support.code in listOf(401, 403) ->
                        "Reconnect to check builder availability. Your idea hasn’t been sent."
                    else -> "Couldn’t check the builder. Check your connection and try Build draft again."
                }
                if (problem != null) {
                    mutable.value = state.value.copy(busy = false, message = problem)
                    if (support is ApiResult.HttpError && support.code == 403) ContentAccessAuthority.stale(b.scope)
                    return@launch
                }
            }
            if (!persist(b, token, record)) return@launch
            onRecorded()
            mutable.value = state.value.copy(record = record, phase = DiscoveryReviewPhase.Running, message = null,
                progress = null, progressSequence = -1, progressRun = null, missedStatus = false)
            submit(b, token)
            if (valid(b, token)) reconcile(b, token, retry = false)
        }
    }

    /** Read-only reattachment is available even after the first restore failed. */
    fun check() {
        val b = binding?.takeIf(current) ?: return
        if (state.value.pending) recover(retry = false)
        else if (state.value.stalled) {
            binding = null
            bind(b)
        }
    }

    fun setAside(visit: String) {
        val shown = state.value
        if (!shown.canSetAside || shown.visitId != visit) return
        moveDraft { journal, namespace -> journal.setAside(namespace, shown.record?.pending?.requestId) }
    }

    fun reopen(visit: String, key: String) {
        val shown = state.value
        if (!shown.canReopen || shown.visitId != visit || shown.paused.none { it.key == key }) return
        moveDraft { journal, namespace -> journal.reopen(namespace, key, shown.record) }
    }

    private fun moveDraft(action: (PausableDraftStore, DiscoveryReviewScope) -> Unit) {
        val b = binding?.takeIf(current) ?: return
        val journal = store as? PausableDraftStore ?: return
        val namespace = scope(b) ?: return
        generation++
        val token = generation
        job?.cancel()
        cancelConsideredRead()
        mutable.value = state.value.copy(busy = true, phase = DiscoveryReviewPhase.Restoring)
        job = jobs.launch {
            try {
                writes.withLock {
                    if (valid(b, token)) withContext(io) { action(journal, namespace) }
                }
            } catch (cancelled: CancellationException) {
                throw cancelled
            } catch (_: Exception) {
                if (valid(b, token)) unknown("The stored draft changed. Check again to reload it.", blocked = true)
                return@launch
            }
            if (!valid(b, token)) return@launch
            binding = null
            bind(b)
        }
    }

    fun retryOriginal() = recover(retry = true)
    private fun recover(retry: Boolean) {
        val b = binding?.takeIf(current) ?: return
        if (state.value.busy || !state.value.pending) return
        if (retry && (state.value.record?.cancelRequested == true || state.value.phase != DiscoveryReviewPhase.Unknown)) return
        if (retry && state.value.record?.authority?.matches(grant(b) ?: return) != true) {
            unknown("Library access changed. Check the original draft or set it aside.", blocked = true); return
        }
        generation++; job?.cancel(); val token = generation
        mutable.value = state.value.copy(phase = DiscoveryReviewPhase.Running, busy = true, message = null)
        job = jobs.launch { reconcile(b, token, retry) }
    }

    fun cancel() {
        val b = binding?.takeIf(current) ?: return
        val record = state.value.record?.takeIf { it.pending != null } ?: return
        generation++; job?.cancel(); val token = generation
        mutable.value = state.value.copy(busy = true)
        job = jobs.launch {
            val cancelled = record.copy(cancelRequested = true)
            if (!persist(b, token, cancelled)) return@launch
            mutable.value = state.value.copy(record = cancelled, phase = DiscoveryReviewPhase.Running)
            reconcile(b, token, retry = false)
        }
    }

    private suspend fun submit(b: PhoneSearchBinding, token: Long) {
        if (!valid(b, token)) return
        val record = state.value.record ?: return
        val command = record.pending ?: return
        val result = transport.submitDiscoveryCommand(b.scope, command)
        if (!valid(b, token)) return
        if (result is ApiResult.HttpError && result.code in listOf(400, 422)) {
            val denied = record.copy(submissionRejected = true)
            if (persist(b, token, denied)) mutable.value = state.value.copy(record = denied)
        }
        if (result is ApiResult.HttpError && result.code == 403) ContentAccessAuthority.stale(b.scope)
        // Submission alone cannot establish a proposal, refusal or absence. Read the request identity.
    }

    private suspend fun reconcile(b: PhoneSearchBinding, token: Long, retry: Boolean) {
        var allowRetry = retry
        var cancellationSent: String? = null
        var cancellationUnconfirmed = false
        var tracking = false
        while (valid(b, token)) {
            val record = state.value.record ?: return
            val command = record.pending ?: return
            val result = transport.readDiscoveryOperation(b.scope, command.requestId)
            if (!valid(b, token)) return
            // A missed status read after acceptance can recover without ever
            // retrying the submission. Persistent failures keep the journal.
            if (tracking && (result is ApiResult.NetworkError ||
                    result is ApiResult.HttpError && result.code in listOf(408, 502, 503, 504))) {
                tracking = false
                mutable.value = state.value.copy(missedStatus = true)
                delay(2 * pollMillis)
                continue
            }
            when (result) {
                is ApiResult.Success -> {
                    if (!valid(b, token)) return
                    val incoming = result.data
                    val error = admission(incoming, record, command.requestId, b)
                    if (error != null) { unknown(error, blocked = true); return }
                    val last = state.value
                    if (last.progressRun != null && incoming.record.runId != last.progressRun) {
                        unknown("The draft no longer matches the original run.", blocked = true)
                        return
                    }
                    // A status read can update the sampled time without advancing
                    // the event sequence. Do not apply an older measurement.
                    val delayed = incoming.progress?.let { it.sequence < last.progressSequence } == true
                    val operation = if (delayed) incoming.copy(progress = null) else incoming
                    when (operation.record.status) {
                        "queued", "running" -> {
                            tracking = true
                            mutable.value = last.copy(
                                progress = if (delayed) last.progress else operation.progress,
                                progressSequence = operation.progress?.sequence ?: last.progressSequence,
                                progressRun = operation.record.runId, missedStatus = false,
                            )
                            val proposal = operation.record.proposalId!!
                            if (record.cancelRequested && cancellationSent != proposal) {
                                val cancellation = transport.cancelReviewedDiscovery(b.scope, proposal)
                                if (!valid(b, token)) return
                                cancellationSent = proposal
                                cancellationUnconfirmed = cancellation !is ApiResult.Success
                            } else if (cancellationUnconfirmed) {
                                // A lost cancellation response may still have taken effect.
                                // We have now checked the operation again and it is still running.
                                unknown("Cancellation hasn’t been confirmed. Check again or set the draft aside.")
                                return
                            }
                        }
                        "succeeded", "failed", "cancelled" -> {
                            val success = operation.record.status == "succeeded" && !record.cancelRequested
                            val newDiscovery = command.kind == DiscoveryCommandKind.Discover
                            val choices = if (success) operation.record.proposal!!.choices else emptyList()
                            val settled = record.copy(current = if (success) operation else record.current, pending = null,
                                cancelRequested = false, resolvedRequestId = command.requestId,
                                draft = if (success) null else record.draft,
                                saveTitle = if (success) null else record.saveTitle,
                                savePinned = if (success) emptyList() else record.savePinned,
                                kept = if (success && newDiscovery) emptyList() else record.kept,
                                excluded = if (success && newDiscovery) emptyList() else record.excluded,
                                selected = if (!success) record.selected else if (newDiscovery) emptyList() else record.selected.filter { id -> choices.any { it.mediaId == id } },
                                retainedChoices = (choices + record.retainedChoices).distinctBy { it.mediaId }.take(512),
                                history = if (success) record.archivedCurrent() else record.history,
                                additions = if (success) emptyList() else record.additions, consideredView = null)
                            if (!persist(b, token, settled)) return
                            mutable.value = state.value.copy(record = settled, busy = false, progress = null,
                                progressRun = null, progressSequence = -1, missedStatus = false,
                                phase = if (settled.current != null) DiscoveryReviewPhase.Ready else DiscoveryReviewPhase.Failed,
                                additionsVerified = success || state.value.additionsVerified,
                                message = when {
                                    success -> null
                                    record.cancelRequested || operation.record.status == "cancelled" ->
                                        if (record.current == null) "Draft cancelled." else "Change cancelled. Your previous picks are still here."
                                    record.current == null -> "The draft could not be completed. Try another description."
                                    else -> "This change could not be completed. Your previous picks are still here."
                                })
                            return
                        }
                        else -> { unknown("The server returned an unknown draft status.", blocked = true); return }
                    }
                }
                is ApiResult.HttpError -> {
                    if (!valid(b, token)) return
                    when {
                        result.code in listOf(401, 403) -> {
                            unknown("Reconnect to check this draft, or set it aside to work on another idea.", blocked = true)
                            if (result.code == 403) ContentAccessAuthority.stale(b.scope)
                            return
                        }
                        result.code == 410 -> {
                            val retired = record.copy(pending = null, cancelRequested = false, resolvedRequestId = command.requestId)
                            if (!persist(b, token, retired)) return
                            mutable.value = state.value.copy(record = retired, phase = if (retired.current == null) DiscoveryReviewPhase.Retired else DiscoveryReviewPhase.Ready,
                                busy = false, message = "This draft request has expired. You can start another draft."); return
                        }
                        result.code == 404 && record.submissionRejected && record.authority.matches(grant(b)!!) -> {
                            val rejected = record.copy(pending = null, cancelRequested = false, resolvedRequestId = command.requestId)
                            if (!persist(b, token, rejected)) return
                            mutable.value = state.value.copy(record = rejected, busy = false,
                                phase = if (rejected.current != null) DiscoveryReviewPhase.Ready else DiscoveryReviewPhase.Failed,
                                message = "The server declined this draft. Edit your description and try again."); return
                        }
                        result.code == 404 && allowRetry -> {
                            allowRetry = false; submit(b, token)
                        }
                        else -> { unknown(if (result.code == 409) "Your library changed. Check again or set this draft aside." else
                            "The server hasn’t confirmed this draft. Check its status or set it aside.", blocked = result.code == 409 || !record.authority.matches(grant(b)!!)); return }
                    }
                }
                else -> { if (valid(b, token)) unknown("The server hasn’t confirmed this draft. Check its status or set it aside.", blocked = !record.authority.matches(grant(b)!!)); return }
            }
            delay(pollMillis)
        }
    }

    private fun admission(operation: DiscoveryOperation, record: DiscoveryReviewRecord, requestId: String, b: PhoneSearchBinding): String? {
        val access = grant(b) ?: return "Library access changed."
        operation.admissionError(access, requestId)?.let { return it }
        val requestedFilters = try {
            record.filters.toDiscoveryFilters()
        } catch (_: IllegalArgumentException) {
            // Older journals may still contain search-only filters. Preserve
            // their exact command but never render or submit a different one.
            return "This draft uses unsupported filters. Set it aside to start a new idea."
        }
        if (operation.rule.prompt != record.query || operation.rule.libraryIds.toSet() != record.filters.libraryIds.toSet() ||
            operation.rule.useWatchHistory || !operation.rule.filters.preserves(requestedFilters) ||
            operation.rule.originalFilters?.preserves(requestedFilters) != true)
            return "The draft’s description or filters changed. Check the original request."
        if (record.pending?.kind == DiscoveryCommandKind.Discover) {
            val requested = DiscoveryCommandJson.decodeFromString<DiscoveryRequest>(record.pending.body)
            if (operation.refinement != null || operation.rule.pipeline != requested.pipeline || operation.rule.targetCount != requested.targetCount ||
                operation.rule.referenceMediaIds != requested.referenceMediaIds || operation.rule.language != requested.language)
                return "These settings don’t match the draft you requested."
        }
        if (record.pending?.kind == DiscoveryCommandKind.Refine) {
            val requested = DiscoveryCommandJson.decodeFromString<DiscoveryRefinementRequest>(record.pending.body)
            if (operation.refinement != requested) return "This refinement belongs to another review."
            if (operation.record.status == "succeeded" && (requested.keepMediaIds.any { id -> operation.record.proposal!!.choices.none { it.mediaId == id } } ||
                operation.record.proposal!!.choices.any { it.mediaId in requested.excludeMediaIds })) return "This refinement did not preserve your kept and excluded titles."
        }
        return null
    }

    private fun unknown(message: String, blocked: Boolean = false) {
        mutable.value = state.value.copy(phase = if (blocked) DiscoveryReviewPhase.Blocked else DiscoveryReviewPhase.Unknown, busy = false, message = message, missedStatus = false, considered = state.value.considered.copy(loading = false))
    }
    private suspend fun persist(b: PhoneSearchBinding, token: Long, record: DiscoveryReviewRecord): Boolean {
        if (!valid(b, token)) return false
        return try {
            val namespace = scope(b) ?: return false
            writes.withLock { if (valid(b, token)) withContext(io) { store.write(namespace, record) } }
            valid(b, token)
        } catch (cancelled: CancellationException) { throw cancelled }
        catch (_: Exception) {
            if (valid(b, token)) unknown("Couldn’t store your changes. Check the saved draft before continuing.", blocked = true)
            false
        }
    }

    /** Local edits are durably serialized before another command or Save capture can be admitted. */
    private fun edit(transform: (DiscoveryReviewRecord) -> DiscoveryReviewRecord) = editThen(transform, {})
    private fun editThen(transform: (DiscoveryReviewRecord) -> DiscoveryReviewRecord, after: () -> Unit) {
        val b = binding?.takeIf(current) ?: return
        if (state.value.phase != DiscoveryReviewPhase.Ready || !state.value.additionsVerified || state.value.pending || state.value.record?.current == null) return
        val record = state.value.record ?: return
        if (!record.authority.matches(grant(b) ?: return)) return
        val next = transform(record)
        if (next == record) return
        generation++; val token = generation
        // Publish text/decisions synchronously for IME and repeated touch events. Writes remain ordered.
        mutable.value = state.value.copy(record = next, busy = true, message = null)
        job = jobs.launch {
            if (persist(b, token, next)) { mutable.value = state.value.copy(busy = false); after() }
        }
    }
    fun toggleSelection(id: SearchMediaId) = edit { record -> if (id !in state.value.reviewedIds) record else
        record.copy(selected = if (id in record.selected) record.selected - id else record.selected + id) }
    fun toggleKeep(id: SearchMediaId) = edit { record -> if (id !in state.value.reviewedIds) record else
        record.copy(kept = if (id in record.kept) record.kept - id else record.kept + id) }
    fun exclude(id: SearchMediaId) = edit { record -> if (id !in state.value.reviewedIds || record.excluded.size >= 256) record else
        record.copy(excluded = record.excluded + id, selected = record.selected - id, kept = record.kept - id, saveTitle = null, savePinned = emptyList()) }
    fun reconsider(id: SearchMediaId) {
        val record = state.value.record ?: return
        if (record.current?.rule?.filters?.excludeMediaIds?.contains(id) == true) {
            val earlier = record.history.lastOrNull { checkpoint -> (checkpoint.operation.record.proposal?.choices.orEmpty().map { it.mediaId } + checkpoint.additions.map { it.mediaId }).contains(id) &&
                id !in checkpoint.operation.rule.filters.excludeMediaIds }
            if (earlier != null) visitHistory(earlier.operation.requestId, reconsider = id)
            else mutable.value = state.value.copy(message = "Your original description excluded this title. Start a new idea to include it.")
        } else edit { it.copy(excluded = it.excluded - id, saveTitle = null) }
    }

    /** History restores an actual immutable server operation, never a locally reconstructed rule. */
    fun visitHistory(requestId: String, reconsider: SearchMediaId? = null) {
        val b = binding?.takeIf(current) ?: return
        val record = state.value.record ?: return
        if (!state.value.editable) return
        val checkpoint = record.history.firstOrNull { it.operation.requestId == requestId } ?: return
        val previousPhase = state.value.phase
        val previousVerification = state.value.additionsVerified
        generation++; val token = generation
        mutable.value = state.value.copy(busy = true)
        job = jobs.launch {
            val read = transport.readDiscoveryOperation(b.scope, requestId)
            if (!valid(b, token)) return@launch
            if (read !is ApiResult.Success || admission(read.data, record.copy(pending = null), requestId, b) != null ||
                read.data.record.status != "succeeded" || read.data.record.proposalId != checkpoint.operation.record.proposalId ||
                read.data.proposalRevision != checkpoint.operation.proposalRevision) {
                mutable.value = state.value.copy(busy = false, message = "This earlier review could not be restored. Your current review is retained.")
                return@launch
            }
            val next = record.copy(current = read.data, selected = checkpoint.selected, kept = checkpoint.kept,
                excluded = checkpoint.excluded - listOfNotNull(reconsider).toSet(), draft = null, saveTitle = null, savePinned = emptyList(),
                history = record.archivedCurrent(), additions = checkpoint.additions, consideredView = null)
            val rebuilt = restoreAdded(b, token, next, publishFailure = false)
            if (rebuilt == null) {
                if (valid(b, token)) mutable.value = state.value.copy(phase = previousPhase, busy = false, additionsVerified = previousVerification,
                    message = "This earlier review's added titles could not be verified. Your current review is retained.")
                return@launch
            }
            if (!persist(b, token, rebuilt)) return@launch
            mutable.value = state.value.copy(record = rebuilt, busy = false, additionsVerified = true, considered = DiscoveryConsideredState(), visitId = UUID.randomUUID().toString(),
                message = if (reconsider == null) "Earlier review restored. Later refinements remain in history." else
                    "Returned to the earlier review so this title can be reconsidered. Later refinements remain in history.")
        }
    }
    fun refine(target: DiscoveryRefinementTarget = DiscoveryRefinementTarget.Results, instruction: String = "") = edit { record ->
        val operation = record.current!!
        record.copy(draft = DiscoveryRefinementDraft(operation.record.proposalId!!, operation.proposalRevision!!, target, instruction), saveTitle = null, consideredView = null)
    }
    fun editDraft(instruction: String) = edit { record -> record.copy(draft = record.draft?.copy(instruction = instruction, reviewing = false)) }
    fun draftScope(scope: DiscoveryDraftScope) = edit { record -> record.copy(draft = record.draft?.copy(scope = scope, reviewing = false)) }
    fun reviewDraft() { if (state.value.draftError == null) edit { it.copy(draft = it.draft?.copy(reviewing = true)) } }
    fun cancelDraft() = edit { it.copy(draft = null) }
    fun continueRefinement(evaluation: Boolean = false) {
        val review = state.value
        val record = review.record ?: return
        if (!review.editable || evaluation && !review.canContinueEvaluation) return
        if (!evaluation && (review.draftError != null || record.draft?.let { it.reviewing || it.isFollowUp } != true)) return
        val operation = record.current ?: return
        val draft = record.draft
        if (!evaluation && (draft?.proposalId != operation.record.proposalId || draft?.proposalRevision != operation.proposalRevision)) return
        val parentIds = review.workingIds
        val selectedScope = !evaluation && draft?.scope == DiscoveryDraftScope.Selection
        val protectedAdditions = record.additions.map { it.mediaId }.filter { it !in record.excluded && (!selectedScope || it !in record.selected) }
        val command = DiscoveryPreparedCommand.refine(DiscoveryRefinementRequest(UUID.randomUUID().toString(), operation.record.proposalId!!,
            operation.proposalRevision!!, parentIds, continueEvaluation = evaluation,
            scope = if (!evaluation && draft?.scope == DiscoveryDraftScope.Selection) DiscoveryRefinementScope.Selection(record.selected.filter { it in review.reviewedIds }) else DiscoveryRefinementScope.Remaining,
            steering = if (evaluation) DiscoverySteering(DiscoveryRefinementTarget.Results, "") else DiscoverySteering(draft!!.target, draft.instruction.trim()),
            keepMediaIds = (record.kept + protectedAdditions).distinct().filter { it in parentIds }, excludeMediaIds = record.excluded.filter { it in parentIds }))
        begin(record.copy(pending = command, cancelRequested = false, submissionRejected = false, saveTitle = null, consideredView = null))
    }
    fun reviewSave() {
        if (!state.value.editable) return
        mutable.value = state.value.copy(visitId = UUID.randomUUID().toString())
        edit { it.copy(draft = null, saveTitle = it.current!!.rule.prompt.take(100), savePinned = emptyList(), consideredView = null) }
    }
    fun saveTitle(title: String) = edit { it.copy(saveTitle = title) }
    fun toggleSavePin(id: SearchMediaId) = edit { if (it.saveTitle == null || id !in state.value.reviewedIds) it else
        it.copy(savePinned = if (id in it.savePinned) it.savePinned - id else it.savePinned + id) }
    fun closeSave() = edit { it.copy(saveTitle = null, savePinned = emptyList()) }
    private var consideredJob: Job? = null
    private var consideredGeneration = 0L
    private var consideredTotal: Pair<DiscoveryConsideredBinding, Long>? = null
    private fun cancelConsideredRead() { consideredGeneration++; consideredJob?.cancel(); consideredJob = null }
    private fun consideredCurrent(b: PhoneSearchBinding, token: Long, operation: DiscoveryOperation, view: DiscoveryConsideredView): Boolean =
        !closed && binding == b && current(b) && consideredGeneration == token &&
            state.value.record?.current?.let { it.authority == operation.authority && it.consideredBinding() == operation.consideredBinding() } == true &&
            grant(b)?.let(operation.authority::matches) == true && state.value.record?.consideredView == view && !state.value.pending

    fun openConsidered() {
        if (!state.value.canBrowseConsidered) return
        if (state.value.consideredOpen) { fetchConsidered(); return }
        navigateConsidered(DiscoveryConsideredView())
    }
    fun closeConsidered() {
        cancelConsideredRead()
        if (state.value.record?.consideredView == null) return
        if (state.value.phase == DiscoveryReviewPhase.Ready && state.value.additionsVerified && !state.value.pending) edit { it.copy(consideredView = null) }
        else mutable.value = state.value.copy(record = state.value.record?.copy(consideredView = null))
    }
    fun nextConsidered() {
        val view = state.value.record?.consideredView ?: return
        val page = state.value.considered.takeIf { it.view == view && !it.loading }?.page ?: return
        val cursor = page.nextCursor ?: return
        if (cursor == view.cursor || cursor in view.history) {
            mutable.value = state.value.copy(considered = state.value.considered.copy(error = "These stored pages could not advance. Return to your review.")); return
        }
        navigateConsidered(view.copy(cursor = cursor, history = view.history + listOf(view.cursor)))
    }
    fun previousConsidered() {
        val view = state.value.record?.consideredView ?: return
        if (view.history.isEmpty() || state.value.considered.loading) return
        navigateConsidered(view.copy(cursor = view.history.last(), history = view.history.dropLast(1)))
    }
    fun sortConsidered(sort: DiscoveryConsideredSort) {
        if (state.value.record?.consideredView?.sort == sort) return
        navigateConsidered(DiscoveryConsideredView(sort = sort))
    }
    private fun navigateConsidered(view: DiscoveryConsideredView) {
        if (!state.value.canBrowseConsidered) return
        cancelConsideredRead()
        mutable.value = state.value.copy(considered = state.value.considered.copy(loading = true, error = null))
        editThen({ it.copy(consideredView = view) }) { fetchConsidered() }
    }
    fun retryConsidered() { if (state.value.canBrowseConsidered && !state.value.considered.loading) fetchConsidered(force = true) }
    private fun fetchConsidered(force: Boolean = false) {
        val b = binding?.takeIf(current) ?: return
        val record = state.value.record ?: return
        val operation = record.current ?: return
        val snapshot = operation.consideredBinding() ?: return
        val view = record.consideredView ?: return
        if (!state.value.editable) return
        val old = state.value.considered
        if (!force && old.binding == snapshot && old.view == view && old.page != null) {
            mutable.value = state.value.copy(considered = old.copy(loading = false, error = null)); return
        }
        cancelConsideredRead(); val token = consideredGeneration
        mutable.value = state.value.copy(considered = DiscoveryConsideredState(snapshot, view, loading = true))
        consideredJob = jobs.launch {
            val result = transport.readConsidered(b.scope, snapshot.proposalId, view.cursor, view.sort)
            if (!consideredCurrent(b, token, operation, view)) return@launch
            if (result is ApiResult.HttpError && result.code in listOf(401, 403)) {
                blockReviewAccess(b, result.code)
                return@launch
            }
            val access = grant(b) ?: return@launch
            val page = (result as? ApiResult.Success)?.data
            val accepted = page?.takeIf { snapshot.admits(it, operation, access, view.cursor) && (it.nextCursor == null || it.nextCursor !in view.history) &&
                (consideredTotal?.takeIf { known -> known.first == snapshot }?.second?.let { total -> total == it.total } != false) }
            if (accepted != null) consideredTotal = snapshot to accepted.total
            mutable.value = state.value.copy(considered = DiscoveryConsideredState(snapshot, view, accepted, error = if (accepted != null) null else
                if (page != null || result is ApiResult.HttpError && result.code in listOf(409, 410)) "These stored titles no longer match this review. Return to your review."
                else "Stored titles could not be loaded. Retry this page."))
        }
    }
    fun toggleConsidered(id: SearchMediaId) {
        val review = state.value
        val view = review.record?.consideredView ?: return
        val page = review.considered.takeIf { !it.loading && it.view == view && it.binding == review.record.current?.consideredBinding() }?.page ?: return
        val candidate = page.items.firstOrNull { it.mediaId == id && it.addable } ?: return
        val primary = review.record.current?.record?.proposal?.choices.orEmpty().map { it.mediaId }
        if (id in primary || id in review.record.excluded) return
        edit { record ->
            if (record.additions.any { it.mediaId == id }) record.copy(additions = record.additions.filter { it.mediaId != id },
                selected = record.selected - id, kept = record.kept - id, excluded = record.excluded - id, savePinned = record.savePinned - id,
                draft = record.draft?.let { draft -> if (when (val target = draft.target) {
                    DiscoveryRefinementTarget.Results -> false
                    is DiscoveryRefinementTarget.Title -> target.mediaId == id
                    is DiscoveryRefinementTarget.Quality -> target.mediaId == id
                }) draft.copy(target = DiscoveryRefinementTarget.Results) else draft })
            else record.copy(additions = record.additions + candidate)
        }
    }
    fun addConsideredPage(type: SearchMediaType) {
        val review = state.value
        val view = review.record?.consideredView ?: return
        val page = review.considered.takeIf { !it.loading && it.view == view && it.binding == review.record.current?.consideredBinding() }?.page ?: return
        val currentIds = review.workingIds.toSet()
        val candidates = page.items.filter { it.mediaId.type == type && it.addable && it.mediaId !in currentIds && it.mediaId !in review.record.excluded }
        if (candidates.isNotEmpty()) edit { it.copy(additions = it.additions + candidates) }
    }

    private fun blockReviewAccess(b: PhoneSearchBinding, code: Int) {
        // Redact the previous cards and retire their callbacks. Keep the
        // binding for Check again, which reloads this account's file.
        generation++
        cancelConsideredRead()
        consideredTotal = null
        val previous = state.value
        mutable.value = DiscoveryReviewState(
            phase = DiscoveryReviewPhase.Blocked,
            message = "Reconnect to check the titles in this draft.",
            canPause = previous.canPause,
            paused = previous.paused,
        )
        if (code == 403) ContentAccessAuthority.stale(b.scope)
    }

    private suspend fun restoreAdded(b: PhoneSearchBinding, token: Long, record: DiscoveryReviewRecord, publishFailure: Boolean = true): DiscoveryReviewRecord? {
        if (record.additions.isEmpty()) return record
        val operation = record.current
        val snapshot = operation?.consideredBinding()
        if (operation == null || snapshot == null) {
            if (publishFailure) unknown("The server can’t verify the extra titles. Check again or set this draft aside.", blocked = true)
            return null
        }
        val rebuilt = ArrayList<DiscoveryConsideredCandidate>(record.additions.size)
        for (chunk in record.additions.chunked(CONSIDERED_PAGE_SIZE)) {
            if (!valid(b, token)) return null
            val ids = chunk.map { it.mediaId }
            val result = transport.lookupConsidered(b.scope, snapshot.proposalId, ids)
            if (!valid(b, token)) return null
            if (result is ApiResult.HttpError && result.code in listOf(401, 403)) {
                blockReviewAccess(b, result.code)
                return null
            }
            val page = (result as? ApiResult.Success)?.data
            val access = grant(b) ?: return null
            if (page == null || !snapshot.admits(page, operation, access, null, ids) || page.items.any { !it.addable } ||
                page.items.any { fresh -> chunk.first { it.mediaId == fresh.mediaId }.evidenceHash != fresh.evidenceHash }) {
                if (publishFailure) mutable.value = state.value.copy(phase = DiscoveryReviewPhase.Blocked, busy = false, additionsVerified = false,
                    message = "Added titles could not be verified for this review. Retry their read before editing or saving.")
                return null
            }
            val byId = page.items.associateBy { it.mediaId }
            ids.forEach { rebuilt += byId.getValue(it) }
        }
        return record.copy(additions = rebuilt)
    }
    fun retryAddedTitles() {
        val b = binding?.takeIf(current) ?: return
        val record = state.value.record?.takeIf { it.current != null && it.pending == null && it.additions.isNotEmpty() } ?: return
        if (state.value.busy || state.value.additionsVerified || !record.authority.matches(grant(b) ?: return)) return
        generation++; val token = generation
        mutable.value = state.value.copy(phase = DiscoveryReviewPhase.Restoring, busy = true, message = null)
        job = jobs.launch {
            val restored = restoreAdded(b, token, record) ?: return@launch
            if (valid(b, token)) { mutable.value = state.value.copy(record = restored, phase = DiscoveryReviewPhase.Ready, busy = false, additionsVerified = true); fetchConsidered() }
        }
    }

    fun acceptCollectionRecovery(outcome: DiscoveryCollectionRecoveryOutcome) {
        val b = binding?.takeIf(current) ?: return
        if (state.value.visitId != outcome.reviewVisitId || !outcome.binding.index.matchesCache(b.scope)) return
        mutable.value = state.value.copy(collectionRecovery = outcome)
    }
    fun invalidate() { cancelConsideredRead(); consideredTotal = null; generation++; job?.cancel(); job = null; binding = null; mutable.value = DiscoveryReviewState() }
    fun close() { closed = true; invalidate() }
}

private fun DiscoveryHardFilters.preserves(required: DiscoveryHardFilters) =
    (required.mediaKinds.isEmpty() || mediaKinds.isNotEmpty() && required.mediaKinds.containsAll(mediaKinds)) &&
        (required.genresAny.isEmpty() || genresAny.isNotEmpty() && required.genresAny.containsAll(genresAny)) && genresAll.containsAll(required.genresAll) &&
        (required.minYear == null || minYear != null && minYear >= required.minYear) &&
        (required.maxYear == null || maxYear != null && maxYear <= required.maxYear) &&
        (required.maxRuntimeMinutes == null || maxRuntimeMinutes != null && maxRuntimeMinutes <= required.maxRuntimeMinutes) &&
        excludeMediaIds.containsAll(required.excludeMediaIds) && (!required.availableOnly || availableOnly)
