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
import com.ferrex.android.core.companion.*
import com.ferrex.android.core.companion.wire.ReceiverSnapshot
import com.ferrex.android.core.companion.wire.ReceiverPresence
import com.ferrex.android.core.companion.wire.PresenceState
import com.ferrex.android.core.companion.wire.ReceiverPlatform
import com.ferrex.android.core.companion.wire.ReceiverEnrollment
import com.ferrex.android.core.companion.wire.WireUuid
import com.ferrex.android.core.contentaccess.*
import com.ferrex.android.core.detail.*
import com.ferrex.android.core.diagnostics.DiagnosticLog
import com.ferrex.android.core.library.LibraryRepository
import com.ferrex.android.core.playback.*
import com.ferrex.android.core.playback.receiver.ReceiverExecutionFileStore
import com.ferrex.android.core.playback.service.PlaybackServiceConnection
import com.ferrex.android.core.watch.WatchStateInvalidationBus
import com.ferrex.android.navigation.RouteRestoreBinding
import kotlinx.coroutines.*
import kotlinx.coroutines.flow.*
import kotlinx.serialization.decodeFromString
import okhttp3.OkHttpClient
import java.io.File
import java.time.Instant
import java.util.concurrent.atomic.AtomicBoolean

/** One application/service graph. Activities receive these exact owners, never reconstructed ones. */
internal class AndroidConnectedPlaybackRoot(
    context: Context, private val auth: AuthManager, private val interceptor: AuthInterceptor,
    private val library: LibraryRepository, playback: PlaybackSessionDependencies,
    streaming: OkHttpClient, companionHttp: OkHttpClient, collections: CollectionTransport, parent: CoroutineScope,
    private val watchChanges: WatchStateInvalidationBus,
) : AutoCloseable {
    private val closed = AtomicBoolean()
    private val scope = CoroutineScope(parent.coroutineContext + Dispatchers.Main.immediate)
    private val now: () -> Long = SystemClock::elapsedRealtime
    private val changes = combine(auth.sessionState, auth.serverAuthSessionId, interceptor.credentialRevision,
        ContentAccessAuthority.state) { _, _, _, _ -> Unit }
    val host: PlaybackSessionHost
    private val channelRuntime: ChannelRuntimeControllerBinding
    val channels get() = channelRuntime.controller
    val channelFeature: ChannelFeatureAdapter
    private val channelLaunchRefusalMutable = MutableStateFlow<ChannelPlaybackContext?>(null)
    val channelLaunchRefusal: StateFlow<ChannelPlaybackContext?> = channelLaunchRefusalMutable.asStateFlow()
    internal data class ChannelDispatchFailure(val fence: ChannelFeatureFence, val nextTurn: Boolean)
    private val channelDispatchFailureMutable = MutableStateFlow<ChannelDispatchFailure?>(null)
    val channelDispatchFailure: StateFlow<ChannelDispatchFailure?> = channelDispatchFailureMutable.asStateFlow()
    private var channelDispatchJob: Job? = null

    /** True means admission on the retained service scope; controller/service facts settle playback. */
    fun playChannelLocal(fence: ChannelFeatureFence): Boolean = dispatchChannel(fence, nextTurn = false)
    fun nextChannelTurn(fence: ChannelFeatureFence): Boolean = dispatchChannel(fence, nextTurn = true)
    private fun dispatchChannel(fence: ChannelFeatureFence, nextTurn: Boolean): Boolean {
        check(Looper.myLooper() == Looper.getMainLooper())
        if (closed.get() || !current(fence.binding) || channelDispatchJob?.isActive == true) return false
        val model = channelFeature.snapshot()
        if (model.fence != fence || (if (nextTurn) model.board?.canNextTurn != true else model.board?.localPlay?.action == null)) return false
        channelDispatchFailureMutable.value = null
        channelDispatchJob = scope.launch {
            val result = try { if (nextTurn) channelFeature.nextTurn(fence) else channelFeature.playLocal(fence) }
            catch (cancelled: CancellationException) { throw cancelled }
            catch (_: Exception) { ApiResult.NetworkError("Channel action unavailable") }
            if (result !is ApiResult.Success && !closed.get() && current(fence.binding) && channelFeature.snapshot().fence == fence)
                channelDispatchFailureMutable.value = ChannelDispatchFailure(fence, nextTurn)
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
    private fun localChannelDestinationSelected(): Boolean {
        val state = companion.state.value
        val chosen = state.destination?.key ?: state.selection?.target?.key
        return !host.remoteControlSelected && (chosen?.let { it == localReceiverMutable.value } ?: true)
    }
    private fun channelIdentity(binding: ChannelBinding, media: CollectionMediaId, series: CanonicalSeriesKey?): ChannelMediaIdentity? {
        if (!current(binding)) return null
        val state = library.state.value
        val cache = state.scope ?: return null
        if (!ContentAccessAuthority.isCurrent(cache) || cache.canonicalServerUrl != binding.origin ||
            cache.userId != binding.route.identity.accountId) return null
        val detail = DetailCache.resolve(state, MediaRouteArgs(BrowseMediaType.fromApi(media.kind), media.id, null, BrowseSourceSurface.LibraryGrid))
        return when (detail) {
            is DetailLoadResult.Movie -> if (series == null && ContentAccessAuthority.permits(cache, detail.detail.libraryId))
                ChannelMediaIdentity(null, null, null, detail.detail.images.poster?.iid) else null
            is DetailLoadResult.Episode -> if (ContentAccessAuthority.permits(cache, detail.detail.libraryId) &&
                (series == null || (series.provider == "tmdb" && series.series_id == detail.detail.tmdbSeriesId)))
                ChannelMediaIdentity(detail.parentSeries?.title, detail.detail.seasonNumber, detail.detail.episodeNumber,
                    detail.parentSeries?.images?.poster?.iid ?: detail.detail.images.poster?.iid) else null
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
    private var companionTransport: ConnectedOperationTransport? = null
    private data class CommandFact(val fence: CompanionReadFence, val snapshot: ReceiverSnapshot,
        val serverTime: Instant, val receivedAtMillis: Long, val expiresAt: Instant)
    private var commandFact: CommandFact? = null
    private val localReceiverMutable = MutableStateFlow<ReceiverKey?>(null)
    private val ownEnrollmentMutable = MutableStateFlow<ReceiverEnrollment?>(null)
    val ownEnrollment: StateFlow<ReceiverEnrollment?> = ownEnrollmentMutable.asStateFlow()
    internal data class EnrollmentClockReceipt(val serverTimeAtReceiptUpperBound: Instant, val receivedAtMillis: Long)
    private val enrollmentClockMutable = MutableStateFlow<EnrollmentClockReceipt?>(null)
    val enrollmentClock: StateFlow<EnrollmentClockReceipt?> = enrollmentClockMutable.asStateFlow()
    val companion = CompanionController(object : CompanionOperationTransport {
        override fun submit(operation: CompanionOperation, complete: (CompanionReceipt) -> Unit) {
            val transport = companionTransport
            if (closed.get() || transport == null) complete(CompanionReceipt(operation.id, CompanionOperationStatus.Rejected))
            else transport.submit(operation, complete)
        }
        override fun readback(operation: CompanionOperation, complete: (CompanionReceipt) -> Unit) {
            val transport = companionTransport
            if (closed.get() || transport == null) complete(CompanionReceipt(operation.id, CompanionOperationStatus.Unknown))
            else transport.readback(operation, complete)
        }
    }, now)
    private val companionPublications = CompanionRootPublications(companion)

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
            } })
        channelFeature = ChannelFeatureAdapter(channels,
            ReadOnlyChannelSources(collections, { library.state.value }, ::current),
            object : ChannelRuntimeFeaturePort {
                override val changes: Flow<*> = merge(host.updates.map { Unit }, host.state.map { Unit },
                    companion.state.map { Unit }, channelLaunchRefusalMutable.map { Unit },
                    localReceiverMutable.map { Unit }, this@AndroidConnectedPlaybackRoot.changes)
                override fun readState(): ChannelRuntimeReadState {
                    check(Looper.myLooper() == Looper.getMainLooper())
                    val owned = (host.context as? ChannelExecutionContext)?.channel?.takeIf { current(it.binding) }
                    return ChannelRuntimeReadState(localChannelDestinationSelected(), owned,
                        capturedSwitchAvailable = false, refusedLaunchContext = channelLaunchRefusalMutable.value)
                }
                override suspend fun nextTurn(expected: ChannelPlaybackContext): ApiResult<Unit> {
                    check(Looper.myLooper() == Looper.getMainLooper())
                    if (closed.get() || !localChannelDestinationSelected() || !current(expected.binding) ||
                        (host.context as? ChannelExecutionContext)?.channel != expected)
                        return ApiResult.HttpError(409, "Channel player ownership changed")
                    return channelRuntime.skipCurrent()
                }
                override suspend fun switchChannel(expected: ChannelPlaybackContext, target: ChannelSwitchTarget) =
                    ApiResult.HttpError(409, "Captured channel switch is unavailable")
                override fun retryRefusedLaunch(expected: ChannelPlaybackContext) = retryRefusedChannelLaunch(expected)
            }, ChannelMediaIdentityResolver(::channelIdentity), scope)
        host.bindCompanion(companion, now) { it == localReceiverMutable.value }
        scope.launch {
            changes.collect {
                val channel = channelBinding()
                channels.bind(channel)
                if (channelLaunchRefusalMutable.value?.binding != channel) channelLaunchRefusalMutable.value = null
                if (channelDispatchFailureMutable.value?.fence?.binding != channel) channelDispatchFailureMutable.value = null
                val captured = synchronized(interceptor) {
                    val device = auth.authenticatedDeviceIdentity() ?: return@synchronized null
                    val content = channelBinding() ?: return@synchronized null
                    captureCompanionRootPublication(interceptor, device, content,
                        serverSessionCurrent = { auth.serverAuthSessionId.value },
                        deviceCurrent = { if (closed.get()) null else auth.authenticatedDeviceIdentity() },
                        contentCurrent = ::channelBinding)
                }
                if (!companionPublications.publish(captured)) return@collect
                companionTransport = null; commandFact = null; localReceiverMutable.value = null
                ownEnrollmentMutable.value = null; enrollmentClockMutable.value = null
                val client = captured?.let { ConnectedCompanionClient(it.http, companionHttp, journal) }
                companionClientMutable.value = client
                companionTransport = client?.let { scopedClient -> ConnectedOperationTransport(scope, scopedClient) { operation ->
                    val fact = commandFact ?: return@ConnectedOperationTransport null
                    if (closed.get() || companion.readFence() != fact.fence || operation.authority != scopedClient.authority) return@ConnectedOperationTransport null
                    val serverNow = fact.serverTime.plusMillis((now() - fact.receivedAtMillis).coerceAtLeast(0))
                    if (!serverNow.isBefore(fact.expiresAt)) return@ConnectedOperationTransport null
                    captureConnectedCommand(operation, fact.snapshot.expected(), serverNow.toString(), fact.expiresAt.toString())
                } }
                // Capability discovery is read-only; it never selects a target or restores a submit permit.
                if (client != null) scope.launch { client.capabilities() }
            }
        }
    }

    /** Incoming wire owner supplies a complete admitted snapshot and actual response clock/expiry. */
    fun retainCommandSnapshot(fence: CompanionReadFence, snapshot: ReceiverSnapshot, serverTime: Instant,
        receivedAtMillis: Long, expiresAt: Instant): Boolean {
        check(Looper.myLooper() == Looper.getMainLooper())
        val selection = companion.state.value.selection ?: return false
        if (closed.get() || companion.readFence() != fence || snapshot.fence.incarnation.value != selection.target.key.incarnation ||
            receivedAtMillis > now() || !serverTime.isBefore(expiresAt) || runCatching { snapshot.validate() }.isFailure) return false
        commandFact = CommandFact(fence, snapshot, serverTime, receivedAtMillis, expiresAt)
        return true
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
            channels.bind(null); channelLaunchRefusalMutable.value = null
            channelDispatchFailureMutable.value = null
            companionTransport = null; commandFact = null; localReceiverMutable.value = null
            ownEnrollmentMutable.value = null
            enrollmentClockMutable.value = null
            companionPublications.publish(null); companionClientMutable.value = null
        }
        if (Looper.myLooper() == Looper.getMainLooper()) dispose() else android.os.Handler(Looper.getMainLooper()).post { dispose() }
    }
}
