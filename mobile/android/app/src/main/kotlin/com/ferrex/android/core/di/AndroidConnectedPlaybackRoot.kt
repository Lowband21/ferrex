package com.ferrex.android.core.di

import android.content.Context
import android.os.Looper
import android.os.SystemClock
import com.ferrex.android.core.api.AuthInterceptor
import com.ferrex.android.core.api.ApiResult
import com.ferrex.android.core.auth.AuthManager
import com.ferrex.android.core.auth.SessionState
import com.ferrex.android.core.browse.*
import com.ferrex.android.core.channels.*
import com.ferrex.android.core.collections.CollectionMediaId
import com.ferrex.android.core.collections.CollectionTransport
import com.ferrex.android.core.collections.CollectionAuthority
import com.ferrex.android.core.collections.CollectionOccurrenceResolver
import com.ferrex.android.core.companion.*
import com.ferrex.android.core.companion.wire.PlaybackContext as WirePlaybackContext
import com.ferrex.android.core.companion.wire.ReceiverPresence
import com.ferrex.android.core.companion.wire.PresenceState
import com.ferrex.android.core.companion.wire.ReceiverPlatform
import com.ferrex.android.core.companion.wire.ReceiverEnrollment
import com.ferrex.android.core.companion.wire.WireUuid
import com.ferrex.android.core.contentaccess.*
import com.ferrex.android.core.detail.*
import com.ferrex.android.core.diagnostics.DiagnosticLog
import com.ferrex.android.core.library.LibraryRepository
import com.ferrex.android.core.library.LibraryRepositoryState
import com.ferrex.android.core.library.LibraryKind
import com.ferrex.android.core.playback.*
import com.ferrex.android.core.playback.receiver.ReceiverExecutionFileStore
import com.ferrex.android.core.playback.receiver.ReceiverEndpointIdentity
import com.ferrex.android.core.playback.receiver.ServiceIssuedPlaybackContext
import com.ferrex.android.core.playback.ordinary.OrdinaryViewingFileStore
import com.ferrex.android.core.playback.service.PlaybackServiceConnection
import com.ferrex.android.core.watch.WatchStateInvalidationBus
import com.ferrex.android.navigation.RouteRestoreBinding
import com.ferrex.android.ui.companion.PhoneCompanionActions
import kotlinx.coroutines.*
import kotlinx.coroutines.flow.*
import kotlinx.serialization.decodeFromString
import okhttp3.OkHttpClient
import java.io.File
import java.time.Instant
import java.util.concurrent.atomic.AtomicBoolean
import java.util.UUID

