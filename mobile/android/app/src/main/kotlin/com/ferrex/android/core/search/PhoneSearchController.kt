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

/** Activity-retained reads. Only discover/rerun starts inference; presentation reattachment never does. */
internal class PhoneSearchController(
    private val jobs: CoroutineScope,
    private val search: suspend (ServerCacheScope, String, String?, SearchMediaFilters) -> MediaSearchOutcome,
    private val discover: suspend (ServerCacheScope, String, SearchMediaFilters) -> MediaSearchOutcome,
    private val current: (PhoneSearchBinding) -> Boolean = { ContentAccessAuthority.isCurrent(it.scope) },
    private val permitted: (PhoneSearchBinding, String) -> Boolean = { b, id -> ContentAccessAuthority.permits(b.scope, id) },
    private val debounceMillis: Long = 350,
    internal val review: DiscoveryReviewController? = null,
) {
    constructor(jobs: CoroutineScope, repository: MediaSearchRepository,
        reviewedDiscovery: Boolean = false,
        current: (PhoneSearchBinding) -> Boolean = { ContentAccessAuthority.isCurrent(it.scope) }) : this(jobs,
        { scope, query, cursor, filters -> repository.search(scope, query, cursor = cursor, filters = filters) },
        repository::discover, current = current, review = if (reviewedDiscovery) repository.reviewController(jobs, current) else null)

    private var binding: PhoneSearchBinding? = null
    private var presentationAccount: Pair<String, String?>? = null
    private var generation = 0L
    private var job: Job? = null
    private var closed = false
    private var visible = false
    private var normalBeforeDiscovery: PhoneSearchState? = null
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
            if (visible && state.value.mode == PhoneSearchMode.Search && state.value.phase == PhoneSearchPhase.Idle && query.trim().length >= 2) startSearch(debounce = true)
            return
        }
        binding = value
        reset(query, tab, hard)
        bindReview(value)
        if (visible && state.value.mode == PhoneSearchMode.Search && query.trim().length >= 2) startSearch(debounce = true)
    }
    private fun bindReview(value: PhoneSearchBinding) {
        review?.let { owner ->
            owner.bind(value)
            // Query/tab/filter resets still need the retained review's explicit resume affordance.
            acceptReview(owner.state.value)
        }
    }
    private fun reset(query: String, tab: PhoneSearchResultTab, filters: SearchMediaFilters) {
        generation++; job?.cancel(); job = null; consumedCursors.clear(); normalBeforeDiscovery = null
        mutable.value = PhoneSearchState(identityKey = identity(query, filters, tab, PhoneSearchMode.Search), generation = generation,
            query = query, resultTab = tab, hardFilters = filters,
            phase = if (query.trim().length == 1) PhoneSearchPhase.KeepTyping else PhoneSearchPhase.Idle,
            canDiscover = query.trim().length >= 2)
    }
    fun accepts(identity: String, generation: Long): Boolean = !closed && binding?.let(current) == true &&
        mutable.value.identityKey == identity && mutable.value.generation == generation
    fun isBound(value: PhoneSearchBinding) = !closed && binding == value && current(value)
    fun editQuery(value: String): Boolean {
        if (review?.state?.value?.pending == true || review?.state?.value?.busy == true) return false
        val b = binding ?: return false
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
        if (review?.state?.value?.pending == true) { review.cancel(); return }
        if (state.value.mode != PhoneSearchMode.Discovery || state.value.discoveryStatus != PhoneDiscoveryStatus.Running) return
        generation++; job?.cancel(); job = null
        val old = state.value
        val previous = normalBeforeDiscovery?.takeIf { it.phase == PhoneSearchPhase.Ready && it.outcome != null &&
            it.query.trim() == old.query.trim() && it.hardFilters == old.hardFilters && it.resultTab == old.resultTab }
        if (previous != null) publish(previous.copy(generation = generation, discoveryStatus = PhoneDiscoveryStatus.Cancelled,
            appending = false, canLoadMore = previous.nextCursor != null && previous.appendError == null))
        else {
            reset(old.query, old.resultTab, old.hardFilters)
            if (visible) startSearch(debounce = false)
        }
        normalBeforeDiscovery = null
    }
    fun row(key: String): SearchResultRow.Resolved? = state.value.rows.firstOrNull { it.key == key }?.row as? SearchResultRow.Resolved
    fun resumeReviewedDiscovery(): String? {
        val owner = review ?: return null
        val record = owner.state.value.record ?: return null
        if (binding?.let(current) != true || owner.state.value.busy) return null
        generation++; job?.cancel(); job = null
        mutable.value = state.value.copy(query = record.query, hardFilters = record.filters, generation = generation)
        acceptReview(owner.state.value)
        return record.query
    }
    fun invalidate() {
        review?.invalidate()
        generation++; job?.cancel(); job = null; binding = null; normalBeforeDiscovery = null; consumedCursors.clear()
        val old = mutable.value
        mutable.value = PhoneSearchState(generation = generation, query = old.query, resultTab = old.resultTab, hardFilters = old.hardFilters)
    }
    fun close() { closed = true; invalidate(); reviewJob?.cancel(); review?.close() }

    private fun startSearch(debounce: Boolean) {
        val b = binding?.takeIf(current) ?: return
        val old = state.value
        if (old.query.trim().length < 2) return
        generation++; job?.cancel(); consumedCursors.clear()
        val token = generation
        val next = old.copy(identityKey = identity(old.query, old.hardFilters, old.resultTab, PhoneSearchMode.Search), generation = token,
            mode = PhoneSearchMode.Search, phase = PhoneSearchPhase.LoadingFirst, outcome = null, rows = emptyList(),
            appending = false, appendError = null, nextCursor = null, discoveryStatus = PhoneDiscoveryStatus.Inactive,
            canRetry = false, canLoadMore = false, canDiscover = true, canCancelDiscovery = false, canRerunDiscovery = false)
        mutable.value = next
        job = jobs.launch {
            if (debounce && debounceMillis > 0) delay(debounceMillis)
            val result = read { search(b.scope, next.query.trim(), null, next.hardFilters.copy(groupType = next.resultTab)) }
            if (!accepts(next.identityKey, token) || binding != b) return@launch
            acceptFirst(result, PhoneSearchMode.Search)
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
            val accepted = validated(result, old.query.trim(), PhoneSearchMode.Search)
            val combined = if (accepted is MediaSearchOutcome.NoResults) previous.copy(nextCursor = null)
            else if (accepted is MediaSearchOutcome.Results && accepted.totalGroups == previous.totalGroups &&
                accepted.nextCursor != cursor && accepted.nextCursor !in consumedCursors) {
                accepted.copy(rows = previous.rows + accepted.rows, staleCache = previous.staleCache || accepted.staleCache)
            } else null
            val keyed = combined?.let { rows(it, old.resultTab, PhoneSearchMode.Search) }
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
        val b = binding?.takeIf(current) ?: return
        val old = state.value
        if (old.query.trim().length < 2) return
        review?.let { owner ->
            if (owner.state.value.busy || owner.state.value.pending || owner.state.value.phase != DiscoveryReviewPhase.Ready &&
                owner.state.value.phase != DiscoveryReviewPhase.Failed && owner.state.value.phase != DiscoveryReviewPhase.Retired) return
            if (old.mode == PhoneSearchMode.Search) normalBeforeDiscovery = old
            generation++; job?.cancel(); job = null
            owner.start(old.query, old.hardFilters)
            return
        }
        if (old.mode == PhoneSearchMode.Search) normalBeforeDiscovery = old
        generation++; job?.cancel()
        val token = generation
        val next = old.copy(identityKey = identity(old.query, old.hardFilters, old.resultTab, PhoneSearchMode.Discovery), generation = token,
            mode = PhoneSearchMode.Discovery, phase = PhoneSearchPhase.LoadingFirst, outcome = null, rows = emptyList(),
            appending = false, appendError = null, nextCursor = null, discoveryStatus = PhoneDiscoveryStatus.Running,
            canRetry = false, canLoadMore = false, canDiscover = false, canCancelDiscovery = true, canRerunDiscovery = false)
        mutable.value = next
        job = jobs.launch {
            val result = read { discover(b.scope, next.query.trim(), next.hardFilters) }
            if (!accepts(next.identityKey, token) || binding != b) return@launch
            acceptFirst(result, PhoneSearchMode.Discovery)
        }
    }
    private fun acceptReview(value: DiscoveryReviewState) {
        if (closed || binding?.let(current) != true) return
        val old = state.value
        val record = value.record
        if (record == null) {
            mutable.value = old.copy(review = value, canDiscover = old.query.trim().length >= 2 &&
                value.phase == DiscoveryReviewPhase.Ready && !value.busy)
            return
        }
        // The human intention always comes from the retained rule/query, never an executable envelope.
        if (record.query != old.query.trim() || record.filters != old.hardFilters) {
            mutable.value = old.copy(review = value, canDiscover = !value.pending && !value.busy && old.query.trim().length >= 2)
            return
        }
        if (old.mode == PhoneSearchMode.Search) { normalBeforeDiscovery = old; generation++; job?.cancel(); job = null }
        val outcome = record.current?.record?.proposal?.searchOutcome(record.query)?.let { result ->
            val projected = if (value.consideredOpen) value.considered.page?.takeIf {
                value.considered.binding == record.current.consideredBinding() && value.considered.view == record.consideredView && !value.considered.loading
            }?.items.orEmpty().filter { !it.selected && it.mediaId !in record.current.record.proposal!!.choices.map { choice -> choice.mediaId } }.map { it.searchRow() }
            else result.rows + if (value.additionsVerified) record.additions.map { it.searchRow() } else emptyList()
            result.copy(rows = if (value.consideredOpen) projected else projected.filter { it.sourceId !in record.excluded }, totalGroups = projected.size)
        } ?: if (!value.pending && value.phase !in setOf(DiscoveryReviewPhase.Restoring, DiscoveryReviewPhase.Running))
            failure(value.message ?: "Discover did not produce a review.") else null
        publish(old.copy(identityKey = identity(old.query, old.hardFilters, old.resultTab, PhoneSearchMode.Discovery,
                if (value.consideredOpen) value.considered.key else record.current?.let { "review:${it.requestId}:${it.proposalRevision}" }),
            generation = generation, mode = PhoneSearchMode.Discovery, review = value,
            phase = if (outcome == null && value.busy) PhoneSearchPhase.LoadingFirst else PhoneSearchPhase.Ready, outcome = outcome, rows = emptyList(),
            nextCursor = null, canRetry = false, canLoadMore = false, canDiscover = false,
            discoveryStatus = if (value.pending) PhoneDiscoveryStatus.Running else if (record.current != null) PhoneDiscoveryStatus.Complete else PhoneDiscoveryStatus.Failed,
            canCancelDiscovery = value.pending && !record.cancelRequested && value.phase != DiscoveryReviewPhase.Blocked,
            canRerunDiscovery = !value.pending && !value.busy && value.phase != DiscoveryReviewPhase.Blocked))
    }
    private suspend fun read(block: suspend () -> MediaSearchOutcome): MediaSearchOutcome = try { block() }
        catch (cancelled: CancellationException) { throw cancelled }
        catch (_: Exception) { failure("Search read is unavailable. Retry explicitly.") }

    private fun acceptFirst(result: MediaSearchOutcome, mode: PhoneSearchMode) {
        val accepted = validated(result, state.value.query.trim(), mode)
        val keyed = (accepted as? MediaSearchOutcome.Results)?.let { rows(it, state.value.resultTab, mode) }
        val outcome = if (accepted is MediaSearchOutcome.Results && keyed == null) failure("Search returned duplicate or invalid occurrences.") else accepted
        val failed = outcome is MediaSearchOutcome.Failure
        publish(state.value.copy(phase = PhoneSearchPhase.Ready, outcome = outcome, rows = if (failed) emptyList() else keyed.orEmpty(),
            nextCursor = (outcome as? MediaSearchOutcome.Results)?.nextCursor, appending = false, appendError = null,
            discoveryStatus = if (mode == PhoneSearchMode.Discovery) if (failed) PhoneDiscoveryStatus.Failed else PhoneDiscoveryStatus.Complete else PhoneDiscoveryStatus.Inactive,
            canRetry = mode == PhoneSearchMode.Search && (outcome as? MediaSearchOutcome.Failure)?.retryable == true,
            canLoadMore = mode == PhoneSearchMode.Search && (outcome as? MediaSearchOutcome.Results)?.nextCursor != null,
            canDiscover = mode == PhoneSearchMode.Search, canCancelDiscovery = false, canRerunDiscovery = mode == PhoneSearchMode.Discovery))
    }
    private fun validated(result: MediaSearchOutcome, query: String, mode: PhoneSearchMode): MediaSearchOutcome {
        val echoed = when (result) {
            is MediaSearchOutcome.Results -> result.query
            is MediaSearchOutcome.Failure -> result.query
            is MediaSearchOutcome.NoResults -> result.query
            MediaSearchOutcome.Idle -> query
        }
        if (echoed != query) return failure("Search response belongs to a different query.")
        if (result is MediaSearchOutcome.Results && (result.nextCursor?.length ?: 0) > 8192) return failure("Search cursor is invalid.")
        if (mode == PhoneSearchMode.Discovery && result is MediaSearchOutcome.Results && result.nextCursor != null) return failure("Discovery did not return a terminal result.")
        if (mode == PhoneSearchMode.Discovery && result is MediaSearchOutcome.Results && result.rows.any {
            it.sourceId.type !in setOf(SearchMediaType.Movie, SearchMediaType.Series)
        }) return failure("Discovery returned an unsupported result type.")
        return result
    }
    private fun rows(result: MediaSearchOutcome.Results, tab: PhoneSearchResultTab, mode: PhoneSearchMode): List<PhoneSearchRow>? {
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
        return if (mode == PhoneSearchMode.Discovery) all.filter { it.row.sourceId.type.routeSegment == tab.mediaType } else all
    }
    private fun publish(value: PhoneSearchState) {
        val outcome = value.outcome
        mutable.value = if (value.mode == PhoneSearchMode.Discovery && outcome is MediaSearchOutcome.Results)
            value.copy(rows = rows(outcome, value.resultTab, value.mode).orEmpty()) else value
    }
    private fun failure(message: String) = MediaSearchOutcome.Failure(state.value.query.trim(), SearchFailureKind.InvalidResponse, message, true)
    private fun identity(query: String, filters: SearchMediaFilters, tab: PhoneSearchResultTab, mode: PhoneSearchMode, presentation: String? = null): String {
        val b = binding
        val values = listOf(b?.scope?.directoryName, query.trim(), Json.encodeToString(SearchMediaFilters.serializer(), filters), mode.name,
            tab.name.takeIf { mode == PhoneSearchMode.Search }) + listOfNotNull(presentation)
        return "search:" + digest(JsonArray(values.map { it?.let(::JsonPrimitive) ?: JsonNull }).toString())
    }
    private fun digest(value: String) = MessageDigest.getInstance("SHA-256").digest(value.toByteArray(Charsets.UTF_8)).joinToString("") { "%02x".format(it) }
}
