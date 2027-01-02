package com.ferrex.android.core.di

import com.ferrex.android.core.api.ServerConfig

import android.content.Context
import android.os.Looper
import android.os.SystemClock
import com.ferrex.android.core.api.AuthInterceptor
import com.ferrex.android.core.api.ApiResult
import com.ferrex.android.core.auth.AuthManager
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
import com.ferrex.android.core.remote.shownName

/** One application/service graph. Activities receive these exact owners, never reconstructed ones. */
internal class AndroidConnectedPlaybackRoot(
    context: Context, private val auth: AuthManager, private val connection: com.ferrex.android.core.connection.ConnectionHost,
    private val interceptor: AuthInterceptor,
    private val library: LibraryRepository, private val playback: PlaybackSessionDependencies,
    streaming: OkHttpClient, private val companionHttp: OkHttpClient, collections: CollectionTransport, parent: CoroutineScope,
    private val watchChanges: WatchStateInvalidationBus,
    private val occurrences: CollectionOccurrenceResolver,
    private val playbackTargets: PlaybackTargetAdmission,
    private val queueWatch: com.ferrex.android.core.watch.WatchRepository? = null,
    private val queueImages: com.ferrex.android.core.image.ImageResolver? = null,
    private val queueImagePipeline: com.ferrex.android.core.image.FerrexImagePipeline? = null,
    private val catalogTransport: OkHttpLibraryIndexTransport? = null,
) : AutoCloseable {
    private val closed = AtomicBoolean()
    private val artworkContext = context.applicationContext
    private val scope = CoroutineScope(parent.coroutineContext + SupervisorJob(parent.coroutineContext[Job]) + Dispatchers.Main.immediate)
    private val now: () -> Long = SystemClock::elapsedRealtime
    // Local identity of this retained service/host graph; never a server device/incarnation ID.
    private val receiverProcessLease by lazy { runCatching {
        com.ferrex.android.core.playback.receiver.ReceiverProcessLease.acquire(context.noBackupFilesDir.toPath().resolve("ferrex/receiver-process/v2"))
    }.getOrNull() }
    private val transferPreflight = com.ferrex.android.core.playback.receiver.Media3TransferPreflight(context.applicationContext, streaming, now)
    private val nativeOwnerId = WireUuid(UUID.randomUUID().toString())
    private val changes = combine(connection.session, auth.serverAuthSessionId, interceptor.credentialRevision,
        ContentAccessAuthority.state) { _, _, _, _ -> Unit }
    lateinit var remote: com.ferrex.android.core.remote.RemoteRuntime
        private set
    val host: PlaybackSessionHost
    private val channelRuntime: ChannelRuntimeControllerBinding
    val channels get() = channelRuntime.controller
    val channelFeature: ChannelFeatureAdapter
    val ordinaryPlayback: AndroidOrdinaryPlaybackRoot
    private lateinit var playerQueue: PlaybackQueueBinding
    private val seriesQueueSource = SeriesPlaybackQueueSource()
    private val emptyQueueWatch = com.ferrex.android.core.watch.WatchRepositoryState()
    private val queueSeriesHydration=SeriesQueueHydration()
    private fun ensureQueueSeries(force: Boolean=false) {
        val route=host.activeRoute?.takeIf {it.mediaType==BrowseMediaType.Episode && host.context !is ChannelExecutionContext}
        val binding=channelBinding()
        if(route==null || binding==null) {queueSeriesHydration.cancel();return}
        if(playerQueue.state.value?.facts?.source==com.ferrex.presentation.core.QueueSource.SERIES) return
        val owner=playbackTargets.find(route.mediaType,route.logicalMediaId)?.identity?.libraryId
            ?: ordinaryPlaybackTarget(route)?.libraryId ?: return
        queueSeriesHydration.request(scope,binding,route,{library.state.value},
            current={current(binding) && host.activeRoute==route},force=force,
            load={prepareChannelSourceSeries(binding,owner)},
            loaded={playerQueue.refresh();publishPlayerQueue()})
    }
    private val ordinaryStore = OrdinaryViewingFileStore(directory = {
        context.noBackupFilesDir.toPath().resolve("ferrex/ordinary-viewings/v1")
    })
    private val streams = CapturedPlaybackStreamPreparation()
    val broadcast by lazy {
        com.ferrex.android.core.broadcast.BroadcastTransport(
            scope,
            capture = { binding ->
                channelCredential(binding)?.let { ChannelCredentials(it.bearer, it.answered, it.unanswered, it.current) }
            },
            canTune = { !closed.get() && localPlayerFree() },
        )
    }

    private fun localPlayerFree() = host.activeRoute == null
    private val channelTransport = OkHttpChannelTransport(capture = { binding ->
        channelCredential(binding)?.let { ChannelCredentials(it.bearer, it.answered, it.unanswered, it.current) }
    })
    private val homeArtwork = HomeProgrammeArtwork(
        resolve = channelTransport::programmeReferences,
        current = { read -> !closed.get() && read.key?.binding?.let(::current) == true &&
            channels.admittedHomeSummaries() === read },
        local = { binding, media -> channelMediaIdentity(binding, media, null, null) { library.state.value } },
    )
    private val programmeMetadata = ChannelProgrammeMetadata(
        resolve = { binding, media -> occurrences.resolve(CollectionAuthority(binding.origin,
            binding.route.identity.accountId, binding.route.sessionKey, binding.route.grantKey, binding.route.epoch), media) },
        current = { demand -> !closed.get() && current(demand.binding) && programmeDemand() == demand },
        hasLocalIdentity = { binding, media ->
            val identity = channelMediaIdentity(binding, media, null, null) { library.state.value }
            identity?.posterId != null && identity.wideArt != null &&
                (media.kind == "movie" || !identity.seriesTitle.isNullOrBlank())
        },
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
    fun visibilityChanged(visible: Boolean) {
        host.visibilityChanged(visible)
        remote.visible = visible
        ordinaryPlayback.visibilityChanged(visible)
    }
    private val channelLaunchRefusalMutable = MutableStateFlow<ChannelPlaybackContext?>(null)
    val channelLaunchRefusal: StateFlow<ChannelPlaybackContext?> = channelLaunchRefusalMutable.asStateFlow()
    internal data class ChannelDispatchFailure(val fence: ChannelFeatureFence, val nextTurn: Boolean)
    private val channelDispatchFailureMutable = MutableStateFlow<ChannelDispatchFailure?>(null)
    val channelDispatchFailure: StateFlow<ChannelDispatchFailure?> = channelDispatchFailureMutable.asStateFlow()
    private var channelDispatchJob: Job? = null

    /** True means admission on the retained service scope; controller/service facts settle playback. */
    fun playChannelLocal(fence: ChannelFeatureFence): Boolean = dispatchChannel(fence, nextTurn = false)
    fun playChannelChoice(fence: ChannelFeatureFence, choice: ChannelPlayChoice): Boolean =
        dispatchChannel(fence, nextTurn = false, choice = choice)
    private fun offerMove(model: ChannelFeatureReadModel) {
        val mode = model.playbackMode ?: return
        val fence = model.fence ?: return
        val screen = mode.device_id?.let(host.channelDeviceName)
        channels.offerMove(fence, mode, screen)
    }

    /** Home summaries identify a target; the normal board read and runtime owner still admit Play. */
    fun playHomeChannel(expected: com.ferrex.android.core.channels.ChannelHomeReadKey,
        card: com.ferrex.android.core.channels.ChannelHomeCardPresentation, callerCurrent: () -> Boolean,
        onAdmitted: (ChannelFeatureFence) -> Unit, onReview: () -> Unit, onRefused: () -> Unit): Boolean {
        check(Looper.myLooper() == Looper.getMainLooper())
        val originating = OrdinaryLaunchOrigin(host)
        val controls = host.controlGeneration
        fun currentOrigin() = originating.current() && host.controlGeneration == controls
        fun currentHome(): Boolean {
            return !closed.get() && current(expected.binding) && callerCurrent() && localChannelDestinationSelected() && currentOrigin() &&
                channelFeature.homeSummaryRead().matchesHomePlayback(expected, card)
        }
        if (!currentHome() || channelDispatchJob?.isActive == true || channels.admittedState().let {
                !it.recoveryRestored || it.pending != null || it.sending
            }) return false
        if (remote.party.offer(com.ferrex.remote.core.PartyChoice.Channel(card.channelId, card.definitionRevision.toULong()), card.title)) return true
        fun start(idle: Boolean) {
            channelDispatchJob = scope.launch {
                var launched = false
                try {
                    val before = channelFeature.currentFence()
                    if (before == null || !currentHome() || !channelFeature.open(before, card.channelId)) return@launch
                    val opened = channelFeature.currentFence() ?: return@launch
                    channels.state.first { it.binding != opened.binding || it.scene != opened.scene ||
                        it.status != com.ferrex.android.core.channels.ChannelFeatureStatus.Loading }
                    val openedModel = channelFeature.snapshot()
                    if (!currentHome() || openedModel.fence != opened || openedModel.board?.board?.channelId != card.channelId) {
                        if (callerCurrent()) onRefused()
                        return@launch
                    }
                    val choices = openedModel.board.playChoices
                    val admission = choices.admission(idle)
                    if (admission == null || !openedModel.canPlayFromHome(card, idle)) {
                        if (admission == null && choices.elsewhere) offerMove(openedModel)
                        onReview()
                        return@launch
                    }
                    onAdmitted(opened)
                    // The caller may now hand this same operation to its player surface. Keep the original
                    // native/control guard until playLocal admits it, without rechecking the retired Home view.
                    if (!currentOrigin() || closed.get() || !current(expected.binding) || !localChannelDestinationSelected()) return@launch
                    val result = try { channelFeature.playLocal(opened, openedModel, admission) }
                    catch (cancelled: CancellationException) { throw cancelled }
                    catch (_: Exception) { ApiResult.NetworkError("Channel action unavailable") }
                    launched = result is ApiResult.Success
                    if (!launched && callerCurrent()) onRefused()
                } finally {
                    if (!launched && !closed.get()) remote.party.cancelChannelStart(card.channelId)
                }
            }
        }
        return remote.party.tune(card.channelId, false, ::currentHome, ::start)
    }
    fun nextChannelTurn(fence: ChannelFeatureFence): Boolean = dispatchChannel(fence, nextTurn = true)
    fun playUpdatedLineup(choice: UpdatedChannelLineup): Boolean =
        dispatchChannel(choice.fence, nextTurn = false, updated = choice)

    private fun dispatchChannel(fence: ChannelFeatureFence, nextTurn: Boolean, updated: UpdatedChannelLineup? = null,
        choice: ChannelPlayChoice = ChannelPlayChoice.Play): Boolean {
        check(Looper.myLooper() == Looper.getMainLooper())
        if (closed.get() || !current(fence.binding) || channelDispatchJob?.isActive == true) return false
        val model = channelFeature.snapshot()
        if (model.fence != fence || (if (nextTurn) model.board?.canNextTurn != true else model.board?.localPlay?.action == null)) return false
        if (updated != null && (remote.party.invitation || (model.board as? ChannelBoardReadModel.Finite)?.updated != updated)) return false
        val board = model.board ?: return false
        val choices = board.playChoices
        if (!choices.allows(choice)) return false
        if (!nextTurn && remote.party.invitation) {
            if (choice != ChannelPlayChoice.Play) return false
            val revision = when (board) {
                is com.ferrex.android.core.channels.ChannelBoardReadModel.Finite -> board.definition.revision
                is com.ferrex.android.core.channels.ChannelBoardReadModel.Personal -> board.definition.revision
            }
            return remote.party.offer(com.ferrex.remote.core.PartyChoice.Channel(board.board.channelId, revision.toULong()), board.board.title)
        }
        channelDispatchFailureMutable.value = null
        val origin = OrdinaryLaunchOrigin(host)
        fun stillCurrent() = !closed.get() && current(fence.binding) && origin.current() &&
            channelFeature.snapshot().samePlaybackAs(model)
        fun start(admission: ChannelAdmission = ChannelAdmission.Local) {
            channelDispatchJob = scope.launch {
                val result = try {
                    if (!host.resolveSourceChange()) ApiResult.NetworkError("Transfer source outcome is still unconfirmed")
                    else if (updated != null && remote.party.invitation) ApiResult.HttpError(409, "A watch party is active")
                    else if (updated != null) channelFeature.playUpdated(updated)
                    else if (nextTurn) channelFeature.nextTurn(fence, model) else channelFeature.playLocal(fence, model, admission)
                }
                catch (cancelled: CancellationException) { throw cancelled }
                catch (_: Exception) { ApiResult.NetworkError("Channel action unavailable") }
                if (result !is ApiResult.Success && !closed.get() && current(fence.binding) && channelFeature.currentFence() == fence) {
                    if (!nextTurn) remote.party.cancelChannelStart(board.board.channelId)
                    channelDispatchFailureMutable.value = ChannelDispatchFailure(fence, nextTurn)
                    channels.playbackDispatchFailed(fence)
                }
            }
        }
        if (nextTurn || board.localPlay.action == ChannelLocalPlayAction.RetryRefusedLaunch) {
            start()
            return true
        }
        // Recheck even after confirmation. A newly joinable screen wins,
        // and a move may publish the new player. Only a solo choice opts out.
        return remote.party.tune(board.board.channelId, choice == ChannelPlayChoice.Solo || updated != null, ::stillCurrent) { idle ->
            val admission = choices.admission(idle, choice)
            if (admission == null) {
                remote.party.cancelChannelStart(board.board.channelId)
                channelDispatchFailureMutable.value = ChannelDispatchFailure(fence, false)
                if (choices.elsewhere) offerMove(model) else channels.playbackDispatchFailed(fence)
            } else start(admission)
        }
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
            if (original != null) channels.discardAndReload()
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

    // The binding is a pure function of the device identity, the session and the published grant,
    // and playback asks for it several times on every player event: it is recomputed only when one
    // of them is a new object. Guarded by the interceptor monitor, like the computation.
    private var bindingDevice: com.ferrex.android.core.auth.AuthenticatedDeviceIdentity? = null
    private var bindingSession: com.ferrex.android.core.connection.SignedInSession? = null
    private var bindingState: ContentAccessState? = null
    private var bindingAnswer: ChannelBinding? = null

    private fun channelBinding(): ChannelBinding? = synchronized(interceptor) {
        if (closed.get()) return@synchronized null
        val device = auth.authenticatedDeviceIdentity() ?: return@synchronized null
        val state = ContentAccessAuthority.state.value
        val session = connection.session.value
        if (device === bindingDevice && session === bindingSession && state === bindingState) return@synchronized bindingAnswer
        val route = RouteRestoreBinding.current(session, state)
        val grant = state.currentGrant()
        val answer = if (route == null || grant == null) null
            else ChannelBinding(route, grant.policyRevision, grant.corpusRevision, device.clientDeviceId)
                .takeIf { runCatching { it.validate() }.isSuccess }
        bindingDevice = device; bindingSession = session; bindingState = state; bindingAnswer = answer
        answer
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
    internal suspend fun recentForSystem() = ordinaryPlayback.recentForSystem(auth::storedPlaybackIdentity)

    private fun ordinaryAuthority(): OrdinaryRootAuthority? = synchronized(interceptor) {
        if (closed.get()) return@synchronized null
        val device = auth.authenticatedDeviceIdentity() ?: return@synchronized null
        val content = channelBinding() ?: return@synchronized null
        val endpoint=endpoint(device,content)
        val valid={
            val current=auth.authenticatedDeviceIdentity()
            !closed.get() && current?.serverUrl==device.serverUrl && current.accountId==device.accountId &&
                current.loginGeneration==device.loginGeneration && channelBinding()!=null
        }
        val http=com.ferrex.android.core.playback.ordinary.OrdinaryHttpBinding(endpoint,valid) { path ->
            okhttp3.Request.Builder().url(ServerConfig.transportUrl(content.origin)+path)
                .header("Authorization","Bearer ${interceptor.contentAccessCredential().bearer.orEmpty()}")
                .header("Accept","application/json")
        }
        OrdinaryRootAuthority(device,content,http,endpoint)
    }
    private fun authorizedOrdinaryRoute(route: PlaybackRouteContract): Boolean {
        val content = channelBinding() ?: return false
        val source = ordinaryPlaybackTarget(route) ?: return false
        val owner = source.libraryId ?: return false
        if (owner !in content.route.permittedLibraries) return false
        if (playbackTargets.find(route) != null) return true
        ordinaryPlayback.nativeAuthorityFor(route)?.let { proof ->
            val device = auth.authenticatedDeviceIdentity()
            if (device != null && device.loginGeneration == proof.device.loginGeneration &&
                proof.endpoint.sameNativePlaybackOwner(endpoint(device, content))) return true
        }
        return false
    }
    private suspend fun prepareOrdinaryTarget(media: com.ferrex.android.core.companion.wire.MediaId): Boolean {
        return playbackTargets.resolve(BrowseMediaType.fromApi(media.kind.name.lowercase()), media.id.value) is PlaybackAdmission.Ready
    }
    /** Carry the admitted target through binding; a Load never re-resolves it from a second cache. */
    private suspend fun admitRemotePlayback(item: com.ferrex.remote.core.Item): PlaybackAdmission<BoundPlaybackTarget> =
        playback.admitVideo(item.id)

    private suspend fun resolvePartyPlayback(media: com.ferrex.remote.core.PartyMedia): PlaybackRouteContract? {
        // A superseded Begin still owns its outcome. Wait for the receipt
        // before the next scene competes for the ordinary admission slot.
        ordinaryPlayback.awaitAdmission()
        val kind = if (media.episode) BrowseMediaType.Episode else BrowseMediaType.Movie
        val target = (playbackTargets.resolve(kind, media.item) as? PlaybackAdmission.Ready)?.value
        return target?.takeIf { it.identity.fileId == media.file && it.isCurrent() }?.route
    }

    private fun preparedOrdinaryRoute(media: com.ferrex.android.core.companion.wire.MediaId): PlaybackRouteContract? {
        return playbackTargets.find(BrowseMediaType.fromApi(media.kind.name.lowercase()), media.id.value)?.route
    }
    private fun ordinaryNativeCurrent(original: OrdinaryRootAuthority, captured: ReceiverEndpointIdentity, route: PlaybackRouteContract): Boolean {
        if (closed.get()) return false
        val device = auth.authenticatedDeviceIdentity() ?: return false
        val content = channelBinding() ?: return false
        val owner = MediaRoutePersistence.decodeRouteString(route.sourceDetailRoute)?.libraryId ?: return false
        // The installed local viewing survives a new grant/corpus publication. A new request
        // still resolves its target; this predicate only retains this exact admitted native owner.
        return device.loginGeneration == original.device.loginGeneration && captured.sameNativePlaybackOwner(endpoint(device, content)) &&
            owner in content.route.permittedLibraries
    }
    private fun localChannelDestinationSelected(): Boolean = true // Play always targets the device in hand.
    /** Read admitted Current/Next plus visible board rows, never authoring or identity-cover demand. */
    private fun programmeDemand(): ProgrammeMetadataDemand? {
        val binding = channelBinding() ?: return null
        val state = channels.admittedState()
        val noIdentity = ChannelMediaIdentityResolver { _, _, _ -> null }
        val board = state.takeIf { it.binding == binding }?.board(noIdentity)
        val boardMedia = state.takeIf { it.binding == binding }?.let { channelBoardProgrammeMedia(it, channelFeature.programmeViewport.value) }.orEmpty()
        val visit = listOf(state.scene, state.status, connection.session.value?.online,
            board?.current?.key, board?.future?.firstOrNull()?.key,
            host.context, host.nativeGeneration)
        return ProgrammeMetadataDemand(binding, visit, boardMedia)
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
        return homeArtwork.read(binding, media, series)
            ?: channelMediaIdentity(binding, media, series, programmeMetadata.read(binding, media)) { library.state.value }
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
    private fun publishPlayerQueue() {
        if (!::remote.isInitialized || !::playerQueue.isInitialized) return
        val route = host.activeRoute ?: return
        remote.publishQueue(route, playerQueue.upcomingMediaIds().map { id -> com.ferrex.remote.core.Item(id, com.ferrex.remote.core.Kind.VIDEO) })
    }

    fun followedQueue(session: com.ferrex.remote.core.Session, positionUs: Long?): PlaybackQueueSnapshot =
        followedPlaybackQueue(session, positionUs, ::remoteMediaDisplay,
            session.channel?.let { descriptor -> channels.queueSession(descriptor.channelId)?.let { document ->
                channels.retainedDefinition(descriptor.channelId) to document
            } })

    suspend fun refreshFollowedQueue(session: com.ferrex.remote.core.Session): PlaybackQueueSnapshot =
        refreshFollowedPlaybackQueue(channels, session, ::remoteMediaDisplay)

    fun remoteMediaDisplay(item: com.ferrex.remote.core.Item): CompanionDisplay? =
        listOf(com.ferrex.android.core.companion.wire.MediaId.Kind.Movie,com.ferrex.android.core.companion.wire.MediaId.Kind.Episode)
            .firstNotNullOfOrNull { kind -> companionMediaDisplay(com.ferrex.android.core.companion.wire.MediaId(kind,WireUuid(item.id))) }
    private fun companionMediaDisplay(media: com.ferrex.android.core.companion.wire.MediaId): CompanionDisplay? =
        companionMediaDetail(media)?.playbackDisplay()
    private fun companionMediaDetail(media: com.ferrex.android.core.companion.wire.MediaId): DetailLoadResult? {
        val binding = channelBinding() ?: return null
        val state = library.state.value
        val cache = state.scope
        val cached = if (cache != null && ContentAccessAuthority.isCurrent(cache) &&
            LibraryIndexBinding(binding.route, binding.policyRevision, binding.corpusRevision).matchesCache(cache))
            DetailCache.resolve(state, MediaRouteArgs(BrowseMediaType.fromApi(media.kind.name.lowercase()), media.id.value, null, BrowseSourceSurface.LibraryGrid)) else null
        val detail = selectedReceiverMetadata.read(binding, CollectionMediaId(media.kind.name.lowercase(), media.id.value)) ?: cached
        return when (detail) {
            is DetailLoadResult.Movie -> detail.takeIf { it.detail.libraryId in binding.route.permittedLibraries }
            is DetailLoadResult.Episode -> detail.takeIf { it.detail.libraryId in binding.route.permittedLibraries }
            else -> null
        }
    }

    private fun notificationArtwork(): PlaybackArtworkSource? {
        val binding = channelBinding() ?: return null
        val route = host.activeRoute
        val remoteSelected = host.remoteControlSelected
        val selected = if (remoteSelected) liveController.selectedPlayback() ?: return null else null
        val media = if (selected != null) {
            val id = selected.context.media()
            playbackTargets.find(BrowseMediaType.fromApi(id.kind.name.lowercase()), id.id.value)?.artwork
                ?: companionMediaDetail(id)?.let(PlaybackArtworkMedia::from)
        } else route?.let { playbackTargets.find(it)?.artwork }
        if (media == null || media.images.isEmpty()) return null
        val cache = com.ferrex.android.core.library.ServerCacheScope.from(binding.origin, binding.route.identity.accountId)
        if (!ContentAccessAuthority.isCurrent(cache)) return null
        val images = queueImages ?: return null
        val pipeline = queueImagePipeline ?: return null
        val generation = pipeline.imageLoaderGenerations.value[cache.directoryName]
        val player = host.notificationPlayer ?: return null
        val loadedMediaId = player.currentMediaItem?.mediaId ?: return null
        if (selected == null && loadedMediaId != media.mediaId) return null
        val launch = host.launchId
        val controls = host.controlGeneration
        fun current() = current(binding) && ContentAccessAuthority.isCurrent(cache) &&
            pipeline.imageLoaderGenerations.value[cache.directoryName] == generation &&
            host.notificationPlayer === player && host.launchId == launch && host.controlGeneration == controls &&
            player.currentMediaItem?.mediaId == loadedMediaId &&
            host.remoteControlSelected == remoteSelected &&
            (if (selected != null) liveController.selectedPlayback() == selected else host.activeRoute == route)
        if (!current()) return null
        val loader = try { pipeline.imageLoader(cache) }
            catch (_: IllegalStateException) { return null } // Access can be revoked while acquiring the loader.
        return PlaybackArtworkSource(listOf(binding, cache, media, selected, launch, controls, generation, player), ::current) {
            loadPlaybackArtwork(artworkContext, cache, media, images, loader, ::current)
        }
    }
    private fun channelCredential(binding: ChannelBinding): ChannelStreamCredentials? = synchronized(interceptor) {
        if (!current(binding)) return@synchronized null
        val device = auth.authenticatedDeviceIdentity() ?: return@synchronized null
        val request = runCatching { interceptor.bindAuthRequest(binding.origin) }.getOrNull() ?: return@synchronized null
        val credential = interceptor.contentAccessCredential()
        val bearer = credential.bearer ?: return@synchronized null
        ChannelStreamCredentials(bearer, { interceptor.answered(request, it) }, { interceptor.unanswered(request) }) {
            val latest = interceptor.contentAccessCredential()
            current(binding) && auth.authenticatedDeviceIdentity() == device && interceptor.isCurrent(request) &&
                latest.epoch == credential.epoch && latest.revision == credential.revision && latest.bearer == bearer
        }
    }
    private var libraryTarget: ChannelLibraryTarget? = null
    private fun route(context: ChannelPlaybackContext): PlaybackRouteContract? {
        if (!current(context.binding)) return null
        val ticket = when (context) {
            is ChannelPlaybackContext.Finite -> context.ticket
            is ChannelPlaybackContext.Personal -> context.ticket.ticket
        }
        libraryTarget?.takeIf { it.context == context }?.let { return it.route }
        val target = playbackTargets.find(BrowseMediaType.fromApi(ticket.media_id.kind), ticket.media_id.id) ?: return null
        return target.route.copy(startOver = false, startPositionSeconds = ticket.resume_position_ms / 1000.0)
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
    private val journal by lazy { CompanionCommandJournal(File(context.noBackupFilesDir, "ferrex/companion-commands/v1")) }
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
    val companionGateway: CompanionGateway by lazy { CompanionGateway(scope, now, CompanionDisplayCache(::companionDisplay),
        queueFactory = { client -> ConnectedQueuePort(client, CompanionQueueDisplayCache { target ->
            val media = (target as? com.ferrex.android.core.companion.wire.StartTarget.OrdinaryMedia)?.mediaId
            media?.let(::companionMediaDisplay)?.let { listOfNotNull(it.subtitle, it.title).joinToString(" · ") }
        }) },
        transferFactory = { client -> ConnectedTransferTransport(scope, client,
            { operation -> companionGateway.captureTransfer(operation) },
            { operation, receipt -> companionGateway.publishTransferCompletion(operation, receipt) },
            { operation -> companionGateway.isTransferFollowCurrent(operation) }, companionGateway::captureReliableTransfer) }) }
    val companion get() = companionGateway.controller
    val companionActions by lazy { PhoneCompanionActions(companionGateway, now) }
    private val companionPublications by lazy { CompanionRootPublications(companion) }
    private val liveController by lazy { LiveCompanionController(companion,
        context.getSharedPreferences("playback-targets-v1", Context.MODE_PRIVATE), now, CompanionDisplayCache(::companionDisplay)) }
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
        host.notificationArtwork = ::notificationArtwork
        host.notificationDisplay = {
            host.activeRoute?.takeIf {
                !host.remoteControlSelected && host.player?.currentMediaItem?.mediaId == it.logicalMediaId
            }?.let(playbackTargets::find)?.display
        }
        val preparation = AcknowledgedChannelStreamPreparation { channelCredential(it.binding) }
        channelRuntime = ChannelRuntimeControllerBinding(host, channelTransport,
            ChannelPendingFileStore(directory = { context.noBackupFilesDir.toPath().resolve("ferrex/channel-commands/v1") }), scope,
            authorityCurrent = ::current, authorityChanges = changes,
            routeResolver = ::route, streamPreparation = { requested, route, position ->
                val target = libraryTarget?.takeIf { it.context == requested && it.route == route }
                if (target != null && current(requested.binding)) target.prepare(position)
                else if (route.sourceDetailRoute == "channel-library-video") ApiResult.HttpError(409, "The channel changed")
                else preparation.prepare(requested, route, position)
            }, acknowledged = ::acknowledged,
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
                if (!current(requested.binding) || kind == null) false
                else {
                    val ordinary = prepareOrdinaryTarget(com.ferrex.android.core.companion.wire.MediaId(kind, WireUuid(media.id)))
                    if (!ordinary && requested is ChannelPlaybackContext.Finite && current(requested.binding) && catalogTransport != null) {
                        val resolved = ChannelLibraryTarget.resolve(requested, catalogTransport)
                        if (resolved != null && current(requested.binding) && channels.isIssuedPlaybackCurrent(requested)) libraryTarget = resolved
                    }
                    current(requested.binding) && route(requested) != null
                }
            })
        channelFeature = ChannelFeatureAdapter(channels,
            ReadOnlyChannelSources(collections, { library.state.value }, ::current, prepareSeries = ::prepareChannelSourceSeries),
            object : ChannelRuntimeFeaturePort {
                override val changes: Flow<*> = merge(channelRuntime.changes.map { Unit },
                    channelLaunchRefusalMutable.map { Unit },
                    localReceiverMutable.map { Unit }, programmeMetadata.revisions.map { Unit }, homeArtwork.revisions.map { Unit }, library.state.map { Unit },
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
            channels.homeChanges.map { channels.admittedHomeSummaries() }.distinctUntilChanged().collectLatest(homeArtwork::load)
        }
        scope.launch {
            connection.session.map { it?.restorations }.distinctUntilChanged().drop(1).collect { channels.restored() }
        }
        scope.launch {
            merge(channels.state.map { Unit }, channelFeature.programmeViewport.map { Unit }, host.updates.map { Unit }, changes)
                .map { programmeDemand() }.distinctUntilChanged().collectLatest(programmeMetadata::load)
        }
        ordinaryPlayback = AndroidOrdinaryPlaybackRoot(host, channels, scope, changes, ordinaryStore, companionHttp,
            ::ordinaryAuthority, ::authorizedOrdinaryRoute, ::ordinaryNativeCurrent,
            prepare = { authority, issued, position ->
                val credentials = synchronized(interceptor) {
                    if (!authority.http.current() || !authorizedOrdinaryRoute(issued.route)) null else
                        interceptor.contentAccessCredential().bearer?.let { bearer -> ChannelStreamCredentials(bearer) { authority.http.current() } }
                }
                // A re-prepare keeps the player's position; the first start is the shared Rust
                // decision the play-intent controller resolved into the route (D2, D9, D16).
                if (credentials == null) ApiResult.NetworkError("Viewing preparation authority changed") else
                    streams.prepare(authority.content.origin, issued.route,
                        position ?: issued.route.initialStartPositionMs, credentials, ownOrder = true)
            }, queueEof = { route -> playerQueue.ended(route) },
            queueWaits = { route -> playerQueue.awaitsNext(route) },

            progressCommitted = { watchChanges.notifyWatchStateChanged("ordinary viewing acknowledgement") },
            placeStore = PlaybackPlaceStore(File(context.noBackupFilesDir, "ferrex/navigation/player-place-v1.json")),
            prepareAuthorized = { requested ->
                val kind = when (requested.mediaType) {
                    BrowseMediaType.Movie -> com.ferrex.android.core.companion.wire.MediaId.Kind.Movie
                    BrowseMediaType.Episode -> com.ferrex.android.core.companion.wire.MediaId.Kind.Episode
                    else -> null
                }
                if (kind == null) PlaybackAdmission.Refused(PlaybackAdmissionFailure.TargetUnavailable)
                else when (val resolved = playbackTargets.resolve(requested.mediaType, requested.logicalMediaId)) {
                    is PlaybackAdmission.Refused -> resolved
                    is PlaybackAdmission.Ready -> if (resolved.value.matches(requested)) PlaybackAdmission.Ready(Unit)
                        else PlaybackAdmission.Refused(PlaybackAdmissionFailure.TargetChanged)
                }
            })
        playerQueue = PlaybackQueueBinding(host, read = {
            val route = host.activeRoute
            val binding = channelBinding()
            val context = (host.context as? ChannelExecutionContext)?.channel
            if (context != null) {
                channelRuntime.channelQueueState()?.let { (definition, session) ->
                    channelPlaybackQueue(definition, session, when (context) {
                        is ChannelPlaybackContext.Finite -> context.ticket.occurrence_id
                        is ChannelPlaybackContext.Personal -> context.ticket.ticket.occurrence_id
                    },
                        channels.admittedState().capabilities?.item_navigation_version == 1 && channelRuntime.readState().capturedSwitchAvailable && channels.admittedState().pending == null && !channels.admittedState().sending,
                        identity = { media -> channelIdentity(context.binding, media, null) })
                }
            } else if (route != null && binding != null && current(binding) &&
                library.state.value.scope?.let { LibraryIndexBinding(binding.route, binding.policyRevision, binding.corpusRevision).matchesCache(it) } == true) {
                seriesQueueSource.read(route, library.state.value, queueWatch?.state?.value ?: emptyQueueWatch,
                    host.episodeSequence(route))
            } else null
        }, start = { route, current, complete ->
            val actual = host.activeRoute
            val continuation = actual?.let { if (::remote.isInitialized) remote.captureSeriesContinuation(host.launchId, it) else null }
            ordinaryPlayback.requestQueue(route, current, continuation,
                installed = { playerQueue.refresh(); publishPlayerQueue() }, complete = complete)
        }, channelNext = {
            val context = (host.context as? ChannelExecutionContext)?.channel
            if (context == null) false else {
                host.nextChannelItem()
                true
            }
        }, channelPrevious = {
            if (host.context !is ChannelExecutionContext) false else {
                host.previousChannelItem()
                true
            }
        }, queueArtwork = {
            library.state.value.scope?.takeIf(ContentAccessAuthority::isCurrent)?.let { cache ->
                queueImagePipeline?.imageLoader(cache)?.let { loader ->
                    queueImages?.let { images -> PlaybackQueueArtwork(loader) { keys -> images.resolveImages(cache, keys) } }
                }
            }
        }, follower = {
            ::remote.isInitialized && remote.state.value?.session?.role == com.ferrex.remote.core.Role.FOLLOWER
        }, requestRefresh = { ensureQueueSeries(force = true) }, search = { route, order ->
            val binding = channelBinding()
            val owner = playbackTargets.find(route.mediaType, route.logicalMediaId)?.identity?.libraryId ?: ordinaryPlaybackTarget(route)?.libraryId
            val read = if (binding == null || owner == null) null else prepareChannelSourceSeries(binding, owner) as? ChannelResult.Success
            read?.let { seriesPlaybackQueue(route, it.value, queueWatch?.state?.value ?: emptyQueueWatch, order) }
        })
        host.queueBinding = playerQueue
        host.startAfterCut = { route, current, complete ->
            ordinaryPlayback.requestAfterCut(route, current, installed = { playerQueue.refresh(); publishPlayerQueue() }, complete = complete)
        }
        playback.captureQueueEof = queueEofCapture(host, playerQueue) {
            ::remote.isInitialized && remote.state.value?.session?.role == com.ferrex.remote.core.Role.FOLLOWER
        }
        scope.launch {
            merge(host.updates.map { Unit }, host.state.map { Unit }, library.state.map { Unit },
                channels.state.map { Unit }, queueWatch?.state?.map { Unit } ?: kotlinx.coroutines.flow.emptyFlow())
                .collect { playerQueue.refresh(); ensureQueueSeries(); publishPlayerQueue(); host.onPlaybackChanged() }
        }
        queueImagePipeline?.let { pipeline ->
            scope.launch { pipeline.imageLoaderGenerations.collect { host.onPlaybackChanged() } }
        }
        scope.launch { while (isActive) { delay(1_000); playerQueue.refresh(); publishPlayerQueue() } }
        host.onPlaceChanged = ordinaryPlayback::retainPlace
        host.onRestoreRetained = ordinaryPlayback::restorePlace
        host.definiteAuthorityLoss = { route ->
            val saved = ordinaryPlayback.placeIdentity()
            val session = connection.session.value
            val state = connection.view.value?.state
            val grant = ContentAccessAuthority.state.value.snapshot
            val owner = ordinaryPlaybackTarget(route)?.libraryId
            when {
                state is com.ferrex.presentation.core.ConnectionState.SignedOut ||
                    state is com.ferrex.presentation.core.ConnectionState.LoginExpired -> PlaybackEndReason.SignOut
                state is com.ferrex.presentation.core.ConnectionState.NoServer -> PlaybackEndReason.ServerChanged
                saved != null && session != null && session.serverUrl != saved.first -> PlaybackEndReason.ServerChanged
                saved != null && session != null && session.user.id != saved.second -> PlaybackEndReason.AccountChanged
                saved != null && session != null && session.loginGeneration != saved.third -> PlaybackEndReason.SignOut
                grant != null && owner != null && owner !in grant.permittedLibraryIds -> PlaybackEndReason.LibraryPermissionLost
                else -> null
            }
        }
        remote = com.ferrex.android.core.remote.RemoteRuntime(context,auth,interceptor,host,companionHttp,scope,::admitRemotePlayback,
            partyPlayback = com.ferrex.android.core.remote.PartyPlayback(::resolvePartyPlayback, { route ->
                val kind = if (route.mediaType == BrowseMediaType.Episode) com.ferrex.android.core.companion.wire.MediaId.Kind.Episode
                    else com.ferrex.android.core.companion.wire.MediaId.Kind.Movie
                companionMediaDisplay(com.ferrex.android.core.companion.wire.MediaId(kind, WireUuid(route.logicalMediaId)))?.title
            }, ordinaryPlayback::requestParty),
            definiteIdentityLoss = {
                val state=connection.view.value?.state
                state is com.ferrex.presentation.core.ConnectionState.SignedOut ||
                    state is com.ferrex.presentation.core.ConnectionState.LoginExpired ||
                    state is com.ferrex.presentation.core.ConnectionState.NoServer
            },channels=channelRuntime)
        host.channelDeviceName = { deviceId -> remote.roster.roster.value?.devices
            ?.firstOrNull { it.key.clientDeviceId == deviceId }?.shownName }


        scope.launch { changes.collect {
            val selected = channelBinding()
            if (libraryTarget?.context?.binding != selected) libraryTarget = null
            channels.bind(selected, deferDirectory = true)
            ordinaryPlayback.publicationChanged()
            host.authorityChanged()
            host.onPlaybackChanged()
            ordinaryPlayback.restorePlace()
        } }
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
            host.notificationArtwork = { null }
            host.notificationDisplay = { null }
            host.startAfterCut = { _, _, _ -> false }
            host.cut.abandon()
            host.onPlaybackChanged()
            programmeMetadata.close()
            homeArtwork.clear()
            selectedReceiverMetadata.close()
            channels.bind(null); channelLaunchRefusalMutable.value = null
            channelDispatchFailureMutable.value = null
            clearCompanionFacts()
            remote.close()
            host.onLocalMutation = { _, _ -> }
            companionClientMutable.value = null
            scope.cancel()
        }
        if (Looper.myLooper() == Looper.getMainLooper()) dispose() else android.os.Handler(Looper.getMainLooper()).post { dispose() }
    }
}