/** One application/service graph. Activities receive these exact owners, never reconstructed ones. */
internal class AndroidConnectedPlaybackRoot(
    context: Context, private val auth: AuthManager, private val interceptor: AuthInterceptor,
    private val library: LibraryRepository, playback: PlaybackSessionDependencies,
    streaming: OkHttpClient, private val companionHttp: OkHttpClient, collections: CollectionTransport, parent: CoroutineScope,
    private val watchChanges: WatchStateInvalidationBus,
    private val occurrences: CollectionOccurrenceResolver,
) : AutoCloseable {
    private val closed = AtomicBoolean()
    private val scope = CoroutineScope(parent.coroutineContext + SupervisorJob(parent.coroutineContext[Job]) + Dispatchers.Main.immediate)
    private val now: () -> Long = SystemClock::elapsedRealtime
    // Local identity of this retained service/host graph; never a server device/incarnation ID.
    private val receiverProcessLease = runCatching {
        com.ferrex.android.core.playback.receiver.ReceiverProcessLease.acquire(context.noBackupFilesDir.toPath().resolve("ferrex/receiver-process/v2"))
    }.getOrNull()
    private val transferPreflight = com.ferrex.android.core.playback.receiver.Media3TransferPreflight(context.applicationContext, streaming, now)
    private val nativeOwnerId = WireUuid(UUID.randomUUID().toString())
    private val changes = combine(auth.sessionState, auth.serverAuthSessionId, interceptor.credentialRevision,
        ContentAccessAuthority.state) { _, _, _, _ -> Unit }
    val host: PlaybackSessionHost
    private val channelRuntime: ChannelRuntimeControllerBinding
    val channels get() = channelRuntime.controller
    val channelFeature: ChannelFeatureAdapter
    val ordinaryPlayback: AndroidOrdinaryPlaybackRoot
    private val receiverRuntime: AndroidReceiverRuntimeRoot
    private val ordinaryStore = OrdinaryViewingFileStore(directory = {
        context.noBackupFilesDir.toPath().resolve("ferrex/ordinary-viewings/v1")
    })
    private val streams = CapturedPlaybackStreamPreparation()
    private data class VerifiedRoute(val content: ChannelBinding, val route: PlaybackRouteContract)
    private val verifiedRoutes = object : LinkedHashMap<String, VerifiedRoute>(128, .75f, true) {
        override fun removeEldestEntry(eldest: MutableMap.MutableEntry<String, VerifiedRoute>?) = size > 128
    }
    private val programmeMetadata = ChannelProgrammeMetadata(
        resolve = { binding, media -> occurrences.resolve(CollectionAuthority(binding.origin,
            binding.route.identity.accountId, binding.route.sessionKey, binding.route.grantKey, binding.route.epoch), media) },
        current = { demand -> !closed.get() && current(demand.binding) && programmeDemand() == demand },
    )
    private data class SelectedReceiverVisit(val fence: CompanionReadFence, val playback: SelectedCompanionPlayback)
    // Separate one-item presentation demand; never expands the channel Current/Next budget.
    private val selectedReceiverMetadata = ChannelProgrammeMetadata(
        resolve = { binding, media -> occurrences.resolve(CollectionAuthority(binding.origin,
            binding.route.identity.accountId, binding.route.sessionKey, binding.route.grantKey, binding.route.epoch), media) },
        current = { demand -> !closed.get() && current(demand.binding) && selectedReceiverDemand() == demand },
    )
    val localPlaybackSelected get() = localChannelDestinationSelected()
    fun monotonicNow() = now()
    suspend fun retryOriginalReceivedNext(operationId: WireUuid, callerCurrent: () -> Boolean) =
        receiverRuntime.retryOriginalNext(operationId, callerCurrent)
    suspend fun retryOriginalReceivedObservation(operationId: WireUuid, callerCurrent: () -> Boolean) =
        receiverRuntime.retryOriginalObservation(operationId, callerCurrent)
    suspend fun retryOriginalEofPrepared(operationId: WireUuid, callerCurrent: () -> Boolean) =
        receiverRuntime.retryOriginalEofPrepared(operationId, callerCurrent)
    suspend fun continueOriginalChannelReplacement(operationId: WireUuid, callerCurrent: () -> Boolean) =
        receiverRuntime.continueOriginalChannelReplacement(operationId, callerCurrent)
    suspend fun retryOriginalChannelFirstResult(operationId: WireUuid, callerCurrent: () -> Boolean) =
        receiverRuntime.retryOriginalChannelFirstResult(operationId, callerCurrent)
    suspend fun refreshRejectedChannelQueue(operationId: WireUuid, callerCurrent: () -> Boolean) =
        receiverRuntime.refreshRejectedChannelQueue(operationId, callerCurrent)
    private val channelLaunchRefusalMutable = MutableStateFlow<ChannelPlaybackContext?>(null)
    val channelLaunchRefusal: StateFlow<ChannelPlaybackContext?> = channelLaunchRefusalMutable.asStateFlow()
    internal data class ChannelDispatchFailure(val fence: ChannelFeatureFence, val nextTurn: Boolean)
    private val channelDispatchFailureMutable = MutableStateFlow<ChannelDispatchFailure?>(null)
    val channelDispatchFailure: StateFlow<ChannelDispatchFailure?> = channelDispatchFailureMutable.asStateFlow()
    private var channelDispatchJob: Job? = null

    /** True means admission on the retained service scope; controller/service facts settle playback. */
    fun playChannelLocal(fence: ChannelFeatureFence): Boolean = dispatchChannel(fence, nextTurn = false)
    /** Home summaries identify a target; the normal board read and runtime owner still admit Play. */
    fun playHomeChannel(expected: com.ferrex.android.core.channels.ChannelHomeReadKey,
        card: com.ferrex.android.core.channels.ChannelHomeCardPresentation, callerCurrent: () -> Boolean,
        onAdmitted: (ChannelFeatureFence) -> Unit, onRefused: () -> Unit): Boolean {
        check(Looper.myLooper() == Looper.getMainLooper())
        val originating = OrdinaryLaunchOrigin(host)
        val controls = host.controlGeneration
        fun currentOrigin() = originating.current() && host.controlGeneration == controls
        fun currentHome(): Boolean {
            val shown = channelFeature.homeSummarySnapshot()
            return !closed.get() && current(expected.binding) && callerCurrent() && localChannelDestinationSelected() && currentOrigin() &&
                shown.key == expected && shown.supported == true && card.channelId in expected.channelIds &&
                shown.cards.singleOrNull { it.channelId == card.channelId } == card
        }
        if (!currentHome() || channelDispatchJob?.isActive == true || channels.admittedState().let {
                !it.recoveryRestored || it.pending != null || it.sending
            }) return false
        channelDispatchJob = scope.launch {
            val before = channelFeature.snapshot().fence
            if (before == null || !currentHome() || !channelFeature.open(before, card.channelId)) return@launch
            val opened = channelFeature.snapshot().fence ?: return@launch
            channels.state.first { it.binding != opened.binding || it.scene != opened.scene ||
                it.status != com.ferrex.android.core.channels.ChannelFeatureStatus.Loading }
            val board = channelFeature.snapshot().takeIf { it.fence == opened }?.board
            val target = when (board) {
                is com.ferrex.android.core.channels.ChannelBoardReadModel.Finite -> board.definition.id to board.definition.revision
                is com.ferrex.android.core.channels.ChannelBoardReadModel.Personal -> board.definition.id to board.definition.revision
                null -> null
            }
            val kindMatches = when (board) {
                is com.ferrex.android.core.channels.ChannelBoardReadModel.Finite -> card.kind == com.ferrex.android.core.channels.HomeChannelKindV1.Finite
                is com.ferrex.android.core.channels.ChannelBoardReadModel.Personal -> card.kind == com.ferrex.android.core.channels.HomeChannelKindV1.Personal
                null -> false
            }
            if (!currentHome() || !kindMatches || target != (card.channelId to card.definitionRevision) || board?.localPlay?.action == null) {
                if (callerCurrent()) onRefused()
                return@launch
            }
            onAdmitted(opened)
            // The caller may now hand this same operation to its player surface. Keep the original
            // native/control guard until playLocal admits it, without rechecking the retired Home view.
            if (!currentOrigin() || closed.get() || !current(expected.binding) || !localChannelDestinationSelected()) return@launch
            val result = try { channelFeature.playLocal(opened) }
            catch (cancelled: CancellationException) { throw cancelled }
            catch (_: Exception) { ApiResult.NetworkError("Channel action unavailable") }
            if (result !is ApiResult.Success && callerCurrent()) onRefused()
        }
        return true
    }
    fun nextChannelTurn(fence: ChannelFeatureFence): Boolean = dispatchChannel(fence, nextTurn = true)
    private fun dispatchChannel(fence: ChannelFeatureFence, nextTurn: Boolean): Boolean {
        check(Looper.myLooper() == Looper.getMainLooper())
        if (closed.get() || !current(fence.binding) || channelDispatchJob?.isActive == true) return false
        val model = channelFeature.snapshot()
        if (model.fence != fence || (if (nextTurn) model.board?.canNextTurn != true else model.board?.localPlay?.action == null)) return false
        channelDispatchFailureMutable.value = null
        channelDispatchJob = scope.launch {
            val result = try {
                if (!host.resolveSourceChange()) ApiResult.NetworkError("Transfer source outcome is still unconfirmed")
                else if (nextTurn) channelFeature.nextTurn(fence) else channelFeature.playLocal(fence)
            }
            catch (cancelled: CancellationException) { throw cancelled }
            catch (_: Exception) { ApiResult.NetworkError("Channel action unavailable") }
            if (result !is ApiResult.Success && !closed.get() && current(fence.binding) && channelFeature.snapshot().fence == fence)
                channelDispatchFailureMutable.value = ChannelDispatchFailure(fence, nextTurn)
        }
        return true
    }

    /** The visible source descriptor correlates recovery; only its retained Runtime owner can continue it. */
    fun retryChannelRecovery(fence: ChannelFeatureFence, pending: ChannelPendingRecord, original: ChannelSourceAction?,
        callerCurrent: () -> Boolean): Boolean {
        check(Looper.myLooper() == Looper.getMainLooper())
        fun currentRecovery() = !closed.get() && current(fence.binding) && callerCurrent() &&
            channelFeature.snapshot().let { it.fence == fence && it.recovery == pending } &&
            !channels.admittedState().sending && channels.sourceRecovery()?.record == original?.record
        if (pending.source != null && (original == null || original.record != pending)) return false
        if (!currentRecovery() || channelDispatchJob?.isActive == true) return false
        channelDispatchJob = scope.launch {
            if (!currentRecovery()) return@launch
            if (original != null) {
                if (receiverRuntime.retryOriginalChannelSource(original, ::currentRecovery)) return@launch
                if (!currentRecovery()) return@launch
                val result = channelRuntime.retryReceiverSource(original)
                if (result !is ApiResult.Success && currentRecovery()) receiverRuntime.retryRetiredChannelSource(original, ::currentRecovery)
            }
            else channelFeature.retryRecovery(fence)
        }
        return true
    }

    /** Explicitly retry the retained acknowledgement; only the runtime owns admission and loading. */
    fun retryRefusedChannelLaunch(capturedContext: ChannelPlaybackContext): Boolean {
        check(Looper.myLooper() == Looper.getMainLooper())
        if (closed.get() || !localChannelDestinationSelected() || channelLaunchRefusalMutable.value != capturedContext) return false
        if (!channelRuntime.retryRefusedLaunch(capturedContext)) return false
        channelLaunchRefusalMutable.value = null
        return true
    }

    private fun channelBinding(): ChannelBinding? = synchronized(interceptor) {
        if (closed.get()) return@synchronized null
        val device = auth.authenticatedDeviceIdentity() ?: return@synchronized null
        val session = auth.sessionState.value as? SessionState.Authenticated ?: return@synchronized null
        val state = ContentAccessAuthority.state.value
        val route = RouteRestoreBinding.current(session, state, System.currentTimeMillis()) ?: return@synchronized null
        val grant = state.currentGrant() ?: return@synchronized null
        ChannelBinding(route, grant.policyRevision, grant.corpusRevision, device.clientDeviceId)
            .takeIf { runCatching { it.validate() }.isSuccess }
    }
    private fun current(binding: ChannelBinding) = channelBinding() == binding
    private fun endpoint(device: com.ferrex.android.core.auth.AuthenticatedDeviceIdentity, content: ChannelBinding) = ReceiverEndpointIdentity(
        content.origin, WireUuid(content.route.identity.serverId), WireUuid(device.accountId), WireUuid(device.deviceSessionId),
        WireUuid(device.clientDeviceId), WireUuid(device.serverAuthSessionId), nativeOwnerId)
    private fun currentReceiverEndpoint(): ReceiverEndpointIdentity? = synchronized(interceptor) {
        if (closed.get()) return@synchronized null
        val device = auth.authenticatedDeviceIdentity() ?: return@synchronized null
        val content = channelBinding() ?: return@synchronized null
        endpoint(device, content)
    }
    private fun nativeReceiverOwned(original: ReceiverEndpointIdentity): Boolean {
        val latestEndpoint = currentReceiverEndpoint() ?: return false
        if (!original.sameNativePlaybackOwner(latestEndpoint)) return false
        return when (val context = host.context) {
            is ChannelExecutionContext -> current(context.channel.binding)
            is ServiceIssuedPlaybackContext -> ordinaryPlayback.ownsNativeReceiver(original)
            else -> false
        }
    }
    private fun ordinaryAuthority(): OrdinaryRootAuthority? = synchronized(interceptor) {
        if (closed.get()) return@synchronized null
        val device = auth.authenticatedDeviceIdentity() ?: return@synchronized null
        val content = channelBinding() ?: return@synchronized null
        val captured = captureCompanionRootPublication(interceptor, device, content,
            { auth.serverAuthSessionId.value }, { if (closed.get()) null else auth.authenticatedDeviceIdentity() }, ::channelBinding)
            ?: return@synchronized null
        OrdinaryRootAuthority(device, content, captured, endpoint(device, content))
    }
    private fun authorizedOrdinaryRoute(route: PlaybackRouteContract): Boolean {
        val content = channelBinding() ?: return false
        val source = ordinaryPlaybackTarget(route) ?: return false
        val owner = source.libraryId ?: return false
        if (owner !in content.route.permittedLibraries) return false
        verifiedRoutes["${route.mediaType.routeValue}:${route.logicalMediaId}"]?.let { verified ->
            if (verified.content == content && verified.route.targetMediaId == route.targetMediaId &&
                MediaRoutePersistence.decodeRouteString(verified.route.sourceDetailRoute)?.libraryId == owner) return true
        }
        ordinaryPlayback.nativeAuthorityFor(route)?.let { proof ->
            val device = auth.authenticatedDeviceIdentity()
            if (device != null && device.loginGeneration == proof.device.loginGeneration &&
                proof.endpoint.sameNativePlaybackOwner(endpoint(device, content)) &&
                proof.content.policyRevision == content.policyRevision && proof.content.corpusRevision == content.corpusRevision) return true
        }
        val state = library.state.value
        val cache = state.scope ?: return false
        if (!ContentAccessAuthority.isCurrent(cache) || !LibraryIndexBinding(content.route, content.policyRevision, content.corpusRevision).matchesCache(cache)) return false
        val actual = when (val detail = DetailCache.resolve(state, source)) {
            is DetailLoadResult.Movie -> DetailRouteContracts.movieStartOver(detail.detail, source)
            is DetailLoadResult.Episode -> DetailRouteContracts.episodeStartOver(detail.detail, source)
            else -> null
        } ?: return false
        return actual.targetMediaId == route.targetMediaId && ContentAccessAuthority.permits(cache, owner)
    }
    /** Caller supplies a current authorized cached/authoritative Details result, never a requested UUID alone. */
    private fun retainAuthorizedDetail(detail: DetailLoadResult): Boolean {
        val content = channelBinding() ?: return false
        val route = (when (detail) {
            is DetailLoadResult.Movie -> DetailRouteContracts.movieStartOver(detail.detail, detail.route.copy(libraryId = detail.detail.libraryId))
            is DetailLoadResult.Episode -> DetailRouteContracts.episodeStartOver(detail.detail, detail.route.copy(libraryId = detail.detail.libraryId))
            else -> return false
        }) ?: return false
        val owner = MediaRoutePersistence.decodeRouteString(route.sourceDetailRoute)?.libraryId ?: return false
        if (owner !in content.route.permittedLibraries || runCatching { channelUuid(route.targetMediaId); channelUuid(route.logicalMediaId) }.isFailure) return false
        verifiedRoutes["${route.mediaType.routeValue}:${route.logicalMediaId}"] = VerifiedRoute(content, route)
        return true
    }
    private suspend fun prepareOrdinaryTarget(media: com.ferrex.android.core.companion.wire.MediaId): Boolean {
        if (preparedOrdinaryRoute(media) != null) return true
        val captured = ordinaryAuthority() ?: return false
        val content = captured.content
        val authority = CollectionAuthority(content.origin, content.route.identity.accountId,
            content.route.sessionKey, content.route.grantKey, content.route.epoch)
        val result = occurrences.resolve(authority, CollectionMediaId(media.kind.name.lowercase(), media.id.value))
        if (!captured.publication.http.current() || currentReceiverEndpoint() != captured.endpoint || channelBinding() != content || result !is ApiResult.Success) return false
        if (result.data.route.mediaId != media.id.value || result.data.route.mediaType.routeValue != media.kind.name.lowercase()) return false
        return retainAuthorizedDetail(result.data) && preparedOrdinaryRoute(media) != null
    }
    private fun preparedOrdinaryRoute(media: com.ferrex.android.core.companion.wire.MediaId): PlaybackRouteContract? {
        val content = channelBinding() ?: return null
        verifiedRoutes["${media.kind.name.lowercase()}:${media.id.value}"]?.takeIf { it.content == content }
            ?.route?.takeIf(::authorizedOrdinaryRoute)?.let { return it }
        val cached = library.state.value
        if (!LibraryIndexBinding(content.route, content.policyRevision, content.corpusRevision).matchesCache(cached.scope)) return null
        val source = MediaRouteArgs(BrowseMediaType.fromApi(media.kind.name.lowercase()), media.id.value, null, BrowseSourceSurface.LibraryGrid)
        val route = when (val detail = DetailCache.resolve(cached, source)) {
            is DetailLoadResult.Movie -> DetailRouteContracts.movieStartOver(detail.detail, source.copy(libraryId = detail.detail.libraryId))
            is DetailLoadResult.Episode -> DetailRouteContracts.episodeStartOver(detail.detail, source.copy(libraryId = detail.detail.libraryId))
            else -> null
        } ?: return null
        return route.takeIf(::authorizedOrdinaryRoute)
    }
    private fun ordinaryNativeCurrent(original: OrdinaryRootAuthority, captured: ReceiverEndpointIdentity, route: PlaybackRouteContract): Boolean {
        if (closed.get()) return false
        val device = auth.authenticatedDeviceIdentity() ?: return false
        val content = channelBinding() ?: return false
        val owner = MediaRoutePersistence.decodeRouteString(route.sourceDetailRoute)?.libraryId ?: return false
        return device.loginGeneration == original.device.loginGeneration && captured.sameNativePlaybackOwner(endpoint(device, content)) &&
            owner in content.route.permittedLibraries &&
            ((content.policyRevision == original.content.policyRevision && content.corpusRevision == original.content.corpusRevision) || authorizedOrdinaryRoute(route))
    }
    private fun localChannelDestinationSelected(): Boolean {
        val state = companion.state.value
        val chosen = state.destination?.key ?: state.selection?.target?.key
        return !host.remoteControlSelected && (chosen?.let { it == localReceiverMutable.value } ?: true)
    }
    /** Read admitted Current/Next plus visible board rows, never authoring or identity-cover demand. */
    private fun programmeDemand(): ProgrammeMetadataDemand? {
        val binding = channelBinding() ?: return null
        val state = channels.admittedState()
        val home = channels.admittedHomeSummaries().takeIf { it.key?.binding == binding }
        val noIdentity = ChannelMediaIdentityResolver { _, _, _ -> null }
        val board = state.takeIf { it.binding == binding }?.board(noIdentity)
        val boardMedia = state.takeIf { it.binding == binding }?.let { channelBoardProgrammeMedia(it, channelFeature.programmeViewport.value) }.orEmpty()
        val cards = home?.let { channelHomePresentation(it, noIdentity).cards }.orEmpty().take(12)
        val homeItems = cards.flatMap { listOfNotNull(it.current, it.nextPreview) }
        val ids = (boardMedia + homeItems.map { it.mediaId }).distinct().take(24)
        val visit = listOf(state.scene, state.status, (auth.sessionState.value as? SessionState.Authenticated)?.connectionHealth,
            board?.current?.key, board?.future?.firstOrNull()?.key,
            home?.key, cards.map { listOf(it.channelId, it.sessionId, it.previewRevision,
                it.current?.occurrenceId, it.current?.turnId, it.nextPreview?.occurrenceId, it.nextPreview?.turnId) },
            host.context, host.nativeGeneration)
        return ProgrammeMetadataDemand(binding, visit, ids)
    }

    private suspend fun prepareChannelSourceSeries(binding: ChannelBinding, libraryId: String): ChannelResult<LibraryRepositoryState> {
        if (!current(binding)) return channelLocalFailure("channel_authority_changed")
        val state = library.state.value
        val cache = state.scope
        if (cache == null || !ContentAccessAuthority.isCurrent(cache) ||
            !LibraryIndexBinding(binding.route, binding.policyRevision, binding.corpusRevision).matchesCache(cache))
            return channelLocalFailure("channel_source_cache_unavailable")
        val info = state.libraries.firstOrNull { it.id == libraryId && it.kind == LibraryKind.Series && it.id in binding.route.permittedLibraries }
            ?: return channelLocalFailure("channel_source_library_unavailable")
        val loaded = library.syncSeriesLibrary(cache, info, state.libraries)
        return if (current(binding)) ChannelResult.Success(loaded) else channelLocalFailure("channel_authority_changed")
    }

    private fun channelIdentity(binding: ChannelBinding, media: CollectionMediaId, series: CanonicalSeriesKey?): ChannelMediaIdentity? {
        if (!current(binding)) return null
        val state = library.state.value
        val cache = state.scope
        val cached = if (cache != null && ContentAccessAuthority.isCurrent(cache) &&
            LibraryIndexBinding(binding.route, binding.policyRevision, binding.corpusRevision).matchesCache(cache))
            DetailCache.resolve(state, MediaRouteArgs(BrowseMediaType.fromApi(media.kind), media.id, null, BrowseSourceSurface.LibraryGrid)) else null
        val detail = programmeMetadata.read(binding, media) ?: cached
        return when (detail) {
            is DetailLoadResult.Movie -> if (series == null && detail.detail.libraryId in binding.route.permittedLibraries)
                ChannelMediaIdentity(null, null, null, detail.detail.images.poster?.iid) else null
            is DetailLoadResult.Episode -> if (detail.detail.libraryId in binding.route.permittedLibraries &&
                (series == null || (series.provider == "tmdb" && series.series_id == detail.detail.tmdbSeriesId)))
                ChannelMediaIdentity(detail.parentSeries?.title, detail.detail.seasonNumber, detail.detail.episodeNumber,
                    detail.parentSeries?.images?.poster?.iid ?: detail.detail.images.poster?.iid) else null
            is DetailLoadResult.Series -> if (series == null && detail.detail.series.libraryId in binding.route.permittedLibraries)
                ChannelMediaIdentity(detail.detail.series.title, null, null, detail.detail.series.images.poster?.iid) else null
            else -> null
        }
    }
    private fun companionDisplay(context: WirePlaybackContext): CompanionDisplay? {
        return companionMediaDisplay(context.media())
    }
    private fun WirePlaybackContext.media(): com.ferrex.android.core.companion.wire.MediaId = when (this) {
            is WirePlaybackContext.Ordinary -> binding.mediaId
            is WirePlaybackContext.FiniteChannel -> ticket.mediaId
            is WirePlaybackContext.PersonalChannel -> ticket.mediaId
        }
    private fun selectedReceiverDemand(): ProgrammeMetadataDemand? {
        val binding = channelBinding() ?: return null
        val fence = companion.readFence() ?: return null
        val playback = liveController.selectedPlayback() ?: return null
        val media = playback.context.media()
        return ProgrammeMetadataDemand(binding, SelectedReceiverVisit(fence, playback),
            listOf(CollectionMediaId(media.kind.name.lowercase(), media.id.value)))
    }
    private fun companionMediaDisplay(media: com.ferrex.android.core.companion.wire.MediaId): CompanionDisplay? {
        val binding = channelBinding() ?: return null
        val state = library.state.value
        val cache = state.scope
        val cached = if (cache != null && ContentAccessAuthority.isCurrent(cache) &&
            LibraryIndexBinding(binding.route, binding.policyRevision, binding.corpusRevision).matchesCache(cache))
            DetailCache.resolve(state, MediaRouteArgs(BrowseMediaType.fromApi(media.kind.name.lowercase()), media.id.value, null, BrowseSourceSurface.LibraryGrid)) else null
        val detail = selectedReceiverMetadata.read(binding, CollectionMediaId(media.kind.name.lowercase(), media.id.value)) ?: cached
        return when (detail) {
            is DetailLoadResult.Movie -> if (detail.detail.libraryId in binding.route.permittedLibraries) CompanionDisplay(detail.detail.title) else null
            is DetailLoadResult.Episode -> if (detail.detail.libraryId in binding.route.permittedLibraries) {
                val label = "S${detail.detail.seasonNumber.toString().padStart(2, '0')} E${detail.detail.episodeNumber.toString().padStart(2, '0')}"
                CompanionDisplay(detail.detail.title, listOfNotNull(detail.parentSeries?.title, label).joinToString(" • "))
            } else null
            else -> null
        }
    }
    private fun channelCredential(binding: ChannelBinding): ChannelStreamCredentials? = synchronized(interceptor) {
        if (!current(binding)) return@synchronized null
        val device = auth.authenticatedDeviceIdentity() ?: return@synchronized null
        val request = runCatching { interceptor.bindAuthRequest(binding.origin) }.getOrNull() ?: return@synchronized null
        val credential = interceptor.contentAccessCredential()
        val bearer = credential.bearer ?: return@synchronized null
        ChannelStreamCredentials(bearer) {
            val latest = interceptor.contentAccessCredential()
            current(binding) && auth.authenticatedDeviceIdentity() == device && interceptor.isCurrent(request) &&
                latest.epoch == credential.epoch && latest.revision == credential.revision && latest.bearer == bearer
        }
    }
    private fun route(context: ChannelPlaybackContext): PlaybackRouteContract? {
        if (!current(context.binding)) return null
        val ticket = when (context) {
            is ChannelPlaybackContext.Finite -> context.ticket
            is ChannelPlaybackContext.Personal -> context.ticket.ticket
        }
        verifiedRoutes["${ticket.media_id.kind}:${ticket.media_id.id}"]?.takeIf { it.content == context.binding }
            ?.route?.takeIf(::authorizedOrdinaryRoute)?.let { verified ->
                return verified.copy(startOver = false, startPositionSeconds = ticket.resume_position_ms / 1000.0)
            }
        val state = library.state.value
        val cacheScope = state.scope ?: return null
        if (!ContentAccessAuthority.isCurrent(cacheScope) || cacheScope.canonicalServerUrl != context.binding.origin ||
            cacheScope.userId != context.binding.route.identity.accountId) return null
        val media = MediaRouteArgs(BrowseMediaType.fromApi(ticket.media_id.kind), ticket.media_id.id, null, BrowseSourceSurface.LibraryGrid)
        val detail = DetailCache.resolve(state, media)
        val prepared = when (detail) {
            is DetailLoadResult.Movie -> DetailRouteContracts.movieStartOver(detail.detail, media.copy(libraryId = detail.detail.libraryId))
            is DetailLoadResult.Episode -> DetailRouteContracts.episodeStartOver(detail.detail, media.copy(libraryId = detail.detail.libraryId))
            else -> null
        } ?: return null
        val owner = MediaRoutePersistence.decodeRouteString(prepared.sourceDetailRoute)?.libraryId ?: return null
        if (!ContentAccessAuthority.permits(cacheScope, owner)) return null
        return prepared.copy(startOver = false, startPositionSeconds = ticket.resume_position_ms / 1000.0)
    }
    private fun acknowledged(binding: ChannelBinding, mutation: ChannelMutation, value: ChannelMutationValue) {
        if (!current(binding)) return
        channelFeature.onAcknowledged(binding, mutation, value)
        if (value !is ChannelMutationValue.Command) return
        // Refresh authoritative watch/Home data at terminal/steering acknowledgement, not each sample.
        val refresh = runCatching { when (mutation.kind) {
            ChannelMutationKind.FiniteCommand -> when (channelRequestJson.decodeFromString<FiniteCommandRequest>(mutation.body).command) {
                is FiniteCommand.Exit, is FiniteCommand.Advance, is FiniteCommand.Pause -> true
                else -> false
            }
            ChannelMutationKind.PersonalCommand -> when (channelRequestJson.decodeFromString<PersonalCommandRequest>(mutation.body).command) {
                is PersonalCommand.Exit, is PersonalCommand.CompleteItem, is PersonalCommand.SkipTurn, is PersonalCommand.Pause -> true
                else -> false
            }
            else -> false
        } }.getOrDefault(false)
        if (refresh) watchChanges.notifyWatchStateChanged("channel acknowledgement")
    }
    private val journal = CompanionCommandJournal(File(context.noBackupFilesDir, "ferrex/companion-commands/v1"))
    // Runtime alone owns receiver executor identity, inventory, dispatch and positive retirement.
    val receiverExecutionStore = ReceiverExecutionFileStore(directory = {
        context.noBackupFilesDir.toPath().resolve("ferrex/receiver-executions/v1")
    })
    private val companionClientMutable = MutableStateFlow<ConnectedCompanionClient?>(null)
    val companionClient: StateFlow<ConnectedCompanionClient?> = companionClientMutable.asStateFlow()
    private val localReceiverMutable = MutableStateFlow<ReceiverKey?>(null)
    private val ownEnrollmentMutable = MutableStateFlow<ReceiverEnrollment?>(null)
    val ownEnrollment: StateFlow<ReceiverEnrollment?> = ownEnrollmentMutable.asStateFlow()
    internal data class EnrollmentClockReceipt(val serverTimeAtReceiptUpperBound: Instant, val receivedAtMillis: Long)
    private val enrollmentClockMutable = MutableStateFlow<EnrollmentClockReceipt?>(null)
    val enrollmentClock: StateFlow<EnrollmentClockReceipt?> = enrollmentClockMutable.asStateFlow()
    val companionGateway: CompanionGateway = CompanionGateway(scope, now, CompanionDisplayCache(::companionDisplay),
        queueFactory = { client -> ConnectedQueuePort(client, CompanionQueueDisplayCache { target ->
            val media = (target as? com.ferrex.android.core.companion.wire.StartTarget.OrdinaryMedia)?.mediaId
            media?.let(::companionMediaDisplay)?.let { listOfNotNull(it.subtitle, it.title).joinToString(" · ") }
        }) },
        transferFactory = { client -> ConnectedTransferTransport(scope, client,
            { operation -> companionGateway.captureTransfer(operation) },
            { operation, receipt -> companionGateway.publishTransferCompletion(operation, receipt) },
            { operation -> companionGateway.isTransferFollowCurrent(operation) }, companionGateway::captureReliableTransfer) })
    val companion get() = companionGateway.controller
    val companionActions = PhoneCompanionActions(companionGateway, now)
    private val companionPublications = CompanionRootPublications(companion)
    private val liveController = LiveCompanionController(companion,
        context.getSharedPreferences("playback-targets-v1", Context.MODE_PRIVATE), now, CompanionDisplayCache(::companionDisplay))
    private lateinit var liveConnection: LiveCompanionConnection
    private lateinit var livePlayback: LivePlaybackTarget
    private var livePresence: ReceiverPresence? = null

    private fun clearCompanionFacts() {
        localReceiverMutable.value = null
        ownEnrollmentMutable.value = null
        enrollmentClockMutable.value = null
    }

    init {
        check(Looper.myLooper() == Looper.getMainLooper())
        host = PlaybackServiceConnection.get(context, playback, streaming)
        val preparation = AcknowledgedChannelStreamPreparation { channelCredential(it.binding) }
        channelRuntime = ChannelRuntimeControllerBinding(host,
            OkHttpChannelTransport(capture = { binding -> channelCredential(binding)?.let { ChannelCredentials(it.bearer, it.current) } }),
            ChannelPendingFileStore(directory = { context.noBackupFilesDir.toPath().resolve("ferrex/channel-commands/v1") }), scope,
            authorityCurrent = ::current, authorityChanges = changes,
            leaseRemaining = { if (current(it)) ContentAccessAuthority.state.value.remainingValidityMillis() else 0L },
            routeResolver = ::route, streamPreparation = preparation::prepare, acknowledged = ::acknowledged,
            authFailed = { if (current(it)) auth.invalidateSessionFromPlayback() },
            launchRejected = { context -> if (current(context.binding)) {
                channelLaunchRefusalMutable.value = context
                DiagnosticLog.warn("ChannelRuntime", "stage=acknowledged_launch_refused authority_current=true")
            } }, prepareRoute = { requested ->
                val media = when (requested) {
                    is ChannelPlaybackContext.Finite -> requested.ticket.media_id
                    is ChannelPlaybackContext.Personal -> requested.ticket.ticket.media_id
                }
                val kind = when (media.kind) {
                    "movie" -> com.ferrex.android.core.companion.wire.MediaId.Kind.Movie
                    "episode" -> com.ferrex.android.core.companion.wire.MediaId.Kind.Episode
                    else -> null
                }
                current(requested.binding) && kind != null &&
                    prepareOrdinaryTarget(com.ferrex.android.core.companion.wire.MediaId(kind, WireUuid(media.id))) &&
                    current(requested.binding) && route(requested) != null
            })
        channelFeature = ChannelFeatureAdapter(channels,
            ReadOnlyChannelSources(collections, { library.state.value }, ::current, prepareSeries = ::prepareChannelSourceSeries),
            object : ChannelRuntimeFeaturePort {
                override val changes: Flow<*> = merge(channelRuntime.changes.map { Unit },
                    companion.state.map { Unit }, channelLaunchRefusalMutable.map { Unit },
                    localReceiverMutable.map { Unit }, programmeMetadata.revisions.map { Unit }, library.state.map { Unit },
                    this@AndroidConnectedPlaybackRoot.changes)
                override fun readState(): ChannelRuntimeReadState {
                    check(Looper.myLooper() == Looper.getMainLooper())
                    val actual = channelRuntime.readState()
                    val local = localChannelDestinationSelected() && actual.localDestinationSelected
                    return actual.copy(localDestinationSelected = local,
                        capturedSwitchAvailable = local && actual.capturedSwitchAvailable)
                }
                override suspend fun nextTurn(expected: ChannelPlaybackContext): ApiResult<Unit> {
                    check(Looper.myLooper() == Looper.getMainLooper())
                    if (closed.get() || !localChannelDestinationSelected() || !current(expected.binding) ||
                        (host.context as? ChannelExecutionContext)?.channel != expected)
                        return ApiResult.HttpError(409, "Channel player ownership changed")
                    return channelRuntime.nextTurn(expected)
                }
                override suspend fun switchChannel(expected: ChannelPlaybackContext, target: ChannelSwitchTarget): ApiResult<Unit> {
                    check(Looper.myLooper() == Looper.getMainLooper())
                    if (closed.get() || !localChannelDestinationSelected() || !current(expected.binding))
                        return ApiResult.HttpError(409, "Channel player ownership changed")
                    return channelRuntime.switchChannel(expected, target)
                }
                override fun retryRefusedLaunch(expected: ChannelPlaybackContext) = retryRefusedChannelLaunch(expected)
            }, ChannelMediaIdentityResolver(::channelIdentity), scope)
        scope.launch {
            merge(channels.state.map { Unit }, channels.homeChanges, channelFeature.programmeViewport.map { Unit }, host.updates.map { Unit }, changes)
                .map { programmeDemand() }.distinctUntilChanged().collectLatest(programmeMetadata::load)
        }
        scope.launch {
            merge(companion.state.map { Unit }, changes)
                .map { selectedReceiverDemand() }.distinctUntilChanged().collectLatest { demand ->
                    selectedReceiverMetadata.load(demand)
                    liveController.refreshDisplay()
                }
        }
        ordinaryPlayback = AndroidOrdinaryPlaybackRoot(host, channels, scope, changes, ordinaryStore, companionHttp,
            ::ordinaryAuthority, ::authorizedOrdinaryRoute, ::ordinaryNativeCurrent,
            prepare = { authority, issued, position ->
                val credentials = synchronized(interceptor) {
                    if (!authority.publication.http.current() || !authorizedOrdinaryRoute(issued.route)) null else
                        interceptor.contentAccessCredential().bearer?.let { bearer -> ChannelStreamCredentials(bearer) { authority.publication.http.current() } }
                }
                if (credentials == null) ApiResult.NetworkError("Viewing preparation authority changed") else
                    streams.prepare(authority.content.origin, issued.route,
                        position ?: issued.route.initialStartPositionMs, credentials)
            }, localSelected = ::localChannelDestinationSelected,
            leaseRemaining = { ContentAccessAuthority.state.value.remainingValidityMillis() },
            progressCommitted = { watchChanges.notifyWatchStateChanged("ordinary viewing acknowledgement") },
            prepareAuthorized = { requested ->
                val kind = when (requested.mediaType) {
                    BrowseMediaType.Movie -> com.ferrex.android.core.companion.wire.MediaId.Kind.Movie
                    BrowseMediaType.Episode -> com.ferrex.android.core.companion.wire.MediaId.Kind.Episode
                    else -> null
                }
                kind != null && prepareOrdinaryTarget(com.ferrex.android.core.companion.wire.MediaId(kind, WireUuid(requested.logicalMediaId))) && authorizedOrdinaryRoute(requested)
            }, installEof = { owner, issued ->
                ordinaryPlayback.retainReceiverInstallation(owner)
                receiverRuntime.installOrdinaryEof(owner, issued.operationId, issued.context)
            })
        receiverRuntime = AndroidReceiverRuntimeRoot(host, scope, receiverExecutionStore,
            ::currentReceiverEndpoint, ::nativeReceiverOwned,
            if (com.ferrex.android.BuildConfig.FLAVOR == "tv") ReceiverPlatform.AndroidTv else ReceiverPlatform.AndroidPhone,
            now, ordinaryOwner = ordinaryPlayback::receiverOwner, resolvePreparedRoute = ::preparedOrdinaryRoute,
            prepareTarget = ::prepareOrdinaryTarget,
            installed = ordinaryPlayback::retainReceiverInstallation,
            retainEnrollment = { value, serviceClock ->
                val fence = companion.readFence()
                val received = now()
                val serverTime = serviceClock.instant(received)
                if (fence != null && retainOwnReceiverPresence(fence, value.receiver, serverTime, received)) {
                    ownEnrollmentMutable.value = value
                    enrollmentClockMutable.value = EnrollmentClockReceipt(serverTime, received)
                }
            }, processLease = receiverProcessLease,
            preflight = { client, delivery, current, deadline -> transferPreflight.prepare(client, delivery, current, deadline) },
            authorityChanged = { if (::livePlayback.isInitialized) livePlayback.refreshAuthority() },
            channels = channelRuntime, channelSourceCommitted = { original ->
                val binding = channelRuntime.controller.admittedState().binding
                if (binding != null && current(binding) && ChannelJournalScope.from(binding) == original.key.scope)
                    watchChanges.notifyWatchStateChanged("channel source commitment")
            })
        livePlayback = LivePlaybackTarget(host, scope, now,
            publish = { liveConnection.publish(it) }, result = { id, outcome, sequence -> liveConnection.result(id, outcome, sequence) },
            authority = receiverRuntime::liveAuthority, stop = receiverRuntime::stopLivePlayback, nativeObservationEnabled = receiverRuntime::nativeObservationEnabled,
            publicationWithheld = receiverRuntime::nativePublicationWithheld)
        liveConnection = LiveCompanionConnection(scope, companionHttp, now,
            if (com.ferrex.android.BuildConfig.FLAVOR == "tv") ReceiverPlatform.AndroidTv else ReceiverPlatform.AndroidPhone,
            selected = liveController::restore, event = { message ->
                liveController.event(message)
                if (message is LiveServerMessage.Welcome) {
                    livePresence = message.target.receiver
                    localReceiverMutable.value = ReceiverKey(message.target.receiver.deviceSessionId.value, message.target.receiver.incarnation.value)
                    livePlayback.connected()
                    receiverRuntime.bind(companionClientMutable.value, channelBinding(), message.target.receiver.incarnation)
                    companionGateway.durableChanged()
                }
                if (message is LiveServerMessage.Cancel) livePlayback.cancel(message.id)
                if (message is LiveServerMessage.DurableChanged) {
                    receiverRuntime.bind(companionClientMutable.value, channelBinding(), livePresence?.incarnation)
                    receiverRuntime.wake(); companionGateway.durableChanged()
                }
            }, disconnected = {
                livePresence = null; liveController.disconnected(); livePlayback.disconnected()
            }, execute = livePlayback::execute, preferReliable = true,
            negotiateProtocol = { companionClientMutable.value?.receiverSocketProtocol() },
            protocol = { version -> companionClientMutable.value?.liveProtocol(version) })
        liveController.connection = liveConnection
        companionGateway.live = liveController
        liveController.changed = companionGateway::durableChanged
        companion.liveRequest = liveController::request
        host.onLocalMutation = { _, sequence -> receiverRuntime.localMutation(sequence) }
        host.bindCompanion(companion, now) { it == localReceiverMutable.value }
        companionGateway.startUpdates()
        scope.launch {
            while (isActive && !closed.get()) {
                // A real authority expiry is a null publication. Later equal-key renewal can then
                // bind afresh; an uninterrupted equal lease renewal retains the publication.
                if (companionClientMutable.value?.isCurrent() == false) {
                    companionPublications.publish(null)
                    companionActions.closeChoices()
                    clearCompanionFacts()
                    companionGateway.bind(null)
                    liveConnection.bind(null)
                    receiverRuntime.bind(null, null)
                    companionClientMutable.value = null
                }
                companionGateway.tick()
                delay(1000)
            }
        }
        scope.launch {
            changes.collect {
                val channel = channelBinding()
                channels.bind(channel)
                if (channelLaunchRefusalMutable.value?.binding != channel) channelLaunchRefusalMutable.value = null
                if (channelDispatchFailureMutable.value?.fence?.binding != channel) channelDispatchFailureMutable.value = null
                val captured = synchronized(interceptor) {
                    val device = auth.authenticatedDeviceIdentity() ?: return@synchronized null
                    val content = channelBinding()
                    captureCompanionRootPublication(interceptor, device, content,
                        serverSessionCurrent = { auth.serverAuthSessionId.value },
                        deviceCurrent = { if (closed.get()) null else auth.authenticatedDeviceIdentity() },
                        contentCurrent = ::channelBinding)
                }
                if (!companionPublications.publish(captured)) return@collect
                companionActions.closeChoices()
                clearCompanionFacts()
                val client = captured?.let { ConnectedCompanionClient(it.http, companionHttp, journal,
                    reliablePlaybackRequested = true, playbackSessionRequested = true, nativeObservationRequested = true, passiveQuiescenceRequested = true) }
                companionClientMutable.value = client
                companionGateway.bind(client)
                liveConnection.bind(captured?.http)
                receiverRuntime.bind(null, null)
                ordinaryPlayback.publicationChanged()
                // Read-only discovery never selects a target or restores a playback permit.
                if (client != null) scope.launch { companionGateway.refresh() }
            }
        }
    }

    /** Use only a factual current own-receiver enrollment; never the local UUID as an incarnation. */
    fun retainOwnReceiverPresence(fence: CompanionReadFence, presence: ReceiverPresence,
        serverTime: Instant, receivedAtMillis: Long): Boolean {
        check(Looper.myLooper() == Looper.getMainLooper())
        val device = auth.authenticatedDeviceIdentity() ?: return false
        if (closed.get() || companion.readFence() != fence || presence.deviceSessionId.value != device.deviceSessionId ||
            presence.clientDeviceId.value != device.clientDeviceId || presence.state != PresenceState.Fresh || receivedAtMillis > now() ||
            presence.platform !in setOf(ReceiverPlatform.AndroidPhone, ReceiverPlatform.AndroidTv)) return false
        val remaining = runCatching { java.time.Duration.between(serverTime, Instant.parse(presence.expiresAt)).toMillis() }.getOrNull() ?: return false
        if (remaining <= 0 || remaining <= now() - receivedAtMillis) return false
        localReceiverMutable.value = ReceiverKey(presence.deviceSessionId.value, presence.incarnation.value)
        return true
    }
    /** Read the released5517 own-receiver facts; absence does not invent counters or registration. */
    suspend fun refreshOwnEnrollment(incarnation: WireUuid): CompanionHttpResult<ReceiverEnrollment> {
        check(Looper.myLooper() == Looper.getMainLooper())
        val client = companionClientMutable.value
            ?: return CompanionHttpResult.Failure(CompanionHttpFailure.BindingChanged, CompanionDelivery.NotDispatched)
        val fence = companion.readFence()
            ?: return CompanionHttpResult.Failure(CompanionHttpFailure.BindingChanged, CompanionDelivery.NotDispatched)
        val started = now()
        val result = client.enrollment(incarnation)
        if (result is CompanionHttpResult.Success) {
            if (closed.get() || companionClientMutable.value !== client || companion.readFence() != fence)
                return CompanionHttpResult.Failure(CompanionHttpFailure.BindingChanged, CompanionDelivery.ReadOnly)
            val received = now()
            // Bound arrival conservatively by the entire request round trip, without a local wall-clock guess.
            val clock = runCatching { Instant.parse(result.value.serverTime).plusMillis((received - started).coerceAtLeast(0)) }.getOrNull()
            if (clock != null && retainOwnReceiverPresence(fence, result.value.receiver, clock, received)) {
                ownEnrollmentMutable.value = result.value
                enrollmentClockMutable.value = EnrollmentClockReceipt(clock, received)
            }
            else return CompanionHttpResult.Failure(CompanionHttpFailure.InvalidResponse, CompanionDelivery.ReadOnly)
        }
        return result
    }
    override fun close() {
        if (!closed.compareAndSet(false, true)) return
        val dispose = {
            programmeMetadata.close()
            selectedReceiverMetadata.close()
            channels.bind(null); channelLaunchRefusalMutable.value = null
            channelDispatchFailureMutable.value = null
            clearCompanionFacts()
            companionPublications.publish(null)
            companionActions.closeChoices()
            liveConnection.close()
            companionGateway.close()
            receiverRuntime.close()
            host.onLocalMutation = { _, _ -> }
            companionClientMutable.value = null
            scope.cancel()
        }
        if (Looper.myLooper() == Looper.getMainLooper()) dispose() else android.os.Handler(Looper.getMainLooper()).post { dispose() }
    }
}
