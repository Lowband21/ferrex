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
    private val maxPolls: Int = 380,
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

    fun bind(b: PhoneSearchBinding, query: String, filters: SearchMediaFilters) {
        if (binding == b && (state.value.record == null || state.value.record?.let { it.query == query.trim() && it.filters == filters } == true)) return
        generation++; job?.cancel(); binding = b
        val token = generation
        mutable.value = DiscoveryReviewState()
        job = jobs.launch {
            val namespace = scope(b) ?: return@launch
            val restored = try { withContext(io) { store.read(namespace) } } catch (_: Exception) {
                if (valid(b, token)) mutable.value = state.value.copy(phase = DiscoveryReviewPhase.Blocked, message = "Discovery recovery could not be read. Reopen the app before starting another request.")
                return@launch
            }
            if (!valid(b, token)) return@launch
            if (restored == null || restored.pending == null && (restored.query != query.trim() || restored.filters != filters)) {
                mutable.value = state.value.copy(phase = DiscoveryReviewPhase.Ready); return@launch
            }
            if (!restored.authority.matches(grant(b)!!)) {
                // No old cards or executable commands enter a replacement access epoch.
                if (restored.pending == null) mutable.value = state.value.copy(phase = DiscoveryReviewPhase.Ready,
                    message = "Library access changed. Start a new Discover request to review current suggestions.")
                else {
                    mutable.value = state.value.copy(phase = DiscoveryReviewPhase.Blocked, busy = true,
                        record = restored.copy(current = null, retainedChoices = emptyList(), selected = emptyList(), kept = emptyList(),
                            excluded = emptyList(), history = emptyList(), draft = null, saveTitle = null, savePinned = emptyList()),
                        message = "Library access changed. Only checking the original request is available.")
                    reconcile(b, token, retry = false)
                }
                return@launch
            }
            mutable.value = state.value.copy(record = restored.copy(current = null), phase = DiscoveryReviewPhase.Restoring, busy = true)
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
                        if (error == null && read.data.record.status == "succeeded")
                            mutable.value = state.value.copy(record = restored.copy(current = read.data), phase = DiscoveryReviewPhase.Ready, busy = false)
                        else mutable.value = state.value.copy(record = null, phase = DiscoveryReviewPhase.Blocked, busy = false,
                            message = error ?: "This saved Discover result is no longer available.")
                    }
                    else -> if (valid(b, token)) mutable.value = state.value.copy(record = null, phase = DiscoveryReviewPhase.Blocked, busy = false,
                        message = "Reconnect to restore the reviewed Discover result.")
                }
            } else mutable.value = state.value.copy(record = restored, phase = DiscoveryReviewPhase.Ready, busy = false)
        }
    }

    fun start(query: String, filters: SearchMediaFilters) {
        val b = binding?.takeIf(current) ?: return
        if (state.value.busy || state.value.pending || state.value.phase == DiscoveryReviewPhase.Blocked) return
        if (query.trim().toByteArray(Charsets.UTF_8).size > 2048) {
            mutable.value = state.value.copy(message = "Use up to 2048 UTF-8 bytes for a Discover intention."); return
        }
        val access = grant(b) ?: return
        val command = try { DiscoveryPreparedCommand.discover(DiscoveryRequest(prompt = query.trim(), pipeline = DiscoveryPipelineOptions(),
            libraryIds = filters.libraryIds, filters = filters.toDiscoveryFilters())) } catch (error: IllegalArgumentException) {
            mutable.value = state.value.copy(message = error.message ?: "Discover cannot preserve these filters."); return
        }
        val fresh = DiscoveryReviewRecord(origin = b.scope.canonicalServerUrl,
            authority = DiscoveryAuthority(access.accountId, access.serverId, access.policyRevision, access.corpusRevision),
            query = query.trim(), filters = filters, pending = command)
        val record = state.value.record?.takeIf { it.authority == fresh.authority && it.origin == fresh.origin &&
            it.query == fresh.query && it.filters == fresh.filters && it.current != null }?.copy(
                pending = command, cancelRequested = false, submissionRejected = false) ?: fresh
        begin(record)
    }

    private fun begin(record: DiscoveryReviewRecord) {
        val b = binding?.takeIf(current) ?: return
        if (state.value.busy || state.value.pending) return
        generation++; job?.cancel(); val token = generation
        mutable.value = state.value.copy(busy = true, message = null)
        job = jobs.launch {
            if (!persist(b, token, record)) return@launch
            mutable.value = state.value.copy(record = record, phase = DiscoveryReviewPhase.Running)
            submit(b, token)
            if (valid(b, token)) reconcile(b, token, retry = false)
        }
    }

    fun check() = recover(retry = false)
    fun retryOriginal() = recover(retry = true)
    private fun recover(retry: Boolean) {
        val b = binding?.takeIf(current) ?: return
        if (state.value.busy || !state.value.pending) return
        if (retry && state.value.record?.authority?.matches(grant(b) ?: return) != true) {
            unknown("Library access changed. Only checking the original request is available.", blocked = true); return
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
        if (result is ApiResult.HttpError && result.code in listOf(401, 403)) ContentAccessAuthority.invalidate(b.scope)
        // Submission alone cannot establish a proposal, refusal or absence. Read the request identity.
    }

    private suspend fun reconcile(b: PhoneSearchBinding, token: Long, retry: Boolean) {
        val finished = withTimeoutOrNull(190_000L) { reconcileReads(b, token, retry); true }
        if (finished == null && valid(b, token)) unknown("Discover is still unresolved. Check its status to continue waiting.")
    }
    private suspend fun reconcileReads(b: PhoneSearchBinding, token: Long, retry: Boolean) {
        var allowRetry = retry
        var cancellationSent: String? = null
        repeat(maxPolls) {
            if (!valid(b, token)) return
            val record = state.value.record ?: return
            val command = record.pending ?: return
            when (val result = transport.readDiscoveryOperation(b.scope, command.requestId)) {
                is ApiResult.Success -> {
                    if (!valid(b, token)) return
                    val operation = result.data
                    val error = admission(operation, record, command.requestId, b)
                    if (error != null) { unknown(error, blocked = true); return }
                    when (operation.record.status) {
                        "queued", "running" -> {
                            val proposal = operation.record.proposalId!!
                            if (record.cancelRequested && cancellationSent != proposal) {
                                transport.cancelReviewedDiscovery(b.scope, proposal); cancellationSent = proposal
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
                                history = if (success) record.archivedCurrent() else record.history)
                            if (!persist(b, token, settled)) return
                            mutable.value = state.value.copy(record = settled, busy = false,
                                phase = if (settled.current != null) DiscoveryReviewPhase.Ready else DiscoveryReviewPhase.Failed,
                                message = when { success -> null; record.cancelRequested -> "Discover cancelled. Your previous review is retained."
                                    else -> operation.record.error?.take(512) ?: "Discover could not complete. Your previous review is retained." })
                            return
                        }
                        else -> { unknown("The server returned an unsupported Discover state.", blocked = true); return }
                    }
                }
                is ApiResult.HttpError -> {
                    if (!valid(b, token)) return
                    when {
                        result.code in listOf(401, 403) -> { ContentAccessAuthority.invalidate(b.scope); return }
                        result.code == 410 -> {
                            val retired = record.copy(pending = null, cancelRequested = false, resolvedRequestId = command.requestId)
                            if (!persist(b, token, retired)) return
                            mutable.value = state.value.copy(record = retired, phase = if (retired.current == null) DiscoveryReviewPhase.Retired else DiscoveryReviewPhase.Ready,
                                busy = false, message = "This Discover request has retired. Your previous review is retained."); return
                        }
                        result.code == 404 && record.submissionRejected && record.authority.matches(grant(b)!!) -> {
                            val rejected = record.copy(pending = null, cancelRequested = false, resolvedRequestId = command.requestId)
                            if (!persist(b, token, rejected)) return
                            mutable.value = state.value.copy(record = rejected, busy = false,
                                phase = if (rejected.current != null) DiscoveryReviewPhase.Ready else DiscoveryReviewPhase.Failed,
                                message = "The server refused this Discover request. Edit the intention before trying again."); return
                        }
                        result.code == 404 && allowRetry -> {
                            allowRetry = false; submit(b, token)
                        }
                        else -> { unknown(if (result.code == 409) "Library access changed. This request remains unresolved." else
                            "The result is not confirmed. Check its status before continuing.", blocked = result.code == 409 || !record.authority.matches(grant(b)!!)); return }
                    }
                }
                else -> { if (valid(b, token)) unknown("The result is not confirmed. Check its status before continuing.", blocked = !record.authority.matches(grant(b)!!)); return }
            }
            delay(pollMillis)
        }
        if (valid(b, token)) unknown("Discover is still unresolved. Check its status to continue waiting.")
    }

    private fun admission(operation: DiscoveryOperation, record: DiscoveryReviewRecord, requestId: String, b: PhoneSearchBinding): String? {
        val access = grant(b) ?: return "Library access changed."
        operation.admissionError(access, requestId)?.let { return it }
        val requestedFilters = record.filters.toDiscoveryFilters()
        if (operation.rule.prompt != record.query || operation.rule.libraryIds.toSet() != record.filters.libraryIds.toSet() ||
            operation.rule.useWatchHistory || !operation.rule.filters.preserves(requestedFilters) ||
            operation.rule.originalFilters?.preserves(requestedFilters) != true)
            return "Discover could not preserve the reviewed intention and filters."
        if (record.pending?.kind == DiscoveryCommandKind.Discover) {
            val requested = DiscoveryCommandJson.decodeFromString<DiscoveryRequest>(record.pending.body)
            if (operation.refinement != null || operation.rule.pipeline != requested.pipeline || operation.rule.targetCount != requested.targetCount ||
                operation.rule.referenceMediaIds != requested.referenceMediaIds || operation.rule.language != requested.language)
                return "Discovery returned a different request contract."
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
        mutable.value = state.value.copy(phase = if (blocked) DiscoveryReviewPhase.Blocked else DiscoveryReviewPhase.Unknown, busy = false, message = message)
    }
    private suspend fun persist(b: PhoneSearchBinding, token: Long, record: DiscoveryReviewRecord): Boolean {
        if (!valid(b, token)) return false
        return try {
            val namespace = scope(b) ?: return false
            writes.withLock { if (valid(b, token)) withContext(io) { store.write(namespace, record) } }
            valid(b, token)
        } catch (cancelled: CancellationException) { throw cancelled }
        catch (_: Exception) {
            if (valid(b, token)) unknown("Discovery recovery could not be saved. Reopen the app before continuing.", blocked = true)
            false
        }
    }

    /** Local edits are durably serialized before another command or Save capture can be admitted. */
    private fun edit(transform: (DiscoveryReviewRecord) -> DiscoveryReviewRecord) {
        val b = binding?.takeIf(current) ?: return
        if (state.value.phase != DiscoveryReviewPhase.Ready || state.value.pending || state.value.record?.current == null) return
        val record = state.value.record ?: return
        val next = transform(record)
        if (next == record) return
        generation++; val token = generation
        // Publish text/decisions synchronously for IME and repeated touch events. Writes remain ordered.
        mutable.value = state.value.copy(record = next, busy = true, message = null)
        job = jobs.launch {
            if (persist(b, token, next)) mutable.value = state.value.copy(busy = false)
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
            val earlier = record.history.lastOrNull { checkpoint -> checkpoint.operation.record.proposal?.choices?.any { it.mediaId == id } == true &&
                id !in checkpoint.operation.rule.filters.excludeMediaIds }
            if (earlier != null) visitHistory(earlier.operation.requestId, reconsider = id)
            else mutable.value = state.value.copy(message = "This title was excluded by the original intention. Run Discover again to change that intention.")
        } else edit { it.copy(excluded = it.excluded - id, saveTitle = null) }
    }

    /** History restores an actual immutable server operation, never a locally reconstructed rule. */
    fun visitHistory(requestId: String, reconsider: SearchMediaId? = null) {
        val b = binding?.takeIf(current) ?: return
        val record = state.value.record ?: return
        if (!state.value.editable) return
        val checkpoint = record.history.firstOrNull { it.operation.requestId == requestId } ?: return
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
                history = record.archivedCurrent())
            if (!persist(b, token, next)) return@launch
            mutable.value = state.value.copy(record = next, busy = false, visitId = UUID.randomUUID().toString(),
                message = if (reconsider == null) "Earlier review restored. Later refinements remain in history." else
                    "Returned to the earlier review so this title can be reconsidered. Later refinements remain in history.")
        }
    }
    fun refine(target: DiscoveryRefinementTarget = DiscoveryRefinementTarget.Results, instruction: String = "") = edit { record ->
        val operation = record.current!!
        record.copy(draft = DiscoveryRefinementDraft(operation.record.proposalId!!, operation.proposalRevision!!, target, instruction), saveTitle = null)
    }
    fun editDraft(instruction: String) = edit { record -> record.copy(draft = record.draft?.copy(instruction = instruction, reviewing = false)) }
    fun draftScope(scope: DiscoveryDraftScope) = edit { record -> record.copy(draft = record.draft?.copy(scope = scope, reviewing = false)) }
    fun reviewDraft() { if (state.value.draftError == null) edit { it.copy(draft = it.draft?.copy(reviewing = true)) } }
    fun cancelDraft() = edit { it.copy(draft = null) }
    fun continueRefinement(evaluation: Boolean = false) {
        val review = state.value
        val record = review.record ?: return
        if (!review.editable || evaluation && !review.canContinueEvaluation || !evaluation && (record.draft?.reviewing != true || review.draftError != null)) return
        val operation = record.current ?: return
        val draft = record.draft
        if (!evaluation && (draft?.proposalId != operation.record.proposalId || draft?.proposalRevision != operation.proposalRevision)) return
        val parentIds = review.choices.map { it.mediaId }
        val command = DiscoveryPreparedCommand.refine(DiscoveryRefinementRequest(UUID.randomUUID().toString(), operation.record.proposalId!!,
            operation.proposalRevision!!, parentIds, continueEvaluation = evaluation,
            scope = if (!evaluation && draft?.scope == DiscoveryDraftScope.Selection) DiscoveryRefinementScope.Selection(record.selected.filter { it in review.reviewedIds }) else DiscoveryRefinementScope.Remaining,
            steering = if (evaluation) DiscoverySteering(DiscoveryRefinementTarget.Results, "") else DiscoverySteering(draft!!.target, draft.instruction.trim()),
            keepMediaIds = record.kept.filter { it in parentIds }, excludeMediaIds = record.excluded.filter { it in parentIds }))
        begin(record.copy(pending = command, cancelRequested = false, submissionRejected = false, saveTitle = null))
    }
    fun reviewSave() {
        if (!state.value.editable) return
        mutable.value = state.value.copy(visitId = UUID.randomUUID().toString())
        edit { it.copy(draft = null, saveTitle = it.current!!.rule.prompt.take(100), savePinned = emptyList()) }
    }
    fun saveTitle(title: String) = edit { it.copy(saveTitle = title) }
    fun toggleSavePin(id: SearchMediaId) = edit { if (it.saveTitle == null || id !in state.value.reviewedIds) it else
        it.copy(savePinned = if (id in it.savePinned) it.savePinned - id else it.savePinned + id) }
    fun closeSave() = edit { it.copy(saveTitle = null, savePinned = emptyList()) }
    fun acceptCollectionRecovery(outcome: DiscoveryCollectionRecoveryOutcome) {
        val b = binding?.takeIf(current) ?: return
        if (state.value.visitId != outcome.reviewVisitId || !outcome.binding.index.matchesCache(b.scope)) return
        mutable.value = state.value.copy(collectionRecovery = outcome)
    }
    fun invalidate() { generation++; job?.cancel(); job = null; binding = null; mutable.value = DiscoveryReviewState() }
    fun close() { closed = true; invalidate() }
}

private fun DiscoveryHardFilters.preserves(required: DiscoveryHardFilters) =
    (required.mediaKinds.isEmpty() || mediaKinds.isNotEmpty() && required.mediaKinds.containsAll(mediaKinds)) &&
        (required.genresAny.isEmpty() || genresAny.isNotEmpty() && required.genresAny.containsAll(genresAny)) && genresAll.containsAll(required.genresAll) &&
        (required.minYear == null || minYear != null && minYear >= required.minYear) &&
        (required.maxYear == null || maxYear != null && maxYear <= required.maxYear) &&
        (required.maxRuntimeMinutes == null || maxRuntimeMinutes != null && maxRuntimeMinutes <= required.maxRuntimeMinutes) &&
        excludeMediaIds.containsAll(required.excludeMediaIds) && (!required.availableOnly || availableOnly)
