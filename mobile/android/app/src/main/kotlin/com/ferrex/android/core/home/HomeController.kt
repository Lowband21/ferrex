package com.ferrex.android.core.home

import com.ferrex.android.core.api.ApiResult
import com.ferrex.android.core.diagnostics.DiagnosticLog
import kotlinx.coroutines.*
import kotlinx.coroutines.channels.Channel
import kotlinx.coroutines.flow.*
import kotlinx.coroutines.selects.select
import kotlinx.serialization.decodeFromString
import java.util.UUID
import java.util.concurrent.atomic.AtomicReference

internal enum class HomeStatus { Unbound, Idle, Loading, Ready, Unsupported, Error }
internal data class HomeRecovery(val operation: String, val kind: HomeCommandKind, val resolved: Boolean)
internal data class HomeSourceExpectation(val layoutRevision: Long, val catalogRevision: String)
internal data class HomeLayoutDraft(
    val id: String, val rows: List<HomePreference>, val baseRevision: Long, val baseCatalogRevision: String,
    val suggestionAction: HomeSuggestionAction? = null, val staleBase: Boolean = false,
    val channels: HomeChannelsChange = HomeChannelsChange.Keep(),
    val savedChannels: HomeChannelsConfigState? = null,
)
/** Definite noncommit of a non-layout action is not a layout draft or an executable replay. */
internal sealed interface HomeActionConflict {
    data class Copy(val rowKey: String, val request: HomeCopyRequest) : HomeActionConflict
    data class Attach(val request: HomeAttachRequest) : HomeActionConflict
    data class Detach(val request: HomeDetachRequest) : HomeActionConflict
}
internal data class HomeState(
    val status: HomeStatus = HomeStatus.Unbound, val home: HomeResponse? = null,
    val draft: HomeLayoutDraft? = null, val conflict: HomeActionConflict? = null, val recovery: HomeRecovery? = null,
    val storageBlocked: Boolean = false, val message: String? = null,
    val lastCopy: HomeCopyResponse? = null,
)
internal sealed interface HomeActionResult {
    data object Done : HomeActionResult
    data class Rejected(val reason: String) : HomeActionResult
    data class RecoveryRequired(val reason: String) : HomeActionResult
}
/** One process actor owns every store operation and mutation. UI cancellation only drops its waiter. */
internal class HomeController(
    private val transport: HomeTransport,
    private val store: HomePendingStore,
    private val authorityCurrent: (HomeBinding) -> Boolean,
    private val onAuthFailure: (HomeBinding) -> Unit,
    io: CoroutineDispatcher = Dispatchers.IO,
    private val now: () -> Long = System::currentTimeMillis,
) {
    private val binding = AtomicReference<HomeBinding?>(null)
    private val activeRead = AtomicReference<Job?>(null)
    private val stateLock = Any() // Never held for filesystem/network IO.
    private val mutable = MutableStateFlow(HomeState())
    val state: StateFlow<HomeState> = mutable.asStateFlow()
    private val signals = Channel<Unit>(Channel.CONFLATED)
    private data class Work(val binding: HomeBinding, val action: suspend (HomeBinding) -> HomeActionResult, val result: CompletableDeferred<HomeActionResult>)
    private val commands = Channel<Work>(32)
    @Volatile private var closed = false
    // Deliberately independent of Activity and the caller's Job. close stops admission and drains
    // the already executing operation; it cannot make a blocking syscall/server write roll back.
    private val process = CoroutineScope(SupervisorJob() + io)
    private val worker = process.launch {
        try {
            while (!closed) select<Unit> {
                signals.onReceiveCatching {
                    binding.get()?.let { current -> if (valid(current)) restore(current) }
                }
                commands.onReceiveCatching { item ->
                    val work = item.getOrNull() ?: return@onReceiveCatching
                    if (!valid(work.binding)) work.result.complete(HomeActionResult.Rejected("Authority changed; not accepted"))
                    else {
                        val result = try { work.action(work.binding) }
                        catch (cancelled: CancellationException) { throw cancelled }
                        catch (_: Exception) {
                            publish(work.binding) { it.copy(message = "Home operation could not complete; inspect recovery") }
                            HomeActionResult.RecoveryRequired("Home operation could not complete")
                        }
                        work.result.complete(result)
                    }
                }
            }
        } finally {
            while (true) {
                val work = commands.tryReceive().getOrNull() ?: break
                work.result.complete(HomeActionResult.Rejected("Home service closed; not accepted"))
            }
        }
    }.also { job -> job.invokeOnCompletion { process.cancel() } }
    fun close() { closed = true; binding.set(null); activeRead.get()?.cancel(); synchronized(stateLock) { mutable.value = HomeState() }; signals.trySend(Unit) }
    internal suspend fun awaitClosed() { worker.join() }
    fun bind(value: HomeBinding?) {
        if (closed || binding.getAndSet(value) == value) return
        activeRead.get()?.cancel()
        synchronized(stateLock) { mutable.value = HomeState(status = if (value == null) HomeStatus.Unbound else HomeStatus.Idle) }
        signals.trySend(Unit) // Never waits on a file lock or a saturated command mailbox.
    }
    private fun valid(b: HomeBinding) = !closed && binding.get() == b && authorityCurrent(b)
    private fun publish(b: HomeBinding, update: (HomeState) -> HomeState) = synchronized(stateLock) {
        if (valid(b)) mutable.value = update(mutable.value)
    }
    private fun submit(action: suspend (HomeBinding) -> HomeActionResult): Deferred<HomeActionResult> {
        val result = CompletableDeferred<HomeActionResult>()
        val b = binding.get()
        if (b == null || !valid(b) || commands.trySend(Work(b, action, result)).isFailure)
            result.complete(HomeActionResult.Rejected("Home is unbound, closed, or busy; not accepted"))
        return result
    }
    /** UI reads require the exact caller identity, even before the DI binding collector catches up. */
    fun admittedState(origin: String, account: String, sessionKey: String): HomeState = synchronized(stateLock) {
        val b = binding.get()
        if (b != null && valid(b) && b.scope.origin == com.ferrex.android.core.library.ServerCacheScope.canonicalizeServerUrl(origin) &&
            b.scope.account == account && b.route.sessionKey == sessionKey) mutable.value else HomeState()
    }
    fun discardDraft(expectedDraftId: String) = submit { b ->
        if (mutable.value.draft?.id != expectedDraftId) HomeActionResult.Rejected("Draft changed")
        else { publish(b) { it.copy(draft = null) }; HomeActionResult.Done }
    }
    fun dismissConflict(expectedOperation: String) = submit { b ->
        val operation = when (val conflict = mutable.value.conflict) {
            is HomeActionConflict.Copy -> conflict.request.request_id
            is HomeActionConflict.Attach -> conflict.request.mutation_id
            is HomeActionConflict.Detach -> conflict.request.mutation_id
            null -> null
        }
        if (operation != expectedOperation) HomeActionResult.Rejected("Conflict changed")
        else { publish(b) { it.copy(conflict = null) }; HomeActionResult.Done }
    }
    private fun restore(b: HomeBinding): HomeStored = store.read(b.scope).also { stored ->
        publish(b) { it.copy(
            recovery = (stored as? HomeStored.Record)?.value?.let { r -> HomeRecovery(r.command.operation, r.command.kind, r.state == HomeRecordState.Resolved) },
            storageBlocked = stored is HomeStored.Blocked,
            message = (stored as? HomeStored.Blocked)?.reason,
        ) }
    }
    fun load(): Deferred<HomeActionResult> = submit { b -> restore(b); refresh(b) }
    /** A view visit initializes this authority once. Retry and invalidation remain explicit loads. */
    fun loadIfNeeded(): Deferred<HomeActionResult> = submit { b ->
        when (mutable.value.status) {
            HomeStatus.Idle -> { restore(b); refresh(b) }
            HomeStatus.Ready -> HomeActionResult.Done
            else -> HomeActionResult.Rejected("Home entry does not retry a failed read")
        }
    }
    private suspend fun refresh(b: HomeBinding): HomeActionResult = coroutineScope {
        val read = async(start = CoroutineStart.LAZY) { refreshBound(b) }
        activeRead.set(read)
        if (!valid(b)) read.cancel()
        try { read.await() }
        catch (_: CancellationException) { HomeActionResult.Rejected("Home read cancelled after authority change") }
        finally { activeRead.compareAndSet(read, null) }
    }
    private suspend fun refreshBound(b: HomeBinding): HomeActionResult {
        // Retain admitted rows during IO; Loading continues to gate actions until the read settles.
        publish(b) { it.copy(status = HomeStatus.Loading) }
        val cap = transport.capabilities(b)
        if (cap !is ApiResult.Success) return readFailure(b, cap, "capabilities")
        if (!valid(b)) return HomeActionResult.Rejected("Authority changed")
        if (cap.data.schema_version != 1 || cap.data.home?.version != 1 || cap.data.server_id != b.scope.server) {
            DiagnosticLog.warn("HomeRead", "stage=capabilities_validation schema=${cap.data.schema_version} " +
                "home_version=${cap.data.home?.version} server_matches=${cap.data.server_id == b.scope.server} " +
                "binding_epoch=${b.route.epoch} current=${valid(b)}")
            publish(b) { it.copy(status = HomeStatus.Unsupported, home = null, message = "Home service unsupported or server identity changed") }
            return HomeActionResult.Rejected("Unsupported Home service")
        }
        val legacy = transport.read(b)
        if (legacy !is ApiResult.Success) return readFailure(b, legacy, "home")
        if (!valid(b)) return HomeActionResult.Rejected("Authority changed")
        if (legacy.data.schema_version != 1 || legacy.data.server_id != b.scope.server ||
            legacy.data.authority != HomeAuthority(b.policyRevision, b.corpusRevision))
            return readFailure(b, ApiResult.ParseError("Invalid Home negotiation authority"), "source_negotiation", legacy.data)
        val sourceAware = legacy.data.row_sources?.let { it.version == 1L && it.channels?.supported == true } == true
        val response = if (sourceAware) transport.read(b, 2) else legacy
        if (response !is ApiResult.Success) return readFailure(b, response, "home")
        val home = response.data
        var validationStage = "schema"
        try {
            require(home.schema_version == if (sourceAware) 2 else 1)
            require(!sourceAware || home.channelsSupported)
            validationStage = "server"
            require(home.server_id == b.scope.server)
            validationStage = "authority"
            require(home.authority == HomeAuthority(b.policyRevision, b.corpusRevision))
            validationStage = "layout_revision"
            require(home.layout_revision >= 0)
            validationStage = "catalog_revision"
            homeBytes(home.catalog_revision, 256)
            validationStage = "preferences"
            homePreferences(home.rows.map { it.preference() }, sourceAware)
            validationStage = "suggestions"
            require(home.suggestions?.version != 1L || home.suggestions.enrollment != null)
            home.rows.forEach { row ->
                validationStage = "channel_source"
                if (row.kind == HomeRowKind.Channels || row.row_key == "channels" || row.source is HomeSource.Channels) {
                    val source = row.source as? HomeSource.Channels ?: error("Missing Channels source")
                    require(sourceAware && source.version == 1 && source.kind == "channels" &&
                        row.kind == HomeRowKind.Channels && row.row_key == "channels" && row.items.isEmpty() &&
                        row.collection_id == null && !row.can_copy)
                    homeChannelIds(source.channel_ids)
                    require(row.state != HomeRowState.Ready || source.channel_ids.isNotEmpty())
                }
                validationStage = "items"
                require(row.items.size <= 20)
                row.items.forEach { item ->
                    validationStage = "item_identity"
                    require(item.id == item.media_id.itemKey && item.media_type.name.lowercase() == item.media_id.kind)
                    validationStage = "playback_identity"
                    item.playback?.let { homeUuid(it.target_media_id) }
                }
                validationStage = "collection_source"
                (row.source as? HomeSource.Collection)?.let { source ->
                    homeUuid(source.collection_id); require(row.row_key == HomeCommand.collectionKey(source.collection_id))
                    require(row.collection_id == source.collection_id); require(source.window_limit == null || source.window_limit in 0..40)
                }
            }
        } catch (_: Exception) { return readFailure(b, ApiResult.ParseError("Invalid Home authority or rows"), validationStage, home) }
        diagnoseRead(b, "complete", response, home)
        publish(b) { state -> state.copy(status = HomeStatus.Ready, home = home,
            draft = state.draft?.let { draft -> draft.copy(staleBase = draft.staleBase ||
                draft.baseRevision != home.layout_revision || draft.baseCatalogRevision != home.catalog_revision) },
            message = null) }
        return if (valid(b)) HomeActionResult.Done else HomeActionResult.Rejected("Authority changed")
    }
    private fun diagnoseRead(b: HomeBinding, stage: String, result: ApiResult<*>, response: HomeResponse? = null) {
        val outcome = when (result) {
            is ApiResult.Success -> "success"
            is ApiResult.HttpError -> "http_${result.code}"
            is ApiResult.NetworkError -> "network"
            is ApiResult.ParseError -> "parse"
            is ApiResult.ServerError -> "server"
            ApiResult.EmptyBody -> "empty_body"
        }
        // Only bounded classifications, counters and equality flags; never payload, URL, IDs or errors.
        val message = "stage=$stage outcome=$outcome binding_epoch=${b.route.epoch} " +
            "binding_policy=${b.policyRevision} binding_corpus=${b.corpusRevision} current=${valid(b)}" +
            (response?.let { " response_schema=${it.schema_version} server_matches=${it.server_id == b.scope.server}" +
                " response_policy=${it.authority.policy_revision} response_corpus=${it.authority.corpus_revision}" } ?: "")
        if (result is ApiResult.Success) DiagnosticLog.debug("HomeRead", message)
        else DiagnosticLog.warn("HomeRead", message)
    }
    private fun readFailure(b: HomeBinding, result: ApiResult<*>, stage: String, response: HomeResponse? = null): HomeActionResult {
        diagnoseRead(b, stage, result, response)
        authFailure(b, result)
        publish(b) { it.copy(status = HomeStatus.Error, home = null, message = "Home read failed; reload required") }
        return HomeActionResult.Rejected("Home read failed")
    }
    private fun authFailure(b: HomeBinding, result: ApiResult<*>) {
        if (result is ApiResult.HttpError && result.code in listOf(401, 403) && valid(b)) onAuthFailure(b)
    }
    /** Recommendations seed only first-time choices. Saved choices, including Skip, always win. */
    fun beginChoices(): Deferred<HomeActionResult> = submit { b ->
        if (mutable.value.draft != null) return@submit HomeActionResult.Done
        val home = ready(); val suggestions = requireNotNull(home.suggestions)
        require(suggestions.version == 1L)
        val recommended = suggestions.recommended_row_keys.toSet()
        val rows = home.rows.map { row -> row.preference().let { pref ->
            if (suggestions.enrollment != HomeEnrollment.Pending || row.row_key in setOf("continue_watching", "channels")) pref
            else pref.copy(hidden = row.row_key !in recommended)
        } }
        publish(b) { it.copy(draft = HomeLayoutDraft(UUID.randomUUID().toString(), rows,
            home.layout_revision, home.catalog_revision, HomeSuggestionAction.SaveChoices,
            savedChannels = home.channelsManagement?.copyForDraft())) }; HomeActionResult.Done
    }
    /** Editing preserves its original base; only a later explicit save captures fresh revisions. */
    fun editChoices(rows: List<HomePreference>, expectedDraftId: String? = null): Deferred<HomeActionResult> {
        val captured = rows.toList()
        return submit { b ->
            if (expectedDraftId != null && mutable.value.draft?.id != expectedDraftId)
                return@submit HomeActionResult.Rejected("Draft changed")
            homePreferences(captured, sourceAware = ready().schema_version == 2)
            val draft = requireNotNull(mutable.value.draft)
            require(captured.map { it.row_key }.toSet() == draft.rows.map { it.row_key }.toSet())
            publish(b) { it.copy(draft = draft.copy(id = UUID.randomUUID().toString(), rows = captured)) }
            HomeActionResult.Done
        }
    }
    private fun ready(): HomeResponse = mutable.value.let { check(it.status == HomeStatus.Ready); requireNotNull(it.home) }
    /** Changes are staged in the existing layout draft; Keep never derives a replacement from filtered read IDs. */
    fun editChannels(change: HomeChannelsChange, expectedDraftId: String): Deferred<HomeActionResult> {
        val captured = if (change is HomeChannelsChange.Set) change.copy(channel_ids = change.channel_ids.toList()) else change
        return submit { b ->
            val home = ready(); val draft = mutable.value.draft
            if (draft?.id != expectedDraftId) return@submit HomeActionResult.Rejected("Draft changed")
            if (mutable.value.recovery != null || mutable.value.storageBlocked)
                return@submit HomeActionResult.Rejected("Resolve the original Home change first")
            if (!home.channelsSupported) return@submit HomeActionResult.Rejected("Home Channels unsupported")
            if (captured is HomeChannelsChange.Set && (home.channelsManagement == null ||
                    draft.savedChannels != home.channelsManagement || draft.staleBase ||
                    draft.baseRevision != home.layout_revision || draft.baseCatalogRevision != home.catalog_revision))
                return@submit HomeActionResult.Rejected("Complete saved channel choices unavailable or changed; reload Home")
            if (runCatching { captured.validate() }.isFailure) return@submit HomeActionResult.Rejected("Invalid channel selection")
            if (captured is HomeChannelsChange.Set && captured.channel_ids.isEmpty() && home.rows.none { it.row_key == "channels" })
                return@submit HomeActionResult.Rejected("Choose at least one channel")
            val preferences = when (captured) {
                is HomeChannelsChange.Keep -> {
                    val saved = home.rows.firstOrNull { it.row_key == "channels" }?.preference()
                    if (saved == null) draft.rows.filterNot { it.row_key == "channels" }
                    else if (draft.rows.any { it.row_key == "channels" }) draft.rows
                    else draft.rows.toMutableList().apply { add(saved.position.coerceIn(0, size), saved) }
                }
                is HomeChannelsChange.Remove -> draft.rows.filterNot { it.row_key == "channels" }
                is HomeChannelsChange.Set -> if (draft.rows.any { it.row_key == "channels" }) draft.rows
                    else draft.rows + HomePreference("channels", hidden = false, pinned = false, position = draft.rows.size)
            }
            val ordered = preferences.mapIndexed { index, preference -> preference.copy(position = index) }
            publish(b) { it.copy(draft = draft.copy(id = UUID.randomUUID().toString(), rows = ordered, channels = captured)) }
            HomeActionResult.Done
        }
    }
    private fun fullRows(home: HomeResponse, rows: List<HomePreference>, extra: String? = null,
        channels: HomeChannelsChange = HomeChannelsChange.Keep()) {
        homePreferences(rows, sourceAware = home.schema_version == 2)
        val expected = home.rows.map { it.row_key }.toSet() + listOfNotNull(extra)
        val keys = when (channels) {
            is HomeChannelsChange.Keep -> expected
            is HomeChannelsChange.Set -> expected + "channels"
            is HomeChannelsChange.Remove -> expected - "channels"
        }
        require(rows.map { it.row_key }.toSet() == keys)
    }
    fun saveLayout(rows: List<HomePreference>, action: HomeSuggestionAction? = null, expectedDraftId: String? = null): Deferred<HomeActionResult> {
        val captured = rows.toList()
        return submit { b ->
        if (expectedDraftId != null && mutable.value.draft?.id != expectedDraftId)
            return@submit HomeActionResult.Rejected("Draft changed")
        val home = ready()
        if (expectedDraftId != null && mutable.value.draft?.let {
            it.staleBase || it.baseRevision != home.layout_revision || it.baseCatalogRevision != home.catalog_revision
        } != false) return@submit HomeActionResult.Rejected("Home choices changed; reload the original draft")
        val rows = captured
        val channels = mutable.value.draft?.takeIf { expectedDraftId != null && it.id == expectedDraftId }?.channels
            ?: HomeChannelsChange.Keep()
        val savedChannels = mutable.value.draft?.takeIf { expectedDraftId != null && it.id == expectedDraftId }?.savedChannels
            ?: home.channelsManagement
        if (channels is HomeChannelsChange.Set && (home.channelsManagement == null || savedChannels != home.channelsManagement))
            return@submit HomeActionResult.Rejected("Complete saved channel choices unavailable or changed; reload Home")
        require(home.channelsSupported || channels is HomeChannelsChange.Keep)
        fullRows(home, rows, channels = channels)
        if (action != null) require(home.suggestions?.version == 1L)
        if (action == HomeSuggestionAction.Skip) {
            require(home.suggestions?.enrollment != HomeEnrollment.Configured)
            require(rows.filter { it.row_key != "continue_watching" }.all { it.hidden })
            require(rows.find { it.row_key == "continue_watching" } == home.rows.find { it.row_key == "continue_watching" }?.preference())
        }
        if (action == null && home.suggestions?.enrollment != HomeEnrollment.Configured)
            require(rows.filter { it.row_key != "continue_watching" }.all { it.hidden })
        val id = UUID.randomUUID().toString()
        publish(b) { it.copy(draft = HomeLayoutDraft(id, rows, home.layout_revision, home.catalog_revision, action,
            channels = channels, savedChannels = savedChannels?.copyForDraft())) }
        val command = if (home.channelsSupported) HomeCommand.layout(HomeLayoutRequestV2(mutation_id = id,
            expected_revision = home.layout_revision, expected_catalog_revision = home.catalog_revision, rows = rows,
            suggestion_action = action, channels = channels))
        else HomeCommand.layout(HomeLayoutRequest(mutation_id = id, expected_revision = home.layout_revision,
            expected_catalog_revision = home.catalog_revision, rows = rows, suggestion_action = action))
        executeNew(b, command)
        }
    }
    fun copy(rowKey: String, title: String, expectedCatalogRevision: String? = null) = submit { b ->
        val home = ready()
        if (expectedCatalogRevision != null && home.catalog_revision != expectedCatalogRevision)
            return@submit HomeActionResult.Rejected("Home source catalog changed")
        require(home.rows.any { it.row_key == rowKey && it.can_copy && it.kind != HomeRowKind.ContinueWatching && it.source !is HomeSource.Collection && it.source !is HomeSource.Unsupported })
        executeNew(b, HomeCommand.copy(rowKey, HomeCopyRequest(request_id = UUID.randomUUID().toString(), expected_catalog_revision = home.catalog_revision, title = title)))
    }
    fun attach(collectionId: String, rows: List<HomePreference>, expected: HomeSourceExpectation? = null) = submit { b ->
        val home = ready()
        if (expected != null && (home.layout_revision != expected.layoutRevision || home.catalog_revision != expected.catalogRevision || mutable.value.draft != null))
            return@submit HomeActionResult.Rejected("Home attachment state changed")
        val support = requireNotNull(home.row_sources); require(support.version == 1L)
        val key = HomeCommand.collectionKey(collectionId); fullRows(home, rows, key)
        require(rows.size <= minOf(if (home.channelsSupported) 34 else 33, support.max_rows))
        require(rows.count { it.row_key.startsWith("collection_") } <= minOf(16, support.max_attached_collections))
        executeNew(b, HomeCommand.attach(HomeAttachRequest(schema_version = home.schema_version, mutation_id = UUID.randomUUID().toString(), expected_revision = home.layout_revision,
            expected_catalog_revision = home.catalog_revision, collection_id = collectionId, rows = rows)))
    }
    fun detach(collectionId: String, expected: HomeSourceExpectation? = null) = submit { b ->
        val home = ready()
        if (expected != null && (home.layout_revision != expected.layoutRevision || home.catalog_revision != expected.catalogRevision || mutable.value.draft != null))
            return@submit HomeActionResult.Rejected("Home attachment state changed")
        require(home.row_sources?.version == 1L)
        require(home.rows.any { it.row_key == HomeCommand.collectionKey(collectionId) && it.source is HomeSource.Collection })
        executeNew(b, HomeCommand.detach(HomeDetachRequest(schema_version = home.schema_version, mutation_id = UUID.randomUUID().toString(), expected_revision = home.layout_revision,
            expected_catalog_revision = home.catalog_revision, collection_id = collectionId)))
    }
    private suspend fun executeNew(b: HomeBinding, command: HomeCommand): HomeActionResult {
        if (restore(b) != HomeStored.Empty) return HomeActionResult.RecoveryRequired("Resolve existing Home storage first")
        command.validate()
        val record = try { store.admit(b.scope, command, now()) } catch (_: Exception) {
            restore(b); return HomeActionResult.RecoveryRequired("Home intent not durably admitted; no request sent")
        }
        restore(b)
        return dispatch(b, record, recovering = false)
    }
    /** Explicit action only. Same identity/body; never startup, login, reconnect, or automatic retry. */
    fun recover(expectedOperation: String? = null) = submit { b ->
        val stored = restore(b)
        if (expectedOperation != null && (stored as? HomeStored.Record)?.value?.command?.operation != expectedOperation)
            return@submit HomeActionResult.Rejected("Home recovery operation changed")
        if (stored !is HomeStored.Record) HomeActionResult.RecoveryRequired("No readable recoverable command")
        else if (stored.value.state == HomeRecordState.Resolved) {
            try { store.cleanup(b.scope); restore(b); HomeActionResult.Done }
            catch (_: Exception) { restore(b); HomeActionResult.RecoveryRequired("Resolved; local cleanup incomplete") }
        } else if (refresh(b) != HomeActionResult.Done) HomeActionResult.RecoveryRequired("Fresh Home authority required")
        else dispatch(b, stored.value, recovering = true)
    }
    private suspend fun dispatch(b: HomeBinding, record: HomeRecord, recovering: Boolean): HomeActionResult {
        if (!valid(b)) return HomeActionResult.RecoveryRequired("Authority changed after admission; no replay")
        val result = transport.mutate(b, record.command)
        if (result is ApiResult.Success) {
            val resolution = try { receipt(record.command, result.data) } catch (_: Exception) {
                return HomeActionResult.RecoveryRequired("Response identity invalid; retain exact command")
            }
            if (record.command.kind == HomeCommandKind.Layout) publish(b) { state ->
                if (state.draft?.id == record.command.operation) state.copy(draft = null) else state
            }
            try { store.resolve(record, resolution); store.cleanup(b.scope) }
            catch (_: Exception) {
                restore(b); publish(b) { it.copy(message = "Server response received; durable resolution/cleanup incomplete") }
                return HomeActionResult.RecoveryRequired("Durable resolution/cleanup incomplete")
            }
            restore(b)
            if (result.data is HomeMutationResult.Copy) publish(b) { it.copy(lastCopy = result.data.value) }
            if (valid(b)) refresh(b) // Server current layout, never reapply this command's old draft.
            return HomeActionResult.Done
        }
        authFailure(b, result)
        // A restored unknown request remains unresolved even if this attempt is rejected.
        // A fresh, recognized CAS conflict is a definite noncommit, unlike a hash conflict.
        val freshCas = !recovering && result is ApiResult.HttpError && result.code == 409 &&
            result.message in setOf("home_layout_conflict", "home_catalog_conflict", "home_source_version_required")
        if (freshCas) {
            // Record user intent before refreshing or local cleanup: neither can erase these edits.
            publish(b) { state -> when (record.command.kind) {
                HomeCommandKind.Layout -> {
                    state.copy(draft = record.command.layoutDraft(staleBase = true))
                }
                HomeCommandKind.Copy -> state.copy(conflict = HomeActionConflict.Copy(
                    record.command.endpoint.removePrefix("/api/v1/home/rows/").removeSuffix(":copy"),
                    homeStrictJson.decodeFromString<HomeCopyRequest>(record.command.body)))
                HomeCommandKind.Attach -> state.copy(conflict = HomeActionConflict.Attach(homeStrictJson.decodeFromString(record.command.body)))
                HomeCommandKind.Detach -> state.copy(conflict = HomeActionConflict.Detach(homeStrictJson.decodeFromString(record.command.body)))
            } }
            try { store.resolve(record, HomeResolution("rejected", record.command.operation)); store.cleanup(b.scope) }
            catch (_: Exception) { restore(b); return HomeActionResult.RecoveryRequired("Conflict known; local resolution incomplete") }
            restore(b); if (valid(b)) refresh(b)
            publish(b) { it.copy(message = if (record.command.kind == HomeCommandKind.Layout)
                "Home changed; draft has a stale base. Review fresh preferences before an explicit save"
                else "Home changed; review the rejected action before explicitly trying again") }
            return HomeActionResult.Rejected("Home preference conflict")
        }
        restore(b)
        if (result is ApiResult.HttpError && result.code == 409 && valid(b)) refresh(b)
        publish(b) { it.copy(message = "Home outcome unresolved; explicit exact recovery required") }
        return HomeActionResult.RecoveryRequired("Home outcome unresolved")
    }
    private fun receipt(command: HomeCommand, result: HomeMutationResult): HomeResolution {
        fun layout(value: HomeLayoutResponse, outcome: String): HomeResolution {
            require(value.schema_version == command.schemaVersion && value.receipt.mutation_id == command.operation)
            require(value.layout_revision >= value.receipt.revision && value.receipt.revision >= 0)
            homePreferences(value.rows, sourceAware = command.schemaVersion == 2)
            homeBytes(value.catalog_revision, 256); homeBytes(value.receipt.catalog_revision, 256)
            return HomeResolution(outcome, command.operation, value.receipt.revision, value.receipt.catalog_revision)
        }
        return when (result) {
            is HomeMutationResult.Layout -> { require(command.kind == HomeCommandKind.Layout); layout(result.value, "layout") }
            is HomeMutationResult.Copy -> {
                val value = result.value; require(command.kind == HomeCommandKind.Copy && value.schema_version == 1 && value.request_id == command.operation)
                if (value.outcome != HomeCopyOutcome.Unavailable) { homeUuid(requireNotNull(value.collection_id)); require(requireNotNull(value.collection_revision) >= 0) }
                HomeResolution(value.outcome.name.lowercase(), command.operation, value.collection_revision, collection = value.collection_id)
            }
            is HomeMutationResult.Source -> {
                val value = result.value
                val id = when (command.kind) {
                    HomeCommandKind.Attach -> homeStrictJson.decodeFromString<HomeAttachRequest>(command.body).collection_id
                    HomeCommandKind.Detach -> homeStrictJson.decodeFromString<HomeDetachRequest>(command.body).collection_id
                    else -> error("Unexpected source receipt")
                }
                require(value.schema_version == command.schemaVersion && value.collection_id == id)
                require(value.source_present == value.layout.rows.any { it.row_key == HomeCommand.collectionKey(id) })
                layout(value.layout, "source").copy(collection = id)
            }
        }.also { it.validate(command) }
    }
}
