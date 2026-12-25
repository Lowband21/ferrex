package com.ferrex.android.core.search

import com.ferrex.android.core.contentaccess.ContentAccessAuthority
import com.ferrex.android.core.library.ServerCacheScope
import com.ferrex.android.navigation.RouteRestoreBinding
import java.security.MessageDigest
import kotlinx.coroutines.*
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.collect
import kotlinx.serialization.json.*

internal data class PhoneSearchBinding(val scope: ServerCacheScope, val route: RouteRestoreBinding)

/**
 * One retained owner per destination. Only a collection builder owns a review
 * journal. Its idea field never enters the debounced library lookup path.
 */
internal class PhoneSearchController(
    private val jobs: CoroutineScope,
    private val search: suspend (ServerCacheScope, String, String?, SearchMediaFilters) -> MediaSearchOutcome,
    private val current: (PhoneSearchBinding) -> Boolean = { ContentAccessAuthority.isCurrent(it.scope) },
    private val permitted: (PhoneSearchBinding, String) -> Boolean = { b, id -> ContentAccessAuthority.permits(b.scope, id) },
    private val debounceMillis: Long = 350,
    internal val review: DiscoveryReviewController? = null,
    private val building: Boolean = review != null,
) {
    constructor(jobs: CoroutineScope, repository: MediaSearchRepository,
        buildCollections: Boolean = false,
        current: (PhoneSearchBinding) -> Boolean = { ContentAccessAuthority.isCurrent(it.scope) }) : this(jobs,
        { scope, query, cursor, filters -> repository.search(scope, query, cursor = cursor, filters = filters) },
        current = current, review = if (buildCollections) repository.reviewController(jobs, current) else null,
        building = buildCollections)

    private var binding: PhoneSearchBinding? = null
    private var presentationAccount: Pair<String, String?>? = null
    private var generation = 0L
    private var job: Job? = null
    private var closed = false
    private var visible = false
    // Matching the text of a previous draft is not a request to open it.
    private var editingIdea = false
    private val consumedCursors = mutableSetOf<String>()
    private val mutable = MutableStateFlow(PhoneSearchState())
    val state = mutable.asStateFlow()
    private val reviewJob = review?.let { owner -> jobs.launch { owner.state.collect { acceptReview(it) } } }

    fun bind(value: PhoneSearchBinding?, query: String, tab: PhoneSearchResultTab, filters: SearchMediaFilters, visible: Boolean) {
        if (closed) return
        this.visible = visible
        if (value == null || !current(value)) { invalidate(); return }
        val account = value.scope.canonicalServerUrl to value.scope.userId
        val hard = if (presentationAccount != null && presentationAccount != account) SearchMediaFilters() else filters.copy(groupType = null)
        presentationAccount = account
        val old = mutable.value
        val same = binding == value && old.query.trim() == query.trim() && old.hardFilters == hard
        if (same && (old.mode == PhoneSearchMode.Discovery || old.resultTab == tab)) {
            if (old.query != query || old.resultTab != tab) publish(old.copy(query = query, resultTab = tab))
            bindReview(value)
            if (visible && !building && state.value.phase == PhoneSearchPhase.Idle && query.trim().length >= 2) startSearch(debounce = true)
            return
        }
        if (binding != value) editingIdea = false
        binding = value
        reset(query, tab, hard)
        bindReview(value)
        if (visible && !building && query.trim().length >= 2) startSearch(debounce = true)
    }
    private fun bindReview(value: PhoneSearchBinding) {
        review?.let { owner ->
            owner.bind(value)
            // Query/tab/filter resets still need the retained review's explicit resume affordance.
            acceptReview(owner.state.value)
        }
    }
    private fun reset(query: String, tab: PhoneSearchResultTab, filters: SearchMediaFilters) {
        generation++; job?.cancel(); job = null; consumedCursors.clear()
        val mode = if (building) PhoneSearchMode.CollectionIdea else PhoneSearchMode.Search
        mutable.value = PhoneSearchState(identityKey = identity(query, filters, tab, mode), generation = generation, mode = mode,
            query = query, resultTab = tab, hardFilters = filters,
            phase = if (query.trim().length == 1) PhoneSearchPhase.KeepTyping else PhoneSearchPhase.Idle,
            canDiscover = false)
    }
    fun accepts(identity: String, generation: Long): Boolean = !closed && binding?.let(current) == true &&
        mutable.value.identityKey == identity && mutable.value.generation == generation
    fun isBound(value: PhoneSearchBinding) = !closed && binding == value && current(value)
    fun editQuery(value: String): Boolean {
        if (review?.state?.value?.pending == true || review?.state?.value?.busy == true) return false
        val b = binding ?: return false
        if (building) editingIdea = true
        bind(b, value, state.value.resultTab, state.value.hardFilters, visible)
        return true
    }
    fun selectTab(value: PhoneSearchResultTab) { binding?.let { bind(it, state.value.query, value, state.value.hardFilters, visible) } }
    fun editFilters(value: SearchMediaFilters) { if (review?.state?.value?.pending != true && review?.state?.value?.busy != true)
        binding?.let { bind(it, state.value.query, state.value.resultTab, value, visible) } }
    fun clear() = editQuery("")
    fun retry() {
        val old = state.value
        if (old.mode == PhoneSearchMode.Search && old.canRetry) {
            if (old.appendError != null) append() else startSearch(debounce = false)
        }
    }
    fun loadMore() { if (state.value.canLoadMore) append() }

    /** A visible page may prefetch once; failures wait for an explicit retry. */
    fun visibleRows(keys: List<String>) {
        val old = state.value
        if (!visible || old.mode != PhoneSearchMode.Search || !old.canLoadMore || old.appendError != null) return
        if (old.rows.takeLast(4).any { it.key in keys }) append()
    }
    fun discover() { if (state.value.canDiscover && state.value.discoveryStatus != PhoneDiscoveryStatus.Running) startDiscovery() }
    fun rerunDiscovery() { if (state.value.canRerunDiscovery) startDiscovery() }
    fun cancelDiscovery() {
        if (state.value.canCancelDiscovery) review?.cancel()
    }
    fun row(key: String): SearchResultRow.Resolved? = state.value.rows.firstOrNull { it.key == key }?.row as? SearchResultRow.Resolved
    fun resumeOnEntry(visit: String): String? {
        val shown = state.value
        val live = review?.state?.value ?: return null
        if (!shown.resumeOnEntry || editingIdea || shown.review?.visitId != visit || live.visitId != visit ||
            live.busy || live.phase != DiscoveryReviewPhase.Ready || live.record?.current == null ||
            live.record.current.requestId != shown.review.record?.current?.requestId) return null
        return resumeReviewedDiscovery()
    }

    fun resumeReviewedDiscovery(): String? {
        val owner = review ?: return null
        val record = owner.state.value.record ?: return null
        if (binding?.let(current) != true || (owner.state.value.busy && !owner.state.value.pending)) return null
        generation++; job?.cancel(); job = null
        editingIdea = false
        mutable.value = state.value.copy(query = record.query, hardFilters = record.filters, generation = generation)
        acceptReview(owner.state.value)
        return record.query
    }
    fun invalidate() {
        review?.invalidate()
        generation++; job?.cancel(); job = null; binding = null; consumedCursors.clear()
        val old = mutable.value
        mutable.value = PhoneSearchState(generation = generation, query = old.query, resultTab = old.resultTab, hardFilters = old.hardFilters)
    }
    fun close() { closed = true; invalidate(); reviewJob?.cancel(); review?.close() }

    private fun startSearch(debounce: Boolean) {
        val b = binding?.takeIf(current) ?: return
        val old = state.value
        if (building || old.query.trim().length < 2) return
        generation++; job?.cancel(); consumedCursors.clear()
        val token = generation
        val next = old.copy(identityKey = identity(old.query, old.hardFilters, old.resultTab, PhoneSearchMode.Search), generation = token,
            mode = PhoneSearchMode.Search, phase = PhoneSearchPhase.LoadingFirst, outcome = null, rows = emptyList(),
            appending = false, appendError = null, nextCursor = null, discoveryStatus = PhoneDiscoveryStatus.Inactive,
            canRetry = false, canLoadMore = false, canDiscover = false)
        mutable.value = next
        job = jobs.launch {
            if (debounce && debounceMillis > 0) delay(debounceMillis)
            val result = read { search(b.scope, next.query.trim(), null, next.hardFilters.copy(groupType = next.resultTab)) }
            if (!accepts(next.identityKey, token) || binding != b) return@launch
            acceptFirst(result)
        }
    }
    private fun append() {
        val b = binding?.takeIf(current) ?: return
        val old = state.value
        val cursor = old.nextCursor ?: return
        if (old.mode != PhoneSearchMode.Search || old.appending || job?.isActive == true) return
        val token = generation
        publish(old.copy(appending = true, appendError = null, canRetry = false, canLoadMore = false))
        job = jobs.launch {
            val result = read { search(b.scope, old.query.trim(), cursor, old.hardFilters.copy(groupType = old.resultTab)) }
            if (!accepts(old.identityKey, token) || binding != b) return@launch
            val previous = old.outcome as? MediaSearchOutcome.Results ?: return@launch
            val accepted = validated(result, old.query.trim())
            val combined = if (accepted is MediaSearchOutcome.NoResults) previous.copy(nextCursor = null)
            else if (accepted is MediaSearchOutcome.Results && accepted.totalGroups == previous.totalGroups &&
                accepted.nextCursor != cursor && accepted.nextCursor !in consumedCursors) {
                accepted.copy(rows = previous.rows + accepted.rows, staleCache = previous.staleCache || accepted.staleCache)
            } else null
            val keyed = combined?.let { rows(it) }
            if (combined != null && keyed != null) {
                consumedCursors += cursor
                publish(state.value.copy(outcome = combined, rows = keyed, nextCursor = combined.nextCursor,
                    appending = false, appendError = null, canLoadMore = combined.nextCursor != null, canRetry = false))
            } else {
                val failure = accepted as? MediaSearchOutcome.Failure ?: failure("Search page changed. Retry the current page.")
                publish(state.value.copy(appending = false, appendError = failure, canRetry = failure.retryable, canLoadMore = false))
            }
        }
    }
    private fun startDiscovery() {
        if (!building || binding?.let(current) != true) return
        val owner = review ?: return
        val old = state.value
        if (old.query.trim().length < 2 || old.query.trim().toByteArray().size > 2048) return
        if (owner.state.value.busy || owner.state.value.pending) return
        // A declined availability check must leave the editor intact even
        // when its text is identical to the saved draft behind it.
        owner.start(old.query, old.hardFilters) { editingIdea = false }
    }

    private fun acceptReview(value: DiscoveryReviewState) {
        if (closed || binding?.let(current) != true) return
        if (value.record == null && state.value.mode == PhoneSearchMode.Discovery) {
            // Clear the displayed cards and every action before restoring
            // another draft, even when both descriptions happen to match.
            reset(state.value.query, state.value.resultTab, state.value.hardFilters)
        }
        val old = state.value
        val record = value.record
        val validIdea = old.query.trim().length >= 2 && old.query.trim().toByteArray().size <= 2048
        if (record == null) {
            mutable.value = old.copy(review = value, resumeOnEntry = false, canDiscover = validIdea &&
                value.phase == DiscoveryReviewPhase.Ready && !value.busy)
            return
        }
        // The human intention always comes from the retained rule/query, never an executable envelope.
        if (editingIdea || record.query != old.query.trim() || record.filters != old.hardFilters) {
            val resume = !editingIdea && old.query.isBlank() && record.current != null &&
                value.phase == DiscoveryReviewPhase.Ready && !value.pending && !value.busy
            mutable.value = old.copy(review = value, resumeOnEntry = resume,
                canDiscover = validIdea && value.additionsVerified && !value.pending &&
                !value.busy && value.phase !in setOf(DiscoveryReviewPhase.Restoring, DiscoveryReviewPhase.Blocked))
            return
        }
        if (old.mode != PhoneSearchMode.Discovery) generation++
        val outcome = record.current?.record?.proposal?.searchOutcome(record.query)?.let { result ->
            val projected = if (value.consideredOpen) value.considered.page?.takeIf {
                value.considered.binding == record.current.consideredBinding() && value.considered.view == record.consideredView && !value.considered.loading
            }?.items.orEmpty().filter { !it.selected && it.mediaId !in record.current.record.proposal!!.choices.map { choice -> choice.mediaId } }.map { it.searchRow() }
            else result.rows + if (value.additionsVerified) record.additions.map { it.searchRow() } else emptyList()
            result.copy(rows = if (value.consideredOpen) projected else projected.filter { it.sourceId !in record.excluded }, totalGroups = projected.size)
        } ?: if (!value.pending && value.phase !in setOf(DiscoveryReviewPhase.Restoring, DiscoveryReviewPhase.Running))
            failure(value.message ?: "The server could not build a draft.") else null
        publish(old.copy(identityKey = identity(old.query, old.hardFilters, old.resultTab, PhoneSearchMode.Discovery,
                if (value.consideredOpen) value.considered.key else record.current?.let { "review:${it.requestId}:${it.proposalRevision}" }),
            generation = generation, mode = PhoneSearchMode.Discovery, review = value, resumeOnEntry = false,
            phase = if (outcome == null && value.busy) PhoneSearchPhase.LoadingFirst else PhoneSearchPhase.Ready, outcome = outcome, rows = emptyList(),
            nextCursor = null, canRetry = false, canLoadMore = false, canDiscover = false,
            discoveryStatus = if (value.pending) PhoneDiscoveryStatus.Running else if (record.current != null) PhoneDiscoveryStatus.Complete else PhoneDiscoveryStatus.Failed,
            canCancelDiscovery = value.pending && !record.cancelRequested && value.phase != DiscoveryReviewPhase.Blocked,
            canRerunDiscovery = !value.pending && !value.busy && value.phase != DiscoveryReviewPhase.Blocked))
    }
    private suspend fun read(block: suspend () -> MediaSearchOutcome): MediaSearchOutcome = try { block() }
        catch (cancelled: CancellationException) { throw cancelled }
        catch (_: Exception) { failure("Search read is unavailable. Retry explicitly.") }

    private fun acceptFirst(result: MediaSearchOutcome) {
        val accepted = validated(result, state.value.query.trim())
        val keyed = (accepted as? MediaSearchOutcome.Results)?.let { rows(it) }
        val outcome = if (accepted is MediaSearchOutcome.Results && keyed == null) failure("Search returned duplicate or invalid occurrences.") else accepted
        val failed = outcome is MediaSearchOutcome.Failure
        publish(state.value.copy(phase = PhoneSearchPhase.Ready, outcome = outcome, rows = if (failed) emptyList() else keyed.orEmpty(),
            nextCursor = (outcome as? MediaSearchOutcome.Results)?.nextCursor, appending = false, appendError = null,
            canRetry = (outcome as? MediaSearchOutcome.Failure)?.retryable == true,
            canLoadMore = (outcome as? MediaSearchOutcome.Results)?.nextCursor != null))
    }
    private fun validated(result: MediaSearchOutcome, query: String): MediaSearchOutcome {
        val echoed = when (result) {
            is MediaSearchOutcome.Results -> result.query
            is MediaSearchOutcome.Failure -> result.query
            is MediaSearchOutcome.NoResults -> result.query
            MediaSearchOutcome.Idle -> query
        }
        if (echoed != query) return failure("Search response belongs to a different query.")
        if (result is MediaSearchOutcome.Results && (result.nextCursor?.length ?: 0) > 8192) return failure("Search cursor is invalid.")
        return result
    }
    private fun rows(result: MediaSearchOutcome.Results, tab: PhoneSearchResultTab? = null): List<PhoneSearchRow>? {
        val b = binding ?: return null
        val keys = HashSet<String>()
        val all = result.rows.map { row ->
            val components = when (row) {
                is SearchResultRow.Resolved -> {
                    if (!permitted(b, row.libraryId) || row.target.mediaId != row.sourceId.id || row.target.mediaType != row.sourceId.type ||
                        row.target.libraryId != row.libraryId) return null
                    listOf(row.libraryId, row.groupId, row.sourceId.type.routeSegment, row.sourceId.id, row.isEpisodeMatch.toString())
                }
                is SearchResultRow.CacheMiss -> {
                    if (row.attemptedLibraryIds.any { !permitted(b, it) }) return null
                    row.attemptedLibraryIds.sorted() + listOf(row.sourceId.type.routeSegment, row.sourceId.id, "cache-miss")
                }
            }
            val key = "search-row:" + digest(JsonArray(components.map { it?.let(::JsonPrimitive) ?: JsonNull }).toString())
            if (!keys.add(key)) return null
            PhoneSearchRow(key, row, (row as? SearchResultRow.Resolved)?.let(result::interpretationFor))
        }
        return if (tab != null) all.filter { it.row.sourceId.type.routeSegment == tab.mediaType } else all
    }
    private fun publish(value: PhoneSearchState) {
        val outcome = value.outcome
        mutable.value = if (value.mode == PhoneSearchMode.Discovery && outcome is MediaSearchOutcome.Results)
            // Only the optional "Also considered" browser is split by type.
            // The actual draft always shows the complete ranked order.
            value.copy(rows = rows(outcome, value.resultTab.takeIf { value.review?.consideredOpen == true }).orEmpty())
        else value
    }
    private fun failure(message: String) = MediaSearchOutcome.Failure(state.value.query.trim(), SearchFailureKind.InvalidResponse, message, true)
    private fun identity(query: String, filters: SearchMediaFilters, tab: PhoneSearchResultTab, mode: PhoneSearchMode, presentation: String? = null): String {
        val b = binding
        val values = listOf(b?.scope?.directoryName, query.trim(), Json.encodeToString(SearchMediaFilters.serializer(), filters), mode.name,
            tab.name.takeIf { mode == PhoneSearchMode.Search }) + listOfNotNull(presentation)
        return (if (building) "builder:" else "search:") + digest(JsonArray(values.map { it?.let(::JsonPrimitive) ?: JsonNull }).toString())
    }
    private fun digest(value: String) = MessageDigest.getInstance("SHA-256").digest(value.toByteArray(Charsets.UTF_8)).joinToString("") { "%02x".format(it) }
}
